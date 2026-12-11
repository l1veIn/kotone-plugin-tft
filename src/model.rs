//! 核心数据模型：赛季动态资料、小队目标、今日吃分统计、近期战绩与共享状态。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 插件设置与运行开关（由宿主 `kotone/settings.get` 与 `sources_changed` 同步）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfig {
    pub cache_ttl_hours: u64,
    pub preferred_source: String,
    pub auto_copy_team_code: bool,
    pub custom_cdn_base: String,
    pub meta_data_enabled: bool,
    pub lcu_read_enabled: bool,
    pub team_planner_enabled: bool,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            cache_ttl_hours: 6,
            preferred_source: "auto".to_string(),
            auto_copy_team_code: true,
            custom_cdn_base: String::new(),
            meta_data_enabled: true,
            lcu_read_enabled: true,
            team_planner_enabled: true,
        }
    }
}

impl PluginConfig {
    pub fn apply_kotone_settings(&mut self, values: Option<&Map<String, Value>>) {
        let Some(map) = values else {
            return;
        };
        if let Some(h) = map.get("cache_ttl_hours").and_then(Value::as_u64) {
            self.cache_ttl_hours = h.clamp(1, 24);
        } else if let Some(h) = map.get("cache_ttl_hours").and_then(Value::as_f64) {
            self.cache_ttl_hours = (h.round() as u64).clamp(1, 24);
        }
        if let Some(src) = map.get("preferred_source").and_then(Value::as_str) {
            if matches!(src, "auto" | "tencent" | "cdragon") {
                self.preferred_source = src.to_string();
            }
        }
        if let Some(b) = map.get("auto_copy_team_code").and_then(Value::as_bool) {
            self.auto_copy_team_code = b;
        }
        if let Some(url) = map.get("custom_cdn_base").and_then(Value::as_str) {
            self.custom_cdn_base = url.trim().trim_end_matches('/').to_string();
        }
    }
}

/// 动态拉取的当前赛季完整资料库（代码里不硬编码任何具体赛季）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TftCatalog {
    /// 赛季标识（例如 `TFTSet19` / `TFTSet18`）
    pub set_id: String,
    /// 国服赛季原始标记（例如 `2026.S19`）
    pub season: String,
    /// 版本号（例如 `16.24`）
    pub patch: String,
    /// 生效数据来源：`tencent` / `cdragon` / `cache` / `empty`
    pub source: String,
    /// 最近同步时间（RFC3339）
    pub fetched_at: String,
    pub champions: Vec<Champion>,
    pub items: Vec<Item>,
    pub augments: Vec<Augment>,
    pub traits: Vec<TraitInfo>,
    pub comps: Vec<Comp>,
    /// 来自 CommunityDragon `tftchampions-teamplanner.json` 的小队规划器编码表。
    pub team_planner: Vec<TeamPlannerEntry>,
    /// 对应 `tftchampions-teamplanner.json` 生效的顶层 set key（用于拼装官方阵容码后缀）。
    pub team_planner_set_key: String,
}

impl TftCatalog {
    pub fn is_empty(&self) -> bool {
        self.champions.is_empty() && self.items.is_empty() && self.augments.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Champion {
    pub id: String,
    pub api_name: String,
    pub name: String,
    pub title: String,
    pub cost: u8,
    pub traits: Vec<String>,
    pub trait_ids: Vec<String>,
    pub role: String,
    pub skill_name: String,
    pub skill_desc: String,
    pub rec_items: Vec<String>,
    pub team_planner_code: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub api_name: String,
    pub name: String,
    /// `component` / `completed` / `emblem` / `artifact` / `radiant` / `support` / `other`
    pub kind: String,
    pub effect: String,
    /// 合成所需的两个基础散件（已解析为中文散件名）
    pub formula: Vec<String>,
    /// 合成所需的原始散件标识（如 `DA_Component_BFSword` 或 `equipId`）
    pub formula_ids: Vec<String>,
    pub trait_name: Option<String>,
    pub keywords: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Augment {
    pub id: String,
    pub api_name: String,
    pub name: String,
    /// `silver` / `gold` / `prismatic` / `unknown`
    pub tier_rarity: String,
    pub description: String,
    pub trait_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraitBreakpoint {
    pub count: u32,
    pub effect: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraitInfo {
    pub id: String,
    pub api_name: String,
    pub name: String,
    /// `race` / `job` / `trait`
    pub category: String,
    pub description: String,
    pub breakpoints: Vec<TraitBreakpoint>,
    pub champions: Vec<String>,
    pub emblem_name: Option<String>,
    pub emblem_formula: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompUnit {
    pub api_name: String,
    pub name: String,
    pub cost: u8,
    pub is_carry: bool,
    pub three_star: bool,
    pub items: Vec<String>,
    pub position: String,
    pub team_planner_code: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompTrait {
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comp {
    pub id: String,
    pub name: String,
    /// 评级（SS / S / A / B）
    pub tier: String,
    /// 节奏：`reroll` / `fast8` / `fast9`
    pub tempo: String,
    pub target_level: u8,
    pub units: Vec<CompUnit>,
    pub traits: Vec<CompTrait>,
    pub carry_name: String,
    pub carry_items: Vec<String>,
    pub backup_items: Vec<String>,
    pub priority_components: Vec<String>,
    pub recommended_augments: Vec<String>,
    pub replace_augments: Vec<String>,
    pub early_tip: String,
    pub roll_tip: String,
    pub item_tip: String,
    pub position_tip: String,
    pub team_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamPlannerEntry {
    pub set_key: String,
    pub character_id: String,
    pub display_name: String,
    pub tier: u8,
    pub team_planner_code: u32,
    pub traits: Vec<String>,
}

/// 当前锁定的目标阵容（同步写入 `[state].targetComp`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TargetComp {
    pub comp_id: String,
    pub name: String,
    pub team_code: String,
    pub champions: Vec<String>,
    pub priority_components: Vec<String>,
    pub written_to_client: bool,
    pub updated_at: String,
}

/// 今日云顶战绩统计（按本地自然日重置）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TodayStats {
    pub games: u32,
    pub top4: u32,
    pub wins: u32,
    pub avg_placement: f64,
    /// 正数表示连吃分（前四），负数表示连老五以下
    pub streak: i32,
}

/// 单局云顶结算明细（来自 LCU `GET /lol-match-history/v1/products/tft/{puuid}/matches`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TftMatchRecord {
    pub game_id: u64,
    pub queue_id: u32,
    pub queue_name: String,
    pub placement: u8,
    pub top4: bool,
    pub win: bool,
    pub level: u8,
    pub duration_seconds: u64,
    pub game_datetime_ms: u64,
    pub traits: Vec<String>,
    pub units: Vec<String>,
    pub augments: Vec<String>,
}

/// 同步到 Kotone 共享状态表的顶层状态快照。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TftWorldState {
    pub connected: bool,
    pub phase: String,
    pub in_tft_match: bool,
    pub queue_id: u32,
    pub queue_name: String,
    pub set_id: String,
    pub patch: String,
    pub target_comp: Option<TargetComp>,
    pub today: TodayStats,
}

impl TftWorldState {
    pub fn to_patch_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| serde_json::json!({}))
    }
}

/// 严格判断一个队列 / 模式 / 地图是否属于云顶之弈。
pub fn is_tft_queue(game_mode: Option<&str>, map_id: Option<u32>, queue_id: Option<u32>) -> bool {
    if let Some(mode) = game_mode {
        if mode.eq_ignore_ascii_case("TFT") {
            return true;
        }
    }
    if map_id == Some(22) {
        return true;
    }
    matches!(
        queue_id,
        Some(1090 | 1100 | 1110 | 1130 | 1160 | 1210 | 1220)
    )
}

/// 云顶队列中文名映射。
pub fn tft_queue_name(queue_id: u32) -> &'static str {
    match queue_id {
        1090 => "匹配模式",
        1100 => "排位模式",
        1110 => "新手教程",
        1130 => "狂暴模式",
        1160 => "双人作战",
        1210 => "恭喜发财",
        1220 => "赛季回归",
        0 => "",
        _ => "云顶之弈",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_all_tft_queues_and_rejects_summoners_rift() {
        assert!(is_tft_queue(Some("TFT"), None, None));
        assert!(is_tft_queue(None, Some(22), None));
        for q in [1090, 1100, 1110, 1130, 1160, 1210, 1220] {
            assert!(is_tft_queue(None, None, Some(q)), "queue {q}");
        }
        assert!(!is_tft_queue(Some("CLASSIC"), Some(11), Some(420)));
        assert!(!is_tft_queue(Some("ARAM"), Some(12), Some(450)));
        assert!(!is_tft_queue(Some("CHERRY"), Some(30), Some(1700)));
    }
}
