-- Where an item is now: machines, belts (whole), chests, inserter hands (edit ITEM). Sets beside flow-sim --where.
local ITEM = "grade-1-nickel"
local ok, err = pcall(function()
  local run = storage.run
  local s = (type(run.surface) == "userdata" and run.surface.valid) and run.surface or nil
  if not s then for _, sf in pairs(game.surfaces) do if #sf.find_entities_filtered { type = "assembling-machine", limit = 1 } > 0 then s = sf end end end
  local rows, total = {}, 0
  for _, e in pairs(s.find_entities_filtered { type = { "assembling-machine", "furnace" } }) do
    local n = 0
    for _, id in pairs({ defines.inventory.crafter_input, defines.inventory.crafter_output }) do
      local inv = e.get_inventory(id); if inv then n = n + inv.get_item_count(ITEM) end
    end
    if n > 0 then local r = e.get_recipe(); rows[#rows + 1] = { n, "machine #" .. e.unit_number .. " " .. e.name .. " [" .. (r and r.name or "-") .. "]" } end
  end
  local belts = 0
  for _, e in pairs(s.find_entities_filtered { type = { "transport-belt", "underground-belt", "splitter", "loader", "loader-1x1" } }) do
    for l = 1, e.get_max_transport_line_index() do belts = belts + e.get_transport_line(l).get_item_count(ITEM) end
  end
  rows[#rows + 1] = { belts, "on belts" }
  for _, e in pairs(s.find_entities_filtered { type = { "container", "infinity-container" } }) do
    local inv = e.get_inventory(defines.inventory.chest); local n = inv and inv.get_item_count(ITEM) or 0
    if n > 0 then rows[#rows + 1] = { n, "chest #" .. e.unit_number .. " " .. e.name } end
  end
  local hands = 0
  for _, e in pairs(s.find_entities_filtered { type = "inserter" }) do local h = e.held_stack; if h and h.valid_for_read and h.name == ITEM then hands = hands + h.count end end
  rows[#rows + 1] = { hands, "in hands" }
  table.sort(rows, function(a, b) return a[1] > b[1] end)
  for _, r in pairs(rows) do total = total + r[1] end
  rcon.print("where " .. ITEM .. ": " .. total .. " at hour " .. string.format("%.2f", (game.tick - run.t0) / 216000))
  for i = 1, math.min(#rows, 25) do rcon.print(string.format("  %6d %s", rows[i][1], rows[i][2])) end
end)
if not ok then rcon.print("ERR " .. tostring(err)) end
