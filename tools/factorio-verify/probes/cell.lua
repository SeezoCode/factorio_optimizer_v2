-- cell.lua: each machine's flow combinator: its ingredients' channels and what the bus carries there, its products'
-- channels, its decision (edit RECIPE to pick machines; nil for all)
local RECIPE = "yaedols-spore-4"
local run = storage.run
local out = {}
for _, m in pairs(run.machines) do
  local r = m.e.valid and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
  if m.cell and m.cell.valid and r and (not RECIPE or r.name == RECIPE) then
    local g = remote.call("flow-combinator", "get", m.cell.unit_number)
    local gn = m.cell.get_circuit_network(defines.wire_connector_id.combinator_input_green)
    local rn = m.cell.get_circuit_network(defines.wire_connector_id.combinator_input_red)
    local function bus(k) local t, n = k:match("^([^/]+)/(.+)$"); return gn and gn.get_signal({ type = t, name = n }) or "nonet" end
    local ings = {}
    for _, i in pairs(g.cfg.params.ings) do
      local chs = {}
      for _, c in pairs(i.ch) do chs[#chs + 1] = c .. "=" .. tostring(bus(c)) end
      ings[#ings + 1] = i.k .. " held " .. tostring(rn and rn.get_signal({ type = i.k:match("^([^/]+)"), name = i.k:match("/(.+)$") })) .. " ch " .. table.concat(chs, ",") .. " ins " .. #i.ins
    end
    local prods = {}
    for _, q in pairs(g.cfg.params.prods) do
      local o = {}
      for _, x in pairs(q.outs) do o[#o + 1] = tostring(x.ch) .. "=" .. (x.ch and tostring(bus(x.ch)) or "-") .. (x.port and (" port " .. x.port) or "") end
      prods[#prods + 1] = q.k .. " lim " .. q.limit .. " outs " .. table.concat(o, ",") .. " hands " .. #q.hands
    end
    out[#out + 1] = r.name .. ": on " .. tostring(g.mem.on) .. " err " .. tostring(g.err) .. " | " .. table.concat(ings, "; ") .. " || " .. table.concat(prods, "; ") .. " | green out " .. serpent.line(g.green)
  end
end
rcon.print(table.concat(out, "\n"))
