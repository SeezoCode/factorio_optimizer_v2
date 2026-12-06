-- The machines of one recipe: status, inputs, and the belts their inserters pick from (both lanes). Edit RECIPE.
local RECIPE = "glass-1"
local ok, err = pcall(function()
  local run = storage.run
  local st = {}
  for k, v in pairs(defines.entity_status) do st[v] = k end
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r and r.name == RECIPE then
      local inv = {}
      for _, c in pairs(e.get_inventory(defines.inventory.crafter_input) and e.get_inventory(defines.inventory.crafter_input).get_contents() or {}) do inv[#inv + 1] = c.name .. "=" .. c.count end
      rcon.print(string.format("%s @%.1f,%.1f %s in {%s}", RECIPE, e.position.x, e.position.y, st[e.status] or "?", table.concat(inv, ",")))
      local bb = e.bounding_box
      for _, i in pairs(e.surface.find_entities_filtered { area = { { bb.left_top.x - 3, bb.left_top.y - 3 }, { bb.right_bottom.x + 3, bb.right_bottom.y + 3 } }, type = "inserter" }) do
        if i.drop_target == e then
          local p = i.pickup_target
          local s = "  ins @" .. i.position.x .. "," .. i.position.y .. " " .. (st[i.status] or "?") .. (i.disabled_by_script and " SCRIPT-OFF" or "") .. " from " .. (p and (p.name .. "@" .. p.position.x .. "," .. p.position.y) or "nil")
          if p and (p.type == "transport-belt" or p.type == "underground-belt") then
            for l = 1, 2 do
              local tl = p.get_transport_line(l)
              local c = {}
              for _, x in pairs(tl.get_contents()) do c[#c + 1] = x.name .. "=" .. x.count end
              s = s .. " | L" .. l .. " " .. table.concat(c, ",")
            end
          end
          rcon.print(s)
        end
      end
    end
  end
end)
if not ok then rcon.print("ERR " .. tostring(err)) end
