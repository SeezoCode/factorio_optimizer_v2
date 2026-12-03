local ok, err = pcall(function()
local s = game.surfaces["verify"]
local R = defines.wire_connector_id.circuit_red
local bynet = {}
for _, m in pairs(s.find_entities_filtered{type={"assembling-machine","furnace"}}) do
  local n = m.get_circuit_network(R)
  if n then bynet[n.network_id] = m end
end
local out = {} local hist = {}
local nc, nerr = 0, 0
for unit, cell in pairs(storage.cells) do
  nc = nc + 1
  if cell.err then nerr = nerr + 1 end
  local e = cell.e
  if e and e.valid then
    local n = e.get_circuit_network(defines.wire_connector_id.combinator_input_red)
    local m = n and bynet[n.network_id]
    local why = cell.mem and cell.mem.why or "nil"
    local wk = why:match("^(%S+)") or why
    hist[wk] = (hist[wk] or 0) + 1
    if m then
      local r = m.get_recipe()
      out[#out+1] = m.unit_number .. "\t" .. (r and r.name or "-") .. "\t" .. tostring(cell.mem.on) .. "\t" .. why .. (cell.err and ("\tERR " .. cell.err) or "")
    end
  end
end
local hs = {} for k, v in pairs(hist) do hs[#hs+1] = k .. "=" .. v end
rcon.print("cells " .. nc .. " errs " .. nerr .. " errors_total " .. tostring(storage.errors) .. "\n" .. table.concat(hs, " ") .. "\n" .. table.concat(out, "\n"))
end)
if not ok then rcon.print("ERR "..tostring(err)) end
