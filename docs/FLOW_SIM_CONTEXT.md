# Flow simulator: persistent context

Read this first when resuming work on the simulator (it is the simulator's memory file; the campaign's is
[CAMPAIGN_CONTEXT.md](CAMPAIGN_CONTEXT.md), the history [CAMPAIGN_LOG.md](CAMPAIGN_LOG.md)).

## The task (from the user, 2026-11-29 ~18:00 UTC)

- A fast model of a factory's item flow, to catch in minutes what an in-game check (12 to 20 hours for a Py science
  at L1c) finds: deadlocks of the control rules, missing channels, loops that drain, belts that strand stock,
  distribution by turns instead of by plan. The real game stays the judge of a pass; the model filters.
- **Rust** (the user plans to port the optimizer from Kotlin to Rust later; a port of the solver gave ~2x). Precision
  over speed of development; subagents allowed. Dead runs may be dropped to give it the machine.
- When it is done and catches most of the issues the game shows: back to the Py sciences with it (phase 2: L1).
- Keep this file as the persistent memory; at the end an entry in readme.md on how it works and how to use it.
- Deadline of the campaign: 2026-12-06 19:00 UTC (report then).

## Decisions

- **The model comes from the game**: the check (mods/factorio-optimizer-verify/control.lua) exports the factory as
  built, with every part the check adds (flow combinators, share counters, moved gates, exits, place chests, real
  voids), the game's own belt connectivity (undergrounds, splitters, side-loads, loaders), inserter targets, furnace
  recipes, and the state (inventories, belt contents, fluids). Exported right after the build (`--export-model`) or
  live from a running game (a probe over RCON) at any hour, so a live run's next hours are the ground truth for the
  model started from that hour.
- **The control program runs unchanged**: mods/flow-combinator/programs/flow.lua (and share) in Lua 5.2 through
  the `mlua` crate (features lua52, vendored), the same Lua Factorio uses.
- **Belts with positions**: lines (belts between junctions) with items moving at the belt's speed, queueing at the
  end or a stopped belt, picked at the inserter's tile; splitters and side-loads join lines. (Stock stranded past
  the users, the queue at a gate, are position effects.)
- **Fluids** as 2.0 fluid segments (one pool per segment), overflow valves to Py's voids.
- **Circuits generic**: networks from the wires, sums of members' outputs; deciders and arithmetic as in 2.0 for
  what the check builds (relief exits, gates); flow combinators run their programs.
- **The check's scripts that act at L1c** reimplemented: sources (raw inputs), sinks (overflow ports opening),
  loop starters in the warm-up, the carrier kit, the relief script where no exit stands, place chests.
- Crate: `crates/flow-sim` in the workspace (library `flow_sim`, binary `flow-sim`; moved from tools/flow-sim on
  2026-12-05; its Python helpers became `flow-sim` subcommands, and those that need the game `fo-check`
  subcommands; the Python went on 2026-12-06).

## Status

- 2026-11-29 18:00 UTC: started. mlua builds and runs here (cargo 1.97, gcc 13); now LuaJIT (`luajit52`, vendored)
  with a Lua driver (cells' tables reused; outputs as interned numbers), the share program natively in Rust.
- 18:45 UTC: **py-1 (py1_x1, exported at the build) matches the game in shape**: by hour 58, 57, 57, 45, 26, 24
  (game 59, 46, 25, 9: both decline from the same check fault, the game faster); most recipes within 10-30% over
  hours 1-2; farms loops (seaweed, spores, cadaveric) run 2-4x more in the model (open). Speed: py-1 766x real time,
  logistic ~50x (12 game hours in ~15 min).
- Runs: logi_x1 (logistic L1c 4 h, exported at the build) and py1_x1 (12 h) in the game as calibration targets;
  py2_circ (L1c, older code, no export) as campaign progress. The scheduler is stopped.
- 19:00-19:35 UTC: **the assembler output limit** (sandbox, tools/flow-combinator/test/sandbox.py with
  limits.lua/gate.lua kept in the scratchpad): an assembler stands `full_output`, and inserters put nothing more into
  it, once an item product holds the insertion limit's crafts of it (`max(2, ceil(1.166 / craft s) + 1)` crafts: 3
  gears at 0.667 s or 1 s a craft, 4 at 0.4 s, 2 for slow recipes; Py-1's research center stood full with 6 packs =
  2 crafts of 3). The machine still crafts what it holds, up to a stack (100 plates put in made 50 gears). Furnaces
  fill their result slot (a furnace stood working with 81 plates). With it **py1_x1 matches the game by hour**: 55,
  49, 26, 24, 25 vs 59, 46, 25, 24, 25 (the drop from ~57 to ~25 is the pack port's budget, the plan rate 24.5
  crafts/h, reached when the buffer behind the port is full: no fault). Raw inputs within 5-10% (quartz ore 28049
  vs 26880, coal 12490 vs 11907). Open: the farms cluster (yaedols spores, seaweed, cadaveric, hydrogen) runs about
  2x in the model; each step follows the flow program's rules (the urea maker, on in the model and off in the game,
  posts "behind" and the spore maker's cap gives way); the game's seaweed farm barely ran in hours 1-2 (2, 1 crafts)
  where the model's ran at the cap.
- **Old exports lack fields** the model reads (primes, carrier_base before 18:30; fluids before 19:45): use
  `replay.py <run> --no-sim` to export again with the run's own code and today's exporter (logi_x1 done:
  solves/logi_x1/flow_sim_replay_model.json; py1_x1's old export works as the farms need no kit).
- Fixed in the model 19:40: seed temperatures are lists (`steam: [150]`) and the check takes the first candidate in
  the ingredient's range (a product's temperature, the seed temperatures, the fluid's default) or seeds nothing; the
  model had seeded steam at 15 where an oil refinery needs 250 (logistic's oil chain stood still). Logistic at 1.08
  h: 189 of 385 recipes within 30% (139 before). Open: sodium bisulfate/sulfate 950 vs 65 crafts, nexelit ore 2165
  vs 362; the pack chain stops at animal samples.
- 20:00 UTC: **belt throughput fixed**: loaders, splitter outputs, side-loads and inserter drops each put at most
  one item a lane a step (12 items/s for a loader, 6 for an inserter's hand, where an express belt takes 45). Items
  entering a belt in a step now lie GAP apart at the distance they would have travelled (sandbox: an inserter with a
  hand of 3 feeding a machine from a sparse belt takes one item and swings, as the model does). With it py1_x1:
  59, 46, 26, 24, 24 vs the game's 59, 46, 25, 24, 25; automation's morning L1c runs (auto_c1, auto_c2) went from
  76-79% to 98%, the game's 98%.
- **Replays** (replay.py, verdicts.py; that day's code, today's exporter, export only): auto_L0, auto_L1, mil_L0,
  mil_L1 PASS/PASS with 13 of 13 recipes within 30% over 24 h; auto_c1, auto_c2 (cells reading every signal, the
  mod of the morning: the model reads all where a cell has no reads list) PASS/PASS 98%; auto_x1 PASS/PASS 99.6%.
- Logistic: the game itself as the reference, sampled: logi_x2 (every 2 min) and logi_x3 (every 3 s for 10 min),
  same build as logi_x1 (code b59854a, the replay worktree). At game second 12 all 385 recipes agree; by minute 2
  25 part (grade-1-nickel 58 vs 26: its recycling loop ran twice as fast in the game in minutes 1-4).
- 20:30-21:10 UTC, **the start of logistic, machine by machine** (logi_t1: the same build at --speed 1, every
  machine's crafts, status and cell decision recorded every 30 ticks for 100 s by probes/recall_start.lua; the
  model's --mseries; tools/flow-sim/mseries.py sets them side by side). Three model faults found and fixed:
  1. **Initial status**: the model started every machine "working"; right after the build the game's stand "no
     power". A cell reading W=1 at its first run finds its machine not short, switches it off, and from then on
     (was_on false) it never counts as short again: chains of primed machines slept 15 s and more.
  2. **Pass-through fluid boxes** (sandbox and both exports): a machine box with an input-output connection is part
     of its segment (same segment id, filled to the same fraction as the pipes: a nursery's sludge box 14.6 of 800,
     the pipes 1.83 of 100); only boxes with one-way connections are tanks of their own that fill first. The model
     had filled such a box from the pipes at once.
  3. **"Include in crafting" counts the craft's fluid** (sandbox: a chemical plant with 20 petroleum gas in its box
     and 20 in the craft read 40): the model counted only items, so a loop user (loop keep 2 crafts) read 20 of 40
     and asked, waking makers 150 ticks early.
  After these, first switch-ons agree within 30-60 ticks for most machines through the first minute; later the
  logistic model still parts (water barrels, tar distillation at ~50 s: inserter and belt timing).
- 21:00 UTC, more sandbox facts, in the model now:
  - **Inserter rates** (full research: hand 3, bulk 12; per 60 s): basic 2.55/s chest to chest, 2.25 belt to chest,
    2.50 chest to belt; fast 7.5, 6.7, 6.9; long-handed 3.75, 3.4, 3.6; bulk 30, 17, and onto a belt **14.4 express,
    11.3 fast, 6.9 yellow** (it lets items onto a belt one each 0.217 tiles the belt moves; swings 22 ticks there and
    back; test/bulkdrop.lua, 2026-11-30). The 6.77 of 11-29 was wrong: that test's belt ended in one fast inserter,
    which drained 6.9/s. The model's swing times are within 4%.
  - **How a segment shares fluid among its input boxes**: by creation order, not fill level: 200 water into 25
    pipes with four chemical plants went 71.9, 54.7, 41.6, 31.7 (each 0.76 of the one built before) whatever the
    boxes held; on 75 pipes 85, 78, 71.5, 65.5 (0.917); oil refineries 0.873 and 0.957. Modelled as weights
    (1 - f)^k by machine id, f = 600 / segment capacity (the chemical plants'; the refineries' is about half: open).
  - Sensitivity seen: a barreler needing 50 of a 200 batch split four ways got 49.5 in the model and enough in the
    game; it kept asking and its maker made a second craft. Threshold effects like this make a big looped factory
    part from the game within minutes; the totals (crafts in the first 40 s: game 778, model 779) agree.
- 21:30 UTC, **inserters in a shuffled order** (seeded): the outputs of one machine take its items in turn. With
  a fixed order a barrel maker's three planned outputs (81%, 17.5%, 1.5%) gave everything to the first, the 1.5%
  branch to a TBP plant, which filled with 340 barrels and starved the barrel loop; the carrier kit then handed in
  326 barrels (the game 58). The game split the same maker's barrels 22/68/42. The plan-share rule does not mend
  that alone: an output that has not moved in 5 s is not "free", so the ahead one is never held (worth fixing in
  the flow program: starved by a sibling is not "cannot move").
- **Where the model stands (21:30)**: every replayed past run gets the game's verdict, 10 of 10 (auto_L0, auto_L1,
  auto_c1, auto_c2, logi_c1, mil_L0, mil_L1, py1_L1d, py1_c1 FAIL in both, py1_circ), most with 44-50 of 50 or 13 of
  13 recipes within 30%. Logistic L1c (logi_x3 vs the game's logi_x1, same build): pack crafts by hour 8, 7, 7 vs
  10, 8, 9; 285 of 385 recipes within 30% over three hours. Py-1 (py1_x1): 58, 48, 24, 25, 24 vs 59, 46, 25, 24, 25.
  Automation (auto_x1): 99.6% vs 99.6%.
- The spec of the check's scripts: crates/flow-sim/CHECK_SCRIPTS.md (written by a subagent from control.lua and
  verify.py at commit 24f8fca). It found two faults of the check, both fixed: L1c's overflow ports keyed by a
  boolean (they never opened), and target ports turning into overflow ports for good.

## What the model does (and how it was checked)

- Belts: paths of entity lanes (Factorio's transport lines; positions from get_detailed_contents), GAP 0.25, items
  move at belt_speed x dt, queue at a path's end; continuations, side-loads (mid-tile onto the near lane), splitters
  (alternating by lane, priority, filter), loaders (output: chest to belt at 8 items/tile; input: belt to chest),
  gates (a belt with an enable condition is a path of its own, stopped while the condition fails). Inserters drop on
  the far lane, pick from the whole tile.
- Machines: crafting with speed (with modules) and productivity bonus; random amounts and probabilities; output
  slot up to a stack (sandbox: a gear machine filled 50 gears before running out of plates); inserters fill to
  Factorio's automated insertion limit (two crafts, more for recipes under 1.166 s; not yet checked in the sandbox:
  the sandbox inserter test was inconclusive); burners: fuel slot first (5 items), burnt results to a slot of a
  stack, full burnt result stops the machine.
- Fluids (sandbox-checked): a machine's box is a tank of its own (it fills first; the pipes share the rest evenly);
  segments are pools; a box linked through a valve or pump gets only what the valve passes; overflow valves pass
  what is over 80%; Py's sinkhole/vents void their box; infinity pipes: at-least/exactly keep the segment at that
  fill, at-most cap it, remove drains it.
- Circuits: networks summed from members' outputs each step (held values; pulses summed over the step for counted
  signals); conditions incl. signal-anything/everything; deciders as in 2.0 (OR of AND groups, per-network inputs,
  one step of delay); inserters with circuit-set filters (relief exits).
- Cells: programs from mods/flow-combinator/programs run unchanged (flow.lua in LuaJIT; share natively), period 30
  in the slot unit % 30, reads only the listed signals with its own output taken out where in and out share a
  network, counted signals integrated per step.
- The check's scripts: sources (50 of each kept item), sinks (target budget per item shared by its sinks, the
  20-item gate, overflow sinks opening only when backed up and a maker stands full; target sinks never overflow
  since the fix), relief (exit chests emptied every 60 ticks; script relief of full machines by relief_scan).
  Loop starters (seed_tick) and the carrier kit since 19:00. **Not yet**: the furnace recipe learning, place chests
  (the model's place-result machines put into their output directly), the verdict's kept-to-the-end rule.
- Assemblers: full_output at the insertion limit's crafts of an item product (inserters stop feeding; it still crafts
  what it holds); furnaces up to a stack.

## How to use

- Export: `fo-check <run> <flags> --export-model <file>` (exports at the build, then the game runs as usual) or
  `--export-only` (build, export, stop: minutes; the model in the check's out folder, flow_sim_model.json). Live:
  `fo-check export-live <check>` (games started with the exporter only). Without a game: `fo phase runs/<run> sim`
  builds the model from the run's blueprint as the check would build it, runs it, and keeps it in sim/model.json.gz.
- Run: `target/release/flow-sim <model.json> [--hours H] [--report out.json] [--chain] [--dump]
  [--trace-machine N] [--trace-seg ID]`; build with `cargo build --release -p flow-sim`.
- Compare with the game: `flow-sim compare <run> [model] [--hours H] [--programs DIR]` (pack crafts by hour, recipes).
- Replay a past run with its own code: `FLOW_SIM_SCRATCH=<dir> flow-sim replay <run> [--hours H] [--no-sim]` (a git
  worktree at the last commit before the run's start, today's exporter patched in, `--export-only` with the run's
  flags, then compare with that day's combinator programs). L0, L1, L1c only, and only runs from before 2026-12-06
  (that day's check is its verify.py, which needs python3).
- The report (`--report`) also holds `end` (crafts by recipe at the end, for a live game at any hour),
  `bootstrapped`, `seeded`, `carrier_base`, `taken`/`taken_measure` (sinks), `given`/`given_measure` (sources),
  `voided` (Py's voids, by fluid), `relieved`. Probes to set beside them (mods/factorio-optimizer-verify/probes, run
  with `fo-check probe <check> <probe.lua>`): taken.lua, given.lua, sinks.lua, tl.lua (`now.voided` is the relief),
  rstat.lua and feed.lua (machines of a recipe), cell.lua.
- `--trace-machine` takes a machine index or its entity id; the trace shows what the cell read and wrote.
  `--trace-signal SIG`: every cell that puts SIG out in the first 3000 ticks. `--where ITEM`, `--belt ID`,
  `--dump --dump-all` (every inserter). `--series N` (crafts by recipe every N s; `flow-sim series` against a game
  sampled by probes/pf.lua), `--mseries N` (every machine every N ticks for 6000 ticks; `flow-sim mseries` against
  probes/recall_start.lua injected right after a --speed 1 build). A recorder for a few machines: probes/rec_start.lua.
- Unit numbers differ between builds of the same layout: compare a game with its own export.
- **Diagnostics** (`--diagnose [--diagnose-every H]`, src/diag.rs; printed at the end, and under `diagnose` in the
  report): 0 model gaps (inserter targets the loader could not resolve); 1 machines under 20% working, with their
  status shares and what their cell decided (the flow program's mem.why: target, free, wait <product>, hand, push,
  cap, idle); 1a inserter-bound machines (starved or full 10%+ while their inserters swing 85%+: a layout fault;
  inserters waiting to pick mean a short supply, waiting to drop a full belt); 1b stalls (last craft over an hour
  before the end); 1c waits no maker answers (a user's channel where every maker's cell stays off; "no maker on this
  channel" is a wiring gap of the check's builder); 2 fluids at the wrong temperature; 3 belt queues no inserter
  picks from (through splitters; queues at ports' closed gates only counted); 4 machines standing full and their
  takers; 5 loop items by hour; 6 item balance. `--chain` / `--chain-every H`: the pack's shortage chain, each machine
  with its cell's decision.
  7 leaks (what ports and relief exits took of an item while machines stood short of it); loop items include
  two- and three-recipe loops, those that ran dry first. `--where a,b`, `--seed N`; `flow-sim sweep --models run:h,...
  --seeds 1,2,3 --variant base --variant 'name:old=>new;;old=>new'` (flow.lua variants over models and seeds).
  `--flow a,b` (2026-11-30): every maker and user of an item or fluid over the run, planned and actual rate, the
  share of plan, the status it stood in most and its cell's decisions (chem's ammonia: one by-product maker for 11
  users; logistic's barrel makers at 3-5x plan on scarce steel). `--diagnose` section 8 "queued past a short machine":
  a machine short of an item that queues on its own belt past the point its inserter picks at (py3's hot-air maker,
  hop 18 of 26 on the gas-bladder belt, 292 bladders queued at the end for the acetylene maker).
- **Deterministic since 2026-11-30 10:40**: maps use a fixed hasher (world.rs `HashMap`/`HashSet` aliases: SipHash
  with zero keys; write `HashMap::default()`, not `new()`), and LuaJIT is built with `LUAJIT_SECURITY_PRNG=0`
  (.cargo/config.toml at the repository root since the move into the workspace; after changing it `cargo clean -p
  mlua-sys`), so its string hashes and `pairs` order are the same in every process. One `--seed` gives one run
  (py1_x1 3 h: identical reports). Results before that differed between processes with one seed.
- Found with them on 2026-11-29 night, fixed in the check's builder: (a) a raw source's belt network had unknown
  arrivals, so every user taking from it got a channel there for each ingredient (chem's nas-battery waited for
  pbsb-alloy on the sulfur feed); (b) a product the recipe also takes with a gain (oleochemicals from skin,
  bacteria-1 10 in, 11 out; Py's moss coarse; kicalk seeds) was no product of the cell: its users' waits never
  turned it on. It now listens on its channels (flow.lua: `listen`, no push).

## Plan

1. Exporter (Lua, control.lua + verify.py `--export-model`, probe `probes/export.lua`).
2. Rust core: loader, machines, inserters, belts, fluids, circuits, Lua cells, the check's scripts, report.
3. Calibration: py1 and logistic (export at build, run the game alongside), live exports of the L1c runs; and the
   faults fixed on 2026-11-29 (ash channel, rate cap without behind passing up, coarse self exits, gates at the
   port, the quota deadlock, barrels onto a port-only belt, shares by turns, the naphtha filler's fluid) must come
   back in the model when their fix is undone.
4. Back to the sciences; readme entry.
