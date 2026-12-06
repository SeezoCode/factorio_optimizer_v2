-- The state `fo-check peek` reads (peek2.py's query, run in the check's mod): per recipe the crafts finished, the
-- machines' statuses, what they lack for a craft and what their outputs hold; the robot network's stock, the fluid
-- stores, and what the check seeded and voided.
local run = storage.run
local net = run.surface.find_logistic_network_by_position(run.machines[1].e.position, game.forces.player)
local rec = {}
for _, m in pairs(run.machines) do
  local e = m.e
  if e.valid then
    local r = e.get_recipe()
    if r then
      local t = rec[r.name] or { pf = 0, n = 0, st = {}, lack = {}, out = {} }
      rec[r.name] = t
      t.pf = t.pf + e.products_finished; t.n = t.n + 1
      local key = "other"
      for k, v in pairs(defines.entity_status) do if v == e.status then key = k end end
      t.st[key] = (t.st[key] or 0) + 1
      for _, ing in pairs(r.ingredients) do
        local have = 0
        if ing.type == "item" then have = e.get_item_count(ing.name) else for k = 1, e.fluids_count do local f = e.get_fluid(k); if f and f.name == ing.name then have = have + f.amount end end end
        if have < ing.amount then t.lack[(ing.type == "fluid" and "[" or "") .. ing.name .. (ing.type == "fluid" and "]" or "")] = math.floor(have) end
      end
      local o = e.get_output_inventory()
      if o then for _, c in pairs(o.get_contents()) do t.out[c.name] = (t.out[c.name] or 0) + c.count end end
    end
  end
end
local stock = {}
if net then for _, c in pairs(net.get_contents()) do stock[c.name] = (stock[c.name] or 0) + c.count end end
local fst = {}
for k, byt in pairs(run.fstore or {}) do local n = 0; for _, a in pairs(byt) do n = n + a end; fst[k] = math.floor(n) end
rcon.print(helpers.table_to_json({ tick = game.tick - run.t0, phase = run.phase, rec = rec, stock = stock, fstock = fst, seeded = run.seeded, voided = run.voided, kept = run.void_kept }))
