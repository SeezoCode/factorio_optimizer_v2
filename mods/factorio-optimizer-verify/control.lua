-- Builds a factorio_optimizer "test copy" blueprint for real and measures it. The blueprint string arrives in pieces
-- (/verify_append, RCON packets are small), /verify_start builds it on a lab-tile surface, powers every electric
-- network with an energy interface, runs the game for a warm-up and a measuring window and writes
-- script-output/factorio-optimizer-verify.json. fo-check drives this over RCON on a headless server.
--
-- The test copy feeds every input port with a loader from an infinity chest and empties every output port with a
-- loader into an infinity chest (fluids: infinity pipes, a drain at outputs). To count what flows, the chests become
-- plain stores: inputs are topped up by script every tick (what was added is what the factory took) and outputs are
-- emptied every tick (what was removed is what the factory made). Fluid drains are emptied the same way.

-- A product's chance: Factorio 2.0 gives it as independent_probability times the width of its shared_probability
-- range (the older field, probability, where a version still has it). Lost before 2026-12-03: every export and
-- every rule took such a product as given every craft (chem's pu-238, 1 in 100 salt-solution crafts, as 1 a craft).
local function prob_of(p)
  if p.probability then return p.probability end
  local s = p.shared_probability
  return (p.independent_probability or 1) * (s and ((s.max or 1) - (s.min or 0)) or 1)
end

local REPORT = "factorio-optimizer-verify.json"
-- Ticks between status samples while measuring: a prime, so no machine or inserter cycle stays in step with it.
local SAMPLE = 47

local STATUS = {}
-- Helper functions the tick handler sets each tick: kept here, not in storage.run (a save cannot hold functions;
-- --checkpoint-min saves the game). Gone after a load until the handler sets them again (their callers check).
local FN = {}
for k, v in pairs(defines.entity_status) do STATUS[v] = k end

local CRAFTERS = { ["assembling-machine"] = true, ["furnace"] = true, ["rocket-silo"] = true }
local BELTS = { ["transport-belt"] = true, ["underground-belt"] = true, ["splitter"] = true }
local LOADERS = { ["loader"] = true, ["loader-1x1"] = true }

local function reply(t)
  local s = helpers.table_to_json(t)
  if rcon then rcon.print(s) end
  log("factorio-optimizer-verify: " .. s)
end

local function str(x)
  if type(x) == "string" then return x end
  if x == nil then return nil end
  return x.name
end

local function round(v, step) return math.floor(v / step + 0.5) * step end

local function bp_pos(run, p)
  return { x = round(p.x - run.dx, 0.5), y = round(p.y - run.dy, 0.5) }
end

local function add(t, k, n) t[k] = (t[k] or 0) + n end

-- An ingredient in a machine: in its input slots only. A Py farm runs on animals in its module slots, and a reproductive
-- complex holding xeno as modules, short of the xeno its recipe takes, was never seen waiting for it: its maker stayed
-- off for good (production science).
local function held(e, name)
  local inv = e.get_inventory(defines.inventory.crafter_input)
  if inv then return inv.get_item_count(name) end
  return e.get_item_count(name)
end

-- "name", or "name@quality" for anything but normal (as the solver writes items in ports.json).
local function key(name, quality)
  quality = str(quality)
  if quality and quality ~= "normal" then return name .. "@" .. quality end
  return name
end

-- Items on a belt as one string, so two snapshots compare by equality: unchanged means nothing on it moved.
local function belt_key(e)
  local parts = {}
  for i = 1, e.get_max_transport_line_index() do
    local ok, items = pcall(function() return e.get_transport_line(i).get_detailed_contents() end)
    if ok then
      for _, it in pairs(items) do parts[#parts + 1] = i .. ":" .. it.unique_id .. "@" .. string.format("%.3f", it.position) end
    end
  end
  if #parts == 0 then return nil end
  return table.concat(parts, ",")
end

local function belt_items(e)
  local out = {}
  for i = 1, e.get_max_transport_line_index() do
    for _, it in pairs(e.get_transport_line(i).get_contents()) do add(out, key(it.name, it.quality), it.count) end
  end
  return out
end

local function set_research(force, params, warnings)
  force.enable_all_recipes()
  for name, _ in pairs(prototypes.quality) do
    if name ~= "quality-unknown" then pcall(function() force.unlock_quality(name) end) end
  end
  local level = params.inserter_capacity or 0
  for i = 1, level do
    local t = force.technologies["inserter-capacity-bonus-" .. i]
    if t then t.researched = true else warnings[#warnings + 1] = "no technology inserter-capacity-bonus-" .. i end
  end
  if (params.belt_stack_size or 1) > 1 then force.belt_stack_size_bonus = params.belt_stack_size - 1 end
  for name, bonus in pairs(params.productivity or {}) do
    if force.recipes[name] then force.recipes[name].productivity_bonus = bonus
    else warnings[#warnings + 1] = "no recipe " .. name .. " for productivity research" end
  end
end

local function surface_for(radius_chunks)
  local name = "verify"
  if game.surfaces[name] then game.delete_surface(name) name = "verify-" .. game.tick end
  local s = game.create_surface(name)
  s.generate_with_lab_tiles = true
  s.always_day = true
  s.request_to_generate_chunks({ 0, 0 }, radius_chunks)
  s.force_generate_chunk_requests()
  return s
end

-- Item request proxies (modules for machines and beacons): put the items straight in.
-- Catalysts (an item or fluid the recipe takes and gives back): a new build starts with none in its loop, so each
-- such machine gets a few crafts' worth (plan.Port.priming; a real game fills the loop once by hand). Production loops
-- (params.seeds, plan.json "seeds", e.g. Py's farms feeding each other) too. Only what the machine is short of: this
-- runs again through the first half of the warm-up (see seed_tick), which starts loops whose crafts do not line up (Py's
-- ammonia -> formamide -> formic acid -> ammonia). Returns whether the machine takes any of them.
-- A warm start (params.prime_all): two crafts' worth of each ingredient (one of a carrier); fluids at a temperature
-- the recipe takes (a product's of the same name, a seeded one, or the fluid's default).
-- Items the plan has a machine of recipe [r] take that the recipe does not: its fuel (a burner's biomass, coal).
local function fuel_items(run, r)
  local out = {}
  local ings = {}
  for _, ing in pairs(r.ingredients) do ings[ing.name] = true end
  for item in pairs((run.params.demand_of or {})[r.name] or {}) do
    if not ings[item] and prototypes.item[item] then out[#out + 1] = item end
  end
  return out
end

-- The belt a sink takes from: its loader's input, or for a local sink (an inserter into a chest beside a block) the
-- belt the inserter picks from.
local function sink_belt(s)
  if s.belt then return s.belt.valid and s.belt or nil end
  return s.loader and s.loader.valid and ((s.loader.belt_neighbours or {}).inputs or {})[1] or nil
end

local function warm_start(run, e, r)
  -- A burner's fuel too (it only ever got the recipe's ingredients: Py logistic science's biomass powerplant, heating
  -- the molten salt the outlet gas ring is reheated with, never ran).
  pcall(function()
    local fuel = e.get_fuel_inventory()
    if fuel then for _, f in pairs(fuel_items(run, r)) do if fuel.get_item_count(f) < 5 then fuel.insert { name = f, count = 5 } end end end
  end)
  local carrier = {}
  for _, name in pairs(run.params.seed_carriers or {}) do carrier[name] = true end
  -- (A catalyst, an item the recipe gives back, one craft's worth too, as a player puts one in: two each overfilled
  -- the ring of Py logistic science's two mukmoux renders, which hand their programmable speaker to each other; both
  -- stood with their outputs full of speakers, made no cages, and the cage ring never started.)
  for _, p in pairs(r.products) do carrier[p.name] = carrier[p.name] or (p.type == "item" and true) or nil end
  for _, ing in pairs(r.ingredients) do
    if ing.type == "item" then
      pcall(function()
        local want = math.ceil(ing.amount * (carrier[ing.name] and 1 or 2))
        local have = held(e, ing.name)
        if have < want then e.insert { name = ing.name, count = want - have } end
      end)
    else
      pcall(function()
        local temps = (run.params.seed_temps or {})[ing.name] or {}
        local cands = {}
        for _, t in pairs(temps) do cands[#cands + 1] = t end
        cands[#cands + 1] = prototypes.fluid[ing.name].default_temperature
        local t = nil
        for _, c in ipairs(cands) do
          if (ing.minimum_temperature == nil or c >= ing.minimum_temperature) and (ing.maximum_temperature == nil or c <= ing.maximum_temperature) then t = c; break end
        end
        if not t then t = ing.minimum_temperature or cands[1] end
        for k = 1, (e.fluids_count or 0) do
          local f = e.get_fluid_filter(k)
          local proto = e.get_fluid_box_prototype(k)
          if proto and proto.index == nil and proto[1] then proto = proto[1] end
          -- (A furnace has no recipe and so no filter before it is fed: Py's barrelling machine. Its first empty
          -- input box then.)
          local furnace = not f and run.params.prime_full and e.type == "furnace" and e.get_fluid(k) == nil
          if (furnace or (f and f.name == ing.name)) and proto and proto.production_type == "input" then
            -- (params.prime_full: the whole box, as it stands in a factory that has run for a while. A box far
            -- larger than its craft fills before anyone else on the pipe is served: Py logistic science's wax
            -- barreller, planned for a craft in three hours, holds 1,000 wax and had 862 of the first 1,200 made
            -- while the mold machine stood at 18 of its 20 for eight hours, and the casting chain behind it.)
            local full = run.params.prime_full and e.get_fluid_capacity(k) or 0
            if not pcall(function() e.set_fluid(k, { name = ing.name, amount = math.max(full, ing.amount * 2), temperature = t }) end) then
              pcall(function() e.set_fluid(k, { name = ing.name, amount = ing.amount, temperature = t }) end)
            end
          end
        end
      end)
    end
  end
end

-- What the check hands out to loops (report "seeded", by hour in the timeline): a loop that makes its own starter
-- stops drawing on it, and the hour it does is when the loop closed.
local function seeded_count(run, name, n)
  if not n or n <= 0 then return end
  run.seeded = run.seeded or {}
  run.seeded[name] = (run.seeded[name] or 0) + n
  if run.phase == "measure" then
    run.seeded_measure = run.seeded_measure or {}
    run.seeded_measure[name] = (run.seeded_measure[name] or 0) + n
  end
end

local function prime(run, e, r, crafted, rec)
  local back, made_at, seeded, own = {}, {}, {}, {}
  for _, p in pairs(r.products) do back[p.name] = true; made_at[p.name] = p.temperature; own[p.name] = true end
  for _, name in pairs(run.params.seeds or {}) do back[name] = true; seeded[name] = true end
  local carrier = {}
  for _, name in pairs(run.params.seed_carriers or {}) do carrier[name] = true end
  local any = false
  for _, ing in pairs(r.ingredients) do
    if back[ing.name] then
      any = true
      -- (params.seed_carrier_cut: unless it is also the starter of its loop: then a craft's worth while short. Chemical
      -- science's hot-air loop (hot air, iron sticks, rich dust, chromite sand, acetone, solvent, outlet gas, hot
      -- bricks) had hot bricks as its starter, a carrier too, so after its first craft the hot-air maker was never
      -- given one: 3,455 calls, nothing handed in, and the loop ran at a tenth of its plan through the warm-up.)
      local cut = run.params.seed_carrier_cut and seeded[ing.name] and carrier[ing.name]
      if ing.type == "item" and crafted and carrier[ing.name] and not cut then
        -- (a loop that has started holds what was put in: added to after that, Py science 2's two-machine brick ring,
        -- passing bricks hand to hand, took in 75 bricks, both outputs filled, and each refused the other's bricks.
        -- Too few only slow a ring; too many lock it.)
      elseif ing.type == "item" then
        -- (params.seed_kit: the starters as one delivery. Each machine taking a starter item gets that many crafts'
        -- worth of it at the start, up to a stack, and nothing afterwards (with params.seed_stop).)
        local want = math.ceil(ing.amount * (carrier[ing.name] and 1 or (seeded[ing.name] and (((not crafted) and run.params.seed_kit) or 5) or 2)))
        if run.params.seed_kit and seeded[ing.name] and not carrier[ing.name] and not crafted then
          local stack = prototypes.item[ing.name] and prototypes.item[ing.name].stack_size or 50
          want = math.min(want, math.max(stack, math.ceil(ing.amount)))
        end
        -- Once it has crafted, an item it gives back itself only while it lacks a craft's worth, up to that: topped up
        -- past what its inserters fill to, it takes nothing from its own return loop, and its returns pile up until it
        -- stands full for good (Py production's ulric corral, topped up to 5 bedding while it waited for raw fiber).
        if crafted and own[ing.name] then want = ing.amount end
        if crafted and cut then want = ing.amount end
        -- (params.seed_own_wait: nor while its output holds some of it: that is on its way back. Put in by script, past
        -- the limit a machine takes ingredients to, it crafted on: chemical science's pu-241 transmutation (40 pu-241
        -- in, 24 back onto the two-tile belt it takes from) ended with 54 in its output, over the 48 at which a machine
        -- stops taking ingredients, so it took none from its belt, the belt stayed full, the output stayed full, and it
        -- made 6 of 73 planned crafts in five hours; the nuclear samples ran on their starting stock until hour 5.)
        local own_wait = false
        if run.params.seed_own_wait and own[ing.name] and ing.type == "item" then
          pcall(function()
            local out = e.get_inventory(defines.inventory.crafter_output)
            if out and out.get_item_count(ing.name) > 0 then own_wait = true end
          end)
        end
        if own_wait then want = 0 end
        -- (A catalyst the machine also gives to others, Py's moss farm's coarse, is topped up like a seed: the
        -- classifier took the first batch and the farm stood short of the 15 it needs.)
        pcall(function()
          local have = held(e, ing.name)
          local add = want - have
          -- A top-up once the loop runs: within 5 times the plan's use by this machine since the start (Py science
          -- 1's seaweed burner, fed whenever short, crafted 1375 times instead of about 15 and filled its belts with ash).
          if crafted and rec then
            local rate = ((run.params.seed_rates or {})[r.name] or {})[ing.name]
            if rate then
              rec.given = rec.given or {}
              local allowed = rate * 5 * (game.tick - run.t0) / 60 + want
              -- (params.seed_budget, hours: in all, at most that many hours of the machine's planned use: the
              -- starters as a kit of known size, handed in as the machine runs short.)
              if run.params.seed_budget then allowed = rate * run.params.seed_budget * 3600 + want end
              add = math.min(add, math.floor(allowed - (rec.given[ing.name] or 0)))
            end
          end
          if add > 0 then
            local n = e.insert { name = ing.name, count = add }
            if rec then rec.given = rec.given or {}; rec.given[ing.name] = (rec.given[ing.name] or 0) + n end
            seeded_count(run, ing.name, n)
          end
        end)
      else
        local ok_, err = pcall(function()
          for k = 1, (e.fluids_count or 0) do
            local f = e.get_fluid_filter(k)
            local proto = e.get_fluid_box_prototype(k)
            if proto and proto.index == nil and proto[1] then proto = proto[1] end
            -- At the temperature the recipe gives it back at, else one the plan seeds it at (Py's outlet gas ring:
            -- the stone-brick heaters take it at 1000 and give it back cooler), else its default; none when no such
            -- temperature is one it takes (Py's warmer-stone-brick takes coke oven gas at 500 and gives it at 250).
            local function takes(t) return (ing.minimum_temperature == nil or t >= ing.minimum_temperature) and
              (ing.maximum_temperature == nil or t <= ing.maximum_temperature) and (ing.temperature == nil or t == ing.temperature) end
            local cands = {}
            if made_at[ing.name] then cands[#cands + 1] = made_at[ing.name] end
            if seeded[ing.name] then for _, st in pairs((run.params.seed_temps or {})[ing.name] or {}) do cands[#cands + 1] = st end end
            if not made_at[ing.name] then cands[#cands + 1] = prototypes.fluid[ing.name].default_temperature end
            local t, ok = cands[1], false
            for _, c in ipairs(cands) do if takes(c) then t, ok = c, true; break end end
            local have = e.get_fluid(k)
            -- (params.seed_budget: a fluid too, once the machine has crafted.)
            local spent = false
            if run.params.seed_budget and crafted and rec then
              local rate = ((run.params.seed_rates or {})[r.name] or {})[ing.name]
              rec.given = rec.given or {}
              if rate and (rec.given["[" .. ing.name .. "]"] or 0) >= rate * run.params.seed_budget * 3600 then spent = true end
            end
            if ok and not spent and f and f.name == ing.name and proto and proto.production_type == "input" and (not have or have.amount < ing.amount) then
              -- Two crafts' worth, or one where the box holds less.
              if not pcall(function() e.set_fluid(k, { name = ing.name, amount = ing.amount * 2, temperature = t }) end) then
                e.set_fluid(k, { name = ing.name, amount = ing.amount, temperature = t })
              end
              local now = e.get_fluid(k)
              if rec then rec.given = rec.given or {}; rec.given["[" .. ing.name .. "]"] = (rec.given["[" .. ing.name .. "]"] or 0) + (now and now.amount or 0) - (have and have.amount or 0) end
              seeded_count(run, "[" .. ing.name .. "]", (now and now.amount or 0) - (have and have.amount or 0))
            end
          end
        end)
        if not ok_ and not run.prime_error then run.prime_error = true; run.warnings[#run.warnings + 1] = "priming " .. ing.name .. " in " .. e.name .. ": " .. tostring(err) end
      end
    end
  end
  return any
end

-- Tops up the primed machines every 2 s through the first half of the warm-up.
-- Top-ups go only to a machine standing short of ingredients (see seed_tick for how often). Items a loop only passes round
-- (params.seed_carriers) only until the machine has crafted: topping those up floods the loop (Py science 2's
-- stone-brick heat ring: bricks are only heated and cooled, so every top-up stayed in the ring until its belts were
-- full, every machine's output was full, and a machine with a full output takes no ingredients: gridlock). Seeds a
-- loop uses up (Py science 1's seaweed: its fertilizer also needs ash that three other users share) are topped up
-- until the loop runs; fluids too (chemical loops whose crafts do not line up: ammonia -> formamide -> formic acid).
local SEED_TOPUPS = 10
local function seed_tick(run)
  -- Through the whole warm-up (never while measuring: a loop that cannot keep itself going shows there).
  -- params.seed_through: while measuring too. A loop the size of the factory had not gone round once in 60 game-hours
  -- from empty (Py logistic science: tin, acetone, fish, lamps, circuits, tin plate), and 26 to 33 recipes that ran at
  -- their rate stood within three hours of the hand-outs ending; what is handed out is counted by the hour instead.
  if not (run.phase == "warmup" or (run.phase == "measure" and run.params.seed_through)) or game.tick % 120 ~= 0 then return end
  -- params.seed_stop: only in the first so many game seconds, as a player's one delivery.
  if run.params.seed_stop and game.tick - run.t0 > run.params.seed_stop * 60 then return end
  local short = { [defines.entity_status.no_ingredients] = true, [defines.entity_status.item_ingredient_shortage] = true,
    [defines.entity_status.fluid_ingredient_shortage] = true }
  for _, p in pairs(run.primes or {}) do
    if p.e.valid and short[p.e.status] then
      local crafted = p.e.products_finished > (p.pf0 or 0)
      -- After the first craft only seeds a loop uses up (prime leaves carriers alone then), as often as it stands short;
      -- before it, at most SEED_TOPUPS times.
      if crafted or (p.topups or 0) < SEED_TOPUPS then
        p.topups = (p.topups or 0) + 1
        prime(run, p.e, p.r, crafted, p)
      end
    end
  end
end

local function fulfil_proxies(surface)
  local n = 0
  for _, p in pairs(surface.find_entities_filtered { type = "item-request-proxy" }) do
    local target = p.proxy_target
    if target then
      for _, plan in pairs(p.insert_plan or {}) do
        local item = { name = str(plan.id.name), quality = str(plan.id.quality) or "normal" }
        for _, at in pairs((plan.items or {}).in_inventory or {}) do
          item.count = at.count or 1
          local inv = target.get_inventory(at.inventory)
          local done = inv and inv[at.stack + 1] and inv[at.stack + 1].set_stack(item)
          if not done then target.insert(item) end
          n = n + item.count
        end
      end
    end
    p.destroy()
  end
  return n
end

-- One energy interface per electric network of the blueprint, wired to one of its poles, off to the side.
local function power(run, surface, force, x0, y0)
  local nets = {}
  for _, p in pairs(surface.find_entities_filtered { type = "electric-pole", force = force }) do
    local id = p.electric_network_id
    if id then nets[id] = nets[id] or {}; table.insert(nets[id], p) end
  end
  local y, count, unwired = y0, 0, 0
  for _, poles in pairs(nets) do
    local eei = surface.create_entity { name = "electric-energy-interface", position = { x0, y }, force = force }
    eei.electric_buffer_size = 1e15
    eei.power_production = 1e13
    eei.energy = 1e15
    local hub = surface.create_entity { name = "medium-electric-pole", position = { x0 + 1.5, y - 0.5 }, force = force }
    local from = hub.get_wire_connector(defines.wire_connector_id.pole_copper, true)
    local ok = false
    for _, p in ipairs(poles) do
      local to = p.get_wire_connector(defines.wire_connector_id.pole_copper, true)
      if to and from.connect_to(to, false, defines.wire_origin.script) then ok = true; break end
    end
    if not ok then unwired = unwired + 1 end
    count = count + 1
    y = y + 4
  end
  return count, unwired
end

-- How many crafts' expected worth of a product in its output stops a machine taking ingredients: the game's overload
-- multiplier, one more than the crafts it finishes in a second, at least two.
local FULL_OUT_STATUS = { [defines.entity_status.full_output] = true, [defines.entity_status.waiting_for_space_in_destination] = true }
-- (A machine that places its results on a tile of its own (vector_to_place_result) stops at one craft's worth: it
-- passes its output on as it goes, and with a product it cannot place it starts no craft. Chemical science's mk04 sap
-- mulcher (wpu-mk04, 9 fertilizer a craft) stood with 14 while its exit opened at 18.)
local function relief_limit(e, r)
  local v = e.valid and e.prototype.vector_to_place_result
  if v and (v[1] ~= 0 or v[2] ~= 0 or (v.x or 0) ~= 0 or (v.y or 0) ~= 0) then return 1 end
  return math.max(2, math.ceil(e.crafting_speed / r.energy) + 1)
end

-- params.loop_valves: the pipe behind a loop valve counts as the pipe in front of it, for who waits on what. A valve
-- built along the pipe (not at the user) leaves the user on a segment of its own, and pull found nobody waiting on
-- the makers' pipe: Py science 2's bioplastic maker stood without methanol, its makers switched off, the pipe at
-- 79% and the valve opening at 80%. Looked up again every ten seconds (segments renumber when pipes change).
local function seg_alias()
  local run = storage.run
  if not (run and run.lv_ents) then return nil end
  if run.seg_alias and game.tick - (run.seg_alias_t or 0) < 600 then return run.seg_alias end
  local a = {}
  for _, v in pairs(run.lv_ents) do
    if v.valid then pcall(function()
      local vs = v.has_fluid_segment(1) and v.get_fluid_segment_id(1)
      for _, c in pairs(v.get_fluid_box_pipe_connections(1) or {}) do
        local t, j = c.target, c.target_fluidbox_index or 1
        if vs and t and t.valid and t.has_fluid_segment(j) then
          local ts = t.get_fluid_segment_id(j)
          if ts ~= vs then a[ts] = vs end
        end
      end
    end) end
  end
  run.seg_alias, run.seg_alias_t = a, game.tick
  return a
end

local function with_alias(out)
  local a = seg_alias()
  if a then
    local n = #out
    for i = 1, n do if a[out[i]] then out[#out + 1] = a[out[i]] end end
  end
  return out
end

-- The pipe networks a machine's fluid storage [i] belongs to (its own segment, or those of the pipes it connects to).
local function box_segments(e, i)
  local out = {}
  pcall(function()
    if e.has_fluid_segment(i) then out[#out + 1] = e.get_fluid_segment_id(i)
    else
      for _, c in pairs(e.get_fluid_box_pipe_connections(i) or {}) do
        local j = c.target_fluidbox_index or 1
        if c.target and c.target.valid and c.target.has_fluid_segment(j) then out[#out + 1] = c.target.get_fluid_segment_id(j) end
      end
    end
  end)
  return with_alias(out)
end

-- The tiles a machine places its results on directly (vector_to_place_result: Py's sap extractor, like a drill): the
-- check builds nothing there. An exit chest at the sap extractor's drop tile took every sap it made on Py science 2
-- (4,500 in four hours, counted as the neighbouring mulcher's overflow) while the seed maker stood without.
local function on_drop_tile(run, surface, x, y)
  if not run.drop_tiles then
    run.drop_tiles = {}
    for _, e in pairs(surface.find_entities_filtered { type = { "assembling-machine", "furnace", "mining-drill" } }) do
      local v = e.prototype.vector_to_place_result
      if v and (v[1] ~= 0 or v[2] ~= 0 or (v.x or 0) ~= 0 or (v.y or 0) ~= 0) then
        local d = e.drop_position
        run.drop_tiles[math.floor(d.x) .. "," .. math.floor(d.y)] = true
      end
    end
  end
  return run.drop_tiles[math.floor(x) .. "," .. math.floor(y)] == true
end

-- params.real_voids: a fluid output port of the test copy (an infinity pipe that drains its pipes, or holds them at
-- most half full) ends as it would in a game instead: a pipe in its place, Py's overflow valve (it lets through what
-- lies above 80% full) and behind it the building that destroys the fluid, an exhaust pipe for a gas (1x1) or a
-- sinkhole for a liquid (3x3). Neither needs power and both pick their recipe by what arrives (measured 2026-11-17:
-- about 3,500/s through the valve). Counted by the building's crafts (report "real_voids"). False where the three
-- do not fit, and the port stays the test copy's.
local function real_void(run, surface, force, e, f)
  if not run.void_of then
    run.void_of = {}
    for _, v in pairs({ { "py-venting", "py-gas-vent" }, { "py-runoff", "py-sinkhole" } }) do
      if prototypes.entity[v[2]] then
        for _, rp in pairs(prototypes.get_recipe_filtered { { filter = "category", category = v[1] } }) do
          local ing = rp.ingredients[1]
          if ing and ing.type == "fluid" and #rp.ingredients == 1 then run.void_of[ing.name] = { name = v[2], amount = ing.amount } end
        end
      end
    end
    run.real_voids = { built = {}, no_room = 0, no_void = {} }
  end
  local rv = run.real_voids
  local v = run.void_of[f.name]
  if not v or not prototypes.entity["py-overflow-valve"] then rv.no_void[f.name] = true; return false end
  local pos, kind = e.position, "pipe"
  for _, x in pairs(surface.find_entities_filtered { position = pos, radius = 1.2, type = { "pipe", "pipe-to-ground" }, force = force }) do
    if x.type == "pipe" then kind = x.name
    elseif kind == "pipe" and prototypes.entity[(x.name:gsub("%-to%-ground", ""))] then kind = (x.name:gsub("%-to%-ground", "")) end
  end
  local D = defines.direction
  local size = prototypes.entity[v.name].tile_width
  local half = (size - 1) / 2
  local FLUID_TYPES = { "pipe", "pipe-to-ground", "infinity-pipe", "storage-tank", "pump", "valve", "furnace", "assembling-machine", "boiler", "generator" }
  -- Straight out of the port, or behind up to six more pipes where the first tiles are taken (a sinkhole is 3x3).
  for k = 0, 6 do
    for _, d in pairs({ { 1, 0, D.west }, { -1, 0, D.east }, { 0, 1, D.north }, { 0, -1, D.south } }) do
      local chain = {}
      for i = 1, k do chain[i] = { pos.x + d[1] * i, pos.y + d[2] * i } end
      local vp = { pos.x + d[1] * (k + 1), pos.y + d[2] * (k + 1) }
      local sp = { pos.x + d[1] * (k + 2 + half), pos.y + d[2] * (k + 2 + half) }
      local fits = surface.can_place_entity { name = "py-overflow-valve", position = vp, direction = d[3], force = force }
        and surface.can_place_entity { name = v.name, position = sp, force = force }
        and not on_drop_tile(run, surface, vp[1], vp[2])
      for ox = -half, half do for oy = -half, half do
        if fits and on_drop_tile(run, surface, sp[1] + ox, sp[2] + oy) then fits = false end
      end end
      for _, cp in pairs(chain) do if fits and on_drop_tile(run, surface, cp[1], cp[2]) then fits = false end end
      -- (A pipe joins whatever holds fluid beside it: the added ones stand clear of everything but their own line.)
      for _, cp in pairs(chain) do
        if fits and not surface.can_place_entity { name = kind, position = cp, force = force } then fits = false end
        if fits then
          for _, side in pairs({ { d[2], d[1] }, { -d[2], -d[1] } }) do
            if #surface.find_entities_filtered { position = { cp[1] + side[1], cp[2] + side[2] }, type = FLUID_TYPES, force = force } > 0 then fits = false end
          end
        end
      end
      if fits then
        e.destroy()
        local made = {}
        made[#made + 1] = surface.create_entity { name = kind, position = pos, force = force }
        for _, cp in pairs(chain) do made[#made + 1] = surface.create_entity { name = kind, position = cp, force = force } end
        local valve = surface.create_entity { name = "py-overflow-valve", position = vp, direction = d[3], force = force }
        made[#made + 1] = valve
        local sink
        for _, sd in pairs({ D.north, D.east, D.south, D.west }) do
          sink = surface.create_entity { name = v.name, position = sp, direction = sd, force = force }
          local joined = false
          if sink then
            for _, c in pairs(sink.get_fluid_box_pipe_connections(1)) do if c.target == valve then joined = true end end
            if joined then break end
            sink.destroy(); sink = nil
          end
        end
        if #made == k + 2 and valve and sink then
          rv.built[#rv.built + 1] = { e = sink, fluid = f.name, amount = v.amount, pos = bp_pos(run, pos), was = f.mode, pipes = k }
          return true
        end
        -- (Could not be joined: back to a port of the test copy.)
        if sink then sink.destroy() end
        for _, x in pairs(made) do if x and x.valid then x.destroy() end end
        local back = surface.create_entity { name = "infinity-pipe", position = pos, force = force }
        back.set_infinity_pipe_filter(f)
        rv.no_room = rv.no_room + 1
        rv.failed = (rv.failed or 0) + 1
        return true
      end
    end
  end
  rv.no_room = rv.no_room + 1
  return false
end

local function start(params)
  -- params.mod_settings: runtime-global settings of other mods to set first (the factory-flow mod's, for --flow-mod).
  -- (Only the mod that owns a setting may write it: through the mod's own remote call where it has one. Writing them
  -- from here failed silently, and every --flow-mod run before 2026-11-18 ran on the mod's defaults.)
  local unset = {}
  for k, v in pairs(params.mod_settings or {}) do
    local ok = false
    if remote.interfaces["factory-flow"] and remote.interfaces["factory-flow"].set then
      ok = pcall(function() remote.call("factory-flow", "set", k, v) end)
    end
    if not ok then ok = pcall(function() settings.global[k] = { value = v } end) end
    if not ok or settings.global[k] == nil or settings.global[k].value ~= v then unset[#unset + 1] = k end
  end
  local text = table.concat(storage.buf or {})
  storage.buf = {}
  local inv = game.create_inventory(1)
  local stack = inv[1]
  if stack.import_stack(text) == 1 or not stack.valid_for_read then inv.destroy(); return { error = "could not import the blueprint string" } end
  if stack.is_blueprint_book then
    local book = stack.get_inventory(defines.inventory.item_main)
    stack = book[stack.active_index or 1]
  end
  if not stack.is_blueprint then inv.destroy(); return { error = "not a blueprint" } end
  local bp_entities = stack.get_blueprint_entities() or {}
  if #bp_entities == 0 then inv.destroy(); return { error = "the blueprint is empty" } end
  local minx, miny, maxx, maxy = math.huge, math.huge, -math.huge, -math.huge
  for _, e in pairs(bp_entities) do
    minx = math.min(minx, e.position.x); miny = math.min(miny, e.position.y)
    maxx = math.max(maxx, e.position.x); maxy = math.max(maxy, e.position.y)
  end

  local warnings = {}
  local force = game.forces.player
  set_research(force, params, warnings)
  local surface = surface_for(math.ceil(math.max(maxx - minx, maxy - miny) / 64) + 2)
  local ghosts = stack.build_blueprint { surface = surface, force = force, position = { 0, 0 },
                                        build_mode = defines.build_mode.forced, skip_fog_of_war = false }
  inv.destroy()

  -- Blueprint coordinates of what is built, so positions in the report match the solver's layout.
  local gx, gy = math.huge, math.huge
  for _, g in pairs(ghosts) do
    if g.valid then gx = math.min(gx, g.position.x); gy = math.min(gy, g.position.y) end
  end
  local run = { dx = gx - minx, dy = gy - miny, warnings = warnings, params = params, surface = surface }

  local revived, failed, tiles, entity_ghosts = 0, {}, 0, 0
  for _, g in pairs(ghosts) do
    if g.valid and g.type == "tile-ghost" then
      if g.revive() then tiles = tiles + 1 end
    end
  end
  for _, g in pairs(ghosts) do
    if g.valid and g.type == "entity-ghost" then
      entity_ghosts = entity_ghosts + 1
      local name = g.ghost_name
      -- (params.raise_built: as a player's build, so a mod like factory-flow sees the entity and its tags.)
      local _, ent = g.revive { raise_revive = params.raise_built == true }
      if ent then revived = revived + 1 else add(failed, name, 1) end
    end
  end
  local modules = fulfil_proxies(surface)
  local networks, unwired = power(run, surface, force, maxx + run.dx + 6, miny + run.dy)
  -- Robot links (blocks.bot_links): logistic robots into every roboport, as a player would put them in.
  -- (params.robot: which; else the slowest logistic robot a player can build: Pyanodon hides the base game's, and its
  -- own mk01 comes with green science. The check used to put in the hidden base one, 3 tiles/s and one item a trip.)
  local robot = params.robot
  if not robot then
    local best
    for name, it in pairs(prototypes.item) do
      local pr = it.place_result
      if pr and pr.type == "logistic-robot" and not it.hidden and (not best or (pr.speed or 0) < best.speed) then
        best = { name = name, speed = pr.speed or 0 }
      end
    end
    robot = best and best.name or "logistic-robot"
  end
  run.robot = robot
  if params.robots_per_roboport and params.robots_per_roboport > 0 and prototypes.item[robot] then
    for _, r in pairs(surface.find_entities_filtered { type = "roboport", force = force }) do
      pcall(function() r.insert { name = robot, count = params.robots_per_roboport } end)
    end
  end

  -- Furnace-type machines' planned recipes (blueprint tags; the game sets theirs only once something arrives).
  local planned = {}
  local planned_flow = {}  -- (the flow tags of fo-check tag: the plan per machine, for params.circuit)
  for _, be in pairs(bp_entities) do
    if be.tags and be.tags.recipe then planned[be.position.x .. "," .. be.position.y] = be.tags.recipe end
    if be.tags and be.tags.flow then planned_flow[be.position.x .. "," .. be.position.y] = be.tags.flow end
  end
  run.machines, run.inserters, run.belts, run.sources, run.sinks, run.drains = {}, {}, {}, {}, {}, {}
  run.primes = {}
  local counts = {}
  for _, e in pairs(surface.find_entities_filtered { force = force }) do
    add(counts, e.name, 1)
    local t = e.type
    if CRAFTERS[t] then
      local r = e.get_recipe()
      local pos = bp_pos(run, e.position)
      local plan_recipe = planned[pos.x .. "," .. pos.y]
      if not r and plan_recipe then r = prototypes.recipe[plan_recipe] end
      run.machines[#run.machines + 1] = { e = e, name = e.name, recipe = r and r.name, plan_recipe = plan_recipe, pos = pos, statuses = {},
        flow = planned_flow[pos.x .. "," .. pos.y] }
      -- Catalysts (an item or fluid the recipe takes and gives back): a new build starts with none in its loop, so
      -- each such machine gets a few crafts' worth (plan.Port.priming; a real game fills the loop once by hand).
      if r and prime(run, e, r) then run.primes[#run.primes + 1] = { e = e, r = r, pf0 = e.products_finished } end
      -- params.prime_all: a warm start, every machine given two crafts' worth of everything it takes (one of what a
      -- loop only passes round), so a check shows whether the factory runs once going, apart from how it starts.
      if r and run.params.prime_all then warm_start(run, e, r) end
      if t == "rocket-silo" then run.silos = run.silos or {}; run.silos[#run.silos + 1] = { e = e, launches = 0, failed = 0 } end
    elseif t == "inserter" then
      run.inserters[#run.inserters + 1] = { e = e, held_all = true, moved = false, samples = 0 }
    elseif BELTS[t] then
      run.belts[#run.belts + 1] = { e = e }
    elseif LOADERS[t] then
      local c = e.loader_container
      if not (c and c.valid) then
        -- The chest the solver put at the loader's far end (either end: input loaders face the other way).
        local d = ({ [defines.direction.north] = { 0, 1 }, [defines.direction.east] = { 1, 0 }, [defines.direction.south] = { 0, 1 }, [defines.direction.west] = { 1, 0 } })[e.direction]
        local reach = (e.type == "loader") and 1.5 or 1
        for _, sign in pairs(d and { 1, -1 } or {}) do
          c = c or surface.find_entities_filtered { type = "infinity-container", position = { e.position.x + d[1] * reach * sign, e.position.y + d[2] * reach * sign } }[1]
        end
      end
      if c and c.type == "infinity-container" then
        if e.loader_type == "input" then
          c.infinity_container_filters = {}
          c.remove_unfiltered_items = false
          local s = { chest = c, loader = e, gate = e, inv = c.get_inventory(defines.inventory.chest), pos = bp_pos(run, e.position), items = {} }
          run.sinks[#run.sinks + 1] = s
        else
          local keep = {}
          for _, f in pairs(c.infinity_container_filters or {}) do
            keep[#keep + 1] = { name = str(f.name), quality = str(f.quality) or "normal", count = math.max(f.count or 50, 50) }
          end
          c.infinity_container_filters = {}
          c.remove_unfiltered_items = false
          run.sources[#run.sources + 1] = { chest = c, loader = e, inv = c.get_inventory(defines.inventory.chest), pos = bp_pos(run, e.position), keep = keep, items = {} }
        end
      end
    elseif t == "infinity-pipe" then
      local f = e.get_infinity_pipe_filter()
      local out_port = f and (f.mode == "remove" or f.mode == "at-most" or (f.mode == "exactly" and (f.percentage or 0) == 0))
      if out_port and run.params.real_voids and real_void(run, surface, force, e, f) then
        -- (params.real_voids: the port ends in the game's own void, see real_void.)
      elseif f and (run.params.dead_end or run.params.relief_gate or run.params.relief_built)
          and (f.mode == "remove" or f.mode == "at-most" or (f.mode == "exactly" and (f.percentage or 0) == 0)) then
        -- Under the relief rules every fluid port is a plain pipe end (no filter: it takes nothing) and its pipes
        -- are stock; relief_fluid_gates lets a craft's worth out for a maker it stops. A fluid overflow kept nine
        -- tenths full, or a planned surplus drained without limit, made every fluid look wanted: a lamp maker with
        -- methane and oxygen beside the lamps ran at 5,000 times its plan.
        -- (A plain pipe in the infinity pipe's place. An infinity pipe with no filter is no pipe end: it destroys
        -- what its pipes hold. Tried in the game 2026-11-16: 150 water put into two pipes and such an infinity pipe was
        -- gone three seconds later. Five batches of runs had every fluid port a hole that way.)
        -- (The pipe beside it gives the kind: Py's pipes do not join the plain "pipe".)
        local pos, kind = e.position, "pipe"
        for _, x in pairs(surface.find_entities_filtered { position = pos, radius = 1.2, type = { "pipe", "pipe-to-ground" }, force = force }) do
          if x.type == "pipe" then kind = x.name
          elseif kind == "pipe" and prototypes.entity[(x.name:gsub("%-to%-ground", ""))] then kind = (x.name:gsub("%-to%-ground", "")) end
        end
        e.destroy()
        local np = surface.create_entity { name = kind, position = pos, force = force }
        run.rgates = run.rgates or {}
        if np then run.rgates[#run.rgates + 1] = { e = np, filter = f, open = false }
        else warnings[#warnings + 1] = "a fluid port could not be turned into a pipe end" end
      elseif f and (f.mode == "remove" or ((f.mode == "exactly" or f.mode == "at-most") and (f.percentage or 0) == 0)) then
        e.set_infinity_pipe_filter(nil)
        run.drains[#run.drains + 1] = { e = e, fluid = f.name, pos = bp_pos(run, e.position), amount = 0 }
      elseif f and f.mode == "at-most" and run.params.fluid_gates then
        -- params.fluid_gates: the overflow keeps its pipes at most nine tenths full (see the gates in on_tick).
        run.fgates = run.fgates or {}
        local g = { e = e, filter = f, open = false }
        run.fgates[#run.fgates + 1] = g
        e.set_infinity_pipe_filter({ name = f.name, percentage = 0.9, mode = "at-most", temperature = f.temperature })
      elseif f and f.mode == "at-most" and run.params.overflow_keep then
        -- params.overflow_keep: how full a fluid overflow (an infinity pipe keeping its pipe at most so full) keeps
        -- its pipe, instead of the test copy's half. Users' boxes fill only as far as the pipe is full.
        f.percentage = run.params.overflow_keep
        e.set_infinity_pipe_filter(f)
      end
    end
  end

  -- Local sinks (blocks.local_sinks): an inserter taking a small by-product off the end of its belt inside the box,
  -- into a chest beside it (an infinity chest in the test copy). It counts what arrives as a loader's sink does, and
  -- closes as an overflow's loader would (the inserter is its gate). It is no machine's inserter: left out of the
  -- inserter reports and the belt networks' feeds.
  do
    local function find(p, pred)
      for _, x in pairs(surface.find_entities_filtered { area = { { p.x - 0.05, p.y - 0.05 }, { p.x + 0.05, p.y + 0.05 } }, force = force }) do
        if pred(x) then return x end
      end
    end
    local keep = {}
    for _, i in pairs(run.inserters) do
      local e = i.e
      local c = e.valid and find(e.drop_position, function(x) return x.type == "infinity-container" end)
      if c then
        c.infinity_container_filters = {}
        c.remove_unfiltered_items = false
        local b = find(e.pickup_position, function(x) return BELTS[x.type] end)
        run.sinks[#run.sinks + 1] = { chest = c, gate = e, belt = b, inv = c.get_inventory(defines.inventory.chest),
          pos = bp_pos(run, e.position), items = {}, ["local"] = true }
      else
        keep[#keep + 1] = i
      end
    end
    run.inserters = keep
  end

  -- An overflow port's sink (params.overflow_at): closed until its belt backs up. A mixed belt's (params.mixed_at)
  -- always takes: it carries only leftovers, whatever items on it are overflows elsewhere (Py science 1's leftovers
  -- belt, with stone on it, stayed shut and stopped the lime that the moss farm's CO2 came with). Each port marks the one
  -- sink nearest it: ports a tile apart have sinks a tile apart (Py logistic science's science sink, beside two
  -- overflows', was taken for one and stayed shut: 33 packs made, none out).
  local function nearest_sink(at)
    local best, bd = nil, 3.5 + 1e-6
    for _, s in pairs(run.sinks) do
      local d = math.abs(s.pos.x - at[1]) + math.abs(s.pos.y - at[2])
      if d < bd then best, bd = s, d end
    end
    return best
  end
  for _, at in pairs(run.params.mixed_at or {}) do local s = nearest_sink(at); if s then s.mixed = true end end
  -- (A target's port never becomes an overflow port: one stray overflow item on its last belt made it one for good,
  -- its gate shut but on surplus, and the packs stood in their maker (py1_x1, 2026-11-29; the flow simulator's spec
  -- of the check found it).)
  for _, at in pairs(run.params.target_at or {}) do local s = nearest_sink(at); if s then s.target = true end end
  for _, at in pairs(run.params.overflow_at or {}) do
    local s = nearest_sink(at)
    if s and not s.mixed then s.overflow = true; s.gate.disabled_by_script = true end
  end
  -- Under the relief rules every port but a target's is a relief port: a leftovers belt and a by-product's planned
  -- surplus too. Left open, whatever went onto them looked wanted for good (a nexelit ore crusher with its tailings
  -- dust on a leftovers belt: 14,700 crafts in four hours, 2,100 times its plan).
  run.relief_mode = (run.params.relief_gate or run.params.relief_built or run.params.dead_end) and true or false
  if run.relief_mode then
    local keep = {}
    for _, at in pairs(run.params.target_at or {}) do local s = nearest_sink(at); if s then keep[s] = true end end
    for _, s in pairs(run.sinks) do
      if not keep[s] then s.overflow = true; s.mixed = nil; s.gate.disabled_by_script = true end
    end
  end

  -- Belt networks (belts joined through their neighbours, undergrounds and splitters): which ones each machine's
  -- inserters take from (run.feeds, for the governor) and drop onto (run.drops, for overflow sinks).
  do
    local parent = {}
    local function find(x) while parent[x] ~= x do parent[x] = parent[parent[x]]; x = parent[x] end return x end
    for _, b in pairs(run.belts) do if b.e.valid then parent[b.e.unit_number] = b.e.unit_number end end
    local function union(a, c) if parent[a] and parent[c] then local ra, rc = find(a), find(c); if ra ~= rc then parent[ra] = rc end end end
    for _, b in pairs(run.belts) do
      local e = b.e
      if e.valid then
        for _, o in pairs((e.belt_neighbours or {}).outputs or {}) do union(e.unit_number, o.unit_number) end
        if e.type == "underground-belt" and e.underground_belt_neighbour then union(e.unit_number, e.underground_belt_neighbour.unit_number) end
      end
    end
    -- Robot links (params.bots, blocks.bot_links): the belt into a provider chest and the belts out of requester chests
    -- of the same item are one network, as robots carry between them (pull then reaches the makers behind a provider).
    if run.params.bots then
      local function chest_at(b)
        local p = { b.x + 0.5 + run.dx, b.y + 0.5 + run.dy }
        return surface.find_entities_filtered { position = p, type = "logistic-container", force = force }[1]
      end
      local function belt_at(p)
        for _, x in pairs(surface.find_entities_filtered { area = { { p.x - 0.05, p.y - 0.05 }, { p.x + 0.05, p.y + 0.05 } }, force = force }) do
          if BELTS[x.type] then return x end
        end
      end
      local function inside(c, p) return math.abs(p.x - c.position.x) < 0.5 and math.abs(p.y - c.position.y) < 0.5 end
      local first = {}
      local function join(item, belt)
        if not (belt and parent[belt.unit_number]) then return end
        if first[item] then union(first[item], belt.unit_number) else first[item] = belt.unit_number end
      end
      -- params.provider_slots: each provider chest holds at most that many stacks (its inventory bar). Robots carry
      -- only what requesters ask for; the rest of what the makers send piled up in the providers (Py production
      -- science: 186,043 items in 444 providers while 335 of 444 requesters stood empty and their makers' other users
      -- went short).
      if run.params.provider_slots then
        for _, b in pairs(run.params.bots.providers or {}) do
          local c = chest_at(b)
          if c then pcall(function()
            local inv = c.get_inventory(defines.inventory.chest)
            if inv and inv.supports_bar() then inv.set_bar(run.params.provider_slots + 1) end
          end) end
        end
      end
      for _, b in pairs(run.params.bots.providers or {}) do
        local c = chest_at(b)
        if c then for _, i in pairs(run.inserters) do if i.e.valid and inside(c, i.e.drop_position) then join(b.item, belt_at(i.e.pickup_position)) end end end
      end
      run.req_list = {}
      for _, b in pairs(run.params.bots.requesters or {}) do
        local c = chest_at(b)
        if c then for _, i in pairs(run.inserters) do if i.e.valid and inside(c, i.e.pickup_position) then
          local belt = belt_at(i.e.drop_position)
          join(b.item, belt)
          if belt then run.req_list[#run.req_list + 1] = { chest = c, item = b.item, belt = belt } end
        end end end
      end
    end
    run.feeds, run.drops, run.net_of = {}, {}, {}
    for u in pairs(parent) do run.net_of[u] = find(u) end
    -- What is at an inserter's pickup or drop position (its pickup_target and drop_target are not set yet right after
    -- the build: every machine came out on no network).
    local function at(p)
      for _, x in pairs(surface.find_entities_filtered { area = { { p.x - 0.05, p.y - 0.05 }, { p.x + 0.05, p.y + 0.05 } }, force = force }) do
        if BELTS[x.type] or CRAFTERS[x.type] then return x end
      end
    end
    for _, i in pairs(run.inserters) do
      local d = i.e.valid and (i.e.drop_target or at(i.e.drop_position))
      local pk = i.e.valid and (i.e.pickup_target or at(i.e.pickup_position))
      if d and pk and parent[pk.unit_number] then
        local f = run.feeds[d.unit_number] or {}
        f[find(pk.unit_number)] = true
        run.feeds[d.unit_number] = f
      end
      if d and pk and parent[d.unit_number] then
        local f = run.drops[pk.unit_number] or {}
        f[find(d.unit_number)] = true
        run.drops[pk.unit_number] = f
      end
      -- Each machine's inserters onto belts, with the network they drop onto (params.belt_pull).
      if d and pk and parent[d.unit_number] and CRAFTERS[pk.type] then
        run.outs = run.outs or {}
        run.outs[#run.outs + 1] = { e = i.e, m = pk, net = find(d.unit_number) }
      end
      if d and pk and CRAFTERS[d.type] and parent[pk.unit_number] then
        run.pick_belts = run.pick_belts or {}; run.pick_belts[pk.unit_number] = true
        run.ins_net = run.ins_net or {}; run.ins_net[i.e.unit_number] = find(pk.unit_number)
      end
      -- The inserters bringing things into each machine (for --flow's quotas).
      if d and CRAFTERS[d.type] then
        run.into = run.into or {}
        local l = run.into[d.unit_number] or {}
        l[#l + 1] = i.e
        run.into[d.unit_number] = l
      end
      -- Machine to machine (direct insertion): which machines each one hands its products to.
      if d and pk and CRAFTERS[d.type] and CRAFTERS[pk.type] then
        run.hands = run.hands or {}
        local f = run.hands[pk.unit_number] or {}
        f[d.unit_number] = true
        run.hands[pk.unit_number] = f
      end
    end
  end

  -- --flow's belt gates: on each overflow sink's belt, the belt just past the last one an inserter takes from (walking
  -- up from the sink). Closed while a machine on that network waits for an overflow item, or while no machine dropping
  -- onto it stands full: items queue in front of the users instead of passing them to the far end (Py science 2: 549 raw fiber stood at the overflow, 300 tiles past a
  -- cellulose machine waiting for it).
  if run.params.flow and run.pick_belts then
    run.gates = {}
    for _, sk in pairs(run.sinks) do
      local b = sk.overflow and sk.gate.valid and sink_belt(sk)
      if b then
        local seen, queue, head, gate, toward = { [b.unit_number] = true }, { { b, nil } }, 1, nil, {}
        while head <= #queue and head < 3000 do
          local cur, child = queue[head][1], queue[head][2]
          head = head + 1
          -- (Or a splitter: its other side may lead to users, which a gate before it would cut off: chemical science's
          -- borax, 1,237 of it queued in front of a splitter whose other side fed ten machines waiting for it.)
          if run.pick_belts[cur.unit_number] or (cur.type == "splitter" and child) then gate = child; break end
          local ups = (cur.belt_neighbours or {}).inputs or {}
          if cur.type == "underground-belt" and cur.belt_to_ground_type == "output" and cur.underground_belt_neighbour then ups = { cur.underground_belt_neighbour } end
          for _, u in pairs(ups) do
            if u.valid and not seen[u.unit_number] then seen[u.unit_number] = true; toward[u.unit_number] = cur; queue[#queue + 1] = { u, cur } end
          end
        end
        -- (An underground or splitter just past it: the first plain belt on toward the sink, a few tiles of queue more.)
        while gate and gate.type ~= "transport-belt" do gate = toward[gate.unit_number] end
        if gate and gate.type == "transport-belt" then run.gates[#run.gates + 1] = { e = gate, net = run.net_of[gate.unit_number] } end
      end
    end
    -- A belt cannot be stopped by script (disabled_by_script does nothing to it: Py science 2's barrels and chemical
    -- science's chromite sand went on past "closed" gates), but one on a circuit network stops by its enable condition.
    -- Every gate hangs on one empty network (a constant combinator beside the factory, wired by script): "signal-A > 0"
    -- never holds there, so a gate with its enable condition on stands, one with it off runs.
    if #run.gates > 0 then
      local at = surface.find_non_colliding_position("constant-combinator", run.gates[1].e.position, 50, 1)
      local anchor = at and surface.create_entity { name = "constant-combinator", position = at, force = force }
      local ac = anchor and anchor.get_wire_connector(defines.wire_connector_id.circuit_red, true)
      for _, g in pairs(run.gates) do
        g.wired = ac ~= nil and pcall(function()
          g.e.get_wire_connector(defines.wire_connector_id.circuit_red, true).connect_to(ac, false)
          local cb = g.e.get_or_create_control_behavior()
          cb.circuit_condition = { first_signal = { type = "virtual", name = "signal-A" }, comparator = ">", constant = 0 }
          cb.circuit_enable_disable = false
        end)
        if not g.wired then warnings[#warnings + 1] = "a belt gate could not be wired to a circuit network" end
      end
    end
  end

  -- What each machine drops onto each belt network: its filtered inserters' items, or everything it makes ("*").
  run.onto = {}
  for _, o in pairs(run.outs or {}) do
    if o.e.valid and o.m.valid then
      local t = run.onto[o.m.unit_number] or {}; run.onto[o.m.unit_number] = t
      local items = t[o.net] or {}; t[o.net] = items
      local filtered = false
      pcall(function()
        if o.e.use_filters then for k = 1, o.e.filter_slot_count do
          local f = o.e.get_filter(k)
          if f then filtered = true; items[type(f) == "table" and f.name or f] = true end
        end end
      end)
      if not filtered then items["*"] = true end
    end
  end

  -- params.belt_hold (K crafts' worth): no maker piles a product onto one belt while another goes short, from real
  -- parts. A machine with two inserters onto two belts shares out what it makes by turns, whatever the plan gave each
  -- belt (Py logistic science's rubber: 95% planned for the lab instruments, half delivered, 742 lying on the stopper's
  -- belt). Each inserter from a machine onto a belt gets a green wire to the belt tile it drops on, set to read the
  -- whole belt (hold), and works only while that belt holds less than K crafts' worth of the item: its enable
  -- condition for a machine with one item product; with several, a decider per product ("P on the belt < limit" sends
  -- P) setting the inserter's filter, so it carries what its belt lacks. No script acts after the build.
  if run.params.belt_hold and run.outs then
    local W = defines.wire_connector_id
    local K = run.params.belt_hold
    local bh = { inserters = 0, direct = 0, deciders = 0, no_belt = 0, no_room = 0, taken = 0, errors = {} }
    run.bh = bh
    run.bh_list = {}
    local hold_mode = defines.control_behavior.transport_belt.content_read_mode.entire_belt_hold
    local planned_of = {}
    for _, mm in pairs(run.machines) do if mm.e.valid then planned_of[mm.e.unit_number] = mm.plan_recipe end end
    for _, o in pairs(run.outs) do
      local e, m = o.e, o.m
      local r = e.valid and m.valid and (m.get_recipe() or (planned_of[m.unit_number] and prototypes.recipe[planned_of[m.unit_number]]))
      if r then
        local ok, err = pcall(function()
          bh.inserters = bh.inserters + 1
          -- The belt tile it drops on; where that is an underground belt or a splitter (no circuit connection), nothing.
          local belt
          for _, x in pairs(surface.find_entities_filtered { area = { { e.drop_position.x - 0.05, e.drop_position.y - 0.05 }, { e.drop_position.x + 0.05, e.drop_position.y + 0.05 } }, type = "transport-belt", force = force }) do belt = x end
          if not belt then bh.no_belt = bh.no_belt + 1; return end
          local icb = e.get_or_create_control_behavior()
          if icb.circuit_enable_disable or icb.circuit_set_filters then bh.taken = bh.taken + 1; return end
          -- Its items: its filters where it has them, else every item the recipe gives.
          local allowed, any = {}, false
          if e.use_filters then for k = 1, e.filter_slot_count do
            local f = e.get_filter(k)
            if f then any = true; allowed[type(f) == "table" and f.name or f] = true end
          end end
          local prods = {}
          for _, p in pairs(r.products) do
            if p.type == "item" and (not any or allowed[p.name]) then
              local amount = (p.amount or ((p.amount_min or 0) + (p.amount_max or 0)) / 2) * prob_of(p)
              prods[#prods + 1] = { name = p.name, limit = math.max(2, math.ceil(K * amount)) }
            end
          end
          if #prods == 0 then return end
          local bcb = belt.get_or_create_control_behavior()
          bcb.read_contents = true
          bcb.read_contents_mode = hold_mode
          if #prods == 1 then
            e.get_wire_connector(W.circuit_green, true).connect_to(belt.get_wire_connector(W.circuit_green, true), false)
            icb.circuit_enable_disable = true
            icb.circuit_condition = { first_signal = { type = "item", name = prods[1].name }, comparator = "<", constant = prods[1].limit }
            bh.direct = bh.direct + 1
            run.bh_list[#run.bh_list + 1] = { e = e, belt = belt, prods = prods }
            return
          end
          local made = {}
          for _, p in pairs(prods) do
            local d
            for ring = 1, 6 do
              if d then break end
              for dx = -ring, ring do for dy = -ring, ring do
                if not d and (math.abs(dx) == ring or math.abs(dy) == ring) then
                  for _, dir in pairs({ defines.direction.north, defines.direction.east }) do
                    local pos = { e.position.x + dx + (dir == defines.direction.east and 0.5 or 0), e.position.y + dy + (dir == defines.direction.north and 0.5 or 0) }
                    if not d and surface.can_place_entity { name = "decider-combinator", position = pos, direction = dir, force = force } then
                      local c = surface.create_entity { name = "decider-combinator", position = pos, direction = dir, force = force }
                      if c then
                        local inp, outp = c.get_wire_connector(W.combinator_input_green, true), c.get_wire_connector(W.combinator_output_red, true)
                        if c.is_connected_to_electric_network() and inp.can_wire_reach(belt.get_wire_connector(W.circuit_green, true)) and outp.can_wire_reach(e.get_wire_connector(W.circuit_red, true)) then
                          inp.connect_to(belt.get_wire_connector(W.circuit_green, true), false)
                          outp.connect_to(e.get_wire_connector(W.circuit_red, true), false)
                          local sig = { type = "item", name = p.name }
                          c.get_or_create_control_behavior().parameters = { conditions = { { first_signal = sig, comparator = "<", constant = p.limit } },
                            outputs = { { signal = sig, copy_count_from_input = false, constant = 1 } } }
                          d = c
                        else c.destroy() end
                      end
                    end
                  end
                end
              end end
            end
            if d then made[#made + 1] = d end
          end
          if #made < #prods then
            for _, c in pairs(made) do c.destroy() end
            bh.no_room = bh.no_room + 1
            return
          end
          e.use_filters = true
          pcall(function() e.inserter_filter_mode = "whitelist" end)
          icb.circuit_set_filters = true
          bh.deciders = bh.deciders + #made
          run.bh_list[#run.bh_list + 1] = { e = e, belt = belt, prods = prods }
        end)
        if not ok then bh.errors[tostring(err)] = (bh.errors[tostring(err)] or 0) + 1 end
      end
    end
  end

  -- params.relief_built: params.relief_gate (with params.relief_demand: and its demand) from real parts, so the rule
  -- runs on the game alone. Every pole gets a red and a green wire along its copper ones: two networks over the factory.
  --  * Demand (green), with params.relief_demand: at each machine, for each ingredient, a decider combinator on a red
  --    wire from the machine (which puts its contents on it) sends a signal of its own for that item and each belt
  --    network the machine takes from (for a fluid: each pipe network of its box; for a hand-over: its maker) while the
  --    machine holds less than a craft's worth.
  --  * Relief (red): each port but a target's has its last belt wired to the nearest pole and enabled only while the
  --    port's own signal is on the red network. For each maker dropping onto that belt network a product it could be
  --    stopped by, a decider near the machine (red in from the machine, green in from the poles, red out to the poles)
  --    sends the port's signal while
  --      (P at its limit AND Q under its limit AND Q's demand on) OR ...
  --    for the products P it drops there and its other used products Q, each with the demand signals it can serve.
  --    Without params.relief_demand the demand term is left out.
  --  * A fluid port has such deciders too; the test copy's port is an infinity pipe, so the script stands in for the
  --    pump: it reads the port's signal off the poles and lets a little out while it is on (relief_fluid_gates).
  -- Limits as in relief_scan.
  if run.params.relief_built or run.params.pull_built or run.params.circuit then
    local W = defines.wire_connector_id
    local rb = { poles = 0, pole_wires = 0, ports = 0, gates_wired = 0, gates_unwired = 0, deciders = 0, demand_deciders = 0, no_room = 0, dead_ends = 0,
      fluid_ports = 0, fluid_deciders = 0, signals = {}, errors = {} }
    run.rb = rb
    local with_demand = (run.params.relief_demand or run.params.pull_built) and true or false
    local function fail(what, err) rb.errors[what .. ": " .. tostring(err)] = (rb.errors[what .. ": " .. tostring(err)] or 0) + 1 end
    local poles = surface.find_entities_filtered { type = "electric-pole", force = force }
    for _, p in pairs(poles) do
      rb.poles = rb.poles + 1
      local ok, err = pcall(function()
        local c = p.get_wire_connector(W.pole_copper, false)
        for _, conn in pairs(c and c.connections or {}) do
          local q = conn.target.owner
          if q.valid and q.type == "electric-pole" and q.unit_number > p.unit_number then
            if p.get_wire_connector(W.circuit_red, true).connect_to(q.get_wire_connector(W.circuit_red, true), false) then rb.pole_wires = rb.pole_wires + 1 end
            p.get_wire_connector(W.circuit_green, true).connect_to(q.get_wire_connector(W.circuit_green, true), false)
          end
        end
      end)
      if not ok then fail("pole", err) end
    end
    run.rb_anchor = poles[1]
    -- The pole nearest [e] that its [connector] reaches, on the pole wire of colour [color]; wired when [wire].
    local function to_pole(e, connector, color, wire)
      local c = e.get_wire_connector(connector, true)
      local best, bd
      for _, p in pairs(surface.find_entities_filtered { type = "electric-pole", force = force, position = e.position, radius = 24 }) do
        local pc = p.get_wire_connector(color, true)
        if p ~= e and not (rb.loose or {})[p.unit_number] and c.can_wire_reach(pc) then
          local d = (p.position.x - e.position.x) ^ 2 + (p.position.y - e.position.y) ^ 2
          if not bd or d < bd then best, bd = pc, d end
        end
      end
      if best and wire ~= false then return c.connect_to(best, false) end
      return best ~= nil
    end
    -- A port's belt at the factory's edge is often out of a pole's reach (a belt's wire spans 9 tiles): medium poles
    -- are set toward the nearest pole until one reaches (a planner would place them with the port).
    local function wire_to_network(e, connector, colour)
      colour = colour or W.circuit_red
      if to_pole(e, connector, colour) then return true end
      local target, td
      for _, p in pairs(poles) do
        if p.valid then
          local d = (p.position.x - e.position.x) ^ 2 + (p.position.y - e.position.y) ^ 2
          if not td or d < td then target, td = p, d end
        end
      end
      if not target then return false end
      rb.loose = rb.loose or {}
      local prev, prev_conn, px, py, chain = e, connector, e.position.x, e.position.y, {}
      for _ = 1, 6 do
        local dx, dy = target.position.x - px, target.position.y - py
        local len = math.sqrt(dx * dx + dy * dy)
        local hop = math.min(7, len)
        local at = surface.find_non_colliding_position("medium-electric-pole", { px + dx / len * hop, py + dy / len * hop }, 2.5, 0.5)
        local np = at and surface.create_entity { name = "medium-electric-pole", position = at, force = force }
        if not np then break end
        rb.helper_poles = (rb.helper_poles or 0) + 1
        chain[#chain + 1] = np
        rb.loose[np.unit_number] = true
        if not prev.get_wire_connector(prev_conn, true).connect_to(np.get_wire_connector(colour, true), false) then break end
        if to_pole(np, colour, colour) then
          for _, q in pairs(chain) do rb.loose[q.unit_number] = nil end
          return true
        end
        prev, prev_conn, px, py = np, colour, np.position.x, np.position.y
      end
      return false
    end
    local names = {}
    for n, it in pairs(prototypes.item) do if not it.hidden then names[#names + 1] = n end end
    table.sort(names)
    -- (params.circuit needs more signals than there are items: then fluids, virtual signals and recipes.)
    local pool = {}
    for _, n in pairs(names) do pool[#pool + 1] = { type = "item", name = n } end
    if run.params.circuit then
      local more = {}
      for n, f in pairs(prototypes.fluid) do if not f.hidden then more[#more + 1] = { type = "fluid", name = n } end end
      for n, v in pairs(prototypes.virtual_signal) do if not v.special and not v.hidden then more[#more + 1] = { type = "virtual", name = n } end end
      for n, rp in pairs(prototypes.recipe) do if not rp.hidden then more[#more + 1] = { type = "recipe", name = n } end end
      table.sort(more, function(a, b) return a.type .. a.name < b.type .. b.name end)
      for _, x in pairs(more) do pool[#pool + 1] = x end
    end
    local next_name = 0
    local function new_signal() next_name = next_name + 1; return pool[next_name] end
    local used_by = {}
    for _, o in pairs(run.machines) do
      local ro = o.e.valid and (o.e.get_recipe() or (o.plan_recipe and prototypes.recipe[o.plan_recipe]))
      if ro then for _, ing in pairs(ro.ingredients) do
        used_by[ing.name] = used_by[ing.name] or {}
        used_by[ing.name][o.e.unit_number] = true
      end end
    end
    local onto = run.onto
    -- A decider beside machine [m]: red in from the machine; with [green_in] green in from the poles; its output on
    -- the poles' wire of colour [out_color]. Tried ring by ring around the machine, both ways round.
    local function place_decider(m, green_in, out_color, to_machine)
      local bb = m.bounding_box
      local out_conn = out_color == W.circuit_green and W.combinator_output_green or W.combinator_output_red
      for ring = 1, 10 do
        local x0, y0, x1, y1 = math.floor(bb.left_top.x) - ring, math.floor(bb.left_top.y) - ring, math.ceil(bb.right_bottom.x) + ring - 1, math.ceil(bb.right_bottom.y) + ring - 1
        for x = x0, x1 do for y = y0, y1 do
          if x == x0 or x == x1 or y == y0 or y == y1 then
            for _, dir in pairs({ defines.direction.north, defines.direction.east }) do
              local pos = dir == defines.direction.north and { x + 0.5, y + 1 } or { x + 1, y + 0.5 }
              if surface.can_place_entity { name = "decider-combinator", position = pos, direction = dir, force = force } then
                local d = surface.create_entity { name = "decider-combinator", position = pos, direction = dir, force = force }
                if d then
                  local inp = d.get_wire_connector(W.combinator_input_red, true)
                  -- (And only where a pole powers it: a combinator without power sends nothing. The first run with pull
                  -- built this way stood still for that: 129 of 1,247 deciders had no power.)
                  if d.is_connected_to_electric_network() and inp.can_wire_reach(m.get_wire_connector(W.circuit_red, true)) and (to_machine or to_pole(d, out_conn, out_color, false))
                      and (not green_in or to_pole(d, W.combinator_input_green, W.circuit_green, false)) then
                    inp.connect_to(m.get_wire_connector(W.circuit_red, true), false)
                    -- (to_machine: the output on the machine's own red wire, where its enable condition reads it.)
                    if to_machine then d.get_wire_connector(W.combinator_output_red, true).connect_to(m.get_wire_connector(W.circuit_red, true), false)
                    else to_pole(d, out_conn, out_color) end
                    if green_in then to_pole(d, W.combinator_input_green, W.circuit_green) end
                    local cbm = m.get_or_create_control_behavior()
                    cbm.circuit_read_contents = true
                    -- (With demand: the craft in hand counts as held, so a machine at work is not short of what it
                    -- is using up. Counted as short all through each craft, users kept their makers on for good:
                    -- the chlorine cells at 6.5 times their plan in the first run with pull built.)
                    pcall(function() cbm.include_in_crafting = with_demand end)
                    return d
                  end
                  d.destroy()
                end
              end
            end
          end
        end end
      end
    end
    local RED, GREEN = { red = true, green = false }, { red = false, green = true }
    -- Demand: a signal for each (item, belt network), (fluid, pipe network) and (item, maker handing it over).
    local dsig = {}
    local function demand_signal(key) if not dsig[key] then dsig[key] = new_signal() end return dsig[key] end
    if with_demand then
      local hands_to = {}
      for maker, users in pairs(run.hands or {}) do for u in pairs(users) do hands_to[u] = hands_to[u] or {}; hands_to[u][maker] = true end end
      for _, m in pairs(run.machines) do
        local e = m.e
        local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
        if r then
          for _, ing in pairs(r.ingredients) do
            local ok, err = pcall(function()
              local keys = {}
              if ing.type == "fluid" then
                for i = 1, (e.fluids_count or 0) do
                  local flt = e.get_fluid_filter(i)
                  local proto = e.get_fluid_box_prototype(i)
                  if proto and proto.index == nil and proto[1] then proto = proto[1] end
                  if flt and flt.name == ing.name and proto and proto.production_type ~= "output" then
                    for _, seg in pairs(box_segments(e, i)) do keys["f:" .. ing.name .. ":" .. seg] = true end
                  end
                end
              else
                for net in pairs(run.feeds[e.unit_number] or {}) do keys["i:" .. ing.name .. ":" .. net] = true end
                for maker in pairs(hands_to[e.unit_number] or {}) do keys["h:" .. ing.name .. ":" .. maker] = true end
              end
              if not next(keys) then return end
              local d = place_decider(e, false, W.circuit_green)
              if not d then rb.no_room = rb.no_room + 1; return end
              local outs = {}
              for key in pairs(keys) do outs[#outs + 1] = { signal = demand_signal(key), copy_count_from_input = false, constant = 1 } end
              d.get_or_create_control_behavior().parameters = {
                conditions = { { first_signal = { type = ing.type == "fluid" and "fluid" or "item", name = ing.name }, comparator = "<", constant = math.max(1, math.ceil(ing.amount)), first_signal_networks = RED } },
                outputs = outs }
              rb.demand_deciders = rb.demand_deciders + 1
            end)
            if not ok then fail("demand", err) end
          end
        end
      end
    end
    -- One machine's products as a decider sees them: each with its signal, its limit, and the demand signals the
    -- machine can serve (items: per belt network it drops the item onto, and its hand-overs; fluids: per pipe network).
    -- (heated: for pull, a fluid product at a temperature of its own counts even where the fluid is also an
    -- ingredient. Py logistic science's outlet gas goes round reheat (to 1000), warmer stone brick (500) and warm stone
    -- brick (250); as "its own catalyst" the reheater's gas was no product, its decider listened only for molten salt,
    -- and the ring, the hot air, the glass, the lamps for the fish breeders and the meat for the packs all stood.)
    local function products_of(m, r, heated)
      local e = m.e
      local own = {}
      for _, ing in pairs(r.ingredients) do own[ing.name] = true end
      local function used(name) for u in pairs(used_by[name] or {}) do if u ~= e.unit_number then return true end end return false end
      local list = {}
      for _, p in pairs(r.products) do
        if not own[p.name] or (heated and p.type == "fluid" and p.temperature ~= nil) then
          local amount = p.amount or ((p.amount_min or 0) + (p.amount_max or 0)) / 2
          local c
          if p.type == "item" then
            local stack = prototypes.item[p.name] and prototypes.item[p.name].stack_size or 100
            c = { name = p.name, signal = { type = "item", name = p.name },
              limit = math.max(1, math.min(math.ceil(relief_limit(e, r) * amount * prob_of(p)), stack - math.ceil(amount) + 1)), demand = {} }
            for net, its in pairs(onto[e.unit_number] or {}) do
              if (its[p.name] or its["*"]) and dsig["i:" .. p.name .. ":" .. net] then c.demand[#c.demand + 1] = dsig["i:" .. p.name .. ":" .. net] end
            end
            if dsig["h:" .. p.name .. ":" .. e.unit_number] then c.demand[#c.demand + 1] = dsig["h:" .. p.name .. ":" .. e.unit_number] end
          else
            for i = 1, (e.fluids_count or 0) do
              local proto = e.get_fluid_box_prototype(i)
              if proto and proto.index == nil and proto[1] then proto = proto[1] end
              local flt = e.get_fluid_filter(i)
              if proto and proto.production_type == "output" and flt and flt.name == p.name then
                c = c or { name = p.name, fluid = true, signal = { type = "fluid", name = p.name }, limit = math.max(1, math.floor(e.get_fluid_capacity(i) - amount) + 1), demand = {}, segs = {}, amount = amount }
                for _, seg in pairs(box_segments(e, i)) do
                  c.segs[seg] = true
                  if dsig["f:" .. p.name .. ":" .. seg] then c.demand[#c.demand + 1] = dsig["f:" .. p.name .. ":" .. seg] end
                end
              end
            end
            -- (An output box with no filter takes the fluid when no box is filtered to it: Py's barrel machine
            -- emptying milk barrels has an unfiltered output, the milk was missing from its cell's products, its users'
            -- waits reached no maker ("a wiring gap"), and py2's casein and alien sample 02 fell to half their plan.)
            if not c then
              for i = 1, (e.fluids_count or 0) do
                local proto = e.get_fluid_box_prototype(i)
                if proto and proto.index == nil and proto[1] then proto = proto[1] end
                if proto and proto.production_type == "output" and not e.get_fluid_filter(i) and not c then
                  c = { name = p.name, fluid = true, signal = { type = "fluid", name = p.name }, limit = math.max(1, math.floor(e.get_fluid_capacity(i) - amount) + 1), demand = {}, segs = {}, amount = amount }
                  for _, seg in pairs(box_segments(e, i)) do
                    c.segs[seg] = true
                    if dsig["f:" .. p.name .. ":" .. seg] then c.demand[#c.demand + 1] = dsig["f:" .. p.name .. ":" .. seg] end
                  end
                end
              end
            end
          end
          -- (params.relief_main: only what the machine was planned for counts as wanted.)
          local purpose = run.params.relief_main and (run.params.purpose or {})[r.name]
          if c then c.used = used(p.name) and (not purpose or purpose[p.name] == true); c.any_used = used(p.name); list[#list + 1] = c end
        end
      end
      return list
    end
    -- The conditions under which products [P] of a machine are let out: each stopped by it and another used product
    -- still leaving (and, with demand, asked for).
    local function conditions(P, all)
      local conds, any_used = {}, false
      for _, q in pairs(all) do if q.any_used then any_used = true end end
      for _, p in pairs(P) do
        if not any_used then
          -- (A machine none of whose products is used runs to take something away: whatever stops it leaves.)
          conds[#conds + 1] = { first_signal = p.signal, comparator = ">=", constant = p.limit, first_signal_networks = RED, compare_type = "or" }
        else
          for _, q in pairs(all) do
            if q.used and q.name ~= p.name then
              if not with_demand then
                conds[#conds + 1] = { first_signal = p.signal, comparator = ">=", constant = p.limit, first_signal_networks = RED, compare_type = "or" }
                conds[#conds + 1] = { first_signal = q.signal, comparator = "<", constant = q.limit, first_signal_networks = RED, compare_type = "and" }
              else
                for _, dsg in pairs(q.demand) do
                  conds[#conds + 1] = { first_signal = p.signal, comparator = ">=", constant = p.limit, first_signal_networks = RED, compare_type = "or" }
                  conds[#conds + 1] = { first_signal = q.signal, comparator = "<", constant = q.limit, first_signal_networks = RED, compare_type = "and" }
                  conds[#conds + 1] = { first_signal = dsg, comparator = ">", constant = 0, first_signal_networks = GREEN, compare_type = "and" }
                end
              end
            end
          end
        end
      end
      return conds
    end
    for _, sk in pairs(run.params.relief_built and run.sinks or {}) do
      local b = sk.overflow and not sk.mixed and sk.gate.valid and sink_belt(sk)
      local net = b and b.valid and run.net_of[b.unit_number]
      if net then
        rb.ports = rb.ports + 1
        local sig = new_signal()
        local deciders = 0
        for _, m in pairs(run.machines) do
          local items = m.e.valid and (onto[m.e.unit_number] or {})[net]
          local r = items and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
          if r then
            local ok, err = pcall(function()
              local all = products_of(m, r)
              local P = {}
              for _, c in pairs(all) do if not c.fluid and (items[c.name] or items["*"]) then P[#P + 1] = c end end
              local conds = conditions(P, all)
              if #conds == 0 then return end
              local d = place_decider(m.e, with_demand, W.circuit_red)
              if not d then rb.no_room = rb.no_room + 1; return end
              d.get_or_create_control_behavior().parameters = { conditions = conds, outputs = { { signal = sig, copy_count_from_input = false, constant = 1 } } }
              rb.deciders = rb.deciders + 1
              deciders = deciders + 1
            end)
            if not ok then fail("decider", err) end
          end
        end
        if deciders == 0 then
          -- (No maker here can be stopped by this belt and wanted for something else: the port never opens.)
          rb.dead_ends = rb.dead_ends + 1
          sk.dead_end = true
        elseif b.type == "transport-belt" and pcall(function()
              assert(wire_to_network(b, W.circuit_red))
              local cb = b.get_or_create_control_behavior()
              cb.circuit_condition = { first_signal = sig, comparator = ">", constant = 0 }
              cb.circuit_enable_disable = true
            end) then
          rb.gates_wired = rb.gates_wired + 1
          sk.wired = true
          rb.signals[#rb.signals + 1] = { x = sk.pos.x, y = sk.pos.y, signal = sig.name, deciders = deciders }
        else
          rb.gates_unwired = rb.gates_unwired + 1
          sk.dead_end = true
        end
      end
    end
    -- Fluid ports: a signal each, sent by a decider at every maker with an output box of that fluid on its pipes.
    for _, g in pairs(run.params.relief_built and run.rgates or {}) do
      local ok, err = pcall(function()
        local seg = g.e.get_fluid_segment_id(1)
        if not seg then g.no_segment = true; return end
        rb.fluid_ports = rb.fluid_ports + 1
        local sig = new_signal()
        g.signal, g.pulse = sig, 0
        for _, m in pairs(run.machines) do
          local r = m.e.valid and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
          if r then
            local all = products_of(m, r)
            local P = {}
            for _, c in pairs(all) do if c.fluid and c.name == g.filter.name and c.segs[seg] then P[#P + 1] = c; g.pulse = math.max(g.pulse, 2 * c.amount) end end
            if #P > 0 then
              local conds = conditions(P, all)
              if #conds > 0 then
                local d = place_decider(m.e, with_demand, W.circuit_red)
                if d then
                  d.get_or_create_control_behavior().parameters = { conditions = conds, outputs = { { signal = sig, copy_count_from_input = false, constant = 1 } } }
                  rb.fluid_deciders = rb.fluid_deciders + 1
                  g.deciders = (g.deciders or 0) + 1
                else rb.no_room = rb.no_room + 1 end
              end
            end
          end
        end
      end)
      if not ok then fail("fluid port", err) end
    end
    -- params.pull_built: pull from real parts. Each machine works only while its own signal is on its wire: a decider
    -- beside it, green in from the demand wire over the poles, sends that signal onto the machine's red wire while
    -- any demand signal the machine can serve is on (a user on a belt it drops the item onto, a machine it hands to,
    -- a user on its fluid's pipes, holding less than a craft's worth). A machine making a target, one none of whose
    -- products is used, and one no demand signal reaches work whenever they can.
    if run.params.pull_built then
      rb.pull_deciders, rb.pull_free, rb.pull_no_room = 0, 0, 0
      local target = {}
      for _, n in pairs(run.params.targets or {}) do target[n] = true end
      local go = { type = "virtual", name = "signal-R" }
      for _, m in pairs(run.machines) do
        local e = m.e
        local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
        if r then
          local ok, err = pcall(function()
            local free, conds, seen = false, {}, {}
            for _, p in pairs(r.products) do if target[p.name] then free = true end end
            local any_used = false
            for _, c in pairs(products_of(m, r, true)) do
              if c.any_used then any_used = true end
              for _, dsg in pairs(c.demand) do
                if not seen[dsg.name] then
                  seen[dsg.name] = true
                  conds[#conds + 1] = { first_signal = dsg, comparator = ">", constant = 0, first_signal_networks = GREEN, compare_type = "or" }
                end
              end
            end
            if free or not any_used or #conds == 0 then rb.pull_free = rb.pull_free + 1; return end
            local d = place_decider(e, true, W.circuit_red, true)
            if not d then rb.pull_no_room = rb.pull_no_room + 1; return end
            d.get_or_create_control_behavior().parameters = { conditions = conds, outputs = { { signal = go, copy_count_from_input = false, constant = 1 } } }
            local cb = e.get_or_create_control_behavior()
            cb.circuit_condition = { first_signal = go, comparator = ">", constant = 0 }
            cb.circuit_enable_disable = true
            rb.pull_deciders = rb.pull_deciders + 1
          end)
          if not ok then fail("pull", err) end
        end
      end
    end
    -- params.circuit (level L1c): the factory run by flow combinators (mods/flow-combinator), one beside each machine
    -- running the "flow" program on what its wires carry. Red: the machine's own network (the machine reads its
    -- contents with the craft in hand, its working signal and its recipe-finished pulse onto it; it and its inserters
    -- read their enable signals from it). Green: the bus over the poles, a channel signal per (item, belt network),
    -- (fluid, pipe network) and (item, machine handing it over), one per item, one per overflow port (see
    -- programs/flow.lua). The plan per machine comes from tag.py's tags (take, crafts, target, purpose, loop_in, loop_out).
    if run.params.circuit then
      local C = run.params.circuit
      local cs = { cells = 0, no_room = 0, free = 0, inserters = 0, ins_unwired = 0, channels = 0, ports = 0, ports_unwired = 0, no_plan = 0, errors = {} }
      run.cs = cs
      local function cfail(what, err) cs.errors[what .. ": " .. tostring(err)] = (cs.errors[what .. ": " .. tostring(err)] or 0) + 1 end
      local function skey(sig) return (sig.type or "item") .. "/" .. sig.name end
      local chan, aggs = {}, {}
      local function channel(key, make)
        if not chan[key] and make then chan[key] = skey(new_signal()); cs.channels = cs.channels + 1 end
        return chan[key]
      end
      local function agg_of(name) if not aggs[name] then aggs[name] = skey(new_signal()) end return aggs[name] end
      local GO, WK, FIN = { type = "virtual", name = "signal-R" }, { type = "virtual", name = "signal-W" }, { type = "virtual", name = "signal-F" }
      local LOCAL = {}
      for _, c in pairs({ "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "G", "H", "I", "J", "K", "L", "M",
          "N", "O", "P", "Q", "S", "T", "U", "V", "X", "Y", "Z", "red", "green", "blue", "yellow", "pink", "cyan", "white", "grey", "black",
          "check", "info", "dot" }) do LOCAL[#LOCAL + 1] = { type = "virtual", name = "signal-" .. c } end
      local target = {}
      for _, n in pairs(run.params.targets or {}) do target[n] = true end
      local function recipe_of(m) return m.e.valid and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])) end
      local function set_of(l) local t = {}; for _, x in pairs(l or {}) do t[x] = true end; return t end
      -- A furnace with no recipe in the blueprint (older layouts' barrel fillers): tag.py's candidates; with one, that.
      for _, m in pairs(run.machines) do
        if m.flow and m.flow.candidates and not recipe_of(m) then
          local only, n = nil, 0
          for rn in pairs(m.flow.candidates) do only = rn; n = n + 1 end
          if n == 1 and prototypes.recipe[only] then m.plan_recipe = only; m.flow = m.flow.candidates[only]
          else cs.candidates = (cs.candidates or 0) + 1 end
        end
      end
      -- What comes along each belt network: what makers drop onto it ("*": all a maker makes).
      local arrives = {}
      for unit, nets in pairs(run.onto or {}) do
        for net, its in pairs(nets) do
          local a = arrives[net] or {}; arrives[net] = a
          for it in pairs(its) do a[it] = true end
          if its["*"] then
            for _, m in pairs(run.machines) do
              if m.e.valid and m.e.unit_number == unit then
                local r = recipe_of(m)
                for _, pr in pairs(r and r.products or {}) do a[pr.name] = true end
              end
            end
          end
        end
      end
      -- (And what a source's loader puts on its belt: a raw feed net carries its raw items only, so a user taking
      -- other things from it does not wait for them there (chem_s1: the nas-battery waited for its pbsb-alloy on the
      -- sulfur feed, a channel no maker hears).)
      for _, s in pairs(run.sources or {}) do
        local b = s.loader and s.loader.valid and ((s.loader.belt_neighbours or {}).outputs or {})[1]
        local net = b and run.net_of and run.net_of[b.unit_number]
        if net then
          local a = arrives[net] or {}; arrives[net] = a
          for _, k in pairs(s.keep or {}) do a[k.name] = true end
        end
      end
      local by_unit = {}
      for _, m in pairs(run.machines) do if m.e.valid then by_unit[m.e.unit_number] = m end end
      -- What a machine's fuel burns to (Py's ash): a product of it too.
      local function burnt_of(m, r)
        local out, inr = {}, {}
        for _, ing in pairs(r.ingredients) do inr[ing.name] = true end
        for name in pairs((m.flow or {}).take or {}) do
          local it = not inr[name] and prototypes.item[name]
          local b = it and it.burnt_result
          if b then out[b.name] = true end
        end
        return out
      end
      for unit, nets in pairs(run.onto or {}) do
        local m = by_unit[unit]
        local r = m and recipe_of(m)
        if r then
          for b in pairs(burnt_of(m, r)) do
            for net, its in pairs(nets) do if its["*"] or its[b] then arrives[net] = arrives[net] or {}; arrives[net][b] = true end end
          end
        end
      end
      local hands_to = {}
      for maker, users in pairs(run.hands or {}) do for u in pairs(users) do hands_to[u] = hands_to[u] or {}; hands_to[u][maker] = true end end
      -- Pass 1: the channels users take from (and the planned use of each item on each belt network, for the shares).
      local user_ch = {}
      local use_rate = {}
      -- (The belt networks a loop's own user takes each loop item from: a maker's outs onto them are marked "loop",
      -- for params.loop_route.)
      local loop_net = {}
      for _, m in pairs(run.machines) do
        if m.e.valid then
          for _, it in pairs((m.flow or {}).loop_in or {}) do
            for net in pairs(run.feeds[m.e.unit_number] or {}) do
              loop_net[it] = loop_net[it] or {}; loop_net[it][net] = true
            end
          end
        end
      end
      -- Users' intake of each item by belt network (only the networks the item comes along: a user taking six things
      -- from six belts counted each one's whole intake on every belt).
      local feeds_of = {}   -- item -> user unit -> { nets } and its intake
      for _, m in pairs(run.machines) do
        if m.e.valid then
          for name, rate in pairs((m.flow or {}).take or {}) do
            local nets = {}
            for net in pairs(run.feeds[m.e.unit_number] or {}) do
              if not arrives[net] or arrives[net][name] or next(arrives[net]) == nil then nets[#nets + 1] = net end
            end
            if #nets > 0 and rate > 0 then
              feeds_of[name] = feeds_of[name] or {}
              feeds_of[name][m.e.unit_number] = { nets = nets, rate = rate }
              for _, net in pairs(nets) do
                use_rate[name] = use_rate[name] or {}
                use_rate[name][net] = (use_rate[name][net] or 0) + rate / #nets
              end
            end
          end
        end
      end
      -- Plan shares across makers (params.share_flow, on unless false): what each maker of an item should put onto
      -- each belt network it reaches, from a flow of the item from its makers to its users through the networks they
      -- share (iterative proportional fitting of the makers' planned output against the users' planned intake). By
      -- one maker alone, py2's fish breeder sent 38% of its fish to the fish loop's belt, the users' share of its two
      -- belts, while the other breeder reached only its other belt: the loop's belt got 0.045 fish/s of the 0.081 its
      -- users take. A user taking an item from two networks takes it from the makers that reach them, by their output
      -- (py2's fluidize-coke: from the coke makers' belt, not half from a by-product's belt).
      local share_flow = {}
      if run.params.share_flow ~= false then
        local supply, reach = {}, {}
        for _, m in pairs(run.machines) do
          local r = m.e.valid and recipe_of(m)
          local fl = m.flow or {}
          if r and fl.crafts and fl.crafts > 0 then
            local u = m.e.unit_number
            for net, its in pairs((run.onto or {})[u] or {}) do
              for _, pr in pairs(r.products) do
                if pr.type == "item" and (its[pr.name] or its["*"]) and (use_rate[pr.name] or {})[net] then
                  local amt = (pr.amount or ((pr.amount_min or 0) + (pr.amount_max or 0)) / 2) * prob_of(pr)
                  local sup = fl.crafts * amt
                  -- (With share_hands: less what it hands straight to machines beside it; see the share groups.)
                  if (C.settings or {}).share_hands then
                    for hu in pairs((run.hands or {})[u] or {}) do
                      local hm = by_unit[hu]
                      sup = sup - ((((hm and hm.flow) or {}).take or {})[pr.name] or 0)
                    end
                    sup = math.max(sup, 0)
                  end
                  supply[pr.name] = supply[pr.name] or {}; supply[pr.name][u] = sup
                  reach[pr.name] = reach[pr.name] or {}; reach[pr.name][u] = reach[pr.name][u] or {}; reach[pr.name][u][net] = true
                end
              end
            end
          end
        end
        -- (With share_sources: each raw input belt is a maker of its item at its planned rate. Without it a user fed
        -- from a raw input counted its whole intake against the machines making the item too: chem's meat-to-phosphate
        -- (0.044 phosphate rock/s, 56% of it planned for molten stainless steel) sent 98.7% to the belt of p2s5, whose
        -- 5.5/s comes from the phosphate port, and held the stainless steel's belt; the pack waited on stainless steel.)
        if (C.settings or {}).share_sources and run.params.source_rates then
          for si, s in pairs(run.sources or {}) do
            local b = s.loader and s.loader.valid and ((s.loader.belt_neighbours or {}).outputs or {})[1]
            local net = b and run.net_of and run.net_of[b.unit_number]
            if net then
              for _, p in pairs(run.params.source_rates) do
                local fits = false
                for _, k in pairs(s.keep or {}) do if k.name == p[3] then fits = true end end
                if fits and math.abs(p[1] - s.pos.x) + math.abs(p[2] - s.pos.y) <= 3.5 and (use_rate[p[3]] or {})[net] then
                  local key = "source" .. si
                  supply[p[3]] = supply[p[3]] or {}; supply[p[3]][key] = (supply[p[3]][key] or 0) + p[4]
                  reach[p[3]] = reach[p[3]] or {}; reach[p[3]][key] = reach[p[3]][key] or {}; reach[p[3]][key][net] = true
                end
              end
            end
          end
        end
        for item, sup in pairs(supply) do
          -- edges maker -> user with the networks they share
          local edges, dem, tot_s, tot_d = {}, {}, 0, 0
          for u, s in pairs(sup) do tot_s = tot_s + s end
          for us, f in pairs(feeds_of[item] or {}) do
            for mk in pairs(sup) do
              local shared = {}
              for _, net in pairs(f.nets) do if reach[item][mk][net] then shared[#shared + 1] = net end end
              if #shared > 0 then edges[#edges + 1] = { p = mk, u = us, nets = shared, x = 1 }; dem[us] = f.rate end
            end
          end
          for _, d in pairs(dem) do tot_d = tot_d + d end
          if tot_d > 0 and tot_s > 0 and #edges > 0 then
            for us, d in pairs(dem) do dem[us] = d * tot_s / tot_d end
            for _ = 1, 100 do
              local col = {}
              for _, ed in pairs(edges) do col[ed.u] = (col[ed.u] or 0) + ed.x end
              for _, ed in pairs(edges) do if col[ed.u] > 0 then ed.x = ed.x * dem[ed.u] / col[ed.u] end end
              local row = {}
              for _, ed in pairs(edges) do row[ed.p] = (row[ed.p] or 0) + ed.x end
              for _, ed in pairs(edges) do if row[ed.p] > 0 then ed.x = ed.x * sup[ed.p] / row[ed.p] end end
            end
            for _, ed in pairs(edges) do
              share_flow[ed.p] = share_flow[ed.p] or {}
              local t = share_flow[ed.p][item] or {}; share_flow[ed.p][item] = t
              for _, net in pairs(ed.nets) do t[net] = (t[net] or 0) + ed.x / #ed.nets end
            end
          end
        end
      end
      for _, m in pairs(run.machines) do
        local r = recipe_of(m)
        if r then
          local e = m.e
          local list = {}
          local ings = {}
          for _, ing in pairs(r.ingredients) do ings[#ings + 1] = { name = ing.name, type = ing.type, amount = ing.amount } end
          -- (Fuel: what the plan has it take besides the recipe.)
          local inr = {}
          for _, ing in pairs(r.ingredients) do inr[ing.name] = true end
          for name in pairs((m.flow or {}).take or {}) do
            if not inr[name] and prototypes.item[name] then ings[#ings + 1] = { name = name, type = "item", amount = 1, fuel = true } end
          end
          -- (A furnace not yet set to its recipe (a barrel filler before its first craft) has no fluid filters: an
          -- input box counts as the one fluid its planned recipe takes.)
          local n_fluid_in, only_fluid = 0, nil
          for _, ing in pairs(r.ingredients) do if ing.type == "fluid" then n_fluid_in = n_fluid_in + 1; only_fluid = ing.name end end
          for _, ing in pairs(ings) do
            local keys = {}
            local ok, err = pcall(function()
              if ing.type == "fluid" then
                for i = 1, (e.fluids_count or 0) do
                  local flt = e.get_fluid_filter(i)
                  local proto = e.get_fluid_box_prototype(i)
                  if proto and proto.index == nil and proto[1] then proto = proto[1] end
                  if not flt and n_fluid_in == 1 and only_fluid == ing.name and not e.get_recipe() then flt = { name = ing.name } end
                  if flt and flt.name == ing.name and proto and proto.production_type ~= "output" then
                    for _, seg in pairs(box_segments(e, i)) do keys[#keys + 1] = channel("f:" .. ing.name .. ":" .. seg, true) end
                  end
                end
              else
                for net in pairs(run.feeds[e.unit_number] or {}) do
                  if not arrives[net] or arrives[net][ing.name] or next(arrives[net]) == nil then keys[#keys + 1] = channel("i:" .. ing.name .. ":" .. net, true) end
                end
                -- (A machine handing to it: a channel for what that machine makes only (chem_s1: a ball mill handing
                -- gravel gave the filtration-media maker a channel for its sand, carbon and cellulose too).)
                for maker in pairs(hands_to[e.unit_number] or {}) do
                  local mm = by_unit[maker]
                  local mr = mm and recipe_of(mm)
                  local makes = not mr
                  for _, pr in pairs(mr and mr.products or {}) do if pr.name == ing.name then makes = true end end
                  if mm and mr and burnt_of(mm, mr)[ing.name] then makes = true end
                  if makes then keys[#keys + 1] = channel("h:" .. ing.name .. ":" .. maker, true) end
                end
              end
            end)
            if not ok then cfail("channels", err) end
            ing.ch = keys
            list[#list + 1] = ing
          end
          user_ch[e.unit_number] = list
        end
      end
      -- The overflow ports: a signal each; the gate belt stands unless it is on. The gate is the belt just past the last
      -- one an inserter takes from (walking up from the port), so that items queue in front of the users, not in the
      -- stretch past them to the port (logi_c1: the plate maker at eight times its plan, the belt's end filling, the
      -- iron sticks waiting).
      local function gate_for(b)
        local seen, queue, head, gate, toward = { [b.unit_number] = true }, { { b, nil } }, 1, nil, {}
        while head <= #queue and head < 3000 do
          local cur, child = queue[head][1], queue[head][2]
          head = head + 1
          if (run.pick_belts or {})[cur.unit_number] or (cur.type == "splitter" and child) then gate = child; break end
          local ups = (cur.belt_neighbours or {}).inputs or {}
          if cur.type == "underground-belt" and cur.belt_to_ground_type == "output" and cur.underground_belt_neighbour then ups = { cur.underground_belt_neighbour } end
          for _, u in pairs(ups) do
            if u.valid and not seen[u.unit_number] then seen[u.unit_number] = true; toward[u.unit_number] = cur; queue[#queue + 1] = { u, cur } end
          end
        end
        while gate and gate.type ~= "transport-belt" do gate = toward[gate.unit_number] end
        return (gate and gate.type == "transport-belt") and gate or b
      end
      local port_of = {}  -- net -> { item -> port key }
      for _, sk in pairs(run.sinks or {}) do
        local b0 = sk.overflow and not sk.mixed and sk.gate.valid and sink_belt(sk)
        local net = b0 and b0.valid and run.net_of[b0.unit_number]
        local b = net and gate_for(b0)
        if net and b and b.type == "transport-belt" then
          if b ~= b0 then cs.gates_moved = (cs.gates_moved or 0) + 1 end
          local sig = new_signal()
          local ok = pcall(function()
            assert(wire_to_network(b, W.circuit_green, W.circuit_green))
            local cb = b.get_or_create_control_behavior()
            cb.circuit_condition = { first_signal = sig, comparator = ">", constant = 0 }
            cb.circuit_enable_disable = true
          end)
          if ok then
            cs.ports = cs.ports + 1
            port_of[net] = port_of[net] or {}
            -- (A port is a position, not an item: it serves every overflow item that comes along its belt. Keyed by
            -- sk.overflow, the boolean, no maker ever found its port and every gate stood shut: found by the flow
            -- simulator's spec of the check, 2026-11-29.)
            local ov = {}
            for _, n in pairs(run.params.overflow or {}) do ov[n] = true end
            local n_items = 0
            for it in pairs(arrives[net] or {}) do
              if ov[it] or not next(ov) then port_of[net][it] = skey(sig); n_items = n_items + 1 end
            end
            if n_items == 0 then cs.ports_no_item = (cs.ports_no_item or 0) + 1 end
          else cs.ports_unwired = cs.ports_unwired + 1 end
        end
      end
      -- A flow combinator beside machine [e], wired red to the machine and green to the poles.
      local function place_cell(e)
        local bb = e.bounding_box
        for ring = 1, 12 do
          local x0, y0, x1, y1 = math.floor(bb.left_top.x) - ring, math.floor(bb.left_top.y) - ring, math.ceil(bb.right_bottom.x) + ring - 1, math.ceil(bb.right_bottom.y) + ring - 1
          for x = x0, x1 do for y = y0, y1 do
            if x == x0 or x == x1 or y == y0 or y == y1 then
              for _, dir in pairs({ defines.direction.north, defines.direction.east }) do
                local pos = dir == defines.direction.north and { x + 0.5, y + 1 } or { x + 1, y + 0.5 }
                if surface.can_place_entity { name = "flow-combinator", position = pos, direction = dir, force = force } then
                  local d = surface.create_entity { name = "flow-combinator", position = pos, direction = dir, force = force }
                  if d then
                    local mr = e.get_wire_connector(W.circuit_red, true)
                    if d.is_connected_to_electric_network() and d.get_wire_connector(W.combinator_input_red, true).can_wire_reach(mr)
                        and d.get_wire_connector(W.combinator_output_red, true).can_wire_reach(mr)
                        and to_pole(d, W.combinator_input_green, W.circuit_green, false) and to_pole(d, W.combinator_output_green, W.circuit_green, false) then
                      d.get_wire_connector(W.combinator_input_red, true).connect_to(mr, false)
                      d.get_wire_connector(W.combinator_output_red, true).connect_to(mr, false)
                      to_pole(d, W.combinator_input_green, W.circuit_green)
                      to_pole(d, W.combinator_output_green, W.circuit_green)
                      return d
                    end
                    d.destroy()
                  end
                end
              end
            end
          end end
        end
      end
      local S = C.settings or {}
      -- Pass 2: a cell per machine.
      for _, m in pairs(run.machines) do
        local r = recipe_of(m)
        if r then
          local e = m.e
          local ok, err = pcall(function()
            local fl = m.flow
            if not fl then cs.no_plan = cs.no_plan + 1 end
            fl = fl or {}
            local is_target = fl.target or false
            for _, pr in pairs(r.products) do if target[pr.name] then is_target = true end end
            local d = place_cell(e)
            if not d then cs.no_room = cs.no_room + 1; return end
            cs.cells = cs.cells + 1
            local cbm = e.get_or_create_control_behavior()
            cbm.circuit_read_contents = true
            pcall(function() cbm.include_in_crafting = true end)
            local has_w = pcall(function() cbm.circuit_read_working = true; cbm.circuit_working_signal = WK end)
            local has_f = pcall(function() cbm.circuit_read_recipe_finished = true; cbm.circuit_recipe_finished_signal = FIN end)
            cbm.circuit_enable_disable = true
            cbm.circuit_condition = { first_signal = GO, comparator = ">", constant = 0 }
            local mr = e.get_wire_connector(W.circuit_red, true)
            -- The machine's inserters, each with a local signal.
            local next_local = 0
            local function wire_ins(ie)
              next_local = next_local + 1
              local sig = LOCAL[next_local]
              if not sig then cs.ins_unwired = cs.ins_unwired + 1; return nil end
              local ic = ie.get_wire_connector(W.circuit_red, true)
              local wired = (ic.can_wire_reach(mr) and ic.connect_to(mr, false))
                or (ic.can_wire_reach(d.get_wire_connector(W.combinator_output_red, true)) and ic.connect_to(d.get_wire_connector(W.combinator_output_red, true), false))
              if not wired then cs.ins_unwired = cs.ins_unwired + 1; return nil end
              local cb = ie.get_or_create_control_behavior()
              cb.circuit_enable_disable = true
              cb.circuit_condition = { first_signal = sig, comparator = "=", constant = 0 }
              cs.inserters = cs.inserters + 1
              return skey(sig)
            end
            local function filter_items(ie)
              local t, any = {}, false
              pcall(function()
                if ie.use_filters then for k = 1, ie.filter_slot_count do
                  local f = ie.get_filter(k)
                  if f then any = true; t[type(f) == "table" and f.name or f] = true end
                end end
              end)
              return any and t or nil
            end
            local ings = {}
            local take = fl.take or {}
            local loop_in, loop_out = set_of(fl.loop_in), set_of(fl.loop_out)
            for _, ing in pairs(user_ch[e.unit_number] or {}) do
              -- (given: a catalyst the recipe gives back as much of as it takes; no quota holds it.)
              local given = 0
              for _, pr in pairs(r.products) do
                if pr.name == ing.name then given = given + (pr.amount or ((pr.amount_min or 0) + (pr.amount_max or 0)) / 2) * prob_of(pr) end
              end
              ings[#ings + 1] = { k = (ing.type == "fluid" and "fluid/" or "item/") .. ing.name, amt = ing.amount, take = take[ing.name], fuel = ing.fuel,
                ch = ing.ch, agg = agg_of(ing.name), loop_in = loop_in[ing.name] or nil, loop_out = loop_out[ing.name] or nil, ins = {},
                given = (given >= ing.amount) or nil }
            end
            local ing_by = {}
            for _, g in pairs(ings) do ing_by[g.k] = g end
            -- Inserters bringing items in.
            for _, ie in pairs((run.into or {})[e.unit_number] or {}) do
              if ie.valid then
                local items = filter_items(ie)
                if not items then
                  local net = (run.ins_net or {})[ie.unit_number]
                  local pk = ie.pickup_target
                  if net and arrives[net] and next(arrives[net]) then items = arrives[net]
                  elseif pk and CRAFTERS[pk.type] then
                    items = {}
                    local pr = pk.get_recipe()
                    for _, x in pairs(pr and pr.products or {}) do items[x.name] = true end
                  end
                end
                local sk = wire_ins(ie)
                if sk then
                  local hit = false
                  for _, g in pairs(ings) do
                    if g.k:sub(1, 5) == "item/" and (not items or items[g.k:sub(6)]) then g.ins[#g.ins + 1] = sk; hit = true end
                  end
                end
              end
            end
            -- Products.
            local prods = {}
            local all = products_of(m, r, true)
            local none_used = true
            for _, c in pairs(all) do if c.any_used then none_used = false end end
            local purpose = fl.purpose and set_of(fl.purpose) or nil
            local back = {}
            for _, ing in pairs(r.ingredients) do if ing.type == "item" then for _, pr in pairs(r.products) do if pr.name == ing.name then back[ing.name] = ing.amount end end end end
            for _, c in pairs(all) do
              local q = { k = (c.fluid and "fluid/" or "item/") .. c.name, amt = c.amount, limit = c.limit, used = c.any_used, main = (not purpose) or purpose[c.name] or false,
                back = back[c.name], outs = {}, hands = {}, agg = agg_of(c.name) }
              if c.fluid then
                for seg in pairs(c.segs or {}) do
                  local ch = channel("f:" .. c.name .. ":" .. seg, false)
                  if ch then q.outs[#q.outs + 1] = { ch = ch, ins = {} } end
                end
              else
                for net, its in pairs((run.onto or {})[e.unit_number] or {}) do
                  if its[c.name] or its["*"] then
                    q.outs[#q.outs + 1] = { ch = channel("i:" .. c.name .. ":" .. net, false), net = net, ins = {}, only = true,
                      exit = true, port = (port_of[net] or {})[c.name], loop = (loop_net[c.name] or {})[net] or nil }
                  end
                end
                local h = channel("h:" .. c.name .. ":" .. e.unit_number, false)
                if h then q.hands[#q.hands + 1] = h end
              end
              prods[#prods + 1] = q
            end
            for b in pairs(burnt_of(m, r)) do
              local have = false
              for _, q in pairs(prods) do if q.k == "item/" .. b then have = true end end
              if not have then
                local q = { k = "item/" .. b, amt = 1, limit = prototypes.item[b].stack_size, used = true, main = true, outs = {}, hands = {}, agg = agg_of(b), burnt = true }
                for net, its in pairs((run.onto or {})[e.unit_number] or {}) do
                  if its["*"] or its[b] then
                    q.outs[#q.outs + 1] = { ch = channel("i:" .. b .. ":" .. net, false), net = net, ins = {}, only = true, exit = true, port = (port_of[net] or {})[b] }
                  end
                end
                local h = channel("h:" .. b .. ":" .. e.unit_number, false)
                if h then q.hands[#q.hands + 1] = h end
                prods[#prods + 1] = q
              end
            end
            -- Inserters putting products onto belts (machine to machine ones belong to the user's cell).
            local takes_from = run.feeds[e.unit_number] or {}
            local out_ents = {}
            for _, o in pairs(run.outs or {}) do
              if o.m.valid and o.m.unit_number == e.unit_number and o.e.valid then
                local items = filter_items(o.e)
                local n_items = 0
                for _ in pairs(items or {}) do n_items = n_items + 1 end
                local sk = wire_ins(o.e)
                -- (A machine's own items first: an inserter carrying only an item the recipe takes back (a catalyst,
                -- or its own by-product: Py's moss farm takes 15 coarse a craft and gives coarse back), filtered so or
                -- unfiltered from a machine with that one item product, onto a belt it does not take from, works
                -- only while the machine holds twice the craft's amount: below that, everything goes to the return.)
                local self_item
                if sk and not takes_from[o.net] then
                  if items then
                    local only_back, one = true, nil
                    for it in pairs(items) do if not back[it] then only_back = false end; one = it end
                    if only_back and n_items == 1 then self_item = one end
                  else
                    local n, only = 0, nil
                    for _, x in pairs(r.products) do if x.type == "item" then n = n + 1; only = x.name end end
                    if n == 1 and back[only] then self_item = only end
                  end
                end
                if self_item then
                  local q
                  for _, x in pairs(prods) do if x.k == "item/" .. self_item then q = x end end
                  if not q then
                    q = { k = "item/" .. self_item, amt = back[self_item], limit = 1e9, used = false, main = false, outs = {}, hands = {}, agg = agg_of(self_item), catalyst = true }
                    prods[#prods + 1] = q
                  end
                  q.back = back[self_item]
                  q.outs[#q.outs + 1] = { net = o.net, ins = { sk }, only = true, exit = true }
                  cs.self_exits = (cs.self_exits or 0) + 1
                  sk = nil
                end
                if sk then
                  for _, q in pairs(prods) do
                    for _, out in pairs(q.outs) do
                      if out.net == o.net and (not items or items[q.k:sub(6)]) then
                        out.ins[#out.ins + 1] = sk
                        out_ents[out] = out_ents[out] or {}
                        table.insert(out_ents[out], o.e)
                        -- (Carrying several items, or unfiltered from a machine with several item products: not
                        -- held for one of them.)
                        local n_prod = 0
                        for _, q2 in pairs(prods) do if q2.k:sub(1, 5) == "item/" then n_prod = n_prod + 1 end end
                        if (items and n_items > 1) or (not items and n_prod > 1) then out.only = false end
                        if takes_from[o.net] then out.exit = false end
                      end
                    end
                  end
                end
              end
            end
            -- (A product the recipe also takes, more of it out than in, and others use (Py's moss farm's coarse, the
            -- bacteria-1 of oleochemicals from skin, 10 in and 11 out): the gain is what others plan on, but as its
            -- own ingredient it was no product and no user's wait reached it (chem_s1: the resilin reactor waited for
            -- bacteria-1 on a channel no maker heard). It listens: its users' waits on the belts and pipes it reaches
            -- turn it on; its exits and limits stay as they were (a catalyst entry, outs without inserters).)
            if run.params.listen_gain ~= false then
              local own_in = {}
              for _, ing in pairs(r.ingredients) do own_in[ing.name] = (own_in[ing.name] or 0) + ing.amount end
              for _, pr in pairs(r.products) do
                local a = (pr.amount or ((pr.amount_min or 0) + (pr.amount_max or 0)) / 2) * prob_of(pr)
                local others = false
                for u in pairs(used_by[pr.name] or {}) do if u ~= e.unit_number then others = true end end
                -- (Whatever it was planned for: py3's maggots come from the 0.5 a craft naphtha-arqad gains, planned
                -- for its naphtha; the egg nests waited for maggots no cell answered and the pack stopped after 1 h.)
                if own_in[pr.name] and a > own_in[pr.name] and others then
                  local k = (pr.type == "fluid" and "fluid/" or "item/") .. pr.name
                  local have = false
                  for _, q in pairs(prods) do if q.k == k and not q.catalyst then have = true end end
                  if not have then
                    local q = { k = k, amt = a - own_in[pr.name], limit = 1e9, used = true, main = (not purpose) or purpose[pr.name] or false,
                      outs = {}, hands = {}, agg = agg_of(pr.name), catalyst = true, listen = true }
                    if pr.type == "fluid" then
                      for i = 1, (e.fluids_count or 0) do
                        local proto = e.get_fluid_box_prototype(i)
                        if proto and proto.index == nil and proto[1] then proto = proto[1] end
                        local flt = e.get_fluid_filter(i)
                        if proto and proto.production_type == "output" and flt and flt.name == pr.name then
                          for _, seg in pairs(box_segments(e, i)) do
                            local ch = channel("f:" .. pr.name .. ":" .. seg, false)
                            if ch then q.outs[#q.outs + 1] = { ch = ch, ins = {} } end
                          end
                        end
                      end
                    else
                      for net, its in pairs((run.onto or {})[e.unit_number] or {}) do
                        local ch = (its[pr.name] or its["*"]) and channel("i:" .. pr.name .. ":" .. net, false)
                        if ch then q.outs[#q.outs + 1] = { ch = ch, net = net, ins = {} } end
                      end
                      local h = channel("h:" .. pr.name .. ":" .. e.unit_number, false)
                      if h then q.hands[#q.hands + 1] = h end
                    end
                    if #q.outs > 0 or #q.hands > 0 then prods[#prods + 1] = q; cs.listen_gain = (cs.listen_gain or 0) + 1 end
                  end
                end
              end
            end
            -- Plan shares (the mod's share rule): a product put onto two or more belts, each by inserters carrying only
            -- it, goes by the plan's shares when nobody asks (an inserter shares by turns: logistic's water-barrel
            -- filler, planned 94% and 6% to two belts, gave half to each). The inserters onto each such belt leave the
            -- machine's red network for a green wire of their own with a counter beside them (a flow combinator running
            -- "share"): it counts their hand pulses, sends the total to the machine's network, and passes the hold
            -- signals the machine's combinator sets there back to them.
            local function place_share(ents)
              local p0 = ents[1].position
              for ring = 1, 6 do
                for dx = -ring, ring do for dy = -ring, ring do
                  if math.abs(dx) == ring or math.abs(dy) == ring then
                    for _, dir in pairs({ defines.direction.north, defines.direction.east }) do
                      local pos = { math.floor(p0.x) + dx + (dir == defines.direction.east and 1 or 0.5), math.floor(p0.y) + dy + (dir == defines.direction.north and 1 or 0.5) }
                      if surface.can_place_entity { name = "flow-combinator", position = pos, direction = dir, force = force } then
                        local c = surface.create_entity { name = "flow-combinator", position = pos, direction = dir, force = force }
                        if c then
                          local ok = c.is_connected_to_electric_network()
                            and c.get_wire_connector(W.combinator_input_red, true).can_wire_reach(mr)
                            and c.get_wire_connector(W.combinator_output_red, true).can_wire_reach(mr)
                          for _, ie in pairs(ents) do
                            if ok and not c.get_wire_connector(W.combinator_input_green, true).can_wire_reach(ie.get_wire_connector(W.circuit_green, true)) then ok = false end
                          end
                          if ok then return c end
                          c.destroy()
                        end
                      end
                    end
                  end
                end end
              end
            end
            for _, q in pairs(prods) do
              if not q.catalyst and not q.burnt and q.k:sub(1, 5) == "item/" then
                local item = q.k:sub(6)
                local group, total = {}, 0
                for _, o in pairs(q.outs) do
                  if o.only and o.net and out_ents[o] and #out_ents[o] > 0 then
                    local rate = ((share_flow[e.unit_number] or {})[item] or {})[o.net] or (use_rate[item] or {})[o.net] or 0
                    group[#group + 1] = { o = o, rate = rate }
                    total = total + rate
                  end
                end
                -- (share_hands, when set: what it hands straight to machines beside it is a share too. Chem's optical
                -- fibre maker hands the pack its fibre and puts the rest on a belt to the advanced-circuit maker (17% of
                -- its plan); counted among belts alone that belt's share was 100%, it took half the fibre, and 300
                -- fibres lay on it while the pack stood short.)
                local hand_rate, hand_amt = 0, 0
                if S.share_hands then
                  for hu in pairs((run.hands or {})[e.unit_number] or {}) do
                    local hm = by_unit[hu]
                    hand_rate = hand_rate + ((((hm and hm.flow) or {}).take or {})[item] or 0)
                  end
                  for _, pr in pairs(r.products) do
                    if pr.name == item then hand_amt = hand_amt + (pr.amount or ((pr.amount_min or 0) + (pr.amount_max or 0)) / 2) * prob_of(pr) end
                  end
                  if hand_amt <= 0 then hand_rate = 0 end
                end
                if (#group >= 2 or (#group >= 1 and hand_rate > 0)) and total + hand_rate > 0 then
                  total = total + hand_rate
                  if hand_rate > 0 then q.hshare = hand_rate / total; q.hamt = hand_amt end
                  for _, gi in pairs(group) do
                    local o = gi.o
                    local ok, err = pcall(function()
                      local sc = place_share(out_ents[o])
                      if not sc then cs.share_no_room = (cs.share_no_room or 0) + 1; return end
                      next_local = next_local + 1
                      local csig = LOCAL[next_local]
                      if not csig then sc.destroy(); return end
                      for _, ie in pairs(out_ents[o]) do
                        local ic = ie.get_wire_connector(W.circuit_red, true)
                        ic.disconnect_from(mr)
                        ic.disconnect_from(d.get_wire_connector(W.combinator_output_red, true))
                        local gcon = ie.get_wire_connector(W.circuit_green, true)
                        gcon.connect_to(sc.get_wire_connector(W.combinator_input_green, true), false)
                        gcon.connect_to(sc.get_wire_connector(W.combinator_output_green, true), false)
                        local cb = ie.get_or_create_control_behavior()
                        cb.circuit_read_hand_contents = true
                        cb.circuit_hand_read_mode = defines.control_behavior.inserter.hand_read_mode.pulse
                      end
                      sc.get_wire_connector(W.combinator_input_red, true).connect_to(mr, false)
                      sc.get_wire_connector(W.combinator_output_red, true).connect_to(mr, false)
                      o.share = gi.rate / total
                      o.cnt = skey(csig)
                      remote.call("flow-combinator", "adopt", sc, { program = "share", count = { "green:" .. q.k },
                        reads = { red = o.ins, green = { q.k } }, params = { holds = o.ins, item = q.k, count_out = o.cnt } })
                      cs.share_cells = (cs.share_cells or 0) + 1
                    end)
                    if not ok then cfail("share", err) end
                  end
                end
              end
            end
            -- (The signals it reads, so that it reads those alone.)
            local rr, gr = { skey(WK) }, {}
            local seen = {}
            local function g_add(k) if k and not seen[k] then seen[k] = true; gr[#gr + 1] = k end end
            for _, g in pairs(ings) do rr[#rr + 1] = g.k; g_add(g.agg); for _, c in pairs(g.ch) do g_add(c) end end
            for _, q in pairs(prods) do
              rr[#rr + 1] = q.k
              g_add(q.agg)
              for _, o in pairs(q.outs) do g_add(o.ch); if o.cnt then rr[#rr + 1] = o.cnt end end
              for _, c in pairs(q.hands) do g_add(c) end
            end
            -- (Its planned share of its speed, for the opt-in busy_free rule.)
            local util
            if has_f and fl.crafts then
              pcall(function() util = fl.crafts * r.energy / (e.crafting_speed * (1 + (e.productivity_bonus or 0))) end)
            end
            local cfg = { program = "flow", count = { "red:" .. skey(FIN) }, reads = { red = rr, green = gr }, params = {
              go = skey(GO), W = skey(WK), F = "red:" .. skey(FIN), target = is_target, free = (#all == 0) or nil, none_used = none_used or nil,
              crafts = has_f and fl.crafts or nil, ings = ings, prods = prods,
              stock = S.stock or 1, ahead = S.ahead, rate_cap = S.rate_cap or 2, slack = S.slack or 3, fill = S.fill ~= false,
              quota_factor = S.quota_factor or 1.5, quota_window = S.quota_window or 1800, loop_window = S.loop_window or 1800,
              loop_keep = S.loop_keep or 2, util = util } }
            -- (Any other --circuit-set setting goes to the program as it is: its opt-in rules, gain_keep=true, ...)
            for k, v in pairs(S) do if cfg.params[k] == nil then cfg.params[k] = v end end
            if not remote.call("flow-combinator", "adopt", d, cfg) then cfail("adopt", "refused") end
            m.cell = d
          end)
          if not ok then cfail("cell", err) end
        end
      end
    end
    rb.signals_used = next_name
  end

  -- params.self_exit_built: a machine's own items first, from real parts. A machine whose recipe gives back an item it
  -- takes (a catalyst, or its own by-product: Py's moss farm takes 15 coarse a craft and gives coarse back) drops it
  -- onto its own return belt and onto a belt that leads away (to a port, a sink or other users). Until that belt
  -- backs up, half of what it gives back leaves, and the farm needs most of it: Py science 1's moss farm lost its
  -- loop that way at every fair level. Each inserter carrying only such items onto a belt the machine does not take
  -- them back from gets a green wire from the machine (reading its contents, without the craft in hand) and works
  -- only while the machine holds two crafts' worth of the item or more: below that, everything goes to the return.
  if run.params.self_exit_built then
    local se = { machines = 0, exits = 0, mixed = 0, failed = 0, by_item = {} }
    run.se = se
    for _, m in pairs(run.machines) do
      local e = m.e
      local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then
        local back = {}
        for _, ing in pairs(r.ingredients) do
          if ing.type == "item" then for _, p in pairs(r.products) do if p.name == ing.name then back[ing.name] = ing.amount end end end
        end
        if next(back) then
          se.machines = se.machines + 1
          -- (By positions: right after the build an inserter's pickup and drop targets are not set yet.)
          local bb = e.bounding_box
          local function inside(p) return p.x > bb.left_top.x and p.x < bb.right_bottom.x and p.y > bb.left_top.y and p.y < bb.right_bottom.y end
          local function belt_net(p)
            for _, x in pairs(e.surface.find_entities_filtered { position = p, type = { "transport-belt", "underground-belt", "splitter" } }) do
              return run.net_of[x.unit_number], x
            end
          end
          local near = e.surface.find_entities_filtered { type = "inserter", area = { { bb.left_top.x - 3, bb.left_top.y - 3 }, { bb.right_bottom.x + 3, bb.right_bottom.y + 3 } } }
          local takes = {}
          for _, ie in pairs(near) do
            if inside(ie.drop_position) then local n = belt_net(ie.pickup_position); if n then takes[n] = true end end
          end
          for _, ie in pairs(near) do
            local dn = inside(ie.pickup_position) and belt_net(ie.drop_position)
            if dn and not takes[dn] then
            local f = ie.get_filter(1)
              local fname = type(f) == "table" and f.name or f
              local item = fname and back[fname] and fname
              if not item then
                -- unfiltered out of a machine with one item product: that product
                local n, only = 0, nil
                for _, p in pairs(r.products) do if p.type == "item" then n = n + 1; only = p.name end end
                if not fname and n == 1 and back[only] then item = only end
              end
              if item then
                local ok = pcall(function()
                  local cbm = e.get_or_create_control_behavior()
                  cbm.circuit_read_contents = true
                  pcall(function() cbm.include_in_crafting = false end)
                  e.get_wire_connector(defines.wire_connector_id.circuit_green, true).connect_to(ie.get_wire_connector(defines.wire_connector_id.circuit_green, true), false)
                  local cb = ie.get_or_create_control_behavior()
                  cb.circuit_condition = { first_signal = { type = "item", name = item }, comparator = "≥", constant = 2 * back[item] }
                  cb.circuit_enable_disable = true
                end)
                if ok then se.exits = se.exits + 1; se.by_item[item] = (se.by_item[item] or 0) + 1 else se.failed = se.failed + 1 end
              elseif fname == nil then se.mixed = se.mixed + 1 end
            end
          end
        end
      end
    end
  end

  -- params.loop_valves (with params.loop_first.fluids): a user outside a fluid's production loop takes the fluid
  -- through Py's overflow valve, which lets through only what lies above 80% full in the pipe behind it, so it gets
  -- the loop's surplus and no more. Switched off, such a user still fills its input box from the pipe: on Py science
  -- 2 the bacteria barreller and the resilin maker held 1,049 bacteria while the oleochemicals maker, whose loop it
  -- is (10 in, 11 out a craft), stood with 6, and the plastic and the packs behind it stopped. The pipe tile at the
  -- user's input becomes the valve where it leads straight on to one other pipe (counted where it does not).
  if run.params.loop_valves and run.params.loop_first and run.params.loop_first.fluids and prototypes.entity["py-overflow-valve"] then
    local lf = run.params.loop_first
    local lv = { users = 0, valves = 0, not_straight = 0, not_pipe = 0, failed = 0, by_fluid = {} }
    run.lv = lv
    local D = defines.direction
    for _, m in pairs(run.machines) do
      local e = m.e
      local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then
        for _, ing in pairs(r.ingredients) do
          if ing.type == "fluid" and (lf.outside[ing.name] or {})[r.name] then
            lv.users = lv.users + 1
            pcall(function()
              for k = 1, (e.fluids_count or 0) do
                local f = e.get_fluid_filter(k)
                local proto = e.get_fluid_box_prototype(k)
                if proto and proto.index == nil and proto[1] then proto = proto[1] end
                -- (A furnace has no filter on its box: Py's barreller.)
                if ((f and f.name == ing.name) or (not f and e.type == "furnace")) and proto and proto.production_type == "input" then
                  for _, c in pairs(e.get_fluid_box_pipe_connections(k) or {}) do
                    local t = c.target
                    -- (The first straight tile along the pipe from the user, while the pipe does not branch: a valve
                    -- cannot stand in a corner, and the bacteria barreller's input pipe turned at once; its box held
                    -- 1,000 of the loop's bacteria. Up to 12 tiles.)
                    local prev, ep = e, c.position
                    for _ = 1, 12 do
                      if not (t and t.valid) then break end
                      if t.type ~= "pipe" then lv.not_pipe = lv.not_pipe + 1; break end
                      local others = {}
                      for _, tc in pairs(t.get_fluid_box_pipe_connections(1) or {}) do
                        if tc.target and tc.target.valid and tc.target ~= prev then others[#others + 1] = tc end
                      end
                      local tp = t.position
                      local o = others[1]
                      local op = o and (o.target_position or o.target.position)
                      if #others ~= 1 or not op or not ep then lv.not_straight = lv.not_straight + 1; break end
                      -- (Straight: where it came from on one side, one pipe on the other.)
                      if math.abs((op.x - tp.x) + (ep.x - tp.x)) > 0.6 or math.abs((op.y - tp.y) + (ep.y - tp.y)) > 0.6 then
                        lv.walked = (lv.walked or 0) + 1
                        prev, ep, t = t, tp, o.target
                      else
                        local dx, dy = op.x - tp.x, op.y - tp.y
                        local dir = math.abs(dx) > math.abs(dy) and (dx > 0 and D.east or D.west) or (dy > 0 and D.south or D.north)
                        local name, pos, force, surface = t.name, { x = tp.x, y = tp.y }, t.force, t.surface
                        t.destroy()
                        local v = surface.create_entity { name = "py-overflow-valve", position = pos, direction = dir, force = force }
                        local joined_e, joined_o = false, false
                        for _, vc in pairs(v and v.get_fluid_box_pipe_connections(1) or {}) do
                          if vc.target == prev then joined_e = true elseif vc.target then joined_o = true end
                        end
                        if v and joined_e and joined_o then
                          run.lv_ents = run.lv_ents or {}
                          run.lv_ents[#run.lv_ents + 1] = v
                          lv.valves = lv.valves + 1
                          lv.by_fluid[ing.name] = (lv.by_fluid[ing.name] or 0) + 1
                          if prev ~= e then lv.valves_along = (lv.valves_along or 0) + 1 end
                        else
                          if v then v.destroy() end
                          surface.create_entity { name = name, position = pos, force = force }
                          lv.failed = lv.failed + 1
                        end
                        break
                      end
                    end
                  end
                end
              end
            end)
          end
        end
      end
    end
  end

  -- params.relief_exits: params.relief for items from real parts, at the machine itself. Each machine with a product
  -- that could stop it and another used product gets one filter inserter out of it into a chest of its own (an
  -- infinity chest that empties itself here; in a game an active provider chest, or a belt to a port), and a decider
  -- per such product on a red wire from the machine: "P at its limit AND (Q1 under its limit OR Q2 ...)" sends P's own
  -- signal to the inserter, which takes what it is sent (filters set by the circuit). Nothing leaves by a belt or a
  -- port that another maker shares. Fluids stay with params.relief's script, and so do machines with no room for
  -- the inserter and its chest (counted).
  if run.params.relief_exits then
    local W = defines.wire_connector_id
    local rx = { machines = 0, inserters = 0, deciders = 0, no_room = 0, no_decider = 0, errors = {} }
    run.rx = rx
    run.rx_done = {}
    local used_by = {}
    for _, o in pairs(run.machines) do
      local ro = o.e.valid and (o.e.get_recipe() or (o.plan_recipe and prototypes.recipe[o.plan_recipe]))
      if ro then for _, ing in pairs(ro.ingredients) do
        used_by[ing.name] = used_by[ing.name] or {}
        used_by[ing.name][o.e.unit_number] = true
      end end
    end
    local sides = { { 0, -1, defines.direction.south }, { 1, 0, defines.direction.west }, { 0, 1, defines.direction.north }, { -1, 0, defines.direction.east } }
    local rx_target = {}
    for _, n in pairs(run.params.targets or {}) do rx_target[n] = true end
    for _, m in pairs(run.machines) do
      local e = m.e
      local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then
        local ok, err = pcall(function()
          local own = {}
          for _, ing in pairs(r.ingredients) do own[ing.name] = true end
          local function used(name) for u in pairs(used_by[name] or {}) do if u ~= e.unit_number then return true end end return false end
          local items, all, any_used = {}, {}, false
          -- (params.exit_catalyst: a catalyst too, the item the machine also takes, once its input holds what the
          -- inserters put in and its output stands at its limit (a machine reads input and output as one count): its
          -- loop has more then than it can hold. Py science 2's mukmoux pasture gives back a food a craft onto a belt
          -- into its own input; the starters overfilled that loop, the belt stood packed, the pasture full, and the
          -- mukmoux and the skin behind it stopped.)
          local own_amount = {}
          for _, ing in pairs(r.ingredients) do own_amount[ing.name] = ing.amount end
          for _, p in pairs(r.products) do
            if not own[p.name] or (run.params.exit_catalyst and p.type == "item") then
              local amount = p.amount or ((p.amount_min or 0) + (p.amount_max or 0)) / 2
              local c
              if p.type == "item" then
                local stack = prototypes.item[p.name] and prototypes.item[p.name].stack_size or 100
                c = { name = p.name, signal = { type = "item", name = p.name },
                  limit = math.max(1, math.min(math.ceil(relief_limit(e, r) * amount * prob_of(p)), stack - math.ceil(amount) + 1)) }
                -- (A catalyst: its output limit and one craft's worth in the input. A machine whose output stands
                -- at a product's limit takes no more in, so its input does not fill: logistic's mukmoux renderer held
                -- 1 speaker in and 2 out, 3 under the old limit of 4 (a full input and output), took no more caged
                -- mukmoux, and the factory's five cages stood in front of it from hour 3 (the model, seed 2).)
                -- (Only for a pure catalyst, as much back as in: a breeder's own item with a gain (fish in, more fish
                -- out) keeps the full input's worth, its input does fill; with the lower limit py2's exits took
                -- breeding stock, 70.8% where it made 92.8% (the model, seed 1).)
                if own[p.name] then
                  local net = (amount * prob_of(p)) - (own_amount[p.name] or 0)
                  if math.abs(net) < 1e-9 or run.params.exit_catalyst_all then c.limit = c.limit + (own_amount[p.name] or 1)
                  else c.limit = c.limit + relief_limit(e, r) * (own_amount[p.name] or 1) end
                  c.catalyst = true
                end
                items[#items + 1] = c
              else
                for i = 1, (e.fluids_count or 0) do
                  local proto = e.get_fluid_box_prototype(i)
                  if proto and proto.index == nil and proto[1] then proto = proto[1] end
                  local flt = e.get_fluid_filter(i)
                  if proto and proto.production_type == "output" and flt and flt.name == p.name then
                    c = { name = p.name, signal = { type = "fluid", name = p.name }, limit = math.max(1, math.floor(e.get_fluid_capacity(i) - amount) + 1) }
                  end
                end
              end
              if c then c.used = used(p.name); if c.used then any_used = true end; all[#all + 1] = c end
            end
          end
          local jobs = {}
          for _, p in pairs(items) do
            local conds = {}
            if (run.params.void_except or {})[p.name] then
              -- (a loop's carrier stays: params.carrier_kit)
            elseif rx_target[p.name] then
              -- (what the factory is for stays too: the exit at Py science 1's pack machine took 69 packs an hour,
              -- as many as reached the port, whenever its output stood at its limit.)
            elseif not any_used then
              conds[1] = { first_signal = p.signal, comparator = ">=", constant = p.limit }
            else
              for _, q in pairs(all) do
                if q.used and q.name ~= p.name then
                  conds[#conds + 1] = { first_signal = p.signal, comparator = ">=", constant = p.limit, compare_type = "or" }
                  conds[#conds + 1] = { first_signal = q.signal, comparator = "<", constant = q.limit, compare_type = "and" }
                end
              end
            end
            if #conds > 0 then jobs[#jobs + 1] = { p = p, conds = conds } end
          end
          if #jobs == 0 then return end
          rx.machines = rx.machines + 1
          -- The inserter on a free tile against the machine with a free tile behind it for the chest.
          local bb = e.bounding_box
          local x0, y0, x1, y1 = math.floor(bb.left_top.x + 0.5), math.floor(bb.left_top.y + 0.5), math.ceil(bb.right_bottom.x - 0.5) - 1, math.ceil(bb.right_bottom.y - 0.5) - 1
          local ins, chest
          for _, sd in pairs(sides) do
            if ins then break end
            local from, to = (sd[1] ~= 0) and y0 or x0, (sd[1] ~= 0) and y1 or x1
            for k = from, to do
              local ix = sd[1] > 0 and x1 + 1 or sd[1] < 0 and x0 - 1 or k
              local iy = sd[2] > 0 and y1 + 1 or sd[2] < 0 and y0 - 1 or k
              local ip, cp = { ix + 0.5, iy + 0.5 }, { ix + sd[1] + 0.5, iy + sd[2] + 0.5 }
              if surface.can_place_entity { name = "fast-inserter", position = ip, direction = sd[3], force = force }
                  and surface.can_place_entity { name = "infinity-chest", position = cp, force = force }
                  and not on_drop_tile(run, surface, ip[1], ip[2]) and not on_drop_tile(run, surface, cp[1], cp[2]) then
                ins = surface.create_entity { name = "fast-inserter", position = ip, direction = sd[3], force = force }
                if ins and not ins.is_connected_to_electric_network() then ins.destroy(); ins = nil end
                chest = ins and surface.create_entity { name = "infinity-chest", position = cp, force = force }
                if ins and chest then break end
                if ins then ins.destroy(); ins = nil end
              end
            end
          end
          if not (ins and chest) then rx.no_room = rx.no_room + 1; return end
          -- (A plain chest in its place, emptied and counted once a second by relief(): what the exits take, by item
          -- and recipe, is what a real void behind them would have to burn.)
          local cpos = chest.position
          chest.destroy()
          chest = surface.create_entity { name = "steel-chest", position = cpos, force = force }
          run.rx_chests = run.rx_chests or {}
          run.rx_chests[#run.rx_chests + 1] = { e = chest, recipe = r.name }
          rx.inserters = rx.inserters + 1
          local icb = ins.get_or_create_control_behavior()
          ins.use_filters = true
          icb.circuit_set_filters = true
          local cbm = e.get_or_create_control_behavior()
          cbm.circuit_read_contents = true
          pcall(function() cbm.include_in_crafting = (run.params.pull_built or run.params.relief_demand or run.params.circuit) and true or false end)
          local placed = 0
          for _, j in pairs(jobs) do
            local d
            for ring = 1, 6 do
              if d then break end
              for dx = -ring, ring do for dy = -ring, ring do
                if not d and (math.abs(dx) == ring or math.abs(dy) == ring) then
                  for _, dir in pairs({ defines.direction.north, defines.direction.east }) do
                    local pos = { ins.position.x + dx + (dir == defines.direction.east and 0.5 or 0), ins.position.y + dy + (dir == defines.direction.north and 0.5 or 0) }
                    if not d and surface.can_place_entity { name = "decider-combinator", position = pos, direction = dir, force = force } then
                      local c = surface.create_entity { name = "decider-combinator", position = pos, direction = dir, force = force }
                      if c then
                        local inp, outp = c.get_wire_connector(W.combinator_input_red, true), c.get_wire_connector(W.combinator_output_green, true)
                        if c.is_connected_to_electric_network() and inp.can_wire_reach(e.get_wire_connector(W.circuit_red, true)) and outp.can_wire_reach(ins.get_wire_connector(W.circuit_green, true)) then
                          inp.connect_to(e.get_wire_connector(W.circuit_red, true), false)
                          outp.connect_to(ins.get_wire_connector(W.circuit_green, true), false)
                          c.get_or_create_control_behavior().parameters = { conditions = j.conds, outputs = { { signal = j.p.signal, copy_count_from_input = false, constant = 1 } } }
                          d = c
                        else c.destroy() end
                      end
                    end
                  end
                end
              end end
            end
            if d then placed = placed + 1; rx.deciders = rx.deciders + 1 else rx.no_decider = rx.no_decider + 1 end
          end
          if placed == #jobs then run.rx_done[e.unit_number] = true end
        end)
        if not ok then rx.errors[tostring(err)] = (rx.errors[tostring(err)] or 0) + 1 end
      end
    end
  end

  -- params.bp_exits: the blueprint brought its own overflow exits (verify.py --with-built). Their chests are emptied
  -- and counted like those the check builds (found in relief(), once the inserters know their targets).
  if params.bp_exits then run.rx = { machines = 0, inserters = 0, from_blueprint = true }; run.rx_done = {} end

  run.build = {
    blueprint_entities = #bp_entities, ghosts = entity_ghosts, tiles = tiles, revived = revived, failed = failed, modules_inserted = modules,
    power_networks = networks, power_networks_unwired = unwired, entities = counts,
  }
  local speed = params.speed or 1000
  for _, k in pairs(unset) do warnings[#warnings + 1] = "mod setting not applied: " .. k end
  -- params.export_built: the test copy as it now stands, as a blueprint string in script-output: with the overflow
  -- exits (params.relief_exits: inserter, chest, deciders and their wires) and the fluid voids (params.real_voids)
  -- the check built from real parts. fo-check tag --built merges those into the run's own blueprint.
  if params.export_built then
    local ok, err = pcall(function()
      local inv2 = game.create_inventory(1)
      local st = inv2[1]
      st.set_stack({ name = "blueprint" })
      st.create_blueprint { surface = surface, force = force, area = { { -4000, -4000 }, { 4000, 4000 } }, include_entities = true, include_modules = false, include_fuel = false, always_include_tiles = false }
      helpers.write_file("factorio-optimizer-built.txt", st.export_stack())
      inv2.destroy()
    end)
    if not ok then warnings[#warnings + 1] = "export of the built copy failed: " .. tostring(err) end
  end
  run.warmup = math.floor((params.warmup_s or 300) * 60)
  run.measure = math.floor((params.measure_s or 300) * 60)
  run.t0 = game.tick
  run.phase = "warmup"
  storage.run = run
  -- params.export_model: the flow simulator's model of the factory as built (crates/flow-sim), right away.
  if params.export_model then
    local ok, msg = pcall(flow_sim_export, "flow-sim-model.json")
    run.export_result = ok and msg or ("failed: " .. tostring(msg))
  end
  game.speed = speed
  return {
    phase = run.phase, machines = #run.machines, inserters = #run.inserters, belts = #run.belts, sources = #run.sources, export_result = run.export_result,
    sinks = #run.sinks, drains = #run.drains, build = { revived = revived, failed = failed, ghosts = entity_ghosts, tiles = tiles,
    power_networks = networks, power_networks_unwired = unwired, modules_inserted = modules }, warnings = warnings,
  }
end

-- params.relief_demand: what users stand short of, once a second: a machine holding less than a craft's worth of an
-- ingredient marks that item on the belt networks it takes from (and on a machine that hands to it), that fluid on
-- its box's pipe network. In a blueprint: a decider at each user per ingredient, on a wire from the machine, putting
-- a signal of its own for that item and network on a second wire over the poles.
local function relief_demand(run)
  if not run.params.relief_demand or game.tick % 60 ~= 29 then return end
  local items, fluids, direct = {}, {}, {}
  local hands_to = run.hands_to
  if not hands_to then
    hands_to = {}
    for maker, users in pairs(run.hands or {}) do for u in pairs(users) do hands_to[u] = hands_to[u] or {}; hands_to[u][maker] = true end end
    run.hands_to = hands_to
  end
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then
      for _, ing in pairs(r.ingredients) do
        if ing.type == "fluid" then
          for i = 1, (e.fluids_count or 0) do
            local flt = e.get_fluid_filter(i)
            local proto = e.get_fluid_box_prototype(i)
            if proto and proto.index == nil and proto[1] then proto = proto[1] end
            if flt and flt.name == ing.name and proto and proto.production_type ~= "output" then
              local f = e.get_fluid(i)
              if (f and f.amount or 0) < ing.amount then
                fluids[ing.name] = fluids[ing.name] or {}
                for _, seg in pairs(box_segments(e, i)) do fluids[ing.name][seg] = true end
              end
            end
          end
        elseif e.get_item_count(ing.name) < ing.amount then
          items[ing.name] = items[ing.name] or {}
          for net in pairs(run.feeds[e.unit_number] or {}) do items[ing.name][net] = true end
          for maker in pairs(hands_to[e.unit_number] or {}) do direct[maker] = direct[maker] or {}; direct[maker][ing.name] = true end
        end
      end
    end
  end
  run.demand = { items = items, fluids = fluids, direct = direct }
end

-- What a decider combinator wired to a machine would see (params.relief, params.relief_gate): which of its products
-- block it, and whether another product of its that some other machine uses is still leaving. A product blocks at
-- the game's own limit, measured in a sandbox 2026-11-16: a machine stops taking ingredients once five crafts'
-- expected worth of a product lies in its output (one item at a 50% chance: 3), whatever the recipe's speed, and
-- reads "output full" from then on; what it already holds it still crafts. A fluid blocks when a craft's worth no
-- longer fits its box. A catalyst, which comes back into the machine's own input, is neither wanted nor in the way.
local function relief_scan(run, m)
  local e = m.e
  local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
  if not r then return nil end
  if not run.used_by then
    run.used_by = {}
    for _, o in pairs(run.machines) do
      local ro = o.e.valid and (o.e.get_recipe() or (o.plan_recipe and prototypes.recipe[o.plan_recipe]))
      if ro then for _, ing in pairs(ro.ingredients) do
        run.used_by[ing.name] = run.used_by[ing.name] or {}
        run.used_by[ing.name][o.e.unit_number] = true
      end end
    end
  end
  local function used(name)
    for u in pairs(run.used_by[name] or {}) do if u ~= e.unit_number then return true end end
    return false
  end
  -- params.relief_demand: a product still leaving counts as wanted only while a user it can reach stands short of
  -- it. Room in the output alone is no sign of that: on a belt or pipe shared with other makers, room comes from
  -- whatever lets anything out, another maker's relief too (a propene maker with lead plates as input ran at 93 times
  -- its plan and threw the propene away, while the one user of propene and the other user of lead plates stood short).
  local dm = run.params.relief_demand and (run.demand or { items = {}, fluids = {}, direct = {} })
  -- params.relief_main (with params.purpose): only what the machine was planned for counts as wanted (its main
  -- product, or every product the plan uses when the main one leaves as a by-product). A by-product with many users
  -- is always leaving: a propene maker, with water beside the propene, ran for the water at 93 times its plan and
  -- took the lead plates another machine waited for.
  local purpose = run.params.relief_main and (run.params.purpose or {})[r.name]
  local function wanted(p, box)
    if not used(p.name) then return false end
    if purpose and not purpose[p.name] then return false end
    if not dm then return true end
    if p.type == "fluid" then
      local t = dm.fluids[p.name]
      if t then for _, seg in pairs(box_segments(e, box)) do if t[seg] then return true end end end
      return false
    end
    if (dm.direct[e.unit_number] or {})[p.name] then return true end
    local t = dm.items[p.name]
    if t then for net, its in pairs((run.onto or {})[e.unit_number] or {}) do if (its[p.name] or its["*"]) and t[net] then return true end end end
    return false
  end
  local out = e.get_output_inventory()
  local own = {}
  for _, ing in pairs(r.ingredients) do own[ing.name] = true end
  local want, blocking, any_used = false, {}, false
  -- (The limit in crafts: relief_limit. A survey of every machine standing full in three runs, 2026-11-16: two crafts'
  -- worth for a craft of 1.25 s or longer, three at 0.75 to 1 s, five at 0.25 s; and a product whose next craft
  -- would not fit its stack stops the machine whatever the count, 73 flasks at 40 a craft.)
  local mult = relief_limit(e, r)
  local most, most_ratio = nil, 0
  for _, p in pairs(r.products) do
    local amount = p.amount or ((p.amount_min or 0) + (p.amount_max or 0)) / 2
    if not own[p.name] and used(p.name) then any_used = true end
    if own[p.name] then
    elseif p.type == "item" then
      local n = out and out.get_item_count(p.name) or 0
      local expected = amount * prob_of(p)
      local limit = mult * expected
      local stack = prototypes.item[p.name] and prototypes.item[p.name].stack_size or 100
      local b = { p = p, n = n, keep = math.max(0, math.min(math.ceil(limit), stack) - math.max(1, math.ceil(amount))) }
      if expected > 0 and n / expected > most_ratio then most, most_ratio = b, n / expected end
      if n > 0 and (n >= limit or n + amount > stack) then b.keep = math.min(b.keep, math.max(0, stack - 2 * math.ceil(amount))); blocking[#blocking + 1] = b
      elseif wanted(p) then want = true end
    else
      for k = 1, (e.fluids_count or 0) do
        local f = e.get_fluid(k)
        local proto = e.get_fluid_box_prototype(k)
        if proto and proto.index == nil and proto[1] then proto = proto[1] end
        local flt = e.get_fluid_filter(k)
        if proto and proto.production_type == "output" and ((f and f.name == p.name) or (flt and flt.name == p.name)) then
          local cap = e.get_fluid_capacity(k)
          local have = f and f.amount or 0
          if cap - have < amount then blocking[#blocking + 1] = { p = p, k = k, f = f, keep = math.max(0, cap - 2 * amount) }
          elseif wanted(p, k) then want = true end
        end
      end
    end
  end
  -- (A machine none of whose products is used runs to take something away: whatever stops it leaves.)
  if not any_used then want = true end
  -- (Standing full with nothing at its limit by this count: the product it holds most crafts' worth of is the one.)
  if #blocking == 0 and most and most_ratio >= 1 and FULL_OUT_STATUS[e.status] then
    most.keep = math.max(0, math.ceil(most.n - (most.p.amount or 1)))
    blocking[1] = most
  end
  return { r = r, out = out, want = want, blocking = blocking }
end

local function flows(run, counting)
  -- params.input_ports (--input-cap): each raw input belt is given at most its planned rate times a factor, from a
  -- budget that carries over at most a minute's worth, as a mine or a train stop of the planned size would deliver.
  -- Without it the inputs are unlimited, and a factory may run its makers at twice the plan.
  local ip = run.params.input_ports
  if ip and not run.src_rate then
    run.src_rate = true
    for _, s in pairs(run.sources) do
      local best, bd = nil, 3.5
      for _, p in pairs(ip) do
        local d = math.abs(p[1] - s.pos.x) + math.abs(p[2] - s.pos.y)
        local fits = false
        for _, k in pairs(s.keep) do if k.name == p[3] then fits = true end end
        if fits and d <= bd then best, bd = p, d end
      end
      if best then s.rate, s.bud = best[4], 0 end
    end
  end
  for _, s in pairs(run.sources) do
    if s.chest.valid then
      if s.rate then s.bud = math.min(s.bud + s.rate / 60, math.max(5, s.rate * 60)) end
      for _, k in pairs(s.keep) do
        local have = s.inv.get_item_count({ name = k.name, quality = k.quality })
        if have < k.count then
          local want = k.count - have
          if s.rate then want = math.min(want, math.floor(s.bud)) end
          local n = want > 0 and s.inv.insert { name = k.name, quality = k.quality, count = want } or 0
          if s.rate then s.bud = s.bud - n end
          if counting then add(s.items, key(k.name, k.quality), n) end
        end
      end
    end
  end
  local caps = run.params.sink_rates
  local overflow = {}
  for _, n in pairs(run.params.overflow or {}) do overflow[n] = true end
  -- The machines that make each overflow item (furnaces, which choose their recipe as they go, aside).
  if not run.makers then
    run.makers = {}
    for _, m in pairs(run.machines or {}) do
      local r = m.recipe and prototypes.recipe[m.recipe]
      if r then for _, p in pairs(r.products) do
        if overflow[p.name] then run.makers[p.name] = run.makers[p.name] or {}; table.insert(run.makers[p.name], m.e) end
      end end
      -- A burner makes its fuel's burnt result too (Py's ash).
      pcall(function()
        local inv = m.e.get_inventory(defines.inventory.fuel)
        for _, it in pairs(inv and inv.get_contents() or {}) do
          local b = prototypes.item[it.name] and prototypes.item[it.name].burnt_result
          if b and overflow[b.name] then run.makers[b.name] = run.makers[b.name] or {}; table.insert(run.makers[b.name], m.e) end
        end
      end)
    end
  end
  -- A surplus: some maker of the item stands with a full output (an item no machine here is known to make: the belt
  -- backing up decides alone).
  -- Per belt network [net] when known: a maker that drops onto it stands full. Any maker anywhere let every overflow of
  -- the item drain (Py science 2: one coke oven blocked on one belt, and the overflow after the fluidized-coke block
  -- took 2/s of coke while the steel and graphite on other belts had none).
  -- Only a maker that makes something besides the item counts (another product, or the item is what its fuel burns
  -- to): standing full, it would stop that too. One making nothing else just has no more users and should stop; its
  -- overflow open, it ran on and took the inputs others waited for (Py production science: 25/s of nickel plate, coke,
  -- sodium hydroxide, gravel and more went into the blocks' by-product chests while the factory's own users of them
  -- stood short).
  local function full(e, item)
    if not (e.valid and not e.disabled_by_script and (e.status == defines.entity_status.full_output or e.status == defines.entity_status.full_burnt_result_output)) then return false end
    local r = e.get_recipe()
    if not r then return true end
    local n, makes = 0, false
    for _, p in pairs(r.products) do n = n + 1; if p.name == item then makes = true end end
    return n > 1 or not makes
  end
  local function surplus(item, net)
    local ms = run.makers[item]
    if not ms or #ms == 0 then return true end
    local on = false
    if net then
      for _, e in pairs(ms) do
        if e.valid and (run.drops[e.unit_number] or {})[net] then on = true; if full(e, item) then return true end end
      end
    end
    if on then return false end
    for _, e in pairs(ms) do if full(e, item) then return true end end
    return false
  end
  for _, s in pairs(run.sinks) do
    if s.chest.valid and not s.inv.is_empty() then
      for _, it in pairs(s.inv.get_contents()) do
        local k = key(it.name, it.quality)
        local n = it.count
        if caps and caps[k] and not (run.relief_mode and s.overflow) then
          run.budget = run.budget or {}
          local b = run.budget[k] or 0
          n = math.min(n, math.floor(b))
          run.budget[k] = b - n
        end
        if n > 0 then
          if counting then add(s.items, k, n) end
          if run.params.history_s then
            run.out_all = run.out_all or {}
            add(run.out_all, k, n)
          end
          s.inv.remove { name = it.name, quality = it.quality, count = n }
        end
      end
      if caps and not (run.relief_mode and s.overflow) then s.gate.disabled_by_script = s.inv.get_item_count() >= 20 end
    end
    -- An overflow (params.overflow: items the factory also uses) takes only while the belt into its loader is
    -- backed up and a maker of the item stands full: the factory's own users always take first, however fast they
    -- run, and a belt that runs on past its users to the edge fills up as their buffer instead of draining what
    -- passed them (Py science 2's stone-brick ring, which nothing adds to, starved that way).
    if run.params.relief_built and s.gate.valid and not s.mixed and s.overflow then
      -- (Built: the belt before the port is the gate, on its wire. The port itself takes whatever comes; one no maker
      -- can open, or whose belt no wire reached, stays shut.)
      s.gate.disabled_by_script = s.dead_end or false
      local b = s.wired and game.tick % 60 == 11 and sink_belt(s)
      if b and b.valid then pcall(function() if not b.get_control_behavior().disabled then s.open_s = (s.open_s or 0) + 1 end end) end
    elseif run.params.relief_gate and s.gate.valid and not s.mixed and s.overflow then
      -- params.relief_gate: the overflow port of an item the factory uses is a gate on a wire from the makers on its
      -- belt. Open while one of them has a product at its limit that this belt has carried and another used product
      -- of its still leaving (relief_scan: what a decider at the machine reads); shut otherwise, whatever the belt
      -- holds. Nothing is taken at the machine: surplus leaves through the ports the layout has.
      local b = sink_belt(s)
      local net = game.tick % 30 == 7 and b and b.valid and run.net_of and run.net_of[b.unit_number]
      if net then
        if not s.makers then
          s.makers = {}
          for _, m in pairs(run.machines) do
            if m.e.valid and (run.drops[m.e.unit_number] or {})[net] then s.makers[#s.makers + 1] = m end
          end
        end
        local open = false
        for _, m in pairs(s.makers) do
          if m.e.valid then
            local ok, sc = pcall(relief_scan, run, m)
            if ok and sc and sc.want then
              local items = (run.onto[m.e.unit_number] or {})[net] or {}
              for _, bl in pairs(sc.blocking) do
                if not bl.k and (items[bl.p.name] or items["*"]) then open = true end
              end
            elseif not ok then run.relief_errors = run.relief_errors or {}; run.relief_errors[tostring(sc)] = (run.relief_errors[tostring(sc)] or 0) + 1 end
          end
        end
        s.gate.disabled_by_script = not open
        if open then s.open_s = (s.open_s or 0) + 0.5 end
      end
    elseif next(overflow) and s.gate.valid and not s.mixed then
      local b = sink_belt(s)
      if b and b.valid then
        local mine, full, extra = false, false, false
        for i = 1, 2 do
          local ok, line = pcall(function() return b.get_transport_line(i) end)
          if ok and line then
            local net = run.net_of and run.net_of[b.unit_number]
            for _, it in pairs(line.get_contents()) do
              if overflow[it.name] then
                mine = true
                -- (--flow: not while a machine on this network waits for it: a by-product its own chain needs stays for it)
                local waits = run.params.flow and run.short and net and run.short.net[it.name] and run.short.net[it.name][net]
                if surplus(it.name, net) and not waits then extra = true end
              end
            end
            if line.get_item_count() >= 3 then full = true end
          end
        end
        -- Backed up along its own chain: the 8 belts before the loader (or all of a shorter chain) hold items on a lane
        -- (2 or more: a curve's inner lane holds fewer). A maker standing full somewhere is no sign this chain has more
        -- than its users take (Py logistic science's barrels left by one chain's overflow while fillers on other chains
        -- had none).
        local function backed_up()
          local cur, n = b, 0
          while cur and cur.valid and n < 8 do
            local lane_full = false
            for i = 1, 2 do
              local ok, line = pcall(function() return cur.get_transport_line(i) end)
              if ok and line and line.get_item_count() >= 2 then lane_full = true end
            end
            if not lane_full then return false end
            n = n + 1
            local nxt = ((cur.belt_neighbours or {}).inputs or {})[1]
            if not nxt and cur.type == "underground-belt" and cur.belt_to_ground_type == "output" then nxt = cur.underground_belt_neighbour end
            if not nxt then return true end
            cur = nxt
          end
          return true
        end
        if (mine or s.overflow) and not s.target then
          s.overflow = true
          if run.params.dead_end or not (full and extra and backed_up()) then s.gate.disabled_by_script = true elseif not (caps and s.inv.get_item_count() >= 20) then s.gate.disabled_by_script = false end
        end
      end
    end
  end
  if caps then
    run.budget = run.budget or {}
    -- At most a second's worth (5 items for slow outputs) carried over, so the measured rate is the planned one
    -- when the factory keeps up, not the plan plus a stored-up burst.
    for k, r in pairs(caps) do run.budget[k] = math.min((run.budget[k] or 0) + r / 60, math.max(5, r)) end
  end
  for _, d in pairs(run.drains) do
    if d.e.valid then
      local ok, f = pcall(function() return d.e.get_fluid_segment_fluid(1) end)
      if ok then
        if f and f.amount > 0 then
          if counting then d.amount = d.amount + f.amount end
          d.e.clear_fluid_segment_fluid(1)
        end
      else
        f = d.e.get_fluid(1)
        if f and f.amount > 0 then
          if counting then d.amount = d.amount + f.amount end
          d.e.clear_fluid(1)
        end
      end
    end
  end
end

local function begin_measure(run)
  run.phase = "measure"
  run.m0 = game.tick
  for _, b in pairs(run.real_voids and run.real_voids.built or {}) do if b.e.valid then b.c0 = b.e.products_finished end end
  for _, m in pairs(run.machines) do if m.e.valid then m.start = m.e.products_finished end end
  -- Rocket parts built so far: finished rockets times the parts each takes, plus the parts of the one being built.
  for _, s in pairs(run.silos or {}) do
    if s.e.valid then s.req = s.e.prototype.rocket_parts_required or 1; s.p0 = s.e.products_finished * s.req + s.e.rocket_parts end
  end
  for _, b in pairs(run.belts) do if b.e.valid then b.key = belt_key(b.e) end end
end

local function sample(run)
  for _, m in pairs(run.machines) do
    if m.e.valid then add(m.statuses, STATUS[m.e.status] or "none", 1) end
  end
  for _, i in pairs(run.inserters) do
    local e = i.e
    if e.valid then
      local p = e.held_stack_position
      if not e.held_stack.valid_for_read then i.held_all = false end
      if i.p then
        if math.abs(p.x - i.p.x) > 0.01 or math.abs(p.y - i.p.y) > 0.01 then i.moved = true end
      else
        i.p = { x = p.x, y = p.y }
      end
      i.samples = i.samples + 1
      i.status = STATUS[e.status]
      if e.status == defines.entity_status.working then i.worked = true end
    end
  end
end

local function most(t)
  local best, n = nil, -1
  for k, v in pairs(t) do if v > n then best, n = k, v end end
  return best
end

-- Where every item is when the run ends (report "where"): on belts, in chests by kind, in inserters' hands, with robots,
-- in machines. Fourteen reduced tin were made in a 60-hour run and five could be found in the report.
local function where_is(run)
  local out = {}
  local function put(kind, name, n)
    if n and n > 0 then out[name] = out[name] or {}; out[name][kind] = (out[name][kind] or 0) + n end
  end
  local function contents(kind, inv)
    if not inv then return end
    for k, c in pairs(inv.get_contents()) do
      put(kind, type(c) == "table" and c.name or k, type(c) == "table" and c.count or c)
    end
  end
  local ok, err = pcall(function()
    local sf = run.surface
    for _, e in pairs(sf.find_entities_filtered { type = { "transport-belt", "underground-belt", "splitter", "loader", "loader-1x1" } }) do
      for i = 1, e.get_max_transport_line_index() do
        for _, c in pairs(e.get_transport_line(i).get_contents()) do put("belt", c.name, c.count) end
      end
    end
    local sink = {}
    for _, s in pairs(run.sinks or {}) do if s.chest.valid then sink[s.chest.unit_number] = true end end
    for _, e in pairs(sf.find_entities_filtered { type = { "container", "logistic-container" } }) do
      local kind = sink[e.unit_number] and "sink" or (e.type == "logistic-container" and (e.prototype.logistic_mode or "chest")) or "chest"
      contents(kind, e.get_inventory(defines.inventory.chest))
    end
    for _, e in pairs(sf.find_entities_filtered { type = "inserter" }) do
      local h = e.held_stack
      if h.valid_for_read then put("hand", h.name, h.count) end
    end
    for _, e in pairs(sf.find_entities_filtered { type = { "logistic-robot", "construction-robot" } }) do
      contents("robot", e.get_inventory(defines.inventory.robot_cargo))
    end
    for _, m in pairs(run.machines or {}) do
      local e = m.e
      if e.valid then
        pcall(function() contents("machine_in", e.get_inventory(defines.inventory.crafter_input or defines.inventory.assembling_machine_input)) end)
        pcall(function() contents("machine_out", e.get_output_inventory()) end)
      end
    end
  end)
  if not ok then out["error"] = { [tostring(err)] = 1 } end
  return out
end

local function finish(run)
  local secs = (game.tick - run.m0) / 60
  local report = {
    measured_s = secs, warmup_s = run.warmup / 60, tick = game.tick, build = run.build, warnings = run.warnings,
    machines = {}, outputs = {}, inputs = {}, fluid_outputs = {}, stuck_inserters = {}, idle_inserters = 0, stuck_belts = {},
    inserters = #run.inserters, belts = #run.belts, fed = run.fed, fed_measure = run.fed_measure, bootstrapped = run.bootstrapped, bootstrapped_measure = run.bootstrapped_measure, carrier_base = run.carrier_base, debug = run.debug,
    belt_hold = run.bh, learned_recipes = run.learned, loop_held_s = run.loop_held_s, loop_gates = run.loop_gates, self_exits = run.se, ground_back = run.ground_back, ground_lost = run.ground_lost, place_chests = run.place_chest_count, disposal_held_s = run.disposal_held_s, cap_filled_s = run.cap_filled,
    reserve = run.rs and (function()
      local o = { gates = #run.rs.gates, built = run.rs.built, at_pickup = run.rs.at_pickup, skipped = run.rs.skipped, why = run.rs.why, err = run.rs.err, by_item = {} }
      for _, g in pairs(run.rs.gates) do if not g.dead then o.by_item[g.item] = (o.by_item[g.item] or 0) + 1 end end
      return o end)() or nil,
    out_share = run.os and (function()
      local o = { held_s = run.os.held_s, groups = {} }
      for _, g in pairs(run.os.groups) do
        local nets = {}
        for net, t in pairs(g.nets) do nets[#nets + 1] = { net = net, share = t.share, moved = t.sum or t.moved, held_s = t.held_s or 0, wait_s = t.wait_s, inserters = #t.ins } end
        o.groups[#o.groups + 1] = { recipe = g.recipe, item = g.item, nets = nets }
      end
      return o end)() or nil,
    real_voids = run.real_voids and (function()
      local o = { no_room = run.real_voids.no_room, failed = run.real_voids.failed, no_void = run.real_voids.no_void, built = {} }
      for _, b in pairs(run.real_voids.built) do
        if b.e.valid then
          local c = b.e.products_finished
          o.built[#o.built + 1] = { fluid = b.fluid, building = b.e.name, x = b.pos.x, y = b.pos.y, was = b.was, voided = c * b.amount, voided_measure = (c - (b.c0 or 0)) * b.amount }
        end
      end
      return o end)() or nil,
    seeded = run.seeded, seeded_measure = run.seeded_measure, where = where_is(run),
    sink_temperatures = run.sink_temps,
    provider_level = run.pv_outs and (function()
      local n, closed, secs = 0, 0, 0
      local items = {}
      for _, o in pairs(run.pv_outs) do
        n = n + 1
        secs = secs + o.closed_s
        if o.closed_s > 0 then closed = closed + 1 end
        items[o.item] = (items[o.item] or 0) + o.closed_s
      end
      return { exits = n, closed = closed, closed_s = secs, by_item = items }
    end)() or nil,
    overflow_last = run.ov_outs and (function() local n, opened, secs_open = 0, 0, 0
      for _, o in pairs(run.ov_outs) do n = n + 1; if o.open_s > 0 then opened = opened + 1; secs_open = secs_open + o.open_s end end
      return { exits = n, opened = opened, open_s = secs_open } end)() or nil,
    voided = run.voided, voided_measure = run.voided_measure, voided_by = run.voided_by, relief_built = run.rb, relief_exits = run.rx, loop_valves = run.lv, duty_clocks = run.duty_clocks, relief_fluid_ports = run.rgates and (function() local o = {}
      for _, g in pairs(run.rgates) do if g.e.valid then o[#o + 1] = { fluid = g.filter.name, x = bp_pos(run, g.e.position).x, y = bp_pos(run, g.e.position).y, open_s = g.open_s or 0, out = g.out, out_measure = g.out_measure, makers = g.makers and #g.makers or nil, no_segment = g.no_segment } end end
      return o end)() or nil, relieved = run.relieved, relieved_measure = run.relieved_measure, relieved_by = run.relieved_by, relief_errors = run.relief_errors, void_kept = run.void_kept, moved = run.moved, moved_measure = run.moved_measure, stored = run.store, stored_fluids = run.fstore, timeline = run.timeline, history = run.history, orphan_s = run.orphan_s,
    pumped = run.pumped, pumped_measure = run.pumped_measure,
    fluid_gates = run.fgates and (function() local o = {}
      for _, g in pairs(run.fgates) do if g.e.valid then o[#o + 1] = { fluid = g.filter.name, x = bp_pos(run, g.e.position).x, y = bp_pos(run, g.e.position).y, open_s = g.opened or 0,
        seg = g.seg, push_s = g.push_s or 0, short_s = g.short_s or 0 } end end
      return o end)() or nil,
    research = { inserter_stack_size_bonus = game.forces.player.inserter_stack_size_bonus,
                 bulk_inserter_capacity_bonus = game.forces.player.bulk_inserter_capacity_bonus,
                 belt_stack_size_bonus = game.forces.player.belt_stack_size_bonus },
  }
  for _, m in pairs(run.machines) do
    local e = m.e
    if e.valid then
      local crafts = e.products_finished - (m.start or 0)
      local recipe = e.get_recipe()
      if not recipe and e.type == "furnace" and e.previous_recipe then recipe = e.previous_recipe.name end
      report.machines[#report.machines + 1] = {
        name = m.name, recipe = str(recipe) or m.recipe or "", x = m.pos.x, y = m.pos.y, status = STATUS[e.status], usual_status = most(m.statuses),
        statuses = m.statuses, crafts = crafts, crafts_per_min = crafts / secs * 60, progress = e.crafting_progress,
        voided = m.voided,
        products_finished = e.products_finished, speed = e.crafting_speed,
        -- The belt networks its inserters take from and drop onto (see run.net_of).
        feeds = (function() local o = {}; for n in pairs((run.feeds or {})[e.unit_number] or {}) do o[#o + 1] = n end; return o end)(),
        drops = (function() local o = {}; for n in pairs((run.drops or {})[e.unit_number] or {}) do o[#o + 1] = n end; return o end)(),
        input = (function() local inv = e.get_inventory(defines.inventory.crafter_input); local o = {}
          if inv then for _, it in pairs(inv.get_contents()) do o[it.name] = it.count end end; return o end)(),
        output = (function() local inv = e.get_inventory(defines.inventory.crafter_output); local o = {}
          if inv then for _, it in pairs(inv.get_contents()) do o[it.name] = it.count end end; return o end)(),
        -- Each fluid box: input or output, what it holds (or is filtered to), how much, how hot.
        fluids = (function() local o = {}
          pcall(function()
            for k = 1, (e.fluids_count or 0) do
              local proto = e.get_fluid_box_prototype(k)
              if proto and proto.index == nil and proto[1] then proto = proto[1] end
              local f = e.get_fluid(k); local flt = e.get_fluid_filter(k)
              -- Where the game puts the box's pipe connections (the tile a pipe must be on), and whether one is there.
              local conns = {}
              local okc, errc = pcall(function()
                for _, c in pairs(e.get_fluid_box_pipe_connections(k)) do
                  local at = c.target_position or c.position
                  if at then
                    local tp = bp_pos(run, at)
                    conns[#conns + 1] = { x = tp.x, y = tp.y, linked = c.target ~= nil, type = c.connection_type, flow = c.flow_direction }
                  end
                end
              end)
              if not okc then conns = { { error = tostring(errc) } } end
              -- (The pipe network the box belongs to, when the game says: flow control's fluid demand goes by it.)
              local okg, seg = pcall(function() return e.has_fluid_segment(k) and e.get_fluid_segment_id(k) or nil end)
              o[#o + 1] = { io = proto and proto.production_type or "?", name = (f and f.name) or (flt and flt.name) or nil,
                amount = f and f.amount or 0, temperature = f and f.temperature or nil, conns = conns,
                seg = okg and seg or nil, seg_error = (not okg) and tostring(seg) or nil }
            end
          end)
          return o end)(),
      }
    end
  end
  for _, s in pairs(run.sinks) do
    local rates = {}
    for k, v in pairs(s.items) do rates[k] = v / secs end
    local b = s.gate.valid and sink_belt(s)
    report.outputs[#report.outputs + 1] = { x = s.pos.x, y = s.pos.y, per_s = rates, net = b and (run.net_of or {})[b.unit_number] or nil,
      overflow = s.overflow or nil, mixed = s.mixed or nil, ["local"] = s["local"] or nil, open_s = s.open_s }
  end
  for _, s in pairs(run.sources) do
    local rates = {}
    for k, v in pairs(s.items) do rates[k] = v / secs end
    for _, k in pairs(s.keep) do rates[key(k.name, k.quality)] = rates[key(k.name, k.quality)] or 0 end
    local b = s.loader and s.loader.valid and ((s.loader.belt_neighbours or {}).outputs or {})[1]
    report.inputs[#report.inputs + 1] = { x = s.pos.x, y = s.pos.y, per_s = rates, net = b and (run.net_of or {})[b.unit_number] or nil }
  end
  for _, d in pairs(run.drains) do
    report.fluid_outputs[#report.fluid_outputs + 1] = { x = d.pos.x, y = d.pos.y, fluid = d.fluid, per_s = d.amount / secs }
  end
  for _, i in pairs(run.inserters) do
    if i.e.valid and i.samples > 1 and not i.moved and not i.worked then
      if i.held_all then
        local h = i.e.held_stack
        local p = bp_pos(run, i.e.position)
        -- Machine to machine (direct insertion) into a machine that is not short of anything: it waits because the
        -- consumer holds enough, as it should when the producer is faster than the consumer needs.
        local dt, pt = i.e.drop_target, i.e.pickup_target
        local crafting = { ["assembling-machine"] = true, ["furnace"] = true }
        local waiting = dt ~= nil and pt ~= nil and crafting[dt.type] == true and crafting[pt.type] == true
          and dt.status ~= defines.entity_status.item_ingredient_shortage
        -- Waiting for room where it drops (a backed-up belt: outputs are taken at their planned rate, so surplus
        -- backs up by design).
        if i.e.status == defines.entity_status.waiting_for_space_in_destination then waiting = true end
        report.stuck_inserters[#report.stuck_inserters + 1] = { name = i.e.name, x = p.x, y = p.y, status = i.status,
          holding = h.valid_for_read and h.name or nil, drop_target = dt and dt.name or nil, waiting = waiting }
      else
        report.idle_inserters = report.idle_inserters + 1
      end
    end
  end
  for _, b in pairs(run.belts) do
    if b.e.valid and b.key and b.key == belt_key(b.e) then
      local p = bp_pos(run, b.e.position)
      report.stuck_belts[#report.stuck_belts + 1] = { name = b.e.name, x = p.x, y = p.y, items = belt_items(b.e) }
    end
  end
  if run.params.dump then
  report.dump_belts = {}
  for _, b in pairs(run.belts) do
    if b.e.valid then
      local p = bp_pos(run, b.e.position)
      local lanes = {}
      for i = 1, b.e.get_max_transport_line_index() do
        local o = {}
        for _, it in pairs(b.e.get_transport_line(i).get_contents()) do o[it.name] = it.count end
        lanes[i] = o
      end
      report.dump_belts[#report.dump_belts + 1] = { n = b.e.name, x = p.x, y = p.y, d = b.e.direction, t = b.e.type == "underground-belt" and b.e.belt_to_ground_type or nil, lanes = lanes,
        net = (run.net_of or {})[b.e.unit_number] }
    end
  end
  report.dump_pipes = {}
  local okp, errp = pcall(function()
  for _, e in pairs(run.surface.find_entities_filtered { type = { "pipe", "pipe-to-ground", "storage-tank" } }) do
    local f = e.get_fluid(1)
    if f then
      local p = bp_pos(run, e.position)
      local seg = 0
      pcall(function() seg = e.get_fluid_segment_fluid(1).amount end)
      local nb = nil
      pcall(function()
        local names = {}
        for _, group in pairs(e.neighbours or {}) do
          if type(group) == "table" then
            for _, o in pairs(group) do if type(o) == "userdata" and o.valid then names[#names + 1] = o.name end end
          end
        end
        nb = table.concat(names, ",")
      end)
      report.dump_pipes[#report.dump_pipes + 1] = { x = p.x, y = p.y, n = e.name, f = f.name, a = f.amount, seg = seg, nb = nb }
    end
  end
    for _, m in pairs(run.machines) do
      if m.e.valid and (m.recipe == "heavy-oil-cracking" or m.recipe == "lubricant" or #run.machines <= 40 or
          m.e.status == defines.entity_status.fluid_ingredient_shortage) then
        local cb = m.e.get_control_behavior()
        local info = { x = m.pos.x, y = m.pos.y, n = m.recipe, status = STATUS[m.e.status] }
        if cb then
          info.enable = tostring(cb.circuit_enable_disable)
          pcall(function() info.cond = serpent.line(cb.circuit_condition) end)
        end
        pcall(function() info.sig = m.e.get_signal({ type = "fluid", name = "heavy-oil" }, defines.wire_connector_id.circuit_red) end)
        local okf, errf = pcall(function() local fb = {}; for i = 1, #m.e.fluidbox do local f = m.e.fluidbox[i]; fb[i] = f and (f.name .. "=" .. f.amount) or "-" end; info.fb = fb end)
        if not okf then info.fberr = tostring(errf) end
        -- Per fluid box: the fluid the recipe gave it (filter) and what it touches, to check connections against the plan.
        pcall(function()
          local ff = {}
          for i = 1, #m.e.fluidbox do
            local f = m.e.fluidbox.get_filter(i)
            local cs = {}
            for _, c in pairs(m.e.fluidbox.get_pipe_connections(i) or {}) do
              cs[#cs + 1] = string.format("%s(%.1f,%.1f)%s", c.flow_direction or "?", c.target_position and c.target_position.x or 0, c.target_position and c.target_position.y or 0, c.target and "+" or "")
            end
            ff[i] = (f and f.name or "-") .. " " .. table.concat(cs, " ")
          end
          info.filters = ff
        end)
        if not info.filters then
          -- 2.1 renamed parts of the fluid box API: which of these names exist, and what they give.
          local have = {}
          for _, k in pairs({ "fluidbox", "fluidboxes", "fluids_count", "get_fluid", "get_fluid_count", "get_fluidbox", "get_pipe_connections",
                              "get_fluid_filter", "get_fluidbox_filter", "get_fluid_contents", "fluid_contents", "get_fluid_segment_fluid" }) do
            local ok, v = pcall(function() return m.e[k] end)
            if ok and v ~= nil then have[#have + 1] = k .. ":" .. type(v) end
          end
          info.api = table.concat(have, " ")
          local got = {}
          for i = 1, (m.e.fluids_count or 0) do
            local okg, f = pcall(function() return m.e.get_fluid(i) end)
            local okf2, flt = pcall(function() return m.e.get_fluid_filter(i) end)
            got[i] = (okg and f and (f.name .. "=" .. f.amount) or (okg and "-" or "err:" .. tostring(f))) .. "/" .. (okf2 and (flt and (flt.name or serpent.line(flt)) or "nofilter") or ("err:" .. tostring(flt)))
          end
          info.get_fluid = table.concat(got, " ")
          pcall(function() info.fluids_count = m.e.fluids_count end)
        end
        report.dump_pipes[#report.dump_pipes + 1] = info
      end
    end
  end)
  if not okp then report.dump_pipes_error = tostring(errp) end
  report.dump_inserters = {}
  for _, i in pairs(run.inserters) do
    local e = i.e
    if e.valid then
      local p = bp_pos(run, e.position)
      local pp = bp_pos(run, e.pickup_position); local dp = bp_pos(run, e.drop_position)
      local h = e.held_stack
      report.dump_inserters[#report.dump_inserters + 1] = { n = e.name, x = p.x, y = p.y, px = pp.x, py = pp.y, dx = dp.x, dy = dp.y,
        s = STATUS[e.status], h = h.valid_for_read and h.name or nil, moved = i.moved, worked = i.worked }
    end
  end
  end
  -- Robot links (blocks.bot_links): the logistic networks, their robots, and what the provider and requester chests hold.
  local okb, errb = pcall(function()
    local surface = run.surface
    local nets, robots, idle, charging = {}, 0, 0, 0
    for _, r in pairs(surface.find_entities_filtered { type = "roboport" }) do
      local n = r.logistic_network
      if n and not nets[n.network_id] then
        nets[n.network_id] = true
        robots = robots + n.all_logistic_robots; idle = idle + n.available_logistic_robots
      end
    end
    local count = 0; for _ in pairs(nets) do count = count + 1 end
    local req, reqEmpty, prov, provItems, unnetworked = 0, 0, 0, 0, 0
    local byItem = {}
    for _, c in pairs(surface.find_entities_filtered { type = "logistic-container" }) do
      local inv = c.get_inventory(defines.inventory.chest)
      local n = inv and inv.get_item_count() or 0
      if c.prototype.logistic_mode == "requester" then
        req = req + 1; if n == 0 then reqEmpty = reqEmpty + 1 end
      else
        prov = prov + 1; provItems = provItems + n
        for _, it in pairs(inv and inv.get_contents() or {}) do byItem[it.name] = (byItem[it.name] or 0) + it.count end
      end
      if not c.logistic_network then unnetworked = unnetworked + 1 end
    end
    -- A few empty requesters: what they ask for, and what the network has of it.
    local samples = {}
    for _, c in pairs(surface.find_entities_filtered { type = "logistic-container" }) do
      if #samples >= 6 then break end
      local inv = c.get_inventory(defines.inventory.chest)
      if c.prototype.logistic_mode == "requester" and inv and inv.get_item_count() == 0 then
        local asks = {}
        local okp, pt = pcall(function() return c.get_requester_point() end)
        if okp and pt then
          for _, sec in pairs(pt.sections or {}) do
            for _, f in pairs(sec.filters or {}) do
              if f.value then
                local name = type(f.value) == "table" and f.value.name or f.value
                local n = c.logistic_network
                asks[#asks + 1] = { item = name, min = f.min, in_network = n and n.get_item_count(name) or -1, active = sec.active }
              end
            end
          end
          samples[#samples + 1] = { x = bp_pos(run, c.position).x, y = bp_pos(run, c.position).y, enabled = pt.enabled, asks = asks,
            targeted = pt.targeted_items_deliver and table_size(pt.targeted_items_deliver) or nil }
        else
          samples[#samples + 1] = { x = bp_pos(run, c.position).x, y = bp_pos(run, c.position).y, error = tostring(pt) }
        end
      end
    end
    if count > 0 or req > 0 then
      report.bots = { networks = count, robots = robots, robots_idle = idle, requesters = req, requesters_empty = reqEmpty, robot = run.robot,
        providers = prov, items_in_providers = provItems, chests_outside_networks = unnetworked, empty_requesters = samples,
        requests_mapped = run.req_mapped, requests_set = run.req_set, request_error = run.req_err, request_trip_max_s = run.req_trip_max,
        provider_items = byItem }
    end
  end)
  if not okb then report.bots_error = tostring(errb) end
  report.silos = {}
  for _, s in pairs(run.silos or {}) do
    if s.e.valid then report.silos[#report.silos + 1] = { x = bp_pos(run, s.e.position).x, y = bp_pos(run, s.e.position).y, launches = s.launches, failed_launches = s.failed, status = s.e.rocket_silo_status,
      parts_required = s.req, parts = s.e.products_finished * (s.req or 1) + s.e.rocket_parts - (s.p0 or 0) } end
  end
  helpers.write_file(REPORT, helpers.table_to_json(report))
  run.phase = "done"
  game.speed = 1
  log("factorio-optimizer-verify: wrote " .. REPORT)
end

-- params.feed_short: every machine standing short of an ingredient gets it (as a warm start does: two crafts' worth),
-- and what was put in is counted per item (run.fed; run.fed_measure while measuring). With supply never short, what
-- still stands is the layout's own fault (an output with no way out, an inserter missing); what had to be fed shows
-- where the factory's own supply falls short, without everything behind it starving too.
local FEED_SHORT = { [defines.entity_status.no_ingredients] = true, [defines.entity_status.item_ingredient_shortage] = true,
  [defines.entity_status.fluid_ingredient_shortage] = true }
local function feed_temperature(run, ing)
  local cands = {}
  for _, t in pairs((run.params.seed_temps or {})[ing.name] or {}) do cands[#cands + 1] = t end
  cands[#cands + 1] = prototypes.fluid[ing.name].default_temperature
  for _, c in ipairs(cands) do
    if (ing.minimum_temperature == nil or c >= ing.minimum_temperature) and (ing.maximum_temperature == nil or c <= ing.maximum_temperature) then return c end
  end
  return ing.minimum_temperature or cands[1]
end

-- "full": as much as a warm start gives, whenever short (does the layout work with supply never short?). "plan": each
-- machine at most its planned use (params.feed_rates, per second, from two crafts' worth at the start), so what was fed
-- is what the factory's own supply left short of the plan.
local function feed_short(run)
  local mode = run.params.feed_short
  if not mode or game.tick % 60 ~= 0 then return end
  -- params.feed_stop: feeding ends that many game seconds in (a bootstrap, as a player fills a new factory's loops by
  -- hand); measured after it, the factory shows whether it keeps itself going.
  if run.params.feed_stop and (game.tick - run.t0) / 60 >= run.params.feed_stop then return end
  run.fed = run.fed or {}
  run.fed_measure = run.fed_measure or {}
  local function record(ing, d)
    local k = ing.type == "item" and ing.name or ("[" .. ing.name .. "]")
    run.fed[k] = (run.fed[k] or 0) + d
    if run.phase == "measure" then run.fed_measure[k] = (run.fed_measure[k] or 0) + d end
  end
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then pcall(function()
      local function count(ing) return ing.type == "item" and held(e, ing.name) or (e.get_fluid_count(ing.name) or 0) end
      if mode == "full" then
        if not FEED_SHORT[e.status] then return end
        local before = {}
        for _, ing in pairs(r.ingredients) do before[ing.name] = count(ing) end
        warm_start(run, e, r)
        for _, ing in pairs(r.ingredients) do local d = count(ing) - before[ing.name]; if d > 0 then record(ing, d) end end
        return
      end
      local rates = (run.params.feed_rates or {})[r.name] or {}
      m.fb = m.fb or {}
      for _, ing in pairs(r.ingredients) do
        local rate = rates[ing.name] or 0
        m.fb[ing.name] = math.min((m.fb[ing.name] or ing.amount * 2) + rate, math.max(ing.amount * 2, rate * 60))
      end
      -- Only a machine standing short for a while: 10 s, or two of its planned crafts' time (between deliveries a
      -- machine waits as a matter of course, and feeding it then took the belts' place: raw ore-quartz, which the edge
      -- brings without limit, came out fed at 100% of its use).
      if not FEED_SHORT[e.status] then m.short_s = 0; return end
      m.short_s = (m.short_s or 0) + 1
      local c = (run.params.feed_crafts or {})[r.name]
      if m.short_s < math.max(10, c and c > 0 and 2 / c or 10) then return end
      m.short_s = 0
      -- Only what it lacks for a craft (topping up every ingredient counted those it had plenty of as fed).
      -- (params.feed_items: only those, to find which few the factory needs help with.)
      local only = run.params.feed_items
      for _, ing in pairs(r.ingredients) do
        local give = count(ing) < ing.amount and math.min(ing.amount * 2 - count(ing), m.fb[ing.name]) or 0
        if only and not only[ing.name] then give = 0 end
        if ing.type == "item" then give = math.floor(give) end
        if give > 0 then
          local done = ing.type == "item" and e.insert { name = ing.name, count = give }
            or e.insert_fluid { name = ing.name, amount = give, temperature = feed_temperature(run, ing) }
          if done and done > 0 then m.fb[ing.name] = m.fb[ing.name] - done; record(ing, done) end
        end
      end
    end) end
  end
end

-- params.virtual_bots, a helper: items travel as through one robot network with a chest at every machine. Once a
-- second a machine holding less than a craft's worth of an item ingredient gets up to two crafts' worth out of other
-- machines' output inventories (their products and burnt fuel), first come first served; a burner without fuel
-- likewise. Nothing is made up: what is given is taken from where it lies. With params.belt_pull the machines'
-- output inserters then stand (only targets leave by belt), so belts carry the raw inputs alone and pipes the fluids.
-- The plan-level model has one stock per item that every maker fills and every user draws from, and under it the
-- metered plans with margins hold; belts are not that (a metered maker's output is not shared out along them). This
-- puts the question to the real machines: do they hold once items reach whoever needs them?
local function virtual_bots(run)
  if not run.params.virtual_bots or game.tick % 60 ~= 0 then return end
  local stock = {}
  local function add(name, inv, n)
    if n > 0 then local l = stock[name] or {}; l[#l + 1] = { inv = inv, n = n }; stock[name] = l end
  end
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then pcall(function()
      local out = e.get_output_inventory()
      if out then
        for _, p in pairs(r.products) do
          if p.type == "item" then add(p.name, out, out.get_item_count(p.name)) end
        end
      end
      local burnt = e.get_burnt_result_inventory()
      if burnt then
        for k, c in pairs(burnt.get_contents()) do
          local name = type(c) == "table" and c.name or k
          add(name, burnt, type(c) == "table" and c.count or c)
        end
      end
    end) end
  end
  -- What a machine stands full of goes to the network's storage, as an active provider chest would send it, and
  -- users draw from the storage first: carriers (params.void_except: cages, barrels, bricks) without limit, anything
  -- else up to params.vb_caps (two hours of its planned use, say). Past that the virtual sinks delete it. Without a
  -- stock the only buffer is a machine's own output, a few crafts, and a loop lives hand to mouth: Py chemical
  -- science ran its fertilizer and seaweed loop for 28 primed hours and lost it within four once priming ended.
  run.store = run.store or {}
  local caps = run.params.vb_caps
  for _, m in pairs(run.machines) do
    local e = m.e
    if e.valid and not e.disabled_by_script and (e.status == defines.entity_status.full_output or e.status == defines.entity_status.waiting_for_space_in_destination) then
      local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
      local out = r and e.get_output_inventory()
      if out then
        for _, p in pairs(r.products) do
          if p.type == "item" then
            local n = out.get_item_count(p.name)
            local room = n
            if not (run.params.void_except or {})[p.name] then
              room = caps and math.max(0, math.floor((caps[p.name] or 0) - (run.store[p.name] or 0))) or 0
            end
            local d = math.min(n, room)
            if d > 0 then
              d = out.remove { name = p.name, count = d }
              run.store[p.name] = (run.store[p.name] or 0) + d
              for _, s2 in ipairs(stock[p.name] or {}) do if s2.inv == out then s2.n = math.max(0, s2.n - d) end end
            end
          end
        end
      end
    end
  end
  local function available(name)
    local n = run.store[name] or 0
    for _, s in ipairs(stock[name] or {}) do n = n + s.n end
    return n
  end
  local function take(name, want)
    local got = math.min(run.store[name] or 0, want)
    if got > 0 then run.store[name] = run.store[name] - got end
    for _, s in ipairs(stock[name] or {}) do
      if got >= want then break end
      if s.n > 0 then
        local d = s.inv.remove { name = name, count = math.min(s.n, want - got) }
        s.n = s.n - d; got = got + d
      end
    end
    return got
  end
  run.moved = run.moved or {}
  run.moved_measure = run.moved_measure or {}
  local function record(name, d)
    run.moved[name] = (run.moved[name] or 0) + d
    if run.phase == "measure" then run.moved_measure[name] = (run.moved_measure[name] or 0) + d end
  end
  -- params.vb_share "small": of the machines waiting for an item the one planned to use least of it is served first
  -- (else in the machines' fixed order, first come first served). An item that runs a few percent short then costs
  -- its biggest user those few percent; first come first served takes the whole shortfall out of the last user, whose
  -- chain stops. In the plan-level model it decides only where something is short already: fluids kept in nothing but
  -- their makers' output boxes (Py chemical science: 0 to 55% of the target first come first served, 102% smallest
  -- first).
  local wants, small = {}, run.params.vb_share == "small"
  local crafts = run.params.plan_crafts or {}
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then pcall(function()
      for _, ing in pairs(r.ingredients) do
        if ing.type == "item" then
          local have = held(e, ing.name)
          if have < ing.amount then
            local w = { e = e, want = math.ceil(ing.amount * (run.params.vb_stock or 2)) - have, size = ing.amount * (crafts[r.name] or 0) }
            if small then
              local l = wants[ing.name] or {}
              l[#l + 1] = w
              wants[ing.name] = l
            else
              local give = math.min(w.want, available(ing.name))
              if give > 0 then
                local done = e.insert { name = ing.name, count = give }
                if done and done > 0 then take(ing.name, done); record(ing.name, done) end
              end
            end
          end
        end
      end
      if e.status == defines.entity_status.no_fuel then
        local fuel = e.get_fuel_inventory()
        for _, f in pairs(fuel_items(run, r)) do
          local give = math.min(2, available(f))
          if fuel and give > 0 then
            local done = fuel.insert { name = f, count = give }
            if done and done > 0 then take(f, done); record(f, done) end
          end
        end
      end
    end) end
  end
  for name, l in pairs(wants) do
    table.sort(l, function(a, b) return a.size < b.size end)
    for _, w in ipairs(l) do
      local give = math.min(w.want, available(name))
      if give <= 0 then break end
      local ok, done = pcall(function() return w.e.insert { name = name, count = give } end)
      if ok and done and done > 0 then take(name, done); record(name, done) end
    end
  end
end

-- params.request_need: a robot link's requester chest asks only for what the machines it feeds lack to a craft's
-- worth of its item (or to two minutes of the link's flow, for fast machines; in a blueprint: the chest's requests
-- set from its machine's ingredients over a wire). As built a chest asks for ten minutes' worth, at least 10, and the
-- machine behind it keeps two crafts' worth: every user stocks up before the next sees anything. In the plan-level
-- model that hoarding puts the first pack at hour 12 to 49 from empty, where machines short of a first craft served
-- before any second one get it at hour 2 to 22 (sim2.py needfirst).
local function request_need(run)
  if not (run.params.request_need and run.req_list) or game.tick % 60 ~= 45 then return end
  for _, rq in pairs(run.req_list) do
    local c = rq.chest
    if c.valid and rq.belt.valid then
      if not rq.users then
        -- The machines fed from the belt the chest's inserter drops onto (the block's own belts, not the robot link).
        rq.users = {}
        local seen, queue, qi = { [rq.belt.unit_number] = true }, { rq.belt }, 1
        while qi <= #queue and qi < 800 do
          local b = queue[qi]
          qi = qi + 1
          for _, o in pairs((b.belt_neighbours or {}).outputs or {}) do
            if not seen[o.unit_number] then seen[o.unit_number] = true; queue[#queue + 1] = o end
          end
          local n = b.type == "underground-belt" and b.underground_belt_neighbour
          if n and not seen[n.unit_number] then seen[n.unit_number] = true; queue[#queue + 1] = n end
        end
        if not run.by_unit then
          run.by_unit = {}
          for _, m in pairs(run.machines) do if m.e.valid then run.by_unit[m.e.unit_number] = m end end
        end
        for _, i in pairs(run.inserters) do
          local pk, d = i.e.valid and i.e.pickup_target, i.e.valid and i.e.drop_target
          if pk and d and seen[pk.unit_number] and CRAFTERS[d.type] then
            local m = run.by_unit[d.unit_number]
            local r = d.get_recipe() or (m and m.plan_recipe and prototypes.recipe[m.plan_recipe])
            for _, ing in pairs(r and r.ingredients or {}) do
              if ing.type == "item" and ing.name == rq.item and not rq.users[d.unit_number] then
                rq.users[d.unit_number] = { e = d, amount = ing.amount }
              end
            end
          end
        end
        run.req_mapped = (run.req_mapped or 0) + (next(rq.users) and 1 or 0)
        rq.belts = queue
      end
      if next(rq.users) then
        -- (What its machines lack to one craft's worth each, or to two minutes of the link's planned flow in the
        -- chest and on the belt behind it, whichever is more: a machine that crafts every few seconds cannot wait a
        -- robot's trip for each craft. Not counting what the machines hold: Py's coke gasifier, a craft of five coke
        -- every 29 s on a chest shared with a lard machine that kept 11, was asked 9 at a time and ran at 90% with
        -- 4,800 coke in the provider chest. Its ammonia was a tenth short, the smallest user took all of the
        -- shortfall, and five recipes on the science pack came out at 78% of plan.)
        if not rq.count0 then
          rq.count0 = 10
          pcall(function()
            local f = c.get_requester_point().sections[1].filters[1]
            if f and f.min then rq.count0 = f.min end
          end)
        end
        local lack = 0
        for _, u in pairs(rq.users) do
          if u.e.valid then
            local h = held(u.e, rq.item)
            if h < u.amount then lack = lack + u.amount - h end
          end
        end
        local base = rq.count0 > 10 and rq.count0 / 5 or 0
        -- params.request_trip: and never less than that many robot trips' worth of the link's flow, from the nearest
        -- provider chest of the item (the chest's ten minutes' worth tells the flow). A chest that asks a craft's worth
        -- when its machine runs short waits a trip for every craft: Py logistic science stitched 798 x 779, the coke
        -- quencher 623 tiles from its red-hot coke (130 s at the robot's 4.8 tiles a second, and a recharge on the
        -- way), ran at 24 crafts an hour of 31.3 for sixteen hours with 200 red-hot coke in the provider chest; in
        -- the same factory stitched 544 x 536 the two stood 260 tiles apart and the quencher kept its rate.
        if run.params.request_trip then
          if not rq.trip_s then
            local near
            for _, b in pairs(run.params.bots.providers or {}) do
              if b.item == rq.item then
                local d = math.sqrt((b.x + 0.5 + run.dx - c.position.x) ^ 2 + (b.y + 0.5 + run.dy - c.position.y) ^ 2)
                if not near or d < near then near = d end
              end
            end
            local speed = 0.05
            pcall(function() speed = prototypes.entity[run.robot].speed or speed end)
            rq.trip_s = (near or 0) / (speed * 60)
            run.req_trip_max = math.max(run.req_trip_max or 0, rq.trip_s)
          end
          base = math.max(base, rq.count0 / 600 * rq.trip_s * run.params.request_trip)
        end
        local inchest, piped = c.get_item_count(rq.item), 0
        if base > 0 then
          for _, b in pairs(rq.belts or {}) do
            if b.valid then
              for li = 1, b.get_max_transport_line_index() do piped = piped + b.get_transport_line(li).get_item_count(rq.item) end
            end
          end
        end
        local want = math.ceil(math.max(0, lack - inchest, base - inchest - piped))
        if want ~= rq.asked then
          local ok, err = pcall(function()
            local sec = c.get_requester_point().sections[1]
            if want > 0 then sec.set_slot(1, { value = { type = "item", name = rq.item, quality = "normal" }, min = want })
            else sec.clear_slot(1) end
          end)
          if ok then rq.asked = want; run.req_set = (run.req_set or 0) + 1 else run.req_err = tostring(err) end
        end
      end
    end
  end
end

-- params.vb_fluids (with virtual_bots or alone, over real robots): fluids move as virtual_bots moves items, with a
-- stock, as storage on every fluid link (or barrels by robot) would. Once a second what a machine's output boxes hold
-- goes to the storage (up to params.vb_caps of the fluid; carriers without limit), and a machine with less than a
-- craft's worth of a fluid ingredient gets up to vb_stock crafts' worth from it, at a temperature its recipe takes.
-- Pipes alone hold next to nothing against Py's batches: chemical science's fusion reactor takes 10,000 pressured
-- water a craft and holds 20,000, four hours of all that is made; next to the maker it took 66,000 of the first
-- 69,000 and the heat exchanger at the far end of the pipe ran at a fifth of its rate, the steam chain behind it
-- pacing the science packs. In the plan-level model chemical science with fluids kept in nothing but their makers'
-- output boxes makes 0 to 62% of its target, with one batch of its biggest user in store 96 to 101% (sim2.py fluidk).
local function virtual_tanks(run)
  if not run.params.vb_fluids or game.tick % 60 ~= 15 then return end
  run.fstore = run.fstore or {}
  run.moved = run.moved or {}
  run.moved_measure = run.moved_measure or {}
  local caps, keep = run.params.vb_caps or {}, run.params.void_except or {}
  local function is_output(e, k)
    local proto = e.get_fluid_box_prototype(k)
    if proto and proto.index == nil and proto[1] then proto = proto[1] end
    return proto and proto.production_type == "output"
  end
  for _, m in pairs(run.machines) do
    local e = m.e
    if e.valid then pcall(function()
      for k = 1, (e.fluids_count or 0) do
        local f = e.get_fluid(k)
        if f and f.amount > 0.01 and is_output(e, k) then
          local st = run.fstore[f.name] or {}
          run.fstore[f.name] = st
          local total = 0
          for _, a in pairs(st) do total = total + a end
          local d = math.min(f.amount - 0.001, keep[f.name] and f.amount or math.max(0, (caps[f.name] or 0) - total))
          if d > 0 then
            local t = math.floor(f.temperature + 0.5)
            st[t] = (st[t] or 0) + d
            e.set_fluid(k, { name = f.name, amount = f.amount - d, temperature = f.temperature })
          end
        end
      end
    end) end
  end
  local order = {}
  for _, m in pairs(run.machines) do order[#order + 1] = m end
  if run.params.vb_share == "small" then
    -- (smallest planned user first, by the machine's whole planned intake of fluids: one order for all fluids)
    local crafts = run.params.plan_crafts or {}
    local function size(m)
      if m.vb_fsize then return m.vb_fsize end
      local n = 0
      pcall(function()
        local r = m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        for _, ing in pairs(r.ingredients) do if ing.type == "fluid" then n = n + ing.amount * (crafts[r.name] or 0) end end
      end)
      m.vb_fsize = n
      return n
    end
    table.sort(order, function(a, b) return size(a) < size(b) end)
  end
  -- (With vb_share "small" a machine still short of a craft's worth then takes from what bigger users of the fluid
  -- hold in their input boxes, biggest first: a maker's output box empties into its pipe at once, and the machine
  -- next to it has the fluid before the stock ever sees it. Py chemical science's pressured water never reached the
  -- stock: the fusion reactor held 15,482 of it and the heat exchanger 58 of the 100 it takes.)
  local small = run.params.vb_share == "small"
  local pcrafts = run.params.plan_crafts or {}
  local needy, donors = {}, {}
  for _, m in ipairs(order) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then pcall(function()
      for _, ing in pairs(r.ingredients) do
        local st = ing.type == "fluid" and (run.fstore[ing.name] or (small and {}))
        if st then
          local have = 0
          for k = 1, (e.fluids_count or 0) do
            local f = e.get_fluid(k)
            if f and f.name == ing.name and not is_output(e, k) then
              have = have + f.amount
              if small then
                local l = donors[ing.name] or {}
                l[#l + 1] = { e = e, k = k, amount = f.amount, temp = f.temperature, size = ing.amount * (pcrafts[r.name] or 0), keep = 0 }
                donors[ing.name] = l
              end
            end
          end
          -- (Only the coolest temperature its recipe takes, of those ever stored: a user of steam at 150 degrees
          -- must not empty the 500-degree steam another machine waits for.)
          local t
          for t2 in pairs(st) do
            if (not ing.minimum_temperature or t2 >= ing.minimum_temperature - 0.5)
                and (not ing.maximum_temperature or t2 <= ing.maximum_temperature + 0.5) and (not t or t2 < t) then t = t2 end
          end
          if small and have < ing.amount then
            local l = needy[ing.name] or {}
            l[#l + 1] = { e = e, ing = ing, have = have, size = ing.amount * (pcrafts[r.name] or 0), t = t }
            needy[ing.name] = l
          end
          if have < ing.amount then
            local want = ing.amount * (run.params.vb_stock or 2) - have
            local a = t and st[t] or 0
            if a > 0 and want > 0 then
              local put = e.insert_fluid { name = ing.name, amount = math.min(a, want), temperature = t } or 0
              if put > 0 then
                st[t] = a - put
                local key = "[" .. ing.name .. "]"
                run.moved[key] = (run.moved[key] or 0) + put
                if run.phase == "measure" then run.moved_measure[key] = (run.moved_measure[key] or 0) + put end
              end
            end
          end
        end
      end
    end) end
  end
  for name, l in pairs(needy) do
    local ds = donors[name]
    if ds then
      table.sort(l, function(a, b) return a.size < b.size end)
      table.sort(ds, function(a, b) return a.size > b.size end)
      for _, n in ipairs(l) do
        pcall(function()
          local have = 0
          for k2 = 1, (n.e.fluids_count or 0) do
            local f = n.e.get_fluid(k2)
            if f and f.name == name and not is_output(n.e, k2) then have = have + f.amount end
          end
          local want = n.ing.amount - have
          for _, d in ipairs(ds) do
            if want <= 0.01 then break end
            -- (read again: the stock may have filled the box since it was listed)
            local f = d.size > n.size and d.e.valid and d.e ~= n.e and d.e.get_fluid(d.k)
            -- (And only at that same temperature: Py logistic science's steam users at 250 degrees took the 1,000
            -- and 500-degree steam out of the two coolers' input boxes, 164,000 of 355,000 made in 20 hours, each
            -- unit of it worth 3.4 and 1.85 of theirs, and the steam chain ran at 55 and 27% of its plan.)
            if f and f.name == name and f.amount > 0.01 and (n.t == nil or math.abs(f.temperature - n.t) < 0.6)
                and (not n.ing.minimum_temperature or f.temperature >= n.ing.minimum_temperature - 0.5)
                and (not n.ing.maximum_temperature or f.temperature <= n.ing.maximum_temperature + 0.5) then
              local take = math.min(want, f.amount - 0.001)
              local put = take > 0 and n.e.insert_fluid { name = name, amount = take, temperature = f.temperature } or 0
              if put > 0 then
                d.e.set_fluid(d.k, { name = name, amount = f.amount - put, temperature = f.temperature })
                want = want - put
                local key = "[" .. name .. "]"
                run.moved[key] = (run.moved[key] or 0) + put
                if run.phase == "measure" then run.moved_measure[key] = (run.moved_measure[key] or 0) + put end
              end
            end
          end
        end)
      end
    end
  end
end

-- Every game hour: crafts finished so far by recipe, and the storage (report "timeline"), so one long run shows when
-- each chain came up and when it stopped.
local function timeline(run)
  if game.tick % (3600 * 60) ~= 0 or not run.machines or not run.t0 then return end
  local pf = {}
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then pf[r.name] = (pf[r.name] or 0) + e.products_finished end
  end
  run.timeline = run.timeline or {}
  local st = {}
  for k, v in pairs(run.store or {}) do st[k] = v end
  for k, byt in pairs(run.fstore or {}) do
    local n = 0
    for _, a in pairs(byt) do n = n + a end
    st["[" .. k .. "]"] = math.floor(n)
  end
  local sd = {}
  for k, v in pairs(run.seeded or {}) do sd[k] = v end
  local vd = {}
  for k, v in pairs(run.voided or {}) do vd[k] = v end
  for k, v in pairs(run.relieved or {}) do vd[k] = (vd[k] or 0) + v end
  local bt = {}
  for k, v in pairs(run.bootstrapped or {}) do bt[k] = v end
  run.timeline[#run.timeline + 1] = { h = (game.tick - run.t0) / 216000, phase = run.phase, pf = pf, store = st, seeded = sd, voided = vd, boot = bt }
end

-- params.history_s (S): every S game seconds from t0, the crafts finished so far by recipe and what each output took
-- so far (report "history"), for the run's graphs (fo-run writes check/history.json from it).
local function history(run)
  local every = run.params.history_s
  if not every or every <= 0 or not run.machines or not run.t0 then return end
  local step = math.max(1, math.floor(every * 60 + 0.5))
  if (game.tick - run.t0) % step ~= 0 then return end
  local pf = {}
  for _, m in pairs(run.machines) do
    local e = m.e
    local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    if r then pf[r.name] = (pf[r.name] or 0) + e.products_finished end
  end
  local out = {}
  for k, v in pairs(run.out_all or {}) do out[k] = v end
  run.history = run.history or {}
  run.history[#run.history + 1] = { t = (game.tick - run.t0) / 60, phase = run.phase, pf = pf, out = out }
end

-- params.out_share (F): a maker with inserters onto several belt networks gives each its planned share. An inserter
-- shares out what a machine makes by turns, whatever the plan gave each belt: Py logistic science's water-barrel filler
-- has two, onto a belt planned 94% of the barrels and one planned 6%, and half its barrels went to each (1,479 lying on
-- the small one at hour 3.7 while the animals on the big one stood short); its rubber maker the same. For every item a
-- machine puts onto two or more networks by inserters that carry nothing else (their one filter, or the machine's
-- one item product), the script counts what each
-- network's inserters carried (their hands, sampled) and holds those of a network that is ahead of F times its share
-- of what all carried (plus two crafts' worth), unless every network behind its share is blocked (an inserter there
-- holding an item for five seconds): then a full belt stops nobody. Shares are the planned use of the users on each
-- network. What a counter per inserter and a comparison would do in a game: it reads nothing but its own inserters.
local function out_share(run)
  if not run.params.out_share or not run.outs or run.phase == nil then return end
  -- (Looked at again every ten seconds for the first ten minutes: Py's barrel fillers have a recipe only once they
  -- have crafted.)
  -- (And every ten minutes after that: which belt brings a user its item is learned from the inserters' hands, and a
  -- user counts on those belts only. Counted on every belt it takes anything from, a user with five input belts put
  -- its planned use and its waiting on all five: Py logistic science's margin layout gave the belt of the trit
  -- breeders a quarter of the filtration media planned 82% for them.)
  if game.tick - run.t0 >= 600 and (game.tick - run.t0) % 600 == 0 and (game.tick - run.t0 <= 36000 or (game.tick - run.t0) % 36000 == 0) then
    run.os = run.os or { groups = {}, held_s = 0, done = {} }
    local planned_of, rec = {}, {}
    for _, mm in pairs(run.machines) do if mm.e.valid then planned_of[mm.e.unit_number] = mm.plan_recipe; rec[mm.e.unit_number] = mm end end
    -- Planned use of each item on each network: the users whose inserters take from it.
    local use, users = {}, {}
    for _, mm in pairs(run.machines) do
      local e = mm.e
      local r = e.valid and (e.get_recipe() or (mm.plan_recipe and prototypes.recipe[mm.plan_recipe]))
      if r then
        local all_nets = (run.feeds or {})[e.unit_number] or {}
        for _, ing in pairs(r.ingredients) do
          if ing.type == "item" then
            local rate = ((run.params.demand_of or {})[r.name] or {})[ing.name] or 0
            use[ing.name] = use[ing.name] or {}
            users[ing.name] = users[ing.name] or {}
            local nets = ((run.brought or {})[e.unit_number] or {})[ing.name] or all_nets
            for net in pairs(nets) do
              use[ing.name][net] = (use[ing.name][net] or 0) + rate
              users[ing.name][net] = users[ing.name][net] or {}
              table.insert(users[ing.name][net], e.unit_number)
            end
          end
        end
      end
    end
    -- (Users and shares are looked up again each time: a filler learns its recipe late, a belt its users.)
    for _, g in pairs(run.os.groups) do
      local total = 0
      for net in pairs(g.nets) do total = total + ((use[g.item] or {})[net] or 0) end
      for net, t in pairs(g.nets) do
        t.users = (users[g.item] or {})[net] or {}
        if total > 0 then t.rate = (use[g.item] or {})[net] or 0; t.share = t.rate / total end
      end
    end
    local by_machine = {}
    for _, o in pairs(run.outs) do
      if o.e.valid and o.m.valid then
        by_machine[o.m.unit_number] = by_machine[o.m.unit_number] or { m = o.m, outs = {} }
        table.insert(by_machine[o.m.unit_number].outs, o)
      end
    end
    for u, g in pairs(by_machine) do
      local r = (not run.os.done[u]) and (g.m.get_recipe() or (planned_of[u] and prototypes.recipe[planned_of[u]]))
      local items = {}
      for _, p in pairs(r and r.products or {}) do if p.type == "item" then items[#items + 1] = p end end
      if r then run.os.done[u] = true end
      -- Each inserter's one item: its only filter, or the machine's only item product.
      for _, o in pairs(g.outs) do
        o.only = nil
        local n, f1 = 0, nil
        pcall(function()
          if o.e.use_filters then for k = 1, o.e.filter_slot_count do
            local f = o.e.get_filter(k)
            if f then n = n + 1; f1 = type(f) == "table" and f.name or f end
          end end
        end)
        if n == 1 then o.only = f1 elseif n == 0 and #items == 1 then o.only = items[1].name end
      end
      for _, p in pairs(items) do
        local P = p.name
        local nets, n, total = {}, 0, 0
        for _, o in pairs(g.outs) do
          if o.only == P then
            if not nets[o.net] then nets[o.net] = { ins = {}, moved = 0, sum = 0, rate = (use[P] or {})[o.net] or 0, users = (users[P] or {})[o.net] or {} }; n = n + 1; total = total + nets[o.net].rate end
            table.insert(nets[o.net].ins, { e = o.e, had = 0 })
          end
        end
        if n >= 2 and total > 0 then
          for _, t in pairs(nets) do t.share = t.rate / total end
          local amount = (p.amount or ((p.amount_min or 0) + (p.amount_max or 0)) / 2)
          -- (The slack is one inserter's hand. It was two crafts' worth: for a recipe making 200 at a craft that is the
          -- whole batch, and the margin layout's filtration media went a quarter to each of four belts.)
          run.os.groups[#run.os.groups + 1] = { m = g.m, item = P, nets = nets, slack = (run.params.out_share_mode or "demand") == "demand" and math.max(12, 2 * amount) or 16, recipe = r.name }
        end
      end
    end
  end
  if not run.os then return end
  local F = run.params.out_share
  if game.tick % 4 == 0 then
    for _, g in pairs(run.os.groups) do
      for _, t in pairs(g.nets) do
        for _, i in pairs(t.ins) do
          if i.e.valid then
            local h = i.e.held_stack
            local c = h.valid_for_read and h.name == g.item and h.count or 0
            if c > i.had then t.moved = t.moved + (c - i.had); t.sum = (t.sum or 0) + (c - i.had) end
            if c > 0 then i.since = i.since or game.tick else i.since = nil end
            i.had = c
          end
        end
      end
    end
  end
  -- params.out_share_mode: "demand" is the rule below as first written (a network behind its share counts only while a
  -- user on it waits). It lets go whenever nobody waits, and that is most of the time in a factory that runs: the
  -- renderer's meat went by turns onto the belts of two users planned 0.9% of it (405 lying there) while the breeders,
  -- at their cap and so not waiting, later stood short. "both": demand first, the plan's shares when nobody asks.
  --   a network with a user waiting for the item (short of it, its inserters not held by a quota) takes it; among
  --     those, one ahead of its share is held while another that waits is behind its share and free;
  --   a network nobody waits on is held while a waiting one is free to take, and otherwise while it is ahead of its
  --     share and one behind its share is free.
  -- "strict": the same, and a network nobody waits on that is ahead of its share stays held even when every other
  -- belt is blocked (the maker then stands full; its overflow at the machine is the way out, not a belt nobody
  -- asked on). Kept as a balance per network: its share of everything carried since the last look, less what it
  -- carried itself. Behind is a balance above zero, ahead one below minus the slack (16, an inserter's hand).
  -- A balance never rises above four times the slack, so a belt that was blocked for hours does not claim everything
  -- for hours afterwards; what a network took ahead of its share stays against it until its share has caught up (a
  -- count that fades would hand every small belt its slack again each half hour: for the renderer's meat, 5% of it).
  -- (params.loop_dead_end: the belt networks any machine takes from, for fuel too: a burner's biomass belt has no
  -- recipe user. Held there, Py's molten-salt burner ran out of fuel and the brick heaters' gas with it.)
  if run.params.loop_dead_end and not run.taken_nets then
    run.taken_nets = {}
    for _, l in pairs(run.into or {}) do
      for _, i in pairs(l) do local n = i.valid and (run.ins_net or {})[i.unit_number]; if n then run.taken_nets[n] = true end end
    end
    for _, g in pairs(run.os.groups) do for net, t in pairs(g.nets) do t.net = net end end
  end
  -- A dead end is held only while the maker has another belt that is no dead end and free: else holding it stands
  -- the maker full (Py science 2's third mulcher, its fertilizer's other belt packed, stood full of it and the saps
  -- behind it stopped).
  local function dead_end(g, t)
    if not (run.params.loop_dead_end and run.params.loop_first and run.params.loop_first.inside[g.item]) then return false end
    return not next(t.users or {}) and not (run.taken_nets or {})[t.net or -1]
  end
  local function dead_hold(g, t)
    if not dead_end(g, t) then return false end
    for _, t2 in pairs(g.nets) do
      if t2 ~= t and not dead_end(g, t2) then
        for _, i in pairs(t2.ins) do
          if i.e.valid and not (i.since and game.tick - i.since >= 300) then return true end
        end
      end
    end
    return false
  end
  local mode = run.params.out_share_mode or "demand"
  if game.tick % 30 == 7 and mode ~= "demand" then
    local short_at = run.short and run.short.at or {}
    local capped_at = run.capped_at or {}
    for _, g in pairs(run.os.groups) do
      local d = 0
      for _, t in pairs(g.nets) do t.seen = t.seen or 0; d = d + (t.sum or 0) - t.seen end
      for _, t in pairs(g.nets) do
        t.bal = math.min((t.bal or 0) + t.share * d - ((t.sum or 0) - t.seen), 4 * g.slack)
        t.seen = t.sum or 0
      end
      local wait_free, wait_behind_free, behind_free = false, false, false
      -- (params.loop_share, with loop_first: a network on which one of the item's loop users waits comes before every
      -- other, whatever the plan's shares. Loop priority held the users outside from taking, but not the maker from
      -- giving: the margin layout's fertilizer maker sent its last crafts to the moondrop breeders' belt, 405 lying
      -- there, while the seaweed farm's belt, planned 15% of it, ran dry with the farm waiting.)
      local lfs = run.params.loop_share and run.params.loop_first
      local inside = lfs and lfs.inside[g.item]
      local loop_free = false
      if inside and not run.by_unit then
        run.by_unit = {}
        for _, m in pairs(run.machines) do if m.e.valid then run.by_unit[m.e.unit_number] = m end end
      end
      for _, t in pairs(g.nets) do
        t.free = false
        for _, i in pairs(t.ins) do
          if i.e.valid and not (i.since and game.tick - i.since >= 300) then t.free = true end
        end
        t.wait, t.loopwait = false, false
        -- (params.share_wait_on: a user that is switched off waits for nothing. Under the mod the sea-sponge farm's belt
        -- to the trit breeders stood held for hours behind the sprout maker's two-tile belt: the sprout maker,
        -- switched off with 4 sponges for a 1-sponge recipe, counted as waiting, and the trits and the packs stopped.)
        if run.params.share_wait_on and not run.by_unit then
          run.by_unit = {}
          for _, mm in pairs(run.machines) do if mm.e.valid then run.by_unit[mm.e.unit_number] = mm end end
        end
        for _, u in pairs(t.users or {}) do
          local um = run.params.share_wait_on and run.by_unit[u]
          if (short_at[u] or {})[g.item] and not (capped_at[u] or {})[g.item] and not (um and um.e.valid and um.e.disabled_by_script) then
            t.wait = true
            local m = inside and run.by_unit[u]
            local r = m and m.e.valid and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
            -- (Only one switched on: a user switched off takes nothing, and the margin layout's barrel maker, under
            -- the mod, ran at 14 times its plan onto the belt of a switched-off filler that counted as waiting by
            -- loop keep: 689 barrels parked there while the geothermal filler the packs need had none.)
            if r and inside[r.name] and not m.e.disabled_by_script then t.loopwait = true end
          end
        end
        t.behind = t.bal > 0
        t.ahead = t.bal < -g.slack
        if t.free and t.wait then wait_free = true; if t.behind then wait_behind_free = true end end
        if t.free and t.behind then behind_free = true end
        if t.free and t.loopwait then loop_free = true end
      end
      for _, t in pairs(g.nets) do
        local hold
        if loop_free then hold = not t.loopwait
        elseif t.wait then hold = t.ahead and wait_behind_free
        else hold = wait_free or (t.ahead and (behind_free or mode == "strict")) end
        -- (params.loop_dead_end: never a loop's item onto a belt with no user of it: its port is shut, so all it can do
        -- there is park. Under the mod the sea-sponge farm filled such a belt with 92 sponges, the loop's whole stock,
        -- whenever nobody waited, and the loop stood at hour 16.)
        if dead_hold(g, t) then hold = true end
        for _, i in pairs(t.ins) do
          if i.e.valid and i.e.disabled_by_script ~= hold then i.e.disabled_by_script = hold end
        end
        if hold then t.held_s = (t.held_s or 0) + 0.5; run.os.held_s = run.os.held_s + 0.5 end
        if t.wait then t.wait_s = (t.wait_s or 0) + 0.5 end
      end
    end
  end
  if game.tick % 30 == 7 and mode == "demand" then
    for _, g in pairs(run.os.groups) do
      local total = 0
      for _, t in pairs(g.nets) do total = total + t.moved end
      -- Is some network behind its share free to take more, with a user on it waiting for the item? (Without the
      -- last: shares are the plan's, and a user running ahead of its plan while another runs behind it got its
      -- planned share and no more. 867 titanium plates lay on the belt of a user that was switched off while the
      -- bio-container maker on the other belt stood short, and the batteries behind it.)
      local behind_free = false
      local waited = run.short and run.short.net and run.short.net[g.item] or {}
      for net, t in pairs(g.nets) do
        if t.moved < t.share * total and (waited[net] or not run.params.pull) then
          for _, i in pairs(t.ins) do
            if i.e.valid and not (i.since and game.tick - i.since >= 300) then behind_free = true end
          end
        end
      end
      for _, t in pairs(g.nets) do
        local hold = behind_free and t.moved > t.share * total * F + g.slack
        if dead_hold(g, t) then hold = true end
        for _, i in pairs(t.ins) do
          if i.e.valid and i.e.disabled_by_script ~= hold then i.e.disabled_by_script = hold end
        end
        if hold then t.held_s = (t.held_s or 0) + 0.5; run.os.held_s = run.os.held_s + 0.5 end
      end
    end
  end
end

-- params.reserve (N tiles, with params.loop_first): a standing queue at each of a loop's own users. A belt serves a
-- user only as items pass it, or once the queue from the belt's end stands at its inserter; with belts kept lean by
-- pull and the caps nothing queues, and what passes a user that is not asking at that moment parks at the far end.
-- Every stop of 2026-11-18 was that: Py science 1's seaweed loop stood with its fertilizer maker 2 seaweed short and
-- 146 lying past it on the loop's own belt. For every inserter seen bringing a loop's item to one of the loop's own
-- users, the belt tile just past its pickup tile is a gate that stays shut until the tile N back up the belt has a
-- lane full: N tiles of queue stand at the user before anything goes on to the users behind it or to the belt's end.
-- One gate per item and belt network, past the last of the loop's users on it.
-- A gate opens for whatever fills the belt, so a mixed belt cannot lock. In a game: a wire from the tile N back
-- (read contents) to the gate tile's enable condition.
-- params.splitter_priority: a splitter where a belt branches toward two groups of users gives its output priority to
-- the side where a user stands waiting (a loop's own user first, then any), and none while both or neither wait. Even
-- splitting sends half of a short item down the side whose users are full, where it parks until they take it: the
-- belt fills on both sides before either side's waiting user gets all of it. A player builds the same with the
-- splitter wired to the circuit network (2.0 sets its priority from a signal).
local DIRV = { [defines.direction.north] = { 0, -1 }, [defines.direction.east] = { 1, 0 }, [defines.direction.south] = { 0, 1 }, [defines.direction.west] = { -1, 0 } }
local function splitter_priority(run)
  if not run.params.splitter_priority or run.phase == nil or not run.short or not run.feeds then return end
  local t = game.tick - run.t0
  if not run.sp or (t > 0 and t % 36000 == 0) then
    run.sp = { list = {}, flips = run.sp and run.sp.flips or 0 }
    local sf
    for _, m in pairs(run.machines) do if m.e.valid then sf = m.e.surface; break end end
    if not sf then return end
    for _, sp in pairs(sf.find_entities_filtered { type = "splitter" }) do
      local outs = sp.belt_neighbours.outputs
      local f = DIRV[sp.direction]
      if #outs == 2 and f then
        local e = { e = sp, net = run.net_of and run.net_of[sp.unit_number], side = {} }
        for _, o in pairs(outs) do
          local dx, dy = o.position.x - sp.position.x, o.position.y - sp.position.y
          local key = (dx * f[2] - dy * f[1]) > 0 and "left" or "right"
          local users, seen, todo = {}, { [sp.unit_number] = true }, { o }
          while #todo > 0 do
            local b = table.remove(todo)
            if b and b.valid and not seen[b.unit_number] then
              seen[b.unit_number] = true
              local bb = b.bounding_box
              for _, i in pairs(sf.find_entities_filtered { area = { { bb.left_top.x - 3, bb.left_top.y - 3 }, { bb.right_bottom.x + 3, bb.right_bottom.y + 3 } }, type = "inserter" }) do
                local d = i.pickup_target == b and i.drop_target
                if d and d.valid and d.unit_number then users[d.unit_number] = true end
              end
              for _, n in pairs(b.belt_neighbours.outputs) do todo[#todo + 1] = n end
              if b.type == "underground-belt" and b.belt_to_ground_type == "input" and b.underground_belt_neighbour then todo[#todo + 1] = b.underground_belt_neighbour end
            end
          end
          e.side[key] = users
        end
        if e.side.left and e.side.right then run.sp.list[#run.sp.list + 1] = e end
      end
    end
  end
  if game.tick % 60 ~= 23 then return end
  if not run.by_unit then
    run.by_unit = {}
    for _, m in pairs(run.machines) do if m.e.valid then run.by_unit[m.e.unit_number] = m end end
  end
  local lf = run.params.loop_first
  local short_at = run.short.at or {}
  for _, g in pairs(run.sp.list) do
    if g.e.valid then
      local score = {}
      for key, users in pairs(g.side) do
        local sc = 0
        for u in pairs(users) do
          local w = short_at[u]
          local m = run.by_unit and run.by_unit[u]
          if w and m and m.e.valid and not m.e.disabled_by_script and (not g.net or ((run.feeds[u] or {})[g.net])) then
            local rn = m.plan_recipe or (m.e.get_recipe() and m.e.get_recipe().name)
            for item in pairs(w) do
              local v = (lf and rn and (lf.inside[item] or {})[rn]) and 2 or 1
              if v > sc then sc = v end
            end
          end
        end
        score[key] = sc
      end
      local want = score.left > score.right and "left" or score.right > score.left and "right" or "none"
      if g.e.splitter_output_priority ~= want then
        g.e.splitter_output_priority = want
        run.sp.flips = run.sp.flips + 1
      end
    end
  end
end

local function reserve_gates(run)
  local lf = run.params.loop_first or run.params.reserve_lf
  if not run.params.reserve or not lf or run.phase == nil then return end
  local t = game.tick - run.t0
  if t >= 600 and t % 600 == 0 and (t <= 36000 or t % 36000 == 0) then
    run.rs = run.rs or { gates = {}, done = {}, taken = {}, skipped = 0 }
    for _, g in pairs(run.gates or {}) do if g.e.valid then run.rs.taken[g.e.unit_number] = true end end
    local N = math.max(1, math.floor(run.params.reserve))
    local function belt_at(p)
      for _, x in pairs(run.surface.find_entities_filtered { area = { { p.x - 0.05, p.y - 0.05 }, { p.x + 0.05, p.y + 0.05 } }, type = "transport-belt" }) do return x end
    end
    local function down(b)
      local outs = (b.belt_neighbours or {}).outputs or {}
      if b.type == "underground-belt" and b.belt_to_ground_type == "input" then outs = { b.underground_belt_neighbour } end
      return outs[1]
    end
    -- The pickup tiles of a loop's own users, by item and belt network: from the networks seen bringing the item to
    -- the machine (run.brought), every inserter of the machine on such a network.
    -- (params.reserve_built, without --flow nothing records what is brought or made where: the networks the item's
    -- makers drop onto, from the layout itself.)
    local makes_on = run.makes_on
    if run.params.reserve_built and not makes_on then
      run.rs.makes_on = run.rs.makes_on or {}
      for _, m in pairs(run.machines) do
        local e = m.e
        local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
        if r then for _, p in pairs(r.products) do
          if p.type == "item" then
            local t = run.rs.makes_on[p.name] or {}
            for net in pairs((run.drops or {})[e.unit_number] or {}) do t[net] = true end
            run.rs.makes_on[p.name] = t
          end
        end end
      end
      makes_on = run.rs.makes_on
    end
    local cands = {}
    for _, m in pairs(run.machines) do
      local e = m.e
      local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then
        for _, ing in pairs(r.ingredients) do
          local it = ing.name
          -- (params.reserve_items: every item, past its last user on each belt. Py science 1 with its inputs at the
          -- plan stood with the fertilizer maker 17 biomass short and 236 parked past it toward a shut port: with
          -- unlimited inputs more came, at the plan's rate what parks is lost.)
          -- (params.reserve_self: also an item the recipe gives back, a catalyst or its own by-product: Py's moss farm
          -- takes 15 coarse a craft and gives coarse back, and no outside user makes it a loop item.)
          local gives_back = false
          if run.params.reserve_self then for _, p in pairs(r.products) do if p.name == it then gives_back = true end end end
          if ing.type == "item" and (run.params.reserve_all or run.params.reserve_items or gives_back or (lf.inside[it] or {})[r.name]) then
            -- (Seen bringing it, or a network a maker of the item drops onto: a user below a gate that never opened
            -- was never seen taking the item, and the gate stayed above it for good.)
            local nets = {}
            for net in pairs(((run.brought or {})[e.unit_number] or {})[it] or {}) do nets[net] = true end
            for net in pairs((run.feeds or {})[e.unit_number] or {}) do if ((makes_on or {})[it] or {})[net] then nets[net] = true end end
            for _, i in pairs((run.into or {})[e.unit_number] or {}) do
              local net = i.valid and (run.ins_net or {})[i.unit_number]
              if net and nets[net] then
                local pb = belt_at(i.pickup_position)
                if pb then
                  local key = it .. ":" .. net
                  cands[key] = cands[key] or { item = it, picks = {} }
                  cands[key].picks[pb.unit_number] = pb
                end
              end
            end
          end
        end
      end
    end
    -- One gate per item and network, past the last of those tiles down the belt (the queue from it reaches the
    -- others in turn; a gate at each would leave the users further down nothing until the first one's queue stood).
    for key, c in pairs(cands) do
      do
        local lasts = {}
        for u, pb in pairs(c.picks) do
          local cur, last = pb, true
          -- (params.reserve_all: a gate past every user's pickup tile, for every item, so each user keeps its own
          -- few tiles of queue and the stretch between a belt's first user and its last need not fill first.)
          for _ = 1, run.params.reserve_all and 0 or 600 do
            cur = down(cur)
            if not cur or not cur.valid or cur.type == "splitter" then break end
            if c.picks[cur.unit_number] then last = false; break end
          end
          if last then lasts[#lasts + 1] = pb end
        end
        -- (Looked at again as more users are seen taking the item: a gate whose tile is no longer the last opens
        -- for good.)
        local is_last = {}
        for _, pb in pairs(lasts) do is_last[pb.unit_number] = true end
        for _, g in pairs(run.rs.gates) do
          if g.key == key and not g.dead and not is_last[g.pb] then
            g.dead = true
            if g.e.valid then pcall(function() g.e.get_or_create_control_behavior().circuit_enable_disable = false end); run.rs.taken[g.e.unit_number] = nil end
          end
          if g.key == key and not g.dead then is_last[g.pb] = nil end
        end
        for _, pb in pairs(lasts) do if is_last[pb.unit_number] then
          -- (The gate: the first plain belt tile on down the belt, through an underground, never past a splitter.)
          local gate, steps, dist, prev = pb, 0, 0, pb
          for _ = 1, 8 do
            gate = gate and down(gate)
            steps = steps + 1
            if gate and gate.valid then dist = dist + math.abs(gate.position.x - prev.position.x) + math.abs(gate.position.y - prev.position.y); prev = gate end
            if not gate or not gate.valid or gate.type == "transport-belt" or gate.type == "splitter" then break end
          end
          -- (params.reserve_gate_near: past an underground more than 8 tiles long the pickup tile itself is the gate;
          -- an inserter takes from a stopped belt, and the queue stands up the belt from it. On chemical science
          -- the fish breeder's egg belt dives underground for 66 tiles past its pickup: the gate stood beyond them,
          -- the queue would have had to fill all 66 tiles (about 500 eggs, of 181 in the loop) to reach the breeder,
          -- and the breeder stood 2 eggs short with 181 parked past it.)
          local near = false
          -- (Only where one loop user of the item takes from this network: gated at one of several, the others behind
          -- it starved; chemical science's nichrome stood so, the ferrite behind it, and the packs from the warm-up.)
          local one_user = true
          if run.params.reserve_gate_near then
            local net_k = tonumber(key:match(":(%-?%d+)$"))
            local seen_users = 0
            for unit, list in pairs(run.into or {}) do
              for _, i in pairs(list) do
                if i.valid and net_k and (run.ins_net or {})[i.unit_number] == net_k then
                  local tm = i.drop_target
                  local tr = tm and tm.valid and tm.get_recipe and tm.get_recipe()
                  if tr then for _, ing2 in pairs(tr.ingredients) do
                    if ing2.name == c.item and not ((lf.outside[c.item] or {})[tr.name]) then seen_users = seen_users + 1 end
                  end end
                  break
                end
              end
            end
            one_user = seen_users <= 1
          end
          if run.params.reserve_gate_near and one_user and dist > 8 and pb.type == "transport-belt" and not run.rs.taken[pb.unit_number] then
            gate, steps, near = pb, 0, true
            run.rs.near = (run.rs.near or 0) + 1
          end
          -- (params.reserve_built: where no plain belt tile follows the pickup tile (the belt ends there, at a port, or
          -- dives underground) the pickup tile itself is the gate: an inserter takes from a stopped belt, and the
          -- queue stands up the belt from it. Py science 1's moss farm takes its coarse from the last tile before the
          -- coarse port.)
          -- (Not the pickup tile itself as a built gate: a shut belt tile takes nothing in either, the queue never
          -- reaches the inserter, and Py science 1's moss farm deadlocked on its own two-tile coarse return. A belt
          -- that ends at its last user queues by itself.)
          if gate and gate.valid and gate.type == "transport-belt" and not run.rs.taken[gate.unit_number] then
            -- (The queue is N tiles from the gate back, and reaches the pickup tile at least.)
            local sensor = pb
            for _ = 1, N - steps do
              local ins = (sensor.belt_neighbours or {}).inputs or {}
              if #ins ~= 1 or ins[1].type ~= "transport-belt" then break end
              sensor = ins[1]
            end
            if run.params.reserve_built then
              -- From real parts: the sensor tile reads what it holds (hold mode) onto a green wire to the gate, which
              -- moves while the sensor holds T or more of anything (a lane of a straight belt holds 4).
              local ok, err = pcall(function()
                local scb = sensor.get_or_create_control_behavior()
                scb.read_contents = true
                scb.read_contents_mode = defines.control_behavior.transport_belt.content_read_mode.hold
                gate.get_wire_connector(defines.wire_connector_id.circuit_green, true).connect_to(sensor.get_wire_connector(defines.wire_connector_id.circuit_green, true), false)
                local cb = gate.get_or_create_control_behavior()
                cb.circuit_condition = { first_signal = { type = "virtual", name = "signal-anything" }, comparator = "≥", constant = math.floor(run.params.reserve_built) }
                cb.circuit_enable_disable = true
              end)
              if ok then
                run.rs.taken[gate.unit_number] = true
                run.rs.gates[#run.rs.gates + 1] = { e = gate, s = sensor, item = c.item, built = true, key = key, pb = pb.unit_number, pbe = pb }
                run.rs.built = (run.rs.built or 0) + 1
              else run.rs.skipped = run.rs.skipped + 1; run.rs.err = tostring(err) end
            else
            if not run.rs.anchor then
              local at = run.surface.find_non_colliding_position("constant-combinator", gate.position, 50, 1)
              run.rs.anchor = at and run.surface.create_entity { name = "constant-combinator", position = at, force = gate.force }
            end
            local ac = run.rs.anchor and run.rs.anchor.valid and run.rs.anchor.get_wire_connector(defines.wire_connector_id.circuit_red, true)
            local ok = ac ~= nil and pcall(function()
              gate.get_wire_connector(defines.wire_connector_id.circuit_red, true).connect_to(ac, false)
              local cb = gate.get_or_create_control_behavior()
              cb.circuit_condition = { first_signal = { type = "virtual", name = "signal-A" }, comparator = ">", constant = 0 }
              cb.circuit_enable_disable = false
            end)
            if ok then
              run.rs.taken[gate.unit_number] = true
              run.rs.gates[#run.rs.gates + 1] = { e = gate, s = sensor, item = c.item, closed = false, shut_s = 0, key = key, pb = pb.unit_number, pbe = pb }
            else run.rs.skipped = run.rs.skipped + 1 end
            end
          else
            run.rs.skipped = run.rs.skipped + 1
            run.rs.why = run.rs.why or {}
            local w = (not gate or not gate.valid) and "belt ends" or (gate.type ~= "transport-belt" and gate.type) or "tile is a gate already"
            run.rs.why[w] = (run.rs.why[w] or 0) + 1
          end
        end end
      end
    end
  end
  if not run.rs or game.tick % 6 ~= 0 then return end
  for _, g in pairs(run.rs.gates) do
    if g.e.valid and g.s.valid and not g.dead and not g.built then
      local full = false
      -- (Full: a lane of that tile takes nothing more at its back. Counting four items a lane was wrong on a curve,
      -- whose inner lane holds two: such a gate never opened, and the users below it got nothing.)
      local function at_back(b)
        for k = 1, b.get_max_transport_line_index() do
          local line = b.get_transport_line(k)
          if line.get_item_count() > 0 and not line.can_insert_at_back() then return true end
        end
        return false
      end
      full = at_back(g.s)
      -- (Nor while what stands at the user's pickup tile is none of the gate's item: it holds back nothing of its own
      -- then, only the others. Py science 2's gate for fish stood on a belt that only ever carried fish food.)
      if not full and g.pbe and g.pbe.valid then
        local n, mine = 0, 0
        for k = 1, g.pbe.get_max_transport_line_index() do
          local line = g.pbe.get_transport_line(k)
          n = n + line.get_item_count()
          mine = mine + line.get_item_count(g.item)
        end
        if n > 0 and mine == 0 then full = true end
      end
      -- (Or full at the user's own pickup tile for ten minutes: a queue stands at the user, which is what the gate is
      -- for, and what comes onto the belt below the sensor tile never fills it. Py science 2's fish breeder drops its
      -- fish food onto a gate's sensor tile from the side, so the back of that tile never filled; the gate, one for
      -- fish, an item that belt never carried, stayed shut from the start, the breeder's own fish food never came
      -- back to it, and the fish, the zipir eggs and the packs stopped when the starters ended.)
      -- (Then open for a minute, so what queued behind it moves on, not a few items.)
      if not full and g.pbe and g.pbe.valid and at_back(g.pbe) then
        g.pick_full = g.pick_full or game.tick
        if game.tick - g.pick_full >= 36000 then full = true; g.open_until = game.tick + 3600; g.pick_full = nil end
      else
        g.pick_full = nil
      end
      if g.open_until and game.tick < g.open_until then full = true end
      local close = not full
      if close then g.shut_s = g.shut_s + 0.1 end
      if close ~= g.closed then
        g.closed = close
        pcall(function() g.e.get_or_create_control_behavior().circuit_enable_disable = close end)
      end
    end
  end
end

-- params.void_full, a helper ("virtual sinks"): a machine standing with a full output and not switched off by flow
-- control has its surplus deleted every second: half of each product item in its output, half of each product fluid in
-- its output boxes, half of its burnt result. Counted per item, per recipe and per machine. It does what a gated sink
-- at the end of every belt would (open only while a maker would otherwise stop), without building one: does the factory
-- run once every by-product has somewhere to go, and where would real sinks be needed, and how big?
local FULL_OUT = { [defines.entity_status.full_output] = true, [defines.entity_status.waiting_for_space_in_destination] = true,
  [defines.entity_status.full_burnt_result_output] = true }
local function void_full(run)
  if not run.params.void_full or game.tick % 60 ~= 0 then return end
  run.voided = run.voided or {}
  run.voided_measure = run.voided_measure or {}
  run.voided_by = run.voided_by or {}
  local function record(m, r, k, d)
    run.voided[k] = (run.voided[k] or 0) + d
    if run.phase == "measure" then
      run.voided_measure[k] = (run.voided_measure[k] or 0) + d
      local rk = r.name .. " " .. k
      run.voided_by[rk] = (run.voided_by[rk] or 0) + d
      m.voided = m.voided or {}
      m.voided[k] = (m.voided[k] or 0) + d
    end
  end
  -- Only a machine that has stood full for a while (params.void_wait seconds, 30): a craft of 63 tin plates reads
  -- "full" until its inserters have carried them off, and halving that every second deleted 85 of 126 plates in a
  -- 60-hour run while the four users of tin plate held none. And what a user still lacks a craft's worth of is left
  -- for ten minutes more (params.void_wait_users, 600; counted in "void_kept"): it has somewhere to go.
  local wait, wait_users = run.params.void_wait or 30, run.params.void_wait_users or 600
  if not run.users_of then
    run.users_of = {}
    for _, m in pairs(run.machines) do
      local r = m.e.valid and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then for _, ing in pairs(r.ingredients) do
        run.users_of[ing.name] = run.users_of[ing.name] or {}
        table.insert(run.users_of[ing.name], { e = m.e, amount = ing.amount, fluid = ing.type == "fluid" })
      end end
    end
  end
  local function lacked(name, self)
    for _, u in pairs(run.users_of[name] or {}) do
      if u.e.valid and u.e ~= self then
        local have = 0
        if u.fluid then
          for k = 1, (u.e.fluids_count or 0) do
            local f = u.e.get_fluid(k)
            if f and f.name == name then have = have + f.amount end
          end
        else
          have = held(u.e, name)
        end
        if have < u.amount then return true end
      end
    end
    return false
  end
  for _, m in pairs(run.machines) do
    local e = m.e
    if e.valid and not (not e.disabled_by_script and FULL_OUT[e.status]) then m.full_s = 0 end
    if e.valid and not e.disabled_by_script and FULL_OUT[e.status] then m.full_s = (m.full_s or 0) + 1 end
    if e.valid and not e.disabled_by_script and FULL_OUT[e.status] and m.full_s > wait then
      local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
      if r then pcall(function()
        local out = e.get_output_inventory()
        for _, p in pairs(r.products) do
          -- (params.void_except: carriers that only go round, barrels and cages and bricks, are never deleted.)
          if (run.params.void_except or {})[p.name] then
          elseif m.full_s <= wait + wait_users and lacked(p.name, e) then
            run.void_kept = run.void_kept or {}
            run.void_kept[p.name] = (run.void_kept[p.name] or 0) + 1
          elseif p.type == "item" then
            local n = out and out.get_item_count(p.name) or 0
            -- (Half, rounded up: a machine standing full of one brain was never relieved.)
            local d = math.ceil(n / 2)
            if d > 0 then
              local removed = out.remove { name = p.name, count = d }
              if removed > 0 then record(m, r, p.name, removed) end
            end
          else
            for k = 1, (e.fluids_count or 0) do
              local f = e.get_fluid(k)
              if f and f.name == p.name and f.amount > 1 then
                -- (Only an output box: a catalyst's input box holds the same fluid.)
                local proto = e.get_fluid_box_prototype(k)
                if proto and proto.index == nil and proto[1] then proto = proto[1] end
                if proto and proto.production_type == "output" then
                  local d = f.amount / 2
                  e.set_fluid(k, { name = f.name, amount = f.amount - d, temperature = f.temperature })
                  record(m, r, "[" .. p.name .. "]", d)
                end
              end
            end
          end
        end
        if e.status == defines.entity_status.full_burnt_result_output then
          local burnt = e.get_burnt_result_inventory()
          for k, c in pairs(burnt and burnt.get_contents() or {}) do
            local name = type(c) == "table" and c.name or k
            local n = type(c) == "table" and c.count or c
            local d = math.floor(n / 2)
            if d > 0 then
              local removed = burnt.remove { name = name, count = d }
              if removed > 0 then record(m, r, name, removed) end
            end
          end
        end
      end) end
    end
  end
end

-- params.relief: overflow at the producer, by what a circuit at the machine could read (its own output and nothing
-- else). Once a second, a machine standing with a full output has a product taken out when that product blocks it (a
-- product at its limit in the output; its burnt result) AND another product of
-- its that some other machine uses is still leaving (under the same limit): the machine is wanted for the one and
-- stopped by the other. A product blocks at the game's own limit: five crafts' worth in the output, or a fluid box
-- with no room for a craft. A machine whose used products all lie in its
-- output is wanted for nothing and stands, so no relief lets it run on and eat inputs (the sand washer at 16 times its
-- plan). Unlike params.void_full it waits for no time and asks no user. With params.dead_end the overflow ports of
-- items the factory uses stay shut for good: their belts are stock, and surplus leaves here only.
local function relief(run)
  if not run.params.relief or game.tick % 60 ~= 30 then return end
  -- (params.bp_exits: a steel chest that an inserter set by circuit fills from a machine is an exit's chest.)
  if run.params.bp_exits and not run.rx_scanned and game.tick - run.t0 >= 120 then
    run.rx_scanned = true
    for _, i in pairs(run.surface.find_entities_filtered { type = "inserter" }) do
      local cb = i.get_control_behavior()
      local from, to = i.pickup_target, i.drop_target
      if cb and cb.circuit_set_filters and from and to and to.name == "steel-chest" and (from.type == "assembling-machine" or from.type == "furnace") then
        local rr = from.get_recipe()
        run.rx_chests = run.rx_chests or {}
        run.rx_chests[#run.rx_chests + 1] = { e = to, recipe = rr and rr.name or from.name }
        run.rx_done[from.unit_number] = true
        run.rx.inserters = run.rx.inserters + 1
        run.rx.machines = run.rx.machines + 1
      end
    end
  end
  run.relieved = run.relieved or {}
  run.relieved_measure = run.relieved_measure or {}
  run.relieved_by = run.relieved_by or {}
  for _, c in pairs(run.rx_chests or {}) do
    if c.e.valid then
      local inv = c.e.get_inventory(defines.inventory.chest)
      if inv and not inv.is_empty() then
        for _, it in pairs(inv.get_contents()) do
          run.relieved[it.name] = (run.relieved[it.name] or 0) + it.count
          if run.phase == "measure" then
            run.relieved_measure[it.name] = (run.relieved_measure[it.name] or 0) + it.count
            local rk = c.recipe .. " " .. it.name
            run.relieved_by[rk] = (run.relieved_by[rk] or 0) + it.count
          end
        end
        inv.clear()
      end
    end
  end
  for _, m in pairs(run.machines) do
    local e = m.e
    if e.valid and not e.disabled_by_script and FULL_OUT[e.status] then
      local ok, err = pcall(function()
        local sc = relief_scan(run, m)
        if not sc then return end
        local burnt = e.status == defines.entity_status.full_burnt_result_output and e.get_burnt_result_inventory()
        local function record(k, d)
          run.relieved[k] = (run.relieved[k] or 0) + d
          if run.phase == "measure" then
            run.relieved_measure[k] = (run.relieved_measure[k] or 0) + d
            local rk = sc.r.name .. " " .. k
            run.relieved_by[rk] = (run.relieved_by[rk] or 0) + d
          end
        end
        -- (params.relief_own_jam: a product it also takes, held in its output at the limit while its input holds less than
        -- a craft of it, leaves until the output is under the limit. The machine then takes ingredients again, its
        -- own belt drains, and what it gave back comes round. Chemical science's pu-241 transmutation gives back 24
        -- of the 40 pu-241 a craft onto a two-tile belt that holds 8 on its lane: with 51 in its output and 20 in its
        -- input it took nothing more, the belt stayed full, and it stood from its sixth craft on in every run.)
        if run.params.relief_own_jam then
          local mult = relief_limit(e, sc.r)
          for _, p in pairs(sc.r.products) do
            for _, ing in pairs(sc.r.ingredients) do
              if p.type == "item" and ing.type == "item" and ing.name == p.name then
                local amount = p.amount or ((p.amount_min or 0) + (p.amount_max or 0)) / 2
                local limit = mult * amount * prob_of(p)
                local n = sc.out and sc.out.get_item_count(p.name) or 0
                local inside = e.get_item_count(p.name) - n
                -- (Also with a craft's worth inside: what stands at the limit in its output is then surplus. Py
                -- logistic science's mukmoux renders hand their programmable speaker to each other; with both inputs
                -- full of speakers, each stood with five in its output and crafted nothing more.)
                if n >= limit then
                  local removed = sc.out.remove { name = p.name, count = math.floor(n - limit) + 1 }
                  if removed > 0 then record(p.name, removed); run.own_jam = (run.own_jam or 0) + removed end
                end
              end
            end
          end
        end
        if not sc.want then return end
        local tg = {}
        for _, n in pairs(run.params.targets or {}) do tg[n] = true end
        for _, b in pairs(sc.blocking) do
          if (run.params.void_except or {})[b.p.name] or tg[b.p.name] then
          elseif not b.k and run.rx_done and run.rx_done[e.unit_number] then
            -- (params.relief_exits: this machine's items leave by its own inserter.)
          elseif b.k then
            e.set_fluid(b.k, { name = b.f.name, amount = b.keep, temperature = b.f.temperature })
            record("[" .. b.p.name .. "]", b.f.amount - b.keep)
          else
            local removed = sc.out.remove { name = b.p.name, count = b.n - b.keep }
            if removed > 0 then record(b.p.name, removed) end
          end
        end
        if burnt and not burnt.is_empty() then
          for _, it in pairs(burnt.get_contents()) do
            local removed = burnt.remove { name = it.name, count = it.count }
            if removed > 0 then record(it.name, removed) end
          end
        end
      end)
      if not ok then run.relief_errors = run.relief_errors or {}; run.relief_errors[tostring(err)] = (run.relief_errors[tostring(err)] or 0) + 1 end
    end
  end
end

-- params.relief_gate, params.relief_built: a fluid port lets a little out while a maker on its pipes has no room for a
-- craft's worth of that fluid and another used product of its still leaves; shut otherwise. In a blueprint: a pump before the port, enabled by a decider at the maker like an item port's belt. (By
-- script here in both modes: the test copy's port is an infinity pipe.)
local function relief_fluid_gates(run)
  if not run.rgates or game.tick % 30 ~= 13 or not (run.params.relief_gate or run.params.relief_built) then return end
  if run.params.relief_built then
    -- (Built: the deciders decide; the script is the pump at the port, on while the port's signal is on the red wire.)
    local anchor = run.rb_anchor
    if not (anchor and anchor.valid) then return end
    for _, g in pairs(run.rgates) do
      if g.e.valid and g.signal then
        local ok, err = pcall(function()
          local on = anchor.get_signal(g.signal, defines.wire_connector_id.circuit_red) > 0
          g.open = on
          if on then
            g.open_s = (g.open_s or 0) + 0.5
            local sf = g.e.get_fluid_segment_fluid(1)
            if sf and sf.amount > 0 then
              local got = g.e.remove_fluid_segment_fluid(1, math.min(sf.amount, g.pulse))
              got = type(got) == "table" and got.amount or tonumber(got) or 0
              g.out = (g.out or 0) + got
              if run.phase == "measure" then g.out_measure = (g.out_measure or 0) + got end
            end
          end
        end)
        if not ok then run.relief_errors = run.relief_errors or {}; run.relief_errors[tostring(err)] = (run.relief_errors[tostring(err)] or 0) + 1 end
      end
    end
    return
  end
  for _, g in pairs(run.rgates) do
    if g.e.valid then
      if not g.makers then
        g.makers = {}
        local ok, seg = pcall(function() return g.e.get_fluid_segment_id(1) end)
        if ok and seg then
          for _, m in pairs(run.machines) do
            if m.e.valid then pcall(function()
              for i = 1, (m.e.fluids_count or 0) do
                local proto = m.e.get_fluid_box_prototype(i)
                if proto and proto.index == nil and proto[1] then proto = proto[1] end
                local flt = m.e.get_fluid_filter(i)
                if proto and proto.production_type == "output" and flt and flt.name == g.filter.name then
                  local hit = false
                  if m.e.has_fluid_segment(i) then hit = m.e.get_fluid_segment_id(i) == seg
                  else
                    for _, c in pairs(m.e.get_fluid_box_pipe_connections(i) or {}) do
                      local j = c.target_fluidbox_index or 1
                      if c.target and c.target.valid and c.target.has_fluid_segment(j) and c.target.get_fluid_segment_id(j) == seg then hit = true end
                    end
                  end
                  if hit then g.makers[#g.makers + 1] = { m = m, k = i } end
                end
              end
            end) end
          end
        else g.no_segment = true end
      end
      -- (Two crafts' worth for each maker it stops, every half second it does: a pump on a decider's signal lets out
      -- little more. Kept four tenths full while open, the pipes had room for every other maker on them as well.)
      local open, amount = false, 0
      for _, mk in pairs(g.makers) do
        if mk.m.e.valid then
          local ok, sc = pcall(relief_scan, run, mk.m)
          if ok and sc and sc.want then for _, b in pairs(sc.blocking) do
            if b.k == mk.k then open = true; amount = amount + 2 * (b.p.amount or ((b.p.amount_min or 0) + (b.p.amount_max or 0)) / 2) end
          end end
        end
      end
      g.open = open
      if open then
        g.open_s = (g.open_s or 0) + 0.5
        local ok, err = pcall(function()
          local sf = g.e.get_fluid_segment_fluid(1)
          if sf and sf.amount > 0 then
            local got = g.e.remove_fluid_segment_fluid(1, math.min(sf.amount, amount))
            got = type(got) == "table" and got.amount or tonumber(got) or 0
            g.out = (g.out or 0) + got
            if run.phase == "measure" then g.out_measure = (g.out_measure or 0) + got end
          end
        end)
        if not ok then run.relief_errors = run.relief_errors or {}; run.relief_errors[tostring(err)] = (run.relief_errors[tostring(err)] or 0) + 1 end
      end
    end
  end
end

-- params.overflow_last: a machine's exit to an overflow chest works only once the machine has stood full for a minute
-- (params.overflow_last_wait). A block built for robots gives each maker two output inserters, one toward the provider
-- chest its users are served from and one toward the block's overflow chest, and they share whatever is made: of
-- fourteen reduced tin made in 60 game-hours, nine lay on the three belts before the overflow chest (planned to take
-- one in 60 hours) and the molten tin machine got five. A built factory would wire the overflow inserter to the stock
-- ("more than N in the network"); the maker standing full says the same here, its provider chest and belt being full.
-- Only exits whose belts feed no machine and no chest but the overflow's, on machines with another way out.
local function overflow_last(run)
  if not run.params.overflow_last or game.tick % 60 ~= 15 or not run.outs then return end
  if not run.ov_outs then
    local fed = {}
    for _, f in pairs(run.feeds or {}) do for net in pairs(f) do fed[net] = true end end
    local ov = {}
    for _, sk in pairs(run.sinks) do
      if sk["local"] and sk.belt and sk.belt.valid then
        local n = run.net_of[sk.belt.unit_number]
        if n and not fed[n] then ov[n] = true end
      end
    end
    -- (Another way out for the same item: a by-product whose only exit is its overflow chest must leave at once.
    -- Py's quartz crusher has an exit for crushed quartz to a user, one to a provider chest, and one for its stone to
    -- an overflow chest alone; shut, the stone stopped the crusher for a minute at every opening.)
    local function filters(ins)
      local f, n = {}, 0
      for k = 1, (ins.filter_slot_count or 0) do
        local fl = ins.get_filter(k)
        if fl then f[fl.name] = true; n = n + 1 end
      end
      return n > 0 and f or nil
    end
    local other, hands = {}, {}
    for _, o in pairs(run.outs) do
      if o.e.valid and o.m.valid and not ov[o.net] then
        local l = other[o.m.unit_number] or {}
        l[#l + 1] = filters(o.e) or "all"
        other[o.m.unit_number] = l
      end
    end
    for u in pairs(run.hands or {}) do hands[u] = true end
    run.ov_outs = {}
    for _, o in pairs(run.outs) do
      if o.e.valid and o.m.valid and ov[o.net] then
        local mine = filters(o.e)
        local ok = hands[o.m.unit_number] or false
        for _, f in pairs(other[o.m.unit_number] or {}) do
          if f == "all" then ok = true
          elseif mine then for name in pairs(mine) do if f[name] then ok = true end end end
        end
        if ok then run.ov_outs[#run.ov_outs + 1] = { e = o.e, m = o.m, full_s = 0, open_s = 0 } end
      end
    end
  end
  local wait = run.params.overflow_last_wait or 60
  for _, o in pairs(run.ov_outs) do
    if o.e.valid and o.m.valid then
      if FULL_OUT[o.m.status] then o.full_s = o.full_s + 1 else o.full_s = 0 end
      local open = o.full_s >= wait
      if o.e.disabled_by_script ~= (not open) then o.e.disabled_by_script = not open end
      if open then o.open_s = o.open_s + 1 end
    end
  end
end

-- A fluid overflow (an infinity pipe keeping its pipe "at most" so full) deletes whatever is in the pipe at another
-- temperature than its filter's, at once and all of it. The test copy writes the fluid's default temperature; Py's
-- boric acid has default 0 and is made at 10, so everything its maker made beyond what fitted into the one user's box
-- that instant was gone: half of it in every run, and boron trioxide, the lenses, the lab instruments, the plasmids,
-- the animal samples and the science packs behind it never passed 57% of their plan. Once, at the start: a filter at
-- a temperature no machine here makes the fluid at takes the one they do (fluids made at several keep theirs: each
-- temperature has its own pipes and its own overflow).
local function sink_temperatures(run)
  if run.sink_temps_done then return end
  run.sink_temps_done = true
  local made = {}
  for _, m in pairs(run.machines) do
    local r = m.e.valid and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
    for _, p in pairs(r and r.products or {}) do
      if p.type == "fluid" then
        made[p.name] = made[p.name] or {}
        made[p.name][p.temperature or prototypes.fluid[p.name].default_temperature] = true
      end
    end
  end
  run.sink_temps = {}
  for _, e in pairs(run.surface.find_entities_filtered { type = "infinity-pipe" }) do
    local f = e.get_infinity_pipe_filter()
    local temps = f and f.mode == "at-most" and made[f.name]
    if temps then
      local ft = f.temperature or prototypes.fluid[f.name].default_temperature
      local n, only = 0, nil
      for t in pairs(temps) do n = n + 1; only = t end
      if not temps[ft] and n == 1 then
        f.temperature = only
        e.set_infinity_pipe_filter(f)
        run.sink_temps[#run.sink_temps + 1] = f.name .. " " .. ft .. " -> " .. only
      end
    end
  end
end

-- params.provider_level: a machine's exit to a robot provider chest works only while the network holds at most so
-- many stacks of the item (default 2), where the machine also feeds a user of that item directly or by belt. As built
-- the two exits take turns, half and half whatever each side needs: Py logistic science's limestone maker put 625 of
-- 5,800 into its provider chest in eight hours, robots asking for none of it, while the sodium alginate machine on its
-- own belt ran at 78% of its plan for want of limestone (lead plate and the lead-antimony alloy, fertilizer: the same).
-- A built factory would wire the provider's inserter to the stock ("at most N in the network"): together with the
-- overflow exit's "more than N" one of the two is always open, and the user beside the maker is served first.
-- Only exits carrying one item (the inserter's filter, or the recipe's only item product).
local function provider_level(run)
  if not run.params.provider_level or game.tick % 60 ~= 20 then return end
  if not run.pv_outs then
    run.pv_outs = {}
    local picks, byunit = {}, {}
    for _, m in pairs(run.machines) do if m.e.valid then byunit[m.e.unit_number] = m end end
    for _, i in pairs(run.inserters) do
      local pk = i.e.valid and i.e.pickup_target
      if pk and pk.unit_number then
        local l = picks[pk.unit_number] or {}
        l[#l + 1] = i.e
        picks[pk.unit_number] = l
      end
    end
    local BELT = { ["transport-belt"] = true, ["underground-belt"] = true, ["splitter"] = true }
    for _, m in pairs(run.machines) do
      local e = m.e
      local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then pcall(function()
        local exits = {}
        for _, ins in pairs(picks[e.unit_number] or {}) do
          local d = ins.drop_target
          local x = { e = ins, user = false, chest = nil, other = false }
          if d and CRAFTERS[d.type] then x.user = true
          elseif d and BELT[d.type] then
            local seen, queue, qi = { [d.unit_number] = true }, { d }, 1
            while qi <= #queue and qi < 400 do
              local b = queue[qi]
              qi = qi + 1
              for _, o in pairs((b.belt_neighbours or {}).outputs or {}) do
                if not seen[o.unit_number] then seen[o.unit_number] = true; queue[#queue + 1] = o end
              end
              local n = b.type == "underground-belt" and b.underground_belt_neighbour
              if n and not seen[n.unit_number] then seen[n.unit_number] = true; queue[#queue + 1] = n end
              for _, j in pairs(picks[b.unit_number] or {}) do
                local dd = j.drop_target
                if dd and CRAFTERS[dd.type] then x.user = true
                elseif dd and dd.type == "logistic-container" and dd.prototype.logistic_mode == "passive-provider" then x.chest = dd
                else x.other = true end
              end
            end
          else x.other = true end
          exits[#exits + 1] = x
        end
        local user = false
        for _, x in pairs(exits) do if x.user then user = true end end
        if not user then return end
        for _, x in pairs(exits) do
          if x.chest and not x.user and not x.other then
            local item, n = nil, 0
            for k = 1, (x.e.filter_slot_count or 0) do
              local f = x.e.get_filter(k)
              if f then item = f.name; n = n + 1 end
            end
            if n == 0 then
              for _, pr in pairs(r.products) do if pr.type == "item" then item = pr.name; n = n + 1 end end
            end
            if n == 1 and prototypes.item[item] then
              run.pv_outs[#run.pv_outs + 1] = { e = x.e, chest = x.chest, item = item, closed_s = 0,
                level = (run.params.provider_level or 2) * prototypes.item[item].stack_size }
            end
          end
        end
      end) end
    end
  end
  for _, o in pairs(run.pv_outs) do
    if o.e.valid and o.chest.valid then
      local net = o.chest.logistic_network
      local close = net ~= nil and net.get_item_count(o.item) > o.level
      if o.e.disabled_by_script ~= close then o.e.disabled_by_script = close end
      if close then o.closed_s = o.closed_s + 1 end
    end
  end
end

-- params.virtual_pumps, a helper: once a second, a machine short of a fluid ingredient (less than a craft's worth in its
-- box) gets up to two crafts' worth moved from the pipe network it connects to, as a pump in front of it would: a pump
-- fills its box whatever the pipe's level. Without one a machine's box fills only as far as its pipes are full, and a
-- fluid made slowly into a long pipe never got it there: Py production science's printers held 47 to 49 of the 50
-- fetal serum a craft takes, the silver caster 72 of 100 molten silver. Moves only what the pipes hold (counted).
local function virtual_pumps(run)
  if not run.params.virtual_pumps or game.tick % 60 ~= 30 then return end
  run.pumped = run.pumped or {}
  run.pumped_measure = run.pumped_measure or {}
  for _, m in pairs(run.machines) do
    local e = m.e
    if e.valid and not e.disabled_by_script then
      local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
      if r then pcall(function()
        for _, ing in pairs(r.ingredients) do
          if ing.type == "fluid" then
            local have = e.get_fluid_count(ing.name) or 0
            local want = 2 * ing.amount - have
            if have < ing.amount then
              for k = 1, (e.fluids_count or 0) do
                local f = e.get_fluid(k)
                local okf, filt = pcall(function() return e.get_fluid_filter(k) end)
                if (f and f.name == ing.name) or (okf and filt and filt.name == ing.name) then
                  local okc, conns = pcall(function() return e.get_fluid_box_pipe_connections(k) end)
                  for _, c in pairs(okc and conns or {}) do
                    local t = c.target
                    if want > 0 and t and t.valid then
                      local j = c.target_fluidbox_index or 1
                      local oks, sf = pcall(function() return t.has_fluid_segment(j) and t.get_fluid_segment_fluid(j) or nil end)
                      if oks and sf and sf.name == ing.name and sf.amount > 0 then
                        local got = t.remove_fluid_segment_fluid(j, math.min(sf.amount, want))
                        if got and got.amount > 0 then
                          local put = e.insert_fluid { name = got.name, amount = got.amount, temperature = got.temperature } or 0
                          if put < got.amount then
                            pcall(function() t.add_fluid_segment_fluid(j, { name = got.name, amount = got.amount - put, temperature = got.temperature }) end)
                          end
                          if put > 0 then
                            want = want - put
                            run.pumped[ing.name] = (run.pumped[ing.name] or 0) + put
                            if run.phase == "measure" then run.pumped_measure[ing.name] = (run.pumped_measure[ing.name] or 0) + put end
                          end
                        end
                      end
                    end
                  end
                end
              end
            end
          end
        end
      end) end
    end
  end
end

-- A machine that places its results on a tile of its own (vector_to_place_result: Py's wood processing units, sand
-- extractors and classifiers) and finds nothing there spills a result onto the ground, and then stands "waiting for
-- space in destination" for as long as the item lies there, whatever its output holds. The check builds nothing on
-- such tiles (on_drop_tile); a player would set an inserter there. So once a second what lies on the tile goes back
-- into the machine's output, where its inserters take it (what does not fit is destroyed). Counted in the report
-- (ground_back, ground_lost). Chemical science's mk04 sap mulchers stood so with 15 fertilizer in the output, and
-- the saps, creamy latex, latex, rubber and packs behind them stopped at hour 2.
-- (A chest on the tile, emptied into the output every ten ticks: such a machine places every result there, its main
-- products too (chemical science's ground pickup moved 3,063 coarse, 2,386 limestone and 1,474 raw fiber in 1.3 hours),
-- so one spilled item a second capped it near one item a second: Py science 2's three sap mulchers stood "waiting for
-- space" with a craft of 114 saps to place. Into the chest a craft lands at once; what the output cannot take stays,
-- and a full chest stops the machine as a full output would. Where no chest fits, the ground pickup alone.)
local function ground_pickup(run)
  if not run.place_machines then
    run.place_machines, run.place_chests = {}, {}
    for _, m in pairs(run.machines or {}) do
      local e = m.e
      local v = e.valid and e.prototype.vector_to_place_result
      if v and (v[1] ~= 0 or v[2] ~= 0 or (v.x or 0) ~= 0 or (v.y or 0) ~= 0) then
        run.place_machines[#run.place_machines + 1] = e
        local d = e.drop_position
        for _, g in pairs(e.surface.find_entities_filtered { name = "item-on-ground", position = d, radius = 0.6 }) do
          local st = g.stack
          if st and st.valid_for_read then pcall(function() e.get_output_inventory().insert { name = st.name, count = st.count, quality = st.quality } end) end
          g.destroy()
        end
        local ok, c = pcall(function() return e.surface.create_entity { name = "steel-chest", position = d, force = e.force } end)
        if ok and c then run.place_chests[#run.place_chests + 1] = { e = e, c = c } end
      end
    end
    run.place_chest_count = #run.place_chests
  end
  if game.tick % 10 == 3 then
    for _, pc in pairs(run.place_chests) do
      if pc.e.valid and pc.c.valid then
        local inv, out = pc.c.get_inventory(defines.inventory.chest), pc.e.get_output_inventory()
        if out and not inv.is_empty() then
          for _, it in pairs(inv.get_contents()) do
            local put = out.insert { name = it.name, count = it.count, quality = it.quality }
            if put > 0 then inv.remove { name = it.name, count = put, quality = it.quality } end
          end
        end
      end
    end
  end
  if game.tick % 60 ~= 23 then return end
  for _, e in pairs(run.place_machines) do
    if e.valid then
      for _, g in pairs(e.surface.find_entities_filtered { name = "item-on-ground", position = e.drop_position, radius = 0.6 }) do
        local st = g.valid and g.stack
        if st and st.valid_for_read then
          local name, count = st.name, st.count
          local out = e.get_output_inventory()
          local put = out and out.insert { name = name, count = count, quality = st.quality } or 0
          run.ground_back = run.ground_back or {}
          if put > 0 then run.ground_back[name] = (run.ground_back[name] or 0) + put end
          if put < count then
            run.ground_lost = run.ground_lost or {}
            run.ground_lost[name] = (run.ground_lost[name] or 0) + count - put
          end
          g.destroy()
        end
      end
    end
  end
end

script.on_event(defines.events.on_tick, function()
  local run = storage.run
  if not run or run.phase == "done" or run.phase == nil then return end
  flows(run, run.phase == "measure")
  ground_pickup(run)
  -- Rocket silos launch each finished rocket (nothing comes back without Space Age's platforms; the parts are what count).
  if run.silos and game.tick % 30 == 0 then
    for _, s in pairs(run.silos) do
      local e = s.e
      if e.valid and e.rocket_silo_status == defines.rocket_silo_status.rocket_ready then
        if e.launch_rocket() then
          if run.phase == "measure" then s.launches = s.launches + 1 end
        else s.failed = s.failed + 1 end
      end
    end
  end
  seed_tick(run)
  feed_short(run)
  virtual_bots(run)
  virtual_tanks(run)
  request_need(run)
  void_full(run)
  relief_demand(run)
  relief(run)
  out_share(run)
  splitter_priority(run)
  reserve_gates(run)
  relief_fluid_gates(run)
  sink_temperatures(run)
  overflow_last(run)
  provider_level(run)
  timeline(run)
  history(run)
  virtual_pumps(run)
  -- params.governor (recipe -> planned crafts/s per machine): a machine ahead of governor_factor (2) times its plan,
  -- plus 10 crafts, waits while a machine fed from the same belt stands short of one of its item ingredients (one item
  -- runs on many separate belts; holding a barrel filler for one on another belt starved its own users): it takes no more than its
  -- share while others go without, as it would once the belts and pipes after it were full (Py logistic science: a
  -- zogna incubator early on the petri-dish belt, its fluid filling a 250-tile pipe, ran at 7.6 times its plan and
  -- took every dish the bacteria machine further on waited for). Holding every machine ahead of 1.5 times its plan
  -- instead also slowed the loops that must run ahead to fill up (bones and bonemeal, barrels), and they jammed.
  -- params.pull: a machine runs only while a machine that uses one of its products stands short of it, on a belt network
  -- it drops onto (or one it hands to directly; for a fluid, anywhere), or it makes a target. Production follows demand:
  -- a machine whose every product has a way out (overflows, by-product drains) otherwise never stops and eats inputs
  -- others need (Py logistic science: a sand washer at 16 times its plan), and planning can rarely pick one product to
  -- stop it, as nearly every Py product feeds back into the others through loops. Unlike holding machines to their plan,
  -- this lets them run ahead for as long as users wait, filling long belts.
  -- What machines stand short of, every second (for --pull and --flow): item -> belt networks along which one waits for
  -- it, machine -> items it waits for, fluids one waits for. (A machine switched off waits for nothing.)
  -- Fluid demand by pipe network: fluid -> { [segment id] = true, any = true when a machine's box had none }. A fluid
  -- maker counted as wanted while a machine anywhere stood short of its fluid, even on pipes it does not feed: Py
  -- production science's coal gas plant ran at ten times its plan for a far consumer of its gas, until the coke it makes
  -- as well filled its output and stopped it.
  local function segments(e, name)
    local out = {}
    -- (Factorio 2.1: an entity's fluid storages are reached through its own methods; there is no LuaFluidBox. A
    -- machine's storage may belong to no pipe network: then the networks of the pipes it connects to.)
    pcall(function()
      for i = 1, (e.fluids_count or 0) do
        local f = e.get_fluid(i)
        local okf, filt = pcall(function() return e.get_fluid_filter(i) end)
        if (f and f.name == name) or (okf and filt and filt.name == name) then
          local okh, has = pcall(function() return e.has_fluid_segment(i) end)
          if okh and has then
            local ok, id = pcall(function() return e.get_fluid_segment_id(i) end)
            if ok and id then out[#out + 1] = id end
          else
            local okc, conns = pcall(function() return e.get_fluid_box_pipe_connections(i) end)
            for _, c in pairs(okc and conns or {}) do
              if c.target and c.target.valid then
                local j = c.target_fluidbox_index or 1
                local okt, tid = pcall(function() return c.target.has_fluid_segment(j) and c.target.get_fluid_segment_id(j) or nil end)
                if okt and tid then out[#out + 1] = tid end
              end
            end
          end
        end
      end
    end)
    return with_alias(out)
  end
  local function fmark(tab, e, name)
    local t = tab[name] or {}
    tab[name] = t
    local segs = segments(e, name)
    if #segs == 0 then t.any = true end
    for _, id in pairs(segs) do t[id] = true end
  end
  local function fhit(tab, e, name)
    local t = tab and tab[name]
    if not t then return false end
    if t.any then return true end
    for _, id in pairs(segments(e, name)) do if t[id] then return true end end
    return false
  end
  FN.fhit = fhit
  if (run.params.pull or run.params.flow or run.params.bootstrap) and game.tick % 60 == 0 and run.drops then
    local SHORT = { [defines.entity_status.no_ingredients] = true, [defines.entity_status.item_ingredient_shortage] = true,
      [defines.entity_status.fluid_ingredient_shortage] = true, [defines.entity_status.no_fuel] = true }
    local short_net, short_at, short_fluid, fluid_at = {}, {}, {}, {}
    -- (params.cap_fill: the same for users that are behind their own plan, see the rate cap.)
    local behind_net, behind_at, behind_fluid = {}, {}, {}
    -- Demand no maker hears: a machine short of an item on none of whose belt networks a machine making it drops, and
    -- that no maker hands it directly. Counted per item and user recipe, in seconds (the factory's inputs aside, in
    -- verify.py): pull switches makers on only for users on their own belts.
    if not run.makes_on then
      run.makes_on, run.handed = {}, {}
      for _, m in pairs(run.machines) do
        local r = m.e.valid and (m.e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
        if r then
          for _, p in pairs(r.products) do
            local t = run.makes_on[p.name] or {}
            for n in pairs(run.drops[m.e.unit_number] or {}) do t[n] = true end
            run.makes_on[p.name] = t
            for u in pairs((run.hands or {})[m.e.unit_number] or {}) do
              run.handed[u] = run.handed[u] or {}
              run.handed[u][p.name] = true
            end
          end
        end
      end
    end
    run.orphan_s = run.orphan_s or {}
    local function heard(e, item)
      if (run.handed[e.unit_number] or {})[item] then return true end
      local mk = run.makes_on[item] or {}
      for net in pairs((run.feeds or {})[e.unit_number] or {}) do if mk[net] then return true end end
      return false
    end
    local function wait_for(e, item)
      if not heard(e, item) then
        local r = e.get_recipe()
        local k = item .. " <- " .. (r and r.name or "?")
        run.orphan_s[k] = (run.orphan_s[k] or 0) + 1
      end
      local sn = short_net[item] or {}
      for net in pairs((run.feeds or {})[e.unit_number] or {}) do sn[net] = true end
      short_net[item] = sn
      short_at[e.unit_number] = short_at[e.unit_number] or {}
      short_at[e.unit_number][item] = true
    end
    -- params.debug_at ("x,y" machine positions): each second's pull inputs and decision for those, in the report.
    local dbg = {}
    for _, k in pairs(run.params.debug_at or {}) do dbg[k] = true end
    local function dlog(m, what)
      if not dbg[m.pos.x .. "," .. m.pos.y] then return end
      run.debug = run.debug or {}
      -- (The last 400 lines: the steady state, not the first minutes.)
      if #run.debug >= 400 then table.remove(run.debug, 1) end
      run.debug[#run.debug + 1] = game.tick .. " " .. m.pos.x .. "," .. m.pos.y .. " " .. what
    end
    FN.dlog = dlog
    for _, m in pairs(run.machines) do
      local e = m.e
      -- A furnace-type machine with no planned recipe on record (a layout from before blueprints carried it) is taken
      -- to be planned for what it crafts: Py's barrel fillers hold no recipe while empty, and so stood short of
      -- nothing, pulled no barrels from their maker and were given none (Py logistic science: 38 water barrels in
      -- 2.3 hours of 661 an hour planned, once the check stopped handing filled barrels to the animals).
      if e.valid and not m.plan_recipe and e.type == "furnace" then
        local cur = e.get_recipe()
        local name = cur and cur.name
        if not name then pcall(function() local pr = e.previous_recipe; if pr then name = type(pr.name) == "string" and pr.name or pr.name.name end end) end
        -- One that has never crafted (Py science 2's natural-gas barrel filler never saw a barrel): the one planned
        -- recipe of its categories that takes the fluid it holds.
        if not name and game.tick % 600 == 0 then
          pcall(function()
            local holds = {}
            for k = 1, (e.fluids_count or 0) do local f = e.get_fluid(k); if f then holds[f.name] = true end end
            if not next(holds) then return end
            local cats = e.prototype.crafting_categories or {}
            local found, n = nil, 0
            for rn in pairs(run.params.demand_of or {}) do
              local rp = prototypes.recipe[rn]
              if rp then
                local fits = false
                pcall(function() fits = cats[rp.category] == true end)
                if not fits then pcall(function() for c in pairs(rp.categories or {}) do if cats[c] then fits = true end end end) end
                if fits then
                  local takes = false
                  for _, ing in pairs(rp.ingredients) do if ing.type == "fluid" and holds[ing.name] then takes = true end end
                  if takes then found = rn; n = n + 1 end
                end
              end
            end
            if n == 1 then name = found end
          end)
        end
        if name then m.plan_recipe = name; run.learned = (run.learned or 0) + 1 end
      end
      if e.valid and dbg[m.pos.x .. "," .. m.pos.y] then
        local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        local ings = {}
        for _, ing in pairs(r and r.ingredients or {}) do
          ings[#ings + 1] = ing.name .. ":" .. ing.type .. ":" .. tostring(ing.type == "item" and held(e, ing.name) or e.get_fluid_count(ing.name)) .. "/" .. ing.amount
        end
        dlog(m, "status " .. tostring(e.status) .. " off " .. tostring(e.disabled_by_script) .. " recipe " .. tostring(r and r.name) .. " " .. table.concat(ings, " "))
      end
      if e.valid and not e.disabled_by_script and SHORT[e.status] then
        local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        -- (A machine that only destroys a surplus, Py's burner, waits for nothing: it takes what is left over and
        -- pulls nothing. Counted as a user it ran its makers at their cap, and the blood the plan turns into albumin
        -- to burn went there first while the animal samples stood short of it.)
        if e.name == "py-burner" then r = nil end
        if r then
          -- (A burner without fuel waits for its fuel, which is no ingredient of the recipe.)
          if e.status == defines.entity_status.no_fuel then for _, f in pairs(fuel_items(run, r)) do wait_for(e, f) end end
          -- Behind its own plan: it made less than its planned crafts over the stretch its cap looks back on.
          local behind = false
          if run.params.cap_fill then
            local c, h = (run.params.plan_crafts or {})[r.name], m.sc
            behind = not (c and h and h[1]) or (e.products_finished - h[1].pf) < c * (game.tick - h[1].tick) / 60
            -- (Or one a user behind its plan waited on in the last seconds: the leave passes up the chain. The trit
            -- breeders waited for filtration media, its maker was let run and stood without cellulose, and the
            -- cellulose maker, whose user was ahead of its plan, stayed at its cap.)
            if m.fb and game.tick - m.fb <= 180 then behind = true end
          end
          for _, ing in pairs(r.ingredients) do
            if ing.type == "item" then
              if held(e, ing.name) < ing.amount then
                wait_for(e, ing.name)
                if behind then
                  local bn = behind_net[ing.name] or {}
                  for net in pairs((run.feeds or {})[e.unit_number] or {}) do bn[net] = true end
                  behind_net[ing.name] = bn
                  behind_at[e.unit_number] = behind_at[e.unit_number] or {}
                  behind_at[e.unit_number][ing.name] = true
                end
              end
            elseif (e.get_fluid_count(ing.name) or 0) < ing.amount then
              fmark(short_fluid, e, ing.name)
              if behind then fmark(behind_fluid, e, ing.name) end
              fluid_at[e.unit_number] = fluid_at[e.unit_number] or {}
              fluid_at[e.unit_number][ing.name] = true
            end
          end
        end
      end
    end
    -- params.loop_first.keep (K crafts, --loop-keep): a loop's own user waits for the loop's item while it holds less
    -- than K crafts' worth, switched off by pull or not. Pull then wakes the item's makers and the share rule sends
    -- it to that user's belt. Switched off, it waited for nothing: the margin layout's seaweed farm, off while its
    -- users had seaweed, saw its fertilizer go to the moondrop breeders' belt (637 parked there) and stood without
    -- any once it was switched on again; the fertilizer maker, at twice its plan meanwhile, had eaten the seaweed
    -- the slaked-lime maker beside it needed for the farm's fluid.
    -- params.loop_first.keep_time (seconds, --loop-keep-time): the user also asks while it has less than that long of
    -- its planned use, counting what lies on the belt tiles its inserters pick from, unless a queue stands there (a
    -- tile holding 4 or more of the item: the belt is backed up to it). Inserters fill a slow machine with about two
    -- crafts, so the reserve has to lie in front of it. Two crafts of the sprout maker's recipe are two sea sponges,
    -- no reserve at all: the trit makers outside the loop took the rest and the sponge loop stopped at hour 20 in two
    -- runs of seven (2026-11-20).
    local lfk = run.params.loop_first
    if lfk and (lfk.keep or lfk.keep_time) then
      local pc = run.params.plan_crafts or {}
      if lfk.keep_time and not run.lk_pick then
        run.lk_pick = {}
        local BELT = { ["transport-belt"] = true, ["underground-belt"] = true, ["splitter"] = true }
        for _, i in pairs(run.inserters) do
          local pk, d = i.e.valid and i.e.pickup_target, i.e.valid and i.e.drop_target
          if pk and d and BELT[pk.type] and d.unit_number then
            local l = run.lk_pick[d.unit_number] or {}
            l[#l + 1] = pk
            run.lk_pick[d.unit_number] = l
          end
        end
      end
      for _, m in pairs(run.machines) do
        local e = m.e
        local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
        if r then
          for _, ing in pairs(r.ingredients) do
            if ing.type == "item" and (lfk.inside[ing.name] or {})[r.name] then
              local h = held(e, ing.name)
              local short = lfk.keep and h < lfk.keep * ing.amount
              if not short and lfk.keep_time then
                local want = lfk.keep_time * (pc[r.name] or 0) * ing.amount
                if h < want then
                  local front, queue = 0, false
                  for _, b in pairs(run.lk_pick[e.unit_number] or {}) do
                    if b.valid then
                      local n = 0
                      for li = 1, b.get_max_transport_line_index() do n = n + b.get_transport_line(li).get_item_count(ing.name) end
                      front = front + n
                      if n >= 4 then queue = true end
                    end
                  end
                  short = not queue and h + front < want
                end
              end
              if short then wait_for(e, ing.name) end
            end
          end
        end
      end
    end
    -- params.requester_demand: a robot link's requester chest holding less than its request counts as a machine
    -- waiting for the item on its network (the provider's belt and the requester's are one). Robots take minutes to
    -- cross a large factory; a maker that ran only once the machines past the requester stood short left them waiting
    -- a trip each time (Py production science: 349 of 444 requesters empty).
    if run.params.requester_demand and run.req_list then
      for _, rq in pairs(run.req_list) do
        local c = rq.chest
        if c.valid and rq.belt.valid then
          if not rq.count then
            rq.count = 10
            pcall(function()
              local pt = c.get_logistic_point(defines.logistic_member_index.logistic_container)
              for _, f in pairs(pt and pt.filters or {}) do if f.name == rq.item then rq.count = f.count end end
            end)
          end
          if c.get_item_count(rq.item) < rq.count then
            local net = run.net_of and run.net_of[rq.belt.unit_number]
            if net then
              local sn = short_net[rq.item] or {}
              sn[net] = true
              short_net[rq.item] = sn
              run.req_short = (run.req_short or 0) + 1
            end
          end
        end
      end
    end
    -- What full makers push: a machine standing with a full output gets the users of what is stuck in it going (on
    -- the belts it drops onto, the machines it hands to; a fluid anywhere). Py logistic science: the scrondrix renderer
    -- stood full of cages, and the caging machine, the cages' only user, was off, since the renderer it makes for was
    -- full, not waiting: the breeding ring stopped for good.
    local push_net, push_at, push_fluid = {}, {}, {}
    for _, m in pairs(run.machines) do
      local e = m.e
      if e.valid and not e.disabled_by_script and (e.status == defines.entity_status.full_output
          or e.status == defines.entity_status.waiting_for_space_in_destination
          or e.status == defines.entity_status.full_burnt_result_output) then
        local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        local out = r and e.get_output_inventory()
        -- (What its fuel burns to, stuck in its burnt result slot, too: Py's basic oxygen furnace stood with its ash
        -- slot full, the ash belt's one user switched off, and the slacked lime behind it never came.)
        if r and e.status == defines.entity_status.full_burnt_result_output then
          local burnt = e.get_burnt_result_inventory()
          for k, c in pairs(burnt and burnt.get_contents() or {}) do
            local name = type(c) == "table" and c.name or k
            local pn = push_net[name] or {}
            for net in pairs((run.drops or {})[e.unit_number] or {}) do pn[net] = true end
            push_net[name] = pn
            for u in pairs((run.hands or {})[e.unit_number] or {}) do
              push_at[u] = push_at[u] or {}
              push_at[u][name] = true
            end
          end
        end
        if r then
          -- (A fluid only when no item is what stands in the way, and only one it holds: Py chemical science's tar
          -- refinery stood full of middle oil, its other three fluids drained.)
          local items_stuck = false
          for _, p in pairs(r.products) do
            if p.type == "item" and out and out.get_item_count(p.name) > 0 then items_stuck = true end
          end
          for _, p in pairs(r.products) do
            if p.type == "fluid" then
              if not items_stuck and (e.get_fluid_count(p.name) or 0) > 0 then fmark(push_fluid, e, p.name) end
            elseif out and out.get_item_count(p.name) > 0 then
              local pn = push_net[p.name] or {}
              for net in pairs((run.drops or {})[e.unit_number] or {}) do pn[net] = true end
              push_net[p.name] = pn
              for u in pairs((run.hands or {})[e.unit_number] or {}) do
                push_at[u] = push_at[u] or {}
                push_at[u][p.name] = true
              end
            end
          end
        end
      end
    end
    -- params.pull_ahead (N > 1): for pull, a machine working or waiting with less than N crafts' worth of an item
    -- counts as wanting it too, so its makers run ahead of it instead of starting only once it has stopped (a maker's
    -- craft and the belt trip then overlap the user's craft).
    local low_net, low_at = short_net, short_at
    local ahead = run.params.pull_ahead or 1
    if ahead > 1 then
      low_net, low_at = {}, {}
      for item, nets in pairs(short_net) do local c = {}; for n in pairs(nets) do c[n] = true end; low_net[item] = c end
      for u, items in pairs(short_at) do local c = {}; for i in pairs(items) do c[i] = true end; low_at[u] = c end
      for _, m in pairs(run.machines) do
        local e = m.e
        if e.valid and not e.disabled_by_script and e.status == defines.entity_status.working then
          local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
          if r then
            for _, ing in pairs(r.ingredients) do
              if ing.type == "item" and held(e, ing.name) < ahead * ing.amount then
                local ln = low_net[ing.name] or {}
                for net in pairs((run.feeds or {})[e.unit_number] or {}) do ln[net] = true end
                low_net[ing.name] = ln
                low_at[e.unit_number] = low_at[e.unit_number] or {}
                low_at[e.unit_number][ing.name] = true
              end
            end
          end
        end
      end
    end
    -- params.pull_stock (N > 0): every machine, switched off or not, keeps N crafts' worth of each ingredient, so its
    -- makers run until it holds that much. Without it a machine switched off waits for nothing: whole chains stayed off
    -- because the machine above was off (Py production science: ten levels of uranium enrichment, all off for good, and
    -- three quarters of the time off on every level 2 to 8 steps from the target), and when demand finally came each
    -- level started from empty, one belt trip at a time. With it the chain stays primed: a small, bounded buffer at
    -- every step, not everything on.
    local stock = run.params.pull_stock or 0
    local low_fluid = short_fluid
    if stock > 0 then
      low_fluid = {}
      for f, t in pairs(short_fluid) do local c = {}; for k, v in pairs(t) do c[k] = v end; low_fluid[f] = c end
      if low_net == short_net then
        low_net, low_at = {}, {}
        for item, nets in pairs(short_net) do local c = {}; for n in pairs(nets) do c[n] = true end; low_net[item] = c end
        for u, items in pairs(short_at) do local c = {}; for i in pairs(items) do c[i] = true end; low_at[u] = c end
      end
      for _, m in pairs(run.machines) do
        local e = m.e
        if e.valid then
          local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
          if r then
            for _, ing in pairs(r.ingredients) do
              if ing.type == "item" then
                if held(e, ing.name) < stock * ing.amount then
                  local ln = low_net[ing.name] or {}
                  for net in pairs((run.feeds or {})[e.unit_number] or {}) do ln[net] = true end
                  low_net[ing.name] = ln
                  low_at[e.unit_number] = low_at[e.unit_number] or {}
                  low_at[e.unit_number][ing.name] = true
                end
              elseif (e.get_fluid_count(ing.name) or 0) < stock * ing.amount then
                fmark(low_fluid, e, ing.name)
              end
            end
          end
        end
      end
    end
    run.short = { net = short_net, at = short_at, fluid = short_fluid, fluid_at = fluid_at, push_net = push_net, push_at = push_at, push_fluid = push_fluid,
      low_net = low_net, low_at = low_at, low_fluid = low_fluid, behind_net = behind_net, behind_at = behind_at, behind_fluid = behind_fluid }
    -- params.belt_pull: an inserter putting a machine's products onto a belt works only while a user on that belt
    -- network holds less than its stock of one of them (or the product is a target). A metered machine makes just its
    -- planned amount; dropping onto three belts it hands a third to each by turns, whatever each needs, and the belt
    -- whose users are stocked silts up for hours (800 plates on 100 tiles) before it backs up to the machine, while the
    -- users on the others get none (Py chemical science under meters: titanium plate made at its rate, three of its
    -- seven users without any). What no belt wants stays in the machine, where the virtual sinks take it.
    if run.params.belt_pull and run.outs then
      if not run.mrec then run.mrec = {}; for _, m in pairs(run.machines) do if m.e.valid then run.mrec[m.e.unit_number] = m end end end
      local sn = low_net or short_net
      local target = {}
      for _, n in pairs(run.params.pull_wanted or run.params.targets or {}) do target[n] = true end
      local held = 0
      for _, o in pairs(run.outs) do
        if o.e.valid and o.m.valid then
          local rec = run.mrec[o.m.unit_number]
          local r = o.m.get_recipe() or (rec and rec.plan_recipe and prototypes.recipe[rec.plan_recipe])
          local want = r == nil
          if r then
            for _, p in pairs(r.products) do
              if p.type == "item" then
                local on = sn[p.name]
                -- (params.virtual_bots: only targets leave by belt; the rest waits in the machine to be fetched.)
                if target[p.name] or (not run.params.virtual_bots and on and on[o.net]) then want = true; break end
              end
            end
          end
          if not want then held = held + 1 end
          if o.e.disabled_by_script ~= (not want) then o.e.disabled_by_script = not want end
        end
      end
      run.belt_held = held
    end
  end
  if run.params.pull and game.tick % 60 == 0 and run.short then
    local short_net, short_at, short_fluid = run.short.low_net or run.short.net, run.short.low_at or run.short.at, run.short.low_fluid or run.short.fluid
    local target = {}
    for _, n in pairs(run.params.pull_wanted or {}) do target[n] = true end
    run.pulled_off = 0
    run.side_capped = 0
    for _, m in pairs(run.machines) do
      local e = m.e
      local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then
        local drops, hands = run.drops[e.unit_number] or {}, (run.hands or {})[e.unit_number] or {}
        local wanted, known = false, false
        -- (What its fuel burns to counts as made too: Py automation science's planter boxes wait for the ash of the
        -- molten salt furnace's fuel, which no one uses the molten salt of.)
        local products = {}
        for _, p in pairs(r.products) do products[#products + 1] = p end
        for _, f in pairs(fuel_items(run, r)) do
          local b = prototypes.item[f].burnt_result
          if b then products[#products + 1] = { name = b.name, type = "item" } end
        end
        -- params.side_cap (with params.purpose and params.plan_crafts): what the machine was planned for (its main
        -- product, or every product the plan uses when the main one leaves as a by-product). Wanted only for another of
        -- its products, it runs no faster than side_cap times its plan (over the last ten minutes, plus two crafts).
        -- Py production science's coal gas plant ran at nine times its plan for a trace of iron oxide on its own belt
        -- (and coke), and the coke filled the robot provider it feeds and stopped it.
        local purpose = (run.params.side_cap or run.params.rate_cap) and (run.params.purpose or {})[r.name]
        local main_wanted = false
        local capped = false
        for _, p in pairs(products) do
          local hit = false
          if target[p.name] then hit = true; known = true
          elseif p.type == "fluid" then
            known = true
            if fhit(short_fluid, e, p.name) then hit = true end
          else
            local sn = short_net[p.name]
            for net in pairs(drops) do known = true; if sn and sn[net] then hit = true end end
            for u in pairs(hands) do known = true; if short_at[u] and short_at[u][p.name] then hit = true end end
          end
          if hit then
            wanted = true
            if not purpose or purpose[p.name] or target[p.name] then main_wanted = true; break end
          end
        end
        if run.params.cap_fill and run.short.behind_net then
          for _, p in pairs(products) do
            if p.type == "fluid" then
              if fhit(run.short.behind_fluid, e, p.name) then m.fb = game.tick end
            else
              local bn = run.short.behind_net[p.name]
              for net in pairs(drops) do if bn and bn[net] then m.fb = game.tick end end
              for u in pairs(hands) do if run.short.behind_at[u] and run.short.behind_at[u][p.name] then m.fb = game.tick end end
            end
          end
        end
        if purpose then
          m.sc = m.sc or {}
          local h = m.sc
          local c = (run.params.plan_crafts or {})[r.name]
          -- params.cap_slow: for a machine planned for fewer than three crafts in ten minutes the cap looks back as
          -- far as three planned crafts take (four hours at most) and allows one craft over, not three. Ten minutes
          -- and three crafts let a machine planned for two crafts an hour make twenty-one: Py logistic science's
          -- powdered quartz ran at 18 times its plan and took half the crushed quartz the glass was planned 96% of.
          local win, slack = 600, 3
          if run.params.cap_slow and c and c > 0 and c * 600 < 3 then win, slack = math.min(3 / c, 14400), 1 end
          if #h == 0 or game.tick - h[#h].tick >= win * 60 / 600 then h[#h + 1] = { tick = game.tick, pf = e.products_finished } end
          while #h > 1 and game.tick - h[1].tick > win * 60 do table.remove(h, 1) end
          local span = (game.tick - h[1].tick) / 60
          if wanted and not main_wanted and c and run.params.side_cap then
            if e.products_finished - h[1].pf > c * span * run.params.side_cap + 2 then
              wanted = false
              capped = true
              run.side_capped = run.side_capped + 1
            end
          end
          -- params.rate_cap: no machine runs faster than that many times its plan over the last ten minutes (plus
          -- three crafts), whatever wants it. Loops and machines with several products kept each other wanted and
          -- spun far past their plan (Py production science, fed where short: 330 recipes above 1.5 times their plan,
          -- the uranium enrichment cascade at 20 to 33 times), taking the intermediates other chains needed and
          -- pouring the rest into by-product chests.
          local makes_target = false
          for _, p in pairs(r.products) do if target[p.name] then makes_target = true end end
          if wanted and c and run.params.rate_cap and not makes_target then
            if e.products_finished - h[1].pf > c * span * run.params.rate_cap + slack then
              -- params.cap_fill: unless a user that is itself behind its plan waits for one of its products. A belt
              -- has to fill once from its end back to each user before that user sees a standing queue, and what a
              -- slow maker's first batches leave in that stretch is hours of its plan: the margin layout's
              -- filtration media (a craft of 200 every five and a half hours a machine) had 254 lying past the trit
              -- breeders, the breeders without any, and the maker held to its cap for three hours more. A user
              -- running ahead of its own plan gets no such leave, so a hog is still bounded, by its own cap.
              local fill = false
              if run.params.cap_fill and run.short.behind_net then
                for _, p in pairs(products) do
                  if p.type == "fluid" then
                    if fhit(run.short.behind_fluid, e, p.name) then fill = true end
                  else
                    local bn = run.short.behind_net[p.name]
                    for net in pairs(drops) do if bn and bn[net] then fill = true end end
                    for u in pairs(hands) do if run.short.behind_at[u] and run.short.behind_at[u][p.name] then fill = true end end
                  end
                end
              end
              -- (params.cap_fill_max: the leave is bounded too, at that many times the plan. Unbounded, Py science 2's
              -- fertilizer-3 ran at 170 times its plan filling a 200-tile belt and took the fish breeder's biomass,
              -- and chemical science's copper cable at 3.8 times took the copper plate that fluidize-coke needed.)
              if fill and run.params.cap_fill_max and e.products_finished - h[1].pf > c * span * run.params.cap_fill_max + slack then fill = false end
              if fill then
                run.cap_filled = (run.cap_filled or 0) + 1
              else
                wanted = false
                capped = true
                run.side_capped = run.side_capped + 1
              end
            end
          end
        end
        -- (A machine held to its cap stays off: a full maker pushing it would start it again.)
        if not wanted and not capped then
          local feeds, pushed = (run.feeds or {})[e.unit_number] or {}, run.short.push_at[e.unit_number] or {}
          for _, ing in pairs(r.ingredients) do
            if ing.type == "fluid" then
              if fhit(run.short.push_fluid, e, ing.name) then wanted = true end
            elseif pushed[ing.name] then
              wanted = true
            else
              local pn = run.short.push_net[ing.name]
              if pn then for net in pairs(feeds) do if pn[net] then wanted = true; break end end end
            end
            if wanted then known = true; break end
          end
        end
        -- (A machine whose outputs could not be traced keeps running. So does one that only destroys a surplus, Py's
        -- burner with a void recipe (sinks.burn): nobody waits for its ash, and it is there to run whenever it is fed.)
        local off = known and not wanted and not (e.name == "py-burner" or r.name:find("-pyvoid", 1, true))
        if FN.dlog then
          local ds = {}
          for n in pairs(drops) do ds[#ds + 1] = tostring(n) end
          local sw = {}
          for _, p in pairs(r.products) do
            local sn = short_net[p.name]
            local ns = {}
            if sn then for n in pairs(sn) do ns[#ns + 1] = tostring(n) end end
            sw[#sw + 1] = p.name .. "<-[" .. table.concat(ns, " ") .. "]"
          end
          FN.dlog(m, "pull recipe " .. r.name .. " drops [" .. table.concat(ds, " ") .. "] waited " .. table.concat(sw, "; ") .. " known " .. tostring(known) .. " wanted " .. tostring(wanted))
        end
        if off then run.pulled_off = run.pulled_off + 1 end
        if off or e.disabled_by_script then e.disabled_by_script = off end
      end
    end
  end
  -- params.meter: every machine held to that many times its planned rate (params.plan_crafts), as a meter would: a
  -- token bucket of one craft that fills at the planned rate, a machine with none left stands until it has one again.
  -- Unlike rate_cap (ten minutes' plan plus three crafts, which for a machine planned at a craft every five minutes is
  -- two and a half times its plan) this holds the slow machines too. The plan run with ideal transport (one pool per
  -- item) makes its target only when no machine runs past its plan: one that does takes what an exactly balanced
  -- neighbour needed. Runs after pull, and only ever switches off what pull left on.
  if run.params.meter and game.tick % 60 == 0 then
    local crafts, held = run.params.plan_crafts or {}, 0
    for _, m in pairs(run.machines) do
      local e = m.e
      if e.valid then
        local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        local c = r and crafts[r.name]
        if c and c > 0 then
          local pf = e.products_finished
          local t = m.mt
          -- (params.meter_start: crafts each recipe's meter starts with in hand, enough to give every user of its
          -- products one craft's worth: without it a machine planned at a craft in three hours keeps a new factory
          -- waiting for its second craft, and chains of them take a day to start.)
          if not t then t = { tok = (run.params.meter_start or {})[r.name] or 1, pf = pf, tick = game.tick }; m.mt = t end
          local rate = c * run.params.meter
          -- (params.meter_fill {k, hours}: for the first hours every meter runs k times faster, a fast start. The
          -- plan-level model has the built logistic science plan make its first pack at hour 36 from empty once every
          -- machine keeps two crafts' worth of each input for itself, and at hour 19 with meters five times faster
          -- for the first twelve.)
          local mf = run.params.meter_fill
          if mf and run.t0 and game.tick - run.t0 < mf[2] * 216000 then rate = rate * mf[1] end
          -- (params.meter_bucket: the seconds of its planned rate a waiting machine may save up, 60 unless given. With a
          -- minute a machine that stood short for an hour has lost that hour for good. A user that takes a big batch
          -- seldom fills its tank of two batches first, and a small steady user on the same pipe gets its share in
          -- bursts: Py chemical science's fusion reactor takes 10,000 pressured water a craft, a craft in two and a
          -- half hours, and its heat exchanger, 100 a craft, ran at a fifth of its rate.)
          t.tok = math.min(t.tok + rate * (game.tick - t.tick) / 60, math.max(t.tok, 1 + rate * (run.params.meter_bucket or 60))) - (pf - t.pf)
          t.pf, t.tick = pf, game.tick
          if t.tok <= 0 then
            held = held + 1
            m.meter_held = true
            e.disabled_by_script = true
          elseif m.meter_held then
            m.meter_held = false
            if not run.params.pull then e.disabled_by_script = false end
          end
        end
      end
    end
    run.metered = held
  end
  -- params.duty: every machine held to that many times its planned rate the way a blueprint can do it with no
  -- combinator of its own: an enable condition on the machine, "clock < K", against a clock signal on a wire over the
  -- poles. The machine works K ticks of every period, K = period x factor x planned rate / its top rate. Three clocks
  -- (10 s, 10 min, 10 h): each machine takes the shortest whose window is a second or more, so slivers get a window
  -- at all (a craft that does not fit one window goes on in the next). Unlike params.meter nothing is saved up, and
  -- every machine on one clock works at the same time.
  if run.params.duty then
    local crafts = run.params.plan_crafts or {}
    if not run.duty_set then
      run.duty_set = true
      local n = { 0, 0, 0, 0 }
      for _, m in pairs(run.machines) do
        local e = m.e
        local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
        local c = r and crafts[r.name]
        if c and c > 0 then
          local top = e.crafting_speed / r.energy
          local d = math.min(1, run.params.duty * c / top)
          if d < 1 then
            for i, period in ipairs({ 600, 36000, 2160000 }) do
              if d * period >= 60 or i == 3 then m.duty = { period = period, k = math.max(1, math.floor(d * period + 0.5)) }; n[i] = n[i] + 1; break end
            end
          else n[4] = n[4] + 1 end
        end
      end
      run.duty_clocks = { ["10s"] = n[1], ["10min"] = n[2], ["10h"] = n[3], free = n[4] }
    end
    local held = 0
    for _, m in pairs(run.machines) do
      if m.duty and m.e.valid then
        local off = (game.tick - run.t0) % m.duty.period >= m.duty.k
        if off then held = held + 1 end
        if off ~= (m.duty_off or false) then m.duty_off = off; m.e.disabled_by_script = off end
      end
    end
    run.metered = held
  end
  -- params.flow: quotas. A machine that has taken more of an item or fluid than its plan allows so far (flow_rates: per
  -- second, times 1.5, plus two crafts' worth) is held while a machine behind its own quota stands short of it, anywhere
  -- in the factory: its inserters bringing that item stop, or for a fluid the machine itself. No user takes what those
  -- behind plan need (Py logistic science: the petri-dish-bacteria machine took all 100 dishes, 12 times its plan, and
  -- the zogna incubator after it got none; meat-to-cyanic took meat at 100 times its plan from its own belt off the
  -- renderer, short of meat itself, while the animal sample on another belt got none). One nobody behind plan waits
  -- behind takes what it likes.
  if run.params.flow and not run.params.no_quotas and game.tick % 60 == 0 and run.short and run.into then
    local secs = (game.tick - run.t0) / 60
    run.quota_held, run.quota_stopped = 0, 0
    -- Pass 1: what each machine took against its quota.
    local over, behind_short = {}, {}
    -- (params.quota_fluid_net: which pipe networks a fluid user behind its plan stands short on.)
    local behind_seg = {}
    local function fluid_segs(e, name)
      local out = {}
      for k = 1, (e.fluids_count or 0) do
        local okf, f = pcall(function() return e.get_fluid_filter(k) end)
        local proto = e.get_fluid_box_prototype(k)
        if proto and proto.index == nil and proto[1] then proto = proto[1] end
        if okf and f and f.name == name and proto and proto.production_type == "input" then
          for _, sgm in pairs(box_segments(e, k)) do out[#out + 1] = sgm end
        end
      end
      return out
    end
    local loop_out, loop_short, out_short = {}, {}, {}
    -- (params.loop_short_reach: the belt networks the short loop users take from, by item; see the hold below.)
    local loop_short_nets = {}
    local loop_short_segs = {}
    local function mark_short(name, e, fluid)
      loop_short[name] = true
      local t = loop_short_nets[name] or {}
      loop_short_nets[name] = t
      for net in pairs((run.feeds or {})[e.unit_number] or {}) do t[net] = true end
      if fluid and run.params.loop_short_reach then
        local sg = loop_short_segs[name] or {}
        loop_short_segs[name] = sg
        for _, id in pairs(fluid_segs(e, name)) do sg[id] = true end
      end
    end
    local in_short = {}
    run.loop_held = 0
    -- params.disposal (recipe -> true): machines the plan has only to get rid of something, every product of theirs
    -- going to a burner or a vent (sinks.burn: blood made into albumin to burn). They take an ingredient last: held
    -- from it while any other user stands short of it, and never counted as waiting behind anyone. Under pull such a
    -- machine runs only when a full maker pushes it; even so it took 1,920 of 2,520 blood an hour, its whole plan,
    -- while the animal samples planned 600 stood short.
    local disp, real_short = run.params.disposal, {}
    for _, m in pairs(run.machines) do
      local e = m.e
      local r = e.valid and (e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe]))
      if r then
        local rates = (run.params.flow_rates or {})[r.name] or {}
        m.fq = m.fq or { pf0 = e.products_finished, c0 = {}, item_of = {} }
        local mine = run.short.at[e.unit_number] or {}
        local o = {}
        for _, ing in pairs(r.ingredients) do
          local c0 = m.fq.c0[ing.name]
          -- (A fluid held in its box counts up to two crafts' worth: Py's olefin barreler filled its box with 1000
          -- olefin while it had no barrels, stood over its quota for hours, and the simik farms waiting for its
          -- barrels never got one.)
          local now = ing.type == "item" and held(e, ing.name) or math.min(e.get_fluid_count(ing.name) or 0, 2 * ing.amount)
          if disp and not disp[r.name] and (mine[ing.name] or (ing.type == "fluid" and run.short.fluid_at[e.unit_number] and run.short.fluid_at[e.unit_number][ing.name])) then
            real_short[ing.name] = true
          end
          if c0 == nil then c0 = now; m.fq.c0[ing.name] = c0 end
          local taken = (e.products_finished - m.fq.pf0) * ing.amount + now - c0
          -- params.loop_first: a loop's own users first. A user outside the loop that makes the item is held from it
          -- while one inside stands short of it and took less than its plan over the last half hour (the window).
          -- Py logistic science's scrondrix loop is planned with no margin: each animal gives 8.3 meat (5 as meat, the
          -- rest by way of its bones) and takes 7.5 to breed, and the 11% over is exactly what the animal samples and
          -- two small users take. Whatever is lost is never grown back, and the loop was dead within two hours of the
          -- starters ending in every run.
          local lf = run.params.loop_first
          -- (lf.fluids: a loop's fluid too. Its outside users are switched off, as a fluid cannot be held at an
          -- inserter.)
          local fshort = ing.type == "fluid" and run.short.fluid_at[e.unit_number] and run.short.fluid_at[e.unit_number][ing.name]
          if lf and (ing.type == "item" or lf.fluids) then
            if (lf.outside[ing.name] or {})[r.name] then
              loop_out[e.unit_number] = loop_out[e.unit_number] or {}
              loop_out[e.unit_number][ing.name] = true
            elseif (lf.inside[ing.name] or {})[r.name] then
              m.lf = m.lf or {}
              local h = m.lf[ing.name]
              if not h then h = { { tick = game.tick, taken = taken } }; m.lf[ing.name] = h end
              if game.tick - h[#h].tick >= 3600 then h[#h + 1] = { tick = game.tick, taken = taken } end
              while #h > 1 and game.tick - h[2].tick >= (lf.window or 1800) * 60 do table.remove(h, 1) end
              local span_w = (game.tick - h[1].tick) / 60
              -- (lf.strict: whenever a user in the loop stands short, however far ahead of its plan it has run. While
              -- the starters flowed, Py logistic science's scrondrix loop ran at 170% of plan; when they ended it was
              -- "ahead" for another half hour, the other users took the meat meanwhile, and the loop stood with
              -- part of a craft's meat in each breeder and no animal left to render.)
              -- (params.loop_short_on: only a loop user that is switched on: one switched off takes nothing. Logistic
              -- science's water barreller, off with nobody needing water barrels, counted as short of barrels, and the
              -- geothermal barreller beside a belt of 254 barrels stood held from them, and the packs behind it.)
              -- (params.loop_fluid_strict: a fluid's loop user counts however far ahead of its plan. Logistic science's
              -- oleochemicals loop (oleochemicals to syngas to refined syngas and back, 250 in and 700 back a turn) ran
              -- at 135 to 149% of plan, so its refined-syngas maker standing short of syngas was "ahead" and held no
              -- one; aromatics-to-plastic, outside, ran at 169% on the same syngas, the loop ran dry at hour 10 and a
              -- fluid loop at zero never restarts.)
              if (mine[ing.name] or fshort) and (lf.strict or (run.params.loop_fluid_strict and ing.type == "fluid") or taken - h[1].taken < (rates[ing.name] or 0) * span_w)
                  and not (run.params.loop_short_on and e.disabled_by_script) then mark_short(ing.name, e, ing.type == "fluid") end
              -- (lf.stock, crafts: the other users also wait while a loop user that is switched on holds less
              -- than that many crafts' worth. What the loop makes then stays in the loop until its own users are
              -- full: the burner layout's scrondrix loop ended with part of a craft's meat in each of three breeders
              -- and no animal left, the samples having taken the rest.)
              if lf.stock and ing.type == "item" and not e.disabled_by_script and held(e, ing.name) < lf.stock * ing.amount then mark_short(ing.name, e) end
            end
          end
          -- params.quota_window (seconds): what it took in that last stretch, not since the start, so that running
          -- ahead early on does not lock a machine out for hours (chemical science's REE concentrate made 10 crafts
          -- against a plan of 2 in 20 minutes at the start, then stood held while reduction waited for its sand).
          local span = secs
          -- (params.cap_slow: a user planned for fewer than three crafts in the window is counted over the time
          -- three planned crafts take, four hours at most, with one craft's worth over, not two. Two crafts over in
          -- half an hour let a user planned for a craft every 45 minutes take six times its plan: Py science 2's
          -- arqad queen, planned 14% of the natural gas barrels, ran at 628% while the arqads planned 86% got a
          -- quarter of theirs.)
          local qwin, qslack = run.params.quota_window, 2
          if run.params.cap_slow and qwin and ing.amount > 0 then
            local cps = (rates[ing.name] or 0) / ing.amount
            if cps > 0 and cps * qwin < 3 then qwin, qslack = math.min(3 / cps, 14400), 1 end
          end
          if qwin then
            m.fq.hist = m.fq.hist or {}
            local h = m.fq.hist[ing.name]
            if not h then h = { { tick = game.tick, taken = taken } }; m.fq.hist[ing.name] = h end
            if game.tick - h[#h].tick >= 3600 then h[#h + 1] = { tick = game.tick, taken = taken } end
            while #h > 1 and game.tick - h[2].tick >= qwin * 60 do table.remove(h, 1) end
            span = (game.tick - h[1].tick) / 60
            taken = taken - h[1].taken
          end
          -- (params.quota_factor: how far ahead of its plan, default 1.5. Supply at plan, a user at 1.4 times its plan
          -- took everything: Py production science's molten steel all 6/s of molten iron, four casting machines none.)
          -- (params.quota_catalyst: not a catalyst the recipe gives back as much of as it takes: taking it deprives
          -- nobody. Logistic science's three brick heaters pass outlet gas on to each other, 100 in and 100 out a
          -- craft; the quota stopped the hot-brick heater as over its share of the gas while the heater before it
          -- stood short of gas, the hot-air maker got no hot bricks, and the packs stopped at hour 3 in one run.)
          local given = 0
          if run.params.quota_catalyst then
            for _, pr in pairs(r.products) do
              if pr.name == ing.name then
                given = given + (pr.amount or ((pr.amount_min or 0) + (pr.amount_max or 0)) / 2) * prob_of(pr)
              end
            end
          end
          if given >= ing.amount then
          elseif taken > (rates[ing.name] or 0) * span * (run.params.quota_factor or 1.5) + ing.amount * qslack then
            o[ing.name] = true
          elseif mine[ing.name] or (ing.type == "fluid" and run.short.fluid_at[e.unit_number] and run.short.fluid_at[e.unit_number][ing.name]) then
            -- (A user outside the loop that makes the item, params.loop_first, counts only while the loop is not
            -- short of it itself: held by that rule it stands short, and counted then it had the quotas hold the
            -- loop's own users in turn, the breeder off its meat for the sample's sake.)
            if disp and disp[r.name] then
            elseif (loop_out[e.unit_number] or {})[ing.name] then out_short[ing.name] = (out_short[ing.name] or 0) + 1
            else
              behind_short[ing.name] = (behind_short[ing.name] or 0) + 1
              if run.params.quota_fluid_net and ing.type == "fluid" then
                behind_seg[ing.name] = behind_seg[ing.name] or {}
                for _, sgm in pairs(fluid_segs(e, ing.name)) do behind_seg[ing.name][sgm] = true end
              end
              -- (lf.quota: who waits behind, of the loop's own users alone.)
              if lf and ing.type == "item" and (lf.inside[ing.name] or {})[r.name] then in_short[ing.name] = true end
            end
          end
        end
        over[e.unit_number] = o
        m.fq.r = r
      end
    end
    for item, n in pairs(out_short) do
      if not loop_short[item] then behind_short[item] = (behind_short[item] or 0) + n end
    end
    -- params.loop_budget: for every item or fluid that comes back round (verify.py: inside = its users at the fewest
    -- steps back to a maker, outside = its other users), a running balance of what its makers made (and starters
    -- brought) less what every user took, counted in crafts finished. A user outside takes it only while the balance
    -- holds a craft of its own: only from a stock that is not falling, so a loop gives away what it has to spare and
    -- no more, whatever margin its plan has. The balance is kept within two crafts of each outside user either way,
    -- so neither an early glut nor an old debt lasts. Chemical science's fish loop is planned with 4% over (62.7 eggs
    -- an hour made, 60.2 used); under the rate cap of twice the plan a trit breeder outside took eggs at 174% of its
    -- plan and the lard renderer fish at 142%, and fish, fish food, filtration media and the pack stopped by hour 8.
    local lbp = run.params.loop_budget
    local lbud = nil
    if lbp then
      run.lb = run.lb or { pf = {}, b = {}, seeded = {}, cap = {} }
      local lb = run.lb
      local made, took = {}, {}
      for _, mm in pairs(run.machines) do
        local e2, r2 = mm.e, mm.fq and mm.fq.r
        if e2.valid and r2 then
          local pf = e2.products_finished
          local last = lb.pf[e2.unit_number]
          lb.pf[e2.unit_number] = pf
          local d = (last and pf > last) and (pf - last) or 0
          if d > 0 then
            for _, p in pairs(r2.products) do
              if lbp.outside[p.name] then
                local amt = p.amount or ((p.amount_min or 0) + (p.amount_max or 0)) / 2
                made[p.name] = (made[p.name] or 0) + d * amt * prob_of(p)
              end
            end
            for _, ing in pairs(r2.ingredients) do
              if lbp.outside[ing.name] then took[ing.name] = (took[ing.name] or 0) + d * ing.amount end
            end
          end
          if not lb.capped_init then
            for _, ing in pairs(r2.ingredients) do
              if (lbp.outside[ing.name] or {})[r2.name] then lb.cap[ing.name] = (lb.cap[ing.name] or 0) + 2 * ing.amount end
            end
          end
        end
      end
      lb.capped_init = true
      for item in pairs(lbp.outside) do
        local key = (lbp.fluid or {})[item] and ("[" .. item .. "]") or item
        local sd = (run.seeded or {})[key] or 0
        local ds = sd - (lb.seeded[item] or 0)
        lb.seeded[item] = sd
        if ds > 0 then made[item] = (made[item] or 0) + ds end
        local cap = lb.cap[item] or 0
        local b = (lb.b[item] or 0) + (made[item] or 0) - (took[item] or 0)
        lb.b[item] = math.max(-cap, math.min(cap, b))
      end
      lbud = lb.b
    end
    -- Pass 2: hold those ahead while someone behind waits.
    -- (run.capped_at: which machine is held from which item right now; such a user does not count as waiting for it
    -- where a maker shares out by demand, params.out_share_mode.)
    run.capped_at = {}
    for _, m in pairs(run.machines) do
      local e = m.e
      local o = e.valid and over[e.unit_number]
      if o then
        local capped, stop, why = {}, false, {}
        -- (Not what a full maker pushes to it: taking that stops no one behind.)
        local feeds, pushed = (run.feeds or {})[e.unit_number] or {}, run.short.push_at[e.unit_number] or {}
        local function is_pushed(ing)
          if ing.type == "fluid" then return FN.fhit and FN.fhit(run.short.push_fluid, e, ing.name) end
          if pushed[ing.name] then return true end
          local pn = run.short.push_net[ing.name]
          if pn then for net in pairs(feeds) do if pn[net] then return true end end end
          return false
        end
        local lfq = run.params.loop_first
        for _, ing in pairs(m.fq.r.ingredients) do
          -- (lf.quota: a loop's own user gives way on the loop's item only to another of the loop's users. Its quota
          -- otherwise held it to one and a half times its plan for the sake of the users outside, and what keeps a
          -- loop alive is that it runs rich: Py science 1's seaweed loop held to its plan stood within four hours.)
          local inside = lfq and lfq.quota and ing.type == "item" and (lfq.inside[ing.name] or {})[m.fq.r.name]
          -- (params.quota_fluid_net: a fluid user is stopped only for one behind on its own pipe network. Steam at
          -- 250 and at 150 degrees runs in pipes of its own, and Py science 2's lignin maker, on the 250 pipe, stood
          -- stopped for a 150 user short elsewhere; the melamine and the plastic behind it stopped.)
          local same = true
          if run.params.quota_fluid_net and ing.type == "fluid" then
            same = false
            for _, sgm in pairs(fluid_segs(e, ing.name)) do if (behind_seg[ing.name] or {})[sgm] then same = true end end
          end
          if o[ing.name] and behind_short[ing.name] and same and not is_pushed(ing) and (not inside or in_short[ing.name]) then
            if ing.type == "fluid" then stop = true else capped[ing.name] = true end
            why[#why + 1] = "quota:" .. ing.name
          end
          if disp and disp[m.fq.r.name] and real_short[ing.name] then
            if ing.type == "fluid" then stop = true else capped[ing.name] = true end
            why[#why + 1] = "disposal:" .. ing.name
            run.disposal_held_s = (run.disposal_held_s or 0) + 1
          end
          -- (params.loop_short_reach: only an outside user that could take what the short loop user waits for: on a
          -- belt network it takes from, or fed by a maker that also feeds it. Logistic science's naphtha barreller
          -- gets its barrels back on a belt of its own from one arqad hive; that loop ran dry, and while it stood
          -- short the geothermal barreller, on another belt beside 187 barrels, stood held for good, and the packs.)
          local reach = true
          -- (A fluid: only a user on a pipe network of a short loop user. Chemical science's ethylene glycol maker
          -- stood switched off whenever the seaweed dryer, the slacked-lime loop's one user, on a pipe of its own, was
          -- short, and the dowfroth, the antimony and the circuits behind it stopped.)
          if run.params.loop_short_reach and ing.type == "fluid" and loop_short[ing.name] then
            local sg, mine_segs = loop_short_segs[ing.name] or {}, fluid_segs(e, ing.name)
            -- (A box with no filter, a barreller's, gives no network: held as before.)
            reach = #mine_segs == 0
            for _, id in pairs(mine_segs) do if sg[id] then reach = true; break end end
          end
          if run.params.loop_short_reach and ing.type == "item" and loop_short[ing.name] then
            reach = false
            local short = loop_short_nets[ing.name] or {}
            local feeds = (run.feeds or {})[e.unit_number] or {}
            if not run.mk_of_net then
              run.mk_of_net = {}
              for mu, nets in pairs(run.drops or {}) do
                for n in pairs(nets) do run.mk_of_net[n] = run.mk_of_net[n] or {}; table.insert(run.mk_of_net[n], mu) end
              end
            end
            for net in pairs(feeds) do
              if short[net] then reach = true; break end
              for _, mu in pairs(run.mk_of_net[net] or {}) do
                for n2 in pairs(run.drops[mu] or {}) do if short[n2] then reach = true; break end end
                if reach then break end
              end
              if reach then break end
            end
          end
          if lbud and (lbp.outside[ing.name] or {})[m.fq.r.name] and (lbud[ing.name] or 0) < ing.amount and not is_pushed(ing) then
            if ing.type == "fluid" then stop = true else capped[ing.name] = true end
            why[#why + 1] = "budget:" .. ing.name
            run.lb_held = (run.lb_held or 0) + 1
          end
          if loop_short[ing.name] and reach and (loop_out[e.unit_number] or {})[ing.name] and not is_pushed(ing) then
            if ing.type == "fluid" then stop = true else capped[ing.name] = true end
            why[#why + 1] = "loop:" .. ing.name
            run.loop_held = run.loop_held + 1
            run.loop_held_s = run.loop_held_s or {}
            run.loop_held_s[ing.name] = (run.loop_held_s[ing.name] or 0) + 1
          end
        end
        -- A returned catalyst stuck in its output (it stands full): it takes that item only from its own loop until
        -- the loop drains. Py production's ulric corral takes a bedding and gives 0 to 1 back onto a two-tile belt
        -- into its own input; a supply belt kept that input full, the loop filled, and the corral stopped for good.
        local returned = {}
        if e.status == defines.entity_status.full_output then
          local out = e.get_output_inventory()
          for _, ing in pairs(m.fq.r.ingredients) do
            if ing.type == "item" and out and out.get_item_count(ing.name) > 0 then returned[ing.name] = true end
          end
        end
        if next(capped) then run.capped_at[e.unit_number] = capped end
        local drops = (run.drops or {})[e.unit_number] or {}
        for _, i in pairs(run.into[e.unit_number] or {}) do
          if i.valid then
            local h = i.held_stack
            if h and h.valid_for_read then m.fq.item_of[i.unit_number] = h.name end
            local it = m.fq.item_of[i.unit_number]
            local net = (run.ins_net or {})[i.unit_number]
            -- (run.brought: which belt network has brought which item into which machine, for the share rule.)
            if it and net then
              run.brought = run.brought or {}
              local bu = run.brought[e.unit_number] or {}
              run.brought[e.unit_number] = bu
              bu[it] = bu[it] or {}
              bu[it][net] = true
            end
            -- (Never one taking from its own return loop, a belt it drops onto: held, its returns could not come back.)
            local own_loop = net ~= nil and drops[net] == true
            local off = it ~= nil and not own_loop and (capped[it] == true or (returned[it] == true and net ~= nil))
            if off then run.quota_held = run.quota_held + 1 end
            if off or i.disabled_by_script then i.disabled_by_script = off end
          end
        end
        if stop then run.quota_stopped = run.quota_stopped + 1; e.disabled_by_script = true end
        -- (Why, for a machine under params.debug_at: what held or stopped it here.)
        if #why > 0 and FN.dlog then FN.dlog(m, "quota/loop " .. (stop and "stopped " or "held ") .. table.concat(why, " ")) end
      end
    end
  end
  -- --flow: a starved loop gets its carriers. A machine that has waited two minutes running for a loop's carrier
  -- (barrels, cages, bricks), while no maker of it stands with a full output, gets five minutes of its planned use (at
  -- least a craft's worth); then two more minutes. Py science 2's barrel loop never started: its water-barrel filler had
  -- no empty barrels, and the animals that give barrels back get them only with water barrels. (A ring with too many
  -- locks: a full maker stops this.)
  -- (params.bootstrap: this alone, under another flow control such as the factory-flow mod: a player's carriers.)
  -- params.carrier_kit: as a player's kit. Only the empty form is handed in (a carrier some recipe makes from no other
  -- carrier: barrel, cage, stone brick; a caged scrondrix handed in came with the scrondrix, and the logistic factory
  -- took 520 of them in eight hours, nearly half its animals), and with "warmup" only during the warm-up.
  if (run.params.flow or run.params.bootstrap) and game.tick % 60 == 0 and run.short
      and not (run.params.carrier_kit == "warmup" and run.phase ~= "warmup") then
    local carrier = {}
    for _, n in pairs(run.params.seed_carriers or {}) do carrier[n] = true end
    if run.params.carrier_kit then
      if not run.carrier_base then
        run.carrier_base = {}
        for _, rp in pairs(prototypes.recipe) do
          local from_carrier, any = false, false
          for _, ing in pairs(rp.ingredients) do any = true; if carrier[ing.name] then from_carrier = true end end
          if any and not from_carrier then
            for _, p in pairs(rp.products) do if carrier[p.name] and p.type == "item" then run.carrier_base[p.name] = true end end
          end
        end
      end
      carrier = run.carrier_base
    end
    -- (A maker counts as standing full of a carrier only while its output holds that carrier: Py logistic science's
    -- mukmoux render stood full of programmable speakers, its catalyst, with no cage in its output; counted full for
    -- every product, it kept the kit from ever priming the cage ring, and the render and the caging machine waited
    -- on each other for good.)
    local full = {}
    for _, m in pairs(run.machines) do
      local e = m.e
      if e.valid and (e.status == defines.entity_status.full_output or e.status == defines.entity_status.waiting_for_space_in_destination) then
        local r = e.get_recipe()
        local out = r and e.get_inventory(defines.inventory.crafter_output)
        if r then for _, p in pairs(r.products) do
          if p.type ~= "item" or not out or out.get_item_count(p.name) > 0 then full[p.name] = true end
        end end
      end
    end
    run.bootstrapped = run.bootstrapped or {}
    for _, m in pairs(run.machines) do
      local e = m.e
      local wants = e.valid and run.short.at[e.unit_number]
      m.cshort = m.cshort or {}
      for item in pairs(m.cshort) do if not (wants and wants[item]) then m.cshort[item] = nil end end
      if wants then
        local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        for item in pairs(wants) do
          if carrier[item] and r then
            m.cshort[item] = m.cshort[item] or game.tick
            -- (params.kit_after_s: after that long short, not two minutes)
            if game.tick - m.cshort[item] >= (run.params.kit_after_s or 120) * 60 and not full[item] then
              local amount = 1
              for _, ing in pairs(r.ingredients) do if ing.name == item then amount = ing.amount end end
              local rate = ((run.params.demand_of or {})[r.name] or {})[item] or 0
              local ok, done = pcall(function() return e.insert { name = item, count = math.max(amount, math.ceil(rate * 300)) } end)
              if ok and done and done > 0 then
                run.bootstrapped[item] = (run.bootstrapped[item] or 0) + done
                if run.phase == "measure" then
                  run.bootstrapped_measure = run.bootstrapped_measure or {}
                  run.bootstrapped_measure[item] = (run.bootstrapped_measure[item] or 0) + done
                end
              end
              m.cshort[item] = game.tick
            end
          end
        end
      end
    end
  end
  if run.params.flow and game.tick % 60 == 0 and run.short and run.gates then
    local overflow = {}
    for _, n in pairs(run.params.overflow or {}) do overflow[n] = true end
    run.gates_closed = 0
    for _, g in pairs(run.gates) do
      if g.e.valid then
        -- Closed too unless a machine dropping onto the belt stands with a full output: the overflow only takes what
        -- would stop a maker. (Py's wood processing units say "waiting for space in destination" when full.) (Py science 2: barrels the animals give back went past the water-barrel filler while it
        -- was full, on to the sink, which kept the last 54 there, 60 tiles past the filler waiting for them.)
        if not g.makers then
          g.makers = {}
          for _, m in pairs(run.machines) do
            if m.e.valid and (run.drops[m.e.unit_number] or {})[g.net] then g.makers[#g.makers + 1] = m.e end
          end
          -- params.loop_first: the port of a belt that a loop's own item is put onto stays shut. The moss farm drops
          -- its catalyst onto a belt back to itself and on to the next moss machine; standing full of moss it opened
          -- that belt's overflow, and the catalyst left the factory (46 coarse left of 190).
          -- (And, with params.carrier_kit, the port of a belt a carrier is put onto: no overflow takes a carrier.)
          local lf = run.params.loop_first or (run.params.carrier_kit and { inside = {} })
          local keep = run.params.carrier_kit and run.params.void_except or {}
          if lf then
            for _, me in pairs(g.makers) do
              local onto = ((run.onto or {})[me.unit_number] or {})[g.net] or {}
              local mr
              for _, mm in pairs(run.machines) do if mm.e == me then mr = me.get_recipe() or (mm.plan_recipe and prototypes.recipe[mm.plan_recipe]) end end
              -- (params.loop_port_catalyst: only a catalyst, an item its maker also takes, or a carrier. Py science
              -- 2's third mulcher drops its fertilizer past the sap tree nursery, the belt's only user, toward the
              -- port: shut, 330 fertilizer stood there, the mulcher stood full, and a third of the arqads' saps with it.)
              local takes = {}
              for _, i in pairs(mr and mr.ingredients or {}) do takes[i.name] = true end
              for _, p in pairs(mr and mr.products or {}) do
                if p.type == "item" and (lf.inside[p.name] or keep[p.name]) and (onto[p.name] or onto["*"])
                    and (keep[p.name] or not run.params.loop_port_catalyst or takes[p.name]) then g.loop = true end
              end
            end
            if g.loop then run.loop_gates = (run.loop_gates or 0) + 1 end
          end
        end
        local close = true
        for _, e in pairs(g.makers) do
          if e.valid and not e.disabled_by_script and (e.status == defines.entity_status.full_output or e.status == defines.entity_status.full_burnt_result_output
              or e.status == defines.entity_status.waiting_for_space_in_destination) then
            -- (Only one that makes something else too, or burns fuel to ash: one making only what the belt carries
            -- just has no more users and should stop, not pour into the overflow.)
            local r = e.get_recipe()
            local n = 0
            for _ in pairs(r and r.products or {}) do n = n + 1 end
            if not r or n > 1 or e.status == defines.entity_status.full_burnt_result_output then close = false; break end
          end
        end
        for item, nets in pairs(run.short.net) do if overflow[item] and nets[g.net] then close = true; break end end
        if g.loop then close = true end
        if close then run.gates_closed = run.gates_closed + 1 end
        if close ~= (g.closed or false) then
          g.closed = close
          if g.wired then pcall(function() g.e.get_or_create_control_behavior().circuit_enable_disable = close end) end
        end
      end
    end
  end
  -- params.fluid_gates: a fluid overflow (the infinity pipe at a 0/s fluid output, or a block's local fluid sink) keeps
  -- its pipes at most nine tenths full, so users' boxes fill, and at most four tenths while a maker of that fluid on
  -- the same pipes stands full (no room for a batch) and no user there waits for it. Held at half full for good, users
  -- whose craft takes half their box (the game sizes a machine's box at about twice its recipe's amount) never filled
  -- it: Py production science's treated wood held 56 and 86 of the 100 creosote a craft takes, the shell printer 48
  -- of 50 fetal serum. Shut until a maker stood full, they never opened: pull switches makers off before they fill.
  if run.params.fluid_gates and run.fgates and run.short and game.tick % 60 == 0 then
    run.fgates_open = 0
    -- (Its pipe network by the infinity pipe's own box; else, not knowing it, any maker of that fluid anywhere.)
    local function hit(tab, g, name)
      local t = tab and tab[name]
      if not t then return false end
      if t.any then return true end
      local ok, id = pcall(function() return g.e.get_fluid_segment_id(1) end)
      if ok and id then return t[id] == true end
      return next(t) ~= nil
    end
    for _, g in pairs(run.fgates) do
      if g.e.valid then
        local name = g.filter.name
        local open = hit(run.short.push_fluid, g, name) and not hit(run.short.fluid, g, name)
        if open then run.fgates_open = run.fgates_open + 1; g.opened = (g.opened or 0) + 1 end
        -- (What it saw, for the report: its network, and seconds a maker stood full / a user waited there.)
        local ok, id = pcall(function() return g.e.get_fluid_segment_id(1) end)
        g.seg = ok and id or g.seg
        if hit(run.short.push_fluid, g, name) then g.push_s = (g.push_s or 0) + 1 end
        if hit(run.short.fluid, g, name) then g.short_s = (g.short_s or 0) + 1 end
        if open ~= g.open then
          g.open = open
          pcall(function() g.e.set_infinity_pipe_filter({ name = name, percentage = open and 0.4 or 0.9, mode = "at-most", temperature = g.filter.temperature }) end)
        end
      end
    end
  end
  if run.params.governor and game.tick % 60 == 0 then
    local secs = (game.tick - run.t0) / 60
    local factor = run.params.governor_factor or 2
    -- Item -> belt networks along which some machine stands short of it.
    local starved = {}
    for _, m in pairs(run.machines) do
      local e = m.e
      if e.valid and (e.status == defines.entity_status.item_ingredient_shortage or e.status == defines.entity_status.no_ingredients) then
        local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        local inv = r and e.get_inventory(defines.inventory.crafter_input)
        local feeds = run.feeds and run.feeds[e.unit_number]
        if inv and feeds then
          for _, ing in pairs(r.ingredients) do
            if ing.type == "item" and inv.get_item_count(ing.name) < ing.amount then
              local s = starved[ing.name] or {}
              for net in pairs(feeds) do s[net] = true end
              starved[ing.name] = s
            end
          end
        end
      end
    end
    run.held = 0
    for _, m in pairs(run.machines) do
      local e = m.e
      if e.valid then
        local r = e.get_recipe() or (m.plan_recipe and prototypes.recipe[m.plan_recipe])
        local g = r and run.params.governor[r.name]
        local hold = false
        if g then
          m.gov0 = m.gov0 or e.products_finished
          local feeds = run.feeds and run.feeds[e.unit_number]
          -- (Plus 10 crafts: a machine planned at 0.0001 crafts/s is a few crafts ahead for hours after a warm start, and
          -- holding it at 1 times its plan plus 3 stopped the rare things such machines make.)
          if feeds and e.products_finished - m.gov0 > g * secs * factor + 10 then
            for _, ing in pairs(r.ingredients) do
              local s = ing.type == "item" and starved[ing.name]
              if s then for net in pairs(feeds) do if s[net] then hold = true; break end end end
              if hold then break end
            end
          end
        end
        if hold then run.held = run.held + 1 end
        if hold or e.disabled_by_script then e.disabled_by_script = hold end
      end
    end
  end
  if run.phase == "warmup" and game.tick - run.t0 >= run.warmup then begin_measure(run) end
  if run.phase == "measure" then
    local t = game.tick - run.m0
    if t > 0 and t % SAMPLE == 0 then sample(run) end
    if t >= run.measure then finish(run) end
  end
end)

-- The flow simulator's model (tools/flow-sim): the factory as built and as it stands now, every entity on the run's
-- surface with what the simulator needs of it (recipes, speeds, inventories, belts and their contents with positions,
-- fluid boxes and segments, circuit connections and settings, flow combinators' programs), plus the check's own
-- records (sources, sinks, the run's params). Written to script-output/<path> as JSON. Called after the build with
-- params.export_model, or live from a probe (fo-check export-live): flow_sim_export("flow-sim-live.json").
function flow_sim_export(path)
  local run = storage.run
  if not run or not run.machines or not run.machines[1] then return "no run" end
  local surface = run.machines[1].e.surface
  local W = defines.wire_connector_id
  local out = { version = 1, tick = game.tick, t0 = run.t0, warmup = run.warmup, measure = run.measure, phase = run.phase, entities = {}, recipes = {}, items = {}, fluids = {} }
  local need_recipe, need_item = {}, {}
  local function sig(s) if not s then return nil end return { type = s.type or "item", name = s.name } end
  local function cond(c)
    if not c then return nil end
    return { first = sig(c.first_signal), second = sig(c.second_signal), constant = c.constant, comparator = c.comparator }
  end
  local function try(f) local ok, v = pcall(f); if ok then return v end end
  local function contents(inv)
    if not (inv and inv.valid) then return nil end
    local t = {}
    for _, it in pairs(inv.get_contents()) do t[it.name] = (t[it.name] or 0) + it.count; need_item[it.name] = true end
    return t
  end
  local CONNS = { "circuit_red", "circuit_green", "combinator_input_red", "combinator_input_green", "combinator_output_red", "combinator_output_green" }
  local function nets(e)
    local t, any = {}, false
    for _, c in pairs(CONNS) do
      local id = W[c]
      local n = id and try(function() local cn = e.get_circuit_network(id); return cn and cn.network_id end)
      if n then t[c] = n; any = true end
    end
    return any and t or nil
  end
  -- the check's own records, by unit number
  local mrec, srcs, sinks = {}, {}, {}
  for _, m in pairs(run.machines) do if m.e.valid then mrec[m.e.unit_number] = m end end
  for _, s in pairs(run.sources or {}) do
    if s.chest and s.chest.valid then
      local keep = {}
      for _, k in pairs(s.keep or {}) do keep[#keep + 1] = { name = k.name, count = k.count }; need_item[k.name] = true end
      srcs[#srcs + 1] = { chest = s.chest.unit_number, loader = s.loader and s.loader.valid and s.loader.unit_number or nil, keep = keep, rate = s.rate }
    end
  end
  for _, s in pairs(run.sinks or {}) do
    if s.chest and s.chest.valid then
      sinks[#sinks + 1] = { chest = s.chest.unit_number, gate = s.gate and s.gate.valid and s.gate.unit_number or nil,
        belt = s.belt and s.belt.valid and s.belt.unit_number or nil, loader = s.loader and s.loader.valid and s.loader.unit_number or nil,
        overflow = s.overflow or nil, mixed = s.mixed or nil, ["local"] = s["local"] or nil, target = s.target or nil, pos = s.pos }
    end
  end
  out.sources, out.sinks = srcs, sinks
  -- the check's scripts' records: machines its loop starters top up, relief exits' chests, the carrier kit's carriers
  local primes = {}
  for _, p in pairs(run.primes or {}) do
    if p.e and p.e.valid then primes[#primes + 1] = { machine = p.e.unit_number, pf0 = p.pf0, topups = p.topups or 0, given = p.given } end
  end
  out.primes = primes
  local rxc = {}
  for _, c in pairs(run.rx_chests or {}) do if c.e and c.e.valid then rxc[#rxc + 1] = c.e.unit_number end end
  out.rx_chests = rxc
  local rxd = {}
  for u in pairs(run.rx_done or {}) do rxd[#rxd + 1] = u end
  out.rx_done = rxd
  out.budget = run.budget
  out.seeded = run.seeded
  out.bootstrapped = run.bootstrapped
  -- (the kit's base carriers, by the check's rule: every recipe in the game with ingredients, none of them a carrier,
  -- that makes a carrier)
  local sc = {}
  for _, n in pairs(run.params.seed_carriers or {}) do sc[n] = true end
  local base = {}
  if next(sc) then
    for _, r in pairs(prototypes.recipe) do
      local ok_r = #r.ingredients > 0
      for _, i in pairs(r.ingredients) do if sc[i.name] then ok_r = false end end
      if ok_r then for _, pr in pairs(r.products) do if pr.type == "item" and sc[pr.name] then base[pr.name] = true end end end
    end
  end
  local bl = {}
  for n in pairs(base) do bl[#bl + 1] = n end
  out.carrier_base = bl
  for _, e in pairs(surface.find_entities_filtered {}) do
    if e.valid and e.unit_number and e.type ~= "character" then
      local t = e.type
      local bb = e.bounding_box
      local x = { id = e.unit_number, name = e.name, type = t, pos = { e.position.x, e.position.y }, dir = e.direction, nets = nets(e),
        bbox = { bb.left_top.x, bb.left_top.y, bb.right_bottom.x, bb.right_bottom.y } }
      local cb = try(function() return e.get_control_behavior() end)
      if cb then
        local c = {}
        c.enable = try(function() return cb.circuit_enable_disable end) or nil
        if c.enable then c.condition = try(function() return cond(cb.circuit_condition) end) end
        c.read_contents = try(function() return cb.circuit_read_contents end) or try(function() return cb.read_contents end) or nil
        c.read_mode = try(function() return cb.read_contents_mode end)
        c.in_crafting = try(function() return cb.include_in_crafting end)
        c.read_working = try(function() return cb.circuit_read_working end) or nil
        if c.read_working then c.working_signal = try(function() return sig(cb.circuit_working_signal) end) end
        c.read_finished = try(function() return cb.circuit_read_recipe_finished end) or nil
        if c.read_finished then c.finished_signal = try(function() return sig(cb.circuit_recipe_finished_signal) end) end
        c.read_hand = try(function() return cb.circuit_read_hand_contents end) or nil
        if c.read_hand then c.hand_mode = try(function() return cb.circuit_hand_read_mode end) end
        c.set_filters = try(function() return cb.circuit_set_filters end) or nil
        if t == "decider-combinator" or t == "arithmetic-combinator" then
          c.parameters = try(function()
            local p = cb.parameters
            if t == "decider-combinator" then
              local cs, os = {}, {}
              for _, q in pairs(p.conditions or {}) do
                cs[#cs + 1] = { first = sig(q.first_signal), second = sig(q.second_signal), constant = q.constant, comparator = q.comparator,
                  compare_type = q.compare_type, first_nets = q.first_signal_networks, second_nets = q.second_signal_networks }
              end
              for _, o in pairs(p.outputs or {}) do
                os[#os + 1] = { signal = sig(o.signal), copy = o.copy_count_from_input, constant = o.constant, nets = o.networks }
              end
              return { conditions = cs, outputs = os }
            end
            return { first = sig(p.first_signal), second = sig(p.second_signal), first_constant = p.first_constant, second_constant = p.second_constant,
              operation = p.operation, output = sig(p.output_signal), first_nets = p.first_signal_networks, second_nets = p.second_signal_networks }
          end)
        elseif t == "constant-combinator" then
          c.signals = try(function()
            local s = {}
            if cb.enabled == false then return s end
            for _, sec in pairs(cb.sections) do
              if sec.active ~= false then
                for _, f in pairs(sec.filters or {}) do
                  if f.value and f.value.name then s[#s + 1] = { signal = { type = f.value.type or "item", name = f.value.name }, count = f.min or 0 } end
                end
              end
            end
            return s
          end)
        end
        if next(c) then x.control = c end
      end
      x.disabled_by_script = try(function() return e.disabled_by_script end) or nil
      x.active = try(function() return e.active end)
      x.status = try(function() return e.status end)
      if t == "assembling-machine" or t == "furnace" or t == "rocket-silo" then
        local r = try(function() return e.get_recipe() end)
        local m = mrec[e.unit_number]
        local rn = r and r.name or (m and m.plan_recipe)
        x.recipe = rn
        x.plan_recipe = m and m.plan_recipe or nil
        if rn then need_recipe[rn] = true end
        x.speed = try(function() return e.crafting_speed end)
        x.productivity = try(function() return e.productivity_bonus end)
        x.progress = try(function() return e.crafting_progress end)
        x.bonus_progress = try(function() return e.bonus_progress end)
        x.finished = try(function() return e.products_finished end)
        x.input = contents(try(function() return e.get_inventory(defines.inventory.crafter_input) end))
        x.output = contents(try(function() return e.get_inventory(defines.inventory.crafter_output) end))
        x.modules = contents(try(function() return e.get_inventory(defines.inventory.crafter_modules) end))
        x.place_result = try(function() local v = e.prototype.vector_to_place_result; return v and { v[1] or v.x, v[2] or v.y } end)
        x.drop_position = try(function() return { e.drop_position.x, e.drop_position.y } end)
        x.flow = m and m.flow or nil
        x.cell = m and m.cell and m.cell.valid and m.cell.unit_number or nil
        local b = try(function() return e.burner end)
        if b then
          x.burner = { fuel = contents(b.inventory), burnt = contents(b.burnt_result_inventory),
            burning = try(function() local cb = b.currently_burning; return cb and (type(cb.name) == "string" and cb.name or cb.name.name) end),
            remaining = b.remaining_burning_fuel, effectivity = try(function() return e.prototype.burner_prototype.effectivity end),
            categories = try(function() local s = {}; for k in pairs(e.prototype.burner_prototype.fuel_categories) do s[#s + 1] = k end; return s end) }
          x.energy_usage = try(function() return e.prototype.get_max_energy_usage(e.quality) end) or try(function() return e.prototype.energy_usage end)
          x.consumption = try(function() return e.consumption_bonus end)
        end
      end
      -- fluid boxes (machines, pipes, pumps, valves, tanks, voids)
      local nf = try(function() return e.fluids_count end) or 0
      if nf > 0 then
        local boxes = {}
        for i = 1, nf do
          local proto = try(function() local p = e.get_fluid_box_prototype(i); if p and p.index == nil and p[1] then p = p[1] end; return p end)
          local f = try(function() return e.get_fluid(i) end)
          local flt = try(function() return e.get_fluid_filter(i) end)
          if f then need_item["fluid:" .. f.name] = true end
          -- (What the box connects to: a machine's own box is no part of its pipes' segment in 2.1; the segments and
          -- the other boxes its connections reach.)
          local links = try(function()
            local l = {}
            for _, c in pairs(e.get_fluid_box_pipe_connections(i) or {}) do
              local tg = c.target
              if tg and tg.valid then
                local j = c.target_fluidbox_index or 1
                local seg = try(function() return tg.has_fluid_segment(j) and tg.get_fluid_segment_id(j) or nil end)
                l[#l + 1] = { entity = tg.unit_number, box = j, segment = seg, flow = c.flow_direction }
              end
            end
            return l
          end)
          boxes[#boxes + 1] = { i = i, links = links, segment = try(function() return e.has_fluid_segment(i) and e.get_fluid_segment_id(i) or nil end),
            capacity = try(function() return e.get_fluid_capacity(i) end), kind = proto and proto.production_type or nil,
            filter = flt and flt.name or nil, fluid = f and { name = f.name, amount = f.amount, temperature = f.temperature } or nil }
        end
        x.boxes = boxes
      end
      if t == "infinity-pipe" then x.infinity = try(function() local f = e.get_infinity_pipe_filter(); return f and { name = f.name, mode = f.mode, percentage = f.percentage, temperature = f.temperature } end) end
      if t == "valve" then x.valve = try(function() return { threshold = e.prototype.valve_threshold or e.valve_threshold_override, mode = e.prototype.valve_mode } end) end
      if t == "inserter" then
        x.pickup_pos = { e.pickup_position.x, e.pickup_position.y }
        x.drop_pos = { e.drop_position.x, e.drop_position.y }
        -- (Right after the build an inserter's targets are not set yet: what stands at its pickup and drop positions.)
        local function at(p)
          for _, y in pairs(surface.find_entities_filtered { area = { { p.x - 0.05, p.y - 0.05 }, { p.x + 0.05, p.y + 0.05 } } }) do
            if y.unit_number and y.type ~= "inserter" and y.type ~= "electric-pole" and y.name ~= "flow-combinator-output" then return y.unit_number end
          end
        end
        x.pickup = try(function() return e.pickup_target and e.pickup_target.unit_number end) or at(e.pickup_position)
        x.drop = try(function() return e.drop_target and e.drop_target.unit_number end) or at(e.drop_position)
        x.stack = try(function() return e.inserter_target_pickup_count end)
        x.rotation = try(function() return e.prototype.get_inserter_rotation_speed(e.quality) end) or try(function() return e.prototype.inserter_rotation_speed end)
        x.extension = try(function() return e.prototype.get_inserter_extension_speed(e.quality) end) or try(function() return e.prototype.inserter_extension_speed end)
        x.use_filters = try(function() return e.use_filters end)
        x.filter_mode = try(function() return e.inserter_filter_mode end)
        x.filters = try(function()
          local fs = {}
          for k = 1, e.filter_slot_count do local f = e.get_filter(k); if f then fs[#fs + 1] = type(f) == "table" and f.name or f end end
          return fs
        end)
        x.hand = try(function() local h = e.held_stack; return h.valid_for_read and { name = h.name, count = h.count } or nil end)
        x.drop_chest_only = nil
      end
      if t == "transport-belt" or t == "underground-belt" or t == "splitter" or t == "loader" or t == "loader-1x1" or t == "linked-belt" then
        x.belt_speed = try(function() return e.prototype.belt_speed end)
        x.ug = t == "underground-belt" and e.belt_to_ground_type or nil
        x.ug_pair = t == "underground-belt" and (try(function() return e.underground_belt_neighbour and e.underground_belt_neighbour.unit_number end)
          or try(function() return e.neighbours and e.neighbours.unit_number end)) or nil
        x.outputs = try(function() local o = {}; for _, b in pairs(e.belt_neighbours.outputs) do o[#o + 1] = b.unit_number end; return o end)
        x.inputs = try(function() local o = {}; for _, b in pairs(e.belt_neighbours.inputs) do o[#o + 1] = b.unit_number end; return o end)
        x.lanes = {}
        for l = 1, (try(function() return e.get_max_transport_line_index() end) or 0) do
          local tl = e.get_transport_line(l)
          local items = {}
          for _, d in pairs(try(function() return tl.get_detailed_contents() end) or {}) do
            items[#items + 1] = { d.stack.name, d.stack.count, d.position }
            need_item[d.stack.name] = true
          end
          x.lanes[l] = { length = try(function() return tl.line_length end), items = items }
        end
        if t == "splitter" then
          x.splitter = { input = try(function() return e.splitter_input_priority end), output = try(function() return e.splitter_output_priority end),
            filter = try(function() local f = e.splitter_filter; return f and (type(f) == "table" and f.name or f) end) }
        end
        if t == "loader" or t == "loader-1x1" then
          x.loader_type = e.loader_type
          x.container = try(function() return e.loader_container and e.loader_container.unit_number end)
        end
      end
      if t == "container" or t == "infinity-container" or t == "logistic-container" then
        x.contents = contents(try(function() return e.get_inventory(defines.inventory.chest) end))
        x.slots = try(function() return #e.get_inventory(defines.inventory.chest) end)
      end
      if e.name == "flow-combinator" and remote.interfaces["flow-combinator"] then
        local g = remote.call("flow-combinator", "get", e.unit_number)
        if g then x.flow_cfg = g.cfg; x.flow_mem = g.mem; x.flow_count = g.count; x.flow_out = { red = g.red, green = g.green } end
      end
      if t == "electric-pole" then x.pole = true end
      out.entities[#out.entities + 1] = x
    end
  end
  -- recipes and items referenced
  for _, x in pairs(out.entities) do if x.flow_cfg then end end
  for rn in pairs(need_recipe) do
    local r = prototypes.recipe[rn]
    if r then
      local ings, prods = {}, {}
      for _, i in pairs(r.ingredients) do
        ings[#ings + 1] = { type = i.type, name = i.name, amount = i.amount, min_temp = try(function() return i.minimum_temperature end), max_temp = try(function() return i.maximum_temperature end) }
        if i.type == "item" then need_item[i.name] = true end
      end
      for _, p in pairs(r.products) do
        prods[#prods + 1] = { type = p.type, name = p.name, amount = p.amount, amount_min = p.amount_min, amount_max = p.amount_max,
          probability = prob_of(p), extra_fraction = p.extra_count_fraction, temperature = p.temperature,
          ignored_by_productivity = p.ignored_by_productivity }
        if p.type == "item" then need_item[p.name] = true end
      end
      out.recipes[rn] = { energy = r.energy, category = try(function() return r.category end), ingredients = ings, products = prods,
        max_productivity = try(function() return r.maximum_productivity end) }
    end
  end
  -- (every fluid of the recipes: the loop starters' temperature falls back to a fluid's default)
  for _, r in pairs(out.recipes) do
    for _, x in pairs(r.ingredients) do if x.type == "fluid" then need_item["fluid:" .. x.name] = true end end
    for _, x in pairs(r.products) do if x.type == "fluid" then need_item["fluid:" .. x.name] = true end end
  end
  for n in pairs(need_item) do
    if n:sub(1, 6) == "fluid:" then
      local fp = prototypes.fluid[n:sub(7)]
      if fp then out.fluids[n:sub(7)] = { default = fp.default_temperature, max = fp.max_temperature } end
    end
    if n:sub(1, 6) ~= "fluid:" then
      local it = prototypes.item[n]
      if it then
        out.items[n] = { stack = it.stack_size, fuel = try(function() return it.fuel_value end) or 0, burnt = try(function() return it.burnt_result and it.burnt_result.name end),
          -- (Factorio 2.0: fuel_categories, a list; 1.1's fuel_category is gone. A burner takes only fuels of its
          -- categories: chem's meat-to-phosphate atomizer burns coal, not the meat it works.)
          fuel_categories = try(function() local s = {}; for _, c in pairs(it.fuel_categories or {}) do s[#s + 1] = type(c) == "string" and c or c.name end; return s end) }
      end
    end
  end
  -- the run's params, without the blueprint
  local p = {}
  for k, v in pairs(run.params) do if type(v) ~= "string" or #v < 2000 then p[k] = v end end
  out.params = p
  local json = helpers.table_to_json(out)
  helpers.write_file(path, json, false, 0)
  return "wrote " .. path .. " (" .. #out.entities .. " entities, " .. #json .. " bytes)"
end

commands.add_command("verify_clear", "Forget any blueprint pieces sent so far.", function()
  storage.buf = {}
  reply { ok = true }
end)

commands.add_command("verify_append", "Append a piece of the blueprint string to verify.", function(c)
  storage.buf = storage.buf or {}
  storage.buf[#storage.buf + 1] = c.parameter or ""
  reply { ok = true, pieces = #storage.buf }
end)

commands.add_command("verify_start", "Build the blueprint sent with /verify_append and run it. Parameter: JSON {warmup_s, measure_s, speed, inserter_capacity, belt_stack_size, productivity}.", function(c)
  local params = {}
  if c.parameter and c.parameter ~= "" then params = helpers.json_to_table(c.parameter) or {} end
  local ok, result = pcall(start, params)
  if ok then reply(result) else reply { error = tostring(result) } end
end)

commands.add_command("verify_status", "Where a verify run is.", function()
  local run = storage.run
  if not run then reply { phase = "idle", tick = game.tick }; return end
  local at = game.tick - run.t0
  -- How it is going: machines working now, the targets' crafts so far, and what flow control holds back.
  local working, made = 0, 0
  local target = {}
  for _, n in pairs(run.params.pull_wanted or run.params.targets or {}) do target[n] = true end
  for _, m in pairs(run.machines or {}) do
    if m.e.valid then
      if m.e.status == defines.entity_status.working then working = working + 1 end
      local r = m.e.get_recipe()
      if r then for _, p in pairs(r.products) do if target[p.name] then made = made + m.e.products_finished end end end
    end
  end
  local st = { phase = run.phase, tick = game.tick, game_s = at / 60, total_s = (run.warmup + run.measure) / 60, speed = game.speed, report = run.phase == "done" and REPORT or nil,
    working = working, machines = #(run.machines or {}), target_crafts = made, off = run.pulled_off, held = run.quota_held, stopped = run.quota_stopped, gates = run.gates_closed,
    capped = run.side_capped, metered = run.metered, belt_held = run.belt_held, fgates = run.fgates and #run.fgates or nil, fgates_open = run.fgates_open }
  -- (Under the factory-flow mod: what it is doing.)
  if remote.interfaces["factory-flow"] then
    local s = remote.call("factory-flow", "status") or {}
    st.off, st.held, st.stopped, st.gates, st.capped = s.off, s.held, s.stopped, s.gates_closed, s.capped
  end
  reply(st)
end)
