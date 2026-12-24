-- BeamNG as a repeatable load: West Coast USA, twelve traffic cars, the player's car driven by the AI.
-- Lives in <user folder>/current/lua/ge/extensions and is started with  -lua "extensions.load('dwerg')".
-- After LENGTH seconds it writes dwerg/summary.json and dwerg/frames.csv to the user folder and quits.
local M = {}
local SETTLE, LENGTH = 25, 60
local stage, t, rows = "menu", 0, {}

local function onClientStartMission() if stage == "loading" then stage, t = "spawn", 0 end end

local function onUpdate(dtReal, dtSim, dtRaw)
  t = t + dtReal
  if stage == "menu" and t > 6 then
    stage = "loading"
    math.randomseed(1)
    freeroam_freeroam.startFreeroamByName("west_coast_usa")
  elseif stage == "spawn" and t > 6 then
    gameplay_traffic.setupTraffic(12)
    stage, t = "settle", 0
  elseif stage == "settle" and t > SETTLE then
    local car = getPlayerVehicle(0)
    if car then car:queueLuaCommand("ai.setMode('traffic') ai.setAggression(0.4)") end
    stage, t = "measure", -5
  elseif stage == "measure" and t > 0 then
    rows[#rows + 1] = string.format("%.3f", (dtRaw or dtReal) * 1000)
    if t > LENGTH then
      stage = "done"
      writeFile("/dwerg/frames.csv", "frametime\n" .. table.concat(rows, "\n") .. "\n")
      jsonWriteFile("/dwerg/summary.json", {Data = {time = t, vehicles = be:getObjectCount(), level = getMissionFilename()}}, true)
      shutdown(0)
    end
  end
end

-- Starting freeroam unloads every extension that does not ask to stay.
M.onInit = function() setExtensionUnloadMode(M, "manual") end
M.onClientStartMission, M.onUpdate = onClientStartMission, onUpdate
return M
