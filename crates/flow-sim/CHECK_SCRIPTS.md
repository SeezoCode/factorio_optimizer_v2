# What the check's script does at level L1c

A behavioural spec of the in-game check's own script for one option set, for the offline simulator to reproduce. It
covers what `tools/factorio-verify/verify.py` sends and what `tools/factorio-verify/control.lua` does to the game:
the build, everything it adds or puts in, every on_tick action, and the verdict. It does not cover what the flow
combinators compute (`tools/flow-combinator/programs/flow.lua`, `share.lua`) or the game's own mechanics; where
behaviour hinges on those, it says so.

**Option set** (level L1c, `tools/py-campaign/launch.py` `LEVELS["L1c"]` = `FAIR + ["--circuit"]`, plus warm-up and
measure; `--loop-deep 7` comes from the run's extra flags, see `solves/chem_circ/cmd.txt`):

```
--prime-all --carrier-kit --seed-stop 7200 --real-voids --relief --relief-exits --exit-catalyst --circuit
--loop-deep 7 --warmup 7200 --measure 36000
```

**Line numbers** are those of commit 24f8fca for `verify.py` and for `control.lua` up to line 6016 (unchanged
through b59854a; later lines of `control.lua` are the model exporter `flow_sim_export`, which acts on nothing).
"V:n" means verify.py line n, "C:n" means control.lua line n. (The paths are that commit's too: verify.py's work is
fo-check's now (crates/fo-check, params.rs for what it sends), and the mods are in `mods/`: control.lua in
`mods/factorio-optimizer-verify`, the programs in `mods/flow-combinator/programs`.)

**Notation.** `tick` is `game.tick`, which is absolute. `t0` is the tick of `/verify_start`, and the whole build runs
inside that one console command (C:6269-6274). Every `tick % N` test is on the absolute tick, not on `tick - t0`.
Reports show `t0` between about 5 and 220 (`report.tick - 60*(warmup+measure)`: py1_c1 18, chem_L5 176), so the phase
of the modulo tests relative to the start differs from run to run. The simulator should take the start tick from the
export, or treat it as a parameter.

---

## 0. The run in one page

| phase | ticks | what the script does |
|---|---|---|
| build (inside `/verify_start`) | t0 | builds and powers the blueprint; inserts modules, the blueprint's seed requests, catalysts, seeds and the warm start; turns ports into script sources and sinks; builds real voids, circuit wiring with flow combinators, and relief exits |
| first on_tick after t0 | t0+1 (or so) | builds place chests on place-result tiles, adjusts the temperature of at-most infinity pipes, records the makers of overflow items |
| warm-up | t0 .. t0+432000 | every tick: sources refilled, sinks emptied or gated. Every 120 ticks: loop starters for primed machines standing short. Every 60 ticks: carrier kit, script relief and emptying of the exit chests. Place chests moved into the machines. Hourly timeline. |
| measure | t0+432000 .. t0+2592000 | the same without loop starters or carrier kit; outputs, inputs and crafts counted; statuses sampled every 47 ticks |
| finish | t0+2592000 | report written; verify.py judges |

Script actions that change the game at L1c: `flows` (sources, sinks, drains), `ground_pickup` (place chests),
rocket launches, `seed_tick` (loop starters), the carrier-kit block, `relief` (script relief, exit chests),
`sink_temperatures` (once), and the furnace-recipe learning in the shortage scan (bookkeeping only). Everything else
in on_tick returns at once at L1c (§4.11).

---

## 1. The `params` table (verify.py)

verify.py reads `<out>/resume/job.json` (the job), `<out>/ports.json` and the *built plan*: `plan_rebalanced.json`
if it exists, else `plan.json` (`built_plan_path`, V:118-128). Below, "plan" means that file. After the table is
built, keys whose value is `None` are dropped (V:1739). It is sent as JSON and read with `helpers.json_to_table`, so an
empty Python dict arrives as an empty Lua table, which is truthy in Lua.

### 1.1 Always set

| key | value | source |
|---|---|---|
| `warmup_s` | 7200 | `--warmup` (V:981) |
| `measure_s` | 36000 | `--measure` |
| `speed` | 1000 | `--speed` default; `game.speed` after the build |
| `inserter_capacity` | `job.research.inserter_capacity` (0 if none) | job |
| `productivity` | `job.research.productivity`, recipe → bonus; dropped when empty | job |
| `belt_stack_size` | `job.belt_stack_size` (default 1) | job |
| `targets` | sorted names of `job.targets` | job (V:1075) |
| `demand_of` | recipe → item → **max** over the plan's machines of that recipe of `machine.demand[item]` (items/s per machine; `"demand"` only, not `fluidDemand`; keys cut at `#`, recipes cut at `#` and `@`) | plan (V:1036-1045) |

### 1.2 Ports (set because ports.json exists and `--uncapped` is absent; V:985-1012)

* `used` = the set of `terminals[].item` with `role == "CONSUMER"` in the plan (the full item string, `#` included).
* `overflow` = sorted set of `base(o.item)` (`base` = cut at `#`) over the non-fluid `ports.outputs` where
  `o.item not in targets` and (`o.rate <= 1e-12` or `o.item in used`). Set only if non-empty.
* `overflow_at` = `[o.x+0.5, o.y+0.5]` for **every** non-fluid output whose base item is in `overflow`. This includes
  ports of that item with a positive rate.
* `mixed_at` = `[o.x+0.5, o.y+0.5]` for outputs whose item starts with `"mixed-"`. Set only if non-empty.
* `sink_rates` = base item → sum of `o.rate` over the non-fluid outputs with `rate > 1e-12` whose base is not in
  `overflow`. Always set, possibly `{}`. Mixed ports put a key like `"mixed-1"` here, which no real item matches.

### 1.3 From the options

| key | value | from |
|---|---|---|
| `prime_all` | true | `--prime-all` (V:1019) |
| `relief` | true | `--relief`; `--relief-exits` also implies it (V:1229-1232) |
| `relief_exits` | true | V:1243 |
| `exit_catalyst` | true | V:1245, only together with `--relief-exits` |
| `real_voids` | true | V:1720 |
| `seed_stop` | 7200 | V:1733-1734 (game seconds) |
| `carrier_kit` | `"warmup"` | V:1474 |
| `bootstrap` | true | V:1478-1479 (set because neither `--flow` nor `--flow-mod` is given) |
| `void_except` | `{c: true for c in seed_carriers}` (nothing else is merged in at this level) | V:1481 |
| `circuit` | `{"settings": {}}` (`--circuit-set` empty) | V:1393 |

### 1.4 Loop starters (V:1300-1375; all inside `if seeds:`, so none of these exist when the plan has no seeds)

* `seeds` = sorted set of the plan's `"seeds"` cut at `#`.
* `seed_temps` = name → list of temperatures, for seeds written `name#T` with a numeric T (e.g. `steam#150`).
* `seed_carriers`: start from the plan's `"seedCarriers"` (an older plan: the seeds that come back to themselves
  through one-for-one steps). Close each under `ring(c)` = { y ∈ reach(c) : c ∈ reach(y) }. `reach` follows a
  machine's `demand` (or `fluidDemand`) of x to each product y with the same rate (|a−b| ≤ 1e-6·max+1e-12). Then cut
  at `#` and sort. Example py1: seedCarriers `[warm-stone-brick]` → `[stone-brick, warm-stone-brick]`.
* `seed_rates` = recipe → ingredient (item **or fluid**, cut at `#`) → max over the plan's machines of the per-machine
  planned rate (`demand` ∪ `fluidDemand`), for every recipe.

### 1.5 Conditional or not set

* `bots`, `robots_per_roboport` (20): only when ports.json has `"bots"` (robot links).
* **Not set** at L1c: `flow`, `pull`, `pull_stock`, `pull_wanted`, `loop_first` (and every `loop_*`, `reserve*`,
  `seed_carrier_cut`, `seed_own_wait`, `relief_own_jam`, `splitter_priority`, `quota_*`, which only exist under
  `if args.loop_first`), `purpose`, `plan_crafts`, `side_cap`, `rate_cap`, `meter*`, `mod_settings`,
  `input_ports`, `target_at`, `relief_demand`, `relief_main`, `relief_gate`, `relief_built`, `dead_end`,
  `pull_built`, `self_exit_built`, `out_share`, `overflow_last`, `provider_level`, `void_full`, `feed_short`,
  `virtual_*`, `vb_*`, `seed_through`, `seed_budget`, `seed_kit`, `fluid_gates`, `overflow_keep`, `governor`,
  `duty`, `bp_exits`, `raise_built`, `export_built`.
* `--loop-deep 7` sets no param: it only goes to `tag.py` (§2). The check's own loop-first logic, which would also
  use it, is off.

### 1.6 Mods

These are the job data file's mods (`mods_for`, V:155-185) plus the check's mod and, for `--circuit`,
`tools/flow-combinator`. No mod settings are written, so the flow-combinator mod runs on its defaults: runtime
setting `flow-combinator-period` = 30 ticks.

---

## 2. Blueprint changes before the game (`--circuit`, V:1376-1394)

`tools/factory-flow/tag.py` `tag(bp, plan, ports, targets, recipes, deep=7)` adds tags and no entities:

* For each machine entity whose recipe (blueprint recipe, or `tags.recipe` for furnace-type machines) is in the plan:
  `tags.flow` = `{take, purpose?, crafts?, target?, carriers?, loop_in?, loop_out?}`.
  * `take`: the mean planned intake per second per machine, items and fluids.
  * `purpose`, `crafts`: the planned products, and the max crafts/s of one machine.
  * `target`: whether the recipe makes a target, from the data file's recipes.
  * `loop_in`, `loop_out`: from `loops(..., deep=7)`.
  A machine with no recipe whose kind has plan recipes gets `{candidates: {recipe: flow}}` instead.
* Overflow port belts get `tags.flow = {overflow: item}`, local-sink inserters `{sink: item}`, and robot-link chests
  `{bot: item}`. **The check ignores all three**: it reads `tags.flow` only into machines' records (C:645-647).

The check reads `tags.recipe` (C:646) and `tags.flow` (C:647) by blueprint position. `m.flow` is used only to configure
the flow cells (§3.8), and its `candidates` can set `m.plan_recipe` (§3.8.2).

---

## 3. `start(params)` (C:558-2280)

### 3.1 Game set-up

1. **Research** (`set_research`, C:79-94, called C:591):
   * `force.enable_all_recipes()`; every quality is unlocked.
   * Technologies `inserter-capacity-bonus-1..N` are researched, N = `inserter_capacity`.
   * `belt_stack_size_bonus = belt_stack_size − 1` when that is > 1.
   * `force.recipes[r].productivity_bonus` is set per `productivity`.
2. **Surface** (`surface_for`, C:96-106): a new surface with lab tiles and `always_day`. Chunks are generated to
   radius ceil(max(w,h)/64)+2.
3. **Build** (C:593-615): `build_blueprint` with forced build mode at (0,0). Every tile ghost is revived, then every
   entity ghost (`raise_revive = false`). Report positions are blueprint coordinates:
   `bp_pos(p) = round(p − (dx,dy), 0.5)`, where (dx, dy) = the ghosts' minimum position minus the blueprint's minimum.
4. **Item requests** (`fulfil_proxies`, C:342-361, called C:619): each item-request proxy's items are written
   straight into their inventory slot (`inv[stack+1].set_stack`, else `target.insert`), and the proxy is destroyed.
   These are the modules, and, when the blueprint carries them, the solver's loop-seed requests
   (`power.withSeedRequests` in `src/main/kotlin/power/Harness.kt`): into the input slot of each solid seed ingredient,
   min(stack, ceil(amount × k)), with k = 1.5 for a plan `seedCarriers` item and 5 otherwise. This runs before §3.3.
5. **Power** (`power`, C:364-389, called C:620): for each electric network of the build:
   * one `electric-energy-interface` (buffer 1e15 J, production 1e13 W, energy 1e15) at x = maxx+dx+6, with y
     stepping 4 tiles per network;
   * a `medium-electric-pole` at (x+1.5, y−0.5), copper-wired with script origin to the first pole of that network
     that accepts the wire.

   Power is effectively unlimited.
6. **Robots** (C:621-640): only with `robots_per_roboport`.
7. `run.warmup = 432000`, `run.measure = 2160000`, `run.t0 = tick`, `phase = "warmup"`, and `game.speed = 1000` at
   the very end (C:2263-2273). A model export with `--export-model` (C:2267-2270) is taken **inside start**, before
   any on_tick. The first-tick actions (place chests, infinity-pipe temperatures, §4.2/§4.6) are therefore *not* in
   that export.

### 3.2 The entity scan (C:649-741)

The scan is over `find_entities_filtered{force = player}` as it stands after the build. The list is fixed before
the loop, so entities created during it (real voids) are not scanned.

* **Machines**, types `assembling-machine`, `furnace`, `rocket-silo` (C:651-668):
  * Record: `run.machines += {e, name, recipe, plan_recipe, pos, statuses = {}, flow}`.
  * `recipe` = name of `e.get_recipe()`, or else the prototype of `tags.recipe`. `plan_recipe` = `tags.recipe`
    (furnace-type machines only, from the solver).
  * Then `prime(run, e, r)`. If it returns true, the machine is added to `run.primes` with `pf0 = products_finished`.
  * Then `warm_start(run, e, r)` (§3.3). Silos also go into `run.silos`.
* **Inserters**, type `inserter`: `run.inserters += {e, held_all = true, moved = false, samples = 0}`. This list is
  what the stuck-inserter verdict is computed over (§5). Entities the check builds later are not in it.
* **Belts**: `transport-belt`, `underground-belt`, `splitter`.
* **Loaders** (`loader`, `loader-1x1`): their container is `loader_container`, else an `infinity-container` found at
  ±1.5 (`loader`) or ±1 (`loader-1x1`) along the loader's axis. Only infinity containers count; see §3.4 and §3.5.
* **Infinity pipes**: see §3.6.

### 3.3 Initial stock: catalysts, seeds, warm start

For each machine with a recipe r, in this order: proxies (already in, §3.1.4), then `prime` at build (C:199-316 with
`crafted = nil`, `rec = nil`), then `warm_start` (C:133-187). Definitions per ingredient I with amount a:

* C = `seed_carriers`
* S = `seeds`
* O = the names of r's products, any type
* `held` = the count in the machine's `crafter_input` inventory (C:45-50)

Every insert is `e.insert{name, count}`, so the game decides which inventory it goes to (input slots for
ingredients). Script inserts are not bound by the limits an inserter fills to.

**Items**

| ingredient I | `prime` at build (only if I ∈ O ∪ S) | `warm_start` | result |
|---|---|---|---|
| I ∈ C | up to ceil(a·1) | up to ceil(a·1) | 1 craft |
| I ∈ S, not in C | up to ceil(a·5) | up to ceil(a·2) | **5 crafts** |
| I ∈ O, not in S or C (catalyst, own by-product) | up to ceil(a·2) | up to ceil(a·1) (I is an item product of r) | **2 crafts**, not the 1 the warm_start comment intends |
| anything else | — | up to ceil(a·2) | 2 crafts |

"Up to X" means: insert X − held when held < X. A proxy that put in more stays.

**Fuel** (warm_start, C:136-139): the fuel items are the items of `demand_of[r.name]` that are not ingredients of r
and are item prototypes (`fuel_items`, C:116-124). For each one, if the fuel inventory holds fewer than 5, it gets
**5 more** (`fuel.insert{count = 5}`), so a machine that had 2 ends with 7.

**Fluids** (input boxes whose filter is I and whose `production_type == "input"`):

* `prime` (only I ∈ O ∪ S, C:265-306): acts if the box is empty or holds less than a. The temperature is the first
  candidate that satisfies the ingredient's min, max and exact temperature. Candidates, in order:
  1. the temperature of a product of r with the same name;
  2. `seed_temps[I]`, when I is a seed;
  3. the fluid's default, when I is not a product of r.

  If no candidate fits, it does nothing. Otherwise it sets the box to 2a, or to a if setting 2a errors.
* `warm_start` (every fluid ingredient, C:150-184): sets every such box **unconditionally** to 2a (fallback a). The
  temperature is the first of `seed_temps[I]` then the default that lies within [min, max]; failing that, the minimum
  temperature or the first candidate. It runs last, so its temperature overrides `prime`'s.
* A furnace with no recipe has no fluid filters, so it gets no fluid. Its items go through `e.insert`.

`prime` returns true if any ingredient is in O ∪ S. Those machines (`run.primes`) are the only ones `seed_tick` tops
up later (§4.4).

### 3.4 Sources (raw item inputs)

* **Loader inputs**: a single-item, unlaned port gets a loader plus an infinity chest from the solver's test copy. In
  the game this is a loader with `loader_type == "output"` (chest → belt) (C:689-697):
  * `keep` = each of the chest's former filters as (name, quality, `max(count, 50)`); the test copy writes count 50,
    so keep = 50.
  * The filters are cleared and `remove_unfiltered_items = false`, so the chest becomes a plain store.
  * `flows` refills it to 50 of each keep item **every tick** (§4.1). The supply is unlimited, and what was added is
    counted as the input taken.
* **Laned or multi-item inputs**: the test copy's feeder (Harness.kt `buildHarness`) is a feeder belt into the port
  with inserters picking from infinity chests that have a filter. The script leaves these as real infinity chests (the
  game keeps them at "exactly 50"). They are not sources, and their inserters are ordinary `run.inserters`.
* **Fluid inputs**: infinity pipes in mode `at-least` 100%. The script does not touch them; the game keeps the pipe
  full. A 0/s input (one that only primes a catalyst) is not fed at all.

### 3.5 Sinks (item outputs)

* **Loader sinks** (C:684-688): loaders with `loader_type == "input"` (belt → chest) and an infinity chest. The chest
  becomes a plain store (filters cleared, `remove_unfiltered_items = false`). Record:
  `{chest, loader, gate = loader, pos = bp_pos(loader), items = {}}`.
* **Local sinks** (C:742-771): any `run.inserters` entry whose `drop_position` (±0.05) holds an infinity container.
  Record: `{chest, gate = inserter, belt = the belt at its pickup position, local = true}`. The chest becomes a store
  and the inserter is **removed** from `run.inserters`.
* `nearest_sink(at)` (C:774-781): the sink with the smallest |s.pos.x−at.x| + |s.pos.y−at.y|, if that is < 3.5 + 1e-6.
* For each `mixed_at`: that sink gets `mixed = true` (C:782).
* For each `overflow_at`: if that sink is not mixed, it gets `overflow = true` and its gate gets
  `disabled_by_script = true`, so it **starts closed** (C:783-786). A loader or inserter with `disabled_by_script`
  stops; the game decides how.
* `run.relief_mode = false` (C:790), because it needs `relief_gate`, `relief_built` or `dead_end`.
* Target and other planned-rate sinks have neither flag, and their gate starts enabled.

The sinks' runtime behaviour is in §4.1.

### 3.6 Fluid ports and real voids (C:699-741, `real_void` C:474-556)

The test copy's fluid outputs are infinity pipes in one of two forms:

* `exactly` 0% (a drain, for a planned surplus);
* `at-most` 0.5 (a 0/s overflow, or a valve's tail).

`out_port` = mode `remove`, or `at-most`, or `exactly` with percentage 0. For each out_port pipe, `real_void` is tried
first:

1. **Which void.** It is chosen once. For the recipe categories `py-venting` (building `py-gas-vent`, 1×1) and then
   `py-runoff` (`py-sinkhole`, 3×3), every recipe with exactly one ingredient, a fluid, maps that fluid to
   {building, amount = the ingredient amount}. A fluid with both kinds of recipe ends up with the sinkhole, because it
   is written later. If the fluid has no void, or the `py-overflow-valve` prototype is missing, the function returns
   false (`no_void`).
2. **Pipe kind**: the name of a `pipe` within radius 1.2. Failing that, the pipe matching a `*-to-ground` there.
   Failing both, `"pipe"`.
3. **Placement.** For k = 0..6, and for d in the order +x, −x, +y, −y (valve direction west, east, north, south):
   * the chain is k pipes at pos + d·1..k;
   * the valve goes at pos + d·(k+1);
   * the void's centre goes at pos + d·(k+2+half), with half = (size−1)/2.

   A position fits when the valve and the void can be placed and no tile involved is a place-result tile (§4.2,
   `on_drop_tile`). For the chain pipes, each must be placeable and have no fluid entity (pipe, pipe-to-ground,
   infinity pipe, tank, pump, valve, furnace, assembling machine, boiler, generator) on either side across the chain.
4. **Build.** The infinity pipe is destroyed, then a pipe of that kind is created at its position, the chain pipes,
   the valve, and the void, tried in directions N, E, S, W until its fluid box 1 connects to the valve.
   * On success: `real_voids.built += {e = void, fluid, amount, pos, was = mode, pipes = k}`, returns true.
   * If the void cannot be joined: everything just made is destroyed, **a new infinity pipe with the original filter**
     is created (`failed`), and it returns **true**. That pipe keeps its game behaviour: `exactly 0` or `remove`
     deletes everything; `at-most 0.5` holds the pipe at half. It is **not** a counted drain.
   * If no position fits: `no_room`, returns false.

If `real_void` returns false: an `exactly`/`at-most` pipe at 0%, or one in mode `remove`, becomes a counted **drain**
(filter removed, emptied by `flows` every tick, §4.1). An `at-most 0.5` pipe stays the test copy's (the game removes
whatever is above half). Fluid voids need no power and choose their recipe by the fluid that arrives (game). Py's
overflow valve passes what lies above 80% full on its input side (Py's prototype; the valve's flow direction follows
the game's rules for that direction). Voided = the void building's `products_finished` × amount.

### 3.7 Belt-network bookkeeping (C:799-905, 954-971)

This is used by `flows`' surplus test and by the circuit block.

* Union-find over belts through `belt_neighbours.outputs` and underground pairs gives `net_of[unit]`.
* For each inserter in `run.inserters`, `d` = `drop_target` or the belt or crafter at `drop_position` (±0.05), and `pk`
  the same at the pickup side. Then:
  * `feeds[d][net(pk)]`: a machine taking from a belt;
  * `drops[pk][net(d)]`: anything putting onto a belt;
  * `outs += {e, m = pk, net}`: a crafter onto a belt;
  * `pick_belts[pk]` and `ins_net[e]`: a belt into a crafter;
  * `into[d] += e`: into a crafter;
  * `hands[pk][d]`: crafter to crafter.
* `onto[m][net]` = the item filters of each of m's `outs` inserters, or `"*"` for an unfiltered one.

### 3.8 Circuit wiring (`--circuit`; inside `if relief_built or pull_built or circuit` at C:1084)

At L1c only the pole wiring, the signal pool and the `if run.params.circuit` part (C:1456-1936) act. The relief-built
port deciders loop over `run.params.relief_built and run.sinks or {}`, which is empty here. `with_demand` = false, so
there are no demand deciders, and `pull_built` is off.

#### 3.8.1 Wires along the poles and the signal pool

* **Pole wires** (C:1091-1106): for every electric pole, including the power hubs of §3.1.5, and every pole it is
  copper-connected to with a larger unit number, a red and a green circuit wire are added. The result is one red and
  one green network over each copper-connected group of poles.
* **Signal pool** (C:1150-1171): all non-hidden items sorted by name, then, sorted by `type..name`, the non-hidden
  fluids, the non-special non-hidden virtual signals and the non-hidden recipes. `new_signal()` hands them out in
  order: channels, per-item aggregates and port signals. The allocation follows Lua `pairs` order; the export carries
  the result.
* **`to_pole(e, connector, colour)`** (C:1108-1120): among the poles within radius 24 that are not "loose", the
  nearest one whose connector of that colour this connector can reach.
* **`wire_to_network`** (C:1123-1153): if no pole is in reach, a chain of up to 6 new `medium-electric-pole`s is built
  toward the nearest pole. Each hop is at most 7 tiles, at `find_non_colliding_position` radius 2.5, and each is
  circuit-wired to the previous one until one reaches a pole. These helper poles are new entities; whether they also
  pick up copper wires is up to the game. A chain that never reaches stays "loose" (`relief_built.loose` in the
  report; py1_c1 built 18 helper poles, 2 of them loose).

#### 3.8.2 Recipe-less furnaces (C:1478-1485)

A machine with no recipe whose `m.flow.candidates` holds exactly one recipe gets `m.plan_recipe` set to it, and
`m.flow` set to that candidate's plan. From then on, every `get_recipe() or plan_recipe` lookup sees it.

#### 3.8.3 Overflow port gates (C:1587-1622)

This applies to each sink with `overflow` (from `overflow_at`) that is not mixed and has `b0 = sink_belt(s)`: the
loader's input belt, or the local sink's pickup belt.

* `gate_for(b0)`: a breadth-first walk upstream from b0, through `belt_neighbours.inputs`, and from an underground's
  output end to its input end, for fewer than 3000 steps. It stops at the first belt in `pick_belts` (a belt an
  inserter takes from into a machine), or at a splitter reached from below. The gate is the belt just downstream of
  that one, toward the port. If that is not a `transport-belt`, the walk goes on toward the port until it reaches one.
  If nothing is found, or b0 itself is a pick belt, the gate is b0.
* If the gate is a `transport-belt`, it gets a new pool signal `sig`, a green wire to the pole network
  (`wire_to_network`), and its control behaviour set to enable/disable with the condition `sig > 0`. If the wiring
  fails, no condition is set, the belt runs freely, and the port counts as `ports_unwired`.
* The port is registered as `port_of[net][sk.overflow] = sig`. **`sk.overflow` is the boolean `true`**, while the
  cells look the port up by item name (`port_of[net][c.name]`, C:1760, C:1775). So no product out ever gets a `port`,
  the flow program never sends a port signal (`flow.lua` line 242 is guarded by `if o.port`), and **every wired
  overflow-port gate belt stands for the whole run**. Only what makers drop onto the stretch past the gate can reach
  the port's loader (§4.1). This matches py1_c1, where every overflow port read 0/s.

#### 3.8.4 A flow cell per machine (Pass 2, C:1654-1935)

For each machine with a recipe:

1. **`place_cell`** (C:1624-1651): a `flow-combinator` in rings 1..12 around the machine's bounding box, at
   (x+0.5, y+1) facing north or (x+1, y+0.5) facing east, where it:
   * can be placed and has power;
   * reaches the machine's red connector from its input red and its output red;
   * reaches a pole's green connector from its input green and its output green.

   Then input red and output red are wired to the machine's red connector, and input green and output green to the
   pole green network.

   **If there is no room** (`no_room`), the machine and its inserters are left untouched and run without any
   control. Note that `place_cell`, the share cells and the exit deciders do **not** avoid place-result tiles
   (§6.8).
2. **Machine control behaviour**:
   * `circuit_read_contents = true` with `include_in_crafting = true`;
   * `circuit_read_working` → `signal-W`;
   * `circuit_read_recipe_finished` → `signal-F`, a pulse;
   * `circuit_enable_disable = true` with the condition **`signal-R > 0`**.

   So the machine works only while its cell sends `signal-R`.
3. **Inserters** (`wire_ins`, C:1678-1690): every inserter dropping into the machine (`into`) and every one taking from
   it onto a belt (`outs`) gets the next LOCAL signal. There are 46 in this order: `signal-0`…`9`, `A`–`Z` without F,
   R, W, then `red green blue yellow pink cyan white grey black check info dot`. Each also gets a red wire to the
   machine (else to the cell's output red) and the enable condition **`LOCAL = 0`**. An inserter is left unwired
   when the signals run out or a wire cannot reach.
4. **Self exits** (C:1790-1822): configuration only.
5. **Share cells** (C:1845-1911): these apply to an item product with two or more "only" belt outs that have out
   inserters and a positive planned use (the sum of `take` of the users on each network). For each such out:
   * a second `flow-combinator` within rings 1..6 of the out's first inserter, running the program `share`;
   * that out's inserters are disconnected from the machine's red network and wired by green to the share cell's
     input and output, with `circuit_read_hand_contents = true` in pulse mode;
   * the share cell is wired red in and out to the machine.
6. **`remote.call("flow-combinator", "adopt", cell, cfg)`** (C:1924-1930): program `"flow"`. The settings are the
   defaults, `stock 1, ahead nil, rate_cap 2, slack 3, fill true, quota_factor 1.5, quota_window 1800,
   loop_window 1800, loop_keep 2`. What the cell computes is out of scope here. If `adopt` is refused, the machine
   keeps its `signal-R > 0` condition and never works.

The flow-combinator mod's own script only sets the combinators' output signals: every tick it counts the pulse
signals, and it runs each cell once per period (30 ticks) in a slot.

### 3.9 Relief exits (`--relief-exits --exit-catalyst`, C:2091-2240)

This applies to each machine with a recipe r. Let `own` = r's ingredient names, and `used(x)` = some *other* machine
(any unit but this one, the same recipe included) has x as an ingredient. `used_by` is taken at build from
`get_recipe() or plan_recipe`.

**Candidate products.** Every item product, catalysts included (because of `exit_catalyst`), plus every fluid product
that is not an ingredient. With `L = relief_limit(e, r)` (§4.5) and `amount = p.amount or (min+max)/2`:

* an item gets `limit = max(1, min(ceil(L·amount·prob), stack − ceil(amount) + 1))`, where `prob = probability or
  independent_probability or 1`;
* a catalyst (p ∈ own) gets `limit += L·(ingredient amount)` and is marked catalyst;
* a fluid gets `limit = max(1, floor(capacity − amount) + 1)` from its output box, and it only takes part as a "Q"
  below.
* each candidate gets `used = used(p.name)`; `any_used` is true when any of them is used.

**Jobs**, for each item product P:

* P ∈ `void_except` (the seed carriers): no job.
* P is a target: no job.
* No product is used: `P ≥ limit`.
* Otherwise: the OR over the other used products Q ≠ P (items, catalysts or fluids) of
  `(P ≥ limit_P AND Q < limit_Q)`. These are written as a decider condition list with `compare_type` "or" and "and";
  the game evaluates it as OR of AND groups. If there is no such Q, there is no job.

If a machine has no jobs, nothing is built and the script relief handles it (§4.5).

**Inserter and chest.**

1. Sides in the order north, east, south, west, with the inserter facing south, west, north and east respectively.
   Along each side, at each tile against the machine (tiles from `floor(lt+0.5)` to `ceil(rb−0.5)−1`), the inserter
   tile ip is the one just outside the machine and the chest tile cp is the one beyond it.
2. The first place where a `fast-inserter` can go at ip, an `infinity-chest` can go at cp, neither is a place-result
   tile, and the inserter has power, is used.
3. The infinity chest is then replaced by a **`steel-chest`**, added to `run.rx_chests` with the recipe name. Inserter
   settings: `use_filters = true`, `circuit_set_filters = true` (whitelist from the circuit). Machine settings:
   `circuit_read_contents = true` with `include_in_crafting = true` (C:2204, because `circuit` is on). The inserter is
   meant to take from the machine's output into the chest; the pickup and drop geometry is the game's, and the export
   has it.

**Deciders.** For each job, a `decider-combinator` in rings 1..6 around the inserter (north or east orientation) with
power and wire reach. Its input red is wired to the machine's red connector, which **at L1c is the network shared
with the flow cell and its inserters**. Its output green goes to the inserter's green connector. Its parameters are
`conditions = job`, output `P = 1` (constant). The inserter thus takes P while the decider's conditions hold, as the
game sets filters from signals.

If every job got a decider, `rx_done[machine] = true`, and the script leaves that machine's items alone (§4.5). The
exit chests are emptied and counted by `relief` (§4.5).

### 3.10 What is *not* built or done at L1c

The following are all off at L1c:

* `--flow` belt gates and their anchor combinator (C:910);
* `belt_hold` (C:977);
* relief-built port deciders and fluid-port deciders (C:1335-1400), demand deciders, pull deciders;
* `self_exit_built` (C:1947), `loop_valves` (C:2010), `bp_exits`, `export_built`;
* `rgates` and `fgates` (fluid relief gates, fluid gates), and `input_ports` budgets.

---

## 4. on_tick (C:4735-6012)

### 4.0 Order and schedule

The handler runs only while `phase` is `"warmup"` or `"measure"`. Within each tick it runs in this order:

| # | step | acts at L1c? | when |
|---|---|---|---|
| 1 | `flows(run, phase == "measure")` (C:4738) | yes | every tick |
| 2 | `ground_pickup` (C:4739) | yes | first tick: build place chests; `tick%10==3`: chest → output; `tick%60==23`: ground → output |
| 3 | rocket launch (C:4741-4750) | if there are silos | `tick%30==0` |
| 4 | `seed_tick` | yes | `tick%120==0`, warm-up, `tick − t0 ≤ seed_stop·60` |
| 5 | `feed_short`, `virtual_bots`, `virtual_tanks`, `request_need`, `void_full`, `relief_demand` | no | — |
| 6 | `relief` | yes | `tick%60==30` |
| 7 | `out_share`, `splitter_priority`, `reserve_gates`, `relief_fluid_gates` | no | — |
| 8 | `sink_temperatures` | yes | first tick only |
| 9 | `overflow_last`, `provider_level` | no | — |
| 10 | `timeline` | yes | `tick % 216000 == 0` (absolute) |
| 11 | `virtual_pumps` | no | — |
| 12 | shortage scan (C:4830-5203) | yes (`bootstrap`) | `tick%60==0` |
| 13 | pull, meter, duty, quotas (C:5205-5795) | no | — |
| 14 | carrier kit (C:5801-5860) | yes, warm-up only | `tick%60==0` |
| 15 | `--flow` gates, fluid gates, governor | no | — |
| 16 | phase switch, sample, finish (C:6004-6011) | yes | see §4.10 |

Whether Factorio runs on_tick before or after the tick's entity update is the game's matter. To my knowledge it runs
before, but that should be checked against a live run.

### 4.1 `flows` (C:2418-2630), every tick

**Sources** (C:2436-2449): for each source with a valid chest, and each keep entry k (name, quality, 50): if the chest
holds fewer than 50 of it, insert `50 − have`, and add the amount inserted to `s.items` while measuring. There is no
rate limit, because `input_ports` is not set.

**Makers of overflow items** (`run.makers`, C:2455-2472, built on the first call): for each item in `overflow`, these
are:

* the machines whose `m.recipe` (taken at build) has the item as a product;
* any machine whose fuel inventory holds, at that first call, an item whose `burnt_result` is the overflow item. The
  warm-start fuel is already in.

**`full(e, item)`** (C:2482-2489) holds when all of the following are true:

* e is valid and not `disabled_by_script`;
* its status is `full_output` or `full_burnt_result_output` (not `waiting_for_space_in_destination`);
* `e.get_recipe()` is nil, or that recipe has more than one product, or it does not make the item.

**`surplus(item, net)`** (C:2490-2501):

* no known maker → true;
* otherwise, if some maker drops onto `net` (`drops[maker][net]`), the result is whether one of *those* makers is
  full;
* if none drops there, whether any maker anywhere is full.

**Sinks**, each sink in order (C:2503-2605):

1. *Emptying.* If the chest is valid and not empty, then for each stack (name, quality) in it, with
   `k = key(name, quality)` (`name`, or `name@quality` for non-normal quality), let n = the count:
   * if `sink_rates[k]` exists: `n = min(n, floor(budget[k] or 0))` and `budget[k] −= n`;
   * remove n from the chest, and add it to `s.items[k]` while measuring.

   Then, since `sink_rates` is always a table here: **`gate.disabled_by_script = (items left in the chest ≥ 20)`**.
   This step runs only when the chest was not empty.
2. *Overflow gating.* This runs when `overflow` is non-empty, the gate is valid and the sink is not mixed. That covers
   every non-mixed sink, targets included (the relief_built and relief_gate branches are off).
   * Let b = `sink_belt(s)`: the loader's input belt (`belt_neighbours.inputs[1]`), or the local sink's belt. If b is
     valid, read its two transport lines:
     * `mine` = some item on them is in `overflow`;
     * `extra` = some such item has `surplus(item, net_of[b])`;
     * `full` = a line holds **≥ 3** items.
   * If `mine or s.overflow`, then `s.overflow = true`. **This is sticky**: a target sink whose last belt ever carries
     an overflow item becomes an overflow sink for good.
   * The gate is then **opened** (`disabled_by_script = false`) only if `full and extra and backed_up()` and the chest
     does not hold ≥ 20. Otherwise it is closed (`true`). When the condition holds but the chest has ≥ 20, it is left
     as it is.
   * `backed_up()` (C:2583-2599): walk from b upstream for up to 8 belts. The next belt is `inputs[1]`, or for an
     underground's output end its other end. Every belt visited must have a line holding ≥ 2 items, or the result is
     false. If the chain ends before 8 belts, the result is true.
3. *Budget* (C:2607-2612), after all the sinks: `budget[k] = min(budget[k] + rate/60, max(5, rate))` for each
   `sink_rates` entry. The budget is **per item, shared by all sinks of that item**, and it carries over at most
   max(5, rate) items.

**What this means.**

* A target port takes at most its planned rate (summed over that item's ports), with a burst of at most max(5, rate)
  items, and its loader stops while 20 or more wait in the chest.
* Items with no `sink_rates` entry are removed entirely every tick: overflow items, and anything on a mixed belt
  except a target or planned item.
* Mixed sinks are never gated by surplus, only by the 20-item rule.
* At L1c, an overflow port behind a wired gate belt sees only what makers drop onto the belts past the gate (§3.8.3).

**Drains** (C:2613-2630): for each drain, if its fluid segment holds anything, add the amount while measuring and
call `clear_fluid_segment_fluid(1)`. This empties the whole pipe segment every tick; how much of the machines' boxes
is part of a segment is the game's matter. Fallback: box 1.

### 4.2 `ground_pickup` and the place chests (C:4680-4733)

These are machines with a non-zero `vector_to_place_result` (Py's wood processing units, sand extractors,
classifiers, sap mulchers).

* **First call**, for each such machine in `run.machines`:
  * every `item-on-ground` within radius 0.6 of its `drop_position` is inserted into its output inventory and
    destroyed;
  * a **`steel-chest`** is created at `drop_position`, inside a pcall. Whether it fits is up to `create_entity`; if it
    fails, there is no chest.
* **`tick%10==3`**: each place chest's contents are inserted into the machine's output inventory, as much as fits,
  and that much is removed from the chest. The machine places its results into the chest (game), and the script moves
  them back into its output, where inserters (and exits) take them.
* **`tick%60==23`**: items on the ground within 0.6 of the drop position go into the output. Whatever does not fit is
  counted as `ground_lost` and destroyed; what fits is counted as `ground_back`.

### 4.3 Rocket silos (C:4741-4750)

Every 30 ticks, each silo whose status is `rocket_ready` gets `launch_rocket()`. Launches are counted while
measuring; refused launches are counted as `failed`.

### 4.4 `seed_tick`: loop starters (C:318-340, using `prime` C:199-316)

**Guard**: the phase is `"warmup"`, `tick % 120 == 0`, and `tick − t0 ≤ 432000`. With `seed_stop = 7200` = the
warm-up, this is the whole warm-up. Because of the `>` test it can also act at exactly t0+432000.

For each p in `run.primes` whose machine is valid and has status `no_ingredients`, `item_ingredient_shortage` or
`fluid_ingredient_shortage`:

* `crafted = products_finished > pf0`.
* If `crafted`, or `p.topups < 10`: `p.topups += 1` and `prime(run, e, r, crafted, p)`.

A machine its cell has switched off reads `disabled_by_control_behavior` and gets nothing.

**`prime` with these arguments** acts for each ingredient I ∈ O ∪ S (definitions as in §3.3).

*Items:*

1. If `crafted` and I ∈ C: nothing. Carriers are topped up only before the first craft, to 1 craft.
2. Otherwise compute the target `want`:
   * `want = ceil(a × k)`, with k = 1 for I ∈ C, 5 for I ∈ S, else 2;
   * if `crafted` and I ∈ O: `want = a` (one craft).
3. Then `add = want − held`.
4. If `crafted` and `rate = seed_rates[r.name][I]` exists:
   `add = min(add, floor(rate·5·(tick − t0)/60 + want − given[I]))`. Here `given` sums this machine's script top-ups
   of I since the start (before and after the first craft, but not the build-time insertions).
5. If add > 0: `e.insert`, and add the amount inserted to `given` and to `run.seeded[I]`.

*Fluids:* for each input box filtered to I that is empty or holds less than a, set it to 2a (fallback a). The
temperature is chosen as in §3.3 `prime`; if no candidate fits, nothing happens. The amount is counted as
`seeded["[I]"]`. There is **no rate cap for fluids**: a fluid seed or catalyst is refilled every 2 s for as long as
the machine stands short, until the warm-up ends.

### 4.5 `relief`: script relief and exit chests (C:4238-4342)

The guard is `tick % 60 == 30` (`params.relief` is true).

1. **Exit chests**: each `rx_chests` chest that is not empty has its contents added to `relieved[item]` (and to
   `relieved_measure` and `relieved_by["recipe item"]` while measuring), and is then **cleared**.
2. **Script relief** applies to each machine that is valid, not `disabled_by_script`, and in status `full_output`,
   `waiting_for_space_in_destination` or `full_burnt_result_output`. For it, run `sc = relief_scan(run, m)`; if
   `sc.want` is false, nothing happens. Otherwise, for each blocking entry b:
   * b's product is in `void_except` or is a target: skip it;
   * an item, and `rx_done[machine]`: skip it (the exit does that machine's items);
   * a fluid (output box k): `set_fluid(k, {name, amount = keep, temperature})`, counting `amount − keep` as
     `"[fluid]"`;
   * otherwise an item: remove `n − keep` from the output inventory.

   Then, only if the status is `full_burnt_result_output`: the whole burnt-result inventory is removed and counted,
   with no exception for carriers.

**`relief_limit(e, r)`** (C:396-400):

* 1 if the machine has a non-zero `vector_to_place_result`;
* otherwise `max(2, ceil(e.crafting_speed / r.energy) + 1)`, using the entity's current crafting speed (modules and
  beacons included).

**`relief_scan(run, m)`** (C:2329-2416). The recipe is `get_recipe() or plan_recipe`. `used(x)` means another machine
has x as an ingredient (`run.used_by` is built at the first call). `wanted(p)` = `used(p.name)`, because there is no
`relief_demand` and no `relief_main`. `mult = relief_limit`. For each product p, with `amount = p.amount or
(min+max)/2`:

* **p ∈ own** (it is also an ingredient): skipped entirely. It is neither blocking nor wanted, and does not count
  toward `any_used`.
* **Item**:
  * n = the count in `get_output_inventory()`;
  * expected = amount·prob; limit = mult·expected;
  * `keep = max(0, min(ceil(limit), stack) − max(1, ceil(amount)))`.
  * It is **blocking** if n > 0 and (n ≥ limit or n + amount > stack); then `keep = min(keep, max(0, stack −
    2·ceil(amount)))`.
  * If it is not blocking and `wanted`: `want = true`.
  * The item with the largest n/expected is remembered as `most`.
* **Fluid**: for each output box holding p, or filtered to it, with capacity `cap` and content `have`:
  * it is **blocking** if `cap − have < amount`, with `keep = max(0, cap − 2·amount)`;
  * otherwise, if wanted: `want = true`.
* If no non-own product is used: `want = true`.
* If nothing is blocking, `most` exists with ratio ≥ 1, and the status is `full_output` or
  `waiting_for_space_in_destination`: `most` becomes the blocking entry, with `keep = max(0, ceil(n − amount))`.

### 4.6 `sink_temperatures` (C:4499-4529), once on the first tick

For every infinity pipe still in mode `at-most` (the ports that got no real void) whose fluid some machine's recipe
makes (`get_recipe() or plan_recipe`, product temperature or the fluid's default): if the filter's temperature is not
one of those, and there is exactly one, the filter temperature is set to it. Logged in `sink_temperatures`.

### 4.7 `timeline` (C:3509-3532): the hourly record

When `tick % 216000 == 0` (absolute, so about `t0` ticks before each full hour of the run), an entry is appended:

```
{ h = (tick − t0)/216000, phase, pf = recipe → Σ products_finished of the machines whose
  (get_recipe() or plan_recipe) is that recipe, store (nil here), seeded = copy of run.seeded,
  voided = copy of run.relieved (run.voided is nil), boot = copy of run.bootstrapped }
```

`products_finished` is the total since the build, warm-up included. At L1c the entries fall at absolute hours 1 to
12. Hours 1 and 2 are `"warmup"`: at tick 432000 the phase is still warm-up, because it switches at t0+432000. Hours 3
to 12 are `"measure"`. Hour 12 (tick 2,592,000) comes t0 ticks before `finish`; if t0 = 0 both fall on the same tick,
and `timeline` runs first. The verdict's "kept on to the end" check uses these entries (§5).

### 4.8 The shortage scan (C:4830-5203; on because `params.bootstrap` is set)

The guard is `tick % 60 == 0`. The parts that matter at L1c:

* **Furnace recipe learning** (C:4892-4922): a `furnace` with no `plan_recipe` takes the name of its current recipe,
  or of `previous_recipe`. If it has neither, then on `tick%600==0` it takes the one recipe in `demand_of` of its
  crafting categories that uses a fluid it holds, if there is exactly one. The result is stored in `m.plan_recipe`,
  which every later `get_recipe() or plan_recipe` lookup sees.
* **Short machines** (C:4931-4973): a machine that is valid, not `disabled_by_script`, and in status `no_ingredients`,
  `item_ingredient_shortage`, `fluid_ingredient_shortage` or `no_fuel`, and is not a `py-burner`. Its recipe is
  `get_recipe() or plan_recipe`. Then:
  * if the status is `no_fuel`, each fuel item (§3.3) is marked as wanted;
  * each item ingredient with `held < amount` is marked as wanted;
  * these marks go into `run.short.at[unit][item] = true`;
  * fluid ingredients with less than their amount are marked too, but nothing uses that at L1c.
  * Circuit-disabled machines (status `disabled_by_control_behavior`) are never short.
* Everything else in the block (push, `pull_ahead` = 1, `pull_stock` = 0, `requester_demand`, `belt_pull`, the orphan
  counts) either has no effect on the game or is off.

### 4.9 Carrier kit (C:5801-5860)

**Guard**: `tick % 60 == 0`, `run.short` exists, and the phase is `"warmup"` (carrier_kit `"warmup"`).

* **Base carriers** (computed once): for every recipe prototype *in the game*, not only the plan's, that has at least
  one ingredient and no ingredient in `seed_carriers`, each item product that is in `seed_carriers` is a base carrier.
  These are the empty forms (barrel, cage, stone brick; py1 gives `{stone-brick}`). Only base carriers are ever handed
  in.
* **`full[x]`**: a machine in status `full_output` or `waiting_for_space_in_destination` with `e.get_recipe()`
  (current recipe only) marks each of its products x. For an item product this happens only if its output holds some
  of it (or it has no output inventory); fluid products are always marked.
* **Hand-out**, for each machine:
  * `m.cshort` remembers, per item, the tick it was first seen wanted. An item no longer in `run.short.at[unit]` is
    forgotten.
  * For each wanted item that is a base carrier, with the machine's recipe (`get_recipe() or plan_recipe`): if
    `tick − cshort[item] ≥ 7200` (wanted at every 60-tick check for 2 minutes) and not `full[item]`:
    * `e.insert{name = item, count = max(a, ceil(rate·300))}`, where a = its ingredient amount in the recipe (1 if it
      is not an ingredient) and `rate = demand_of[recipe][item]` or 0. That is five minutes of planned use, at least
      one craft.
    * The count is added to `bootstrapped` (and `bootstrapped_measure`, which stays empty because the kit ends with
      the warm-up), and `cshort[item] = tick`.

### 4.10 Phase switch, sampling, finish (C:6004-6011, 2632-2662, 2716-3030)

* **`begin_measure`** at the first tick with `tick − t0 ≥ 432000`, at the end of that tick's handler, so that tick's
  `flows` still did not count:
  * `phase = "measure"`, `m0 = tick`;
  * each real void's `c0 = products_finished`;
  * each machine's `start = products_finished`;
  * silos' parts so far;
  * every belt's `key` (its items with unique ids and positions).
* **`sample`**, when `t = tick − m0 > 0` and `t % 47 == 0`:
  * each machine's status is added to its histogram;
  * for each `run.inserters` entry: `held_all = false` if its hand is empty; `moved = true` if
    `held_stack_position` differs from the first sample's by more than 0.01; `samples++`; `status` = this sample's
    status; `worked = true` if that status is `working`.
* **`finish`** at `t ≥ 2160000`, so the measured time is exactly 36000 s. Counting ran on ticks m0+1 to m0+2160000.
  The report contains:
  * per machine: `crafts = products_finished − start`, recipe (current, else the furnace's `previous_recipe`, else
    `m.recipe`), status histogram;
  * per sink: `outputs[] = {pos, per_s = s.items / 36000, overflow, mixed, local}`;
  * per source: `inputs[] = s.items / 36000`;
  * per drain: `fluid_outputs[]`;
  * `stuck_inserters`: entries with `samples > 1`, not moved, never working, and holding an item at every sample.
    `waiting` is true if drop and pickup are both crafters and the drop target's status is not
    `item_ingredient_shortage`, or if the last status was `waiting_for_space_in_destination`. Entries that do not
    hold an item at every sample count as `idle_inserters`.
  * `stuck_belts`: belts whose key is unchanged and not nil;
  * `timeline`, `relieved*`, `real_voids` (voided = crafts·amount), `seeded*`, `bootstrapped`, `carrier_base`,
    `ground_back`, `ground_lost`, `place_chests`, `relief_exits` (= `run.rx`), `relief_built` (= `run.rb`: pole
    wires, helper poles, signals used), `where`.

  The circuit counters `run.cs` (cells, ports, `ports_unwired`, `no_room` …) are **not** in the report. After
  writing it, `phase = "done"` and `game.speed = 1`.

### 4.11 Functions that do nothing at L1c, with their guards

* `feed_short`: `params.feed_short`.
* `virtual_bots`: `params.virtual_bots`.
* `virtual_tanks`: `params.vb_fluids`.
* `request_need`: `params.request_need and run.req_list`.
* `void_full`: `params.void_full`.
* `relief_demand`: `params.relief_demand`.
* `out_share`: `params.out_share`.
* `splitter_priority`: `params.splitter_priority`.
* `reserve_gates`: `params.reserve` and `loop_first`/`reserve_lf`.
* `relief_fluid_gates`: `run.rgates` and (`relief_gate` or `relief_built`).
* `overflow_last`: `params.overflow_last`.
* `provider_level`: `params.provider_level`.
* `virtual_pumps`: `params.virtual_pumps`.
* The inline blocks are off too: pull (`params.pull`), meter, duty, quotas (`params.flow`), the `--flow` overflow
  gates (`params.flow and run.gates`), fluid gates and governor.

---

## 5. The verdict (verify.py `judge`, V:384-609)

**PASS** means `fails` is empty after all of the following. Exit status 1 on FAIL.

1. **Build**:
   * any ghost that failed to revive → fail;
   * any electric network the energy interface could not be wired to → fail.
2. **Machines**: the report's machines minus `py-gas-vent` and `py-sinkhole`. The real voids are not in
   `run.machines` anyway.
   * A machine with no recipe → fail.
   * `planned[r]` = the mean planned crafts/s per machine of recipe r (plan), and `expected = planned·36000`.
   * *Dead* = crafts == 0 while measured and (`expected` is unknown or ≥ 1). Dead machines **fail only if some output
     already failed its rate**; otherwise they are reported as spare.
3. **Outputs**: for each planned port in `ports.outputs`, in order:
   * Take the nearest unused feed within Manhattan distance 3.5 of (x+0.5, y+0.5), of the same kind (item sink or
     fluid drain).
   * Read `got` = `per_s[base(item)]`, or the sum of all items for a `mixed-*` port.
   * Totals are summed per port item string.
   * **Fail** for an item with a planned rate whose total is below 95% of it (tolerance 0.05), *if it is a target*.
     The job has targets, so any other item falling short is only a note.
   * At L1c the fluid ports have no drain (they are voids), so they show "no feed found": a note, not a fail.
4. **Kept on to the end** (V:542-559):
   * `tl` = the timeline entries with phase `"measure"`; `end` = the last of them; `span = max(2, 10/4) = 2.5` h.
   * `start` = the last entry (of the whole timeline) with `h ≤ end.h − 2.5 + 1e-6`. At L1c that is hour 9, so the
     window is **exactly 3.0 hours**, from absolute tick 1,944,000 to 2,592,000. It ends t0 ticks before the end of
     the measure.
   * For each recipe r with a plan machine having a target product (`planned_target_crafts`: want = Σ of `crafts`
     over all such plan machines of r): `got = end.pf[r] − start.pf[r]` and `exp = want·3·3600`.
     **Fail** if `exp ≥ 2` and `got < 0.8·exp`.
   * A "target craft" is a craft of any machine whose recipe (`get_recipe() or plan_recipe`) is one of those recipes.
5. **Launched**: only if the plan has `"launched"` or there are silos. Rocket parts or crafts per second must be at
   least 95% of plan.
6. **Stuck inserters**: among `stuck_inserters`, those that are not `waiting` and whose last sampled status is neither
   `disabled_by_script` nor `disabled_by_control_behavior`. Any such inserter → fail. Inserters held by their cell
   (LOCAL ≠ 0) read `disabled_by_control_behavior` and are excused. The check-built exit inserters are not judged.
7. **Belts** that never moved are listed only.

The **port rate** is items removed from that port's sink chest(s) while measured, divided by 36000. Because of the
budget (§4.1) it can exceed the plan by at most max(5, rate)/36000, so a pass needs ≥ 95% of the planned rate *and* the
target makers' crafts in the last 3 hours at ≥ 80% of plan.

---

## 6. Surprises, ambiguities, and points that depend on the game

1. **Overflow-port gates never open at L1c** (§3.8.3). `port_of[net][sk.overflow]` is keyed by the boolean `true`
   (C:1619), but it is looked up by item name (C:1760, C:1775). Every wired gate belt therefore stands for the run.
   In py1_c1 every overflow port read 0/s. Surplus leaves only by:
   * the exits;
   * the script relief;
   * real voids and drains;
   * mixed ports;
   * items dropped past a gate;
   * ports whose gate could not be wired.

   If this is fixed, the flow program decides when gates open, and the simulator gets it for free by running the
   program.
2. **A target sink can turn into an overflow sink** (C:2600-2601): once any overflow item is seen on its last belt, it
   is gated by surplus from then on.
3. **Catalysts start with 2 crafts, not 1** (§3.3): `prime` runs before `warm_start` and wants ceil(2a) for an own
   ingredient that is not a seed carrier. Seeds get 5 crafts, and seed carriers 1.
4. **`warm_start` overrides `prime`'s fluid temperature and amount** (it sets the box unconditionally, and it runs
   last).
5. **The fuel top-up adds 5**, it does not fill up to 5.
6. **Fluid seeds are topped up without limit** during the warm-up (every 2 s while short); item top-ups after the
   first craft are capped at 5× the planned rate since the start.
7. **Statuses gate several script actions**, and these statuses are the game's:
   * starters, the kit and the shortage marks need a short status;
   * relief needs a full status;
   * `flows`' `full()` needs `full_output` or `full_burnt_result_output`.

   A machine switched off by its flow cell reads `disabled_by_control_behavior`. Whether that status takes precedence
   over "output full" or "no ingredients" is the game's matter, and it decides whether such a machine gets starters,
   carriers or relief.
8. **Place-result tiles.** Real voids and exits avoid them, but the flow cells, share cells, exit deciders and helper
   poles do not, and the place chests are only created on the first tick, after all of these. A cell standing on a
   drop tile would leave that machine with no chest. Whether `create_entity` then fails or overlaps is the game's
   matter.
9. **A failed real void returns true** after recreating the original infinity pipe. Such a port then deletes
   (exactly 0) or holds at half (at-most 0.5), and it is not counted as a drain.
10. **Drains clear the whole fluid segment** every tick (`clear_fluid_segment_fluid`).
11. **`used(x)` counts other machines of the same recipe**. A catalyst like Py's moss-farm coarse is "used" when there
    are two moss farms, which matters for exit conditions, relief `want` and the cells' `used`.
12. **The carrier kit's base carriers come from every recipe in the game**, not only the plan's. `full[x]` uses only
    the current recipe and counts fluid products unconditionally.
13. **`timeline` and every modulo use the absolute tick**, and t0 is small but not zero. The 3-hour window ends t0
    ticks before the end of the measure.
14. **The circuit counters are not reported** (`run.cs`), so cells with no room, unwired inserters or ports, and
    refused adoptions are not visible in `verify_report.json`. Only the model export shows them.
15. **The model export is taken inside `start`**, before the first tick's place chests, infinity-pipe temperatures and
    `run.makers`. The simulator must apply §4.2 and §4.6 itself at its first step.
16. **Mechanics left to the game**:
    * loader and inserter behaviour under `disabled_by_script`;
    * decider multi-condition evaluation (OR of AND groups by `compare_type`);
    * inserter filters set from circuit signals;
    * `include_in_crafting`, and what "read contents" puts on the wire (input + output + the craft in hand);
    * how `e.insert` routes items (input, fuel, modules);
    * the Py overflow valve's direction and 80% threshold;
    * void buildings choosing their recipe;
    * belts stopped by an enable condition (items can still be dropped onto them);
    * the machines' output limits that produce "full output".
