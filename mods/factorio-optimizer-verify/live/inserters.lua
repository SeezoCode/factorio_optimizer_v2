local ok, err = pcall(function()
local st = {} for k,v in pairs(defines.entity_status) do st[v]=k end
local s = game.surfaces["verify"]
local out = {}
for _, i in pairs(s.find_entities_filtered{type="inserter", area={{AX,AY},{BX,BY}}}) do
  local cb = i.get_control_behavior()
  local c = ""
  if cb and cb.circuit_enable_disable then
    local cond = cb.circuit_condition
    local f = cond.first_signal
    c = " cond=" .. (f and f.name or "-") .. cond.comparator .. tostring(cond.constant or (cond.second_signal and cond.second_signal.name))
    local n = i.get_circuit_network(defines.wire_connector_id.circuit_red)
    if n and f then c = c .. " val=" .. n.get_signal(f) end
    local g = i.get_circuit_network(defines.wire_connector_id.circuit_green)
    if g and f then c = c .. " gval=" .. g.get_signal(f) end
  end
  local h = i.held_stack
  out[#out+1] = i.name .. " @" .. i.position.x .. "," .. i.position.y .. " " .. (st[i.status] or i.status) .. " hold=" .. ((h and h.valid_for_read) and h.name or "-") .. c .. " stack=" .. tostring(i.inserter_stack_size_override)
end
rcon.print(table.concat(out, "\n"))
end)
if not ok then rcon.print("ERR "..tostring(err)) end
