//! 官方云顶之弈小队规划器十六进制阵容码动态编解码器。
//!
//! 兼容 Riot 官方小队规划器阵容码格式：
//! - `02` 版本头（现行格式）：`02` + 10 个 3 位十六进制槽位（空槽填 `000`）+ 赛季标识后缀（如 `TFTSet18`）
//! - `01` 版本头（兼容旧格式）：`01` + 10 个 2 位或 3 位十六进制槽位 + 可选 `TFTSet{N}` 后缀
//!
//! 所有弈子编号均从 CommunityDragon `tftchampions-teamplanner.json` 动态解析，绝不硬编码任何赛季。

use crate::fuzzy::{best_match_score, canonical_hero_slug, expand_champion_query};
use crate::model::{Champion, TeamPlannerEntry};

/// 官方小队规划器最大槽位数。
pub const TEAM_PLANNER_SLOTS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedTeamCode {
    pub version: String,
    pub set_key: String,
    pub codes: Vec<u32>,
}

/// 将最多 10 个 `team_planner_code` 编码为官方 `02` 版本头十六进制阵容码。
pub fn encode_v2(codes: &[u32], set_key: &str) -> String {
    let mut out = String::with_capacity(2 + TEAM_PLANNER_SLOTS * 3 + set_key.len());
    out.push_str("02");
    for i in 0..TEAM_PLANNER_SLOTS {
        let code = codes.get(i).copied().unwrap_or(0) & 0x0FFF;
        out.push_str(&format!("{code:03x}"));
    }
    if !set_key.is_empty() {
        out.push_str(set_key);
    }
    out
}

/// 将最多 10 个 8-bit `team_planner_code` 编码为兼容的 `01` 版本头阵容码。
pub fn encode_v1(codes: &[u32], set_key: &str) -> String {
    let mut out = String::with_capacity(2 + TEAM_PLANNER_SLOTS * 2 + set_key.len());
    out.push_str("01");
    for i in 0..TEAM_PLANNER_SLOTS {
        let code = codes.get(i).copied().unwrap_or(0) & 0xFF;
        out.push_str(&format!("{code:02x}"));
    }
    if !set_key.is_empty() {
        out.push_str(set_key);
    }
    out
}

/// 解码官方 `01` / `02` 阵容码。
pub fn decode_team_code(raw: &str) -> Result<DecodedTeamCode, String> {
    let s = raw.trim();
    if s.len() < 4 {
        return Err("阵容码长度不足".to_string());
    }
    let version = &s[..2];
    if version != "01" && version != "02" {
        return Err(format!("不支持的阵容码版本头：{version}（仅支持 01 / 02）"));
    }

    let body_and_suffix = &s[2..];
    // 查找末尾的 `TFTSet...`（不区分大小写）
    let (hex_part, set_key) = if let Some(idx) = find_set_suffix(body_and_suffix) {
        (&body_and_suffix[..idx], body_and_suffix[idx..].to_string())
    } else {
        (body_and_suffix, String::new())
    };

    if !hex_part.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("阵容码主体包含非十六进制字符".to_string());
    }

    let slot_width = if version == "02" || hex_part.len() == TEAM_PLANNER_SLOTS * 3 {
        3
    } else {
        2
    };

    if hex_part.is_empty() || !hex_part.len().is_multiple_of(slot_width) {
        return Err(format!(
            "阵容码十六进制长度 {} 与版本 {version}（每槽 {slot_width} 位）不匹配",
            hex_part.len()
        ));
    }

    let mut codes = Vec::new();
    for chunk in hex_part.as_bytes().chunks(slot_width) {
        let hex_str = std::str::from_utf8(chunk).map_err(|e| e.to_string())?;
        let val =
            u32::from_str_radix(hex_str, 16).map_err(|_| format!("无效十六进制槽位：{hex_str}"))?;
        if val != 0 {
            codes.push(val);
        }
    }

    Ok(DecodedTeamCode {
        version: version.to_string(),
        set_key,
        codes,
    })
}

fn find_set_suffix(s: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    lower.find("tftset")
}

/// 根据 `TeamPlannerEntry` 或当前赛季 `Champion` 解析弈子的 `team_planner_code`。
pub fn resolve_champion_planner_code(
    query: &str,
    champions: &[Champion],
    planner_entries: &[TeamPlannerEntry],
) -> Option<(u32, String)> {
    let slug = canonical_hero_slug(query);
    let expanded = expand_champion_query(query);

    // 1. 先匹配当前赛季 champions 表
    let mut best_champ: Option<(f64, &Champion)> = None;
    for ch in champions {
        let ch_slug = canonical_hero_slug(&ch.api_name);
        let score = if !slug.is_empty() && ch_slug == slug {
            1.0
        } else {
            best_match_score(&expanded, &[&ch.name, &ch.api_name, &ch.title, &ch_slug])
        };
        if score >= 0.65 && best_champ.is_none_or(|(s, _)| score > s) {
            best_champ = Some((score, ch));
        }
    }
    if let Some((_, ch)) = best_champ {
        if let Some(code) = ch.team_planner_code {
            return Some((code, ch.name.clone()));
        }
        // 用 champion 的 slug 去 planner_entries 里补查
        let ch_slug = canonical_hero_slug(&ch.api_name);
        if let Some(entry) = planner_entries
            .iter()
            .find(|e| canonical_hero_slug(&e.character_id) == ch_slug)
        {
            return Some((entry.team_planner_code, ch.name.clone()));
        }
    }

    // 2. 直接匹配 planner_entries
    let mut best_entry: Option<(f64, &TeamPlannerEntry)> = None;
    for entry in planner_entries {
        let e_slug = canonical_hero_slug(&entry.character_id);
        let score = if !slug.is_empty() && e_slug == slug {
            1.0
        } else {
            best_match_score(
                &expanded,
                &[&entry.display_name, &entry.character_id, &e_slug],
            )
        };
        if score >= 0.65 && best_entry.is_none_or(|(s, _)| score > s) {
            best_entry = Some((score, entry));
        }
    }
    best_entry.map(|(_, e)| (e.team_planner_code, e.display_name.clone()))
}

/// 将一组弈子编码为官方阵容码，返回 `(team_code, resolved_names, resolved_codes)`。
pub fn encode_champions(
    names: &[String],
    champions: &[Champion],
    planner_entries: &[TeamPlannerEntry],
    set_key: &str,
) -> (String, Vec<String>, Vec<u32>) {
    let mut codes = Vec::new();
    let mut resolved_names = Vec::new();
    for raw in names.iter().take(TEAM_PLANNER_SLOTS) {
        if let Some((code, name)) = resolve_champion_planner_code(raw, champions, planner_entries) {
            if !codes.contains(&code) {
                codes.push(code);
                resolved_names.push(name);
            }
        }
    }
    let team_code = if codes.is_empty() {
        String::new()
    } else {
        encode_v2(&codes, set_key)
    };
    (team_code, resolved_names, codes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_v2_team_code() {
        let codes = vec![14, 25, 1026, 4095];
        let encoded = encode_v2(&codes, "TFTSet18");
        assert!(encoded.starts_with("02"));
        assert!(encoded.ends_with("TFTSet18"));
        assert_eq!(encoded.len(), 2 + 30 + "TFTSet18".len());

        let decoded = decode_team_code(&encoded).expect("v2 应当成功解码");
        assert_eq!(decoded.version, "02");
        assert_eq!(decoded.set_key, "TFTSet18");
        assert_eq!(decoded.codes, codes);
    }

    #[test]
    fn decodes_legacy_v1_team_code() {
        let codes = vec![0x0e, 0x1a, 0xff];
        let encoded = encode_v1(&codes, "TFTSet17");
        let decoded = decode_team_code(&encoded).expect("v1 应当成功解码");
        assert_eq!(decoded.version, "01");
        assert_eq!(decoded.set_key, "TFTSet17");
        assert_eq!(decoded.codes, codes);

        // 也兼容不带赛季后缀的旧 01 码
        let raw_no_suffix = "010e1aff00000000000000";
        let dec2 = decode_team_code(raw_no_suffix).expect("无后缀 v1 应当成功解码");
        assert_eq!(dec2.codes, vec![0x0e, 0x1a, 0xff]);
        assert!(dec2.set_key.is_empty());
    }

    #[test]
    fn rejects_malformed_team_codes() {
        assert!(decode_team_code("").is_err());
        assert!(decode_team_code("99000000").is_err());
        assert!(decode_team_code("02zzzzzzTFTSet18").is_err());
        assert!(decode_team_code("021234TFTSet18").is_err());
    }
}
