--!nonstrict
-- Headless [[service]] bridging `tt noctalia --watch` into shared plugin state
-- so the bar widget, quick-control panel, and shortcut share one stream.

local tt = require("./tt_cmd.luau")

local streamStarted = false

local function shellQuote(path)
  return "'" .. string.gsub(path, "'", "'\\''") .. "'"
end

local function startStream()
  if streamStarted then
    return
  end
  local cmd = shellQuote(tt.binary()) .. " noctalia --watch"
  streamStarted = noctalia.runStream(cmd, function(line)
    local decoded, err = noctalia.json.decode(line)
    if decoded ~= nil and err == nil then
      noctalia.state.set("snapshot", decoded)
    end
  end)
end

noctalia.state.set("snapshot", tt.defaultSnapshot())
startStream()

-- Slow safety net: retry launching stream if `tt` was installed after shell startup.
noctalia.setUpdateInterval(15000)

function update()
  if not streamStarted then
    startStream()
  end
end

function onIpc(event, _payload)
  if event == "refresh" then
    tt.run({ "noctalia" }, function(res)
      if res.exitCode == 0 then
        local decoded = noctalia.json.decode(res.stdout)
        if decoded ~= nil then
          noctalia.state.set("snapshot", decoded)
        end
      end
    end)
  end
end
