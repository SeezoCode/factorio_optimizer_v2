local ok, err = pcall(function()
local s = game.surfaces["verify"]
local R = defines.wire_connector_id.circuit_red
local want = WANT
local bynet = {}
for _, m in pairs(s.find_entities_filtered{type={"assembling-machine","furnace"}}) do
  if want[m.unit_number] then local n = m.get_circuit_network(R) if n then bynet[n.network_id] = m end end
end
local out = {}
for unit, cell in pairs(storage.cells) do
  local e = cell.e
  if e and e.valid and cell.mem and cell.mem.why then
    local n = e.get_circuit_network(defines.wire_connector_id.combinator_input_red)
    local m = n and bynet[n.network_id]
    if m then
      local p = cell.cfg.params
      local g = e.get_circuit_network(defines.wire_connector_id.combinator_input_green)
      local function bus(k) if not g then return "nogreen" end local sg = {type = k:match("^(%a+)/"), name = k:match("/(.+)$")} local ok2, v = pcall(function() return g.get_signal(sg) end) return ok2 and v or ("bad:" .. k) end
      local x = {m.unit_number .. " " .. m.get_recipe().name .. " why=" .. cell.mem.why .. " on=" .. tostring(cell.mem.on)}
      for _, ing in pairs(p.ings or {}) do
        local chs = {} for _, c in pairs(ing.ch or {}) do chs[#chs+1] = c .. "=" .. tostring(bus(c)) end
        x[#x+1] = "  ing " .. ing.k .. " amt=" .. tostring(ing.amt) .. " held=" .. tostring(cell.last and 0) .. " ch{" .. table.concat(chs, ",") .. "} agg=" .. tostring(ing.agg) .. "=" .. tostring(ing.agg and bus(ing.agg))
      end
      for _, q in pairs(p.prods or {}) do
        local chs = {}
        for _, o in pairs(q.outs or {}) do if o.ch then chs[#chs+1] = o.ch .. "=" .. tostring(bus(o.ch)) end end
        for _, c in pairs(q.hands or {}) do chs[#chs+1] = "hand:" .. c .. "=" .. tostring(bus(c)) end
        x[#x+1] = "  prod " .. q.k .. " used=" .. tostring(q.used) .. " main=" .. tostring(q.main) .. " limit=" .. tostring(q.limit) .. " outs{" .. table.concat(chs, ",") .. "}"
      end
      x[#x+1] = "  crafts=" .. tostring(p.crafts) .. " target=" .. tostring(p.target) .. " free=" .. tostring(p.free) .. " rate_cap=" .. tostring(p.rate_cap)
      out[#out+1] = table.concat(x, "\n")
    end
  end
end
rcon.print(table.concat(out, "\n"))
end)
if not ok then rcon.print("ERR "..tostring(err)) end
