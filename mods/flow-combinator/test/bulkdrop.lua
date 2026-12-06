local s = game.surfaces[1]
s.always_day = true
for _, e in pairs(s.find_entities_filtered{area={{-90,-90},{90,90}}}) do if e.type ~= "character" then e.destroy() end end
game.forces.player.research_all_technologies()
local eei = s.create_entity{name="electric-energy-interface", position={0,-30}, force="player"}
eei.power_production = 1e9; eei.electric_buffer_size = 1e10
for x = -80, 80, 18 do for y = -30, 60, 18 do s.create_entity{name="substation", position={x, y}, force="player"} end end
storage.t = {}
local D = defines.direction
local function inf(p, give)
  local c = s.create_entity{name="infinity-chest", position=p, force="player"}
  if give then c.set_infinity_container_filter(1, {name="iron-plate", count=100, mode="at-least"}) else c.remove_unfiltered_items = true end
  return c
end
local cases = {
  {k="bulk-inserter", belt="express", side=true},
  {k="bulk-inserter", belt="express", side=false},
  {k="bulk-inserter", belt="fast", side=true},
  {k="bulk-inserter", belt="", side=true},
  {k="fast-inserter", belt="express", side=true},
  {k="inserter", belt="express", side=true},
  {k="long-handed-inserter", belt="express", side=true},
}
for i, c in ipairs(cases) do
  local y = -20 + i * 8
  local pre = c.belt == "" and "" or (c.belt .. "-")
  local bname = pre .. "transport-belt"
  local lname = (c.belt == "" and "" or (c.belt .. "-")) .. "loader"
  local r = (c.k == "long-handed-inserter") and 2 or 1
  for bx = -20, 10 do s.create_entity{name=bname, position={bx + 0.5, y + 0.5}, direction=D.east, force="player"} end
  local ld = s.create_entity{name=lname, position={12, y + 0.5}, direction=D.east, type="input", force="player"}
  if ld then
    local ch = s.find_entities_filtered{position={13.5, y + 0.5}, radius=0.6}[1]
    if not ch then inf({13.5, y + 0.5}, false) end
  end
  local ins
  if c.side then
    inf({-10.5, y + 0.5 - 2 * r}, true)
    ins = s.create_entity{name=c.k, position={-10.5, y + 0.5 - r}, direction=D.north, force="player"}
  else
    inf({-21.5, y + 0.5}, true)
    ins = s.create_entity{name=c.k, position={-20.5, y + 0.5}, direction=D.west, force="player"}
  end
  storage.t[#storage.t + 1] = { k = c.k .. " onto " .. (c.belt == "" and "yellow" or c.belt) .. (c.side and " (beside)" or " (in line)"), e = ins, n = 0, loader = ld and "loader" or "NO LOADER" }
end
storage.prev = {}
script.on_nth_tick(1, function(ev)
  if ev.tick < 300 or ev.tick > 3900 then return end
  for i, t in pairs(storage.t) do
    local h = t.e.held_stack
    local c = h.valid_for_read and h.count or 0
    local p = storage.prev[i] or 0
    if c < p then t.n = t.n + (p - c) end
    storage.prev[i] = c
  end
end)
rcon.print("ok")
--- tick 4000
for _, t in pairs(storage.t) do rcon.print(string.format("%-44s %s hand %2d  moved %5d in 60 s = %.2f/s", t.k, t.loader, t.e.inserter_target_pickup_count, t.n, t.n / 60)) end
