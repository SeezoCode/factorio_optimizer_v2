-- Crafts by recipe now (for a time series to set beside the flow simulator: fo-check probe <check> pf.lua --every S --append FILE).
local ok, err = pcall(function()
  local run = storage.run
  local pf = {}
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then pf[r.name] = (pf[r.name] or 0) + e.products_finished end
  end
  rcon.print(helpers.table_to_json({ t = game.tick - run.t0, pf = pf, boot = run.bootstrapped, seeded = run.seeded }))
end)
if not ok then rcon.print("ERR " .. tostring(err)) end
