//! 本机英雄联盟客户端 LCU 连接（仅限 127.0.0.1）：
//! - 从 `LeagueClientUx.exe` 命令行读取端口与访问口令（口令绝不打印或写入日志）
//! - 通过 LCU WAMP WebSocket 订阅 `lol-gameflow` 与 `lol-tft-team-planner`（零轮询风暴）
//! - 只读获取云顶战绩历史 `GET /lol-match-history/v1/products/tft/{puuid}/matches`
//! - 支持直接写入游戏内云顶之弈「小队规划器」（`/lol-tft-team-planner/v1/...`）

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::Connector;

use crate::model::{tft_queue_name, TftMatchRecord};
use crate::system;

/// 本机 LCU 连接参数（`Debug` 自动遮蔽口令）。
#[derive(Clone, PartialEq, Eq)]
pub struct LcuAuth {
    pub scheme: String,
    pub port: u16,
    pub token: String,
    pub platform: String,
    pub region: String,
}

impl fmt::Debug for LcuAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LcuAuth")
            .field("scheme", &self.scheme)
            .field("port", &self.port)
            .field("token", &"***")
            .field("platform", &self.platform)
            .field("region", &self.region)
            .finish()
    }
}

impl LcuAuth {
    pub fn http_base(&self) -> String {
        format!("{}://127.0.0.1:{}", self.scheme, self.port)
    }

    pub fn ws_url(&self) -> String {
        let ws_scheme = if self.scheme == "http" { "ws" } else { "wss" };
        format!("{ws_scheme}://127.0.0.1:{}/", self.port)
    }

    pub fn basic_auth_header(&self) -> String {
        let encoded = STANDARD.encode(format!("riot:{}", self.token));
        format!("Basic {encoded}")
    }
}

fn cmd_arg(cmd: &str, name: &str) -> Option<String> {
    let key = format!("--{name}=");
    let start = cmd.find(&key)? + key.len();
    let val: String = cmd[start..]
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '"')
        .collect();
    (!val.is_empty()).then_some(val)
}

/// 从 `LeagueClientUx.exe` 命令行解析 LCU 端口与访问口令。
pub fn parse_command_line(cmd: &str) -> Option<LcuAuth> {
    let port = cmd_arg(cmd, "app-port")?.parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    let token = cmd_arg(cmd, "remoting-auth-token")?;
    Some(LcuAuth {
        scheme: "https".to_string(),
        port,
        token,
        platform: cmd_arg(cmd, "rso_platform_id").unwrap_or_default(),
        region: cmd_arg(cmd, "region").unwrap_or_default(),
    })
}

/// 解析测试环境变量覆盖（仅允许本机 127.0.0.1）：
/// - `http://127.0.0.1:<port>:<token>` 或 `<port>:<token>`（默认 https）
pub fn parse_env_override(raw: &str) -> Option<LcuAuth> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| s.strip_prefix("http://localhost:"))
    {
        let (port_s, token) = rest.split_once(':')?;
        let port = port_s.parse::<u16>().ok().filter(|&p| p > 0)?;
        if token.is_empty() {
            return None;
        }
        return Some(LcuAuth {
            scheme: "http".to_string(),
            port,
            token: token.to_string(),
            platform: "TEST".to_string(),
            region: "TENCENT".to_string(),
        });
    }
    if let Some(rest) = s
        .strip_prefix("https://127.0.0.1:")
        .or_else(|| s.strip_prefix("https://localhost:"))
    {
        let (port_s, token) = rest.split_once(':')?;
        let port = port_s.parse::<u16>().ok().filter(|&p| p > 0)?;
        if token.is_empty() {
            return None;
        }
        return Some(LcuAuth {
            scheme: "https".to_string(),
            port,
            token: token.to_string(),
            platform: "TEST".to_string(),
            region: "TENCENT".to_string(),
        });
    }
    let (port_s, token) = s.split_once(':')?;
    let port = port_s.trim().parse::<u16>().ok().filter(|&p| p > 0)?;
    let token = token.trim();
    (!token.is_empty()).then(|| LcuAuth {
        scheme: "https".to_string(),
        port,
        token: token.to_string(),
        platform: String::new(),
        region: String::new(),
    })
}

/// 探测本机运行的 `LeagueClientUx.exe`（测试环境优先认 `KOTONE_TFT_LCU`）。
pub fn discover_lcu_auth() -> Option<LcuAuth> {
    if let Ok(ov) = std::env::var("KOTONE_TFT_LCU") {
        if let Some(auth) = parse_env_override(&ov) {
            return Some(auth);
        }
        // 如果测试显式设为空字符串或 "none"，则不扫描真实客户端
        if ov.trim().eq_ignore_ascii_case("none") {
            return None;
        }
    }
    for pid in system::pids_by_name("LeagueClientUx.exe") {
        if let Some(cmd) = system::command_line(pid) {
            if let Some(auth) = parse_command_line(&cmd) {
                return Some(auth);
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub enum LcuError {
    Unavailable,
    Status(u16, String),
    Other(String),
}

impl fmt::Display for LcuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LcuError::Unavailable => write!(f, "本机英雄联盟客户端未运行或尚未就绪"),
            LcuError::Status(code, msg) => write!(f, "客户端接口返回 {code}：{msg}"),
            LcuError::Other(msg) => write!(f, "{msg}"),
        }
    }
}

/// 本机 127.0.0.1 LCU HTTP 客户端。
#[derive(Clone)]
pub struct LcuClient {
    auth: LcuAuth,
    http: reqwest::Client,
    auth_header: String,
}

impl LcuClient {
    pub fn new(auth: LcuAuth) -> Result<Self, LcuError> {
        let http = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|e| LcuError::Other(e.to_string()))?;
        let auth_header = auth.basic_auth_header();
        Ok(Self {
            auth,
            http,
            auth_header,
        })
    }

    pub fn auth(&self) -> &LcuAuth {
        &self.auth
    }

    async fn send_json(&self, req: reqwest::RequestBuilder) -> Result<Value, LcuError> {
        let resp = req
            .header("Authorization", &self.auth_header)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    LcuError::Unavailable
                } else {
                    LcuError::Other(e.to_string())
                }
            })?;
        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| LcuError::Other(e.to_string()))?;
        if !status.is_success() {
            let msg = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes).trim().to_string());
            return Err(LcuError::Status(status.as_u16(), msg));
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| LcuError::Other(format!("非 JSON 响应：{e}")))
    }

    pub async fn get(&self, path: &str) -> Result<Value, LcuError> {
        let url = format!("{}{path}", self.auth.http_base());
        self.send_json(self.http.get(url)).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, LcuError> {
        let url = format!("{}{path}", self.auth.http_base());
        let mut req = self.http.post(url);
        if !body.is_null() {
            req = req.json(body);
        }
        self.send_json(req).await
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<Value, LcuError> {
        let url = format!("{}{path}", self.auth.http_base());
        self.send_json(self.http.put(url).json(body)).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value, LcuError> {
        let url = format!("{}{path}", self.auth.http_base());
        self.send_json(self.http.delete(url)).await
    }

    /// 读取当前登录召唤师 PUUID。
    pub async fn current_summoner_puuid(&self) -> Result<String, LcuError> {
        let v = self.get("/lol-summoner/v1/current-summoner").await?;
        v.get("puuid")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| LcuError::Other("客户端未返回当前召唤师 PUUID".to_string()))
    }

    /// 读取当前 gameflow session 快照。
    pub async fn gameflow_session(&self) -> Result<Value, LcuError> {
        self.get("/lol-gameflow/v1/session").await
    }

    /// 只读查询本机 LCU 的云顶之弈近期战绩。
    pub async fn tft_matches(
        &self,
        puuid: &str,
        limit: usize,
    ) -> Result<Vec<TftMatchRecord>, LcuError> {
        let path = format!("/lol-match-history/v1/products/tft/{puuid}/matches");
        let v = self.get(&path).await?;
        Ok(parse_lcu_tft_matches(&v, puuid, limit))
    }

    /// 将目标阵容写入本机客户端的云顶之弈「小队规划器」。
    ///
    /// 优先尝试 `POST /lol-tft-team-planner/v1/team-code/clipboard/{set}` 整队导入；
    /// 若客户端版本接口签名不同，则平滑退回逐个弈子写入
    /// `POST /lol-tft-team-planner/v1/sets/{set}/teams/{team}/champions/{championId}`。
    pub async fn apply_team_planner(
        &self,
        preferred_set: &str,
        team_code: &str,
        champion_codes: &[u32],
        title: &str,
    ) -> Result<String, LcuError> {
        let active_set = self
            .detect_active_planner_set(preferred_set)
            .await
            .unwrap_or_else(|| {
                if preferred_set.is_empty() {
                    "TFTSetCurrent".to_string()
                } else {
                    preferred_set.to_string()
                }
            });

        // 方案 A：官方小队规划器阵容码直写接口
        if !team_code.is_empty() {
            let clipboard_path =
                format!("/lol-tft-team-planner/v1/team-code/clipboard/{active_set}");
            if self
                .post(
                    &clipboard_path,
                    &json!({ "teamCode": team_code, "title": title }),
                )
                .await
                .is_ok()
            {
                return Ok(format!("已通过官方阵容码直写小队规划器（{active_set}）"));
            }
            if self
                .post(&clipboard_path, &Value::String(team_code.to_string()))
                .await
                .is_ok()
            {
                return Ok(format!("已通过官方阵容码直写小队规划器（{active_set}）"));
            }
        }

        // 方案 B：逐个弈子写入小队规划器槽位
        if champion_codes.is_empty() {
            return Err(LcuError::Other(
                "未找到可写入小队规划器的弈子编码".to_string(),
            ));
        }

        let team_id = self
            .detect_active_team_id(&active_set)
            .await
            .unwrap_or_else(|| "0".to_string());
        let _ = self
            .delete(&format!(
                "/lol-tft-team-planner/v1/sets/{active_set}/teams/{team_id}/champions"
            ))
            .await;

        let mut written = 0usize;
        let mut last_err = None;
        for &code in champion_codes.iter().take(10) {
            let path = format!(
                "/lol-tft-team-planner/v1/sets/{active_set}/teams/{team_id}/champions/{code}"
            );
            match self.post(&path, &Value::Null).await {
                Ok(_) => written += 1,
                Err(e) => last_err = Some(e),
            }
        }
        if written > 0 {
            if !title.is_empty() {
                let _ = self
                    .put(
                        &format!("/lol-tft-team-planner/v1/sets/{active_set}/teams/{team_id}"),
                        &json!({ "title": title }),
                    )
                    .await;
            }
            return Ok(format!(
                "已向小队规划器（{active_set}）写入 {written} 名弈子"
            ));
        }

        Err(last_err.unwrap_or_else(|| LcuError::Other("客户端小队规划器接口不可用".to_string())))
    }

    async fn detect_active_planner_set(&self, fallback: &str) -> Option<String> {
        if let Ok(v) = self.get("/lol-tft-team-planner/v1/teams").await {
            if let Some(arr) = v.as_array() {
                for item in arr {
                    if let Some(set) = item
                        .get("set")
                        .or_else(|| item.get("setId"))
                        .or_else(|| item.get("setName"))
                        .and_then(Value::as_str)
                    {
                        if !set.is_empty() {
                            return Some(set.to_string());
                        }
                    }
                }
            }
        }
        if let Ok(v) = self.get("/lol-tft-team-planner/v1/sets").await {
            if let Some(arr) = v.as_array() {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if !s.is_empty() {
                            return Some(s.to_string());
                        }
                    }
                    if let Some(s) = item
                        .get("set")
                        .or_else(|| item.get("id"))
                        .or_else(|| item.get("name"))
                        .and_then(Value::as_str)
                    {
                        if !s.is_empty() {
                            return Some(s.to_string());
                        }
                    }
                }
            }
        }
        (!fallback.is_empty()).then(|| fallback.to_string())
    }

    async fn detect_active_team_id(&self, active_set: &str) -> Option<String> {
        let v = self.get("/lol-tft-team-planner/v1/teams").await.ok()?;
        let arr = v.as_array()?;
        for item in arr {
            let set_match = item
                .get("set")
                .or_else(|| item.get("setId"))
                .and_then(Value::as_str)
                .is_none_or(|s| s == active_set);
            if set_match {
                if let Some(id) = item.get("id").or_else(|| item.get("teamId")) {
                    if let Some(s) = id.as_str() {
                        return Some(s.to_string());
                    }
                    if let Some(n) = id.as_i64() {
                        return Some(n.to_string());
                    }
                }
            }
        }
        None
    }
}

/// WAMP 事件消息。
#[derive(Debug, Clone)]
pub struct LcuWsEvent {
    pub topic: String,
    pub uri: String,
    pub event_type: String,
    pub data: Value,
}

/// 仅限 127.0.0.1 自签证书的 Rustls 校验器（与 LCU HTTP 的 `danger_accept_invalid_certs` 等价）。
#[derive(Debug)]
struct LoopbackInsecureVerifier;

impl rustls::client::danger::ServerCertVerifier for LoopbackInsecureVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![
            rustls::SignatureScheme::RSA_PKCS1_SHA256,
            rustls::SignatureScheme::RSA_PKCS1_SHA384,
            rustls::SignatureScheme::RSA_PKCS1_SHA512,
            rustls::SignatureScheme::ECDSA_NISTP256_SHA256,
            rustls::SignatureScheme::ECDSA_NISTP384_SHA384,
            rustls::SignatureScheme::RSA_PSS_SHA256,
            rustls::SignatureScheme::RSA_PSS_SHA384,
            rustls::SignatureScheme::RSA_PSS_SHA512,
            rustls::SignatureScheme::ED25519,
        ]
    }
}

#[allow(deprecated)]
fn loopback_tls_connector() -> Connector {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS 协议版本配置应当成功")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(LoopbackInsecureVerifier))
        .with_no_client_auth();
    Connector::Rustls(Arc::new(config))
}

/// 连接本机 LCU WebSocket，订阅 gameflow 与 team-planner 事件并回调处理。
pub async fn run_ws_subscription<F>(auth: &LcuAuth, mut on_event: F) -> Result<(), String>
where
    F: FnMut(LcuWsEvent) + Send,
{
    let ws_url = auth.ws_url();
    let mut req = ws_url
        .into_client_request()
        .map_err(|e| format!("构建 WebSocket 请求失败：{e}"))?;
    let auth_val = HeaderValue::from_str(&auth.basic_auth_header())
        .map_err(|e| format!("构造认证头失败：{e}"))?;
    req.headers_mut().insert("Authorization", auth_val);

    let (ws_stream, _) = if auth.scheme == "http" {
        tokio_tungstenite::connect_async(req)
            .await
            .map_err(|e| format!("WS 连接失败：{e}"))?
    } else {
        tokio_tungstenite::connect_async_tls_with_config(
            req,
            None,
            false,
            Some(loopback_tls_connector()),
        )
        .await
        .map_err(|e| format!("WSS 连接失败：{e}"))?
    };

    let (mut write, mut read) = ws_stream.split();
    for topic in [
        "OnJsonApiEvent_lol-gameflow_v1_session",
        "OnJsonApiEvent_lol-tft-team-planner_v1_teams",
    ] {
        let sub = json!([5, topic]).to_string();
        write
            .send(Message::Text(sub.into()))
            .await
            .map_err(|e| format!("订阅 {topic} 失败：{e}"))?;
    }

    while let Some(msg_res) = read.next().await {
        let msg = msg_res.map_err(|e| format!("WS 读取中断：{e}"))?;
        match msg {
            Message::Text(txt) => {
                if let Some(ev) = parse_wamp_event(&txt) {
                    on_event(ev);
                }
            }
            Message::Ping(payload) => {
                let _ = write.send(Message::Pong(payload)).await;
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    Ok(())
}

/// 解析 Riot LCU WAMP 事件帧：`[8, "OnJsonApiEvent_...", { "data": ..., "eventType": "...", "uri": "..." }]`。
pub fn parse_wamp_event(raw: &str) -> Option<LcuWsEvent> {
    let arr = serde_json::from_str::<Value>(raw).ok()?;
    let items = arr.as_array()?;
    if items.len() < 3 || items[0].as_i64() != Some(8) {
        return None;
    }
    let topic = items[1].as_str()?.to_string();
    let payload = &items[2];
    let uri = payload
        .get("uri")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let event_type = payload
        .get("eventType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let data = payload.get("data").cloned().unwrap_or(Value::Null);
    Some(LcuWsEvent {
        topic,
        uri,
        event_type,
        data,
    })
}

/// 宽松解析 LCU `/lol-match-history/v1/products/tft/{puuid}/matches` 返回的云顶战绩。
pub fn parse_lcu_tft_matches(root: &Value, my_puuid: &str, limit: usize) -> Vec<TftMatchRecord> {
    let list_opt = root
        .pointer("/games/games")
        .and_then(Value::as_array)
        .or_else(|| root.get("games").and_then(Value::as_array))
        .or_else(|| root.as_array());
    let Some(list) = list_opt else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for entry in list {
        // 兼容 LCU `{ json: { ... } }` 与扁平结构
        let g = entry.get("json").unwrap_or(entry);
        let game_id = g
            .get("game_id")
            .or_else(|| g.get("gameId"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let queue_id = g
            .get("queue_id")
            .or_else(|| g.get("queueId"))
            .and_then(Value::as_u64)
            .unwrap_or(1090) as u32;
        let game_datetime_ms = g
            .get("game_datetime")
            .or_else(|| g.get("gameCreation"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let game_length = g
            .get("game_length")
            .or_else(|| g.get("gameDuration"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);

        let participants = g.get("participants").and_then(Value::as_array);
        let me = participants.and_then(|ps| {
            ps.iter()
                .find(|p| {
                    p.get("puuid")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.eq_ignore_ascii_case(my_puuid))
                })
                .or_else(|| ps.first())
        });

        let Some(me) = me else {
            continue;
        };

        let placement = me.get("placement").and_then(Value::as_u64).unwrap_or(0) as u8;
        if placement == 0 || placement > 8 {
            continue;
        }
        let level = me.get("level").and_then(Value::as_u64).unwrap_or(0) as u8;
        let duration_seconds = me
            .get("time_eliminated")
            .and_then(Value::as_f64)
            .unwrap_or(game_length)
            .round() as u64;

        let mut traits_scored: Vec<(u32, String)> = me
            .get("traits")
            .and_then(Value::as_array)
            .map(|ts| {
                ts.iter()
                    .filter_map(|t| {
                        let tier_current = t
                            .get("tier_current")
                            .or_else(|| t.get("style"))
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        if tier_current == 0 {
                            return None;
                        }
                        let num = t.get("num_units").and_then(Value::as_u64).unwrap_or(0) as u32;
                        let name = t.get("name").and_then(Value::as_str)?.to_string();
                        Some((num, format!("{num} {name}")))
                    })
                    .collect()
            })
            .unwrap_or_default();
        traits_scored.sort_by_key(|a| std::cmp::Reverse(a.0));
        let traits = traits_scored.into_iter().take(5).map(|(_, s)| s).collect();

        let units: Vec<String> = me
            .get("units")
            .and_then(Value::as_array)
            .map(|us| {
                us.iter()
                    .filter_map(|u| {
                        let cid = u
                            .get("character_id")
                            .or_else(|| u.get("name"))
                            .and_then(Value::as_str)?;
                        let tier = u.get("tier").and_then(Value::as_u64).unwrap_or(1);
                        if tier >= 3 {
                            Some(format!("{cid}★★★"))
                        } else {
                            Some(cid.to_string())
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let augments: Vec<String> = me
            .get("augments")
            .and_then(Value::as_array)
            .map(|as_| {
                as_.iter()
                    .filter_map(|a| a.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        out.push(TftMatchRecord {
            game_id,
            queue_id,
            queue_name: tft_queue_name(queue_id).to_string(),
            placement,
            top4: placement <= 4,
            win: placement == 1,
            level,
            duration_seconds,
            game_datetime_ms,
            traits,
            units,
            augments,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lcu_command_line_and_redacts_token_in_debug() {
        let cmd = r#""C:\WeGame\LeagueClientUx.exe" "--riotclient-app-port=51111" "--remoting-auth-token=SuperSecretTok123" --app-port=54321 "--region=TENCENT" "--rso_platform_id=HN1""#;
        let auth = parse_command_line(cmd).expect("应当成功解析");
        assert_eq!(auth.port, 54321);
        assert_eq!(auth.token, "SuperSecretTok123");
        assert_eq!(auth.region, "TENCENT");
        assert!(!format!("{auth:?}").contains("SuperSecretTok123"));
    }

    #[test]
    fn parses_wamp_and_tft_matches() {
        let frame = r#"[8,"OnJsonApiEvent_lol-gameflow_v1_session",{"data":{"phase":"ReadyCheck"},"eventType":"Update","uri":"/lol-gameflow/v1/session"}]"#;
        let ev = parse_wamp_event(frame).unwrap();
        assert_eq!(ev.topic, "OnJsonApiEvent_lol-gameflow_v1_session");
        assert_eq!(ev.data["phase"], "ReadyCheck");

        let history = json!({
            "games": [{
                "json": {
                    "game_id": 998877,
                    "queue_id": 1100,
                    "game_datetime": 1765440000000u64,
                    "game_length": 1950.0,
                    "participants": [{
                        "puuid": "me-puuid",
                        "placement": 2,
                        "level": 9,
                        "time_eliminated": 1920.4,
                        "traits": [{"name": "TFT_Mage", "num_units": 4, "tier_current": 2}],
                        "units": [{"character_id": "TFT_Ahri", "tier": 2}],
                        "augments": ["TFT_Augment_RichGetRicher"]
                    }]
                }
            }]
        });
        let matches = parse_lcu_tft_matches(&history, "me-puuid", 10);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].placement, 2);
        assert!(matches[0].top4);
        assert!(!matches[0].win);
        assert_eq!(matches[0].queue_name, "排位模式");
    }
}
