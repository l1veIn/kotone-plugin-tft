//! Kotone 插件标准 0.2 清单、资源渲染与全量规范自检单测。

use serde_json::{json, Value};

pub const URI: &str = "kotone://manifest";
pub const MIME: &str = "application/json";
pub const APP_MIME: &str = "text/html;profile=mcp-app";

pub const HOME_URI: &str = "ui://tft/home";
pub const MINI_URI: &str = "ui://tft/mini";
pub const COMP_CARD_URI: &str = "ui://tft/cards/comp";
pub const ITEM_CARD_URI: &str = "ui://tft/cards/item";
pub const AUGMENT_CARD_URI: &str = "ui://tft/cards/augment";
pub const MATCH_RECAP_CARD_URI: &str = "ui://tft/cards/match_recap";

pub const TOML: &str = include_str!("../plugin.toml");
pub const EN_MESSAGES: &str = include_str!("../messages/en.json");
const HOME_HTML_TEMPLATE: &str = include_str!("../app/home.html");
const MINI_HTML_TEMPLATE: &str = include_str!("../app/mini.html");
const COMP_CARD_TEMPLATE: &str = include_str!("../app/cards/comp.html");
const ITEM_CARD_TEMPLATE: &str = include_str!("../app/cards/item.html");
const AUGMENT_CARD_TEMPLATE: &str = include_str!("../app/cards/augment.html");
const MATCH_RECAP_CARD_TEMPLATE: &str = include_str!("../app/cards/match_recap.html");

/// 解析 `plugin.toml` 为 JSON 清单。
pub fn manifest() -> Value {
    let table: toml::Value = toml::from_str(TOML).expect("plugin.toml 应当是合法 TOML");
    serde_json::to_value(&table).expect("plugin.toml 应当能转成 JSON")
}

/// `kotone://manifest` 资源的格式化 JSON 文本。
pub fn text() -> String {
    serde_json::to_string_pretty(&manifest()).expect("清单应当能序列化为 JSON")
}

/// 从 `plugin.toml` 生成 MCP `tools/list` 工具数组（自动附带 `_meta.ui.resourceUri` 与 `_meta["ui/resourceUri"]`）。
pub fn tools_list() -> Vec<Value> {
    let m = manifest();
    let Some(tools) = m.get("tools").and_then(Value::as_array) else {
        return Vec::new();
    };
    tools
        .iter()
        .map(|t| {
            let name = t["name"].as_str().unwrap_or_default();
            let title = t["title"].as_str().unwrap_or(name);
            let description = t["description"].as_str().unwrap_or_default();
            let effect = t["effect"].as_str().unwrap_or("read");
            let read_only = effect == "read";
            let input_schema = t
                .get("input_schema")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
            let mut item = json!({
                "name": name,
                "title": title,
                "description": description,
                "inputSchema": input_schema,
                "annotations": {
                    "title": title,
                    "readOnlyHint": read_only,
                    "destructiveHint": false,
                    "idempotentHint": read_only,
                    "openWorldHint": !read_only
                }
            });
            if let Some(card_uri) = t.get("result_card").and_then(Value::as_str) {
                item["_meta"] = json!({
                    "ui": { "resourceUri": card_uri },
                    "ui/resourceUri": card_uri
                });
            }
            item
        })
        .collect()
}

/// MCP `resources/list` 完整资源列表。
pub fn resources_list() -> Vec<Value> {
    vec![
        json!({
            "uri": HOME_URI,
            "name": "tft-home",
            "title": "云顶之弈",
            "description": "云顶之弈完整面板：赛季版本、客户端状态、今日吃分、热门阵容速查与近期战绩",
            "mimeType": APP_MIME
        }),
        json!({
            "uri": MINI_URI,
            "name": "tft-mini",
            "title": "云顶状态条",
            "description": "左侧栏底部迷你条：展示当前锁定阵容与优先散件或今日场均名次",
            "mimeType": APP_MIME
        }),
        json!({
            "uri": COMP_CARD_URI,
            "name": "tft-card-comp",
            "title": "云顶阵容方案",
            "description": "聊天内嵌云顶阵容卡片：费用色块弈子、优先散件、一键写入小队规划器与复制阵容码",
            "mimeType": APP_MIME
        }),
        json!({
            "uri": ITEM_CARD_URI,
            "name": "tft-card-item",
            "title": "装备配方与散件合装",
            "description": "聊天内嵌装备卡片：单件配方详情或手里散件反查可合成高优先级成装",
            "mimeType": APP_MIME
        }),
        json!({
            "uri": AUGMENT_CARD_URI,
            "name": "tft-card-augment",
            "title": "强化符文三选一分析",
            "description": "聊天内嵌强化符文卡片：按左/中/右三列对齐游戏位置展示梯队参考与阵容契合度",
            "mimeType": APP_MIME
        }),
        json!({
            "uri": MATCH_RECAP_CARD_URI,
            "name": "tft-card-match-recap",
            "title": "云顶对局复盘与战绩",
            "description": "聊天内嵌战绩复盘卡片：展示前四率、登顶率、场均名次与单局成型羁绊",
            "mimeType": APP_MIME
        }),
        json!({
            "uri": URI,
            "name": "kotone-manifest",
            "title": "Kotone 清单",
            "description": "Kotone 插件标准 0.2 清单：工具、事件、状态、页面、卡片与数据源",
            "mimeType": MIME
        }),
    ]
}

fn render_app_html(template: &str, version: &str) -> String {
    let escaped_en = EN_MESSAGES.trim().replace("</", "<\\/");
    template
        .replace("{{VERSION}}", version)
        .replace("{{EN_MESSAGES}}", &escaped_en)
}

/// 按 URI 渲染对应的单文件 MCP App HTML，返回 `(html, prefers_border)`。
pub fn render_app_uri(uri: &str, version: &str) -> Option<(String, bool)> {
    match uri {
        HOME_URI => Some((render_app_html(HOME_HTML_TEMPLATE, version), true)),
        MINI_URI => Some((render_app_html(MINI_HTML_TEMPLATE, version), false)),
        COMP_CARD_URI => Some((render_app_html(COMP_CARD_TEMPLATE, version), true)),
        ITEM_CARD_URI => Some((render_app_html(ITEM_CARD_TEMPLATE, version), true)),
        AUGMENT_CARD_URI => Some((render_app_html(AUGMENT_CARD_TEMPLATE, version), true)),
        MATCH_RECAP_CARD_URI => Some((render_app_html(MATCH_RECAP_CARD_TEMPLATE, version), true)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_name(id: &str, s: &str) -> bool {
        let Some((prefix, rest)) = s.split_once('.') else {
            return false;
        };
        prefix == id
            && !rest.is_empty()
            && rest.split('.').all(|seg| {
                let mut chars = seg.chars();
                chars.next().is_some_and(|c| c.is_ascii_lowercase())
                    && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            })
    }

    fn camel(s: &str) -> bool {
        s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && s.chars().all(|c| c.is_ascii_alphanumeric())
    }

    #[test]
    fn manifest_matches_kotone_standard_02() {
        let m = manifest();
        assert_eq!(m["manifest_version"], 2);
        assert_eq!(m["kotone"], ">=0.2");
        assert_eq!(m["bridge_api"], 1);
        assert_eq!(m["id"], "tft");
        assert_eq!(m["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(m["activation"], "always");

        let id = m["id"].as_str().unwrap();
        let tools = m["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8, "应当声明 8 个 tft.* 工具");
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            assert!(full_name(id, name), "工具名不合规：{name}");
        }

        let events = m["events"].as_array().unwrap();
        assert_eq!(events.len(), 5, "应当声明 5 个 tft.* 事件");
        for event in events {
            let name = event["name"].as_str().unwrap();
            assert!(full_name(id, name), "事件名不合规：{name}");
            let props = event["schema"]["properties"].as_object().unwrap();
            for (field, spec) in props {
                assert!(camel(field), "事件 {name} 字段 {field} 不是 camelCase");
                assert!(
                    spec["description"].is_string(),
                    "事件 {name} 字段 {field} 缺少 description"
                );
            }
        }
        assert_eq!(
            events
                .iter()
                .find(|e| e["name"] == "tft.match_started")
                .unwrap()["starts_match"],
            true
        );

        let state_props = m["state"]["schema"]["properties"].as_object().unwrap();
        for key in [
            "connected",
            "phase",
            "inTftMatch",
            "queueId",
            "queueName",
            "setId",
            "patch",
            "targetComp",
            "today",
        ] {
            assert!(state_props.contains_key(key), "缺少状态字段 {key}");
        }

        assert_eq!(m["sidebar"]["uri"], MINI_URI);

        // 第三方插件的 [[cards]] 严禁写 page 字段
        let cards = m["cards"].as_array().unwrap();
        assert_eq!(cards.len(), 4);
        for card in cards {
            assert!(
                card.get("page").is_none(),
                "第三方插件卡片 {} 不应声明 page 字段",
                card["uri"]
            );
        }

        // 校验 tools_list() 的 _meta.ui.resourceUri
        let list = tools_list();
        for (tool_name, expected_uri) in [
            ("tft.comps", COMP_CARD_URI),
            ("tft.item", ITEM_CARD_URI),
            ("tft.augment", AUGMENT_CARD_URI),
            ("tft.plan_apply", COMP_CARD_URI),
            ("tft.matches", MATCH_RECAP_CARD_URI),
        ] {
            let t = list.iter().find(|x| x["name"] == tool_name).unwrap();
            assert_eq!(t["_meta"]["ui"]["resourceUri"], expected_uri);
            assert_eq!(t["_meta"]["ui/resourceUri"], expected_uri);
        }

        // 校验 3 个数据源开关
        let sources = m["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 3);
        let source_ids: Vec<&str> = sources.iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(source_ids, vec!["meta_data", "lcu_read", "team_planner"]);

        // 校验 3 个屏幕避让区
        let regions = m["resources"].as_array().unwrap();
        assert_eq!(regions.len(), 3);
        for r in regions {
            assert_eq!(r["kind"], "screen_region");
        }
    }

    #[test]
    fn all_html_pages_embed_version_and_have_zero_remote_urls() {
        let uris = [
            (HOME_URI, "ui/initialize"),
            (MINI_URI, "ui/request-display-mode"),
            (COMP_CARD_URI, "ui/notifications/tool-result"),
            (ITEM_CARD_URI, "ui/notifications/tool-result"),
            (AUGMENT_CARD_URI, "ui/notifications/tool-result"),
            (MATCH_RECAP_CARD_URI, "ui/notifications/tool-result"),
        ];
        for (uri, needle) in uris {
            let (html, _) = render_app_uri(uri, env!("CARGO_PKG_VERSION"))
                .unwrap_or_else(|| panic!("无法渲染 {uri}"));
            assert!(html.contains(env!("CARGO_PKG_VERSION")), "{uri} 缺少版本");
            assert!(!html.contains("{{VERSION}}"), "{uri} 残留 VERSION 占位");
            assert!(
                !html.contains("{{EN_MESSAGES}}"),
                "{uri} 残留 EN_MESSAGES 占位"
            );
            assert!(html.contains(needle), "{uri} 缺少特征串 {needle}");
            assert!(
                html.contains("ui/notifications/size-changed"),
                "{uri} 缺少 ResizeObserver 尺寸上报"
            );
            for bad in ["http://", "https://", "src=\"//", "<link"] {
                assert!(!html.contains(bad), "{uri} 不得包含外链 {bad}");
            }
        }
    }

    #[test]
    fn no_banned_glossary_terms_in_user_facing_files() {
        let banned = [
            "授权",
            "密钥",
            "API Key",
            "API 密钥",
            "凭据",
            "脚本",
            "会话",
            "推送",
            "离线",
            "云端",
            "AI 助手",
            "TTS",
            "ASR",
            "快捷键",
        ];
        let files = [
            ("plugin.toml", TOML),
            ("messages/en.json", EN_MESSAGES),
            (
                "messages/zh-CN.json",
                include_str!("../messages/zh-CN.json"),
            ),
            (
                "skills/tft/SKILL.md",
                include_str!("../skills/tft/SKILL.md"),
            ),
            ("app/home.html", HOME_HTML_TEMPLATE),
            ("app/mini.html", MINI_HTML_TEMPLATE),
            ("app/cards/comp.html", COMP_CARD_TEMPLATE),
            ("app/cards/item.html", ITEM_CARD_TEMPLATE),
            ("app/cards/augment.html", AUGMENT_CARD_TEMPLATE),
            ("app/cards/match_recap.html", MATCH_RECAP_CARD_TEMPLATE),
            (
                "automations/queue-ready-notify.luau",
                include_str!("../automations/queue-ready-notify.luau"),
            ),
            (
                "automations/plan-applied-hint.luau",
                include_str!("../automations/plan-applied-hint.luau"),
            ),
            (
                "automations/match-recap-card.luau",
                include_str!("../automations/match-recap-card.luau"),
            ),
            (
                "automations/post-game-coach.luau",
                include_str!("../automations/post-game-coach.luau"),
            ),
            ("README.md", include_str!("../README.md")),
        ];
        for (name, content) in files {
            for word in banned {
                assert!(!content.contains(word), "{name} 包含禁用术语：{word}");
            }
        }
    }
}
