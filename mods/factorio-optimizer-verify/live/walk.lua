local ok, err = pcall(function()
local st = {} for k,v in pairs(defines.entity_status) do st[v]=k end
local s = game.surfaces["verify"]
local ms = s.find_entities_filtered{type={"assembling-machine","furnace"}}
local out = {}
local function desc(e)
  local r = e.get_recipe()
  local inv = e.get_inventory(defines.inventory.crafter_input)
  local have = {}
  if inv then for _, it in pairs(inv.get_contents()) do have[it.name] = (have[it.name] or 0) + it.count end end
  for k, v in pairs(e.get_fluid_contents()) do have[k] = (have[k] or 0) + math.floor(v) end
  local short = {}
  for _, i in pairs(r.ingredients) do local h = have[i.name] or 0 if h < i.amount then short[#short+1] = i.name .. "=" .. h .. "/" .. i.amount end end
  return e.unit_number .. " [" .. r.name .. "] " .. (st[e.status] or "?") .. " done=" .. e.products_finished .. " short{" .. table.concat(short, ",") .. "}"
end
local seen = {}
local function walk(item, depth)
  if depth > 6 or seen[item] then return end
  seen[item] = true
  for _, e in pairs(ms) do
    local r = e.get_recipe()
    if r then
      for _, p in pairs(r.products) do
        if p.name == item then
          out[#out+1] = string.rep("  ", depth) .. desc(e)
          if e.status ~= defines.entity_status.working then
            local inv = e.get_inventory(defines.inventory.crafter_input)
            local have = {}
            if inv then for _, it in pairs(inv.get_contents()) do have[it.name] = (have[it.name] or 0) + it.count end end
            for k, v in pairs(e.get_fluid_contents()) do have[k] = (have[k] or 0) + v end
            for _, i in pairs(r.ingredients) do if (have[i.name] or 0) < i.amount then walk(i.name, depth + 1) end end
          end
        end
      end
    end
  end
end
for w in string.gmatch(ITEMS, "[^,]+") do walk(w, 0) end
rcon.print(table.concat(out, "\n"))
end)
if not ok then rcon.print("ERR "..tostring(err)) end
