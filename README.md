# kotone-plugin-tft · 云顶之弈桌面副驾

**English / 中文** — A 100% user-mode Kotone 0.2 official marketplace plugin for **Teamfight Tactics (云顶之弈)** written in clean-room Rust (MIT).

---

## 核心特性 / Highlights

- **100% 纯用户态、零侵入**：绝不读取游戏内存、绝不注入进程、绝不模拟键鼠自动买牌/D牌/站位，也不内置后台截屏或文字识别循环。局内看海克斯与散件由玩家按需语音或轮盘触发宿主自带 `game.look` 配合本插件原子知识工具完成。
- **动态换季资料库（零赛季硬编码）**：
  - 主源采用腾讯官方云顶静态 CDN（`chess.js` / `hex.js` / `equip.js` / `race.js` / `job.js` 与动态推导赛季路径的官方阵容 JSON）；
  - 小队规划器编号真源与兜底采用 CommunityDragon（`tftchampions-teamplanner.json` + `cdragon/tft/zh_cn.json`）；
  - 本地磁盘缓存 + `ETag` 增量校验（默认 TTL 6 小时），换季无需更新插件；内置跨赛季常青英雄与装备外号表 + 拼音首字母/编辑距离模糊匹配。
- **一键直写游戏「小队规划器」+ 官方阵容码兜底**：
  - 通过本机 `127.0.0.1` 客户端接口（`/lol-tft-team-planner/v1/...`）把选定阵容直接导入游戏小队规划器，瞬间点亮局内商店目标弈子高亮；
  - 动态编码 Riot 官方 `02` 版本头十六进制阵容码（兼容解码 `01`/`02`），客户端未开或关闭写入开关时平滑退回为生成并复制官方阵容码。
- **零轮询风暴本机客户端监听**：
  - 仅通过 `LeagueClientUx.exe` 命令行获取本机端口与口令（口令绝不落日志）；连上后全程走 LCU WebSocket 事件订阅，客户端未开时仅每 5 秒探活；
  - 严格识别云顶队列（匹配 / 排位 / 狂暴 / 双人 / 回归 / 恭喜发财），不做自动接受对局；对第 5–8 名提前退局做最多 90 秒指数退避轮询以获取确切结算名次。
- **完整内嵌 MCP App 界面**：
  - 完整首页（`ui://tft/home`）、44px 透明左侧栏迷你条（`ui://tft/mini`）与 4 张零外链聊天内嵌卡片（阵容、装备、左/中/右三列对齐强化符文、战绩复盘）。

---

## 原子工具 / Tools (8)

| Tool | Effect | Result Card | Description |
| --- | --- | --- | --- |
| `tft.comps` | `read` | `ui://tft/cards/comp` | 按阵容名 / 弈子 / 羁绊 / 散件 / 节奏检索当前赛季主流阵容与官方阵容码 |
| `tft.item` | `read` | `ui://tft/cards/item` | 单件装备查配方与效果，或 2–8 散件反查全部高优先级可合成装备组合 |
| `tft.augment` | `read` | `ui://tft/cards/augment` | 1–3 个强化符文模糊纠偏、品质、梯队参考（遵守官方政策不裸露胜率数字）与阵容契合度 |
| `tft.champion` | `read` | — | 当前赛季弈子费用、羁绊、技能、推荐三件套与归属阵容 |
| `tft.trait` | `read` | — | 羁绊分段门槛、效果、所属弈子与转职纹章合成路线 |
| `tft.plan_apply` | `game` | `ui://tft/cards/comp` | 一键写入游戏小队规划器 / 编码复制官方阵容码 / 锁定或清空目标阵容 |
| `tft.matches` | `read` | `ui://tft/cards/match_recap` | 只读本机客户端近期云顶战绩、前四率、登顶率与场均名次 |
| `tft.overview` | `read` | (page only) | 供首页与左侧栏迷你条一次性拉取总览 |

---

## 内置自动化 / Built-in Automations (4)

1. `queue-ready-notify.luau`（默认开）：云顶排到对局且游戏在后台时语音提醒切回接受（绝不自动点接受）。
2. `plan-applied-hint.luau`（默认开）：写入小队规划器或复制阵容码后，顶部飘轻弹幕提示商店高亮与优先散件。
3. `match-recap-card.luau`（默认开）：结算拿到名次后在聊天展示复盘卡片并极短播报名次。
4. `post-game-coach.luau`（默认关）：结算后请琴音结合本局目标阵容与近期战绩做两句以内赛后陪伴复盘。

---

## 本地构建与检验 / Build & Test

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --release --locked
```

## License

MIT © 2026 l1veIn
