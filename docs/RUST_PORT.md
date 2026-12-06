# Rust port: persistent context

Read this first when resuming work on the port. It is the port's memory file: the task, the decisions, the
conventions every module follows, and where each part stands.

## The task (from the user, 2026-12-05 ~14:30 UTC)

Rewrite the whole optimizer in Rust: the Kotlin program (src/main/kotlin, ~21,300 lines + 5,500 lines of tests) and
the Python tools around it (game check launcher, exporter driver, level tagging, builds page, scheduler, analysis
scripts). **Port everything** (robots, beacons, quality, Space Age, other mods included). **Quality over speed**:
subagents are allowed for well-bounded modules, but nothing counts as ported until it matches the Kotlin version.

The user's fixes on the way:

1. **Live progress and steering in the browser UI** that works: the old one polled every 2.5 s, guessed a run alive
   from its status file's age (< 20 s) and appended commands to a file with no acknowledgement.
2. **Stitch on command only**: no automatic preview stitches during the block search.
3. **Modular**: a run is phases that can be started, stopped and resumed one at a time.
4. **No images** (no PNG rendering) unless one has to be generated; the UI draws everything.
5. **The flow model (tools/flow-sim) as part of the routine.**
6. **Belts that look like belts** in the UI (direction, tier, undergrounds, splitters), with an option to show the
   items planned on them.
6. Browser UI only (no terminal live view).
7. Before deleting the Kotlin version from the main line: a branch with the old version. Done: `kotlin-legacy`
   (pushed 2026-12-05 14:40 UTC, at commit 358c383).

## Agreed design

- **Run folder + phases**: plan → split → blocks → floorplan → route (stitch) → emit → sim → check. Each phase reads
  files from the run folder and writes its own, with a manifest of its inputs' hashes (generalising today's plan.key);
  a phase whose inputs changed shows as stale. Long phases (block search, routing) checkpoint, so stop + start goes on.
- **One append-only event log per run** (`events.jsonl`): the server streams it to the browser (Server-Sent Events);
  a reconnecting page resumes from its last offset. Commands carry an id; the run logs `received` then `applied` (or
  `refused` with the reason), so the UI shows whether a command took effect.
- **Repeatable runs**: one seed drives everything; results do not depend on thread timing where that can be avoided
  (today "the first floorplan that routes wins" differs between runs).
- **A job queue** with a core budget and a hard time limit per job (no runs going on for hours unnoticed).
- **Levels (L0..L5) and the test copy built by the emit phase**, not merged by hand afterwards (tag.py merges caused
  two mistakes in the campaign's last week). Done (2026-12-06): the emit phase writes emit/levels/ (each level's
  factory and test copy with the parts the check builds, from the flow model's builders; "Level blueprints" below).
- **The flow model's input built from the optimizer's own layout** (no game needed); the game export stays as a
  calibration test (the same blueprint both ways must give the same model).
- **Game check launcher in Rust** (headless server over RCON), results in the same run folder and UI. The in-game
  mods stay Lua (mods/: factorio-optimizer-verify, the check's; factorio-optimizer-exporter, flow-combinator,
  factory-flow, flow-sim-probe; under tools/ until 2026-12-06).

## Workspace

```
Cargo.toml              workspace
crates/fo-core          the optimizer library: data, geom, config, emit, plan, validate, route, place, power,
                        search, blocks (one crate: the Kotlin packages refer to each other in cycles)
crates/fo-run           phases, run folder, manifests, event log, commands, job queue
crates/fo               the `fo` binary: CLI and the browser UI's server (axum); ui/ assets embedded
crates/flow-sim         the flow model (moved from tools/flow-sim), a library and its own binary
crates/plan-sim         the plan-level tools of tools/plan-sim (simulators, margin, readings of a check run) and
                        LpFileTest's LP-file solver, a library and the `plan-sim` binary
crates/fo-check         the in-game check's launcher (verify.py), help levels (launch.py LEVELS), the verdict,
                        tagging (tag.py), the game data export (export.py): a library and the `fo-check` binary
crates/fo-blueprints    community blueprints (tools/blueprints): metrics and layout patterns, test copies, the
                        benchmark tables, factorio.school search and download; a library run by `fo bp`
crates/flow-sim/bench   the simulator's speed bench (bench.sh, unpack.sh, six models)
ui/                     the browser UI (static files)
data/                   built-in data, compiled into fo-core: the game data (recipes.json: base and Space Age) and
                        the example job and tuning (config.json, example_config.json, tuning.json); the
                        Pyanodon and Krastorio 2 exports (pyanodon.json, krastorio2.json), read as files
jobs/                   example jobs (the Pyanodon sciences, rocket silo, Krastorio 2)
mods/                   the in-game mods, Lua: factorio-optimizer-verify (the check's, with probes/ and live/),
                        factorio-optimizer-exporter, flow-combinator (with its programs), factory-flow,
                        flow-sim-probe
tests/jobs/             the small jobs the tests run (t1..t4, acid, cross, fork, pair)
tests/placements/       saved placements of the Kotlin tests (no Rust test reads them)
tests/golden/           outputs of the Kotlin version for parity checks, regression data now (FO_BLESS=1 writes
                        them anew where a test supports it); the programs that wrote them are in the history up
                        to commit a1f46bc
```

Until 2026-12-06 the repository also held the Kotlin version (src/, the Gradle build, `optimize`) and the Python tools
(tools/); they are in the history up to commit a1f46bc.

## Conventions (every module)

- **Traceability**: each Rust file starts with `//! Port of src/main/kotlin/<pkg>/<File>.kt` and keeps the Kotlin
  doc comments (they record why things are as they are, with the game evidence). Names: Kotlin `camelCase` →
  `snake_case`, types keep their names. Keep the Kotlin structure (one Rust module per Kotlin file) unless there is a
  reason, written down here.
- **JSON**: serde. Game data (Gson, `LOWER_CASE_WITH_UNDERSCORES`, unknown keys ignored, `{}` read as an empty list):
  `#[serde(rename_all = "snake_case")]`, lists through `de::lenient_vec`. Jobs and tuning (kotlinx, strict): unknown
  keys are errors (`deny_unknown_fields`), `None` omitted on write, defaults written. `serde_json` with
  `preserve_order`; maps that the Kotlin version iterates in insertion order are `IndexMap`.
- **Gson difference**: Gson fills a missing field with the JVM default (0, false, null) ignoring Kotlin defaults; serde
  uses the declared default. Where that changes behaviour it is noted at the field.
- **Game tables** (Kotlin `GameConstants`, one game's data in use at a time, the one loaded last): a process-wide
  `RwLock<Arc<GameTables>>`; `game()` hands out the current `Arc`. Tests that swap tables take a lock.
- **Errors**: Kotlin `error()`/`require()` on bad input (jobs, files) → `anyhow::Result` at the boundary; on broken
  invariants (a bug) → `panic!` with the same message. `runCatching` → explicit `Result` handling.
- **Randomness**: every seeded choice uses `util::random::SplittableRandom` (SplitMix64, bit for bit the generator of
  Kotlin's `java.util.SplittableRandom`), so a seeded single-threaded part gives the same numbers on every platform.
  The router's endgame, the trial's nudges and `fo fuzz`, which used `java.util.Random` in Kotlin, use it too (with
  its own `shuffle`) since 2026-12-06.
- **Collections**: Kotlin's `mutableMapOf`, `mutableSetOf`, `groupBy`, `associate*`, `toSet` keep insertion order:
  `IndexMap`/`IndexSet`. Where the order of a map or set changes a result (which of several maximum flows a max flow
  finds, which tile a search starts from, the order of errors or of items in a message), it is fixed: keyed by an id
  or index (entity, net, link, machine, chain) it is a `BTreeMap`/`BTreeSet` (ascending), otherwise an
  `IndexMap`/`IndexSet` (the order the keys came) or a list sorted before use. Lookup-only maps are `HashMap`.
  Priority queues are `std::collections::BinaryHeap` with the tie-break in the key (the push order, or the lower
  index; `f64` costs ordered by `total_cmp`), or the router's `route::min_heap::MinHeap`. Until 2026-12-06 Java's hash
  order and `PriorityQueue` ties were emulated (`util::jhash`, `util::jqueue`) to match the Kotlin goldens (log).
- **Not yet ported dependencies of a test**: where a parity test needs a function of a part not ported yet (the route
  helpers' test needs search/Trial.kt `validationSpec` for `place_drains`), the test file carries a port of it, marked
  as such; it goes when that part is ported.
- **Math**: Kotlin's `hypot` is Java's `StrictMath.hypot` (fdlibm), which can differ from the C library's in the last
  bit: `util::jmath::hypot` where a distance is compared (pole wire reach).
- **Floats**: f64 everywhere Kotlin has Double; formatting of reports follows Kotlin's (`%.1f` etc.): `util::fmt::fixed`
  rounds the shortest decimal form half up, as Java's Formatter does (3.815, just below in binary, prints "3.82").
  Kotlin's `sum()` starts from +0.0 (`util::ksum`; Rust's `Sum` from -0.0), `maxOf`/`minOf` are Java's `Math.max`/`min`
  (`util::jmax`/`jmin`: NaN and signed zeros).

## Parity

Nothing is ported until it matches. Levels:

1. **Exact**: game data loading (every recipe, item, entity, fluid temperature split), blueprint JSON (decode → encode
   gives the Kotlin JSON), tuning and job parsing (same values, same errors), validator verdicts on saved layouts.
2. **Exact where deterministic**: router and placer runs given the same inputs and seed (single-threaded).
3. **Equivalent**: planner (HiGHS instead of OR-Tools GLOP, SCIP itself instead of SCIP through OR-Tools; an LP's
   optimum need not be unique: compare objective, machine counts and validity), searches and factories (same success
   rate and sizes within noise on the benchmark jobs).

Golden outputs came from the Kotlin build (`build/install/factorio_optimizer_v2`, JDK 25 here: `apt-get install
openjdk-25-jdk-headless`, then `./gradlew installDist`) and live in `tests/golden/`; `tests/golden/make.sh` regenerated
them with the Java programs in `tests/golden/src/` (run from the repository root). The Kotlin tests (src/test/kotlin)
are ported as Rust tests. The Kotlin build, make.sh and the Java programs were removed on 2026-12-06 (in the history
up to commit a1f46bc); the goldens stay as regression data, their file names and the paths inside them rewritten for
the new layout (plans/tests__jobs__t1.json.gz was plans/src__test__resources__jobs__t1.json.gz; gzip -9 -n).

Since 2026-12-06 the Rust version no longer imitates Java's hash order, `PriorityQueue` ties or `java.util.Random`
(Conventions: Randomness, Collections), so where the Kotlin version took one of several equally good choices a case
can now differ from its golden. Such a case passes while it comes out as blessed: tests/golden/blessed/<test>.json
maps it to a digest of this version's whole output for it (FNV-1a of the values' `Debug` text, times left out;
tests/common `Blessed`), and `FO_BLESS=1 cargo test --test <test>` records the cases that differ, after a review of
the differences the test prints. A blessed case that equals its golden again drops out of the file; one whose output
changes fails until it is reviewed and blessed again. Every other case still has to equal its golden.

Beyond the trials, a part's dump program (PowerDump.java, RouteHelpersDump.java) called each public function on inputs
taken from the trial stages, varied, and wrote every call with its arguments and result. To keep them small, entity
lists go once per group (the validator dump's compact form) and calls name them by index or as a change of another
list (`{"base", "set", "add"}`); a Kotlin lambda argument goes as the table of its values (an item per net, a level
per item). RouteHelpersDump.java also read Pyanodon blocks factory runs (solves/*/resume, not in the repository):
make.sh's line needed them in the checkout it ran in, or their folder as a third argument.

## Status

| Part | Kotlin | State |
|---|---|---|
| workspace, this file | | done |
| data, geom | data/ geom/ | exact: 3 game data files (tests/data_parity.rs) |
| config | config/ | exact: 104 job files + 32 edge cases, tuning, overrides (tests/config_parity.rs) |
| emit: codec, blueprints | emit/Encode.kt, Blueprint.kt | exact: 15 blueprints up to 58k entities, every feature (tests/blueprint_parity.rs) |
| emit: verify kit | emit/VerifyKit.kt | exact: 28 cases + t1-hand, as data (resources/verify_kit.json) |
| plan | plan/ | identical on 49 base/Space Age/Krastorio plans incl. quality, recycling, margin, beacons, burners, silos (tests/plan_parity.rs); Pyanodon (both solvers at their 600 s limit on the large ones, so time-limited incumbents): identical on py_science_1 and the automation pack; fewer machines everywhere else (chem_margin 424 vs 487, chem_margin3 425 vs 489, chem_margin5 432 vs 505, py_red_factory 101 vs 197, py_red_auto 24 vs 26) at a program cost 1.9 % above Kotlin's on chem_margin, equal on chem_margin3, and 5 %, 43 % and 7 % below on the others; the Py sciences replanned with SCIP for the fixed-charge program (2026-12-06, the container, 5000 nodes): military 12, automation 13, Py 1 29, logistic 137, Py 2 221, chemical 339, Py 3 517, production 767, Py 4 979 machines (the Kotlin plans the campaign laid out: 13, 13, 50, 386, 411, 487, 569, 838, 989); production took 73 min, Py 4 46 min, Py 3 74 min |
| validate | validate/ | exact: 62 layouts (54 search trials of 32 base/Space Age/Krastorio jobs, 6 Pyanodon factories up to 58k entities, 2 hand-made edge-case blueprints) and 2404 seeded breakages of them; every error type, same errors in the same order, word for word, except 10 breakages (blessed): the split-output errors of one machine in another order, or a short max flow leaving another consumer short by the same amount; 4-5x faster (tests/validate_parity.rs) |
| route | route/ | exact: the path finder and pipe router on every routing run of the trials (124 runs: feedback rounds, spread retries, near misses with the longer endgame; 2 beacon trials with their spots), same entities, log, congestion history (f32, as a map), conflicts, direct insertion, chain statistics (tests/route_parity.rs); 2-3x faster. Since 2026-12-06 65 of the 126 runs take other equally good choices or endgame draws and are blessed; each still succeeds or fails as Kotlin's did |
| route: ports, ends, control, drains | route/RingPorts.kt, PortEnds.kt, SurplusControl.kt, LoopGates.kt, OverflowLast.kt, Spoilage.kt (placeDrains) | exact: ring ports, port ends, cracking control, loop gates and drains of the 64 trial attempts that reach them, and 5001 more calls of every public function (other belts and boxes, walled ports, exit rooms, fluid voids, overflow exits, provider bars and levels, drains with other chests, inserters and blocked tiles; finished layouts; 7 Pyanodon blocks from solves/*/resume; the Kotlin tests' cases) (tests/route_helpers_parity.rs; tile sets, exit rooms and the circuit wires add_loop_gates adds compared as sets) |
| place | place/ | exact: clusters, start placements and every anneal (first and after each routing round, history fed back) of 74 search trials of 40 jobs, incl. column starts, column-only moves, clusters and cells, snap moves, the path belt cost, beacon lattices (tests/place_parity.rs). Since 2026-12-06 19 of the 112 anneals are blessed: costs summed in another order differ in the last bit, and the anneal takes another path from there |
| power | power/ | exact: every power stage of the 63 trial attempts that reach it (poles, harness, beacons, beacon and heat lattices, heat) and 2104 more calls of every public function (other poles, rings, heat ports and seeds, lanes, beacon needs, roboports, test copies, overflow valves, seed requests, Pyanodon farm modules, the large pole search, the Kotlin tests' cases) (tests/power_parity.rs, tests/power_unit.rs). Since 2026-12-06 259 placeHeatPipes calls and 4 heat stages lay other pipes (equally cheap tiles leave the search in push order) and are blessed: the same verdict in all 319 heat pipe calls, and on the 19 layouts heat reaches everywhere the same pipe count but one (20 against 22) |
| search | search/Trial.kt, Search.kt | exact: 74 trials of 40 jobs stage by stage, end to end (tests/trial_parity.rs), and 7 whole searches on one thread (tests/search_parity.rs); since 2026-12-06 32 of the trials and 4 of the searches part from Kotlin's at a tie (anneal 16, route 14, heat 2) and are blessed; with the job's templates on, a one-box search starts from the smallest template that fits and searches smaller boxes (fo-run phases/search.rs, tests/templates_run.rs) |
| blocks (stitch on command) | blocks/ | exact: turned layouts, compaction, global routing, floorplanner (optimise, pack, critical, soft shapes) on 430 calls (tests/blocks_parity.rs; 26 global routes blessed since 2026-12-06: the same overflow, rounds but one and path lengths, two paths shorter); split: the partition of 11 jobs, and every function after it (sizes, links, local sinks, robot links, shared outputs, block plans, sliver moves, estimates) on Kotlin's split (tests/split_parity.rs); stitching exact on 9 small factories of blocks (two-block, test copies, shared lanes, robot links, edges with fluids, pipe trees, global routing, shared outputs): every stitch of every floorplan try (start, widen, tighten, squeeze, reshuffle) entity by entity, every line said, the finished factories and two whole assembleFactory runs (tests/stitch_parity.rs; t3 and plastic blessed since 2026-12-06, a corridor routed another way); the resume format reads and writes back every saved run's files unchanged (tests/resume_parity.rs, local). The block engine (blocks/engine.rs, without preview stitches; commands answered; tests/engine_run.rs). Merging exact: neighbouring pairs, 45 merges (blocks, links, geometry, the merged block's plan and machines) and floorplans without a block, on the 11 split jobs (tests/split_parity.rs). Machine column templates (blocks/templates.rs, Templates.kt): exact on 194 layouts calls (221 layouts: every style, one-sided and double columns, beacons, fluids, pass-throughs, lane pairs, all but four refusal notes, and the blocks of 36 factory jobs, Pyanodon and Krastorio among them), 142 columnRecipes, 3317 columnCapacity and 16158 columnMachine calls (tests/template_parity.rs, TemplateDump.java); every layout returned is checked as a template (validates with its block's plan, power included, has every port, holds every machine, fits the size it claims: tests/common/templates.rs) and every recipe map for sense; the Kotlin tests and the refusals by behaviour (tests/templates.rs, 21 tests). In the phases: the split keeps column recipes in blocks of their own, the blocks phase offers each block's templates to the engine (tests/templates_run.rs: red science's column is its block's best and stitched) |
| phases, events, queue, CLI | Main.kt, blocks/Engine.kt, Factory.kt runFactory | crates/fo-run: run folder, manifests with input hashes and stale phases, events.jsonl, commands.jsonl with answers; phases plan, split, blocks, reshape (blocks.repack), stitch (on command), merge (blocks.merge), search, emit, run end to end on a one-box job and a two-block factory (reshape to the shapes a wide factory asks for, then stitched with them; the two blocks merged into one, 289 tiles against the stitched 323, emitted from merge/). crates/fo: the CLI (new, run, phase, status, cmd, log, serve, tuning, verify-kit, test-copy) and the job queue (child processes, core budget, phases of a run in order but a stitch beside its block search, hard time limits: stop now, then kill); `fo calibrate` (Calibrate.kt) |
| server + UI | ui/Server.kt, resources/ui | crates/fo/src/server.rs (axum: runs, phases, files, events over SSE from a byte offset, commands, queue, jobs, validation, icons when the game's graphics are there) and ui/ (runs and phases with start/stop, live status with the block engine's controls, commands with their answers, the log, layouts with belts drawn as belts: tier rails, curves, undergrounds with hoods, splitters, and the planned items moving at belt speed on both lanes, through undergrounds). Tested headless: a factory run created, planned, split and searched from the page, steered (pause, resume, focus, skip, lanes, stop), stitch refused while blocks lacked layouts |
| diagnostic tools | src/test/kotlin DiagTest, RecheckTest, BlockCheckTest, SurplusDiagTest, SweepTest, JobFuzzTest, TemplateDiagTest | crates/fo/src/tools.rs: `fo diag` (single trials of a job, a run's plan, a saved plan or one block of a factory run; why routing fails; each trial's layout in the run's diag/ for the UI instead of a PNG), `fo recheck` (saved block layouts validated again, also as the factory sees them, with cracking control), `fo sweep`, `fo fuzz` (random jobs; the same seed makes the same jobs, though not Kotlin's). `fo templates` (TemplateDiagTest: each block's templates or the notes on why it got none, ports a template leaves out; `--caps`: the recipes the split keeps apart and their caps). LpFileTest: plan-sim's lp-solve |
| plan-sim | tools/plan-sim (sim.py, sim2.py, margin.py + margin.sh, structure.py, balance.py, waits.py), src/test/kotlin/LpFileTest.kt | crates/plan-sim: `plan-sim sim`, `sim2`, `margin` (margin.sh's whole loop), `lp-solve`, `structure`, `balance`, `waits`, with the scripts' arguments. Tested by behaviour, not against Python goldens (the user's call): hand-made plans built to starve or block a machine, which both simulators flag; every item accounted for (a ledger per item: start + in + made = used + out + end), no pool below empty or over full, under every option on them and on a repository plan; lp-solve on LPs with known answers (optimal, infeasible, unbounded, bounds, repeated terms); margin, structure, balance and waits on repository plans and a check run (tests/golden/plan_sim/py1_c1) and on hand-made cases with known answers; the binary's commands (tests/{sims,lp_solve,readings,cli}.rs, 2 s in release). Spot checks against the scripts (PYTHONHASHSEED=0): the same output on 33 runs (sim and sim2 with 26 option sets on 3 plans, structure on 3 plans, balance on 1 and waits on 3 check runs) but for the bugs fixed (below); margin against GLOP through Python's OR-Tools on 3 plans (4 runs): the same lines and caps but one vertex (Known differences) |
| game check launcher, levels, analysis scripts | tools/factorio-verify/verify.py, tools/factory-flow/tag.py, tools/py-campaign/launch.py (levels); the scripts run by hand: tools/factorio-verify/{shortfall,why,stall,pipes,starve,chains,nets,live,blocks,bench}.py, probes/ (lua.py, peek2.py, chainlive.py, item.py, sum.py, sa.py, samp.sh, stop.sh, clean.py), tools/factory-flow/pack.py | crates/fo-check: options (verify.py's 126, its defaults), levels L5..L0 as presets, mod selection and the game's folders, the params table, RCON, the server's run with checkpoints, --resume and a stop flag, the report, the verdict as text and data, tagging and --built merging; the `fo-check` binary (check, --level, --dump-params, judge, tag). Tested without the game: verdicts, tagging and merging on hand-made inputs, every level from a real run (tests/golden/check/runs/t3), the launcher against a fake game (its command lines, folders, the RCON exchange, checkpoint and resume, failures), mods from a hand-made user folder; regression against the Python tools: 278 params tables, 48 tag runs, 49 verdicts (most need solves/, local). Python bugs fixed (below). The scripts run by hand are `fo-check` subcommands (shortfall, why, stall, pipes, starve, chains, nets; running, live, probe, peek, sum, samples, stop, clean; blocks, bench, pack: fo-check's analysis/, live.rs, probes.rs, blocks.rs, bench.rs, pack.rs), compared with the scripts on the reports of solves/ and on checks run with --dump (t3, van_chem, logi_x3, py3_L5), on a running check, and in the game once each; tested on hand-made and committed reports (tests/{analysis,probes,live,blocks,bench}.rs); 14 Python bugs fixed (below). Not ported: overflow_last.py (the optimizer does it), probes/mod.py (its query is missing), go.sh. The levels' blueprints (the factory and the test copy with the parts the check builds at L1c, L1, L1s, L2, L2s) are written by the emit phase (emit/levels/, see "Level blueprints"), so `--built` merging is no longer needed for them |
| flow model from layout, sim phase | tools/flow-sim | crates/flow-sim (the simulator, moved; `run::run_model` with a progress callback and a stop flag) and its `model` module: the simulator's input built from a layout, a blueprint or a run folder without the game (`model_from_layout`, `model_from_blueprint`, `model_from_run`; `flow-sim model`), game values from the data and a probe of the game's prototypes (resources/protos_*.json.gz, mods/flow-sim-probe). On 4 runs (base, base with beacons, two Pyanodon up to 2295 entities) the built model equals the game's export field by field and the simulator's report is the same (tests/model.rs, fixtures small, gzip); the 13 distinct layouts of a local solves/ folder (Pyanodon, 288 to 58 264 entities) build in under 2 s, pass the plausibility checks and run, and on the two level-0 runs the game checked the model's entities, sources, sinks and primes equal the game's export and the simulator passes them as the game did, within a few packs an hour of the game's count; a good factory passes, the same factory with its inserters into one recipe removed fails. The flow-control parts of the built levels are built as the check builds them (`model::control`, `voids.rs`): L1c's flow combinators, L1 and L1s's relief, pull and self-exit deciders, relief exits and reserve gates, real voids and helper poles; on t3 at L1c and L1, Py automation at L1c and L1 and Py science 1 at L1 (up to 2540 entities) the model equals the game's export with the game's unit numbers and the report is the same, and the reserve gates equal the game's export 1,481 ticks into a run. Not built: belt_hold (no level asks for it), params.flow's script rules and params.bots's robots (the simulator does not run them from params, and the designs have no robots), warned about. The sim phase (fo-run phases/sim.rs): the emitted test copy under a help level's params (fo_check::build_params, `--level`, `--check-flags`; L0 when none), built and run through the level's warm-up and measured window, live status (game hour, speed, packs by hour), stop; sim/report.json, sim/verdict.json, sim/model.json.gz. The check phase (phases/check.rs): fo_check::check with its lines as the phase's log, stop saves a checkpoint, started again it goes on from it unless fresh; check/verdict.json beside the game's report. The page shows both verdicts (a bar per port against its plan, packs by hour, recipes short). Test: crates/fo-run/tests/sim_check_run.rs on a run of tests/jobs/t3.json (red and green science, 0.5/s each, planned, searched and emitted): the flow model passes it at L0 (both packs 100% of plan over 10 minutes' warm-up and an hour measured, 0.3 s) and at L1c (a flow combinator per machine, its program run without an error, both packs 100%, 1.4 s), a stop ends a 1000-hour run early with a report of the part that ran, an unknown level fails with the levels named, and the game passes it at L0 (100% and 101%, 14 s). Level blueprints (`model::parts`, emit/levels/): the parts the model builds, as blueprint entities; on the six built-level fixtures (t3 at L1c and L1, Py automation at L1c and L1, Py science 1 at L1 and L1c, up to 2538 entities, 541 wires and 65 cells; Py science 1 at L1c also a calibration fixture now) the test copy's blueprint equals the game's blueprint of its built copy entity for entity (name, place, direction, circuit settings, wires) and merge_built's parts, and each cell carries the program the check gives it (tests/level_blueprints.rs); built again by the game, the L1 and L1c blueprints come out the same and the flow-combinator mod sets up every cell from its tag; the page offers each level's blueprints to copy |
| flow-sim scripts | tools/flow-sim/{compare,replay,verdicts,series,mseries,supply,sweep,export_live,dump_protos}.py, the fixers (fix_probs, add_fuel_cats, add_util, add_share_hands, fix_crafts_mean), tools/flow-combinator/test/sandbox.py | `flow-sim` subcommands (crates/flow-sim tools/): compare, replay, verdicts, series, mseries, supply, sweep, upgrade, with the scripts' options; old exports upgraded as they are read (`flow_sim::upgrade`: chances, fuel categories, util, when missing); `fo-check export-live`, `dump-protos`, `sandbox` (live.rs, protos.rs, sandbox.rs). Compared with the scripts on the exports and reports of a local solves/ (the same output but for ties in series' order) and in the game (the committed protos regenerated byte for byte, the same live export, sandbox's lines, a replay through that day's check); 8 Python bugs fixed (section "The flow-sim scripts"). Tested without the game or solves/ on gzipped fixtures holding each script's own lines (tests/tools.rs). Not ported: add_share_hands.py, fix_crafts_mean.py (they changed what the cells were told, not a field the exporter missed) |
| community blueprints, game data export | tools/blueprints/analyze.py, testcopy.py, benchmark.py, fetch.py; tools/factorio-exporter/export.py | crates/fo-blueprints, `fo bp` (analyze, testcopy, benchmark, fetch); fo-check export.rs, `fo export-data` (the mod stays Lua). Tested by behaviour on hand-made blueprints with known answers, fake site and clock for fetch, fake game for the export (55 tests). Against the Python tools: the same analysis on 20 of 22 repository blueprints and a live community one (the 2 others are Python bugs); test copies scored against the optimizer's own ports. A real export (Factorio 2.1.24) matches recipes.json in every value it has. Python bugs fixed (below) |
| campaign pages, scripts | tools/py-campaign/builds_page.py, progress.py; go.sh, solve.sh, solve_queue.sh, resume.sh, watch.sh, launch.py | crates/fo/src/results.rs: `fo results` (the progress table as markdown, `--write` between a file's markers; `--json`) and the page's Results tab (`/api/results`): each science by help level, the best game verdict and below it the flow model's, opened to its layouts with their own verdicts, a run link and the blueprint string to copy. Verdicts come from each run's sim and check phases, kept per level (fo-run verdicts: `<phase>/levels/<L>.json`, `<phase>/history.jsonl`), and from the old campaign folders (solves/: cmd.txt, level.txt, verify.out) with `--legacy`; the sciences, names and notes from docs/campaign.json. The scripts are the queue and phases now: solve.sh, solve_queue.sh and resume.sh are queued runs (the queue of `fo serve`, phases resumed from the run folder), go.sh a check phase on a copied layout, watch.sh the page's live view, launch.py's levels the check phase's `--level`. Tested: the old folders' table is progress.py's, cell for cell, but for ties (two checks equally good: progress.py kept the first, the results the latest) |
| remove Kotlin + Python | src/ (main, test), build.gradle.kts, settings.gradle.kts, gradle.properties, gradle/, gradlew, gradlew.bat, optimize, optimize.bat; tools/ (the Python tools and the shell scripts beside them); tests/golden/src/*Dump.java, tests/golden/make.sh, tests/golden/check/dump.py | done (2026-12-06): the Kotlin version, its Gradle build and the Python tools removed (all in the history up to commit a1f46bc). What the Rust side uses moved: the game mods to mods/ (factorio-optimizer-verify with probes/ and live/, factorio-optimizer-exporter, flow-combinator, factory-flow, flow-sim-probe), src/main/resources/*.json to data/ beside pyanodon.json and krastorio2.json (compiled in by fo-core's loader; `fo calibrate --write` defaults to data/tuning.json), the test jobs and placements to tests/jobs and tests/placements, the flow-sim bench (bench.sh's Python now awk) and CHECK_SCRIPTS.md into crates/flow-sim. The goldens stay as regression data, renamed and the paths in them rewritten (gzip -9 -n); java_random.txt kept (removed with `JavaRandom` on 2026-12-06). Not kept: the Kotlin version's own page (src/main/resources/ui; the page is ui/), tools/py-campaign/builds_page.html (`fo results` and the Results tab), tools/flow-sim/recipe_probs.tsv (fix_probs.py's cross-check; the upgrade takes chances from the game data), and the scripts already listed as not ported. `flow-sim replay` keeps that day's verify.py from today's data/recipes.json; runs from 2026-12-06 on have no verify.py to replay with. readme.md and the docs a reader runs commands from name `cargo build --release`, `fo`, `fo-check`, `flow-sim`; the dated logs are left as written |

## Known differences from the Kotlin version

- JSON reader errors (unknown key, wrong type, missing field) have serde's wording, with the place in the file
  ("at route.pmult: unknown field ..."); the checks after reading (validate) have the Kotlin messages word for word.
- kotlinx read a number in quotes ("1") as a number; serde does not. No job in the repository does this.
- Fluids split by temperature are added to the fluid map in name order (Kotlin: hash order). Lookups are unaffected.
- Maps and sets the Kotlin version iterated in Java's hash order, and its priority queues' ties, go in a fixed order
  of their own (Conventions, Collections); its two `java.util.Random` uses are `SplittableRandom`. Where several
  choices were equally good (which tile, net or max flow comes first; the endgame's and the nudges' shuffles) a run
  can take another one than Kotlin's; success rate and scores are the same within noise (log, 2026-12-06).
- The verification kit is data (resources/verify_kit.json, written from the Kotlin cases) instead of code.
- Blueprints: zlib output may differ byte for byte (another deflate implementation); the decoded JSON is the same.
- Planner: HiGHS for the linear programs instead of OR-Tools' GLOP, and SCIP 10 (through russcip, prebuilt) for the
  fixed-charge integer program instead of SCIP 9 through OR-Tools (until 2026-12-06 HiGHS solved that one as well, ten
  times slower on Py's programs). Every base, Space Age and Krastorio plan in the repository comes out
  the same; where a program has several optimal solutions (Pyanodon) the two may pick different ones, and the
  fixed-charge integer program stops at a node limit, so its incumbent can differ. Plans are then compared by
  whole-machine cost and balance. The fallback after a failed simplex is HiGHS's interior point method (Kotlin: GLOP's
  dual simplex); messages name the status as OR-Tools did (OPTIMAL, INFEASIBLE, ABNORMAL...).
- Quality production keeps the data's recipe and item order, variants after (Kotlin: Java hash order). Only the order
  of the planner's columns depends on it. Raw by-product items are added in name order (Kotlin: hash order).
- Modules and beacons a job names are checked before planning (Kotlin: on first use, with the same messages).
- Validator: with rates checked, an inserter from a machine the validator knows nothing about (no spec, recipe not in
  the data) into another machine made the Kotlin version fail (`machineOutput(it)!!`); the Rust version leaves that
  pair out of direct insertion. Validator goldens of whole blueprints are taken without rate checks for this reason.

- Router endgame: the Kotlin version gave it a wall-clock budget (a multiple of the negotiation's time), so its rounds
  differed from run to run. The Rust version counts work instead (deterministic); the goldens were taken with
  `TrialTrace.untimed` (no budget, the endgame's rounds alone bound it).

- Split: the rebalance LP (HiGHS) can end on another vertex than GLOP with the same imbalance, so splits are compared
  by objective there and the partition and everything after it is fed Kotlin's numbers. The Kotlin `Set<Dir>`s of a
  split (touches, sides) iterate in insertion order here; the split goldens were taken with `-XX:hashCode=2`, which
  makes the JVM's identity hashes (and so the `HashSet<Dir>` order) the same.
- Assembling a factory of blocks (blocks/assemble.rs): floorplan tries run on worker threads as in Kotlin, but their
  results are kept by try number, so with `stop_after` the lowest try that found one wins (Kotlin: the first to finish).
  A stop request is seen between routings, not inside one. Reshuffling a batch leaves reserved areas alone (Kotlin
  took them for blocks and failed on their missing layouts). The unused first `optimise(null)` of a new stitching is
  not run. A failed stitch is handed to a callback (the UI shows it) instead of drawn to a PNG.

- Planner: the fixed-charge program's recipes with y below 0.5 are dropped (HiGHS leaves y at about 1e-10 within its
  integrality tolerance, and the big-M bound then lets x carry crafts nobody paid a machine for). Base, Space Age and
  Krastorio plans are unchanged; Pyanodon plans get better (chem_margin: 424 machines instead of Kotlin's 487).
- The stitch phase runs only on command (the Kotlin version stitched previews by itself while blocks were searched).
- Reshape and merge are phases of their own. Reshape runs after the block search and before the stitch (Kotlin: after
  the first factory), from the blocks' layouts alone (the floorplan of real areas does not need a factory); the stitch
  then picks among every shape a block has. Merge runs after a stitch, from its best factory; it keeps its merges in
  merge/state.json and merge/blocks/ and continues from them when started again. Its time for the final compaction
  is at most a third of the phase's (Kotlin: compact_s or 300 s, plus 60, whatever the budget), so a short merge phase
  still merges. Emit takes the smaller valid factory of stitch/result and merge/result.
- Loop gates (route/loop_gates.rs): belt chains are joined as the validator joins them (`validate::belt_accepts`): a
  belt running into a splitter's side or an underground exit's back feeds neither. The Kotlin version joined those
  too, so a supply belt ending beside the splitter at the end of a machine's own return loop made one chain of both;
  the loop was not seen, its machine's other supply was not gated, and the validator failed the layout (DEADLOCK).
  Found by `fo fuzz` (a Space Age cryogenic science job: oxide asteroid crushing gives chunks back); the Kotlin
  version fails that trial the same way.
- Stitching: a corridor link (one routed from the factory's edge to a block, or from a block to the edge) whose port
  ends up facing out of the factory on a side the job allows leaves or enters there. The Kotlin version took it as a
  direct port but still counted it as a corridor link without an end, and failed the stitch ("a block port is
  missing"): every floorplan of a merged block on the edge failed so, and any floorplan putting such a block on the
  edge. No golden has such a stitch.
- plan-sim (from the Python tools): margin's programs are solved with HiGHS (LpFileTest: GLOP). The caps came out as
  GLOP's (to 1e-6) on the py-science-pack-1 (with and without keep=1) and automation plans; on chemical-science-pack_m2
  (487 recipes) the second stage's objective is the same (73.20059901198687 against 73.20059901198684) at another
  vertex: 2 recipes differ (GLOP leaves one off, HiGHS runs it at 0.10 of its plan), 441 machines against 440.
  margin.sh's loop is one command; it stops with an error when the first stage does not end OPTIMAL (margin.py's
  collect asserted that). The programs and solutions are still written beside the caps, the solutions in
  LpFileTest's format.
- plan-sim: sets the scripts walked in Python's hash order (what a machine lacks or holds in waits, the seeds and a
  machine's waits in sim's trace, the recipe graph in structure) are walked in sorted order, so a report is the same on
  every run (Python's string order changed from run to run). The random numbers (noise, order, outage) are still
  Python's MT19937 seeded as the scripts seeded it, so a seed gives the numbers it gave there.
- plan-sim: an unknown option, or an argument without `=`, is an error naming it (the scripts took any key and ignored
  it). A product or ingredient planned at rate 0 never limits a machine (the scripts stopped with
  ZeroDivisionError). dt must be above 0 and at most an hour. Planner goldens (`{"plan": ...}`) and gzipped files are
  read as plans.

## The game check (crates/fo-check): differences from the Python tools, bugs fixed

The user dropped exact parity for the Python tools (2026-12-05 ~21:45 UTC): fo-check is tested for behaviour, and the
goldens taken from verify.py and tag.py (tests/golden/check, dump.py) stay as regression checks with the fixes below
allowed for.

Differences on purpose:

- Maps verify.py and tag.py filled from sets (loop_first, loop_budget, purpose, reserve_lf, disposal's lists) are in
  name order (Python: string hash order, another each run).
- The user's mods folder is listed sorted (Python: in the order the system gives), so of two copies of a mod with the
  same version the first by file name wins.
- A job's data file that is not on disk is taken from the data built into the optimizer (for mods_for and tagging).
- The caller can stop a check (a flag): with a checkpoint folder the game is saved there first, so --resume goes on.
- What verify.py printed goes to a callback line by line; the verdict is data too (ports, totals, machine groups, idle
  machines, stuck inserters by kind).
- Kept as verify.py has it: an option given as 0 counts as off (the check's Lua reads 0 as true, so 0 was never sent).

Python bugs fixed:

1. A base game job (no data file) was tagged without game data: verify.py and tag.py looked for `data/recipes.json`,
   which is not there, so the makers of the targets never got `target` in their flow tags (--flow-mod, --circuit, tag).
   The built-in recipes.json is used now.
2. tag.py `--built` sampled every 29th entity of the built copy, port loaders, infinity chests and the check's own
   parts among them, which the blueprint does not have: in a small factory two of five samples could be such and a
   built copy that matched was refused ("the built copy does not match this blueprint", rs_rg). Only entities both
   should have are sampled now.
3. `--export-only` returned before `--export-built` copied the built copy out.
4. The verdict failed on a port whose `edge` is null.
5. `--meter-start` failed (max of an empty sequence) on a plan where no machine had users to start with.
6. `--with-built` merged the built copy before refusing `--relief-exits`/`--real-voids`; it refuses first now.

### The scripts run by hand (2026-12-06): `fo-check` subcommands

The analysis scripts beside verify.py, the probes and pack.py are subcommands of `fo-check` (`fo-check --help` lists
them with their options). A finished check's `<out>` is verify.py's out folder, a Rust run folder or its check/, or the
report file (gzipped files too); the plan is the one the factory was built from (split/plan_rebalanced.json,
plan_rebalanced.json, else plan.json) and the game data the job's data file found as the check finds it
(`inputs::data_text`, the built-in files), or `--recipes FILE`. A running check (`<check>`) is found by its out folder,
that folder's name (or the run's whose check/ it is) or `port:password`: the launcher now records itself in its work
folder (`<temp>/factorio-verify-<letters>/check.json`: launcher and game process ids, out folder, RCON port and
password, owner-only) and stops at the next checkpoint when a `stop` file appears there.

| Script | Subcommand | Module |
|---|---|---|
| shortfall.py, why.py, stall.py, pipes.py, starve.py, chains.py, nets.py | `shortfall`, `why`, `stall`, `pipes`, `starve`, `chains`, `nets` (the scripts' options) | analysis/ |
| live.py | `live <check> <query.lua> [--mod M] [--set NAME=LUA]` | live.rs |
| probes/lua.py | `probe <check> <probe.lua>` (live in the check's own mod) | live.rs |
| probes/samp.sh (and samp_bash.sh) | `live`/`probe` with `--every S [--rounds N] --append FILE` | live.rs |
| probes/stop.sh, probes/clean.py | `stop <check>... [--kill] [--wait 120]`, `clean [--min-age 600]` | live.rs |
| probes/peek2.py, chainlive.py, item.py | `peek <check> [--chain RECIPE \| --item ITEM] [--state FILE] [--save FILE]` | probes.rs (peek.lua is peek2.py's query) |
| probes/sum.py | `sum <check or out> [window] [--state FILE] [--save FILE] [--target ITEM]` | probes.rs |
| probes/sa.py | `samples <samples.jsonl>... [--items a,b] [--packs a@,b@]` | probes.rs |
| blocks.py | `blocks <run> [blocks.py's options]` (fo_check::check per block, both layouts) | blocks.rs |
| bench.py | `bench <job>... [bench.py's options] [--fo PATH]` (`fo run ... --until emit`, then fo_check::check) | bench.rs |
| tools/factory-flow/pack.py | `pack [--build DIR]` | pack.rs |

Not ported: overflow_last.py (an experiment on a built test copy, gating overflow exits on the robot network's stock:
the optimizer does that itself now, OverflowLast.kt ported as fo_core::route::overflow_last, on with the job's
`blocks.overflow_after_stacks`, and the check has `--overflow-last`); probes/mod.py (its query, probes/mod.lua, is not
in the repository); probes/go.sh (a shell shortcut that copies a run folder and starts verify.py in the background:
`fo-check <copy> &` does it); the probes' Lua queries stay Lua (`fo-check probe` runs any of them).

Compared with the scripts (Python 3.13, PYTHONHASHSEED=0; reports of solves/ not in the repository, so these are
local):

- shortfall, why, stall, pipes: the 49 reports of solves/ (each with its built plan, Pyanodon's data), the biggest
  py3_L5 (628 machines): 196 of 196 the same (shortfall finds something on 43, why on 43, stall on 9). why on more
  recipes (py2_g12b 4, py2_g13b 3, logi_c1 1): the same. On the run folders as they are, shortfall differs only in
  "planned" where plan.json is not the built plan (py2_g12b 4 lines, py2_g13b 8, logi_c1 12: bug 1 below).
- starve, chains, nets, pipes (they need a report written with --dump; none in solves/ has one): checks run for this
  (fo-check --dump): t3 and van_chem (committed: tests/golden/check/analysis, 130 cases, every tool on every item and
  recipe: the same, starve's lines within a machine in another order, Python's set order), logi_x3 (Py logistic
  science, 418 machines; 104 cases: starve with each option, pipes, and chains (with and without --all), nets and
  starve --item on 25 items: 81 the same, 7 the same lines in another order, 16 differ, each by bugs 6 to 8 below:
  the scripts with only those bugs fixed print what fo-check prints) and py3_L5 (Py science 3, 628 machines, the
  biggest; 68 cases on 16 items: 49 the same, 5 the same lines in another order, 14 differ, again each by bugs 6 to 8
  only).
- live, probe, peek, sum, samples on a running check (logi_x3): `running` lists it; lua.py and `probe` (by name and
  by folder) the same reply, but for a query with a comment at the end of a line (bug 10); live.py (given the server:
  it finds only checks verify.py runs) and `live` (by name and by port:password, with --mod and --set) the same;
  peek2.py and `peek` on one saved state (57 lines), chainlive.py and `peek --chain` (4 recipes), item.py and
  `peek --item` (6 items), sa.py and `samples` (3 samples taken with `probe --every 20 --rounds 3 --append`), sum.py
  and `sum --state` on one tl.lua reply: the same. sum on the 49 finished reports of solves/ with windows of 4, 1 and
  12 hours: 138 of 147 the same, the 9 others the 3 reports without a timeline, where sum.py stops (bug 11).
- pack: pack.py's zip and `fo-check pack`'s hold the same 5 entries (names, order, contents, deflate, modes, dates).
- blocks --report-only: blocks.py on the test's hand-made blocks prints the same but for bug 14, and the same on the
  two block reports of the game run below.
- In the game (Factorio 2.1.24, headless): `bench` on a two-block red science job (a factory of blocks, solved by
  `fo` to emit in 30 s, stitched 10x15, checked: 1.5 packs/s, PASS, 39 s in all); bench.py's metrics on the same
  emit/ give the same counts (7 machines, 38 belts, 2 undergrounds, 15 inserters) and game rates, its box 12x14
  against the layout's 10x15 (the centres' span: the overflow valves outside the box widen it, the half machine at
  each end shortens it). `blocks` on that run (both blocks, 20 s; blocks_check.txt as blocks.py writes it), and with
  `--timeout 8` (the block's check saves a checkpoint and stops; no game left running). `stop` on a running t3
  check (a checkpoint, then the check ended in 2 s), the check resumed from it, `stop --kill` (launcher and game
  ended, the work folder cleaned at once), `clean`.

Tests (no game, no solves/): tests/analysis.rs (the 130 golden cases, both layouts, a test per bug), tests/probes.rs
(21 cases of the probe scripts on hand-made replies, tests/golden/check/probes.json.gz from dump.py, which runs them
with the reply given; the crashes), tests/live.rs (the check's record found by folder, name and port; a query against
a stand-in RCON server; stop; clean), tests/blocks.rs, tests/bench.rs (a stand-in `fo`), pack.rs's own.

Python bugs fixed in these (each with a test where one could be made):

1. shortfall.py and chains.py took each machine's plan as plan.json's crafts over plan.json's machine count, not the
   plan the factory was built from: in a factory of blocks the counts differ (chemical science: 487 planned, 539
   built), so "planned" was off by their ratio.
2. shortfall.py, stall.py and why.py counted a fluid at a temperature the recipe does not take as held; stall.py and
   why.py read only a minimum or maximum temperature, not an exact one.
3. stall.py, why.py, starve.py and chains.py looked a recipe up by its full name: a machine of `name@quality` (or
   `name#tag`) vanished from their counts.
4. why.py stopped with a TypeError on a recipe the data does not have, and printed nothing for one no machine runs:
   both are said now.
5. The scripts had fixed data defaults (data/pyanodon.json or recipes.json), so a base game report was read with
   Pyanodon's recipes or the other way round: the job's data now.
6. starve.py: its last list (producers standing full anywhere) left out those listed as taking the item instead of
   those listed as making it (a reused variable), so a full producer upstream came twice and a full machine that
   also takes the item never.
7. starve.py listed a producer handing the item over by two inserters twice and counted a feed belt two inserters
   take from twice.
8. chains.py counted every product in full whatever its chance and stopped with KeyError on a product given as a
   range (Pyanodon's ash 2-5); nets.py read a "probability" key Factorio 2.1's data does not have (3431 of
   Pyanodon's products have a chance below one). Both count the expected amount now.
9. peek2.py stopped with KeyError on a recipe its data file does not have, and gave up on a server's empty first
   reply (it is asked again now).
10. lua.py joined the query's lines with spaces after dropping whole comment lines: a comment at the end of a line
    silenced the rest of the query (an empty reply). The query is sent as written.
11. sum.py stopped on a report without a timeline (KeyError; a check under an hour), on a window of none and on two
    timeline entries at the same hour (ZeroDivisionError), and on a target whose recipe has another name than the
    item or is not in the plan (ZeroDivisionError): the window's lines are left out, the share is "n/a".
12. live.py --set: a NAME starting or ending with a character other than a letter, digit or underscore was replaced
    only next to a letter (the regex's `\b`); it is replaced wherever it stands.
13. clean.py ran on macOS only (it asserted the temporary folder's form) and took a folder as in use only when a
    command line named it in lowercase letters: the folder of a check fo-check runs (capitals in its name) would have
    been removed under it. A folder is in use while its record names a live launcher or game, or a command line names
    it, and one without a record younger than --min-age is left alone (a launcher copies the mods in before it
    records itself).
14. blocks.py never found a machine idle whose plan names its recipe with a tag (a fluid's temperature,
    `agar#150`): the report names it without.

Differences on purpose: starve's lines within a machine come in the order of the tiles (Python: its sets' order).
stop asks the check to stop (it saves a checkpoint first) and ends it only after --wait or with --kill (stop.sh killed
it). blocks stops a block's check over --timeout cleanly (blocks.py killed verify.py and left its game running). bench
replaces a run folder of the same name (`fo run` does not start in a folder that holds a run), takes the box from
emit/layout.json (bench.py spanned the entities' centres: half a machine short at each end, and widened by what
stands outside the box) and says why a check that could not run failed ("FAIL: ...").

## Python tool bugs fixed in the port (plan-sim)

- sim.py printed "target by hour, %% of plan" (a plain print, not a format): now "%".
- sim.py cut "target by hour" every 720 steps, an hour only at dt=5: now every hour at any dt.
- sim2.py's outage took its share of all machines but drew them from those planned to run, and failed ("Sample larger
  than population") when some were planned at zero and the share was high: now a share of those that run.
- waits.py stopped with KeyError when a root of the waits was a machine whose usual state was none of work, off, full,
  short (solves/py1_c1: `disabled_by_control_behavior`, the circuit-metered machines of `--circuit` checks): such a root
  is now "usually <state>", and `disabled_by_control_behavior` counts as off (switched off by the meter, as
  `disabled_by_script` is).
- waits.py summed the plan's crafts under each recipe's base name (without `@quality`, `#tag`) but looked them up
  under the report's full name: now both by base name.
- waits.py printed the machines followed twice ("6 machines, 6 of them in waits that end at 1 roots"): now "6
  machines; their waits end at 1 roots".
- balance.py divided by zero for a plan that makes or uses no item: now 0%.
- margin.py named the second program by replacing every ".json" in the path: now only the last.

## Blueprint tools and the data export (crates/fo-blueprints, `fo bp`, `fo export-data`): differences, bugs fixed

Ported: tools/blueprints/analyze.py (fo-blueprints analyze.rs, with input.rs, grid.rs, gamedata.rs, fmt.rs),
testcopy.py (testcopy.rs), benchmark.py (benchmark.rs) and fetch.py (fetch.rs), run as `fo bp analyze | testcopy |
benchmark | fetch` (crates/fo/src/bp.rs); tools/factorio-exporter/export.py as `fo export-data` (fo-check export.rs).
The exporter mod (control.lua, info.json) stays Lua. The Python files stay until the removal step.

The export driver is in fo-check, not fo-blueprints: it is the in-game check's launcher with another mod. It needs the
same mod folder of its own with the required dependencies (mods.rs, now `prepare_with` for any `InGameMod`), the same
headless server, save and RCON (launch.rs, its helpers now `pub(crate)`), and the same game folders (`GameEnv`).
Putting it in fo-blueprints would have meant a second copy of these, or fo-blueprints depending on fo-check for
nothing else. fo-blueprints stays a plain library with no game. Whoever needs both (`fo`) uses both.

Tested by behaviour on hand-made blueprints with known answers (fo-blueprints/tests: analyze 16, testcopy 12,
benchmark 4, fetch 9, input 5; crates/fo/tests/bp_cli.rs 5, the commands end to end; fo-check/tests/export.rs 3,
against a fake game and its RCON). The fetch tests use a fake site and clock: no network. The site's records and
search pages are hand-made fixtures shaped like the site's (fo-blueprints/tests/fixtures).

Compared with the Python tools on the 22 repository blueprints with a run folder (tests/golden/check/runs,
docs/examples, docs/status) and on community blueprints fetched live (7 records, below):

- analyze: the same metrics on 20 of them and on every community one. The two that differ are Python bugs 1 and 4:
  gleba_agricultural_carbon_fiber (jellynut-seed 6.0 → 0.12/s and yumako-seed 27 → 0.54/s, the seeds' 2 %
  probability) and metallurgic_science (inputs: lava 834.9 → 815.5/s and calcite 1.67 → 1.63/s; bottleneck "carbon"
  → "carbon, molten-copper-from-lava").
- testcopy: scored against the optimizer's own input ports (ports.json, the right answer for its blueprints). Solid
  input ports fed: 91 of 217 (Python 89). Feeds on a tile that is no port: 49 (Python 46). Entries skipped: 155
  (Python 231). There are 17 layouts whose furnaces, if any, have a recipe. Both feed every port of 14 of them, and
  of six_science_plates_13_blocks 22 of 28 each and of aquilo 1 of 4 each. Rust feeds 6 of gleba's 8 ports (Python
  5), skips none where Python skipped some (van_chem 1, van_t3 2, modules_only 1, metallurgic 1), and leaves out
  Python's one feed at a non-port on plates_13. The other 5 layouts are the large factories (ten_science_beacons,
  two_science_per_second, six_science_ore_*: 400-830 electric furnaces) and chemical_science. Their furnaces carry no
  recipe: the blueprints predate the optimizer's furnace tag, and one --furnace-recipe cannot name iron, copper,
  steel and bricks at once. So their plate lines look like inputs, to both. Where the two feed different lines
  there, it is the candidate rule (testcopy bug 5). On the live community blueprint both feed and sink the same.
- benchmark: docs/community_benchmark/designs.json (15 designs from 6 books, records fetched live into a scratch
  cache; no optimizer runs of these jobs here, so the solver columns are empty in both). The first and third tables
  are the same line for line. The second differs only by the header fix (benchmark bug 3). `--json` is the same but
  for the rounding, the favourites count on the row and the added `pattern_counts`.
- fetch: a live search ("green circuit", 2.0) and 7 downloads through this environment's proxy worked, at the 2 s
  pace. fetch.py `get` read the same records from the same cache (the file layout is shared).

Differences on purpose:

- `--json` numbers are not rounded (analyze.py rounded them to 2-4 places). `per_item_s` is null when no product
  is made (Python: an object of nulls).
- Wording: unknown recipes print as "no recipe (or one the data lacks): ..."; a lane feed's "how" names its lanes
  ("lanes L=copper-plate, R=iron-plate", Python: a dict repr); `fetch get` prints tags as a plain list.
- A benchmark row also keeps the design's favourites count (`--json`). The optimizer's layout is found in a run
  folder of `fo run` (emit/best_output_string.txt; the job from the run's job.json when designs.json names none) as
  well as in an old out folder (best_output_string.txt).
- The rate limit is kept across runs (below), and `fetch get` also takes the blueprint's page link
  (www.factorio.school/view/<key>). A bare key starting with '-' must follow `--`, as with argparse.
- The export runs the game headless over RCON, with names from the game's locale dump (export.rs header). export.py
  started the graphical game and translated through the player.

Python bugs fixed:

analyze.py:

1. Product probability: 2.1 data gives `independent_probability` (and `shared_probability`), which analyze.py
   ignored (it read only `probability`). So every chance product counted as certain: gleba's seeds at 50 times their
   rate.
2. Catalysts: productivity multiplied the whole product amount. The game gives it only on the part above
   `ignored_by_productivity` (Kovarex: 41 out, 40 of them not productive).
3. Productivity per recipe: the LP took the first machine's productivity for every machine of a recipe. Now machines
   are grouped by recipe and productivity.
4. The LP stopped at any optimal vertex. That could run recipes beyond need (inputs too high: metallurgic's lava) and
   mark a recipe as limiting that was only at full capacity by chance. So analyze.py left out every recipe that makes
   a product, even the real limit when its product is also used inside. Now a second stage, at the best λ, uses the
   machines as little as it can; the inputs are what the products need, and the bottleneck lists every recipe still
   at full capacity.
5. A belt pushing into a splitter's side joined the splitter's line. The game (and the validator's rule, which grid.rs
   uses) takes items into a splitter only from behind.
6. Furnaces: the optimizer records a furnace's recipe in its tags. analyze.py read only --furnace-recipe.
7. Reaches and kinds from tables keyed by name (belt tiers, underground reach, "long" in an inserter's name, "module"
   in an item's name): now from the game data when it lists the entity or item, so modded ones measure right. The
   tables remain for what the data lacks.
8. A mistyped file name was taken as a blueprint string and failed as "Incorrect padding". Now: "no such file, and not
   a blueprint string or JSON".
9. An empty book failed with an IndexError. Now: "no blueprint in it".

testcopy.py:

1. An unpaired underground exit got an entrance behind it. When the feed behind that failed, the entrance stayed in
   the copy, leading nowhere. Now it is taken out again.
2. Any belt pointing at a tile counted as feeding it, a belt meeting it head-on too. So such an entry got no feed. Now
   only a push the tile takes counts (an underground entrance and an input loader push into the ground or a chest).
3. A loader in the design was treated as a line start or end to serve, and got a loader of its own.
4. A feed from the side curved into a splitter or an underground belt. The game does not take side-loading there. Now
   side feeds go only into plain belts.
5. When a machine takes from several lines, which line got an outside item depended on the machines' order. Metallurgic
   (1,35): tungsten put on the carbon line. Now lines that carry nothing yet (neither from outside nor dropped inside)
   are preferred, then lines with nothing from outside. This removes most spurious skips (van_chem, van_t3, chemical,
   metallurgic, gleba).
6. Removing lamps and combinators dropped their 2.0 `wires` but left 1.1 `connections` pointing at entities that were
   gone.

benchmark.py:

1. A pick not in the book stopped with a bare StopIteration. Now the error names the design and the pick.
2. A check log's output items were read with `[a-z0-9-]+`, so "steam#500 1.5" came out as item "500". benchmark.rs
   parses the lines instead.
3. Without --verify, the second table's header had one cell more than its separator.

fetch.py:

1. The search cache's file name left out the page: page 2 came back as page 1's cached results.
2. The cache was written in place, and whatever came back was cached. A cut-off download or an HTML error page was
   later read as a blueprint. Now only JSON is cached, written whole (temporary file, then rename).
3. A key was used as a file name unchecked (`../x`). Now keys are letters, digits, '-' and '_'.
4. The 2 s pace was kept per process: two runs in a row, or side by side, could request at once. Now the time of the
   last request is in the cache (`.last_request`, under a file lock).
5. The User-Agent named a person's repository. It names the tool only now:
   `factorio-optimizer-blueprint-tools/<version> (layout metrics; 1 request per 2 s at most)`.

export.py, compared with the data in the repository: a base game + Space Age export from Factorio 2.1.24 here (8 s; 662
recipes, 342 items, 17 crafting machines, 4 belts, 6 inserters; mods base, elevated-rails, quality, recycler,
space-age) matches data/recipes.json in every value it has. That covers all 1063 translated names, which
the locale dump gives as the player's translation did. The only line that changes is the exporter's version (0.1.0 →
0.1.1). 335 lines are added, fields the committed control.lua already writes but recipes.json predates:

- `default_temperature`/`max_temperature` of 33 fluids;
- `category` of 12 module items;
- the boiler's and heat exchanger's `energy_source`, `drain` and `energy_consumption`;
- the recycler's `vector_to_place_result`;
- the uranium fuel cell's `burnt_result`;
- the top-level `resources`, `mod_data` and `fluid_box_assignment`.

`--no-space-age`: 217 recipes, 252 items, 10 machines.

## Kotlin bugs fixed (were kept for parity until the user dropped exact parity, 2026-12-05 21:40 UTC)

The user: if it works and the tests pass, exact parity with the Kotlin version is not needed, least of all where the
Kotlin version has bugs. The goldens stay as regression tests; a fix that changes one updates the test (the case is
checked for what it should do instead).

- Reading a blueprint, a machine's seed requests (inventory 2) were read as modules too; they are seeds now.
- Pole search on a whole factory (power.rs `place_poles_large`): bridges joined the first pole (in index order) of a
  component other than the largest to the pole nearest it, its rings starting one grid cell out, and stopped at the
  first pair no bridge could join. Now the nearest pair of poles in different components is bridged (from either
  end), and a pair that cannot be is set aside for the next nearest.
  Of PowerDump's 5 large searches, the 4 Kotlin left disconnected (filling every free tile with poles: 456, 303,
  377, 415) are connected now with 112, 127, 46 and 181 poles; the fifth is the same. tests/power_parity.rs judges
  these against Kotlin's result (connected and covered when Kotlin's was, poles at most 5% + 2 more) and against
  tests/golden/power_large.json.gz (this version's own output, FO_BLESS).
- Roboports (roboports.rs): the path search's `break` on reaching a chest's spot left only the current grid cell, so
  a goal in a later cell replaced it; the first goal found is taken now.
- Beacons (beacons.rs `place_beacons`): lattice spots were all checked free before any was added; each is checked as
  it is added now.
- Port ends (port_ends.rs `with_port_ends`): an output whose end is `chest` or `provider` got an inserter and a chest
  even when it was a fluid (old splits marked fluid by-products as local sinks: Py logi_L1, chem_L1,
  py-science-pack-4_s4 blocks; the fluid then backed up into its machines). A fluid's `chest` is now a `void` (the
  building that destroys it, as the current split asks for), or a note where nothing destroys it or there is no room;
  a fluid's `provider` gets a note. tests/route_helpers_parity.rs judges those 10 of 339 calls by that, the rest of
  each call against Kotlin's.

## Flow model from a layout (crates/flow-sim `model`)

- Built as the game builds it, not as a copy of the exporter: blueprint placement and unit numbers as the check's
  `setup_build` makes them, Factorio 2.1's fluid boxes (which box a recipe's fluid goes to, energy-source boxes first,
  capacities from the recipe's amounts and the boxes the recipe leaves unused), pipe connections on tile centres, belt
  lanes and links, burner fuel put in the fuel slots first, modules and beacons, and the check's sources, sinks,
  primes and warm start. Values the data files lack (fluid box positions and volumes, belt speeds, inserter vectors,
  beacon profiles, force bonuses) come from a probe of the game: `mods/flow-sim-probe` (a mod) and `fo-check
  dump-protos` (then tools/flow-sim/dump_protos.py) write `crates/flow-sim/resources/protos_{vanilla,py}.json.gz`
  (Factorio 2.1.24; run it again when the game or the mods change).
- The simulator's results depend on the order of the model's entities. The game's export lists them in its spatial
  index's order, which the model now reproduces (measured, game.rs `order_key`: 32-tile cells by column, then 2-tile
  cells by column, newest first in a cell); a search of the surface by the check (poles, belts at a spot) comes back
  in the same order, and Lua's `pairs` walks a table with integer keys 1 to 1024 first, in order, then the rest as
  they were set (game.rs `LuaMap`). With the entities in another order reports differ by luck (vanilla_red_green,
  3 h, seed 7: 3808/3599/3601 packs an hour against 3807/3600/3599).
- Not taken from the layout: `tick` and `t0` (the game tick the check starts at: `Options::tick`, default 60), unit
  numbers (`Options::first_unit`: the unit number the game gives the blueprint's first ghost, which the game picks:
  1, 11, 12, 20 and 23 in the calibration runs). Every entity the check places takes the next number, and so does
  each one it tries and takes back (a decider or cell that is not powered or out of reach, a sinkhole facing the
  wrong way), so from the game's first unit every number is the game's. Level-0 runs do not depend on them; a flow
  combinator runs its program in the tick slot its unit number gives it (unit mod the period), so a run at L1c gives
  the game's report only from the game's first unit, and another report (as good, but not the same) otherwise.
  Compared loosely against the export: pipe bounding boxes (in 2.x a pipe's box follows its connections; the loader
  reads the boxes of machines only), `active`, and statuses other than crafting machines' (the loader does not read
  them).
- Built from a layout as the check builds them (`model::control`, `model::voids`), each part where the game
  places it (ring searches around the machine in the check's order, power and circuit-wire reach as measured), in the
  check's order and walking its tables in the game's order:
  - params.circuit (L1c): the poles' red and green wires along their copper ones, a flow combinator beside each
    machine adopted as the flow-combinator mod adopts it (its two hidden output combinators at the cell's position,
    red then green), its wires to the machine, its inserters and the poles, the channel signals and each cell's
    program settings (plan, counts, reads, shares), the port belts' gates;
  - params.relief_built and pull_built (L1, L1s): demand deciders per ingredient, pull deciders per machine whose
    products others use, the port belts' enable conditions;
  - params.self_exit_built: the exit inserter of an item a machine gives back works while the machine holds two
    crafts' worth (the machine reads its contents onto a green wire);
  - params.relief_exits: a fast inserter out of the machine into a chest (the infinity chest it is placed as, then a
    steel chest in its place) and a decider per product; a machine with no room goes without, as in the game;
  - params.real_voids: a fluid output port ends in a pipe, Py's overflow valve and a gas vent or sinkhole where it
    finds room, the sinkhole turned until its fluid box joins the valve; the simulator voids what reaches it;
  - helper poles: where no pole reaches a port's belt, medium poles toward the nearest pole, 7 tiles a hop, each where
    `find_non_colliding_position` puts it (its search order measured: the centre, then rings of the precision's
    step, corners (-d,-d), (-d,+d), (+d,-d) first, the sides from low to high, (+d,+d) last), joining the poles in
    reach and powering their area from then on;
  - params.reserve_built's gates: the check sets them ten seconds into its run (after its export), from the layout
    alone without params.flow, so the model has them from the start (`Options::reserve_gates`, off for the
    calibration against the export at the build). Checked against the game's export 1,481 ticks into a run of Py
    automation with params.reserve_items (11 gates and their sensors).
- Not built: params.belt_hold (its sensors and deciders; no level asks for it), and the script rules of params.flow
  (levels 3 and 4) and the robots of params.bots: the simulator does not run them from params, and the factories
  have no robots. A model with params asking for them is built without them and `Built::warnings` says so (the sim
  phase logs each as "model: ...").
- Measured in the game for these parts (Factorio 2.1, tools/flow-sim probes): a decider's comparators read back as
  "≥", "≤" and "≠"; every condition reads back with compare_type "or"; an output's constant 1 is not read back; a
  rocket silo's control behaviour has none of read_working, read_recipe_finished, read_contents or
  include_in_crafting (setting one is an error); a belt whose wire connector the check asks for (with or_create) has
  a control behaviour from then on, reading in pulses, wired or not; Py's overflow valve's fluid box joins the
  segment on its two-way side.
- Found in the check (mods/factorio-optimizer-verify/control.lua, unchanged): at L1c a rocket silo's cell is placed
  and wired to the poles but gets no program (the cell code sets the machine's circuit_read_contents outside a pcall,
  which a silo's control behaviour lacks, and the error ends that machine's part; the silo then runs uncontrolled).
  The model does the same, so the simulator predicts the check; a fix belongs in the check (skip what a silo cannot
  read), and no layout at hand has a silo at L1c to test it on. A port belt the check's helper poles cannot reach
  stays unwired (one on Py automation, in the game as in the model).
- Found in the old exporter (mods/factorio-optimizer-verify/control.lua, unchanged): the export's recipes have no
  `category` in Factorio 2.1 (it reads `RecipePrototype.category`, replaced by `categories`; the loader does not use
  it, the built model leaves it out); `params.export_model` carries the local path the export was written to (left
  out of the fixtures). No bug of the exporter changed the model: on the four calibration runs it equals the built
  one.

### The flow-sim scripts (2026-12-06): `flow-sim` and `fo-check` subcommands

The scripts beside the simulator are subcommands of the `flow-sim` binary where they work on model documents and
reports, and of `fo-check` where they need the game (its launcher, RCON, and the record a running check leaves in its
work folder). `flow-sim --help` and `fo-check --help` list them. A run is named as before (`solves/<run>`, from the
repository root or with solves/ in the working directory) or by its folder, a Rust run folder too (its model: the
check's export, else sim/model.json.gz; its game report: check/verify_report.json).

| Script | Command | Module |
|---|---|---|
| compare.py | `flow-sim compare <run> [model.json] [--hours H] [--programs DIR] [--report FILE]` | flow-sim tools/compare.rs |
| replay.py | `flow-sim replay <run> [--hours H] [--no-sim]` | tools/replay.rs |
| verdicts.py | `flow-sim verdicts [run...] [--max-hours H]` | tools/verdicts.rs |
| series.py, mseries.py | `flow-sim series <run> [model.json] [--every S] [--samples FILE]`, `flow-sim mseries <run> <recall file> [--model FILE]` | tools/series.rs |
| supply.py | `flow-sim supply <model.json> [--min 0.2] [--item NAME]` | tools/supply.rs |
| sweep.py | `flow-sim sweep --models RUN:H[,...] [--seeds 1,2,3] [--jobs 2] [--variant SPEC ...] [--out FILE] [--native] [--progs DIR] [--limit-speed 12]` | tools/sweep.rs |
| fix_probs.py, add_fuel_cats.py, add_util.py | an upgrade of every model the binary reads (below); `flow-sim upgrade <model>... [-v] [-o OUT]` says what it fills in, or writes the upgraded model | upgrade.rs, tools/upgrade.rs |
| add_share_hands.py, fix_crafts_mean.py | not ported (below) | |
| export_live.py | `fo-check export-live <check> [out.json]` | fo-check live.rs |
| dump_protos.py | `fo-check dump-protos <job or data file> -o OUT [--timeout 900] [--by-recipe FILE]` | fo-check protos.rs |
| tools/flow-combinator/test/sandbox.py | `fo-check sandbox <lua file>` | fo-check sandbox.rs |

Every `flow-sim` command that reads a model (a plain run too) takes `--data FILE` (the game data of the upgrade) or
`--no-upgrade`. The simulator's run options are `run::Options::parse_args` (the binary's, sweep's variants pass their
flags through it), and the lines a run prints `Sim::summary`.

**Old exports.** The fixers rewrote exports in place; an export carries no version that tells them apart (all say
`version: 1`), so `flow_sim::upgrade` fills in each field the exporter of the time missed when it is missing, as the
model is read (the file stays as it is, the note goes to stderr):

- chances (fix_probs.py): an export with no `probability` on any product (made before the exporter read 2.0's
  `independent_probability`, 2026-12-03) gets each recipe's chances from the game data, matched by position (a recipe
  that gives one item twice keeps each one's chance); a recipe whose products differ from the data's is left and
  named;
- fuel categories (add_fuel_cats.py): an item with fuel and no `fuel_categories` (the exporter read 1.1's
  `fuel_category`) gets the data's; without them any fuel went into any burner;
- util (add_util.py): a flow cell without `params.util` gets it worked out from the model (planned crafts a second x
  energy / (speed x (1 + productivity))); only the opt-in busy_free rule reads it.

The game data is the one that knows every recipe of the model (the built-in recipes.json, then data/pyanodon.json,
then data/krastorio2.json), or `--data FILE`. They are needed: of the 63 exports in solves/ (52 at the build, 11
replayed), 56 lack something (fuel categories 53, util 49, chances 5: the others had fix_probs.py run on them), and
so do the 6 committed bench models (tools/flow-sim/bench/models: all three fields), whose runs (bench.sh) change
with it; the committed model fixtures (tests/fixtures/model) have everything. Not ported: add_share_hands.py and
fix_crafts_mean.py change what the flow cells were told, not a field the exporter missed: share_hands is a build
setting `flow-sim model` builds when params.circuit_set asks for it, and fix_crafts_mean.py set each cell's planned
crafts to its recipe's mean where tag.py had written the maximum, which is what the game ran with (the check's
tagging writes the mean since, and the built model takes it from the plan).

Compared with the scripts (Python 3, PYTHONHASHSEED=0; solves/ is not in the repository, so these are local; the
scripts ran in a stand-in root so they wrote nothing into solves/):

- supply: the 63 exports at --min 0.2 and 0.05 (126 runs, 8106 users listed): the same.
- upgrade against fix_probs.py, add_fuel_cats.py and add_util.py run in turn on copies of 8 exports (two replayed,
  five of solves/ of every kind above, a bench model): the same documents (`upgrade -o` writes the float max
  3.4028234663852894e+38 where Python wrote the integer, the same number read).
- compare: auto_x1, py1_x1, py1_c1 (the replayed model with that day's programs, 3 h), logi_x3 (1.5 h), py2_g13a
  and chem_g12w (1.2 h): the same; auto_t1 and auto_c2 (game reports without a timeline): compare.py stops with
  KeyError (bug 1).
- series: auto_t1 (431 lines) the same; logi_x2 and logi_x3 the same table rows, the recipes that part at the same
  sample in another order (by name; Python: its set's order) and so another few of those ties in the 40 listed.
  mseries on logi_t1's recorded start (42 lines): the same.
- verdicts: the 11 replayed runs with --max-hours 2 (22 lines) and the 5 small ones (auto_L0, auto_L1, mil_L0,
  mil_L1, py1_L1d) over their whole 24 hours (10 lines): the same.
- replay, the commit of a run's day (`--no-sim`, with an empty `replay_<commit>` in the scratch folder for every
  commit so neither made a checkout): the 156 runs of solves/ with a cmd.txt print the same (83 find their day's
  commit, 4 a later one that has their flags, 42 are refused for --flow or --flow-mod, 7 have no commit near). The
  11 replayed runs (10 commits, that day's files from `git archive`, their models there already): that day's
  verify.py patched byte for byte as the script patches it, control.lua too but for today's prob_of carried in
  (6 lines, bug 5), and the same programs named.
- sweep: auto_t1 and auto_x1 (0.2 h) with 2 seeds and 4 variants (the programs as they are, a flow.lua replacement,
  a --set, a model flag), and logi_x3 (0.5 h) and py1_x1 (1 h) with 2 seeds and 2 variants (the seeds give logi_x3
  other counts): the same lines and the same --out JSON.
- In the game (Factorio 2.1.24, headless, one game at a time):
  - dump-protos on the base game (jobs/rocket_silo.json, 6 s) and on Pyanodon (data/pyanodon.json, 3 minutes, with
    --by-recipe): the committed resources/protos_vanilla.json.gz and protos_py.json.gz, byte for byte once
    decompressed; dump_protos.py on the base game wrote the same bytes. (Both gzip at level 9; the files differ only
    in the gzip header, where Python's names the file and its time.)
  - sandbox on tools/flow-combinator/test/bulkdrop.lua: sandbox.py's 7 lines, within the game's own spread between
    runs of either tool (the first chunk lands at a tick that depends on the server's start: the fast inserter moves
    414 or 417 items, the bulk inserter onto a fast belt 676 or 677). A chunk with a comment at the end of a line:
    sandbox.py ran its first line only (bug 7), fo-check all of it.
  - export-live on a check fo-check ran on the t3 test layout (tests/golden/check/runs/t3 copied under solves/), its
    game paused: `fo-check export-live t3live` and export_live.py wrote the same file byte for byte (162 entities,
    tick 10518), and the simulator plays it on from that tick (both packs at 100% the next hour).
  - replay through the game: auto_L0 (Py automation, 2026-11-27, that day's commit d4d0755ce) without its model:
    with the script's patch that day's check builds the factory but writes no model (bug 5); with the fix it does (30
    s), and the model equals the one replay.py made on 2026-11-29 entity for entity (290 entities, no difference), the
    only differences being what the exporter has written since (`probability: 1` on 13 recipes' products, fuel
    categories on 2 items, 2 fluids' temperatures, the export's path).

Tests (no game, no solves/): crates/flow-sim/tests/tools.rs on gzipped fixtures (tests/fixtures/tools: supply on Py
automation L1c and t3 L1c at two minimums, compare's table on py1_x1, verdicts' recipe line and game verdict on
py1_x1, series on auto_t1, mseries on logi_t1's first 400 machines; each the script's own lines, made by running its
code on the inputs with the simulator's report given), the upgrade of an old export to what today's exporter writes
(Py science 1's chances, Py automation's util, fuel categories), run folders old and new, compare and sweep end to
end; unit tests in each module. fo-check: tests/live.rs (export-live against a stand-in RCON server), protos.rs's
(the split of by_recipe, the writer) and sandbox.rs's (chunks).

Python bugs fixed (each with a test where one could be made):

1. compare.py stopped with KeyError on a game report without a timeline (a check under an hour), and on an empty
   reply of the timeline probe when no check was running: compared as none, said.
2. verdicts.py stopped with KeyError on a model without warmup or measure (the check's defaults now) and with a
   TypeError when a machine without a recipe ("None") tied with a recipe in the sort.
3. series.py stopped with AttributeError on a sample whose crafts are the game's empty table (`[]`), and with
   IndexError when the model run gave no series; mseries.py on formatting a machine whose recipe the model lacks.
4. supply.py counted a product of chance 0 as certain (`probability or 1`).
5. replay.py could no longer replay a run from before 2026-12-03 03:35 UTC: today's exporter, patched into that
   day's control.lua, calls prob_of (a local at the top of today's file since products' chances are read), which that
   day's file lacks, so the export failed inside the hook's pcall and the replay said only "no model" (all 11 replayed
   runs are older). The patch carries today's prob_of in before the exporter where that day's file has none
   (test todays_exporter_patched_in). replay.py also left that day's game running when verify.py timed out, and
   printed the git commit's local time as UTC.
6. export_live.py found a check only by its launcher's command line naming `solves/<run> ` (not a Rust run folder's
   check, nor one the check phase runs), wrote its query to a fixed /tmp/flow_sim_export_probe.lua, and copied a stale
   flow-sim-live.json when the export did not happen (the reply still has a tick): the old file is removed first.
7. sandbox.py dropped comment lines and joined the rest with spaces, so a comment at the end of a line silenced the
   chunk after it; its usage named a --ticks it never read (gone).
8. add_util.py overwrote util where the export had it, and fix_probs.py and add_fuel_cats.py always took
   data/pyanodon.json (a base game export would have taken Pyanodon's chances): only what is missing is filled in,
   from the data that knows the model.

Differences on purpose: the runs go in the same process (no report files in solves/ or the scratch folder; compare
writes its report only with --report). Ties in series' parting recipes go by name. sweep refuses a variant name given
twice (the script's second copy failed) and counts a run that panics as "?". export-live writes to the check's out
folder (a Rust run's check/) and finds the check as fo-check finds one (its folder or name; not by port:password,
which does not tell where the game writes); dump-protos and sandbox run the game in fo-check's folders (the
sandbox's mod-list also names the recycler, off).

## Level blueprints (emit/levels/, crates/flow-sim `model::parts`)

- For each level whose help is real entities the emit phase writes `<level>.txt` (the player's factory,
  best_output_string.txt, with the level's parts) and `<level>_test.txt` (the test copy as the check leaves it after
  its build: the same plus the test's feeds), and `levels.json` (files, parts by name, entities given settings, wires,
  the test copy's entities taken away, what the check does by script that no blueprint holds, warnings; the levels
  without one and why). One line per level in the phase's log; the outcome names the levels written.
- Levels: L1c (flow combinators with their programs as tags, helper poles, the poles' red and green wires, the
  machines' read settings), L1 and L1s (pull, exit and relief deciders, self exits, reserve gates as the check sets
  them ten seconds in, relief exits, real voids, helper poles; L1s's are L1's), L2 and L2s (relief exits and real
  voids; the factory form also carries the machines' tags for the factory-flow mod). None for L0 (no parts), L3 and
  L3s (script rules; their parts are L2's), L4 and L5 (virtual robots, meters, feeding by script).
- Sinks in the factory form: the overflow exits (inserter, steel chest, decider) and the real voids at the output
  ports (Py's overflow valve with a sinkhole or gas vent). The feeds (loaders and infinity chests, infinity pipes, and
  pipes the test copy lays to reach them) are in the test copy only; wires from a part to a feed would be left out of
  the factory form and counted (none so far). Where the test copy put an output port's infinity pipe in place of the
  factory's own last entity there (Py's overflow valve, in the old runs) and the check built a real void, the void's
  pipe end takes that entity's place (levels.json `replaced`); a factory entity with neither the level's own nor a
  part nor a feed at its place means the factory is not the test copy's, and no factory form is written.
- How the parts become entities: the model's builder (check.rs) records which surface entity came from which
  blueprint entity and which are the check's power harness (an energy interface and a pole beside it per electric
  network, left out); the rest it placed are the parts, numbered after the blueprint's own in position order (x, then
  y) as the game lists them. Circuit settings are written in the game's own blueprint form (measured on the check's
  `--export-built` copies): `circuit_enabled`/`circuit_condition` (an item signal without its type), a machine's
  `read_contents`, `include_in_crafting` only when off, `read_working`, `read_recipe_finished`, an inserter's
  `circuit_set_filters` with `use_filters` and `circuit_read_hand_contents` (its `circuit_hand_read_mode` only when
  not 0), a belt's `circuit_read_hand_contents` and `circuit_contents_read_mode` (only when it is enabled, reads or
  is wired: the game leaves out a control behaviour with nothing set on an entity on no circuit network, even one the
  check asked for), deciders' `decider_conditions` with the game's defaults left out, flow combinators'
  `arithmetic_conditions`. A cell's program is its tag `flow_combinator`, read by the flow-combinator mod when the cell
  is built; it holds belt network ids (`net`, a belt's unit number in the test copy) that the program does not use.
- Not in any blueprint (listed per level in levels.json): the warm start, the loop starters and carriers, bootstrap,
  the check's relief by script where it built no exit, emptying the exit chests (a factory's steel chest fills and
  its exit then stops), the flow program itself (the mod), the factory-flow mod's rules and the map settings the
  check gives them, the cells' hidden outputs (not blueprintable: the mod makes them).
- Found while measuring: a helper pole the check places joins the poles in reach as the game connects a pole, the
  nearest first and none already wired to one it took (the model wired it to every pole in reach; the electric
  networks were the same, the blueprint's copper wires were not; fixed in `control.rs` helper_pole). merge_built
  (fo-check tag.rs, `--built`) leaves out the helper poles and the cells, and with them the settings of entities
  wired only through them (4 gate belts on Py automation at L1c); the game's own blueprint of a copy built by script
  has no cell programs (no setup event, so the mod writes no tags), and the check revives the blueprint with
  `raise_revive` only under params.raise_built, so a cell built by the check from a tagged blueprint gets its program
  only then (a player's build always raises the event).
- Found in the check (mods/factorio-optimizer-verify/control.lua, unchanged): a helper pole can stand on a pipe. Its
  spot comes from find_non_colliding_position, which finds a tile corner free, and create_entity then puts the pole on
  the tile's centre without asking (two on Py science 1 at L1c, on an `ht-pipes` and an `ht-pipes-to-ground`, in the
  game's copy as in the model). The level's blueprint holds both, as the game's own blueprint of the copy does, and
  levels.json warns of each ("stands on a ..."): the game builds only one of them from a blueprint. A fix belongs in
  the check (ask for the spot with force_to_tile_center, or snap it before the search).
- Tested: tests/level_blueprints.rs on six fixtures with the game's `--export-built` copy (t3 at L1c and L1, Py
  automation at L1c and L1, Py science 1 at L1 and L1c, up to 2538 entities, 541 wires, 65 cells), the factory form on
  Py science 1 at L1c (32 valves replaced, every entity, setting and wire of the level but the test copy's own);
  crates/fo-run/tests/sim_check_run.rs on the emitted t3 run (files, feeds, parts, one log line per level). By hand:
  the old runs auto_L1, py1_L1c and chem_L1 (solves/, up to 43 386 entities) at L1c, L1 and L2 give both forms (about
  17 s a level at 43k entities, params and model included); built again by the game, t3's L1 and L1c test copies come
  out the same.

## Log

- 2026-12-05 14:40 UTC: `kotlin-legacy` branch pushed; plan agreed with the user; this file started.
- 2026-12-05 15:00 UTC: data, geom (exact on base, Krastorio 2, Pyanodon), layouts.
- 2026-12-05 15:10 UTC: jobs and tuning (exact on every job file).
- 2026-12-05 15:25 UTC: blueprints and the verification kit (exact).
- 2026-12-05 16:40 UTC: planner (HiGHS, `plan::solver`), modules, quality, by-products, launches. 49 plans identical;
  goldens per job in tests/golden/plans (PlanDump.java, one JVM per job).
- 2026-12-05 16:30 UTC (clock): validator (`validate`, with `place::connections_of`, `power::heat`): exact on every golden
  layout and breakage (ValidateDump.java). Java hash order emulated where it matters (`util::jhash`); `fixed` now
  rounds as Java's Formatter does.
- 2026-12-05 16:58 UTC: placer (`place`: placement, cost model, annealer, clusters): exact on every trial's start and
  anneals. Trial traces: `search/TrialTrace.kt` (a hook the Kotlin trial calls at each stage; off unless set) and
  TrialDump.java write every stage of a trial (tests/golden/trials, variants in tests/golden/jobs_trials).
- 2026-12-05 17:27 UTC: power (`power`: poles incl. the large search, harness and test copies, valves, seeds, farm
  modules, heat, beacons, roboports): exact on every power stage of the trials and on PowerDump.java's 2104 further
  calls (tests/golden/power.json.gz: every function, its arguments with it). New helpers: `util::jmath::hypot`
  (Java's fdlibm), `util::jqueue::JavaPriorityQueue`, presized `JSet`/`JMap`.
- 2026-12-05 17:35 UTC: router (`route::path_finder`, `route::pipes`): exact on every routing run of the trials. The
  endgame's wall-clock budget is now a work budget (A* expansions), see Known differences.
- 2026-12-05 18:00 UTC: trial and search written (`search::trial`, `search::search`). Both report through observers
  instead of writing files: [TrialEvent] per stage (the parity test compares each with TrialDump's trace), [SearchEvent]
  for progress lines, attempts.tsv rows, trials and improvements; the run folder and the live view take them from
  there. A search runs as steps and its deadline moves from any thread (`SearchControl`). Trials that end in routing
  failure already match Kotlin end to end (tests/trial_parity.rs); the rest wait for the route helpers. Search goldens
  (SearchDump.java): whole searches of 7 small jobs on one thread, ended by their extra rounds, so they repeat.
- 2026-12-05 18:05 UTC: block pieces (`blocks::{rotate, compact, global_route, floorplan}`): exact on BlocksDump.java's
  430 calls. `DirSet` (a bit set) stands for the Kotlin `Set<Dir>`s, whose `HashSet` order was the JVM's identity
  hashes (only membership is asked).
- 2026-12-05 18:30 UTC: route helpers (`route::{ring_ports, port_ends, surplus_control, loop_gates, overflow_last}`,
  `route::spoilage::place_drains`): exact on every trial's stage 4 calls and on RouteHelpersDump.java's 5001 further
  calls (tests/golden/route_helpers.json.gz). No known differences. The test ports search/Trial.kt `validationSpec`
  until search is ported.
- 2026-12-05 19:40 UTC: split (`blocks::{partition, rebalance, split}`): the partition exact on 11 jobs (SplitDump.java,
  tests/golden/splits.json.gz with each job and plan), the rebalance at equal objective, every function after it exact
  on Kotlin's split. Written, parity next: stitching (`blocks::stitch`, the router on a floorplan's corridors, grow and
  tighten), finishing (`blocks::finish`: compaction, control, harness, robot links, heat, poles, validation),
  assembling (`blocks::assemble`: floorplan tries, squeeze, reshuffle, checkpoints) and merging two blocks
  (`blocks::merge`). The route helpers test now uses `search::trial::validation_spec`.
- 2026-12-05 19:50 UTC: resume format (`blocks::resume`, Resume.kt): the Kotlin runs' resume/ folders load as they are
  (13 splits and 228 block files read and written back unchanged). Stitching exact (StitchDump.java over
  tests/golden/jobs_stitch; a trace hook `blocks/StitchTrace.kt` reports every stitch, `AssembleContext::trace` is
  ours). runFactory's block configuration is now a top-level `blockConfigOf` (Kotlin) for the dump.
- 2026-12-05 20:00 UTC: the block engine (`blocks::engine`, Engine.kt without preview stitches): jobs in turns on
  lanes, fair shares by weight (critical blocks twice), parking, shape variant caps, focus, skip, pause, limits;
  commands come with ids and are answered through the observer; status snapshots instead of status.json. Runs as
  phases (crates/fo-run) and the `fo` CLI (crates/fo). Stitching is the stitch phase, run on command; while the block
  search runs it sends the blocks phase `critical {...}` (the blocks setting the factory's size). The single-box search
  keeps its best in search/best.json and continues from it. Templates come through a stand-in (fo-run
  phases/templates.rs) until Templates.kt is ported. Planner: on Pyanodon's chem_margin the fixed-charge program is not
  the cause of the worse plans (HiGHS 2642 vs SCIP 2679 on the same dumped program in 600 s); the difference is
  before it (the re-weighting rounds and the recipes they touch), being looked into.
- 2026-12-05 20:25 UTC: planner: the worse Pyanodon plans came from slivers (recipes the program left off but whose x
  still carried crafts, y about 1e-10); dropped, chem_margin plans at 424 machines (Kotlin 487). The server (axum) and
  the browser page are in: the queue runs a run's phases in order (a stitch may run beside the block search), the page
  follows events.jsonl over SSE, sends commands and shows their answers, and draws layouts with belts as belts and the
  planned items moving on them. `fo serve --runs <dir>`; FO_UI_DIR serves ui/ from disk while editing it.
- 2026-12-05 21:10 UTC: merge parity (SplitDump.java records neighbour pairs, merges with the merged block's plan, and
  floorplans without a block; 84 calls exact). Reshape and merge are phases (crates/fo-run phases/reshape.rs,
  merge.rs; one block's search with its files and events in phases/block_search.rs); the run lists them only when the
  job turns them on; the queue's `auto` start includes reshape. Stitching fix (above: corridor links that end up on the
  factory's edge). `fo calibrate` is ported (search/calibrate.rs).
- 2026-12-05 21:45 UTC: the Kotlin diagnostic tests are `fo` subcommands (diag, recheck, sweep, fuzz; crates/fo
  tools.rs); fo-run has `phases::setting_of` and `phases::blocks::split_and_plans_in` for use outside a phase. A first
  three-minute fuzz (55 jobs: 50 ok, 2 ok after a retry, 2 without a plan, 1 invalid) found the loop gate bug above.
- 2026-12-05 22:05 UTC: plan-level tools (crates/plan-sim, `plan-sim` binary): sim.py, sim2.py, margin.py with
  margin.sh's loop, structure.py, balance.py, waits.py, and LpFileTest.kt's solver (`plan-sim lp-solve`, HiGHS through
  `plan::solver`). The Python files stay. The user dropped exact parity with the scripts midway: the port keeps
  Python's MT19937 and float formatting (already written), walks sets in sorted order, and is tested by behaviour
  (Status above). The simulators return their results (per machine rate and state, a ledger per item) besides
  printing. Bugs of the scripts fixed (list above). Fixture: solves/py1_c1's plan and check report, gzipped, in
  tests/golden/plan_sim/py1_c1.
- 2026-12-05 22:06 UTC: the game check (crates/fo-check, `fo-check`): verify.py's options, params, mods, RCON, server
  run, checkpoints and --resume, report and verdict; launch.py's levels; tag.py. Parity with the Python tools was
  dropped by the user on the way: tested for behaviour without the game (hand-made reports, blueprints and mod
  folders, a fake game for the launcher, every level from a real run of src/test/resources/jobs/t3.json kept in
  tests/golden/check/runs/t3), the Python goldens kept as regression checks. Six Python bugs fixed (see the game
  check's section). In the game (Factorio 2.1 headless, here): t3 passes at L0, L2, L1c and L4; at L0 with a
  checkpoint every 6 s, then --resume from the last one, whose report is the same as the run's to the end.
- 2026-12-05 22:25 UTC: Templates.kt ported (fo_core::blocks::templates) and wired into fo-run in place of the
  stand-in: the split's column recipes, the blocks phase's templates (worked out on the phase's threads), the
  one-box search's start. TemplateDump.java's golden (tests/golden/templates.json.gz) is cut short: the dump was
  stopped in space science's split (over twenty minutes), so it holds the test cases and 36 jobs up to
  py-science-pack-4_s4_g; make.sh leaves space and utility science out. Every call in it is exact; no Kotlin bug
  found in the templates.
- 2026-12-06 00:05 UTC: the flow model from a layout (crates/flow-sim `model`; `flow-sim model`): built as the game
  builds the check's factory, with prototype values from a probe of the game (tools/flow-sim/probe, dump_protos.py).
  On 4 calibration runs (base, base with beacons, two Pyanodon up to 2295 entities) the built model equals the game's
  export and the simulator's report is the same once the entities are in the game's order (the simulator depends on
  that order; reports otherwise differ by luck). On a local solves/ folder: 13 distinct layouts (up to 58 264
  entities) build in under 2 s and pass the plausibility checks; the two level-0 runs the game checked match the
  game's export entity for entity and pass in the simulator as in the game (automation: 55/257/72-76 packs an hour,
  the game 53/259/74; military: 56/36-38, the game 55/36-38). The flow-control parts of levels 1-5 are not built
  from a layout yet (warned). flow-sim made clippy-clean; reports of 8 game exports (levels 0 and 1c) unchanged.
- 2026-12-06 01:00 UTC: the sim and check phases (fo-run phases/sim.rs, check.rs; `--level`, `--check-flags`; the
  page's verdicts panel). Two flow-sim bugs found by them: the model's warm-up and measured window were written as
  float ticks and read as whole ones, so every run went the default 12 hours (fixed both sides, test
  a_run_covers_the_params_window); and a stopped run's report counted the whole planned window as run, its rates
  divided by time that never ran (game and measured seconds now end where the run stopped).
- 2026-12-06 01:00 UTC: the planner on Py logistic science (Rust's plan ran 635 recipes, Kotlin's 386): the
  fixed-charge program ran 424 recipes at y below HiGHS's integrality tolerance (1e-6), crafts it paid no machine for;
  dropped, the exact balance replaced them with 445 more recipes. Whole now means within 1e-9 (the program's
  objective 1321 -> 2097, its recipes' whole machines 4376 -> 2088; Kotlin's plan 2267), and each candidate (the
  rounds' best, the program's solution with and without its slivers) is balanced exactly and the cheapest kept.
- 2026-12-06 01:25 UTC: the community blueprint tools and the data export. crates/fo-blueprints (analyze.py,
  testcopy.py, benchmark.py, fetch.py) run as `fo bp analyze | testcopy | benchmark | fetch`, and export.py as `fo
  export-data` in fo-check (mods.rs `prepare_with` takes any in-game mod, launch.rs helpers shared). The exporter mod
  runs over RCON without a player (control.lua, info.json 0.1.1). Python files kept. Tested by behaviour (fixtures
  for the site, a fake game). Compared with the Python tools on the repository's blueprints, a live factorio.school
  search and download (allowed by the proxy) and a real export (see the section above). Python bugs fixed (listed
  there).
- 2026-12-06 02:15 UTC: the campaign pages (builds_page.py, progress.py) as `fo results` and the page's Results tab.
  The sim and check phases keep a verdict per help level (fo-run verdicts) and write the level they ran at
  (`<phase>/level.txt`) so a running check shows in its column. On the old campaign folders the table is
  progress.py's but for two cells where two checks tie: the latest is kept now (progress.py: the first).
- 2026-12-06 03:10 UTC: the flow model builds the check's flow-control parts of the built levels from a layout
  (crates/flow-sim `model::control`, `model::voids`): L1c's flow combinators, the relief, pull and self-exit deciders,
  relief exits, reserve gates (from the start, `Options::reserve_gates`), real voids and helper poles, with the
  game's entity order, wire reach, power areas and find_non_colliding_position measured in the game. New fixtures
  (tests/model.rs): t3 at L1c (207 entities) and L1 (199), Py automation at L1c (334) and L1 (324), Py science 1 at
  L1 (2540): the model equals the game's export field by field, in the same order, with the game's unit numbers,
  and the simulator's report is the same; Py automation's reserve gates equal a live export of the game. The sim
  phase passes t3 at L1c (a cell per machine, no cell errors, both packs at 100%). One flow-sim bug found by it: the
  kept-on rule read the last hours from t0, so with a warm-up that is not whole hours (10 minutes) the last hour
  held 10 minutes of crafts against an hour's plan and a factory at its plan failed; it now reads the measured
  window's own whole hours. The sim phase also posts a last status where the run ends (a run shorter than a second
  left the Live panel at "starting"). `fo-check --dump-params --dump-blueprint FILE` writes the blueprint the check
  would send.
- 2026-12-06 03:15 UTC: the scripts run by hand beside the game check are `fo-check` subcommands (fo-check
  analysis/, live.rs, probes.rs, blocks.rs, bench.rs, pack.rs; the table in the fo-check section): shortfall, why,
  stall, pipes, starve, chains, nets; running, live, probe, peek (peek2.py, chainlive.py, item.py), sum, samples,
  stop, clean; blocks, bench (through `fo run ... --until emit` and fo_check::check), pack. The launcher records each
  check in its work folder (check.json) and stops on a `stop` file there, so a running check is found by its folder
  or name, not by a verify.py process. Compared with the scripts on the 49 reports of solves/, on checks run with
  --dump for it (t3, van_chem, logi_x3, py3_L5), on a running check, and in the game (bench, blocks, stop, clean): the
  same output but for 14 Python bugs, fixed (listed in the section). Not ported: overflow_last.py (the optimizer
  gates overflow exits itself), probes/mod.py (its query is missing), go.sh. Tests on hand-made and committed
  reports (tests/{analysis,probes,live,blocks,bench}.rs; goldens analysis.json.gz and probes.json.gz from dump.py).
- 2026-12-06 05:05 UTC: help-level blueprints built by the emit phase (emit/levels/: `<level>.txt` the factory with
  the level's parts, `<level>_test.txt` the test copy as the check leaves it, levels.json; L1c, L1, L1s, L2, L2s),
  from the flow model's builders (flow-sim `model::parts`: the parts as blueprint entities, their circuit settings in
  the game's blueprint form, wires, cells' programs as tags). Tested against the game: the --export-built copies of
  the six built-level model fixtures (Factorio 2.1, now in tests/fixtures/model/*/built.txt) equal the level
  blueprints entity for entity and wire for wire, and merge_built's parts; the L1 and L1c blueprints built again by
  the game come out the same, every cell set up from its tag with the check's program. A helper pole now takes its
  copper wires as the game does (no triangles). New fixture py_science_1_L1c (2470 entities, 65 cells; calibrated:
  the model equals the game's export, the same report). In the factory form a real void's pipe end takes the place of
  the factory's own entity where the test copy had an output port's infinity pipe (Py's overflow valve in old runs).
  Found in the check: a helper pole can stand on a pipe (warned of in levels.json). The run page offers each level's
  blueprints to copy.
- 2026-12-06 05:45 UTC: the flow simulator's scripts (section "The flow-sim scripts"): compare, replay, verdicts,
  series, mseries, supply, sweep are `flow-sim` subcommands (crates/flow-sim tools/), the run options
  `run::Options::parse_args` and the run's lines `Sim::summary`; export_live.py, dump_protos.py and the flow
  combinator's sandbox.py are `fo-check export-live`, `dump-protos`, `sandbox`. The one-off fixers fix_probs.py,
  add_fuel_cats.py and add_util.py are an upgrade applied as a model is read when a field is missing
  (`flow_sim::upgrade`; 56 of the 63 exports in solves/ and the 6 bench models need it; `flow-sim upgrade` shows or
  writes it); add_share_hands.py and fix_crafts_mean.py are not ported (what the cells were told, not a field the
  exporter missed). Compared with the scripts on solves/ (supply 126 runs, compare 8 runs, series 3, mseries 1,
  verdicts 16, replay's commit choice 156 and patching 11, sweep, the fixers on 8 exports) and in the game (the
  committed protos regenerated byte for byte, sandbox, export-live on a paused check, a replay through that day's
  check): the same but for 8 Python bugs, fixed, among them replay.py, which could no longer replay a run from before
  2026-12-03 (today's exporter calls a helper that day's control.lua lacks). Tests on gzipped fixtures holding the
  scripts' own lines (crates/flow-sim/tests/tools.rs).
- 2026-12-06 07:33 UTC: the Kotlin version and the Python tools removed (status row "remove Kotlin + Python"): src/,
  the Gradle build, `optimize` and `optimize.bat`, tools/, and the programs that wrote the goldens (tests/golden/src,
  make.sh, check/dump.py), all in the history up to commit a1f46bc. What the Rust side uses moved: the game mods to
  mods/ (one folder each), src/main/resources/*.json to data/ (fo-core's loader and `fo calibrate --write` follow),
  the test jobs and placements to tests/jobs and tests/placements, the flow-sim bench (python3 in bench.sh replaced
  by awk) and CHECK_SCRIPTS.md into crates/flow-sim. The goldens are renamed, with the paths in them rewritten
  (gzip -9 -n); java_random.txt is kept. `flow-sim replay` keeps that day's verify.py from today's data/recipes.json.
  readme.md describes the Rust tool (`cargo build --release`, `fo` with its server and page, `fo-check`, `flow-sim`,
  the tests); STATUS, TUNING, VERIFY, CLOUD_SETUP, CAMPAIGN_CONTEXT, FLOW_SIM_CONTEXT, COMMUNITY_BENCHMARK,
  PY_SCIENCE_PROGRESS and BELT_FACTORY_PLAN name today's commands and paths; the dated logs are left as written.
  `cargo build --workspace` has no warnings; `cargo test --workspace`: 278 passed, 3 ignored, and 3 failed in a
  checkout without the local solves/ (config_parity, blueprint_parity and split_parity read untracked job files and
  layouts there, as before); with those files present all three pass.
- 2026-12-06 10:45 UTC: the planner's fixed-charge integer program is solved by SCIP (russcip 0.11 with `bundled`: the
  build downloads SCIP 10.0.2 prebuilt) instead of HiGHS, which keeps the linear programs (`plan::solver`). Measured on
  Py science 1's dumped first-search program (an Apple M5, one core each): HiGHS 5000 nodes in 334 s for 350.5; SCIP
  through OR-Tools as the Kotlin version ran it (hint, 20 000 nodes) 190 s for 328.7, on one core (CPU/wall 1.00: its
  speed was SCIP's, not threads); SCIP 10 at the planner's 1e-9 tolerance 5000 nodes in 39 s for 302.0, 20 000 in 107 s
  for 295.3 (at SCIP's default 1e-6, 209 s for 314.7). The start goes in as the recipes' crafts and switches, SCIP
  completing the rest: switches alone gave 382.7, no start 358.0, and the whole start it dropped (a hair off under
  1e-9). SCIP's deterministic concurrent mode (4 threads) took 204 s for 20 000 nodes (290.4), and the start did not
  reach it: not offered. Py science 1 planned from scratch in the cloud container at 5000 nodes: 29 machines, cost
  163.6, 573 s (with HiGHS: 27, 157.3, about 53 minutes; Kotlin: 50, 278.7, 644 s). Build: fo-core's `ureq`
  build-dependency with `native-certs` lets the download through the container's TLS-re-signing proxy (features add up
  across the build), and the four programs' build.rs put SCIP's folder in their rpath (without it only `cargo run` and
  `cargo test` find the library). Py logistic science in the container: 137 machines, cost 821.2, 1225 s (HiGHS: 350,
  2099.0, 5231 s; Kotlin: 386, 2482.5). SoPlex, SCIP's LP solver, wrote "Cannot set feasibility tolerance to small value
  1e-12 without GMP" 924 times on that plan (SCIP tightening the 1e-9 tolerance a thousandfold on hard LPs; SoPlex uses
  1e-10 then). A 1e-7 tolerance avoids it but plans worse, and so does rescaling the floor slack, so C++'s std::cerr,
  which only SoPlex writes to, is muted before the first solve (`src/plan/quiet.cpp`). Found on the way: the same commit
  gave Py science 1's first search 1331 candidate recipes on the Mac and 1293 here; the candidates come from
  linear-program rounds that each stop at a 120 s clock.
- 2026-12-06 11:05 UTC: the Java emulation dropped. `util::jhash` (`JMap`, `JSet`, `java_int_set_order`, Java's
  table capacities), `util::jqueue::JavaPriorityQueue` and `util::random::JavaRandom` are gone, and with them
  tests/golden/java_random.txt and its test. Maps and sets whose order decides a result are `BTreeMap`/`BTreeSet`
  where they are keyed by an id or index (the validator's belt graph and deadlock uses, so its max-flow edges; the
  router's sink options, conflicts and unreached fluid tiles; loop gates' chains and loops; parallel routing's nets;
  global route paths; stitch link ends; the rebalance and split programs' rows and columns; the templates' pipe
  columns), `IndexMap`/`IndexSet` in the order their keys come otherwise (static obstacles, congestion history, heat
  pipe seeds, port ends' outside tiles and exit room, harness tiles, the templates' pipes), or sorted lists (the
  placer's pairs and credits, net ids in the router); the heat pipe and global route searches are `BinaryHeap`s with
  the push order as tie-break (`f64` costs by `total_cmp`), the power pole search one with the lower index; the
  router's endgame, the trial's nudges and `fo fuzz` draw from `SplittableRandom` (its own `shuffle`). Comments that
  justified code by Kotlin's order rewritten in the files touched (the router's `MinHeap` kept, only its header).
  Quality, `fo sweep` on the community benchmark jobs, 16 seeds a line (32 on the two `_more` lines), `--threads 2`,
  before and after (routed/trials, mean / median / best score of the routed ones, lower is better, seconds a trial):

  | line | before | after |
  |---|---|---|
  | circuit_12_am2_29 | 14/16, 970.3 / 972.3 / 958.0, 1.7 | 14/16, 971.3 / 972.3 / 958.0, 1.5 |
  | circuit_12_am2_30 | 16/16, 1034.7 / 1031.4 / 1016.9, 0.6 | 16/16, 1033.4 / 1028.9 / 1017.4, 0.5 |
  | green_1_am1_25 | 0/16, -, 3.9 | 1/16, 747.3, 3.5 |
  | green_1_am1_26 | 2/16, 817.0 / 817.0 / 803.4, 8.7 | 5/16, 806.7 / 808.4 / 797.7, 5.6 |
  | red_1p7_am1_26 | 8/16, 816.1 / 818.5 / 786.9, 7.0 | 6/16, 818.2 / 817.3 / 805.8, 6.2 |
  | red_1p7_am1_27 | 15/16, 883.4 / 884.5 / 866.2, 3.5 | 16/16, 882.4 / 876.8 / 862.0, 4.2 |
  | plastic_24_express_18 | 0/16, 3.3 | 0/16, 3.3 |
  | plastic_24_express_19 | 0/16, 2.5 | 0/16, 2.5 |
  | circuit_12_am2_28 | 2/16, 944.0 / 944.0 / 922.5, 21.4 | 2/16, 936.8 / 936.8 / 922.5, 20.9 |
  | circuit_6_am2_fast_19 | 9/16, 427.1 / 427.9 / 416.6, 5.1 | 7/16, 426.2 / 426.4 / 416.6, 3.8 |
  | circuit_6_am2_fast_18 | 0/16, 9.3 | 0/16, 8.5 |
  | plastic_24_express_21 | 16/16, 512.8 / 512.1 / 498.2, 0.8 | 15/16, 513.3 / 511.5 / 498.2, 1.3 |
  | green_1_am1_27 | 15/16, 866.9 / 866.0 / 844.1, 3.0 | 14/16, 866.5 / 864.6 / 848.7, 2.8 |
  | circuit_6_am2_fast_19_more | 24/32, 424.6 / 425.7 / 412.8, 3.4 | 24/32, 424.4 / 425.1 / 414.5, 3.3 |
  | red_1p7_am1_26_more | 6/32, 819.2 / 817.8 / 802.5, 6.4 | 11/32, 815.8 / 821.5 / 801.2, 5.6 |
  | total | 127/272 | 131/272 |

  On the 109 seeds both routed the score changes by -0.61 on average (45 identical); 18 routed only before, 22 only
  after. Of the trials that failed, two failed validation after and not before (plastic_24_express_21 seed 9: an
  underground pipe on a neighbour machine's fluid connection tile, a router weakness seen before; red_1p7_am1_26
  seed 28: SPLIT_OUTPUT); the old validator gives both layouts the same verdict, so the routing made them, not the
  validator. Factories of blocks (`fo run --until stitch --threads 2 --limit 120`), tiles before and after: the
  stitch goldens' jobs at their own seed: t3 323 -> 342, t3_lanes 342, t3_bots 380, t4_edges 484 (the same), plastic
  and plastic_global 756 -> 783, shared_outputs 1190 -> no factory (a belt conflict next to block 3 on every try;
  the old stitcher fails on the new blocks too, the new one stitches the old blocks as before); seeds 1-5: t3 1710
  -> 1615, plastic 3751 -> 3838, shared_outputs 5497 -> 5597. The blocks make the difference: stitching each run's
  blocks with the other binary gives that run's factory in 14 of 15 cases (plastic seed 4: 729 -> 756 with the new
  stitcher). Tests: the parity tests compare what has no order of its own (tile sets, a route's congestion history,
  the circuit wires add_loop_gates adds, global route paths by link) as sets or maps, and accept the cases that
  differ on purpose while they come out as blessed (Parity; tests/golden/blessed: blocks 26 global routes, place 19
  anneals, power 259 calls and 4 stages, route 65 runs, search 4, stitch 2, trial 32, validate 10 breakages). What
  the blessed cases differ in: global routes with the same overflow and path lengths (two paths shorter, one route a
  round shorter); heat pipes with the same verdicts; route runs with the same success (failed ones at overuse 703
  against 709); validation errors only reordered or moved to another consumer of a short max flow (same shortfall);
  anneals and trials that part at a last-bit cost difference or a tie. `cargo build --workspace` has no warnings and
  `cargo clippy --workspace --all-targets` gives the warnings it gave before; `cargo test --workspace`: 274 passed
  (the emulation's 5 tests gone, one for `shuffle` added), 3 ignored, and config_parity, blueprint_parity and
  split_parity failed as before without the local solves/.
- 2026-12-06 13:40 UTC: the sushi loop (config `sushi.max_rate`, readme "Sushi loop"). Items the machines make and
  use up, made at under `max_rate` per second, share one belt that runs in a loop (makers first, then users, back
  into its first belt, from behind or a side) instead of a belt each. The planner picks them (`sushi_items`: not
  targets, fluids, supplied, output, mixed, ring carriers, catalysts, spoiling or recycled items; one per maker, the
  rarest first) and plans them like any item; `plan::sushi` folds them into the loop net ("sushi-1", one maker and
  one user terminal per machine): for one box the whole plan (the plan phase, `fo diag`, `fo sweep`, `fo fuzz`,
  calibration), in a factory of blocks each block plan the items only its machines make and use
  (`with_sushi_loops` after the split; the factory plan lists them and keeps an empty loop net so the stitch numbers
  loop belts by it and the finish gates them). The router closes the chain (`PathFinder::closing`, goals behind or
  beside the loop's first belt, no stubs or branches, no sink), picks users' inserters for three times their rate
  (they wait for their own items among others: 66% green science with basic inserters before). `route::sushi_gates`
  wires one belt of each loop ("read entire belt") on green wire to every maker's inserter with the condition
  item < max(2, ceil(2 rate lap)); the trial, the finish and the resume add them after the loop gates. The validator
  gives DEADLOCK for a loop that ends or a maker without its gate, STARVED for a user upstream of a maker. A first
  design, a straight belt ending in a chest gated on the belt backing up, jammed in the flow model: the makers run
  flat out while the end chest fills, or the belt stops. Found on the way: the flow model loader read `read_mode`
  and `hand_mode` with `as_u64`, which is None for the 2.0 the model writes, so "entire belt" readers pulsed and
  catalyst loop gates (and these) were not gated in sims; `load::whole` takes 2 and 2.0. `tests/jobs/t3.json` with
  `max_rate` 0.6: circuits, inserters and transport belts on the loop, 17 x 17 (score 340.3, 60 trials, 90 s), the
  flow model L0 PASS at 100% / 100%. Tests: tests/sushi.rs (the t3 loop routed, closed, gated and valid; DEADLOCK
  without a gate and cut open; on the stitch goldens' t3 with blocks of 5, each block folds exactly its own items).
- 2026-12-06 15:00 UTC: block search on easy blocks. A factory of the base game (ten-science job, 123 machines, ten
  blocks of 3 to 20 machines, run from the UI) ended its block search after 36 s of a 15,340 s budget and left no
  block files: every block's turn "failed". A shape variant's search ended its first turn (blocks of the base game
  route in under a second) before its block's own search had a layout, and the turn reported a better layout of the
  block with an empty list of its layouts (`Engine::best` knew only the block's own search and templates). The blocks
  phase took the list's first element while holding its save lock: the panic poisoned the lock, and every later turn
  of every block panicked on it, so every search counted as done. Pyanodon blocks take minutes to route, so the own
  search always came first. Now a block's best falls back to its shape variants' layouts while it has none of its own,
  the engine reports what each block has at the start (templates, saved layouts) so their files are written before any
  turn ends, the phase skips an empty list and takes a poisoned lock as it is, and a failed turn's line says why. The
  same job with a 180 s limit here: no failures, the search runs its limit (212 s with the turns under way) and keeps
  finding smaller shapes, every block file written. Also: the UI's New run tab has a form for the job's main settings
  next to the JSON (readme "The browser UI"), with the names of the job's game data from `/api/game`.
- 2026-12-06 15:10 UTC: sushi gates on a long loop, and the sushi loop on Py science 1. A belt reading the entire
  belt reads the whole loop, so a loop can have as many readers as its gates need, each on a network of its own. Py
  science 1's block loop (59 belts, 43 underground pairs: mostly undergrounds between machines, which take no wire)
  had its surface belts further apart than a wire reaches, so 11 of its 12 makers were left ungated and every layout
  failed validation (DEADLOCK). `route::sushi_gates` now takes, round by round, the free loop belt nearest the first
  ungated maker as a reader for every maker its wires reach. Py science 1 with `sushi.max_rate` 0.05 (12 items on its
  block's loop) then laid out and passed the flow model at L0 (100%), but saved nothing: the same 59 x 59 block and
  65 x 65 factory as without the loop, with 108 belts and 70 undergrounds against 79 and 36 (score 4336.8 against
  4294.3). Its slow items' own belts were short; one loop past every maker and user is longer. The loop stays off by
  default.
- 2026-12-06 16:05 UTC: checks after emit, with history. A job's `checks` section (`sim` on by default, `game`,
  `level` L0 by default, `history_s`) has the queue add the flow model (sim) and the game check (check) after emit,
  in the UI and in `fo run`; the game check only where a game is installed (FACTORIO). With `history_s` (or the
  check option `--history-s`) the flow model samples its crafts and its targets' output every so many game seconds
  (`series_every_s`, the samples now carry "out"), and the verify mod records the same into its report's "history";
  both become `<phase>/series.json` (`fo_run::series`: game seconds, the totals so far by output and by recipe, the
  plan's rate and machines beside them, the plan's "recipe#temperature" names summed by recipe). The UI's History
  panel draws the output per target over a sliding window against its plan, and each recipe's rate as a share of its
  plan over time (a diverging ramp), with a table view. Test: tests/sim_check_run.rs (L0 with --history-s 120: 34 to
  36 samples from 120 s, monotone outputs, every recipe with machines).
- 2026-12-06 16:05 UTC: `search.stop_after`. A logistic science run on the Mac ended its block search 85 s into its
  1,620 s budget and did not improve: the campaign jobs had `"stop_after": 1`, which (since the blocks engine's
  `first_only`) ends the block search once every block has a first layout and `blocks.refine_s` (60 s) more passed.
  A phase started with a time limit or "until stopped" now ignores `stop_after` (the search phase too), and the
  campaign jobs (jobs/py_sciences, jobs/chem_margin*) no longer set it.
- 2026-12-06 16:50 UTC: the plan phase runs on several threads. Each round of the planner's integer program is now
  `planner.fixed_charge_searches` (default 4) SCIP searches, each with its own random seed
  (`randomization/randomseedshift`), the cheapest kept (the lowest seed on a tie). The plan phase runs them on its
  threads (`search.threads` or `--threads`, which the queue caps at the searches); the tools (fo diag and the rest)
  one per core. Each search is limited by nodes alone, so the plan does not depend on how many run at once (test
  plan::solver `searches_side_by_side_...`: a 24-item knapsack with 3 searches gives the same on 1 thread as on 3).
  Py science 1: 4 searches planned 157.3 (27 machines) in 661 s on the shared 4-core container, 1 search 163.6 (29)
  in 622 s; round 1 found 298.2 against 346.6. The Py science plans in docs/ were made with one search. The planner
  reports its steps (`fo_core::plan::PlanStep`: the relaxed program's cost, which is the lower bound, every round,
  every search's best and bound as SCIP finds them through an event handler, the plan chosen), which the plan phase
  writes to `plan/trace.jsonl` with the seconds since it started and shows in the Live panel.
- 2026-12-06 16:50 UTC: settings changed between phases. A phase's manifest now hashes only the job settings it
  reads (`fo_run::rundir::job_inputs`): the plan the job without `search`, `blocks`, `checks`, `box` and the rules;
  the split `blocks` without its effort and stitch settings, with `reserved`, `search.seed` and `box.aspect`; the
  search `box` and the rules; blocks and reshape the rules; stitch and merge the rules and the stitch settings
  (`EFFORT`, `RULES`, `STITCHING`). So changing what only later phases read leaves the earlier ones done. A manifest
  hashed the old way (the whole sections) stays done and is rehashed the new way on the next edit. `RunDir::edit_job`
  refuses a change to what a done, stopped or running phase read, names the settings and phases, and rewrites
  `tuning.json` when the job's tuning changed; `RunDir::locks` says which phase read each setting. The UI's
  **Settings…** edits the job with the job form, the locked fields marked (server: GET/POST
  `/api/runs/<name>/settings`); **Queue the rest** queues the phases not done (`/api/runs/<name>/continue`); **Create
  and plan** creates a run and queues only its plan. Tests: rundir `what_only_later_phases_read_can_change_after_the_plan`,
  `the_split_locks_its_blocks_settings_but_effort_and_the_stitch`,
  `a_manifest_hashed_the_old_way_stays_done_and_takes_the_new_way_on_an_edit`,
  `the_job_as_the_browser_writes_it_back_is_the_same_job`. The settings are hashed in a canonical form (`canon`: keys
  sorted, a whole number one way, no nulls): the form writes a job back with "1" for "1.0" and in its own key order,
  and serde_json's `remove` (with `preserve_order`) moves the last key into the removed one's place, so a key the
  plan leaves out (`checks`) changed the plan's hash by being there. Old manifests keep their exact hash
  (`legacy_job_inputs`). In the page, **Settings…** shows only what can still change (the switch "only what can
  change" shows the rest, locked); the form takes the panel's width in columns. Fixed on the way: the job form wrote
  the block templates to a top-level `templates` (an unknown key) instead of `blocks.templates`; the flow model and
  the game check showed "unavailable, not ported yet" until they had run once, with no way to start them from the
  page (now ready once the emit's blueprint is there; the game check unavailable only where no game is found,
  FACTORIO); tests/config_parity.rs blesses job files changed on purpose (common::Blessed: the campaign jobs without
  `stop_after`), and declares `planner.fixed_charge_searches` as Rust-only.
- 2026-12-06 16:50 UTC: phase details in the UI. Clicking a phase opens it in the main window above the layout: the
  plan's steps over time against the lower bound, each search's best and bound, the rounds and the machines by recipe
  (from `plan/trace.jsonl` and `plan/plan.json`); the split's blocks with their machines and the items between them;
  the blocks as thumbnails (click for the full layout); the search's, stitch's, merge's and emit's layout with their
  numbers; the sim's and check's verdicts in full, with each output against its plan. It follows the run while the
  phase works. The file API takes `optional=true` (a file not there is null, not a 404: the history and verdicts ask
  for files that only some runs have). Fixed on the way: the Verdicts panel's bars drew 4 pixels high, inside the Live
  panel's progress bar style.
- 2026-12-06 18:15 UTC: the jobs folder cleaned up, and handy jobs added (jobs/README.md lists them all). Five quick
  base-game jobs, each run here from plan to the flow model's verdict (4 cores): `smoke_red_science` (15 × 15, 64 s),
  `green_circuits_15` (33 machines, 29 × 29), `plastic_from_oil` (refineries and cracking, 18 × 18),
  `sushi_red_green` (the sushi loop, 20 × 20) and `factory_red_green_from_ore` (a factory of blocks with a stitch);
  each passes at 100%. The factory first got 0% in the flow model, every steel furnace out of fuel: its smelting
  columns (templates) sideload ore and coal onto the column belt from either side of its first tile, and the model
  (flow-sim load.rs) took a side feeder for a curve unless the belt also had a feeder behind it, so both feeders
  became curves into the same two lanes and the ore, full on both lanes, kept the coal out. In the game a belt is a
  curve only with exactly one side feeder; fed from both sides it is straight and both sideload, each onto the lane
  on its own side. Fixed (tests/belts.rs: ore and coal into a T, each 15/s on a fast belt; before, ore 30/s and no
  coal), the calibrations against the game's exports unchanged; the factory then makes both packs at 100%. Every
  template block with two ingredients on a belt has such a junction, so earlier flow-model verdicts on factories of
  blocks may have been too low where its belt starts at the junction. Retired from `jobs/`: `chem_margin`, `chem_margin3`, `chem_margin5` (the 2026-11-24 margin
  runs), `chem_science_block`, `py_stress`, `py_red_factory`, `rocket_silo_parts` and `new_job` (a leftover that did
  not load: belt tier `transport-belt`). They are kept as they were under `tests/golden/jobs_retired/jobs/`, where
  config_parity and split_parity read them (`common::job_file`: a job a golden names, in place or retired), so the
  parity coverage stays. The UI's job list no longer shows the stitch golden's test jobs (`tests/golden/jobs_stitch`).
  The History panel's rate window is free: 1 min to 6 h, or any minutes typed under "other…", never shorter than the
  samples are apart; the heat map's columns cover whole sample spacings (a 126 s column on 30 s samples counted 120 or
  150 s of crafts against 126 and striped the map) and are at most one a pixel; the output line keeps each pixel's
  lowest and highest sample instead of every n-th, so short dips show.
- 2026-12-06 20:30 UTC: starting the sim or the check from the page shows every option of the check as a box
  (`GET /api/check-options`: fo_check::Options::specs, each option's flag, kind, default, help and group, and each
  level's values), filled in with the chosen level's, instead of a free text field whose hint named a flag that does
  not exist (`--measure-s`; it is `--measure`, as the CLI's and PhaseOptions' docs now say too). What differs from
  the level goes as a list of flags on top of the level's (the server takes a list or, as before, one string). For
  the sim the options the flow model runs without are greyed out: fo_run::phases::sim::MODEL_OPTIONS, measured by
  adding each option to (and taking each of a level's own from) no level, L0, L1 and L1c on five layouts, and kept
  so by tests/model_options.rs on two golden runs (an option the model learns to build fails it until listed). The
  model's verdict is at 95% whatever `--tolerance` says. Seen on the way: the flow model fails the smoke job at L1
  (92% over 22 h, and 92% at L1c) where L0 passes at 100%, and sushi's logistic science at L1 (72%); of L1's parts
  `--pull-built` alone costs it (the others pass at 100%).
- 2026-12-06 21:10 UTC: a stuck phase can be killed, and one whose process died frees itself. A run on the Mac stayed
  "running" for good after its plan process was ended from the Activity Monitor: off Linux, `rundir::alive` took
  every process id for alive, so neither the queue item nor `running.json` ever ended, and the plan could not be
  started again. It now asks `kill -0` there (tested on Linux too), and `alive_since` also checks with `ps` that
  the process started no later than the phase did (a process id that came round again is not the phase). The page
  has a **Kill** button on a running phase's card and in the Live panel (`POST /api/runs/<run>/kill`,
  `Queue::kill`): the process is killed at once (48 to 106 ms in the browser test), the item reads "killed from the
  page after …", `running.json` is released and the phase can start again; it also kills a phase an earlier server
  started. Stopping the plan works now: the stop used to be answered and then ignored until the planner finished
  (minutes on Pyanodon). The integer program's searches take a stop flag (`plan::solver::Options::stop`, a SCIP event handler on
  LP, node, presolve and solution events that calls `SCIPinterruptSolve`; the searches not yet started are
  skipped), the planner's rounds end, and the plan is balanced from the best found by then; on space science
  (Pyanodon, 4 threads) the search ended within a second of the stop and the phase 14 s after it (laying out its 4310
  machines). Recovery checked as on the Mac: the server and the phase killed with `-9`, the server restarted: the
  item ends at once ("the process ended (an earlier server started it, so how it ended is not known)"; it used to
  say "exit code none"), and the plan starts again. Flags with spaces in the page's check boxes now go through as
  one argument (`main::split_flags` reads quotes, `queue::join_flags` writes them). Missed in the jobs cleanup
  (18:15): plan_parity still read the retired jobs from jobs/ and failed; it and the other parity tests that read a
  golden's job file now go through `common::job_file` (in place, else under tests/golden/jobs_retired/).
- 2026-12-06 22:50 UTC: the stitch gets what the block search left of the budget. On the user's chemical run (budget
  1800 s) the block search was cut short at 592 s from the page (limit −300 five times), and the stitch then
  compacted for its fixed share, 180 s (`budget × (1 − block_time_share)`): routing three floorplans took 149 s of it,
  so compaction had half a minute and was still squeezing lines out when the time was up. Now
  `phases::stitch::compact_time` gives it the share plus what the block search left of its own (from the blocks
  manifest; none while the block search runs), so the two take the budget together (here 1208 s); the phase's limit,
  "until stopped" (new for the stitch) and `blocks.compact_s` still come first. The queue's hard limit for the stitch
  is reckoned the same way, again when the item starts (before: `budget × 0.3 + 1200`, which could have killed a
  stitch given more). The run's detail (`stitch_time`) and the stitch's start dialog say how long and why.
