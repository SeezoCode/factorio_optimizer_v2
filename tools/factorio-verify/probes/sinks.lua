-- The check's sinks: position, overflow flag, gate shut, chest contents, belt lanes.
local ok, err = pcall(function()
  local run = storage.run
  local out = {}
  for i, s in pairs(run.sinks or {}) do
    local e = s.e or s.chest or s.inv_e
    local pos = (s.gate and s.gate.valid and s.gate.position) or (e and e.valid and e.position)
    local inv = {}
    if s.inv and s.inv.valid then for _, c in pairs(s.inv.get_contents()) do inv[c.name] = c.count end end
    out[#out + 1] = { i = i, x = pos and pos.x, y = pos and pos.y, ov = s.overflow, tg = s.target, shut = s.gate and s.gate.valid and s.gate.disabled_by_script, inv = inv }
  end
  rcon.print(helpers.table_to_json({ h = (game.tick - run.t0) / 216000, sinks = out }))
end)
if not ok then rcon.print("ERR " .. tostring(err)) end
