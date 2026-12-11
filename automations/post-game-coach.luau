--[[kotone
id = "post-game-coach"
name = "云顶赛后陪伴复盘（伙伴点评）"
description = "默认关闭。开启后，每局云顶结算拿到确切名次时，请琴音结合本局锁定阵容、最终成型羁绊与今日吃分状态做两句以内的赛后复盘与情绪陪伴。"
on = { event = ["tft.match_ended"] }
default_enabled = false
]]
local placement = tonumber(args.placement) or 0
if placement == 0 then
  return
end

ask("玩家刚结束一局云顶之弈，请先结合附带的结算事件与本局之前锁定的目标阵容，必要时调用 tft.matches 核对最近战绩，用 2 句以内像真人开黑搭子一样做一句复盘建议加一句鼓励（不要念长表格，不要提任何胜率百分比）。")
