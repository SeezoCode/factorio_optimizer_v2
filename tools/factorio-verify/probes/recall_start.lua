-- recall_start.lua: every 30 ticks for the first 6000, every machine's crafts, status and its cell's decision
-- (storage.recall.rows, one string a sample: "t unit:fin:st:on ..."). Inject right after the build; read with
-- recall_get.lua. Set beside flow-sim --mseries.
local run = storage.run
storage.recall = { t0 = run.t0, rows = {}, ms = {} }
for _, m in pairs(run.machines) do if m.e.valid then storage.recall.ms[#storage.recall.ms + 1] = { e = m.e, cell = m.cell } end end
table.sort(storage.recall.ms, function(a, b) return a.e.unit_number < b.e.unit_number end)
script.on_nth_tick(30, function(ev)
  local rc = storage.recall
  if not rc or ev.tick - rc.t0 > 6000 then return end
  local t = { tostring(ev.tick - rc.t0) }
  for _, x in pairs(rc.ms) do
    local e = x.e
    if e.valid then
      local on = "-"
      if x.cell and x.cell.valid then
        local g = remote.call("flow-combinator", "get", x.cell.unit_number)
        on = (g and g.mem and g.mem.on) and "1" or "0"
      end
      t[#t + 1] = e.unit_number .. ":" .. e.products_finished .. ":" .. e.status .. ":" .. on
    end
  end
  rc.rows[#rc.rows + 1] = table.concat(t, " ")
end)
rcon.print("recording " .. #storage.recall.ms .. " machines from tick " .. (game.tick - run.t0))
