//! 核心运行时引擎：
//! - 管理动态跨赛季资料库缓存与刷新
//! - 维护本机 LCU WebSocket 状态机（未运行每 5s 探活；已连接走 WAMP 事件推送，零轮询风暴）
//! - 处理云顶第 5–8 名提前退局后的最长 90s 指数退避结算名次轮询
//! - 同步 `[state]`、`[[events]]` 与 `[[sources]]` 状态给 Kotone 宿主桥

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use chrono::{Local, TimeZone};
use serde_json::{json, Value};

use crate::catalog::CatalogFetcher;
use crate::fuzzy::canonical_hero_slug;
use crate::lcu::{self, LcuClient};
use crate::model::{
    is_tft_queue, tft_queue_name, PluginConfig, TargetComp, TftCatalog, TftMatchRecord,
    TftWorldState, TodayStats,
};

/// 宿主桥出站抽象（真实运行时由 `BridgeClient` 实现，测试中可注入假实现）。
pub trait BridgeSink: Send + Sync {
    fn patch_state(&self, patch: Value);
    fn emit_event(&self, event: &str, data: Value);
    fn report_source_status(&self, source: &str, available: bool, reason: Option<String>);
}

#[derive(Default)]
struct MatchTracker {
    in_tft_match: bool,
    active_game_id: u64,
    active_queue_id: u32,
    active_queue_name: String,
    last_ready_check_ts: u64,
    last_settled_game_id: u64,
}

#[derive(Clone)]
pub struct TftEngine {
    pub fetcher: CatalogFetcher,
    data_dir: PathBuf,
    config: Arc<RwLock<PluginConfig>>,
    catalog: Arc<RwLock<TftCatalog>>,
    state: Arc<RwLock<TftWorldState>>,
    lcu_client: Arc<RwLock<Option<LcuClient>>>,
    puuid: Arc<RwLock<Option<String>>>,
    recent_matches: Arc<RwLock<Vec<TftMatchRecord>>>,
    tracker: Arc<Mutex<MatchTracker>>,
    sink: Arc<RwLock<Option<Arc<dyn BridgeSink>>>>,
    running: Arc<AtomicBool>,
    bg_handles: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// 测试用：覆盖 90s 结算轮询的退避序列（默认真实指数退避总计 90s）。
    settlement_backoff_ms: Arc<RwLock<Vec<u64>>>,
    /// 实例级 LCU 认证覆盖（避免并行测试竞争全局环境变量）。
    lcu_auth_override: Arc<RwLock<Option<lcu::LcuAuth>>>,
}

impl TftEngine {
    pub fn new(data_dir: PathBuf) -> Self {
        let fetcher = CatalogFetcher::new(data_dir.join("cache"));
        let mut init_state = TftWorldState::default();
        if let Some(saved_target) = load_target_comp_sync(&data_dir) {
            init_state.target_comp = Some(saved_target);
        }
        Self {
            fetcher,
            data_dir,
            config: Arc::new(RwLock::new(PluginConfig::default())),
            catalog: Arc::new(RwLock::new(TftCatalog::default())),
            state: Arc::new(RwLock::new(init_state)),
            lcu_client: Arc::new(RwLock::new(None)),
            puuid: Arc::new(RwLock::new(None)),
            recent_matches: Arc::new(RwLock::new(Vec::new())),
            tracker: Arc::new(Mutex::new(MatchTracker::default())),
            sink: Arc::new(RwLock::new(None)),
            running: Arc::new(AtomicBool::new(false)),
            bg_handles: Arc::new(Mutex::new(Vec::new())),
            // 指数退避总计 90 秒（2 + 4 + 6 + 10 + 14 + 18 + 20 + 16 = 90s）
            settlement_backoff_ms: Arc::new(RwLock::new(vec![
                2_000, 4_000, 6_000, 10_000, 14_000, 18_000, 20_000, 16_000,
            ])),
            lcu_auth_override: Arc::new(RwLock::new(None)),
        }
    }

    pub fn with_fetcher(mut self, fetcher: CatalogFetcher) -> Self {
        self.fetcher = fetcher;
        self
    }

    pub fn set_lcu_auth_override(&self, auth: Option<lcu::LcuAuth>) {
        *self
            .lcu_auth_override
            .write()
            .unwrap_or_else(|p| p.into_inner()) = auth;
    }

    fn discover_lcu_auth(&self) -> Option<lcu::LcuAuth> {
        if let Some(ov) = self
            .lcu_auth_override
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            return Some(ov);
        }
        lcu::discover_lcu_auth()
    }

    pub fn set_settlement_backoff_ms(&self, schedule: Vec<u64>) {
        *self
            .settlement_backoff_ms
            .write()
            .unwrap_or_else(|p| p.into_inner()) = schedule;
    }

    pub fn default_data_dir() -> PathBuf {
        if let Ok(p) = std::env::var("KOTONE_PLUGIN_DATA") {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join("kotone-plugin-tft");
        }
        std::env::temp_dir().join("kotone-plugin-tft")
    }

    pub fn set_sink(&self, sink: Arc<dyn BridgeSink>) {
        *self.sink.write().unwrap_or_else(|p| p.into_inner()) = Some(sink);
    }

    pub fn clear_sink(&self) {
        *self.sink.write().unwrap_or_else(|p| p.into_inner()) = None;
    }

    pub fn config(&self) -> PluginConfig {
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn update_config(&self, cfg: PluginConfig) {
        *self.config.write().unwrap_or_else(|p| p.into_inner()) = cfg;
    }

    pub fn catalog(&self) -> TftCatalog {
        self.catalog
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_catalog(&self, cat: TftCatalog) {
        {
            let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
            st.set_id = cat.set_id.clone();
            st.patch = cat.patch.clone();
        }
        *self.catalog.write().unwrap_or_else(|p| p.into_inner()) = cat;
        self.sync_bridge_state();
    }

    pub fn state(&self) -> TftWorldState {
        self.state.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn lcu_client(&self) -> Option<LcuClient> {
        self.lcu_client
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn cached_puuid(&self) -> Option<String> {
        self.puuid.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn cached_matches(&self) -> Vec<TftMatchRecord> {
        self.recent_matches
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_target_comp(&self, target: Option<TargetComp>) {
        {
            let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
            st.target_comp = target.clone();
        }
        save_target_comp_sync(&self.data_dir, target.as_ref());
        self.sync_bridge_state();
    }

    pub fn sync_bridge_state(&self) {
        let sink = self.sink.read().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(s) = sink {
            s.patch_state(self.state().to_patch_json());
        }
    }

    pub fn emit_event(&self, event: &str, data: Value) {
        let sink = self.sink.read().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(s) = sink {
            s.emit_event(event, data);
        }
    }

    pub fn report_source_status(&self, source: &str, available: bool, reason: Option<String>) {
        let sink = self.sink.read().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(s) = sink {
            s.report_source_status(source, available, reason);
        }
    }

    /// 确保赛季资料已加载（按 TTL 缓存或强制刷新）；版本/赛季变更时触发 `tft.set_updated`。
    pub async fn ensure_catalog(&self, force_refresh: bool) -> Result<TftCatalog, String> {
        if !force_refresh {
            let existing = self.catalog();
            if !existing.is_empty() {
                return Ok(existing);
            }
        }
        let cfg = self.config();
        let prev = self.catalog();
        match self.fetcher.refresh(&cfg, force_refresh).await {
            Ok(cat) => {
                let changed = !cat.set_id.is_empty()
                    && (prev.set_id != cat.set_id || prev.patch != cat.patch);
                self.set_catalog(cat.clone());
                self.report_source_status("meta_data", true, None);
                if changed {
                    self.emit_event(
                        "tft.set_updated",
                        json!({
                            "setId": cat.set_id,
                            "season": cat.season,
                            "patch": cat.patch,
                            "previousSetId": prev.set_id,
                            "previousPatch": prev.patch,
                            "source": cat.source,
                            "championCount": cat.champions.len(),
                            "compCount": cat.comps.len(),
                        }),
                    );
                }
                Ok(cat)
            }
            Err(err) => {
                self.report_source_status("meta_data", false, Some(err.clone()));
                if !prev.is_empty() {
                    Ok(prev)
                } else {
                    Err(err)
                }
            }
        }
    }

    /// 拉取近期云顶战绩并刷新今日统计（自动把英文 character_id 译回当前赛季中文名）。
    pub async fn fetch_recent_matches(&self, limit: usize) -> Result<Vec<TftMatchRecord>, String> {
        let cfg = self.config();
        if !cfg.lcu_read_enabled {
            return Err("「本机客户端只读状态与战绩」开关已关闭".to_string());
        }
        let client = match self.lcu_client() {
            Some(c) => c,
            None => {
                // 按需立即尝试一次本机探测
                let auth = self
                    .discover_lcu_auth()
                    .ok_or_else(|| "本机未检测到正在运行的英雄联盟客户端".to_string())?;
                let c = LcuClient::new(auth).map_err(|e| e.to_string())?;
                *self.lcu_client.write().unwrap_or_else(|p| p.into_inner()) = Some(c.clone());
                c
            }
        };

        let puuid = match self.cached_puuid() {
            Some(p) => p,
            None => {
                let p = client
                    .current_summoner_puuid()
                    .await
                    .map_err(|e| e.to_string())?;
                *self.puuid.write().unwrap_or_else(|p| p.into_inner()) = Some(p.clone());
                p
            }
        };

        let mut records = client
            .tft_matches(&puuid, limit.clamp(1, 20))
            .await
            .map_err(|e| e.to_string())?;

        // 用当前赛季动态资料库将英文 unit/trait/augment 名称本地化为中文
        let cat = self.catalog();
        localize_matches(&mut records, &cat);

        let today = compute_today_stats(&records);
        {
            *self
                .recent_matches
                .write()
                .unwrap_or_else(|p| p.into_inner()) = records.clone();
            let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
            st.today = today;
        }
        self.sync_bridge_state();
        Ok(records)
    }

    /// 启动后台资料同步与本机 LCU WebSocket 监听循环。
    pub fn start_background(&self) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }

        // 任务 1：赛季资料启动预热 + 定时 TTL 检查
        let eng_cat = self.clone();
        let h1 = tokio::spawn(async move {
            let _ = eng_cat.ensure_catalog(false).await;
            let mut interval = tokio::time::interval(Duration::from_secs(1800));
            interval.tick().await;
            while eng_cat.running.load(Ordering::SeqCst) {
                interval.tick().await;
                let cfg = eng_cat.config();
                if cfg.meta_data_enabled {
                    let _ = eng_cat.ensure_catalog(false).await;
                }
            }
        });

        // 任务 2：本机 LCU 监听循环（未开客户端仅每 5s 探活；连上后全程走 WebSocket 推送）
        let eng_lcu = self.clone();
        let h2 = tokio::spawn(async move {
            eng_lcu.lcu_watcher_loop().await;
        });

        let mut handles = self.bg_handles.lock().unwrap_or_else(|p| p.into_inner());
        handles.push(h1);
        handles.push(h2);
    }

    pub fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
        let mut handles = self.bg_handles.lock().unwrap_or_else(|p| p.into_inner());
        for h in handles.drain(..) {
            h.abort();
        }
    }

    async fn lcu_watcher_loop(&self) {
        while self.running.load(Ordering::SeqCst) {
            if !self.config().lcu_read_enabled {
                self.set_disconnected(Some("本机客户端只读开关已关闭".to_string()));
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }

            let Some(auth) = self.discover_lcu_auth() else {
                self.set_disconnected(Some("未检测到英雄联盟客户端进程".to_string()));
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            };

            let Ok(client) = LcuClient::new(auth.clone()) else {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            };

            // 验证 LCU 已响应（读召唤师与当前流程）
            let Ok(puuid) = client.current_summoner_puuid().await else {
                self.set_disconnected(Some("英雄联盟客户端正在启动".to_string()));
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            };

            *self.lcu_client.write().unwrap_or_else(|p| p.into_inner()) = Some(client.clone());
            *self.puuid.write().unwrap_or_else(|p| p.into_inner()) = Some(puuid.clone());
            {
                let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
                st.connected = true;
            }
            self.report_source_status("lcu_read", true, None);
            self.report_source_status(
                "team_planner",
                self.config().team_planner_enabled,
                (!self.config().team_planner_enabled)
                    .then(|| "已关闭写入小队规划器开关，自动使用剪贴板阵容码".to_string()),
            );
            self.sync_bridge_state();

            // 首次连上同步一次当前 gameflow 与今日云顶战绩
            if let Ok(session) = client.gameflow_session().await {
                self.handle_gameflow_session(&session);
            }
            let _ = self.fetch_recent_matches(10).await;

            // 进入 LCU WebSocket 事件订阅（阻塞直到断连或关闭）
            let eng_ev = self.clone();
            let ws_res = lcu::run_ws_subscription(&auth, move |ev| {
                if !eng_ev.running.load(Ordering::SeqCst) || !eng_ev.config().lcu_read_enabled {
                    return;
                }
                if ev.topic == "OnJsonApiEvent_lol-gameflow_v1_session" {
                    eng_ev.handle_gameflow_session(&ev.data);
                } else if ev.topic == "OnJsonApiEvent_lol-tft-team-planner_v1_teams" {
                    eng_ev.handle_team_planner_event(&ev.data);
                }
            })
            .await;

            if ws_res.is_err() && self.running.load(Ordering::SeqCst) {
                if client.current_summoner_puuid().await.is_err() {
                    self.set_disconnected(Some("本机客户端连接已断开，等待重连".to_string()));
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }

    fn set_disconnected(&self, reason: Option<String>) {
        let was_connected = {
            let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
            let prev = st.connected;
            st.connected = false;
            st.phase.clear();
            st.in_tft_match = false;
            st.queue_id = 0;
            st.queue_name.clear();
            prev
        };
        *self.lcu_client.write().unwrap_or_else(|p| p.into_inner()) = None;
        *self.puuid.write().unwrap_or_else(|p| p.into_inner()) = None;
        if was_connected {
            self.report_source_status("lcu_read", false, reason);
            self.sync_bridge_state();
        }
    }

    /// 处理 LCU `/lol-gameflow/v1/session` 状态快照，驱动云顶事件与结算退避轮询。
    pub fn handle_gameflow_session(&self, session: &Value) {
        let phase = session
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or("None")
            .to_string();
        let game_mode = session
            .pointer("/gameData/queue/gameMode")
            .or_else(|| session.pointer("/map/gameMode"))
            .and_then(Value::as_str);
        let map_id = session
            .pointer("/gameData/queue/mapId")
            .or_else(|| session.pointer("/map/id"))
            .and_then(Value::as_u64)
            .map(|n| n as u32);
        let queue_id = session
            .pointer("/gameData/queue/id")
            .and_then(Value::as_u64)
            .map(|n| n as u32);
        let game_id = session
            .pointer("/gameData/gameId")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let is_tft = is_tft_queue(game_mode, map_id, queue_id);
        let qid = if is_tft { queue_id.unwrap_or(1090) } else { 0 };
        let qname = if is_tft {
            tft_queue_name(qid).to_string()
        } else {
            String::new()
        };
        let in_match_phase = matches!(phase.as_str(), "InProgress" | "GameStart" | "Reconnect");

        let mut emit_ready_check: Option<Value> = None;
        let mut emit_started: Option<Value> = None;
        let mut trigger_settlement: Option<(u64, u32, String)> = None;

        {
            let mut tr = self.tracker.lock().unwrap_or_else(|p| p.into_inner());

            // 1. 排到对局（严格只认云顶队列，不做自动接受）
            if phase == "ReadyCheck" && is_tft {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                if now.saturating_sub(tr.last_ready_check_ts) >= 8 {
                    tr.last_ready_check_ts = now;
                    let timer = session
                        .pointer("/readyCheck/timer")
                        .and_then(Value::as_f64)
                        .unwrap_or(10.0);
                    emit_ready_check = Some(json!({
                        "queueId": qid,
                        "queueName": qname,
                        "timer": timer,
                    }));
                }
            }

            // 2. 进入云顶对局
            if is_tft && in_match_phase && !tr.in_tft_match {
                tr.in_tft_match = true;
                tr.active_game_id = game_id;
                tr.active_queue_id = qid;
                tr.active_queue_name = qname.clone();
                let cat = self.catalog();
                emit_started = Some(json!({
                    "gameId": game_id,
                    "queueId": qid,
                    "queueName": qname,
                    "setId": cat.set_id,
                    "patch": cat.patch,
                }));
            } else if is_tft && in_match_phase && tr.active_game_id == 0 && game_id > 0 {
                tr.active_game_id = game_id;
            }

            // 3. 离开云顶对局（含前四正常结束与第 5–8 名提前退局回到大厅）
            if tr.in_tft_match && !in_match_phase {
                let finished_gid = tr.active_game_id;
                let finished_qid = tr.active_queue_id;
                let finished_qname = tr.active_queue_name.clone();
                tr.in_tft_match = false;
                tr.active_game_id = 0;
                if finished_gid == 0 || finished_gid != tr.last_settled_game_id {
                    trigger_settlement = Some((finished_gid, finished_qid, finished_qname));
                }
            }
        }

        // 更新世界状态
        {
            let mut st = self.state.write().unwrap_or_else(|p| p.into_inner());
            st.connected = true;
            st.phase = phase;
            st.in_tft_match = is_tft && in_match_phase;
            st.queue_id = qid;
            st.queue_name = qname;
        }
        self.sync_bridge_state();

        if let Some(rc) = emit_ready_check {
            self.emit_event("tft.ready_check", rc);
        }
        if let Some(started) = emit_started {
            self.emit_event("tft.match_started", started);
        }
        if let Some((gid, qid, qname)) = trigger_settlement {
            let eng = self.clone();
            tokio::spawn(async move {
                eng.poll_match_settlement(gid, qid, qname).await;
            });
        }
    }

    fn handle_team_planner_event(&self, _data: &Value) {
        // 小队规划器变更时同步保持最新状态（不产生额外网络请求）
        self.sync_bridge_state();
    }

    /// 最多 90s 指数退避轮询云顶结算名次（覆盖第 5–8 名提前退局导致战绩延迟出炉的场景）。
    pub async fn poll_match_settlement(
        &self,
        expected_game_id: u64,
        queue_id: u32,
        queue_name: String,
    ) {
        let prev_top_gid = self
            .cached_matches()
            .first()
            .map(|m| m.game_id)
            .unwrap_or(0);
        let schedule = self
            .settlement_backoff_ms
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        let mut matched_record: Option<TftMatchRecord> = None;
        for delay_ms in schedule {
            if !self.config().lcu_read_enabled {
                return;
            }
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if let Ok(records) = self.fetch_recent_matches(10).await {
                let found = if expected_game_id > 0 {
                    records.into_iter().find(|r| r.game_id == expected_game_id)
                } else {
                    records
                        .into_iter()
                        .next()
                        .filter(|r| r.game_id != 0 && r.game_id != prev_top_gid)
                };
                if let Some(rec) = found {
                    matched_record = Some(rec);
                    break;
                }
            }
        }

        let target_comp_name = self.state().target_comp.map(|t| t.name).unwrap_or_default();
        let today = self.state().today;

        if let Some(rec) = matched_record {
            {
                let mut tr = self.tracker.lock().unwrap_or_else(|p| p.into_inner());
                tr.last_settled_game_id = rec.game_id;
            }
            self.emit_event(
                "tft.match_ended",
                json!({
                    "gameId": rec.game_id,
                    "queueId": rec.queue_id,
                    "queueName": rec.queue_name,
                    "placement": rec.placement,
                    "top4": rec.top4,
                    "win": rec.win,
                    "level": rec.level,
                    "durationSeconds": rec.duration_seconds,
                    "traits": rec.traits,
                    "units": rec.units,
                    "augments": rec.augments,
                    "targetCompName": target_comp_name,
                    "todayGames": today.games,
                    "todayTop4": today.top4,
                    "todayWins": today.wins,
                    "todayAvgPlacement": today.avg_placement,
                    "todayStreak": today.streak,
                }),
            );
        } else {
            // 超过 90s 仍未出确切名次（例如掉线或极长加时赛），以 placement=0 如实收尾
            self.emit_event(
                "tft.match_ended",
                json!({
                    "gameId": expected_game_id,
                    "queueId": queue_id,
                    "queueName": queue_name,
                    "placement": 0,
                    "top4": false,
                    "win": false,
                    "level": 0,
                    "durationSeconds": 0,
                    "traits": [],
                    "units": [],
                    "augments": [],
                    "targetCompName": target_comp_name,
                    "todayGames": today.games,
                    "todayTop4": today.top4,
                    "todayWins": today.wins,
                    "todayAvgPlacement": today.avg_placement,
                    "todayStreak": today.streak,
                }),
            );
        }
    }
}

/// 将战绩里的英文单位/羁绊/符文代码翻译为当前赛季资料库的中文名。
fn localize_matches(records: &mut [TftMatchRecord], cat: &TftCatalog) {
    if cat.is_empty() {
        return;
    }
    for rec in records {
        for u in &mut rec.units {
            let three_star = u.ends_with("★★★");
            let base = u.trim_end_matches("★★★");
            let slug = canonical_hero_slug(base);
            if let Some(ch) = cat
                .champions
                .iter()
                .find(|c| canonical_hero_slug(&c.api_name) == slug || c.api_name == base)
            {
                *u = if three_star {
                    format!("{}★★★", ch.name)
                } else {
                    ch.name.clone()
                };
            }
        }
        for t in &mut rec.traits {
            if let Some((num_s, raw_name)) = t.split_once(' ') {
                let norm = crate::fuzzy::normalize(raw_name);
                if let Some(tr) = cat.traits.iter().find(|tr| {
                    crate::fuzzy::normalize(&tr.api_name) == norm
                        || crate::fuzzy::normalize(&tr.name) == norm
                }) {
                    *t = format!("{num_s} {}", tr.name);
                }
            }
        }
        for a in &mut rec.augments {
            let norm = crate::fuzzy::normalize(a);
            if let Some(aug) = cat.augments.iter().find(|aug| {
                crate::fuzzy::normalize(&aug.api_name) == norm
                    || crate::fuzzy::normalize(&aug.name) == norm
            }) {
                *a = aug.name.clone();
            }
        }
    }
}

/// 按本地自然日汇总今日云顶吃分统计。
pub fn compute_today_stats(records: &[TftMatchRecord]) -> TodayStats {
    let today_date = Local::now().date_naive();
    let todays: Vec<&TftMatchRecord> = records
        .iter()
        .filter(|r| {
            if r.game_datetime_ms == 0 {
                return false;
            }
            let secs = (r.game_datetime_ms / 1000) as i64;
            Local
                .timestamp_opt(secs, 0)
                .single()
                .is_some_and(|dt| dt.date_naive() == today_date)
        })
        .collect();

    if todays.is_empty() {
        return TodayStats::default();
    }
    let games = todays.len() as u32;
    let top4 = todays.iter().filter(|r| r.top4).count() as u32;
    let wins = todays.iter().filter(|r| r.win).count() as u32;
    let sum_place: u32 = todays.iter().map(|r| u32::from(r.placement)).sum();
    let avg_placement = ((f64::from(sum_place) / f64::from(games)) * 100.0).round() / 100.0;

    // 连吃分/连老五（records 新到旧排列）
    let mut streak = 0i32;
    if let Some(first) = todays.first() {
        let target_top4 = first.top4;
        for r in &todays {
            if r.top4 == target_top4 {
                streak += if target_top4 { 1 } else { -1 };
            } else {
                break;
            }
        }
    }

    TodayStats {
        games,
        top4,
        wins,
        avg_placement,
        streak,
    }
}

fn target_comp_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("target_comp.json")
}

fn load_target_comp_sync(data_dir: &std::path::Path) -> Option<TargetComp> {
    let raw = std::fs::read_to_string(target_comp_path(data_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_target_comp_sync(data_dir: &std::path::Path, target: Option<&TargetComp>) {
    let _ = std::fs::create_dir_all(data_dir);
    let path = target_comp_path(data_dir);
    match target {
        Some(t) => {
            if let Ok(bytes) = serde_json::to_vec_pretty(t) {
                let _ = std::fs::write(path, bytes);
            }
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}
