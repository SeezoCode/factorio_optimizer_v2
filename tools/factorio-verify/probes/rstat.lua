-- Machines of some recipes: status, cell on/off, inputs and outputs (edit RECIPES).
local RECIPES = { ["yaedols-spore-4"] = true, ["seaweed-3-dry"] = true, ["cadaveric-processing-03"] = true, ["hydrogen"] = true }
local ok, err = pcall(function()
  local run = storage.run
  local st = {}
  for k, v in pairs(defines.entity_status) do st[v] = k end
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r and RECIPES[r.name] then
      local function inv(id)
        local i = e.get_inventory(id); local t = {}
        if i then for _, c in pairs(i.get_contents()) do t[#t + 1] = c.name .. "=" .. c.count end end
        return table.concat(t, ",")
      end
      local fl = {}
      for i = 1, e.fluids_count do local f = e.get_fluid(i); if f then fl[#fl + 1] = f.name .. "=" .. string.format("%.0f", f.amount) end end
      local on = "-"
      if m.cell and m.cell.valid then local g = remote.call("flow-combinator", "get", m.cell.unit_number); on = tostring(g.mem.on) end
      rcon.print(string.format("%s #%d @%.1f,%.1f %s cell %s prog %.2f fin %d | in {%s} out {%s} fl {%s}", r.name, e.unit_number, e.position.x, e.position.y, st[e.status] or "?", on, e.crafting_progress, e.products_finished, inv(defines.inventory.crafter_input), inv(defines.inventory.crafter_output), table.concat(fl, ",")))
    end
  end
end)
if not ok then rcon.print("ERR " .. tostring(err)) end
