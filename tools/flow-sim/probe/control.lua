-- The game's prototypes as the flow simulator's model builder needs them (crates/flow-sim/src/model): what the
-- optimizer's game data (the exporter mod's file) leaves out or rounds, read from the game itself. Run by
-- tools/flow-sim/dump_protos.py over RCON (/flow_sim_protos); written to script-output/flow-sim-protos.json.

local TYPES = {
  "assembling-machine", "furnace", "rocket-silo", "beacon", "inserter", "transport-belt", "underground-belt", "splitter",
  "loader", "loader-1x1", "linked-belt", "container", "infinity-container", "logistic-container", "pipe", "pipe-to-ground",
  "infinity-pipe", "storage-tank", "pump", "valve", "electric-pole", "constant-combinator", "decider-combinator",
  "arithmetic-combinator", "electric-energy-interface", "roboport", "lamp", "boiler", "generator", "mining-drill",
}

local function try(f) local ok, v = pcall(f); if ok then return v end end
local function vec(v) if not v then return nil end return { v.x or v[1], v.y or v[2] } end
local function box(b) if not b then return nil end return { b.left_top.x, b.left_top.y, b.right_bottom.x, b.right_bottom.y } end
local function set(t) if not t then return nil end local o = {}; for k, v in pairs(t) do o[#o + 1] = type(k) == "string" and k or v end; table.sort(o); return o end
local function name_of(x) if x == nil then return nil end if type(x) == "string" then return x end return x.name end

local function effects(e)
  if not e then return nil end
  return { speed = e.speed, productivity = e.productivity, consumption = e.consumption, pollution = e.pollution, quality = e.quality }
end

local function conns(list)
  local out = {}
  for _, c in pairs(list or {}) do
    local ps = {}
    for _, p in pairs(c.positions or {}) do ps[#ps + 1] = vec(p) end
    out[#out + 1] = { direction = c.direction, positions = ps, position = vec(c.position), flow_direction = c.flow_direction,
      connection_type = c.connection_type, max_underground_distance = c.max_underground_distance,
      categories = set(c.connection_category), linked = c.linked_connection_id }
  end
  return out
end

local function entity(p)
  local x = { type = p.type, hidden = p.hidden, collision_box = box(p.collision_box), selection_box = box(p.selection_box), tile_width = p.tile_width, tile_height = p.tile_height,
    flags = set(p.flags), collision_layers = try(function() return set(p.collision_mask.layers) end) }
  x.crafting_speed = try(function() return p.get_crafting_speed() end)
  x.module_slots = try(function() return p.module_inventory_size end)
  x.allowed_effects = try(function() return set(p.allowed_effects) end)
  x.effect_receiver = try(function()
    local r = p.effect_receiver
    return r and { base_effect = effects(r.base_effect), uses_module_effects = r.uses_module_effects, uses_beacon_effects = r.uses_beacon_effects,
      uses_surface_effects = r.uses_surface_effects }
  end)
  x.place_result = try(function() return vec(p.vector_to_place_result) end)
  x.burner = try(function()
    local b = p.burner_prototype
    return b and { effectivity = try(function() return b.effectivity end), fuel_categories = try(function() return set(b.fuel_categories) end),
      fuel_slots = try(function() return b.fuel_inventory_size end), burnt_slots = try(function() return b.burnt_inventory_size end) }
  end)
  x.electric = try(function() return p.electric_energy_source_prototype ~= nil end)
  x.energy_usage = try(function() return p.get_max_energy_usage() end)
  x.energy_usage_base = try(function() return p.energy_usage end)
  x.categories = try(function() return set(p.crafting_categories) end)
  -- (A LuaObject raises on a key it does not have: every field on its own.)
  x.fluidboxes = try(function()
    local out = {}
    for _, f in pairs(p.fluidbox_prototypes or {}) do
      out[#out + 1] = { index = try(function() return f.index end), production_type = try(function() return f.production_type end),
        volume = try(function() return f.get_volume() end), reservation = try(function() return f.volume_reservation_fraction end),
        filter = try(function() return name_of(f.filter) end),
        min_temp = try(function() return f.minimum_temperature end), max_temp = try(function() return f.maximum_temperature end),
        connections = try(function() return conns(f.pipe_connections) end) }
    end
    return out
  end)
  x.fluid_boxes_off = try(function() return p.fluid_boxes_off_when_no_fluid_recipe end)
  if p.type == "inserter" then
    x.inserter = { pickup = vec(p.inserter_pickup_position), drop = vec(p.inserter_drop_position),
      rotation = try(function() return p.get_inserter_rotation_speed() end), extension = try(function() return p.get_inserter_extension_speed() end),
      bulk = p.bulk, filter_count = p.filter_count, stack_size_bonus = p.inserter_stack_size_bonus,
      uses_bonus = try(function() return p.uses_inserter_stack_size_bonus end) }
  end
  x.belt_speed = try(function() return p.belt_speed end)
  x.max_underground_distance = try(function() return p.max_underground_distance end)
  if p.type == "loader" or p.type == "loader-1x1" then
    x.loader = { container_distance = try(function() return p.container_distance end), belt_length = try(function() return p.belt_length end),
      filter_count = try(function() return p.filter_count end) }
  end
  x.chest_slots = try(function() return p.get_inventory_size(defines.inventory.chest) end)
  if p.type == "valve" then x.valve = { threshold = try(function() return p.valve_threshold end), mode = try(function() return p.valve_mode end) } end
  x.pumping_speed = try(function() return p.pumping_speed end)
  x.wire_distance = try(function() return p.get_max_wire_distance() end)
  x.supply_area = try(function() return p.get_supply_area_distance() end)
  x.circuit_distance = try(function() return p.get_max_circuit_wire_distance() end)
  if p.type == "beacon" then
    x.beacon = { effectivity = p.distribution_effectivity, per_quality = try(function() return p.distribution_effectivity_bonus_per_quality_level end),
      profile = try(function() return p.profile end), counter = try(function() return p.beacon_counter end) }
  end
  return x
end

local function dump()
  local out = { game = script.active_mods, entities = {}, items = {}, fluids = {}, virtual = {}, recipes = {}, bonuses = {} }
  for _, t in pairs(TYPES) do
    for n, p in pairs(prototypes.get_entity_filtered { { filter = "type", type = t } }) do out.entities[n] = entity(p) end
  end
  -- Each fluid box's capacity as the game gives it on a built entity.
  local surface = game.create_surface("flow-sim-probe")
  surface.generate_with_lab_tiles = true
  surface.request_to_generate_chunks({ 0, 0 }, 2)
  surface.force_generate_chunk_requests()
  for n, x in pairs(out.entities) do
    if x.fluidboxes and next(x.fluidboxes) then
      local e = try(function() return surface.create_entity { name = n, position = { 0, 0 }, force = "player" } end)
      if e then
        x.capacities = {}
        for i = 1, (try(function() return e.fluids_count end) or 0) do
          x.capacities[i] = try(function() return e.get_fluid_capacity(i) end)
        end
        x.fluids_count = try(function() return e.fluids_count end)
        -- (A crafting machine's boxes depend on its recipe: each recipe with a fluid, the boxes it opens, their
        -- prototype index and capacity.)
        local cats = try(function() return prototypes.entity[n].crafting_categories end)
        if cats and e.type ~= "rocket-silo" then
          x.by_recipe = {}
          for rn, r in pairs(prototypes.recipe) do
            local fl = false
            for _, i in pairs(r.ingredients) do if i.type == "fluid" then fl = true end end
            for _, q in pairs(r.products) do if q.type == "fluid" then fl = true end end
            -- (2.1's recipes may have several categories: any of them the machine has.)
            local can = try(function() return cats[r.category] end)
            if not can then
              for k, v in pairs(try(function() return r.categories end) or {}) do
                if cats[type(k) == "string" and k or v] then can = true end
              end
            end
            if fl and can and try(function() e.set_recipe(rn); return true end) then
              local bs = {}
              for i = 1, (try(function() return e.fluids_count end) or 0) do
                local bp = try(function() local q = e.get_fluid_box_prototype(i); if q and q.index == nil and q[1] then q = q[1] end; return q end)
                local flt = try(function() return e.get_fluid_filter(i) end)
                bs[i] = { proto = bp and try(function() return bp.index end), kind = bp and try(function() return bp.production_type end),
                  capacity = try(function() return e.get_fluid_capacity(i) end), filter = flt and flt.name or nil }
              end
              x.by_recipe[rn] = bs
            end
          end
          try(function() e.set_recipe(nil) end)
        end
        e.destroy()
      end
    end
  end
  game.delete_surface(surface)
  for n, it in pairs(prototypes.item) do
    out.items[n] = { type = it.type, stack = it.stack_size, fuel = it.fuel_value, burnt = name_of(try(function() return it.burnt_result end)),
      fuel_categories = try(function() return set(it.fuel_categories) end), hidden = it.hidden, place_result = name_of(it.place_result),
      module = try(function() return effects(it.module_effects) end), category = try(function() return it.category end) }
  end
  for n, f in pairs(prototypes.fluid) do out.fluids[n] = { default = f.default_temperature, max = f.max_temperature, hidden = f.hidden } end
  for n, v in pairs(prototypes.virtual_signal) do out.virtual[n] = { special = v.special, hidden = v.hidden } end
  -- (Recipes: hidden flags, and for a recipe with a fluid what sizes a crafting machine's boxes.)
  local function fluids_of(list)
    local o = {}
    for _, x in pairs(list) do
      if x.type == "fluid" then
        o[#o + 1] = { name = x.name, amount = x.amount, amount_min = x.amount_min, amount_max = x.amount_max,
          multiplier = try(function() return x.fluidbox_multiplier end), index = try(function() return x.fluidbox_index end),
          optional = try(function() return x.optional_fluidbox_indexes end) }
      end
    end
    return o
  end
  for n, r in pairs(prototypes.recipe) do
    local fi, fp = fluids_of(r.ingredients), fluids_of(r.products)
    out.recipes[n] = { hidden = r.hidden, energy = (#fi > 0 or #fp > 0) and r.energy or nil, fluid_in = #fi > 0 and fi or nil,
      fluid_out = #fp > 0 and fp or nil }
  end
  -- Force bonuses by inserter-capacity research level (the check's params.inserter_capacity).
  local force = game.create_force("flow-sim-probe")
  for level = 0, 12 do
    if level > 0 then
      local t = force.technologies["inserter-capacity-bonus-" .. level]
      if not t then break end
      t.researched = true
    end
    out.bonuses[#out.bonuses + 1] = { level = level, inserter = force.inserter_stack_size_bonus, bulk = force.bulk_inserter_capacity_bonus,
      belt = force.belt_stack_size_bonus }
  end
  game.merge_forces(force, "player")
  helpers.write_file("flow-sim-protos.json", helpers.table_to_json(out), false, 0)
  return "ok"
end

commands.add_command("flow_sim_protos", "Write the flow simulator's prototype table.", function()
  local ok, msg = pcall(dump)
  rcon.print(ok and msg or ("failed: " .. tostring(msg)))
end)
