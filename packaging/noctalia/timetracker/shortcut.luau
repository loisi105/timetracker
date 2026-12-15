--!nonstrict
-- Control Center [[shortcut]] quick-toggle tile for TimeTracker.

local tt = require("./tt_cmd.luau")

local snap = noctalia.state.get("snapshot") or tt.defaultSnapshot()

local function render()
  local active = snap.state == "working"
  local label = active and `Working · {snap.today_worked}` or `{snap.state_label} · {snap.today_worked}`
  shortcut.setLabel(label)
  shortcut.setIcon("clock-play", "clock-pause")
  shortcut.setActive(active)
  shortcut.setEnabled(snap.online == true)
end

noctalia.state.watch("snapshot", function(value)
  if value ~= nil then
    snap = value
    render()
  end
end)

render()

function onClick()
  tt.run({ "toggle" })
end

function onRightClick()
  tt.run({ "gui" })
end
