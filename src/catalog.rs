//! 动态跨赛季云顶资料库拉取、ETag 磁盘缓存（TTL 6h）与宽松解析器。
//!
//! - 主源：腾讯官方云顶静态 CDN（`chess.js` / `hex.js` / `equip.js` / `race.js` / `job.js` + 动态推导赛季目录的官方阵容 JSON）
//! - 小队规划器真源与兜底：CommunityDragon（`tftchampions-teamplanner.json` + `cdragon/tft/zh_cn.json`）
//! - 代码中绝不硬编码具体赛季编号、棋子表或装备表。

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fuzzy::{canonical_hero_slug, normalize};
use crate::model::{
    Augment, Champion, Comp, CompTrait, CompUnit, Item, PluginConfig, TeamPlannerEntry, TftCatalog,
    TraitBreakpoint, TraitInfo,
};
use crate::team_code;

pub const DEFAULT_TENCENT_BASE: &str = "https://game.gtimg.cn/images/lol/act";
pub const DEFAULT_CDRAGON_BASE: &str = "https://raw.communitydragon.org/latest";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HttpCacheMeta {
    etag: Option<String>,
    last_modified: Option<String>,
    fetched_at_secs: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CatalogDiskCache {
    cached_at_secs: u64,
    catalog: TftCatalog,
}

#[derive(Clone)]
pub struct CatalogFetcher {
    http: reqwest::Client,
    cache_dir: PathBuf,
    tencent_base_override: Option<String>,
    cdragon_base_override: Option<String>,
}

impl CatalogFetcher {
    pub fn new(cache_dir: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(format!("kotone-plugin-tft/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("HTTP 客户端构建应当成功");
        let tencent_base_override = std::env::var("KOTONE_TFT_CDN_BASE")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        let cdragon_base_override = std::env::var("KOTONE_TFT_CDRAGON_BASE")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        Self {
            http,
            cache_dir,
            tencent_base_override,
            cdragon_base_override,
        }
    }

    pub fn with_overrides(
        cache_dir: PathBuf,
        tencent_base: Option<String>,
        cdragon_base: Option<String>,
    ) -> Self {
        let mut f = Self::new(cache_dir);
        f.tencent_base_override = tencent_base.map(|s| s.trim_end_matches('/').to_string());
        f.cdragon_base_override = cdragon_base.map(|s| s.trim_end_matches('/').to_string());
        f
    }

    fn tencent_base(&self, cfg: &PluginConfig) -> String {
        if let Some(ref ov) = self.tencent_base_override {
            return ov.clone();
        }
        if !cfg.custom_cdn_base.is_empty() {
            return cfg.custom_cdn_base.trim_end_matches('/').to_string();
        }
        DEFAULT_TENCENT_BASE.to_string()
    }

    fn cdragon_base(&self) -> String {
        self.cdragon_base_override
            .clone()
            .unwrap_or_else(|| DEFAULT_CDRAGON_BASE.to_string())
    }

    fn catalog_cache_path(&self) -> PathBuf {
        self.cache_dir.join("catalog_cache.json")
    }

    /// 读取磁盘缓存（返回缓存与是否仍在 TTL 内）。
    pub async fn load_disk_cache(&self, ttl_hours: u64) -> Option<(TftCatalog, bool)> {
        let raw = tokio::fs::read_to_string(self.catalog_cache_path())
            .await
            .ok()?;
        let disk: CatalogDiskCache = serde_json::from_str(&raw).ok()?;
        if disk.catalog.is_empty() {
            return None;
        }
        let now = now_secs();
        let ttl_secs = ttl_hours.clamp(1, 24) * 3600;
        let fresh = now.saturating_sub(disk.cached_at_secs) < ttl_secs;
        Some((disk.catalog, fresh))
    }

    async fn save_disk_cache(&self, catalog: &TftCatalog) {
        let _ = tokio::fs::create_dir_all(&self.cache_dir).await;
        let disk = CatalogDiskCache {
            cached_at_secs: now_secs(),
            catalog: catalog.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&disk) {
            let _ = tokio::fs::write(self.catalog_cache_path(), bytes).await;
        }
    }

    /// 带 ETag / Last-Modified 条件请求的文本拉取，304 时自动复用本地原始缓存。
    async fn fetch_cached_text(&self, key: &str, url: &str) -> Result<String, String> {
        let raw_dir = self.cache_dir.join("http");
        let _ = tokio::fs::create_dir_all(&raw_dir).await;
        let meta_path = raw_dir.join(format!("{key}.meta.json"));
        let body_path = raw_dir.join(format!("{key}.body"));

        let prev_meta: Option<HttpCacheMeta> = tokio::fs::read_to_string(&meta_path)
            .await
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        let has_body = tokio::fs::try_exists(&body_path).await.unwrap_or(false);

        let mut req = self.http.get(url);
        if has_body {
            if let Some(ref m) = prev_meta {
                if let Some(ref etag) = m.etag {
                    req = req.header("If-None-Match", etag);
                }
                if let Some(ref lm) = m.last_modified {
                    req = req.header("If-Modified-Since", lm);
                }
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("请求 {url} 失败：{e}"))?;
        let status = resp.status();
        if status.as_u16() == 304 && has_body {
            return tokio::fs::read_to_string(&body_path)
                .await
                .map_err(|e| format!("读取本地缓存 {key} 失败：{e}"));
        }
        if !status.is_success() {
            return Err(format!("请求 {url} 返回状态码 {}", status.as_u16()));
        }

        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let last_modified = resp
            .headers()
            .get("last-modified")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        let text = resp
            .text()
            .await
            .map_err(|e| format!("读取 {url} 响应失败：{e}"))?;

        let new_meta = HttpCacheMeta {
            etag,
            last_modified,
            fetched_at_secs: now_secs(),
        };
        let _ = tokio::fs::write(&body_path, text.as_bytes()).await;
        if let Ok(mbytes) = serde_json::to_vec(&new_meta) {
            let _ = tokio::fs::write(&meta_path, mbytes).await;
        }
        Ok(text)
    }

    /// 刷新赛季资料：支持 TTL 缓存命中、ETag 条件刷新与单源降级。
    pub async fn refresh(
        &self,
        cfg: &PluginConfig,
        force_refresh: bool,
    ) -> Result<TftCatalog, String> {
        if !cfg.meta_data_enabled {
            if let Some((mut cached, _)) = self.load_disk_cache(cfg.cache_ttl_hours).await {
                cached.source = "cache".to_string();
                return Ok(cached);
            }
            return Err("「动态赛季资料库」开关已关闭且本地无缓存".to_string());
        }

        if !force_refresh {
            if let Some((cached, true)) = self.load_disk_cache(cfg.cache_ttl_hours).await {
                return Ok(cached);
            }
        }

        // 先尝试拉取 CommunityDragon 小队规划器真源（体积极小 ~65KB）
        let cdragon_base = self.cdragon_base();
        let tp_url = format!(
            "{cdragon_base}/plugins/rcp-be-lol-game-data/global/default/v1/tftchampions-teamplanner.json"
        );
        let tp_raw = self.fetch_cached_text("teamplanner", &tp_url).await.ok();
        let tp_map = tp_raw
            .as_deref()
            .and_then(|s| parse_teamplanner_json(s).ok())
            .unwrap_or_default();

        let prefer_cdragon = cfg.preferred_source == "cdragon";
        let result = if prefer_cdragon {
            match self.fetch_cdragon_catalog(&cdragon_base, &tp_map).await {
                Ok(cat) => Ok(cat),
                Err(_) => self.fetch_tencent_catalog(cfg, &tp_map).await,
            }
        } else {
            match self.fetch_tencent_catalog(cfg, &tp_map).await {
                Ok(cat) => Ok(cat),
                Err(tencent_err) => {
                    match self.fetch_cdragon_catalog(&cdragon_base, &tp_map).await {
                        Ok(cat) => Ok(cat),
                        Err(cdragon_err) => Err(format!(
                        "腾讯官方源失败（{tencent_err}）；CommunityDragon 兜底失败（{cdragon_err}）"
                    )),
                    }
                }
            }
        };

        match result {
            Ok(cat) => {
                self.save_disk_cache(&cat).await;
                Ok(cat)
            }
            Err(err) => {
                if let Some((mut cached, _)) = self.load_disk_cache(cfg.cache_ttl_hours).await {
                    cached.source = "cache".to_string();
                    return Ok(cached);
                }
                Err(err)
            }
        }
    }

    async fn fetch_tencent_catalog(
        &self,
        cfg: &PluginConfig,
        tp_map: &HashMap<String, Vec<TeamPlannerEntry>>,
    ) -> Result<TftCatalog, String> {
        let base = self.tencent_base(cfg);
        let chess_url = format!("{base}/img/tft/js/chess.js");
        let equip_url = format!("{base}/img/tft/js/equip.js");
        let hex_url = format!("{base}/img/tft/js/hex.js");
        let race_url = format!("{base}/img/tft/js/race.js");
        let job_url = format!("{base}/img/tft/js/job.js");

        let (chess_res, equip_res, hex_res, race_res, job_res) = tokio::join!(
            self.fetch_cached_text("tencent_chess", &chess_url),
            self.fetch_cached_text("tencent_equip", &equip_url),
            self.fetch_cached_text("tencent_hex", &hex_url),
            self.fetch_cached_text("tencent_race", &race_url),
            self.fetch_cached_text("tencent_job", &job_url),
        );

        let chess_txt = chess_res?;
        let equip_txt = equip_res?;
        let hex_txt = hex_res?;
        let race_txt = race_res.unwrap_or_else(|_| r#"{"data":[]}"#.to_string());
        let job_txt = job_res.unwrap_or_else(|_| r#"{"data":[]}"#.to_string());

        // 从 chess.js 动态推导赛季目录（例如 "2026.S19" -> "s19"）
        let season_slug = extract_season_slug_from_json(&chess_txt);
        let mut lineup_txt = None;
        if let Some(ref slug) = season_slug {
            for chan in ["6", "5", "1"] {
                let url = format!(
                    "{base}/tftzlkauto/json/lineupJson/{slug}/{chan}/lineup_detail_total.json"
                );
                if let Ok(txt) = self
                    .fetch_cached_text(&format!("tencent_lineup_{slug}_{chan}"), &url)
                    .await
                {
                    if txt.contains("lineup_list") {
                        lineup_txt = Some(txt);
                        break;
                    }
                }
            }
        }

        parse_tencent_bundle(
            &chess_txt,
            &equip_txt,
            &hex_txt,
            &race_txt,
            &job_txt,
            lineup_txt.as_deref(),
            tp_map,
        )
    }

    async fn fetch_cdragon_catalog(
        &self,
        cdragon_base: &str,
        tp_map: &HashMap<String, Vec<TeamPlannerEntry>>,
    ) -> Result<TftCatalog, String> {
        let url = format!("{cdragon_base}/cdragon/tft/zh_cn.json");
        let txt = self.fetch_cached_text("cdragon_zh_cn", &url).await?;
        parse_cdragon_zh_cn(&txt, tp_map)
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 清理 HTML 标签与游戏内图标占位符（如 `<br>`、`<row>`、`%i:scaleAP%`、`@ModifiedDamage@`）。
pub fn clean_game_text(raw: &str) -> String {
    let mut s = raw
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</row>", "\n");

    // 去掉 HTML 尖括号标签
    let mut no_tags = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }
    s = no_tags;

    // 去掉 `%i:...%` 图标占位符
    let mut cleaned = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(start) = rest.find("%i:") {
        cleaned.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        if let Some(end) = after.find('%') {
            rest = &after[end + 1..];
        } else {
            rest = after;
            break;
        }
    }
    cleaned.push_str(rest);

    // 合并多余空行
    cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 从 `2026.S19` / `S18` / `TFTSet19` 提取小写赛季路径段 `s19` 与标准 `TFTSet19`。
pub fn extract_season_number(season_str: &str) -> Option<u32> {
    let bytes = season_str.as_bytes();
    for i in 0..bytes.len() {
        let c = bytes[i] as char;
        if c == 'S' || c == 's' {
            // 检查 S19 或 Set19
            let mut j = i + 1;
            if season_str[j..].len() >= 2 && season_str[j..j + 2].eq_ignore_ascii_case("et") {
                j += 2;
            }
            let start = j;
            while j < bytes.len() && (bytes[j] as char).is_ascii_digit() {
                j += 1;
            }
            if j > start {
                if let Ok(num) = season_str[start..j].parse::<u32>() {
                    if num > 0 && num < 1000 {
                        return Some(num);
                    }
                }
            }
        }
    }
    None
}

fn extract_season_slug_from_json(chess_txt: &str) -> Option<String> {
    let v: Value = serde_json::from_str(chess_txt).ok()?;
    let season = v.get("season").and_then(Value::as_str)?;
    extract_season_number(season).map(|n| format!("s{n}"))
}

/// 解析 CommunityDragon `tftchampions-teamplanner.json`。
pub fn parse_teamplanner_json(raw: &str) -> Result<HashMap<String, Vec<TeamPlannerEntry>>, String> {
    let root: Value =
        serde_json::from_str(raw).map_err(|e| format!("解析 teamplanner 失败：{e}"))?;
    let Some(obj) = root.as_object() else {
        return Err("teamplanner 顶层不是 JSON 对象".to_string());
    };
    let mut out = HashMap::new();
    for (set_key, val) in obj {
        let Some(arr) = val.as_array() else {
            continue;
        };
        let mut entries = Vec::new();
        for item in arr {
            let character_id = item
                .get("character_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let display_name = item
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let code = item
                .get("team_planner_code")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            if character_id.is_empty() || code == 0 {
                continue;
            }
            let tier = item.get("tier").and_then(Value::as_u64).unwrap_or(1) as u8;
            let traits = item
                .get("traits")
                .and_then(Value::as_array)
                .map(|ts| {
                    ts.iter()
                        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            entries.push(TeamPlannerEntry {
                set_key: set_key.clone(),
                character_id,
                display_name,
                tier,
                team_planner_code: code,
                traits,
            });
        }
        if !entries.is_empty() {
            out.insert(set_key.clone(), entries);
        }
    }
    Ok(out)
}

/// 从 `tp_map` 中选择与 `target_set_id` 最匹配（否则按数字最大）的 set 条目。
fn select_team_planner_entries(
    tp_map: &HashMap<String, Vec<TeamPlannerEntry>>,
    target_set_id: &str,
) -> (String, Vec<TeamPlannerEntry>) {
    if tp_map.is_empty() {
        return (target_set_id.to_string(), Vec::new());
    }
    if let Some(entries) = tp_map.get(target_set_id) {
        return (target_set_id.to_string(), entries.clone());
    }
    // 按集合编号大小挑最新赛季（不硬编码）
    let mut best_key = String::new();
    let mut best_num = 0u32;
    for key in tp_map.keys() {
        let num = extract_season_number(key).unwrap_or(0);
        if num > best_num || (num == best_num && key > &best_key) {
            best_num = num;
            best_key = key.clone();
        }
    }
    let entries = tp_map.get(&best_key).cloned().unwrap_or_default();
    (best_key, entries)
}

fn json_str(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn json_array_or_map_values(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(map) => map.values().collect(),
        _ => Vec::new(),
    }
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split([',', '，', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// 解析腾讯官方静态资料包（`chess.js` + `equip.js` + `hex.js` + `race.js` + `job.js` + 可选 `lineup_detail_total.json`）。
pub fn parse_tencent_bundle(
    chess_txt: &str,
    equip_txt: &str,
    hex_txt: &str,
    race_txt: &str,
    job_txt: &str,
    lineup_txt: Option<&str>,
    tp_map: &HashMap<String, Vec<TeamPlannerEntry>>,
) -> Result<TftCatalog, String> {
    let chess_json: Value =
        serde_json::from_str(chess_txt).map_err(|e| format!("解析 chess.js 失败：{e}"))?;
    let equip_json: Value =
        serde_json::from_str(equip_txt).map_err(|e| format!("解析 equip.js 失败：{e}"))?;
    let hex_json: Value =
        serde_json::from_str(hex_txt).map_err(|e| format!("解析 hex.js 失败：{e}"))?;
    let race_json: Value =
        serde_json::from_str(race_txt).unwrap_or_else(|_| serde_json::json!({"data":[]}));
    let job_json: Value =
        serde_json::from_str(job_txt).unwrap_or_else(|_| serde_json::json!({"data":[]}));

    let patch = json_str(&chess_json, "version");
    let season = json_str(&chess_json, "season");
    let set_id = extract_season_number(&season)
        .map(|n| format!("TFTSet{n}"))
        .unwrap_or_else(|| {
            if season.is_empty() {
                "TFTSetCurrent".to_string()
            } else {
                season.clone()
            }
        });

    let (tp_set_key, tp_entries) = select_team_planner_entries(tp_map, &set_id);
    let mut tp_by_slug: HashMap<String, u32> = HashMap::new();
    for e in &tp_entries {
        let slug = canonical_hero_slug(&e.character_id);
        if !slug.is_empty() {
            tp_by_slug.insert(slug, e.team_planner_code);
        }
    }

    // 1. 解析装备（先建立散件/装备查找索引）
    let equip_rows = chess_or_data_rows(&equip_json);
    let mut equip_lookup: HashMap<String, String> = HashMap::new();
    let mut raw_items = Vec::new();
    for row in &equip_rows {
        let id = json_str(row, "equipId");
        let name = json_str(row, "name");
        if name.is_empty() {
            continue;
        }
        let api_name = json_str(row, "englishName");
        if !id.is_empty() {
            equip_lookup.insert(id.clone(), name.clone());
        }
        if !api_name.is_empty() {
            equip_lookup.insert(api_name.clone(), name.clone());
            equip_lookup.insert(normalize(&api_name), name.clone());
        }
        raw_items.push(*row);
    }

    let mut items = Vec::new();
    for row in raw_items {
        let id = json_str(row, "equipId");
        let api_name = json_str(row, "englishName");
        let name = json_str(row, "name");
        let type_str = json_str(row, "type");
        let formula_ids = split_csv(&json_str(row, "formula"));
        let formula: Vec<String> = formula_ids
            .iter()
            .map(|fid| {
                equip_lookup
                    .get(fid)
                    .or_else(|| equip_lookup.get(&normalize(fid)))
                    .cloned()
                    .unwrap_or_else(|| fid.clone())
            })
            .collect();
        let job_id = json_str(row, "jobId");
        let race_id = json_str(row, "raceId");
        let is_emblem = name.contains("纹章")
            || api_name.to_ascii_lowercase().contains("emblem")
            || (!job_id.is_empty() && job_id != "0")
            || (!race_id.is_empty() && race_id != "0");

        let kind = match type_str.as_str() {
            "1" => "component",
            "2" if is_emblem => "emblem",
            "2" => "completed",
            "3" => "radiant",
            "4" | "5" | "6" => "artifact",
            "9" => "support",
            _ if is_emblem => "emblem",
            _ if formula.len() == 2 => "completed",
            _ => "other",
        }
        .to_string();

        let trait_hint = if !job_id.is_empty() && job_id != "0" {
            Some(job_id)
        } else if !race_id.is_empty() && race_id != "0" {
            Some(race_id)
        } else if name.ends_with("纹章") {
            Some(name.trim_end_matches("纹章").to_string())
        } else {
            None
        };

        items.push(Item {
            id,
            api_name,
            name,
            kind,
            effect: clean_game_text(&json_str(row, "effect")),
            formula,
            formula_ids,
            trait_name: trait_hint,
            keywords: json_str(row, "keywords"),
        });
    }

    // 2. 解析羁绊（race + job）
    let mut traits = Vec::new();
    let mut trait_name_by_code: HashMap<String, String> = HashMap::new();
    for (cat, json) in [("race", &race_json), ("job", &job_json)] {
        for row in chess_or_data_rows(json) {
            let id = {
                let tid = json_str(row, "traitId");
                if !tid.is_empty() {
                    tid
                } else if cat == "race" {
                    json_str(row, "raceId")
                } else {
                    json_str(row, "jobId")
                }
            };
            let api_name = json_str(row, "characterid");
            let name = json_str(row, "name");
            if name.is_empty() {
                continue;
            }
            if !id.is_empty() {
                trait_name_by_code.insert(id.clone(), name.clone());
            }
            if !api_name.is_empty() {
                trait_name_by_code.insert(api_name.clone(), name.clone());
                trait_name_by_code.insert(normalize(&api_name), name.clone());
            }

            let mut bp_map: BTreeMap<u32, String> = BTreeMap::new();
            if let Some(level_obj) = row.get("level").and_then(Value::as_object) {
                for (k, v) in level_obj {
                    if let Ok(cnt) = k.parse::<u32>() {
                        let txt = v.as_str().map(clean_game_text).unwrap_or_default();
                        bp_map.insert(cnt, txt);
                    }
                }
            }
            let breakpoints = bp_map
                .into_iter()
                .map(|(count, effect)| TraitBreakpoint { count, effect })
                .collect();

            // 匹配可合成或专属转职纹章
            let emblem = items.iter().find(|it| {
                it.kind == "emblem"
                    && (it.name == format!("{name}纹章")
                        || it.trait_name.as_deref() == Some(api_name.as_str())
                        || it.trait_name.as_deref() == Some(id.as_str())
                        || it.trait_name.as_deref() == Some(name.as_str()))
            });

            traits.push(TraitInfo {
                id,
                api_name,
                name,
                category: cat.to_string(),
                description: clean_game_text(&json_str(row, "introduce")),
                breakpoints,
                champions: Vec::new(),
                emblem_name: emblem.map(|e| e.name.clone()),
                emblem_formula: emblem.map(|e| e.formula.clone()).unwrap_or_default(),
            });
        }
    }

    // 3. 解析弈子
    let mut champions = Vec::new();
    let mut champ_by_api: HashMap<String, usize> = HashMap::new();
    let mut champ_by_slug: HashMap<String, usize> = HashMap::new();
    for row in chess_or_data_rows(&chess_json) {
        let name = json_str(row, "displayName");
        let fallback_title = json_str(row, "title");
        let display_name = if !name.is_empty() {
            name
        } else {
            fallback_title.clone()
        };
        if display_name.is_empty() {
            continue;
        }
        let price = json_str(row, "price").parse::<u8>().unwrap_or(0);
        if price == 0 {
            continue; // 过滤召唤物/非商店棋子
        }
        let id = json_str(row, "chessId");
        let api_name = {
            let en = json_str(row, "hero_EN_name");
            if !en.is_empty() {
                en
            } else {
                json_str(row, "name")
            }
        };
        let mut trait_names = split_csv(&json_str(row, "races"));
        trait_names.extend(split_csv(&json_str(row, "jobs")));
        let mut trait_ids = split_csv(&json_str(row, "raceIds"));
        trait_ids.extend(split_csv(&json_str(row, "jobIds")));
        if trait_names.is_empty() {
            for tid in &trait_ids {
                if let Some(tn) = trait_name_by_code
                    .get(tid)
                    .or_else(|| trait_name_by_code.get(&normalize(tid)))
                {
                    trait_names.push(tn.clone());
                }
            }
        }

        let rec_items: Vec<String> = split_csv(&json_str(row, "recEquip"))
            .into_iter()
            .map(|rid| {
                equip_lookup
                    .get(&rid)
                    .or_else(|| equip_lookup.get(&normalize(&rid)))
                    .cloned()
                    .unwrap_or(rid)
            })
            .collect();

        let slug = canonical_hero_slug(&api_name);
        let tp_code = tp_by_slug.get(&slug).copied();

        let idx = champions.len();
        if !api_name.is_empty() {
            champ_by_api.insert(api_name.clone(), idx);
            champ_by_api.insert(normalize(&api_name), idx);
        }
        if !id.is_empty() {
            champ_by_api.insert(id.clone(), idx);
        }
        if !slug.is_empty() {
            champ_by_slug.entry(slug).or_insert(idx);
        }

        champions.push(Champion {
            id,
            api_name,
            name: display_name,
            title: fallback_title,
            cost: price,
            traits: trait_names,
            trait_ids,
            role: json_str(row, "chessRole"),
            skill_name: json_str(row, "skillName"),
            skill_desc: clean_game_text(&json_str(row, "skillIntroduce")),
            rec_items,
            team_planner_code: tp_code,
        });
    }

    // 回填每个羁绊包含的弈子（按费用升序）
    for tr in &mut traits {
        let mut members: Vec<(u8, String)> = champions
            .iter()
            .filter(|c| {
                c.traits.iter().any(|tn| tn == &tr.name)
                    || (!tr.api_name.is_empty()
                        && c.trait_ids.iter().any(|tid| tid == &tr.api_name))
            })
            .map(|c| (c.cost, c.name.clone()))
            .collect();
        members.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        members.dedup_by(|a, b| a.1 == b.1);
        tr.champions = members.into_iter().map(|(_, n)| n).collect();
    }

    // 4. 解析强化符文（hex.js 的 data 是对象映射或数组）
    let mut augments = Vec::new();
    let mut aug_by_code: HashMap<String, String> = HashMap::new();
    for row in chess_or_data_rows(&hex_json) {
        let name = json_str(row, "name");
        if name.is_empty() {
            continue;
        }
        let id = {
            let hid = json_str(row, "hexId");
            if !hid.is_empty() {
                hid
            } else {
                json_str(row, "id")
            }
        };
        let api_name = json_str(row, "augments");
        let tier_rarity = match json_str(row, "type").as_str() {
            "1" => "silver",
            "2" => "gold",
            "3" => "prismatic",
            _ => "unknown",
        }
        .to_string();
        let desc = clean_game_text(&json_str(row, "description"));
        let trait_hint = json_str(row, "fetterId");

        if !id.is_empty() {
            aug_by_code.insert(id.clone(), name.clone());
        }
        if !api_name.is_empty() {
            aug_by_code.insert(api_name.clone(), name.clone());
            aug_by_code.insert(normalize(&api_name), name.clone());
        }

        augments.push(Augment {
            id,
            api_name,
            name,
            tier_rarity,
            description: desc,
            trait_hint,
        });
    }

    // 5. 解析官方主流阵容 JSON
    let mut comps = Vec::new();
    if let Some(lt) = lineup_txt {
        if let Ok(lineup_json) = serde_json::from_str::<Value>(lt) {
            if let Some(list) = lineup_json.get("lineup_list").and_then(Value::as_array) {
                for item in list {
                    if let Some(comp) = parse_tencent_lineup_item(
                        item,
                        &champions,
                        &champ_by_api,
                        &champ_by_slug,
                        &equip_lookup,
                        &aug_by_code,
                        &tp_set_key,
                    ) {
                        comps.push(comp);
                    }
                }
            }
        }
    }

    // 按评级（SS > S > A > B）排序
    comps.sort_by_key(|c| tier_rank(&c.tier));

    // 用主流阵容反哺弈子的推荐三件套（当 chess.js 的 recEquip 为空时）
    let mut rec_from_comps: HashMap<String, Vec<String>> = HashMap::new();
    for comp in &comps {
        for u in &comp.units {
            if !u.items.is_empty() && !rec_from_comps.contains_key(&u.name) {
                rec_from_comps.insert(u.name.clone(), u.items.clone());
            }
        }
    }
    for ch in &mut champions {
        if ch.rec_items.is_empty() {
            if let Some(items_rec) = rec_from_comps.get(&ch.name) {
                ch.rec_items = items_rec.clone();
            }
        }
    }

    Ok(TftCatalog {
        set_id,
        season,
        patch,
        source: "tencent".to_string(),
        fetched_at: chrono::Utc::now().to_rfc3339(),
        champions,
        items,
        augments,
        traits,
        comps,
        team_planner: tp_entries,
        team_planner_set_key: tp_set_key,
    })
}

fn chess_or_data_rows(root: &Value) -> Vec<&Value> {
    if let Some(data) = root.get("data") {
        json_array_or_map_values(data)
    } else {
        json_array_or_map_values(root)
    }
}

fn tier_rank(tier: &str) -> u8 {
    match tier.to_ascii_uppercase().as_str() {
        "SS" | "S+" => 0,
        "S" => 1,
        "A+" | "A" => 2,
        "B" => 3,
        _ => 4,
    }
}

fn parse_tencent_lineup_item(
    item: &Value,
    champions: &[Champion],
    champ_by_api: &HashMap<String, usize>,
    champ_by_slug: &HashMap<String, usize>,
    equip_lookup: &HashMap<String, String>,
    aug_by_code: &HashMap<String, String>,
    tp_set_key: &str,
) -> Option<Comp> {
    let id = json_str(item, "id");
    let tier = {
        let q = json_str(item, "quality");
        if q.is_empty() {
            "A".to_string()
        } else {
            q
        }
    };
    let detail_str = item.get("detail").and_then(Value::as_str)?;
    let detail: Value = serde_json::from_str(detail_str).ok()?;

    let name = json_str(&detail, "line_name");
    if name.is_empty() {
        return None;
    }

    let target_level = detail.get("needLevel").and_then(Value::as_u64).unwrap_or(8) as u8;
    let level3_set: Vec<String> = split_csv(&json_str(&detail, "level_3_heros"));

    let mut units = Vec::new();
    let mut carry_name = String::new();
    let mut carry_items = Vec::new();
    let mut planner_codes = Vec::new();

    if let Some(locs) = detail.get("hero_location").and_then(Value::as_array) {
        for loc in locs {
            let hero_id = json_str(loc, "hero_id");
            if hero_id.is_empty() {
                continue;
            }
            let slug = canonical_hero_slug(&hero_id);
            let champ_opt = champ_by_api
                .get(&hero_id)
                .or_else(|| champ_by_api.get(&normalize(&hero_id)))
                .or_else(|| champ_by_slug.get(&slug))
                .and_then(|&idx| champions.get(idx));

            let unit_name = champ_opt
                .map(|c| c.name.clone())
                .unwrap_or_else(|| hero_id.clone());
            let cost = champ_opt.map(|c| c.cost).unwrap_or(1);
            let tp_code = champ_opt.and_then(|c| c.team_planner_code);
            if let Some(code) = tp_code {
                if !planner_codes.contains(&code)
                    && planner_codes.len() < team_code::TEAM_PLANNER_SLOTS
                {
                    planner_codes.push(code);
                }
            }

            let is_carry = loc
                .get("is_carry_hero")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let three_star = loc.get("numStar").and_then(Value::as_u64).unwrap_or(1) >= 3
                || level3_set.iter().any(|h| h == &hero_id);
            let items_vec: Vec<String> = split_csv(&json_str(loc, "equipment_id"))
                .into_iter()
                .map(|eid| {
                    equip_lookup
                        .get(&eid)
                        .or_else(|| equip_lookup.get(&normalize(&eid)))
                        .cloned()
                        .unwrap_or(eid)
                })
                .collect();

            if is_carry || (carry_name.is_empty() && !items_vec.is_empty()) {
                carry_name = unit_name.clone();
                if !items_vec.is_empty() {
                    carry_items = items_vec.clone();
                }
            }

            units.push(CompUnit {
                api_name: hero_id,
                name: unit_name,
                cost,
                is_carry,
                three_star,
                items: items_vec,
                position: json_str(loc, "location"),
                team_planner_code: tp_code,
            });
        }
    }

    // 主 C 备选装备
    let mut backup_items = Vec::new();
    if let Some(rep) = detail.get("carry_hero_equip_replace") {
        if carry_items.is_empty() {
            for eid in split_csv(&json_str(rep, "main")) {
                let n = equip_lookup
                    .get(&eid)
                    .or_else(|| equip_lookup.get(&normalize(&eid)))
                    .cloned()
                    .unwrap_or(eid);
                carry_items.push(n);
            }
        }
        for eid in split_csv(&json_str(rep, "backup")) {
            let n = equip_lookup
                .get(&eid)
                .or_else(|| equip_lookup.get(&normalize(&eid)))
                .cloned()
                .unwrap_or(eid);
            backup_items.push(n);
        }
    }

    if carry_name.is_empty() {
        if let Some(u) = units.iter().max_by_key(|u| u.cost) {
            carry_name = u.name.clone();
        }
    }

    // 优先散件
    let priority_components: Vec<String> = split_csv(&json_str(&detail, "equipment_order"))
        .into_iter()
        .map(|cid| {
            equip_lookup
                .get(&cid)
                .or_else(|| equip_lookup.get(&normalize(&cid)))
                .cloned()
                .unwrap_or(cid)
        })
        .collect();

    // 羁绊
    let mut traits = Vec::new();
    if let Some(contacts) = detail.get("contact").and_then(Value::as_array) {
        for c in contacts {
            let tname = json_str(c, "name");
            let num = c.get("num").and_then(Value::as_u64).unwrap_or(0) as u32;
            if !tname.is_empty() && num > 0 {
                traits.push(CompTrait {
                    name: tname,
                    count: num,
                });
            }
        }
    }
    traits.sort_by_key(|a| std::cmp::Reverse(a.count));

    // 推荐强化符文
    let mut recommended_augments = Vec::new();
    let mut replace_augments = Vec::new();
    if let Some(hb) = detail.get("hexbuff") {
        for code in split_csv(&json_str(hb, "recomm")) {
            let n = aug_by_code
                .get(&code)
                .or_else(|| aug_by_code.get(&normalize(&code)))
                .cloned()
                .unwrap_or(code);
            recommended_augments.push(n);
        }
        for code in split_csv(&json_str(hb, "replace")) {
            let n = aug_by_code
                .get(&code)
                .or_else(|| aug_by_code.get(&normalize(&code)))
                .cloned()
                .unwrap_or(code);
            replace_augments.push(n);
        }
    }

    // 推断节奏
    let has_low_cost_3star = units.iter().any(|u| u.three_star && u.cost <= 3);
    let tempo = if target_level <= 7 || has_low_cost_3star {
        "reroll"
    } else if target_level >= 9 || name.contains("95") || name.contains("九五") {
        "fast9"
    } else {
        "fast8"
    }
    .to_string();

    let team_code = if planner_codes.is_empty() {
        String::new()
    } else {
        team_code::encode_v2(&planner_codes, tp_set_key)
    };

    Some(Comp {
        id: if id.is_empty() { name.clone() } else { id },
        name,
        tier,
        tempo,
        target_level,
        units,
        traits,
        carry_name,
        carry_items,
        backup_items,
        priority_components,
        recommended_augments,
        replace_augments,
        early_tip: clean_game_text(&json_str(&detail, "early_info")),
        roll_tip: clean_game_text(&json_str(&detail, "d_time")),
        item_tip: clean_game_text(&json_str(&detail, "equipment_info")),
        position_tip: clean_game_text(&json_str(&detail, "location_info")),
        team_code,
    })
}

/// 兜底解析 CommunityDragon `cdragon/tft/zh_cn.json`（当腾讯 CDN 不可达时自动降级）。
pub fn parse_cdragon_zh_cn(
    raw: &str,
    tp_map: &HashMap<String, Vec<TeamPlannerEntry>>,
) -> Result<TftCatalog, String> {
    let root: Value =
        serde_json::from_str(raw).map_err(|e| format!("解析 CDragon zh_cn.json 失败：{e}"))?;

    // 动态挑选最新主赛季（数字最大的 setData / sets 项）
    let mut best_set_num = 0u32;
    let mut best_set_obj: Option<&Value> = None;

    if let Some(set_data) = root.get("setData").and_then(Value::as_array) {
        for s in set_data {
            let num = s.get("number").and_then(Value::as_u64).unwrap_or(0) as u32;
            let mutator = json_str(s, "mutator");
            // 优先标准主赛季（mutator 与 TFTSet{N} 一致，而非活动子模式）
            let is_main =
                mutator.eq_ignore_ascii_case(&format!("TFTSet{num}")) || mutator.is_empty();
            if num > best_set_num || (num == best_set_num && is_main) {
                best_set_num = num;
                best_set_obj = Some(s);
            }
        }
    } else if let Some(sets) = root.get("sets").and_then(Value::as_object) {
        for (k, s) in sets {
            let num = k.parse::<u32>().unwrap_or(0);
            if num > best_set_num {
                best_set_num = num;
                best_set_obj = Some(s);
            }
        }
    }

    let Some(set_obj) = best_set_obj else {
        return Err("CDragon zh_cn.json 中未找到任何赛季数据".to_string());
    };

    let set_id = if best_set_num > 0 {
        format!("TFTSet{best_set_num}")
    } else {
        "TFTSetCurrent".to_string()
    };
    let (tp_set_key, tp_entries) = select_team_planner_entries(tp_map, &set_id);
    let mut tp_by_slug: HashMap<String, u32> = HashMap::new();
    for e in &tp_entries {
        tp_by_slug.insert(canonical_hero_slug(&e.character_id), e.team_planner_code);
    }

    let mut champions = Vec::new();
    if let Some(arr) = set_obj.get("champions").and_then(Value::as_array) {
        for c in arr {
            let name = json_str(c, "name");
            let cost = c.get("cost").and_then(Value::as_u64).unwrap_or(0) as u8;
            if name.is_empty() || cost == 0 || cost > 7 {
                continue;
            }
            let api_name = json_str(c, "apiName");
            let traits = c
                .get("traits")
                .and_then(Value::as_array)
                .map(|ts| {
                    ts.iter()
                        .filter_map(|t| t.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let skill_name = c
                .pointer("/ability/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let skill_desc = c
                .pointer("/ability/desc")
                .and_then(Value::as_str)
                .map(clean_game_text)
                .unwrap_or_default();
            let slug = canonical_hero_slug(&api_name);
            let tp_code = tp_by_slug.get(&slug).copied();

            champions.push(Champion {
                id: api_name.clone(),
                api_name,
                name,
                title: String::new(),
                cost,
                traits,
                trait_ids: Vec::new(),
                role: json_str(c, "role"),
                skill_name,
                skill_desc,
                rec_items: Vec::new(),
                team_planner_code: tp_code,
            });
        }
    }

    let mut traits = Vec::new();
    if let Some(arr) = set_obj.get("traits").and_then(Value::as_array) {
        for t in arr {
            let name = json_str(t, "name");
            if name.is_empty() {
                continue;
            }
            let api_name = json_str(t, "apiName");
            let breakpoints = t
                .get("effects")
                .and_then(Value::as_array)
                .map(|effs| {
                    effs.iter()
                        .filter_map(|e| {
                            let cnt = e.get("minUnits").and_then(Value::as_u64)? as u32;
                            Some(TraitBreakpoint {
                                count: cnt,
                                effect: format!("({cnt}) 激活羁绊阶段"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let members: Vec<String> = champions
                .iter()
                .filter(|c| c.traits.iter().any(|tn| tn == &name))
                .map(|c| c.name.clone())
                .collect();
            traits.push(TraitInfo {
                id: api_name.clone(),
                api_name,
                name,
                category: "trait".to_string(),
                description: clean_game_text(&json_str(t, "desc")),
                breakpoints,
                champions: members,
                emblem_name: None,
                emblem_formula: Vec::new(),
            });
        }
    }

    let mut items = Vec::new();
    let mut augments = Vec::new();
    let mut item_name_by_api: HashMap<String, String> = HashMap::new();
    if let Some(arr) = root.get("items").and_then(Value::as_array) {
        for it in arr {
            let api = json_str(it, "apiName");
            let name = json_str(it, "name");
            if !api.is_empty() && !name.is_empty() {
                item_name_by_api.insert(api, name);
            }
        }
        for it in arr {
            let api = json_str(it, "apiName");
            let name = json_str(it, "name");
            if name.is_empty() {
                continue;
            }
            let desc = clean_game_text(&json_str(it, "desc"));
            if api.to_ascii_lowercase().contains("augment") {
                let tier_rarity = if api.contains("Tier1") || api.ends_with('1') {
                    "silver"
                } else if api.contains("Tier3") || api.ends_with('3') {
                    "prismatic"
                } else {
                    "gold"
                }
                .to_string();
                augments.push(Augment {
                    id: api.clone(),
                    api_name: api,
                    name,
                    tier_rarity,
                    description: desc,
                    trait_hint: String::new(),
                });
            } else if api.contains("Item_") || api.contains("Component_") {
                let comp_ids: Vec<String> = it
                    .get("composition")
                    .and_then(Value::as_array)
                    .map(|cs| {
                        cs.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let formula: Vec<String> = comp_ids
                    .iter()
                    .map(|cid| {
                        item_name_by_api
                            .get(cid)
                            .cloned()
                            .unwrap_or_else(|| cid.clone())
                    })
                    .collect();
                let kind = if comp_ids.is_empty()
                    && (api.contains("BFSword")
                        || api.contains("RecurveBow")
                        || api.contains("NeedlesslyLargeRod")
                        || api.contains("TearOfTheGoddess")
                        || api.contains("ChainVest")
                        || api.contains("NegatronCloak")
                        || api.contains("GiantsBelt")
                        || api.contains("SparringGloves")
                        || api.contains("Spatula")
                        || api.contains("FryingPan"))
                {
                    "component"
                } else if name.contains("纹章") || api.contains("Emblem") {
                    "emblem"
                } else if formula.len() == 2 {
                    "completed"
                } else {
                    "other"
                }
                .to_string();
                items.push(Item {
                    id: api.clone(),
                    api_name: api,
                    name,
                    kind,
                    effect: desc,
                    formula,
                    formula_ids: comp_ids,
                    trait_name: None,
                    keywords: String::new(),
                });
            }
        }
    }

    Ok(TftCatalog {
        set_id: set_id.clone(),
        season: format!("S{best_set_num}"),
        patch: "latest".to_string(),
        source: "cdragon".to_string(),
        fetched_at: chrono::Utc::now().to_rfc3339(),
        champions,
        items,
        augments,
        traits,
        comps: Vec::new(),
        team_planner: tp_entries,
        team_planner_set_key: tp_set_key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_season_number_dynamically() {
        assert_eq!(extract_season_number("2026.S19"), Some(19));
        assert_eq!(extract_season_number("TFTSet18"), Some(18));
        assert_eq!(extract_season_number("s20"), Some(20));
        assert_eq!(extract_season_number("no-number"), None);
    }

    #[test]
    fn parses_tencent_bundle_and_generates_team_code() {
        let chess = r#"{"version":"16.24","season":"2026.S19","data":[
            {"chessId":"1","displayName":"阿狸","hero_EN_name":"DA_19_Ahri","price":"4","races":"K/DA","jobs":"法师","raceIds":"DA_KDA19","jobIds":"DA_Arcanist19","skillName":"星火","skillIntroduce":"造成<br>魔法伤害","chessRole":"魔法术师","recEquip":""},
            {"chessId":"2","displayName":"泽丽","hero_EN_name":"DA_19_Zeri","price":"5","races":"电子舞曲","jobs":"迅击鼓手","raceIds":"DA_EDM19","jobIds":"DA_Swift19","skillName":"超载","skillIntroduce":"射出闪电","chessRole":"物理输出","recEquip":""}
        ]}"#;
        let equip = r#"{"version":"16.24","season":"2026.S19","data":[
            {"equipId":"101","type":"1","name":"暴风大剑","englishName":"DA_Component_BFSword","effect":"+10攻击","formula":""},
            {"equipId":"102","type":"1","name":"无用大棒","englishName":"DA_Component_NeedlesslyLargeRod","effect":"+10法强","formula":""},
            {"equipId":"103","type":"1","name":"女神之泪","englishName":"DA_Component_TearOfTheGoddess","effect":"+15法力","formula":""},
            {"equipId":"104","type":"1","name":"金锅锅","englishName":"DA_Component_FryingPan","effect":"合成纹章","formula":""},
            {"equipId":"201","type":"2","name":"朔极之矛","englishName":"DA_SpearOfShojin","effect":"普攻回蓝","formula":"DA_Component_BFSword,DA_Component_TearOfTheGoddess"},
            {"equipId":"202","type":"2","name":"法师纹章","englishName":"DA_Arcanist19_Emblem","effect":"获得法师羁绊","formula":"DA_Component_FryingPan,DA_Component_NeedlesslyLargeRod","jobId":"DA_Arcanist19","raceId":"0"}
        ]}"#;
        let hex = r#"{"version":"16.24","season":"2026.S19","data":{
            "1":{"id":"1","hexId":"9001","type":"2","name":"高级贷款","augments":"DA_AdvancedLoan","description":"获得24金币"}
        }}"#;
        let race = r#"{"data":[{"raceId":"10","name":"K/DA","characterid":"DA_KDA19","introduce":"星光舞台","level":{"3":"<row>(3) +10% %i:scaleAP%</row>"}}]}"#;
        let job = r#"{"data":[{"jobId":"20","name":"法师","characterid":"DA_Arcanist19","introduce":"法术加成","level":{"2":"(2) +20%法强"}}]}"#;
        let detail_obj = serde_json::json!({
            "line_name": "【测试九五】法师泽丽",
            "needLevel": 9,
            "equipment_order": "DA_Component_BFSword,DA_Component_TearOfTheGoddess",
            "hexbuff": { "recomm": "DA_AdvancedLoan", "replace": "" },
            "contact": [{"name": "法师", "num": 2}],
            "hero_location": [
                {"hero_id": "DA_Ahri19", "equipment_id": "DA_SpearOfShojin", "location": "4,1", "numStar": 2, "is_carry_hero": true},
                {"hero_id": "DA_Zeri19", "equipment_id": "", "location": "4,7", "numStar": 2, "is_carry_hero": false}
            ],
            "early_info": "前期连胜过渡",
            "d_time": "九级大搜",
            "equipment_info": "优先青龙刀",
            "location_info": "主C沉底"
        });
        let lineup = serde_json::json!({
            "lineup_list": [{
                "id": "10001",
                "quality": "SS",
                "detail": detail_obj.to_string()
            }]
        })
        .to_string();

        let tp_raw = r#"{"TFTSet19":[
            {"character_id":"TFT19_Ahri","display_name":"Ahri","tier":4,"team_planner_code":18,"traits":[]},
            {"character_id":"TFT19_Zeri","display_name":"Zeri","tier":5,"team_planner_code":42,"traits":[]}
        ]}"#;
        let tp_map = parse_teamplanner_json(tp_raw).unwrap();

        let cat =
            parse_tencent_bundle(chess, equip, hex, race, job, Some(&lineup), &tp_map).unwrap();
        assert_eq!(cat.set_id, "TFTSet19");
        assert_eq!(cat.patch, "16.24");
        assert_eq!(cat.champions.len(), 2);
        assert_eq!(cat.comps.len(), 1);
        let comp = &cat.comps[0];
        assert_eq!(comp.tempo, "fast9");
        assert_eq!(comp.carry_name, "阿狸");
        assert_eq!(comp.carry_items, vec!["朔极之矛"]);
        assert_eq!(comp.priority_components, vec!["暴风大剑", "女神之泪"]);
        assert_eq!(comp.recommended_augments, vec!["高级贷款"]);
        let decoded = team_code::decode_team_code(&comp.team_code).unwrap();
        assert_eq!(decoded.codes, vec![18, 42]);
        assert_eq!(decoded.set_key, "TFTSet19");

        let mage = cat.traits.iter().find(|t| t.name == "法师").unwrap();
        assert_eq!(mage.emblem_name.as_deref(), Some("法师纹章"));
        assert_eq!(mage.emblem_formula, vec!["金锅锅", "无用大棒"]);
    }

    #[test]
    fn cleans_game_markup() {
        let cleaned =
            clean_game_text("<row>(2) 12% %i:scaleAP%，【法师】获得25% %i:scaleAP%</row><br>换行");
        assert_eq!(cleaned, "(2) 12% ，【法师】获得25%\n换行");
    }
}
