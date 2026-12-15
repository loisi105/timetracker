--!nonstrict
-- Shared helper for resolving and invoking the local `tt` CLI binary.

local M = {}

function M.binary()
  if noctalia.commandExists("tt") then
    return "tt"
  end
  local localBin = noctalia.expandPath("~/.local/bin/tt")
  if noctalia.fileExists(localBin) then
    return localBin
  end
  return "tt"
end

function M.run(args, onDone)
  local argv = { M.binary() }
  for _, arg in ipairs(args) do
    table.insert(argv, arg)
  end
  noctalia.runAsync(argv, onDone, 5000)
end

function M.defaultSnapshot()
  return {
    online = false,
    state = "stopped",
    state_label = "Offline",
    break_label = nil,
    glyph = "clock-stop",
    text = "Offline",
    color_role = "on_surface_variant",
    today_worked = "0h 00m",
    today_break = "0h 00m",
    today_target = "0h 00m",
    week_done = "0h 00m",
    week_target = "0h 00m",
    week_remaining = "0h 00m",
    week_progress = 0,
    settled_overtime = "+0h 00m",
    live_overtime = "+0h 00m",
    location = nil,
    location_label = "Unspecified",
    break_presets = { "Lunch", "Break" },
    pending_away_count = 0,
    needs_review_count = 0,
  }
end

return M
