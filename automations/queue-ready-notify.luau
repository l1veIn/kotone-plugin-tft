--[[kotone
id = "queue-ready-notify"
name = "云顶排到对局语音提醒"
description = "检测到云顶之弈排到对局且游戏窗口不在前台时，立刻语音提醒你切回客户端点接受。本插件绝不自动替你接受对局。"
on = { event = ["tft.ready_check"] }
default_enabled = true

[[params]]
id = "only_when_background"
type = "boolean"
label = "仅游戏在后台时提醒"
description = "开着：只在切出英雄联盟客户端看网页或视频时语音提醒；关掉：无论是否在前台都提醒。"
default = true
tags = ["排队", "提醒", "后台"]
]]
local queue_name = args.queue_name or args.queueName or "云顶之弈"
local only_bg = args.only_when_background ~= false

if only_bg then
  local fg = state("game-library.foreground")
  if fg == "lol" then
    return
  end
end

say("云顶" .. queue_name .. "排到啦，快切回去点接受！", { urgency = 2, expires = 12 })
