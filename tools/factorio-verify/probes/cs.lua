-- cs.lua: params.circuit's build (cells, inserters, channels, ports, errors) and the flow combinators' state
local run = storage.run
local cs = run.cs or {}
local st = remote.interfaces["flow-combinator"] and remote.call("flow-combinator", "stats") or "no flow-combinator mod"
local on, off, held = 0, 0, 0
for _, m in pairs(run.machines) do
  if m.cell and m.cell.valid then
    local g = remote.call("flow-combinator", "get", m.cell.unit_number)
    if g then if g.mem.on == false then off = off + 1 else on = on + 1 end held = held + (g.mem.held or 0) end
  end
end
rcon.print(serpent.line({ build = cs, combinators = st, on = on, off = off, inserters_held = held }))
