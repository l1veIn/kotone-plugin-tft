--[[kotone
id = "plan-applied-hint"
name = "写入小队规划器轻弹幕提示"
description = "当你通过琴音或面板把阵容写入游戏小队规划器或复制阵容码后，在顶部飘一条简短轻弹幕，提示商店目标牌已高亮及本局优先散件。"
on = { event = ["tft.plan_applied"] }
default_enabled = true
]]
local action = args.action or ""
if action == "clear" then
  return
end

local comp_name = args.comp_name or args.compName or "目标阵容"
local written = (args.written_to_client == true) or (args.writtenToClient == true)
local copied = (args.copied_to_clipboard == true) or (args.copiedToClipboard == true)
local prio = args.priority_components or args.priorityComponents

local comp_hint = ""
if type(prio) == "table" and #prio > 0 then
  local picks = {}
  for i = 1, math.min(3, #prio) do
    table.insert(picks, tostring(prio[i]))
  end
  comp_hint = " · 优先散件：" .. table.concat(picks, "/")
end

if written then
  danmaku("小队规划器已高亮【" .. comp_name .. "】" .. comp_hint)
elseif copied then
  danmaku("已复制【" .. comp_name .. "】官方阵容码" .. comp_hint)
else
  danmaku("已锁定目标阵容【" .. comp_name .. "】" .. comp_hint)
end
