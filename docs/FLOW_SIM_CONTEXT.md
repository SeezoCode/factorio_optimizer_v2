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

- **The model comes from the game**: the check (tools/factorio-verify/control.lua) exports the factory as built,
  with every part the check adds (flow combinators, share counters, moved gates, exits, place chests, real voids),
  the game's own belt connectivity (undergrounds, splitters, side-loads, loaders), inserter targets, furnace recipes,
  and the state (inventories, belt contents, fluids). Exported right after the build (`--export-model`) or live
  from a running game (a probe over RCON) at any hour, so a live run's next hours are the ground truth for the model
  started from that hour.
- **The control program runs unchanged**: tools/flow-combinator/programs/flow.lua (and share) in Lua 5.2 through
  the `mlua` crate (features lua52, vendored), the same Lua Factorio uses.
- **Belts with positions**: lines (belts between junctions) with items moving at the belt's speed, queueing at the
  end or a stopped belt, picked at the inserter's tile; splitters and side-loads join lines. (Stock stranded past
  the users, the queue at a gate, are position effects.)
- **Fluids** as 2.0 fluid segments (one pool per segment), overflow valves to Py's voids.
- **Circuits generic**: networks from the wires, sums of members' outputs; deciders and arithmetic as in 2.0 for
  what the check builds (relief exits, gates); flow combinators run their programs.
- **The check's scripts that act at L1c** reimplemented: sources (raw inputs), sinks (overflow ports opening),
  loop starters in the warm-up, the carrier kit, the relief script where no exit stands, place chests.
- Crate: `tools/flow-sim` (binary `flow-sim`).

## Status

- 2026-11-29 18:00 UTC: started. mlua builds and runs here (cargo 1.97, gcc 13); now LuaJIT (`luajit52`, vendored)
  with a Lua driver (cells' tables reused; outputs as interned numbers), the share program natively in Rust.
- 18:45 UTC: **py-1 (py1_x1, exported at the build) matches the game in shape**: by hour 58, 57, 57, 45, 26, 24
  (game 59, 46, 25, 9: both decline from the same check fault, the game faster); most recipes within 10-30% over
  hours 1-2; farms loops (seaweed, spores, cadaveric) run 2-4x more in the model (open). Speed: py-1 766x real time,
  logistic ~50x (12 game hours in ~15 min).
- Runs: logi_x1 (logistic L1c 4 h, exported at the build) and py1_x1 (12 h) in the game as calibration targets;
  py2_circ (L1c, older code, no export) as campaign progress. The scheduler is stopped.
- The spec of the check's scripts: tools/flow-sim/CHECK_SCRIPTS.md (written by a subagent from control.lua and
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
- Cells: programs from tools/flow-combinator/programs run unchanged (flow.lua in LuaJIT; share natively), period 30
  in the slot unit % 30, reads only the listed signals with its own output taken out where in and out share a
  network, counted signals integrated per step.
- The check's scripts: sources (50 of each kept item), sinks (target budget per item shared by its sinks, the
  20-item gate, overflow sinks opening only when backed up and a maker stands full; target sinks never overflow
  since the fix), relief (exit chests emptied every 60 ticks; script relief of full machines by relief_scan).
  **Not yet**: seed_tick (loop starters in the warm-up), the carrier kit, the furnace recipe learning, place chests
  (the model's place-result machines put into their output directly), the verdict's kept-to-the-end rule.

## How to use

- Export: `verify.py <run> <flags> --export-model solves/<run>/flow_sim_model.json` (exports at the build, then the
  game runs as usual) or `--export-only` (build, export, stop: minutes). Live: `tools/flow-sim/export_live.py <run>`
  (games started with the exporter only).
- Run: `tools/flow-sim/target/release/flow-sim <model.json> [--hours H] [--report out.json] [--chain] [--dump]
  [--trace-machine N] [--trace-seg ID]`; build with `cd tools/flow-sim && cargo build --release`.
- Compare with the game: `python3 tools/flow-sim/compare.py <run> [--hours H]` (pack crafts by hour, recipes).

## Plan

1. Exporter (Lua, control.lua + verify.py `--export-model`, probe `probes/export.lua`).
2. Rust core: loader, machines, inserters, belts, fluids, circuits, Lua cells, the check's scripts, report.
3. Calibration: py1 and logistic (export at build, run the game alongside), live exports of the L1c runs; and the
   faults fixed on 2026-11-29 (ash channel, rate cap without behind passing up, coarse self exits, gates at the
   port, the quota deadlock, barrels onto a port-only belt, shares by turns, the naphtha filler's fluid) must come
   back in the model when their fix is undone.
4. Back to the sciences; readme entry.
