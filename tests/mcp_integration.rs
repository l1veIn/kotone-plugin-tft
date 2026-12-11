use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kotone_plugin_tft::bridge;
use kotone_plugin_tft::catalog::CatalogFetcher;
use kotone_plugin_tft::engine::{BridgeSink, TftEngine};
use kotone_plugin_tft::lcu::{LcuAuth, LcuClient};
use kotone_plugin_tft::manifest;
use kotone_plugin_tft::team_code;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// 启动轻量级本机 HTTP 模拟服务器，返回 `http://127.0.0.1:<port>` 与任务句柄。
async fn start_mock_http<F>(handler: F) -> (u16, tokio::task::JoinHandle<()>)
where
    F: Fn(&str, &str, &str) -> (u16, String, Vec<(String, String)>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Arc::new(handler);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let h = handler.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 32768];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let first_line = raw.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("GET");
                let path = parts.next().unwrap_or("/");
                let headers_lower = raw.to_ascii_lowercase();
                let (status, body, extra_headers) = h(method, path, &headers_lower);
                let reason = match status {
                    200 => "OK",
                    204 => "No Content",
                    304 => "Not Modified",
                    404 => "Not Found",
                    _ => "Error",
                };
                let mut resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in extra_headers {
                    resp.push_str(&format!("{k}: {v}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(&body);
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    (port, handle)
}

fn mock_cdn_payloads() -> (String, String, String, String, String, String, String) {
    let chess = json!({
        "version": "16.24",
        "season": "2026.S19",
        "data": [
            {
                "chessId": "1001",
                "displayName": "阿狸",
                "hero_EN_name": "DA_19_Ahri",
                "price": "4",
                "races": "K/DA",
                "jobs": "法师",
                "raceIds": "DA_KDA19",
                "jobIds": "DA_Arcanist19",
                "skillName": "让星火坠落",
                "skillIntroduce": "释放狐火造成高额魔法伤害",
                "chessRole": "魔法术师",
                "recEquip": ""
            },
            {
                "chessId": "1002",
                "displayName": "泽丽",
                "hero_EN_name": "DA_19_Zeri",
                "price": "5",
                "races": "电子舞曲",
                "jobs": "迅击鼓手",
                "raceIds": "DA_EDM19",
                "jobIds": "DA_Swift19",
                "skillName": "高压电涌",
                "skillIntroduce": "连锁闪电打击后排",
                "chessRole": "物理输出",
                "recEquip": ""
            },
            {
                "chessId": "1003",
                "displayName": "盖伦",
                "hero_EN_name": "DA_19_Garen",
                "price": "2",
                "races": "K/DA",
                "jobs": "护卫",
                "raceIds": "DA_KDA19",
                "jobIds": "DA_Bodyguard19",
                "skillName": "勇气护盾",
                "skillIntroduce": "获得护盾并强化下次攻击",
                "chessRole": "前排坦克",
                "recEquip": ""
            }
        ]
    })
    .to_string();

    let equip = json!({
        "version": "16.24",
        "season": "2026.S19",
        "data": [
            {"equipId": "1", "type": "1", "name": "暴风大剑", "englishName": "DA_Component_BFSword", "effect": "+10%攻击力", "formula": ""},
            {"equipId": "2", "type": "1", "name": "无用大棒", "englishName": "DA_Component_NeedlesslyLargeRod", "effect": "+10%法术加成", "formula": ""},
            {"equipId": "3", "type": "1", "name": "女神之泪", "englishName": "DA_Component_TearOfTheGoddess", "effect": "+15法力值", "formula": ""},
            {"equipId": "4", "type": "1", "name": "拳套", "englishName": "DA_Component_SparringGloves", "effect": "+20%暴击几率", "formula": ""},
            {"equipId": "5", "type": "1", "name": "反曲之弓", "englishName": "DA_Component_RecurveBow", "effect": "+10%攻速", "formula": ""},
            {"equipId": "6", "type": "1", "name": "金锅锅", "englishName": "DA_Component_FryingPan", "effect": "合成纹章", "formula": ""},
            {"equipId": "101", "type": "2", "name": "朔极之矛", "englishName": "DA_SpearOfShojin", "effect": "普攻额外回复法力值", "formula": "DA_Component_BFSword,DA_Component_TearOfTheGoddess"},
            {"equipId": "102", "type": "2", "name": "珠光护手", "englishName": "DA_JeweledGauntlet", "effect": "技能可以暴击并提升法强", "formula": "DA_Component_NeedlesslyLargeRod,DA_Component_SparringGloves"},
            {"equipId": "103", "type": "2", "name": "鬼索的狂暴之刃", "englishName": "DA_GuinsoosRageblade", "effect": "每次攻击叠加攻速", "formula": "DA_Component_NeedlesslyLargeRod,DA_Component_RecurveBow"},
            {"equipId": "104", "type": "2", "name": "无尽之刃", "englishName": "DA_InfinityEdge", "effect": "大幅提升物理暴击伤害", "formula": "DA_Component_BFSword,DA_Component_SparringGloves"},
            {"equipId": "105", "type": "2", "name": "法师纹章", "englishName": "DA_Arcanist19_Emblem", "effect": "携带者获得法师羁绊", "formula": "DA_Component_FryingPan,DA_Component_NeedlesslyLargeRod", "jobId": "DA_Arcanist19", "raceId": "0"}
        ]
    })
    .to_string();

    let hex = json!({
        "version": "16.24",
        "season": "2026.S19",
        "data": {
            "1": {"id": "1", "hexId": "9001", "type": "2", "name": "高级贷款", "augments": "DA_AdvancedLoan", "description": "立即获得24金币，利于速九运营"},
            "2": {"id": "2", "hexId": "9002", "type": "3", "name": "珠光莲花", "augments": "DA_JeweledLotus", "description": "全队技能可以暴击并提升暴击率"},
            "3": {"id": "3", "hexId": "9003", "type": "1", "name": "潘朵拉的装备", "augments": "DA_PandorasItems", "description": "每回合随机重铸备战席散件"}
        }
    })
    .to_string();

    let race = json!({
        "data": [
            {"raceId": "10", "name": "K/DA", "characterid": "DA_KDA19", "introduce": "灯光格提供额外双攻与生命值", "level": {"3": "(3) +10%属性", "5": "(5) +18%属性"}}
        ]
    })
    .to_string();

    let job = json!({
        "data": [
            {"jobId": "20", "name": "法师", "characterid": "DA_Arcanist19", "introduce": "队伍获得法术加成", "level": {"2": "(2) +20%法强", "4": "(4) +45%法强"}}
        ]
    })
    .to_string();

    let detail = json!({
        "line_name": "星火法师阿狸",
        "needLevel": 8,
        "equipment_order": "DA_Component_NeedlesslyLargeRod,DA_Component_TearOfTheGoddess,DA_Component_BFSword,DA_Component_SparringGloves",
        "hexbuff": {"recomm": "DA_AdvancedLoan,DA_JeweledLotus", "replace": "DA_PandorasItems"},
        "contact": [{"name": "法师", "num": 4}, {"name": "K/DA", "num": 3}],
        "hero_location": [
            {"hero_id": "DA_Ahri19", "equipment_id": "DA_SpearOfShojin,DA_JeweledGauntlet", "location": "4,1", "numStar": 2, "is_carry_hero": true},
            {"hero_id": "DA_Garen19", "equipment_id": "", "location": "1,4", "numStar": 2, "is_carry_hero": false},
            {"hero_id": "DA_Zeri19", "equipment_id": "DA_InfinityEdge", "location": "4,7", "numStar": 2, "is_carry_hero": false}
        ],
        "early_info": "法师搭护卫过渡",
        "d_time": "8级搜二星阿狸",
        "equipment_info": "主C优先青龙刀和法爆",
        "location_info": "阿狸沉底避开刺客"
    });
    let lineup = json!({
        "lineup_list": [{
            "id": "comp-ahri-1",
            "quality": "SS",
            "detail": detail.to_string()
        }]
    })
    .to_string();

    let tp = json!({
        "TFTSet19": [
            {"character_id": "TFT19_Ahri", "display_name": "Ahri", "tier": 4, "team_planner_code": 18, "traits": []},
            {"character_id": "TFT19_Garen", "display_name": "Garen", "tier": 2, "team_planner_code": 27, "traits": []},
            {"character_id": "TFT19_Zeri", "display_name": "Zeri", "tier": 5, "team_planner_code": 42, "traits": []}
        ]
    })
    .to_string();

    (chess, equip, hex, race, job, lineup, tp)
}

#[tokio::test]
async fn end_to_end_mcp_bridge_and_all_8_tools_with_mock_cdn_and_lcu() {
    std::env::set_var("KOTONE_TFT_NO_CLIPBOARD", "1");
    let (chess, equip, hex, race, job, lineup, tp) = mock_cdn_payloads();
    let cdn_hits = Arc::new(AtomicUsize::new(0));
    let cdn_hits_c = cdn_hits.clone();

    let (cdn_port, _cdn_task) = start_mock_http(move |_method, path, headers| {
        cdn_hits_c.fetch_add(1, Ordering::SeqCst);
        let etag = "\"mock-etag-v1\"".to_string();
        if headers.contains("if-none-match: \"mock-etag-v1\"") {
            return (304, String::new(), vec![("ETag".to_string(), etag)]);
        }
        let body = if path.ends_with("/chess.js") {
            chess.clone()
        } else if path.ends_with("/equip.js") {
            equip.clone()
        } else if path.ends_with("/hex.js") {
            hex.clone()
        } else if path.ends_with("/race.js") {
            race.clone()
        } else if path.ends_with("/job.js") {
            job.clone()
        } else if path.contains("lineup_detail_total.json") {
            lineup.clone()
        } else if path.contains("tftchampions-teamplanner.json") {
            tp.clone()
        } else {
            return (404, "{}".to_string(), vec![]);
        };
        (200, body, vec![("ETag".to_string(), etag)])
    })
    .await;

    let lcu_writes = Arc::new(AtomicUsize::new(0));
    let lcu_writes_c = lcu_writes.clone();
    let (lcu_port, _lcu_task) = start_mock_http(move |method, path, _headers| {
        if path == "/lol-summoner/v1/current-summoner" {
            return (200, json!({"puuid": "player-puuid-1"}).to_string(), vec![]);
        }
        if path == "/lol-gameflow/v1/session" {
            return (200, json!({"phase": "Lobby"}).to_string(), vec![]);
        }
        if path.starts_with("/lol-tft-team-planner/v1/teams") {
            return (
                200,
                json!([{"id": "0", "set": "TFTSet19"}]).to_string(),
                vec![],
            );
        }
        if method == "POST" && path.starts_with("/lol-tft-team-planner/v1/team-code/clipboard/") {
            lcu_writes_c.fetch_add(1, Ordering::SeqCst);
            return (200, json!({"ok": true}).to_string(), vec![]);
        }
        if path.starts_with("/lol-match-history/v1/products/tft/player-puuid-1/matches") {
            let now_ms = chrono::Utc::now().timestamp_millis() as u64;
            return (
                200,
                json!({
                    "games": [
                        {
                            "json": {
                                "game_id": 5001,
                                "queue_id": 1100,
                                "game_datetime": now_ms,
                                "game_length": 1980.0,
                                "participants": [{
                                    "puuid": "player-puuid-1",
                                    "placement": 1,
                                    "level": 9,
                                    "time_eliminated": 1980.0,
                                    "traits": [{"name": "DA_Arcanist19", "num_units": 4, "tier_current": 2}],
                                    "units": [{"character_id": "DA_19_Ahri", "tier": 2}],
                                    "augments": ["DA_AdvancedLoan"]
                                }]
                            }
                        },
                        {
                            "json": {
                                "game_id": 5000,
                                "queue_id": 1100,
                                "game_datetime": now_ms - 3_600_000,
                                "game_length": 1750.0,
                                "participants": [{
                                    "puuid": "player-puuid-1",
                                    "placement": 3,
                                    "level": 8,
                                    "time_eliminated": 1750.0,
                                    "traits": [{"name": "DA_KDA19", "num_units": 3, "tier_current": 1}],
                                    "units": [{"character_id": "DA_19_Zeri", "tier": 2}],
                                    "augments": ["DA_JeweledLotus"]
                                }]
                            }
                        }
                    ]
                })
                .to_string(),
                vec![],
            );
        }
        (404, "{}".to_string(), vec![])
    })
    .await;

    let tmp_dir = std::env::temp_dir().join(format!("kotone-tft-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let base = format!("http://127.0.0.1:{cdn_port}");
    let fetcher = CatalogFetcher::with_overrides(
        tmp_dir.join("cache"),
        Some(base.clone()),
        Some(base.clone()),
    );
    let engine = TftEngine::new(tmp_dir.clone()).with_fetcher(fetcher);
    engine.set_lcu_auth_override(Some(LcuAuth {
        scheme: "http".to_string(),
        port: lcu_port,
        token: "tok123".to_string(),
        platform: "TEST".to_string(),
        region: "TENCENT".to_string(),
    }));

    // 先验证 ETag 304 复用
    let cat1 = engine.ensure_catalog(true).await.unwrap();
    assert_eq!(cat1.set_id, "TFTSet19");
    let cat2 = engine.ensure_catalog(true).await.unwrap();
    assert_eq!(cat2.set_id, "TFTSet19");

    // 建立双向 duplex MCP 流
    let (mut host_write, server_read) = tokio::io::duplex(65536);
    let (server_write, host_read) = tokio::io::duplex(65536);
    let server_engine = engine.clone();
    let server_task = tokio::spawn(async move {
        bridge::serve_streams(server_read, server_write, server_engine)
            .await
            .unwrap();
    });

    let mut reader = BufReader::new(host_read).lines();

    async fn send_msg(w: &mut tokio::io::DuplexStream, msg: Value) {
        let mut s = serde_json::to_string(&msg).unwrap();
        s.push('\n');
        w.write_all(s.as_bytes()).await.unwrap();
        w.flush().await.unwrap();
    }

    async fn recv_response_for(
        lines: &mut tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
        w: &mut tokio::io::DuplexStream,
        expected_id: i64,
        recorded_events: &mut Vec<(String, Value)>,
    ) -> Value {
        loop {
            let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
                .await
                .expect("等待响应超时")
                .unwrap()
                .expect("流提前关闭");
            let msg: Value = serde_json::from_str(&line).unwrap();
            // 宿主应答来自插件的桥请求
            if let (Some(method), Some(req_id)) =
                (msg.get("method").and_then(Value::as_str), msg.get("id"))
            {
                let res = match method {
                    "kotone/settings.get" => {
                        json!({"values": {"cache_ttl_hours": 6, "auto_copy_team_code": true}})
                    }
                    "kotone/event.emit" => {
                        let ev_name = msg["params"]["event"].as_str().unwrap_or("").to_string();
                        recorded_events.push((ev_name, msg["params"]["data"].clone()));
                        json!({"ok": true})
                    }
                    _ => json!({"ok": true}),
                };
                send_msg(w, json!({"jsonrpc": "2.0", "id": req_id, "result": res})).await;
                continue;
            }
            if msg.get("id").and_then(Value::as_i64) == Some(expected_id) {
                return msg;
            }
        }
    }

    let mut events = Vec::new();

    // 1. initialize + notifications/initialized
    send_msg(
        &mut host_write,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": { "experimental": { "kotone": {} } },
                "clientInfo": { "name": "test-host", "version": "0.2.0" }
            }
        }),
    )
    .await;
    let init_resp = recv_response_for(&mut reader, &mut host_write, 1, &mut events).await;
    assert_eq!(
        init_resp["result"]["serverInfo"]["name"],
        "kotone-plugin-tft"
    );

    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}),
    )
    .await;

    // 2. tools/list & resources/read
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    )
    .await;
    let tools_resp = recv_response_for(&mut reader, &mut host_write, 2, &mut events).await;
    assert_eq!(tools_resp["result"]["tools"].as_array().unwrap().len(), 8);

    for (idx, uri) in [
        manifest::HOME_URI,
        manifest::MINI_URI,
        manifest::COMP_CARD_URI,
        manifest::ITEM_CARD_URI,
        manifest::AUGMENT_CARD_URI,
        manifest::MATCH_RECAP_CARD_URI,
        manifest::URI,
    ]
    .iter()
    .enumerate()
    {
        let req_id = 10 + idx as i64;
        send_msg(
            &mut host_write,
            json!({"jsonrpc": "2.0", "id": req_id, "method": "resources/read", "params": {"uri": uri}}),
        )
        .await;
        let r = recv_response_for(&mut reader, &mut host_write, req_id, &mut events).await;
        assert!(!r["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .is_empty());
    }

    // 3. tft.comps
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 20, "method": "tools/call", "params": {"name": "tft.comps", "arguments": {"champion": "狐狸", "components": ["大棒", "眼泪"]}}}),
    )
    .await;
    let comps_r = recv_response_for(&mut reader, &mut host_write, 20, &mut events).await;
    let comp0 = &comps_r["result"]["structuredContent"]["comps"][0];
    assert_eq!(comp0["id"], "comp-ahri-1");
    let tc = comp0["teamCode"].as_str().unwrap();
    assert_eq!(
        team_code::decode_team_code(tc).unwrap().codes,
        vec![18, 27, 42]
    );

    // 4. tft.item（单件外号 + 4 散件合装）
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 21, "method": "tools/call", "params": {"name": "tft.item", "arguments": {"query": "青龙刀"}}}),
    )
    .await;
    let item1 = recv_response_for(&mut reader, &mut host_write, 21, &mut events).await;
    assert_eq!(
        item1["result"]["structuredContent"]["item"]["name"],
        "朔极之矛"
    );

    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 22, "method": "tools/call", "params": {"name": "tft.item", "arguments": {"components": ["大剑", "眼泪", "大棒", "拳套"], "comp": "comp-ahri-1"}}}),
    )
    .await;
    let item2 = recv_response_for(&mut reader, &mut host_write, 22, &mut events).await;
    assert!(!item2["result"]["structuredContent"]["craftable"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!item2["result"]["structuredContent"]["combos"]
        .as_array()
        .unwrap()
        .is_empty());

    // 5. tft.augment（含错字纠偏 + 目标阵容契合 + 绝不裸露胜率数字）
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 23, "method": "tools/call", "params": {"name": "tft.augment", "arguments": {"augments": ["潘朵拉的装备", "高级货款", "珠光莲花"], "comp": "comp-ahri-1", "stage": "2-1"}}}),
    )
    .await;
    let aug_r = recv_response_for(&mut reader, &mut host_write, 23, &mut events).await;
    let aug_sc = &aug_r["result"]["structuredContent"];
    assert_eq!(aug_sc["slots"].as_array().unwrap().len(), 3);
    assert_eq!(aug_sc["slots"][1]["name"], "高级贷款");
    assert!(!aug_sc.to_string().contains("胜率："));

    // 6. tft.champion & tft.trait
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 24, "method": "tools/call", "params": {"name": "tft.champion", "arguments": {"query": "狐狸"}}}),
    )
    .await;
    let ch_r = recv_response_for(&mut reader, &mut host_write, 24, &mut events).await;
    assert_eq!(
        ch_r["result"]["structuredContent"]["champion"]["name"],
        "阿狸"
    );

    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 25, "method": "tools/call", "params": {"name": "tft.trait", "arguments": {"query": "法师"}}}),
    )
    .await;
    let tr_r = recv_response_for(&mut reader, &mut host_write, 25, &mut events).await;
    assert_eq!(
        tr_r["result"]["structuredContent"]["trait"]["emblemName"],
        "法师纹章"
    );

    // 等待后台探测并连通假 LCU（确保 lcu_client 已就绪）
    let mut connected_ok = false;
    for _ in 0..30 {
        if engine.lcu_client().is_some() {
            connected_ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(connected_ok, "后台应当自动连上模拟 LCU");

    // 7. tft.plan_apply 直写小队规划器
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 26, "method": "tools/call", "params": {"name": "tft.plan_apply", "arguments": {"action": "apply", "compId": "comp-ahri-1"}}}),
    )
    .await;
    let plan1 = recv_response_for(&mut reader, &mut host_write, 26, &mut events).await;
    assert_eq!(
        plan1["result"]["structuredContent"]["applyResult"]["mode"],
        "lcu"
    );
    assert_eq!(
        plan1["result"]["structuredContent"]["applyResult"]["writtenToClient"],
        true
    );
    assert!(lcu_writes.load(Ordering::SeqCst) >= 1);

    // 关闭 team_planner 开关后平滑退回剪贴板阵容码
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "method": "notifications/kotone/sources_changed", "params": {"sources": {"team_planner": false}}}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(80)).await;

    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 27, "method": "tools/call", "params": {"name": "tft.plan_apply", "arguments": {"action": "apply", "compId": "comp-ahri-1"}}}),
    )
    .await;
    let plan2 = recv_response_for(&mut reader, &mut host_write, 27, &mut events).await;
    assert_eq!(
        plan2["result"]["structuredContent"]["applyResult"]["mode"],
        "clipboard"
    );
    assert_eq!(
        plan2["result"]["structuredContent"]["applyResult"]["writtenToClient"],
        false
    );

    // 8. tft.matches & tft.overview
    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 28, "method": "tools/call", "params": {"name": "tft.matches", "arguments": {"limit": 5}}}),
    )
    .await;
    let m_r = recv_response_for(&mut reader, &mut host_write, 28, &mut events).await;
    assert_eq!(m_r["result"]["structuredContent"]["summary"]["games"], 2);
    assert_eq!(
        m_r["result"]["structuredContent"]["summary"]["top4Rate"],
        100.0
    );
    assert_eq!(
        m_r["result"]["structuredContent"]["summary"]["avgPlacement"],
        2.0
    );

    send_msg(
        &mut host_write,
        json!({"jsonrpc": "2.0", "id": 29, "method": "tools/call", "params": {"name": "tft.overview", "arguments": {}}}),
    )
    .await;
    let ov_r = recv_response_for(&mut reader, &mut host_write, 29, &mut events).await;
    assert_eq!(ov_r["result"]["structuredContent"]["setId"], "TFTSet19");
    assert_eq!(ov_r["result"]["structuredContent"]["today"]["games"], 2);

    drop(host_write);
    let _ = server_task.await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[derive(Default)]
struct RecordingSink {
    events: Mutex<Vec<(String, Value)>>,
}

impl BridgeSink for RecordingSink {
    fn patch_state(&self, _patch: Value) {}
    fn emit_event(&self, event: &str, data: Value) {
        self.events.lock().unwrap().push((event.to_string(), data));
    }
    fn report_source_status(&self, _source: &str, _available: bool, _reason: Option<String>) {}
}

#[tokio::test]
async fn early_exit_bottom_four_polls_until_exact_placement_arrives() {
    let poll_attempts = Arc::new(AtomicUsize::new(0));
    let attempts_c = poll_attempts.clone();

    let (lcu_port, _lcu_task) = start_mock_http(move |_method, path, _headers| {
        if path == "/lol-summoner/v1/current-summoner" {
            return (
                200,
                json!({"puuid": "early-exit-puuid"}).to_string(),
                vec![],
            );
        }
        if path.starts_with("/lol-match-history/v1/products/tft/early-exit-puuid/matches") {
            let n = attempts_c.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // 第 1 次查询：对局还在进行中，尚未出结算记录
                return (200, json!({"games": []}).to_string(), vec![]);
            }
            let now_ms = chrono::Utc::now().timestamp_millis() as u64;
            return (
                200,
                json!({
                    "games": [{
                        "json": {
                            "game_id": 88888,
                            "queue_id": 1100,
                            "game_datetime": now_ms,
                            "game_length": 1520.0,
                            "participants": [{
                                "puuid": "early-exit-puuid",
                                "placement": 6,
                                "level": 7,
                                "time_eliminated": 1520.0,
                                "traits": [],
                                "units": [],
                                "augments": []
                            }]
                        }
                    }]
                })
                .to_string(),
                vec![],
            );
        }
        (404, "{}".to_string(), vec![])
    })
    .await;

    let tmp_dir = std::env::temp_dir().join(format!("kotone-tft-early-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let engine = TftEngine::new(tmp_dir.clone());
    engine.set_settlement_backoff_ms(vec![30, 30, 30]);
    let sink = Arc::new(RecordingSink::default());
    engine.set_sink(sink.clone());

    engine.set_lcu_auth_override(Some(LcuAuth {
        scheme: "http".to_string(),
        port: lcu_port,
        token: "tok-early".to_string(),
        platform: "TEST".to_string(),
        region: "TENCENT".to_string(),
    }));
    let _ = LcuClient::new(LcuAuth {
        scheme: "http".to_string(),
        port: lcu_port,
        token: "tok-early".to_string(),
        platform: "TEST".to_string(),
        region: "TENCENT".to_string(),
    })
    .unwrap();

    // 1. 排到云顶排位（ReadyCheck）
    engine.handle_gameflow_session(&json!({
        "phase": "ReadyCheck",
        "gameData": { "queue": { "id": 1100, "gameMode": "TFT", "mapId": 22 } },
        "readyCheck": { "timer": 8.5 }
    }));

    // 2. 进入云顶对局
    engine.handle_gameflow_session(&json!({
        "phase": "InProgress",
        "gameData": { "gameId": 88888, "queue": { "id": 1100, "gameMode": "TFT", "mapId": 22 } }
    }));

    // 3. 第 6 名提前退局回到大厅（触发退避轮询）
    engine.handle_gameflow_session(&json!({
        "phase": "Lobby",
        "gameData": { "queue": { "id": 1100, "gameMode": "TFT", "mapId": 22 } }
    }));

    // 等待退避轮询完成
    for _ in 0..40 {
        let done = sink
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|(name, _)| name == "tft.match_ended");
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let recorded = sink.events.lock().unwrap().clone();
    assert!(recorded.iter().any(|(n, _)| n == "tft.ready_check"));
    assert!(recorded.iter().any(|(n, _)| n == "tft.match_started"));
    let ended = recorded
        .iter()
        .find(|(n, _)| n == "tft.match_ended")
        .expect("应当在提前退局后轮询出 tft.match_ended");
    assert_eq!(ended.1["gameId"], 88888);
    assert_eq!(ended.1["placement"], 6);
    assert_eq!(ended.1["top4"], false);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
