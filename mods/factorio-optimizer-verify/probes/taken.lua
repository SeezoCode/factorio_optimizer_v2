-- What the check's sinks took so far (counted in the measure only), by item.
local ok, err = pcall(function()
  local run = storage.run
  local t = {}
  for _, s in pairs(run.sinks or {}) do for k, n in pairs(s.items or {}) do t[k] = (t[k] or 0) + n end end
  rcon.print(helpers.table_to_json({ h = (game.tick - run.t0) / 216000, m0 = run.m0 and (run.m0 - run.t0) / 216000, taken = t }))
end)
if not ok then rcon.print("ERR " .. tostring(err)) end
