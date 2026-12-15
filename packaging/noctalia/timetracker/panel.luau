--!nonstrict
-- Quick-control [[panel]] for pausing, switching location, adding notes, and opening the dashboard.

local tt = require("./tt_cmd.luau")

local snap = noctalia.state.get("snapshot") or tt.defaultSnapshot()
local closeButton = true
local noteInputKey = "note-0"
local noteCounter = 0

local function buildHeader()
  local items = {
    ui.glyph({ name = snap.glyph or "clock", size = 18, color = snap.color_role or "primary" }),
    ui.label({
      text = `TimeTracker · {snap.state_label}`,
      fontSize = 15,
      fontWeight = "bold",
      color = "on_surface",
      flexGrow = 1,
    }),
  }
  if closeButton then
    table.insert(items, ui.button({ glyph = "x", variant = "ghost", controlSize = "sm", onClick = "onClose" }))
  end
  return ui.row({ align = "center", gap = 8 }, items)
end

local function buildStatsCard()
  return ui.column({
    gap = 8,
    padding = 12,
    radius = 10,
    fill = "surface_container",
    border = "outline_variant",
    borderWidth = 1,
  }, {
    ui.row({ justify = "space_between", align = "center" }, {
      ui.label({ text = "Today", fontSize = 12, color = "on_surface_variant" }),
      ui.label({ text = `{snap.today_worked} / {snap.today_target}`, fontSize = 14, fontWeight = "bold" }),
    }),
    ui.row({ justify = "space_between", align = "center" }, {
      ui.label({ text = "Breaks today", fontSize = 12, color = "on_surface_variant" }),
      ui.label({ text = snap.today_break, fontSize = 12, color = "on_surface" }),
    }),
    ui.separator({ spacing = 2 }),
    ui.row({ justify = "space_between", align = "center" }, {
      ui.label({ text = `Week ({snap.week_remaining} left)`, fontSize = 12, color = "on_surface_variant" }),
      ui.label({ text = `{snap.week_done} / {snap.week_target}`, fontSize = 12, fontWeight = "semibold" }),
    }),
    ui.progress({ progress = snap.week_progress or 0, height = 6, radius = 3 }),
    ui.row({ justify = "space_between", align = "center" }, {
      ui.label({ text = "Rolling Overtime", fontSize = 12, color = "on_surface_variant" }),
      ui.label({ text = `{snap.settled_overtime} · live {snap.live_overtime}`, fontSize = 12, fontWeight = "semibold" }),
    }),
  })
end

local function buildPrimaryActions()
  local buttons = {}
  if snap.state == "working" then
    table.insert(buttons, ui.button({ text = "Pause", glyph = "player-pause", variant = "primary", flexGrow = 1, onClick = "onPauseBreak" }))
    table.insert(buttons, ui.button({ text = "Stop Day", glyph = "player-stop", variant = "secondary", onClick = "onStop" }))
  elseif snap.state == "paused" then
    table.insert(buttons, ui.button({ text = "Resume Work", glyph = "player-play", variant = "primary", flexGrow = 1, onClick = "onResume" }))
    table.insert(buttons, ui.button({ text = "Stop Day", glyph = "player-stop", variant = "secondary", onClick = "onStop" }))
  else
    table.insert(buttons, ui.button({ text = "Start Working", glyph = "player-play", variant = "primary", flexGrow = 1, onClick = "onStart" }))
  end
  return ui.row({ gap = 8 }, buttons)
end

local function buildBreakPresets()
  local presets = snap.break_presets
  if type(presets) ~= "table" or #presets == 0 then
    presets = { "Lunch", "Break" }
  end
  local buttons = {}
  local limit = math.min(#presets, 4)
  for i = 1, limit do
    local label = tostring(presets[i])
    table.insert(buttons, ui.button({
      key = `preset-{i}`,
      text = label,
      variant = "outline",
      controlSize = "sm",
      flexGrow = 1,
      onClick = function()
        tt.run({ "pause", "--", label })
      end,
    }))
  end
  return ui.column({ gap = 6 }, {
    ui.label({ text = "Quick Pause", fontSize = 12, fontWeight = "medium", color = "on_surface_variant" }),
    ui.row({ gap = 6 }, buttons),
  })
end

local function buildLocationRow()
  return ui.column({ gap = 6 }, {
    ui.label({ text = `Location · {snap.location_label}`, fontSize = 12, fontWeight = "medium", color = "on_surface_variant" }),
    ui.row({ gap = 8 }, {
      ui.button({
        text = "Home Office",
        glyph = "home",
        variant = snap.location == "home_office" and "primary" or "outline",
        controlSize = "sm",
        flexGrow = 1,
        onClick = "onLocHome",
      }),
      ui.button({
        text = "Office",
        glyph = "building",
        variant = snap.location == "office" and "primary" or "outline",
        controlSize = "sm",
        flexGrow = 1,
        onClick = "onLocOffice",
      }),
    }),
  })
end

local function render()
  local body = {
    buildHeader(),
    buildStatsCard(),
  }

  if (snap.pending_away_count or 0) > 0 then
    table.insert(body, ui.button({
      text = `Classify {snap.pending_away_count} Away Interval(s)`,
      glyph = "alert-triangle",
      variant = "destructive",
      onClick = "onOpenPrompt",
    }))
  end

  table.insert(body, buildPrimaryActions())
  if snap.state == "working" then
    table.insert(body, buildBreakPresets())
  end
  table.insert(body, buildLocationRow())

  table.insert(body, ui.column({ gap = 6 }, {
    ui.label({ text = "Quick Note / Meeting (Enter to save)", fontSize = 12, fontWeight = "medium", color = "on_surface_variant" }),
    ui.input({
      key = noteInputKey,
      placeholder = "e.g. Sprint planning…",
      controlSize = "sm",
      onSubmit = "onNoteSubmit",
    }),
  }))

  table.insert(body, ui.button({
    text = "Open Full Dashboard",
    glyph = "layout-dashboard",
    variant = "secondary",
    onClick = "onOpenGui",
  }))

  panel.render(ui.column({ flexGrow = 1, gap = 12 }, body))
end

noctalia.state.watch("snapshot", function(value)
  if value ~= nil then
    snap = value
    render()
  end
end)

function onOpen(_context)
  closeButton = noctalia.getSetting("shell.show_close_buttons") ~= false
  snap = noctalia.state.get("snapshot") or snap
  render()
end

function onClose()
  panel.close()
end

function onStart()
  tt.run({ "start" })
end

function onResume()
  tt.run({ "resume" })
end

function onStop()
  tt.run({ "stop" })
end

function onPauseBreak()
  tt.run({ "pause", "Break" })
end

function onLocHome()
  tt.run({ "loc", "home_office" })
end

function onLocOffice()
  tt.run({ "loc", "office" })
end

function onNoteSubmit(text)
  local trimmed = noctalia.string.trim(text or "")
  if trimmed == "" then
    return
  end
  tt.run({ "note", "--", trimmed }, function(res)
    if res.exitCode == 0 then
      noctalia.notify("TimeTracker", `Note saved: {trimmed}`)
    end
  end)
  noteCounter += 1
  noteInputKey = `note-{noteCounter}`
  render()
end

function onOpenGui()
  tt.run({ "gui" })
  panel.close()
end

function onOpenPrompt()
  tt.run({ "gui", "--prompt" })
  panel.close()
end
