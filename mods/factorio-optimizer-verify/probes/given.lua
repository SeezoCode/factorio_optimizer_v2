-- What the check's sources gave so far (counted in the measure only), by item.
local ok, err = pcall(function()
  local run = storage.run
  local t = {}
  for _, s in pairs(run.sources or {}) do for k, n in pairs(s.items or {}) do t[k] = (t[k] or 0) + n end end
  rcon.print(helpers.table_to_json({ h = (game.tick - run.t0) / 216000, given = t }))
end)
if not ok then rcon.print("ERR " .. tostring(err)) end
