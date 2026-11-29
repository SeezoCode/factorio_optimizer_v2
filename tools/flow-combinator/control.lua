-- Flow combinator: a combinator that runs a program.
--
-- The program sees only what a combinator sees: the signals on its input wires, red and green apart (where an input
-- wire is on the same network as the output wire of that colour, the combinator's own output is taken out again), a
-- running total of the signals it counts (added up every tick, for pulses such as a machine's "recipe finished"), the
-- game tick, and a memory of its own. It sets the signals on its output wires, red and green apart. It reads no entity
-- and changes none: machines, inserters and belts act on its signals by their own circuit conditions, as wired.
--
-- Config (per combinator, kept in blueprints as the tag "flow_combinator"):
--   { program = <library name> or nil, code = <Lua text> or nil, params = <table>, count = { "red:item/iron-plate", ... } }
-- A program is a function(ctx) returning two tables, red and green, of signal key -> count. ctx has red, green
-- (input, key -> count), p (params), mem (its memory), count (key -> total so far), tick, dt (ticks since its last
-- run). Signal keys are "<type>/<name>": "item/iron-plate", "fluid/water", "virtual/signal-A". Quality is ignored.
-- Lua text is the body of such a function (ctx is its argument), run with math, table, string and the basic
-- functions only.

local library = {
  flow = require("programs.flow"),
  echo = function(ctx) return ctx.red, ctx.green end,
  -- share: beside the inserters putting one product onto one belt. Their hand pulses on its green wire are counted
  -- (params.item, counted as "green:" .. item); the total goes out on red (params.count_out) to the machine's own
  -- network, where the flow program reads it; the hold signals the flow program sets there (params.holds) go back
  -- out on green to the inserters.
  share = function(ctx)
    local p, r, g = ctx.p, {}, {}
    for _, h in pairs(p.holds) do if (ctx.red[h] or 0) > 0 then g[h] = 1 end end
    r[p.count_out] = ctx.count["green:" .. p.item] or 0
    return r, g
  end,
}

local W = defines.wire_connector_id
local compiled = {}  -- code text -> function (not saved: rebuilt on load)

local function period() return settings.global["flow-combinator-period"].value end

local function init()
  storage.cells = storage.cells or {}      -- unit number -> cell
  storage.slots = storage.slots or {}      -- slot (tick % period) -> { unit = true }
  storage.counting = storage.counting or {} -- unit number -> true, cells that count signals
  storage.errors = storage.errors or 0
end

local function key_of(sig) return (sig.type or "item") .. "/" .. sig.name end
local function sig_of(key)
  local t, n = key:match("^([^/]+)/(.+)$")
  return { type = t, name = n }
end

local function read(e, id)
  local t = {}
  local net = e.get_circuit_network(id)
  if net and net.signals then
    for _, s in pairs(net.signals) do
      local k = key_of(s.signal)
      t[k] = (t[k] or 0) + s.count
    end
  end
  return t, net and net.network_id
end

local function net_id(e, id)
  local net = e.get_circuit_network(id)
  return net and net.network_id
end

local function write(out, t)
  if not (out and out.valid) then return end
  local cb = out.get_or_create_control_behavior()
  local sec = cb.get_section(1) or cb.add_section()
  local filters = {}
  for k, v in pairs(t) do
    if v ~= 0 then
      local s = sig_of(k)
      if s and s.name then
        filters[#filters + 1] = { value = { type = s.type, name = s.name, quality = "normal", comparator = "=" }, min = math.floor(v + 0.5) }
      end
    end
  end
  sec.filters = filters
  cb.enabled = true
end

local function same(a, b)
  for k, v in pairs(a) do if (b[k] or 0) ~= v then return false end end
  for k, v in pairs(b) do if (a[k] or 0) ~= v then return false end end
  return true
end

local function hidden_outputs(e)
  local outs = {}
  for _, colour in pairs({ "red", "green" }) do
    local o = e.surface.create_entity { name = "flow-combinator-output", position = e.position, force = e.force, create_build_effect_smoke = false }
    o.destructible = false
    local from = o.get_wire_connector(colour == "red" and W.circuit_red or W.circuit_green, true)
    local to = e.get_wire_connector(colour == "red" and W.combinator_output_red or W.combinator_output_green, true)
    from.connect_to(to, false, defines.wire_origin.script)
    outs[colour] = o
  end
  return outs
end

local function place(cell)
  local p = period()
  cell.slot = cell.unit % p
  storage.slots[cell.slot] = storage.slots[cell.slot] or {}
  storage.slots[cell.slot][cell.unit] = true
end

local function unplace(cell)
  local s = cell.slot and storage.slots[cell.slot]
  if s then s[cell.unit] = nil end
end

local function configure(cell, cfg)
  cfg = cfg or {}
  cell.cfg = { program = cfg.program, code = cfg.code, params = cfg.params or {}, count = cfg.count or {}, reads = cfg.reads }
  -- (reads: { red = { keys }, green = { keys } }: only these signals are read, one by one; without it, all of them.
  -- A bus of thousands of signals read whole by hundreds of combinators slows the game.)
  cell.reads, cell.read_set = nil, nil
  if cfg.reads then
    cell.reads, cell.read_set = {}, {}
    for _, colour in pairs({ "red", "green" }) do
      local l, set = {}, {}
      for _, k in pairs(cfg.reads[colour] or {}) do l[#l + 1] = { k = k, sig = sig_of(k) }; set[k] = true end
      cell.reads[colour], cell.read_set[colour] = l, set
    end
  end
  cell.mem = {}
  cell.err = nil
  cell.acc = {}
  cell.counts = {}
  for _, c in pairs(cell.cfg.count) do
    local colour, k = c:match("^(%a+):(.+)$")
    if colour and k then cell.counts[#cell.counts + 1] = { id = colour == "red" and W.combinator_input_red or W.combinator_input_green, key = c, sig = sig_of(k) } end
    cell.acc[c] = 0
  end
  storage.counting[cell.unit] = (#cell.counts > 0) or nil
end

local function add_cell(e, cfg)
  if not (e and e.valid and e.name == "flow-combinator") then return end
  init()
  local old = storage.cells[e.unit_number]
  if old then
    configure(old, cfg or old.cfg)
    return old
  end
  local cell = { e = e, unit = e.unit_number, out = hidden_outputs(e), last = { red = {}, green = {} }, ran = game.tick }
  pcall(function()
    -- The arithmetic combinator under the program outputs nothing (no parameters).
    e.get_or_create_control_behavior().parameters = { first_signal = nil, second_signal = nil, operation = "+", output_signal = nil }
  end)
  storage.cells[cell.unit] = cell
  configure(cell, cfg)
  place(cell)
  return cell
end

local function remove_cell(unit)
  local cell = storage.cells and storage.cells[unit]
  if not cell then return end
  for _, o in pairs(cell.out or {}) do if o.valid then o.destroy() end end
  unplace(cell)
  storage.counting[unit] = nil
  storage.cells[unit] = nil
end

local SAFE = { math = math, table = table, string = string, pairs = pairs, ipairs = ipairs, next = next, select = select,
  tonumber = tonumber, tostring = tostring, type = type, error = error, pcall = pcall, unpack = table.unpack }

local function program_of(cfg)
  if cfg.program then return library[cfg.program] end
  if cfg.code then
    local f = compiled[cfg.code]
    if f == nil then
      local env = setmetatable({}, { __index = SAFE })
      local chunk, err = load("local ctx = ...\n" .. cfg.code, "flow-combinator", "t", env)
      f = chunk or false
      if not chunk then log("flow-combinator: " .. tostring(err)) end
      compiled[cfg.code] = f
    end
    return f or nil
  end
end

local function run(cell, tick)
  local e = cell.e
  if not e.valid then remove_cell(cell.unit); return end
  local red, rid, green, gid
  if cell.reads then
    local function pick(id, list)
      local t = {}
      local net = e.get_circuit_network(id)
      if net then for _, x in pairs(list) do local v = net.get_signal(x.sig); if v ~= 0 then t[x.k] = v end end end
      return t, net and net.network_id
    end
    red, rid = pick(W.combinator_input_red, cell.reads.red)
    green, gid = pick(W.combinator_input_green, cell.reads.green)
  else
    red, rid = read(e, W.combinator_input_red)
    green, gid = read(e, W.combinator_input_green)
  end
  -- (Where the input and output wires of a colour are one network, the input holds the combinator's own output too.)
  local rset, gset = cell.read_set and cell.read_set.red, cell.read_set and cell.read_set.green
  if rid and rid == net_id(e, W.combinator_output_red) then
    for k, v in pairs(cell.last.red) do if not rset or rset[k] then red[k] = (red[k] or 0) - v; if red[k] == 0 then red[k] = nil end end end
  end
  if gid and gid == net_id(e, W.combinator_output_green) then
    for k, v in pairs(cell.last.green) do if not gset or gset[k] then green[k] = (green[k] or 0) - v; if green[k] == 0 then green[k] = nil end end end
  end
  local out_r, out_g = {}, {}
  local f = program_of(cell.cfg)
  if e.status == defines.entity_status.no_power or e.status == defines.entity_status.low_power and e.energy == 0 then
    f = nil  -- (an unpowered combinator does nothing)
  end
  if f then
    local ctx = { red = red, green = green, p = cell.cfg.params, mem = cell.mem, count = cell.acc, tick = tick, dt = tick - (cell.ran or tick) }
    local ok, r, g = pcall(f, ctx)
    if ok then
      out_r, out_g = r or {}, g or {}
      cell.err = nil
    else
      if not cell.err then storage.errors = storage.errors + 1 end
      cell.err = tostring(r)
    end
  end
  cell.ran = tick
  if not same(out_r, cell.last.red) then write(cell.out.red, out_r); cell.last.red = out_r end
  if not same(out_g, cell.last.green) then write(cell.out.green, out_g); cell.last.green = out_g end
end

script.on_init(init)
script.on_configuration_changed(function()
  init()
  -- the period may have changed: place every cell again
  storage.slots = {}
  for _, cell in pairs(storage.cells) do place(cell) end
end)
script.on_event(defines.events.on_runtime_mod_setting_changed, function(ev)
  if ev.setting == "flow-combinator-period" then
    storage.slots = {}
    for _, cell in pairs(storage.cells) do place(cell) end
  end
end)

script.on_event(defines.events.on_tick, function(ev)
  local cells = storage.cells
  if not cells then return end
  -- counting, every tick
  for unit in pairs(storage.counting) do
    local cell = cells[unit]
    if cell and cell.e.valid then
      for _, c in pairs(cell.counts) do
        local net = cell.e.get_circuit_network(c.id)
        if net then
          local v = net.get_signal(c.sig)
          if v ~= 0 then cell.acc[c.key] = (cell.acc[c.key] or 0) + v end
        end
      end
    else
      storage.counting[unit] = nil
    end
  end
  local s = storage.slots[ev.tick % period()]
  if s then
    for unit in pairs(s) do
      local cell = cells[unit]
      if cell then run(cell, ev.tick) else s[unit] = nil end
    end
  end
end)

-- Building, removing, blueprints.
local function tags_cfg(tags) return tags and tags.flow_combinator end
local function on_built(ev)
  local e = ev.entity or ev.destination
  if e and e.valid and e.name == "flow-combinator" then add_cell(e, tags_cfg(ev.tags)) end
end
for _, name in pairs({ "on_built_entity", "on_robot_built_entity", "on_space_platform_built_entity", "script_raised_built", "script_raised_revive" }) do
  if defines.events[name] then script.on_event(defines.events[name], on_built) end
end
local function on_removed(ev)
  local e = ev.entity
  if e and e.valid and e.name == "flow-combinator" then remove_cell(e.unit_number) end
end
for _, name in pairs({ "on_player_mined_entity", "on_robot_mined_entity", "on_entity_died", "script_raised_destroy", "on_space_platform_mined_entity" }) do
  if defines.events[name] then script.on_event(defines.events[name], on_removed) end
end
script.on_event(defines.events.on_entity_settings_pasted, function(ev)
  local a, b = ev.source, ev.destination
  if a.valid and b.valid and a.name == "flow-combinator" and b.name == "flow-combinator" then
    local ca = storage.cells[a.unit_number]
    if ca then add_cell(b, ca.cfg) end
  end
end)
script.on_event(defines.events.on_player_setup_blueprint, function(ev)
  local player = game.get_player(ev.player_index)
  local bp = ev.stack
  if not (bp and bp.valid_for_read and bp.is_blueprint) then bp = player and player.blueprint_to_setup end
  if not (bp and bp.valid_for_read and bp.is_blueprint) then return end
  local ok, map = pcall(function() return ev.mapping.get() end)
  if not ok or not map then return end
  for i, ent in pairs(map) do
    if ent.valid and ent.name == "flow-combinator" then
      local cell = storage.cells[ent.unit_number]
      if cell then bp.set_blueprint_entity_tag(i, "flow_combinator", cell.cfg) end
    end
  end
end)

remote.add_interface("flow-combinator", {
  -- set a combinator's program: cfg as above
  set = function(unit, cfg)
    init()
    local cell = storage.cells[unit]
    if not cell then
      for _, s in pairs(game.surfaces) do
        for _, e in pairs(s.find_entities_filtered { name = "flow-combinator" }) do
          if e.unit_number == unit then cell = add_cell(e, cfg) end
        end
      end
      return cell ~= nil
    end
    configure(cell, cfg)
    return true
  end,
  -- a combinator built by script without raise_built
  adopt = function(e, cfg) return add_cell(e, cfg) ~= nil end,
  get = function(unit)
    local cell = storage.cells and storage.cells[unit]
    if not cell then return nil end
    return { cfg = cell.cfg, mem = cell.mem, err = cell.err, red = cell.last.red, green = cell.last.green, count = cell.acc }
  end,
  stats = function()
    local n, err = 0, 0
    local by = {}
    for _, cell in pairs(storage.cells or {}) do
      n = n + 1
      if cell.err then err = err + 1; by[cell.err] = (by[cell.err] or 0) + 1 end
    end
    return { cells = n, errors = err, errors_ever = storage.errors or 0, by_error = by }
  end,
  programs = function() local t = {}; for k in pairs(library) do t[#t + 1] = k end; return t end,
})
