--!nonstrict
-- Bar [[widget]] displaying live TimeTracker state, duration, and rich tooltip.

local tt = require("./tt_cmd.luau")

local snap = noctalia.state.get("snapshot") or tt.defaultSnapshot()

local function buildTooltipRows(s)
  local rows = {
    { key = "Status", value = s.state_label },
    { key = "Today", value = `{s.today_worked} / {s.today_target} (Breaks {s.today_break})` },
    { key = "Week", value = `{s.week_done} / {s.week_target} ({s.week_remaining} left)` },
    { key = "Overtime", value = `{s.settled_overtime} settled · {s.live_overtime} live` },
    { key = "Location", value = s.location_label },
  }
  if (s.pending_away_count or 0) > 0 then
    table.insert(rows, { key = "Action needed", value = `{s.pending_away_count} away interval(s)` })
  end
  if (s.needs_review_count or 0) > 0 then
    table.insert(rows, { key = "Needs review", value = `{s.needs_review_count} recovered segment(s)` })
  end
  return rows
end

local function render()
  local showGlyph = noctalia.getConfig("show_glyph") ~= false
  local showBreak = noctalia.getConfig("show_break_label") ~= false

  if showGlyph then
    barWidget.setGlyph(snap.glyph or "clock")
    barWidget.setGlyphColor(snap.color_role or "primary")
  end

  local label = snap.text or "0h 00m"
  if showBreak and snap.state == "paused" and snap.break_label and snap.break_label ~= "" then
    label = `{label} · {snap.break_label}`
  end
  if (snap.pending_away_count or 0) > 0 then
    label = `{label} !`
  end

  barWidget.setText(label)
  barWidget.setTooltip(buildTooltipRows(snap))
end

noctalia.state.watch("snapshot", function(value)
  if value ~= nil then
    snap = value
    render()
  end
end)

render()

function onClick()
  if (snap.pending_away_count or 0) > 0 then
    tt.run({ "gui", "--prompt" })
    return
  end
  local action = noctalia.getConfig("left_click_action") or "panel"
  if action == "toggle" then
    tt.run({ "toggle" })
  else
    noctalia.togglePanel("local/timetracker:panel")
  end
end

function onRightClick()
  tt.run({ "gui" })
end
