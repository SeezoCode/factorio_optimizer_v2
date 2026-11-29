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

- 2026-11-29 18:00 UTC: started. mlua (lua52, vendored) builds and runs here (cargo 1.97, gcc 13).
- Runs kept as live calibration targets: logi_c1 (logistic L1c, 3 h test), py2_circ, chem_circ (L1c, 12 h);
  py3_circ stopped; the scheduler stopped (restart it after: `nohup python3 tools/py-campaign/launch.py sched --max 4
  >> solves/sched.log 2>&1 &`).

## Plan

1. Exporter (Lua, control.lua + verify.py `--export-model`, probe `probes/export.lua`).
2. Rust core: loader, machines, inserters, belts, fluids, circuits, Lua cells, the check's scripts, report.
3. Calibration: py1 and logistic (export at build, run the game alongside), live exports of the L1c runs; and the
   faults fixed on 2026-11-29 (ash channel, rate cap without behind passing up, coarse self exits, gates at the
   port, the quota deadlock, barrels onto a port-only belt, shares by turns, the naphtha filler's fluid) must come
   back in the model when their fix is undone.
4. Back to the sciences; readme entry.
