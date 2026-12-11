//! MCP 2025-11-25 Stdio 服务端与 Kotone Bridge 双向 JSON-RPC 2.0 客户端。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::engine::{BridgeSink, TftEngine};
use crate::manifest;
use crate::tools;

pub const NAME: &str = "kotone-plugin-tft";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PROTOCOL_VERSION: &str = "2025-11-25";
const UI_EXTENSION: &str = "io.modelcontextprotocol/ui";
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(10);

const INSTRUCTIONS: &str = "云顶之弈插件：动态同步当前赛季官方棋子、装备、羁绊、强化符文与主流阵容，支持散件合装反查（tft.item）、强化符文分析（tft.augment）、弈子/羁绊速查（tft.champion / tft.trait）、一键写入游戏小队规划器或复制官方阵容码（tft.plan_apply）与本机云顶战绩复盘（tft.matches）。";

/// 原创云顶金铲星盘矢量图标（48x48 圆角矩形，金色与星辰紫渐变）。
pub const ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" width="48" height="48" role="img" aria-label="云顶之弈"><title>云顶之弈</title><defs><linearGradient id="bg-tft" x1="0" y1="0" x2="48" y2="48" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#1e293b"/><stop offset="55%" stop-color="#172033"/><stop offset="100%" stop-color="#0f172a"/></linearGradient><linearGradient id="gold-tft" x1="10" y1="10" x2="38" y2="38" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#fde68a"/><stop offset="55%" stop-color="#f59e0b"/><stop offset="100%" stop-color="#d97706"/></linearGradient></defs><rect width="48" height="48" rx="12" fill="url(#bg-tft)"/><rect x="0.5" y="0.5" width="47" height="47" rx="11.5" fill="none" stroke="#fff" stroke-opacity=".18"/><polygon points="24,9 36,16 36,32 24,39 12,32 12,16" fill="none" stroke="url(#gold-tft)" stroke-width="2.4" stroke-linejoin="round"/><polygon points="24,15 31,19 31,29 24,33 17,29 17,19" fill="#f59e0b" fill-opacity=".22"/><path d="M24 17.5 26 22l4.5 2-4.5 2-2 4.5-2-4.5-4.5-2 4.5-2 2-4.5Z" fill="#fde68a"/></svg>"##;

fn icon_data_uri() -> String {
    format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode(ICON_SVG.as_bytes())
    )
}

#[derive(Debug, Clone)]
pub struct BridgeError {
    pub code: i64,
    pub message: String,
}

type PendingMap = Mutex<HashMap<String, oneshot::Sender<Result<Value, BridgeError>>>>;

#[derive(Clone)]
pub struct BridgeClient {
    out_tx: mpsc::UnboundedSender<Value>,
    pending: Arc<PendingMap>,
    next_id: Arc<AtomicU64>,
    kotone_enabled: Arc<AtomicBool>,
}

impl BridgeClient {
    fn new(out_tx: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            out_tx,
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: Arc::new(AtomicU64::new(1)),
            kotone_enabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn enable_kotone(&self) {
        self.kotone_enabled.store(true, Ordering::SeqCst);
    }

    pub fn is_kotone(&self) -> bool {
        self.kotone_enabled.load(Ordering::SeqCst)
    }

    fn send_raw(&self, msg: Value) {
        let _ = self.out_tx.send(msg);
    }

    fn respond(&self, id: Value, result: Value) {
        self.send_raw(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }));
    }

    fn respond_error(&self, id: Value, code: i64, message: impl Into<String>) {
        self.send_raw(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message.into(),
            }
        }));
    }

    fn handle_response(&self, id: &Value, msg: &Value) {
        let key = id_key(id);
        let tx = self
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&key);
        let Some(tx) = tx else {
            return;
        };
        if let Some(err) = msg.get("error") {
            let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32603);
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("bridge error")
                .to_string();
            let _ = tx.send(Err(BridgeError { code, message }));
        } else {
            let result = msg.get("result").cloned().unwrap_or(Value::Null);
            let _ = tx.send(Ok(result));
        }
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, BridgeError> {
        if !self.is_kotone() {
            return Err(BridgeError {
                code: -32056,
                message: "not connected to Kotone bridge".to_string(),
            });
        }
        let id_str = format!("tft-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let key = id_key(&Value::String(id_str.clone()));
        let (tx, rx) = oneshot::channel();
        {
            self.pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(key.clone(), tx);
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id_str,
            "method": method,
            "params": params,
        });
        if self.out_tx.send(payload).is_err() {
            self.pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&key);
            return Err(BridgeError {
                code: -32060,
                message: "stdout closed".to_string(),
            });
        }
        match tokio::time::timeout(BRIDGE_TIMEOUT, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(BridgeError {
                code: -32060,
                message: "bridge response dropped".to_string(),
            }),
            Err(_) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&key);
                Err(BridgeError {
                    code: -32058,
                    message: format!("bridge request {method} timed out"),
                })
            }
        }
    }

    pub async fn settings_get(&self) -> Result<Map<String, Value>, BridgeError> {
        let res = self.request("kotone/settings.get", json!({})).await?;
        Ok(res
            .get("values")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default())
    }
}

impl BridgeSink for BridgeClient {
    fn patch_state(&self, patch: Value) {
        if !self.is_kotone() {
            return;
        }
        let client = self.clone();
        tokio::spawn(async move {
            let _ = client
                .request("kotone/state.patch", json!({ "patch": patch }))
                .await;
        });
    }

    fn emit_event(&self, event: &str, data: Value) {
        if !self.is_kotone() {
            return;
        }
        let client = self.clone();
        let event_name = event.to_string();
        tokio::spawn(async move {
            let _ = client
                .request(
                    "kotone/event.emit",
                    json!({
                        "event": event_name,
                        "game": "lol",
                        "data": data,
                    }),
                )
                .await;
        });
    }

    fn report_source_status(&self, source: &str, available: bool, reason: Option<String>) {
        if !self.is_kotone() {
            return;
        }
        let client = self.clone();
        let src = source.to_string();
        tokio::spawn(async move {
            let mut body = json!({
                "source": src,
                "available": available,
            });
            if let Some(r) = reason {
                if let Some(obj) = body.as_object_mut() {
                    obj.insert("reason".to_string(), Value::String(r));
                }
            }
            let _ = client.request("kotone/source.status", body).await;
        });
    }
}

fn id_key(id: &Value) -> String {
    match id {
        Value::String(s) => format!("s:{s}"),
        Value::Number(n) => format!("n:{n}"),
        other => other.to_string(),
    }
}

pub async fn serve_stdio(engine: TftEngine) -> Result<(), String> {
    serve_streams(tokio::io::stdin(), tokio::io::stdout(), engine).await
}

pub async fn serve_streams<R, W>(reader: R, mut writer: W, engine: TftEngine) -> Result<(), String>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let bridge = Arc::new(BridgeClient::new(out_tx));
    engine.set_sink(bridge.clone());
    engine.start_background();

    let writer_task = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let Ok(mut line) = serde_json::to_string(&msg) else {
                continue;
            };
            line.push('\n');
            if writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut lines = BufReader::new(reader).lines();
    let initialized_sync = Arc::new(AtomicBool::new(false));
    let log_level = Arc::new(Mutex::new("warning".to_string()));

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").cloned();

        match (method, id) {
            (None, Some(resp_id)) => {
                bridge.handle_response(&resp_id, &msg);
            }
            (Some(method), None) => {
                handle_notification(
                    method,
                    msg.get("params").cloned().unwrap_or(Value::Null),
                    &bridge,
                    &engine,
                    &initialized_sync,
                );
            }
            (Some(method), Some(req_id)) => {
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let bridge_c = bridge.clone();
                let engine_c = engine.clone();
                let log_level_c = log_level.clone();
                let method_s = method.to_string();
                tokio::spawn(async move {
                    handle_request(
                        &method_s,
                        req_id,
                        params,
                        &bridge_c,
                        &engine_c,
                        &log_level_c,
                    )
                    .await;
                });
            }
            (None, None) => {}
        }
    }

    engine.shutdown();
    engine.clear_sink();
    drop(bridge);
    let _ = writer_task.await;
    Ok(())
}

fn handle_notification(
    method: &str,
    params: Value,
    bridge: &Arc<BridgeClient>,
    engine: &TftEngine,
    initialized_sync: &Arc<AtomicBool>,
) {
    match method {
        "notifications/initialized" => {
            if !initialized_sync.swap(true, Ordering::SeqCst) {
                let bridge_c = bridge.clone();
                let engine_c = engine.clone();
                tokio::spawn(async move {
                    if bridge_c.is_kotone() {
                        sync_kotone_settings(&bridge_c, &engine_c).await;
                    }
                    engine_c.sync_bridge_state();
                });
            }
        }
        "notifications/kotone/settings_changed" => {
            if bridge.is_kotone() {
                let bridge_c = bridge.clone();
                let engine_c = engine.clone();
                tokio::spawn(async move {
                    sync_kotone_settings(&bridge_c, &engine_c).await;
                });
            }
        }
        "notifications/kotone/sources_changed" => {
            let mut cfg = engine.config();
            let mut changed = false;
            if let Some(enabled) = params
                .pointer("/sources/meta_data")
                .and_then(Value::as_bool)
            {
                cfg.meta_data_enabled = enabled;
                changed = true;
            }
            if let Some(enabled) = params.pointer("/sources/lcu_read").and_then(Value::as_bool) {
                cfg.lcu_read_enabled = enabled;
                changed = true;
            }
            if let Some(enabled) = params
                .pointer("/sources/team_planner")
                .and_then(Value::as_bool)
            {
                cfg.team_planner_enabled = enabled;
                changed = true;
            }
            if changed {
                engine.update_config(cfg);
                engine.sync_bridge_state();
            }
        }
        "notifications/kotone/stop" => {
            engine.shutdown();
        }
        _ => {}
    }
}

async fn sync_kotone_settings(bridge: &BridgeClient, engine: &TftEngine) {
    let mut cfg = engine.config();
    if let Ok(values) = bridge.settings_get().await {
        cfg.apply_kotone_settings(Some(&values));
        engine.update_config(cfg);
        engine.sync_bridge_state();
    }
}

async fn handle_request(
    method: &str,
    id: Value,
    params: Value,
    bridge: &BridgeClient,
    engine: &TftEngine,
    log_level: &Mutex<String>,
) {
    match method {
        "initialize" => {
            let has_kotone_cap = params
                .pointer("/capabilities/experimental/kotone")
                .is_some();
            let has_kotone_env = std::env::var("KOTONE_BRIDGE_API").is_ok()
                || std::env::var("KOTONE_PLUGIN_ID").is_ok()
                || std::env::var("KOTONE_PLUGIN_DATA").is_ok();
            if has_kotone_cap || has_kotone_env {
                bridge.enable_kotone();
            }

            bridge.respond(
                id,
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {},
                        "resources": {},
                        "logging": {},
                        "extensions": {
                            UI_EXTENSION: {
                                "mimeTypes": [manifest::APP_MIME]
                            }
                        }
                    },
                    "serverInfo": {
                        "name": NAME,
                        "title": "云顶之弈",
                        "version": VERSION,
                        "description": "纯用户态云顶之弈桌面副驾：动态赛季资料库、主流阵容直写小队规划器、散件合装、强化符文分析与近期云顶战绩",
                        "websiteUrl": "https://github.com/l1veIn/kotone-plugin-tft",
                        "icons": [{"src": icon_data_uri(), "mimeType": "image/svg+xml"}]
                    },
                    "instructions": INSTRUCTIONS
                }),
            );
        }
        "ping" => {
            bridge.respond(id, json!({}));
        }
        "logging/setLevel" => {
            if let Some(lvl) = params.get("level").and_then(Value::as_str) {
                *log_level.lock().unwrap_or_else(|p| p.into_inner()) = lvl.to_string();
            }
            bridge.respond(id, json!({}));
        }
        "tools/list" => {
            bridge.respond(id, json!({ "tools": manifest::tools_list() }));
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                bridge.respond_error(id, -32602, "missing tool name");
                return;
            };
            let args = params
                .get("arguments")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            match tools::call(engine, name, &args).await {
                Some(outcome) => bridge.respond(id, tools::result_to_mcp_json(outcome)),
                None => bridge.respond_error(id, -32602, format!("unknown tool: {name}")),
            }
        }
        "resources/list" => {
            bridge.respond(id, json!({ "resources": manifest::resources_list() }));
        }
        "resources/read" => {
            let Some(uri) = params.get("uri").and_then(Value::as_str) else {
                bridge.respond_error(id, -32602, "missing resource uri");
                return;
            };
            if uri == manifest::URI {
                bridge.respond(
                    id,
                    json!({
                        "contents": [{
                            "uri": manifest::URI,
                            "mimeType": manifest::MIME,
                            "text": manifest::text()
                        }]
                    }),
                );
            } else if let Some((html, prefers_border)) = manifest::render_app_uri(uri, VERSION) {
                bridge.respond(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": manifest::APP_MIME,
                            "text": html,
                            "_meta": { "ui": { "prefersBorder": prefers_border } }
                        }]
                    }),
                );
            } else {
                bridge.respond_error(id, -32002, format!("resource not found: {uri}"));
            }
        }
        other => {
            bridge.respond_error(id, -32601, format!("method not found: {other}"));
        }
    }
}
