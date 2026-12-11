//! 8 个原子 `tft.*` MCP 工具实现。

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use crate::engine::TftEngine;
use crate::fuzzy::{
    best_match_score, canonical_hero_slug, expand_champion_query, expand_item_query, normalize,
};
use crate::model::{Augment, Champion, Comp, Item, TargetComp, TftCatalog, TraitInfo};
use crate::system;
use crate::team_code;

#[derive(Debug, Clone)]
pub struct ToolOutcome {
    pub text: String,
    pub structured: Option<Value>,
    pub is_error: bool,
}

impl ToolOutcome {
    fn ok(text: impl Into<String>, structured: Option<Value>) -> Self {
        Self {
            text: text.into(),
            structured,
            is_error: false,
        }
    }

    fn err(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            structured: None,
            is_error: true,
        }
    }
}

pub fn result_to_mcp_json(outcome: ToolOutcome) -> Value {
    let mut obj = json!({
        "content": [{ "type": "text", "text": outcome.text }],
        "isError": outcome.is_error,
    });
    if let Some(sc) = outcome.structured {
        if let Some(map) = obj.as_object_mut() {
            map.insert("structuredContent".to_string(), sc);
        }
    }
    obj
}

pub async fn call(
    engine: &TftEngine,
    name: &str,
    args: &Map<String, Value>,
) -> Option<ToolOutcome> {
    match name {
        "tft.comps" => Some(tool_comps(engine, args).await),
        "tft.item" => Some(tool_item(engine, args).await),
        "tft.augment" => Some(tool_augment(engine, args).await),
        "tft.champion" => Some(tool_champion(engine, args).await),
        "tft.trait" => Some(tool_trait(engine, args).await),
        "tft.plan_apply" => Some(tool_plan_apply(engine, args).await),
        "tft.matches" => Some(tool_matches(engine, args).await),
        "tft.overview" => Some(tool_overview(engine, args).await),
        _ => None,
    }
}

fn str_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn str_array_arg(args: &Map<String, Value>, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn usize_arg(
    args: &Map<String, Value>,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(min, max))
        .unwrap_or(default)
}

fn bool_arg(args: &Map<String, Value>, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn resolve_component_name(raw: &str, catalog: &TftCatalog) -> String {
    let queries = expand_item_query(raw);
    let mut best: Option<(f64, &Item)> = None;
    for it in catalog.items.iter().filter(|i| i.kind == "component") {
        let score = best_match_score(&queries, &[&it.name, &it.api_name, &it.keywords]);
        if score >= 0.60 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, it));
        }
    }
    if let Some((_, it)) = best {
        return it.name.clone();
    }
    // 兜底匹配常青散件标准中文名
    queries
        .get(1)
        .cloned()
        .unwrap_or_else(|| raw.trim().to_string())
}

fn find_item<'a>(query: &str, catalog: &'a TftCatalog) -> Option<&'a Item> {
    let queries = expand_item_query(query);
    let mut best: Option<(f64, &Item)> = None;
    for it in &catalog.items {
        let score = best_match_score(&queries, &[&it.name, &it.api_name, &it.keywords]);
        if score >= 0.60 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, it));
        }
    }
    best.map(|(_, it)| it)
}

fn find_champion<'a>(query: &str, catalog: &'a TftCatalog) -> Option<&'a Champion> {
    let queries = expand_champion_query(query);
    let slug = canonical_hero_slug(query);
    let mut best: Option<(f64, &Champion)> = None;
    for ch in &catalog.champions {
        let ch_slug = canonical_hero_slug(&ch.api_name);
        let score = if !slug.is_empty() && ch_slug == slug {
            1.0
        } else {
            best_match_score(&queries, &[&ch.name, &ch.api_name, &ch.title, &ch_slug])
        };
        if score >= 0.60 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, ch));
        }
    }
    best.map(|(_, ch)| ch)
}

fn find_trait<'a>(query: &str, catalog: &'a TftCatalog) -> Option<&'a TraitInfo> {
    let queries = vec![normalize(query)];
    let mut best: Option<(f64, &TraitInfo)> = None;
    for tr in &catalog.traits {
        let score = best_match_score(&queries, &[&tr.name, &tr.api_name]);
        if score >= 0.58 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, tr));
        }
    }
    best.map(|(_, tr)| tr)
}

fn find_comp<'a>(
    comp_id: Option<&str>,
    query: Option<&str>,
    catalog: &'a TftCatalog,
) -> Option<&'a Comp> {
    if let Some(cid) = comp_id {
        if let Some(c) = catalog.comps.iter().find(|c| c.id == cid) {
            return Some(c);
        }
    }
    if let Some(q) = query {
        let q_norm = vec![normalize(q)];
        let mut best: Option<(f64, &Comp)> = None;
        for c in &catalog.comps {
            let mut score = best_match_score(&q_norm, &[&c.name, &c.carry_name]);
            for tr in &c.traits {
                score = score.max(best_match_score(&q_norm, &[&tr.name]) * 0.9);
            }
            if score >= 0.55 && best.is_none_or(|(s, _)| score > s) {
                best = Some((score, c));
            }
        }
        return best.map(|(_, c)| c);
    }
    None
}

fn find_augment<'a>(query: &str, catalog: &'a TftCatalog) -> Option<(f64, &'a Augment)> {
    let q_norm = vec![normalize(query)];
    let mut best: Option<(f64, &Augment)> = None;
    for aug in &catalog.augments {
        let score = best_match_score(&q_norm, &[&aug.name, &aug.api_name]);
        if score >= 0.52 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, aug));
        }
    }
    best
}

fn tier_weight(tier: &str) -> f64 {
    match tier.to_ascii_uppercase().as_str() {
        "SS" | "S+" => 4.0,
        "S" => 3.0,
        "A+" | "A" => 2.0,
        "B" => 1.0,
        _ => 0.5,
    }
}

fn comp_to_card_json(c: &Comp, fit_reason: Option<&str>) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "tier": c.tier,
        "tempo": c.tempo,
        "targetLevel": c.target_level,
        "carryName": c.carry_name,
        "carryItems": c.carry_items,
        "backupItems": c.backup_items,
        "priorityComponents": c.priority_components,
        "traits": c.traits,
        "units": c.units,
        "recommendedAugments": c.recommended_augments,
        "earlyTip": c.early_tip,
        "rollTip": c.roll_tip,
        "itemTip": c.item_tip,
        "positionTip": c.position_tip,
        "teamCode": c.team_code,
        "fitReason": fit_reason.unwrap_or(""),
    })
}

/// 1. `tft.comps`：按阵容名/弈子/羁绊/散件/节奏检索当前赛季主流阵容。
async fn tool_comps(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let force_refresh = bool_arg(args, "forceRefresh");
    let catalog = match engine.ensure_catalog(force_refresh).await {
        Ok(c) => c,
        Err(e) => return ToolOutcome::err(format!("暂时无法获取云顶赛季资料：{e}")),
    };

    let query = str_arg(args, "query");
    let champion_q = str_arg(args, "champion");
    let trait_q = str_arg(args, "trait");
    let tempo = str_arg(args, "tempo").unwrap_or("all");
    let raw_components = str_array_arg(args, "components");
    let limit = usize_arg(args, "limit", 6, 1, 20);

    let resolved_components: Vec<String> = raw_components
        .iter()
        .map(|c| resolve_component_name(c, &catalog))
        .collect();
    let champ_expanded = champion_q.map(expand_champion_query);
    let trait_norm = trait_q.map(|t| vec![normalize(t)]);
    let query_norm = query.map(|q| vec![normalize(q)]);

    let mut scored: Vec<(f64, String, &Comp)> = Vec::new();
    for comp in &catalog.comps {
        if tempo != "all" && comp.tempo != tempo {
            continue;
        }
        let mut score = tier_weight(&comp.tier);
        let mut reasons = Vec::new();

        if let Some(ref qn) = query_norm {
            let mut s = best_match_score(qn, &[&comp.name, &comp.carry_name]);
            for tr in &comp.traits {
                s = s.max(best_match_score(qn, &[&tr.name]));
            }
            for u in &comp.units {
                s = s.max(best_match_score(qn, &[&u.name]) * 0.9);
            }
            if s < 0.55 {
                continue;
            }
            score += s * 6.0;
        }

        if let Some(ref cq) = champ_expanded {
            let matched = comp.units.iter().any(|u| {
                let slug = canonical_hero_slug(&u.api_name);
                best_match_score(cq, &[&u.name, &u.api_name, &slug]) >= 0.72
            });
            if !matched {
                continue;
            }
            let is_carry = best_match_score(cq, &[&comp.carry_name]) >= 0.72;
            score += if is_carry { 5.0 } else { 3.0 };
            reasons.push(if is_carry {
                format!("主C含{}", comp.carry_name)
            } else {
                "阵容含目标弈子".to_string()
            });
        }

        if let Some(ref tq) = trait_norm {
            let matched = comp
                .traits
                .iter()
                .any(|tr| best_match_score(tq, &[&tr.name]) >= 0.65);
            if !matched {
                continue;
            }
            score += 4.0;
        }

        if !resolved_components.is_empty() {
            let mut hits = 0usize;
            for rc in &resolved_components {
                if comp.priority_components.iter().any(|p| p == rc) {
                    hits += 2;
                } else {
                    // 检查主 C 装备配方是否包含该散件
                    let in_carry_formula = comp.carry_items.iter().any(|ci| {
                        catalog
                            .items
                            .iter()
                            .find(|it| it.name == *ci)
                            .is_some_and(|it| it.formula.iter().any(|f| f == rc))
                    });
                    if in_carry_formula {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                score += (hits as f64) * 1.5;
                reasons.push(format!("匹配散件得分 {hits}"));
            }
        }

        scored.push((score, reasons.join(" · "), comp));
    }

    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let selected: Vec<Value> = scored
        .iter()
        .take(limit)
        .map(|(_, reason, c)| comp_to_card_json(c, (!reason.is_empty()).then_some(reason.as_str())))
        .collect();

    let st = engine.state();
    let cfg = engine.config();
    let summary = if selected.is_empty() {
        format!(
            "当前赛季（{} / {}）未找到符合条件的阵容（资料库共 {} 套主流阵容）。",
            catalog.set_id,
            catalog.patch,
            catalog.comps.len()
        )
    } else {
        let top_names: Vec<String> = scored
            .iter()
            .take(3)
            .map(|(_, _, c)| format!("[{}] {}（主C {}）", c.tier, c.name, c.carry_name))
            .collect();
        format!(
            "当前 {}（{}）推荐 {} 套阵容：{}",
            catalog.set_id,
            catalog.patch,
            selected.len(),
            top_names.join("；")
        )
    };

    ToolOutcome::ok(
        summary,
        Some(json!({
            "setId": catalog.set_id,
            "season": catalog.season,
            "patch": catalog.patch,
            "source": catalog.source,
            "connected": st.connected,
            "teamPlannerEnabled": cfg.team_planner_enabled,
            "targetCompId": st.target_comp.as_ref().map(|t| t.comp_id.as_str()).unwrap_or(""),
            "comps": selected,
        })),
    )
}

/// 2. `tft.item`：单件查配方与效果，或 2–8 散件反查全部高优先级可合成装备组合。
async fn tool_item(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let catalog = match engine.ensure_catalog(false).await {
        Ok(c) => c,
        Err(e) => return ToolOutcome::err(format!("暂时无法获取云顶装备资料：{e}")),
    };

    let raw_components = str_array_arg(args, "components");
    let query = str_arg(args, "query");
    let comp_hint = str_arg(args, "comp");
    let limit = usize_arg(args, "limit", 10, 1, 20);

    let active_target = engine.state().target_comp;
    let target_comp = comp_hint
        .and_then(|h| find_comp(Some(h), Some(h), &catalog))
        .or_else(|| {
            active_target
                .as_ref()
                .and_then(|t| find_comp(Some(&t.comp_id), Some(&t.name), &catalog))
        });

    let mut preferred_items: HashSet<String> = HashSet::new();
    let mut backup_items: HashSet<String> = HashSet::new();
    if let Some(c) = target_comp {
        for it in &c.carry_items {
            preferred_items.insert(it.clone());
        }
        for u in &c.units {
            for it in &u.items {
                preferred_items.insert(it.clone());
            }
        }
        for it in &c.backup_items {
            backup_items.insert(it.clone());
        }
    }

    // 模式 A：传入 2–8 个散件，反查全部高优先级可合成成装及组合
    if raw_components.len() >= 2 {
        let resolved: Vec<String> = raw_components
            .iter()
            .map(|c| resolve_component_name(c, &catalog))
            .collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for c in &resolved {
            *counts.entry(c.clone()).or_insert(0) += 1;
        }

        let mut craftable: Vec<(i32, &Item, bool)> = Vec::new();
        for it in &catalog.items {
            if it.formula.len() != 2 {
                continue;
            }
            let a = &it.formula[0];
            let b = &it.formula[1];
            let can_build = if a == b {
                counts.get(a).copied().unwrap_or(0) >= 2
            } else {
                counts.get(a).copied().unwrap_or(0) >= 1 && counts.get(b).copied().unwrap_or(0) >= 1
            };
            if !can_build {
                continue;
            }
            let mut prio = if it.kind == "completed" { 10 } else { 6 };
            let fits_target = preferred_items.contains(&it.name);
            if fits_target {
                prio += 40;
            } else if backup_items.contains(&it.name) {
                prio += 20;
            }
            // 在当前赛季主流阵容中出场频次加分
            let freq = catalog
                .comps
                .iter()
                .filter(|c| {
                    c.carry_items.iter().any(|x| x == &it.name)
                        || c.units
                            .iter()
                            .any(|u| u.items.iter().any(|x| x == &it.name))
                })
                .count() as i32;
            prio += freq.min(15);
            craftable.push((prio, it, fits_target));
        }

        craftable.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));

        // 当散件 >= 4 个时，额外计算不冲突的两件套同时合成组合
        let mut combos: Vec<Value> = Vec::new();
        if resolved.len() >= 4 {
            let top_slice = &craftable[..craftable.len().min(12)];
            let mut seen_pair: HashSet<(String, String)> = HashSet::new();
            for i in 0..top_slice.len() {
                for j in (i + 1)..top_slice.len() {
                    let it1 = top_slice[i].1;
                    let it2 = top_slice[j].1;
                    let mut needed: HashMap<&str, usize> = HashMap::new();
                    for f in it1.formula.iter().chain(it2.formula.iter()) {
                        *needed.entry(f.as_str()).or_insert(0) += 1;
                    }
                    let ok = needed
                        .iter()
                        .all(|(k, &need)| counts.get(*k).copied().unwrap_or(0) >= need);
                    if ok {
                        let key = if it1.name <= it2.name {
                            (it1.name.clone(), it2.name.clone())
                        } else {
                            (it2.name.clone(), it1.name.clone())
                        };
                        if seen_pair.insert(key) {
                            combos.push(json!({
                                "items": [it1.name, it2.name],
                                "formulas": [it1.formula, it2.formula],
                                "score": top_slice[i].0 + top_slice[j].0,
                            }));
                        }
                    }
                }
            }
            combos.sort_by(|a, b| {
                b["score"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&a["score"].as_i64().unwrap_or(0))
            });
            combos.truncate(4);
        }

        let items_json: Vec<Value> = craftable
            .iter()
            .take(limit)
            .map(|(prio, it, fits)| {
                json!({
                    "name": it.name,
                    "kind": it.kind,
                    "formula": it.formula,
                    "effect": it.effect,
                    "fitsTarget": fits,
                    "priorityScore": prio,
                })
            })
            .collect();

        let top_names: Vec<&str> = craftable
            .iter()
            .take(4)
            .map(|(_, it, _)| it.name.as_str())
            .collect();
        let summary = if top_names.is_empty() {
            format!("散件 [{}] 暂未匹配到可合成成装。", resolved.join("、"))
        } else {
            format!(
                "散件 [{}] 可优先合成：{}（共 {} 件可选）",
                resolved.join("、"),
                top_names.join("、"),
                craftable.len()
            )
        };

        return ToolOutcome::ok(
            summary,
            Some(json!({
                "mode": "components",
                "components": resolved,
                "targetCompName": target_comp.map(|c| c.name.as_str()).unwrap_or(""),
                "craftable": items_json,
                "combos": combos,
            })),
        );
    }

    // 模式 B：单件查配方与效果
    let Some(q) = query else {
        return ToolOutcome::err(
            "请传入要查询的装备名称（query），或传入 2–8 个散件（components）",
        );
    };

    let Some(it) = find_item(q, &catalog) else {
        return ToolOutcome::err(format!("当前赛季未找到与「{q}」匹配的装备或散件"));
    };

    // 如果是基础散件，列出由它合成的全部常规成装
    let builds_into: Vec<Value> = if it.kind == "component" {
        catalog
            .items
            .iter()
            .filter(|other| other.formula.iter().any(|f| f == &it.name))
            .take(limit)
            .map(|other| {
                json!({
                    "name": other.name,
                    "kind": other.kind,
                    "formula": other.formula,
                    "effect": other.effect,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    let used_by: Vec<String> = catalog
        .comps
        .iter()
        .filter(|c| {
            c.carry_items.iter().any(|x| x == &it.name)
                || c.units
                    .iter()
                    .any(|u| u.items.iter().any(|x| x == &it.name))
        })
        .take(5)
        .map(|c| format!("{}（{}）", c.carry_name, c.name))
        .collect();

    let formula_txt = if it.formula.is_empty() {
        "基础散件或特殊装备".to_string()
    } else {
        it.formula.join(" + ")
    };

    let summary = format!("{}（{}）：{}", it.name, formula_txt, first_line(&it.effect));

    ToolOutcome::ok(
        summary,
        Some(json!({
            "mode": "single",
            "item": {
                "name": it.name,
                "kind": it.kind,
                "formula": it.formula,
                "effect": it.effect,
                "usedBy": used_by,
            },
            "buildsInto": builds_into,
        })),
    )
}

/// 3. `tft.augment`：1–3 个强化符文模糊纠偏 + 品质 + 梯队参考（绝不裸露胜率数字）+ 目标阵容契合度。
async fn tool_augment(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let catalog = match engine.ensure_catalog(false).await {
        Ok(c) => c,
        Err(e) => return ToolOutcome::err(format!("暂时无法获取强化符文资料：{e}")),
    };

    let inputs = str_array_arg(args, "augments");
    if inputs.is_empty() {
        return ToolOutcome::err("请传入 1 到 3 个强化符文名称（augments）");
    }

    let comp_hint = str_arg(args, "comp");
    let stage = str_arg(args, "stage").unwrap_or("");
    let active_target = engine.state().target_comp;
    let target_comp = comp_hint
        .and_then(|h| find_comp(Some(h), Some(h), &catalog))
        .or_else(|| {
            active_target
                .as_ref()
                .and_then(|t| find_comp(Some(&t.comp_id), Some(&t.name), &catalog))
        });

    let positions = ["左", "中", "右"];
    let mut slots = Vec::new();
    let mut best_idx = 0usize;
    let mut best_score = -1.0_f64;

    for (idx, raw_name) in inputs.iter().take(3).enumerate() {
        let pos = positions.get(idx).copied().unwrap_or("中");
        let matched = find_augment(raw_name, &catalog);

        let (matched_name, rarity, desc, match_conf) = match matched {
            Some((conf, aug)) => (
                aug.name.clone(),
                aug.tier_rarity.clone(),
                aug.description.clone(),
                conf,
            ),
            None => (
                raw_name.clone(),
                "unknown".to_string(),
                "当前赛季静态资料中未检索到完全同名符文，请核对字面。".to_string(),
                0.0,
            ),
        };

        // 计算在主流阵容中的推荐频次（只生成定性梯队参考，绝不输出任何胜率数字）
        let mut recomm_hits = 0usize;
        let mut replace_hits = 0usize;
        for c in &catalog.comps {
            if c.recommended_augments.iter().any(|a| a == &matched_name) {
                recomm_hits += 1;
            } else if c.replace_augments.iter().any(|a| a == &matched_name) {
                replace_hits += 1;
            }
        }

        let is_econ = desc.contains("金币") || desc.contains("经验") || desc.contains("刷新");
        let is_item = desc.contains("散件")
            || desc.contains("装备")
            || desc.contains("锻造器")
            || desc.contains("纹章");

        let tier_ref = if recomm_hits >= 3 {
            "S"
        } else if recomm_hits >= 1 || replace_hits >= 2 {
            "A"
        } else if is_econ || is_item {
            "A-"
        } else if match_conf > 0.0 {
            "B"
        } else {
            "-"
        };

        // 结合目标阵容评估契合度
        let (fit_label, mut score, reason) = if let Some(tc) = target_comp {
            if tc.recommended_augments.iter().any(|a| a == &matched_name) {
                (
                    "极佳",
                    95.0,
                    format!("「{}」官方首选强化，直接贴合核心节奏", tc.name),
                )
            } else if tc.replace_augments.iter().any(|a| a == &matched_name) {
                (
                    "良好",
                    82.0,
                    format!("「{}」高兼容备选强化，稳健过渡", tc.name),
                )
            } else if tc
                .traits
                .iter()
                .any(|tr| desc.contains(&tr.name) || matched_name.contains(&tr.name))
            {
                (
                    "契合",
                    85.0,
                    format!("直接联动目标阵容「{}」核心羁绊", tc.name),
                )
            } else if tc.tempo == "fast9" && is_econ {
                (
                    "契合",
                    78.0,
                    "经济/经验类强化，帮助速九阵容提前拉人口".to_string(),
                )
            } else if is_item {
                (
                    "可用",
                    72.0,
                    "提供额外装备/散件，缓解主C神装压力".to_string(),
                )
            } else if match_conf > 0.0 {
                (
                    "通用",
                    64.0 + (recomm_hits as f64) * 3.0,
                    "泛用战力或过渡强化，可按当前血量灵活选择".to_string(),
                )
            } else {
                (
                    "待确认",
                    30.0,
                    "未在当前赛季资料库命中，请以局内描述为准".to_string(),
                )
            }
        } else if recomm_hits >= 2 {
            (
                "热门",
                84.0 + (recomm_hits as f64) * 2.0,
                format!("多套主流阵容（{recomm_hits} 套）首选通用强力符文"),
            )
        } else if is_econ && stage == "2-1" {
            (
                "优选",
                80.0,
                "2-1 经济类强化起步顺滑，利于提前定阵".to_string(),
            )
        } else if is_item {
            ("稳健", 75.0, "装备补给类强化，容错率高".to_string())
        } else if match_conf > 0.0 {
            (
                "可用",
                66.0,
                "常规战力/功能型强化，适合补足当前短板".to_string(),
            )
        } else {
            (
                "待确认",
                30.0,
                "未在当前赛季资料库命中，请以局内描述为准".to_string(),
            )
        };

        if tier_ref == "S" {
            score += 6.0;
        } else if tier_ref == "A" {
            score += 3.0;
        }

        if score > best_score {
            best_score = score;
            best_idx = idx;
        }

        slots.push(json!({
            "index": idx,
            "position": pos,
            "inputName": raw_name,
            "name": matched_name,
            "corrected": matched_name != *raw_name && match_conf > 0.0,
            "rarity": rarity,
            "tierRef": tier_ref,
            "fitLabel": fit_label,
            "reason": reason,
            "description": desc,
        }));
    }

    let best_pos = positions.get(best_idx).copied().unwrap_or("左");
    let best_name = slots
        .get(best_idx)
        .and_then(|s| s["name"].as_str())
        .unwrap_or("");
    let best_reason = slots
        .get(best_idx)
        .and_then(|s| s["reason"].as_str())
        .unwrap_or("");

    let summary = format!("优先拿{best_pos}边【{best_name}】：{best_reason}");

    ToolOutcome::ok(
        summary,
        Some(json!({
            "stage": stage,
            "targetCompName": target_comp.map(|c| c.name.as_str()).unwrap_or(""),
            "recommendedIndex": best_idx,
            "policyNote": "遵守官方政策：仅提供梯队参考与阵容契合度，不展示胜率数字",
            "slots": slots,
        })),
    )
}

/// 4. `tft.champion`：查当前赛季弈子费用、羁绊、技能、推荐三件套与归属阵容。
async fn tool_champion(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let Some(query) = str_arg(args, "query") else {
        return ToolOutcome::err("请传入要查询的弈子名称或外号（query）");
    };
    let catalog = match engine.ensure_catalog(false).await {
        Ok(c) => c,
        Err(e) => return ToolOutcome::err(format!("暂时无法获取赛季弈子资料：{e}")),
    };

    let Some(ch) = find_champion(query, &catalog) else {
        return ToolOutcome::err(format!(
            "当前赛季（{}）未找到与「{query}」匹配的弈子",
            catalog.set_id
        ));
    };

    let comps: Vec<Value> = catalog
        .comps
        .iter()
        .filter(|c| c.units.iter().any(|u| u.name == ch.name))
        .take(5)
        .map(|c| {
            json!({
                "id": c.id,
                "name": c.name,
                "tier": c.tier,
                "carryName": c.carry_name,
            })
        })
        .collect();

    let summary = format!(
        "{}（{}费 · {}）：推荐装备 [{}]；技能「{}」{}",
        ch.name,
        ch.cost,
        ch.traits.join("/"),
        if ch.rec_items.is_empty() {
            "按阵容灵活搭配".to_string()
        } else {
            ch.rec_items.join("、")
        },
        ch.skill_name,
        first_line(&ch.skill_desc)
    );

    ToolOutcome::ok(
        summary,
        Some(json!({
            "setId": catalog.set_id,
            "champion": ch,
            "comps": comps,
        })),
    )
}

/// 5. `tft.trait`：查羁绊分段门槛、效果、所属弈子与转职纹章合成路线。
async fn tool_trait(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let Some(query) = str_arg(args, "query") else {
        return ToolOutcome::err("请传入要查询的羁绊名称（query）");
    };
    let catalog = match engine.ensure_catalog(false).await {
        Ok(c) => c,
        Err(e) => return ToolOutcome::err(format!("暂时无法获取赛季羁绊资料：{e}")),
    };

    let Some(tr) = find_trait(query, &catalog) else {
        return ToolOutcome::err(format!(
            "当前赛季（{}）未找到与「{query}」匹配的羁绊",
            catalog.set_id
        ));
    };

    let bp_counts: Vec<String> = tr.breakpoints.iter().map(|b| b.count.to_string()).collect();
    let emblem_txt = match (&tr.emblem_name, tr.emblem_formula.is_empty()) {
        (Some(en), false) => format!("；转职：{}（{}）", en, tr.emblem_formula.join(" + ")),
        (Some(en), true) => format!("；转职：{en}（不可合成/特殊获取）"),
        _ => String::new(),
    };
    let summary = format!(
        "【{}】（分段 {}，共 {} 名弈子：{}）{}",
        tr.name,
        if bp_counts.is_empty() {
            "专属".to_string()
        } else {
            bp_counts.join("/")
        },
        tr.champions.len(),
        tr.champions.join("、"),
        emblem_txt
    );

    let champ_details: Vec<Value> = tr
        .champions
        .iter()
        .map(|name| {
            let cost = catalog
                .champions
                .iter()
                .find(|c| c.name == *name)
                .map(|c| c.cost)
                .unwrap_or(1);
            json!({ "name": name, "cost": cost })
        })
        .collect();

    ToolOutcome::ok(
        summary,
        Some(json!({
            "setId": catalog.set_id,
            "trait": tr,
            "championDetails": champ_details,
        })),
    )
}

/// 6. `tft.plan_apply`：直写小队规划器 / 编码复制官方阵容码 / 锁定目标 / 清空。
async fn tool_plan_apply(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let action = str_arg(args, "action").unwrap_or("apply");
    if action == "clear" {
        engine.set_target_comp(None);
        engine.emit_event(
            "tft.plan_applied",
            json!({
                "action": "clear",
                "mode": "clear",
                "compId": "",
                "compName": "",
                "teamCode": "",
                "champions": [],
                "priorityComponents": [],
                "writtenToClient": false,
                "copiedToClipboard": false,
            }),
        );
        return ToolOutcome::ok(
            "已清空当前锁定的目标阵容。",
            Some(json!({
                "applyResult": {
                    "action": "clear",
                    "mode": "clear",
                    "message": "已清空当前目标阵容",
                    "writtenToClient": false,
                    "copiedToClipboard": false,
                },
                "comps": [],
            })),
        );
    }

    let catalog = engine.ensure_catalog(false).await.unwrap_or_default();
    let comp_id = str_arg(args, "compId");
    let query = str_arg(args, "query");
    let explicit_code = str_arg(args, "teamCode");
    let custom_champs = str_array_arg(args, "champions");
    let custom_title = str_arg(args, "title");

    let mut matched_comp: Option<Comp> = find_comp(comp_id, query, &catalog).cloned();
    let mut team_code_str = String::new();
    let mut champ_names: Vec<String> = Vec::new();
    let mut planner_codes: Vec<u32> = Vec::new();
    let mut priority_components: Vec<String> = Vec::new();
    let mut comp_name = custom_title.unwrap_or("").to_string();
    let mut resolved_comp_id = comp_id.unwrap_or("").to_string();

    if let Some(ref c) = matched_comp {
        if comp_name.is_empty() {
            comp_name = c.name.clone();
        }
        resolved_comp_id = c.id.clone();
        priority_components = c.priority_components.clone();
        for u in &c.units {
            champ_names.push(u.name.clone());
            if let Some(code) = u.team_planner_code {
                if !planner_codes.contains(&code)
                    && planner_codes.len() < team_code::TEAM_PLANNER_SLOTS
                {
                    planner_codes.push(code);
                }
            }
        }
        team_code_str = c.team_code.clone();
    }

    if !custom_champs.is_empty() {
        let (encoded, names, codes) = team_code::encode_champions(
            &custom_champs,
            &catalog.champions,
            &catalog.team_planner,
            &catalog.team_planner_set_key,
        );
        if !names.is_empty() {
            champ_names = names;
            planner_codes = codes;
            team_code_str = encoded;
        } else {
            champ_names = custom_champs;
        }
        if comp_name.is_empty() {
            comp_name = format!("自定义阵容（{}人）", champ_names.len());
        }
        if resolved_comp_id.is_empty() {
            resolved_comp_id = "custom".to_string();
        }
    } else if let Some(raw_code) = explicit_code {
        match team_code::decode_team_code(raw_code) {
            Ok(decoded) => {
                team_code_str = raw_code.to_string();
                planner_codes = decoded.codes.clone();
                if champ_names.is_empty() {
                    for code in &decoded.codes {
                        if let Some(ch) = catalog
                            .champions
                            .iter()
                            .find(|c| c.team_planner_code == Some(*code))
                        {
                            champ_names.push(ch.name.clone());
                        } else if let Some(tp) = catalog
                            .team_planner
                            .iter()
                            .find(|e| e.team_planner_code == *code)
                        {
                            champ_names.push(tp.display_name.clone());
                        }
                    }
                }
                if comp_name.is_empty() {
                    comp_name = "导入阵容码".to_string();
                }
                if resolved_comp_id.is_empty() {
                    resolved_comp_id = "imported-code".to_string();
                }
            }
            Err(e) => return ToolOutcome::err(format!("阵容码格式无效：{e}")),
        }
    }

    if matched_comp.is_none() && champ_names.is_empty() && team_code_str.is_empty() {
        return ToolOutcome::err("请提供 compId、query、teamCode 或 champions[] 中的至少一项");
    }

    // 兜底动态重新编码 team_code（如果尚未生成但拿到了 codes）
    if team_code_str.is_empty() && !planner_codes.is_empty() {
        team_code_str = team_code::encode_v2(&planner_codes, &catalog.team_planner_set_key);
    }

    let cfg = engine.config();
    let mut written_to_client = false;
    let mut copied_to_clipboard = false;
    let mode;
    let detail_msg;

    match action {
        "apply" => {
            if cfg.team_planner_enabled {
                if let Some(lcu) = engine.lcu_client() {
                    match lcu
                        .apply_team_planner(
                            &catalog.team_planner_set_key,
                            &team_code_str,
                            &planner_codes,
                            &comp_name,
                        )
                        .await
                    {
                        Ok(msg) => {
                            written_to_client = true;
                            mode = "lcu".to_string();
                            detail_msg = msg;
                            if cfg.auto_copy_team_code && !team_code_str.is_empty() {
                                copied_to_clipboard =
                                    system::copy_to_clipboard(&team_code_str).is_ok();
                            }
                        }
                        Err(e) => {
                            mode = "clipboard".to_string();
                            if !team_code_str.is_empty() {
                                copied_to_clipboard =
                                    system::copy_to_clipboard(&team_code_str).is_ok();
                            }
                            detail_msg = format!(
                                "客户端直写暂未成功（{e}），已自动退回{}",
                                if copied_to_clipboard {
                                    "复制官方阵容码到剪贴板，可在游戏小队规划器直接粘贴导入"
                                } else {
                                    "生成官方阵容码"
                                }
                            );
                        }
                    }
                } else {
                    mode = "clipboard".to_string();
                    if !team_code_str.is_empty() {
                        copied_to_clipboard = system::copy_to_clipboard(&team_code_str).is_ok();
                    }
                    detail_msg = if copied_to_clipboard {
                        "未检测到运行中的英雄联盟客户端，已复制官方阵容码到剪贴板".to_string()
                    } else {
                        "未检测到运行中的英雄联盟客户端，已生成官方阵容码".to_string()
                    };
                }
            } else {
                mode = "clipboard".to_string();
                if !team_code_str.is_empty() {
                    copied_to_clipboard = system::copy_to_clipboard(&team_code_str).is_ok();
                }
                detail_msg = if copied_to_clipboard {
                    "「写入游戏小队规划器」开关已关闭，已复制官方阵容码到剪贴板".to_string()
                } else {
                    "「写入游戏小队规划器」开关已关闭，已生成官方阵容码".to_string()
                };
            }
        }
        "encode" => {
            mode = "clipboard".to_string();
            if !team_code_str.is_empty() {
                copied_to_clipboard = system::copy_to_clipboard(&team_code_str).is_ok();
            }
            detail_msg = if copied_to_clipboard {
                "已生成并复制官方阵容码到剪贴板".to_string()
            } else if !team_code_str.is_empty() {
                "已生成官方阵容码".to_string()
            } else {
                "当前弈子缺少小队规划器映射编号，仅记录阵容名单".to_string()
            };
        }
        "pin" => {
            mode = "pin".to_string();
            detail_msg = format!("已锁定目标阵容「{comp_name}」");
        }
        other => {
            return ToolOutcome::err(format!("不支持的 action：{other}"));
        }
    }

    // 更新世界状态 `[state].targetComp`
    let target = TargetComp {
        comp_id: resolved_comp_id.clone(),
        name: comp_name.clone(),
        team_code: team_code_str.clone(),
        champions: champ_names.clone(),
        priority_components: priority_components.clone(),
        written_to_client,
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    engine.set_target_comp(Some(target));

    engine.emit_event(
        "tft.plan_applied",
        json!({
            "action": action,
            "mode": mode,
            "compId": resolved_comp_id,
            "compName": comp_name,
            "teamCode": team_code_str,
            "champions": champ_names,
            "priorityComponents": priority_components,
            "writtenToClient": written_to_client,
            "copiedToClipboard": copied_to_clipboard,
        }),
    );

    if matched_comp.is_none() {
        matched_comp = Some(Comp {
            id: resolved_comp_id.clone(),
            name: comp_name.clone(),
            tier: "自定义".to_string(),
            tempo: "fast8".to_string(),
            target_level: 8,
            units: champ_names
                .iter()
                .enumerate()
                .map(|(i, n)| crate::model::CompUnit {
                    api_name: n.clone(),
                    name: n.clone(),
                    cost: catalog
                        .champions
                        .iter()
                        .find(|c| c.name == *n)
                        .map(|c| c.cost)
                        .unwrap_or(1),
                    is_carry: i == 0,
                    three_star: false,
                    items: Vec::new(),
                    position: String::new(),
                    team_planner_code: planner_codes.get(i).copied(),
                })
                .collect(),
            traits: Vec::new(),
            carry_name: champ_names.first().cloned().unwrap_or_default(),
            carry_items: Vec::new(),
            backup_items: Vec::new(),
            priority_components: priority_components.clone(),
            recommended_augments: Vec::new(),
            replace_augments: Vec::new(),
            early_tip: String::new(),
            roll_tip: String::new(),
            item_tip: String::new(),
            position_tip: String::new(),
            team_code: team_code_str.clone(),
        });
    }

    let comp_cards: Vec<Value> = matched_comp
        .iter()
        .map(|c| comp_to_card_json(c, Some(&detail_msg)))
        .collect();
    let st = engine.state();

    ToolOutcome::ok(
        format!("【{comp_name}】{detail_msg}"),
        Some(json!({
            "setId": catalog.set_id,
            "patch": catalog.patch,
            "connected": st.connected,
            "teamPlannerEnabled": cfg.team_planner_enabled,
            "targetCompId": resolved_comp_id,
            "applyResult": {
                "action": action,
                "mode": mode,
                "compName": comp_name,
                "teamCode": team_code_str,
                "writtenToClient": written_to_client,
                "copiedToClipboard": copied_to_clipboard,
                "message": detail_msg,
            },
            "comps": comp_cards,
        })),
    )
}

/// 7. `tft.matches`：只读本机 LCU 近期云顶战绩与前四率/登顶率/场均名次。
async fn tool_matches(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let limit = usize_arg(args, "limit", 10, 1, 20);
    let (records, error_note) = match engine.fetch_recent_matches(limit).await {
        Ok(list) => (list, String::new()),
        Err(err) => {
            let cached = engine.cached_matches();
            if cached.is_empty() {
                return ToolOutcome::ok(
                    format!("暂未读取到云顶战绩：{err}"),
                    Some(json!({
                        "connected": engine.state().connected,
                        "error": err,
                        "summary": { "games": 0, "top4": 0, "wins": 0, "top4Rate": 0.0, "winRate": 0.0, "avgPlacement": 0.0 },
                        "today": engine.state().today,
                        "matches": [],
                    })),
                );
            }
            (cached.into_iter().take(limit).collect(), err)
        }
    };

    let games = records.len();
    let top4 = records.iter().filter(|r| r.top4).count();
    let wins = records.iter().filter(|r| r.win).count();
    let avg = if games == 0 {
        0.0
    } else {
        let sum: u32 = records.iter().map(|r| u32::from(r.placement)).sum();
        ((f64::from(sum) / games as f64) * 100.0).round() / 100.0
    };
    let top4_rate = if games == 0 {
        0.0
    } else {
        ((top4 as f64 / games as f64) * 1000.0).round() / 10.0
    };
    let win_rate = if games == 0 {
        0.0
    } else {
        ((wins as f64 / games as f64) * 1000.0).round() / 10.0
    };

    let summary_text = if games == 0 {
        "最近暂无云顶之弈对局记录。".to_string()
    } else {
        let latest = &records[0];
        format!(
            "最近 {games} 局云顶：前四率 {top4_rate:.1}%，登顶 {wins} 次（{win_rate:.1}%），场均第 {avg:.2} 名；最新一局第 {} 名（{}）。",
            latest.placement, latest.queue_name
        )
    };

    ToolOutcome::ok(
        summary_text,
        Some(json!({
            "connected": engine.state().connected,
            "error": error_note,
            "summary": {
                "games": games,
                "top4": top4,
                "wins": wins,
                "top4Rate": top4_rate,
                "winRate": win_rate,
                "avgPlacement": avg,
            },
            "today": engine.state().today,
            "matches": records,
        })),
    )
}

/// 8. `tft.overview`（`visible_to = ["page"]`）：供首页和左侧栏迷你条一次性拉取总览。
async fn tool_overview(engine: &TftEngine, args: &Map<String, Value>) -> ToolOutcome {
    let force_refresh = bool_arg(args, "forceRefresh");
    let catalog = engine
        .ensure_catalog(force_refresh)
        .await
        .unwrap_or_else(|_| engine.catalog());
    if engine.state().connected && engine.cached_matches().is_empty() {
        let _ = engine.fetch_recent_matches(8).await;
    }
    let st = engine.state();
    let cfg = engine.config();
    let matches = engine.cached_matches();
    let comps: Vec<Value> = catalog
        .comps
        .iter()
        .take(12)
        .map(|c| comp_to_card_json(c, None))
        .collect();

    ToolOutcome::ok(
        format!(
            "云顶总览：{}（{}），客户端{}，收录 {} 套主流阵容。",
            catalog.set_id,
            catalog.patch,
            if st.connected {
                "已连接"
            } else {
                "未运行"
            },
            catalog.comps.len()
        ),
        Some(json!({
            "setId": catalog.set_id,
            "season": catalog.season,
            "patch": catalog.patch,
            "source": catalog.source,
            "fetchedAt": catalog.fetched_at,
            "championCount": catalog.champions.len(),
            "compCount": catalog.comps.len(),
            "connected": st.connected,
            "phase": st.phase,
            "inTftMatch": st.in_tft_match,
            "queueId": st.queue_id,
            "queueName": st.queue_name,
            "targetComp": st.target_comp,
            "today": st.today,
            "sources": {
                "metaData": cfg.meta_data_enabled,
                "lcuRead": cfg.lcu_read_enabled,
                "teamPlanner": cfg.team_planner_enabled,
            },
            "comps": comps,
            "matches": matches.into_iter().take(8).collect::<Vec<_>>(),
        })),
    )
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s).trim()
}
