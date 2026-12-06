local ok, err = pcall(function()
local s = game.surfaces["verify"]
local e = s.find_entities_filtered{position = POS, type = {"transport-belt","underground-belt","splitter"}}[1]
local out, seen, path = {}, {}, {}
local steps = 0
while e and not seen[e.unit_number] and steps < 3000 do
  seen[e.unit_number] = true
  steps = steps + 1
  path[#path+1] = e
  local nx = e.belt_neighbours.outputs[1]
  if e.type == "underground-belt" and e.belt_to_ground_type == "input" then local ok2, nb = pcall(function() return e.underground_belt_neighbour or e.neighbours end) if ok2 and nb then nx = nb end end
  e = nx
end
local last = path[#path]
out[#out+1] = "len " .. #path .. " from " .. path[1].position.x .. "," .. path[1].position.y .. " to " .. last.name .. " @" .. last.position.x .. "," .. last.position.y .. (e and (" (loops into @" .. e.position.x .. "," .. e.position.y .. ")") or " (ends)")
-- inserters picking from the path
local tiles = {}
for _, b in pairs(path) do tiles[math.floor(b.position.x) .. "," .. math.floor(b.position.y)] = b end
local area = {{-1000,-1000},{1000,1000}}
for _, i in pairs(s.find_entities_filtered{type = "inserter"}) do
  local pp = i.pickup_position
  local k = math.floor(pp.x) .. "," .. math.floor(pp.y)
  if tiles[k] then
    local tgt = s.find_entities_filtered{position = i.drop_position, limit = 1, type = {"assembling-machine","furnace","container","infinity-container","transport-belt","underground-belt","splitter","linked-container"}}[1]
    local h = i.held_stack
    out[#out+1] = "  takes @" .. k .. " -> " .. (tgt and (tgt.name .. "#" .. (tgt.unit_number or 0) .. (tgt.type == "assembling-machine" and tgt.get_recipe() and ("[" .. tgt.get_recipe().name .. "]") or "")) or "?") .. " hold=" .. ((h and h.valid_for_read) and h.name or "-")
  end
end
-- belt contents summary
local c = {}
for _, b in pairs(path) do for li = 1, b.get_max_transport_line_index() do for _, it in pairs(b.get_transport_line(li).get_contents()) do c[it.name] = (c[it.name] or 0) + it.count end end end
local cs = {} for k, v in pairs(c) do cs[#cs+1] = k .. "=" .. v end
out[#out+1] = "on path: " .. table.concat(cs, ",")
rcon.print(table.concat(out, "\n"))
end)
if not ok then rcon.print("ERR "..tostring(err)) end
