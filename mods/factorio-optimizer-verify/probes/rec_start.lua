-- rec_start.lua: record, every 5 ticks for 1500 ticks, some machines' status, crafts, inputs, their cell's decision and
-- the R signal on their red wire (edit RECIPES). Inject right after the build; read back with rec_get.lua.
local RECIPES = { ["powdered-aluminium"] = true, ["al-pulp-01"] = true, ["crushing-quartz"] = true, ["grade-3-nickel"] = true, ["borax-washing"] = true, ["gravel-to-sand"] = true, ["grade-2-nickel-recrush"] = true }
local run = storage.run
storage.rec = { t0 = run.t0, rows = {}, ms = {} }
for _, m in pairs(run.machines) do
  local e = m.e
  local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
  if r and RECIPES[r.name] then storage.rec.ms[#storage.rec.ms + 1] = { e = e, cell = m.cell, r = r.name } end
end
script.on_nth_tick(5, function(ev)
  local rec = storage.rec
  if not rec or ev.tick - rec.t0 > 1500 then return end
  for _, x in pairs(rec.ms) do
    local e = x.e
    if e.valid then
      local on = "-"
      if x.cell and x.cell.valid then local g = remote.call("flow-combinator", "get", x.cell.unit_number); on = tostring(g and g.mem and g.mem.on) end
      local rn = e.get_circuit_network(defines.wire_connector_id.circuit_red)
      local R = rn and rn.get_signal({ type = "virtual", name = "signal-R" }) or "nonet"
      local inv = e.get_inventory(defines.inventory.crafter_input)
      rec.rows[#rec.rows + 1] = (ev.tick - rec.t0) .. " " .. x.r .. " st" .. e.status .. " fin" .. e.products_finished .. " in" .. (inv and inv.get_item_count() or -1) .. " on=" .. on .. " R=" .. tostring(R) .. string.format(" p%.2f", e.crafting_progress)
    end
  end
end)
rcon.print("recording " .. #storage.rec.ms .. " machines from tick " .. (game.tick - run.t0))
