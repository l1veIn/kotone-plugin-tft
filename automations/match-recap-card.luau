--[[kotone
id = "match-recap-card"
name = "云顶结算战绩卡片与简短播报"
description = "每局云顶之弈结算（含第 5–8 名提前退局等待出名次）后，在聊天里展示云顶复盘卡片，并用极短一句话播报本局名次。"
on = { event = ["tft.match_ended"] }
default_enabled = true

[[params]]
id = "speak_placement"
type = "boolean"
label = "结算后语音播报名次"
description = "开着：结算拿到名次后用一句话简短播报登顶、吃分或下把加油；关掉：只在聊天里保留复盘卡片。"
default = true
tags = ["结算", "语音", "名次"]
]]
local placement = tonumber(args.placement) or 0
local queue_name = args.queue_name or args.queueName or "云顶之弈"
local level = tonumber(args.level) or 0
local duration = tonumber(args.duration_seconds or args.durationSeconds) or 0
local game_id = tonumber(args.game_id or args.gameId) or 0

local summary
if placement == 1 then
  summary = "第 1 名登顶吃鸡！（" .. queue_name .. "）"
elseif placement >= 2 and placement <= 4 then
  summary = "第 " .. tostring(placement) .. " 名稳健吃分（" .. queue_name .. "）"
elseif placement >= 5 then
  summary = "第 " .. tostring(placement) .. " 名结算（" .. queue_name .. "）"
else
  summary = queue_name .. "对局已结束"
end

local ok_list, list_data = pcall(function()
  return tool("tft.matches", { limit = 6 })
end)

local card_data = (ok_list and type(list_data) == "table" and list_data.matches ~= nil) and list_data or {
  connected = state("tft.connected") == true,
  latest = {
    gameId = game_id,
    queueName = queue_name,
    placement = placement,
    top4 = placement >= 1 and placement <= 4,
    win = placement == 1,
    level = level,
    durationSeconds = duration,
    traits = args.traits or {},
    units = args.units or {},
  },
}

card{
  summary = summary,
  key = "tft:match-recap:" .. tostring(game_id),
  tell_her = true,
  ui = {
    uri = "ui://tft/cards/match_recap",
    data = card_data,
  },
}

if args.speak_placement ~= false and placement >= 1 then
  if placement == 1 then
    say("恭喜登顶吃鸡！", { urgency = 1, expires = 30 })
  elseif placement <= 4 then
    say("第 " .. tostring(placement) .. " 名稳稳吃分。", { urgency = 0, expires = 30 })
  else
    say("第 " .. tostring(placement) .. " 名收尾，下把起飞。", { urgency = 0, expires = 30 })
  end
end
