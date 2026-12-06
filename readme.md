# Factorio layout optimizer v2

> See also: [factorio_optimizer](https://github.com/SeezoCode/factorio_optimizer), the original version, a
CP-SAT bot-mall model that places machines on a macro grid and connects them with requester and provider
chests.

Generates importable Factorio 2.0 blueprints for production blocks. A linear program picks recipes and machine
counts (by-products included), simulated annealing places the machines, a router lays belts (with splitters
and several belts per item), undergrounds, inserters and pipes between them, poles are added, an independent
validator checks the result, and an outer loop shrinks the box for as long as it has time. Inputs and outputs
are ports on the block's edge, listed in `ports.json`, so you connect blocks yourself. Every valid improvement
is written as a blueprint string. Jobs too big for one block are built as a [factory of
blocks](#big-jobs-a-factory-of-blocks).

**Space Age (experimental):** foundries, electromagnetic plants and biochambers work, with their built-in
productivity, research productivity and space-platform jobs (see [Space Age](#space-age)). Recyclers work when a
job asks for them ([recycling](#recyclers-and-mixed-belts)), and leftovers can leave together on one mixed (sushi)
belt; Aquilo's heating is laid with heat pipes ([heat](#aquilo-heat-pipes), dense blocks with a heat lattice,
factories of blocks too). Crushers work only on space platforms. Gleba layouts are the hardest to route, since
every biochamber also needs a nutrient belt; spoilage can be drained ([spoilage](#gleba-spoilage), opt-in).
Machines, beacons and modules can be of any quality, and items of a better quality can be made with quality modules
and recyclers ([quality production](#quality-production), opt-in).

## Py science campaign

Since 2026-11-26: every one of the 11 Pyanodon sciences (`jobs/py_sciences/`, 0.02 packs/s each) laid out and run
in the game, first with a lot of help from the check and then with less and less, down to the blueprint alone. The
levels: **L5 fed** (every lack fed, jams deleted), **L4 ideal** (ideal transport, every machine metered to its
plan), **L3 rules** (belts as built, the check's flow rules by script), **L2 mod** (the same rules in the
factory-flow mod a player installs), **L1 built** (real parts only: overflow exits, voids, pull from deciders; no script rules),
**L0 plain** (the blueprint, a warm start, loop starters in the warm-up). Detail per science:
[docs/PY_SCIENCE_PROGRESS.md](docs/PY_SCIENCE_PROGRESS.md); what was tried: [docs/CAMPAIGN_LOG.md](docs/CAMPAIGN_LOG.md).

<!-- campaign:start -->
| Science | Machines | Fairest pass | L5 fed | L4 ideal | L3s rules+starters | L2s mod+starters | L1s built+starters | L3 rules | L2 mod | L1c circuit | L1 built | L0 plain |
|---|---:|---|---|---|---|---|---|---|---|---|---|---|
| Automation science pack | 13 | **L0 plain** | **pass** 3.6 h | **pass** 7.2 h | · | · | · | **pass** 21.6 h | **pass** 21.6 h | · | **pass** 21.6 h | **pass** 21.6 h |
| pY science pack 1 | 50 | **L0 plain** | **pass** 3.6 h | **pass** 7.2 h | · | · | · | **pass** 21.6 h | **pass** 21.6 h | **pass** 10.8 h | **pass** 21.6 h | **pass** 12 h |
| Logistic science pack | 386 | **L1c circuit** | **pass** 3.6 h | fail | · | **pass** 10.8 h | stopped | fail | fail, 100% | **pass** 10.8 h | stopped | stopped |
| Military science pack | 13 | **L0 plain** | **pass** 3.6 h | **pass** 7.2 h | · | · | · | **pass** 21.6 h | **pass** 21.6 h | · | **pass** 21.6 h | **pass** 21.6 h |
| pY science pack 2 | 411 / 437 | **L1c circuit** | **pass** 3.6 h | fail | stopped | **pass** 10.8 h | **pass** 10.8 h | fail | stopped | **pass** 12 h | fail | · |
| Chemical science pack | 487 | **L1s built+starters** | **pass** 3.6 h | fail | stopped | fail, 86% | **pass** 12 h | fail | stopped | stopped | fail | · |
| pY science pack 3 | 569 | **L5 fed** | **pass** 3.6 h | · | stopped | stopped | · | · | stopped | stopped | · | · |
| Production science pack | 24 blocks laid out; stitch did not converge (about 24 h of fine routing) | | · | · | · | · | · | · | · | · | · | · |
| pY science pack 4 | 51 blocks laid out; stitch not run (after production) | | · | · | · | · | · | · | · | · | · | · |
| Utility science pack | stopped: too big for this machine on belts | | · | · | · | · | · | · | · | · | · | · |
| Space science pack | stopped: too big for this machine on belts | | · | · | · | · | · | · | · | · | · | · |

Updated 2026-12-05 02:45 UTC. Hours are game hours (warm-up included); a pass is the in-game check's verdict over the level's whole run. Builds drawn tile for tile: [the builds page](https://claude.ai/artifact/7rqXsL9UZFaMF8m7fdcyEk) (private link).
<!-- campaign:end -->

## Examples

Each folder in [docs/examples](docs/examples) has the blueprint string (`best_output_string.txt`, paste it into
Factorio 2.0 with Import string), a render, `ports.json` (where to feed it and where products leave) and the
job file next to it, and most have a screenshot of the layout built in game. All were run with 10 threads
(M5).

Compared with my most compact hand-built layouts, the generated ones take 110–120% of their area. More compute
closes only a little of that; the rest is the algorithm. Hand builds run one belt down a whole column of
machines, put two inputs on one belt, and feed everything from a bus, while the router still treats each item
as separate chains between scattered machines. [docs/COMMUNITY_BENCHMARK.md](docs/COMMUNITY_BENCHMARK.md) measures
the same gap against 15 published community designs and lists what to copy; `fo bp analyze` prints
any blueprint's footprint, parts, rate and layout patterns.

| Example | Machines | Box | Search ran | Best layout found after | J*b |
|---------|---------:|----:|-----------:|------------------------:|-----|
| [Red + green science, 0.5/s each](docs/examples/red_green_science) | 10 | 16 × 16 | 5 min | 5 s | [details](docs/examples/red_green_science.json) |
| [Red + green science, 0.5/s each, two items per belt](docs/examples/red_green_science_shared) | 10 | 15 × 15 | 5 min | 2 min 48 s | [details](docs/examples/red_green_science_shared.json) |
| [Chemical science 0.5/s from ore and crude oil](docs/examples/chemical_science) | 43 | 36 × 36 | 15 min | 10 min (36 × 36 first at 5 min 20 s) | [details](docs/examples/chemical_science.json) |
| [Electromagnetic science 1.5/s (Space Age, Fulgora)](docs/examples/electromagnetic_science) (at the bottom of the page) | 36 | 41 × 41 | 15 min | 13 min 35 s (41 × 41 first at 6 min 26 s) | [details](docs/examples/electromagnetic_science.json) |
| [Metallurgic science 4/s (Space Age, Vulcanus)](docs/examples/metallurgic_science) (at the bottom of the page) | 38 | 46 × 46 | 15 min | 14 min 41 s (46 × 46 first at 5 min 34 s) | [details](docs/examples/metallurgic_science.json) |
| [Agricultural science 5/s + carbon fiber 5/s (Space Age, Gleba)](docs/examples/gleba_agricultural_carbon_fiber) (at the bottom of the page) | 43 | 50 × 50 | 15 min | 15 min | [details](docs/examples/gleba_agricultural_carbon_fiber.json) |
| [Six science 1/s each from plates, 13 blocks of at most 15 machines](docs/status/six_science_plates_13_blocks) | 177 | 92 × 107 | 30 min + 10 min compaction | 10 min of compaction | [details](docs/status/six_science_plates_13_blocks.json) |
| [Six science 1/s each from ore, 44 blocks of at most 15 machines](docs/status/six_science_ore_44_blocks) (at the bottom of the page) | 618 | 165 × 182 | 27 min + 10 min compaction | 10 min of compaction | [details](docs/status/six_science_ore_44_blocks.json) |
| [Six science 1/s each from ore, 28 blocks sized by weight](docs/status/six_science_ore_28_blocks) (at the bottom of the page) | 618 | 163 × 176 | 27 min + 10 min compaction | 10 min of compaction | [details](docs/status/six_science_ore_28_blocks.json) |
| [Six science 2/s each from ore, 64 blocks of at most 20 machines](docs/examples/two_science_per_second) ([below](#in-game-2-sciences-for-9-hours)) | 1,220 | 230 × 237 | 7 h 55 min | 7 h 10 min | [details](docs/examples/two_science_per_second.json) |
| [Six science 10/s each from ore with productivity modules and beacons, 34 blocks](docs/examples/ten_science_beacons) (at the bottom of the page) | 959 + 956 beacons | 279 × 291 | 16 h 52 min (10 h 10 min, then resumed twice) | 15 h 19 min | [details](docs/examples/ten_science_beacons.json) |
| [Red + green science 2/s each with modules and beacons](docs/examples/beacons_red_green) ([below](#modules-and-beacons)) | 10–42 | 20 × 20 to 39 × 39 | 4–10 min | | [details](docs/examples/beacons_red_green/beacons_4.json) |

Each render next to the same blueprint built in game. Red + green was generated with belt sharing on
(`lane_sharing`, two items per belt, one per lane), chemical science with it off (one item per belt).

![Red and green science, render and in game](docs/examples/red_green_science_shared/side_by_side.png)

*Red and green science at 0.5/s each (15 × 15): iron and copper plates enter on the west edge, copper on the
left lane of a belt it shares with an item made inside. In the render, belts are coloured per chain and brown
dots are poles.*

![Chemical science, render and in game](docs/examples/chemical_science/side_by_side.png)

### In game: 2 science/s for 9 hours

![2 science/s factory, in game](docs/examples/two_science_per_second/in_game.jpg)

*All six science packs at 2/s each from ore, coal, stone, crude oil and water: 1,220 machines (834 electric
furnaces, 312 assemblers, 52 chemical plants, 22 oil refineries) in 64 blocks of at most 20 machines, 230 × 237 =
54,510 tiles. It ran for 9 hours in game, but measured it falls short: chemical science comes out at 1.62/s,
production at 1.87/s and utility at 1.18/s (see below).*

The search ran for 7 h 55 min on 10 threads (M5): 4 h 15 min for the blocks (about 4 minutes each), 2 h 12 min
for two extra shapes of every block, then 14 floorplans and compaction; the smallest factory came out of
compaction at 7 h 10 min. The blueprint has 21,508 entities: 8,798 belts, 6,162 undergrounds (2,772 of them
express, for weaving), 2,921 inserters, 884 poles and 187 splitters. It eats 222 iron ore, 159 copper ore, 43
stone and 27 coal per second, plus 427 crude oil and 683 water; most inputs enter on the west edge and the six
packs leave on the east edge.

Twice the rate of the 1/s factories below took 1.97 times the machines and 1.90 times the area of the 28-block
one: 44.7 tiles per machine against 46.4, so the factory of blocks does not lose density as it grows.

**What the game makes of it.** Built and measured in a headless game, with every input fed without limit and
every output taken at exactly its planned 2/s (as labs would; anything more backs up), automation, logistic
and military science hold 2/s, but after a 3 h warm-up chemical comes out at 1.62/s, production at 1.87/s and
utility at 1.18/s. Two causes:

- **Producers split between belt chains.** The router splits a net into belt chains and gave a machine a
  planned share on each. In the game a machine cannot steer its output: each inserter takes whenever its belt
  has room, and one that drops ahead of its chain's other producers fills their gaps first. In block 55 a gear
  assembler planned to send nearly all of its gears to the block's output sent a good part onto the block's own
  belt, where the gear assembler downstream of it then stood with full output; gears for engine units ran
  0.5/s short, and engine units with them. A pipe assembler in block 49, block 51's only pipe supply, was split
  the same way. The validator now models this (`SPLIT_OUTPUT`: each chain pulls what its consumers take
  running flat out, less what producers ahead of it bring, at most its inserters' share of the machine) and
  flags those layouts; the router keeps such a producer whole on one chain when the other chain's producers have
  spare speed, and otherwise drops its shares after its chains' other producers. Re-solving the flagged blocks
  gives a factory (221 x 254) in which chemical science holds 2/s. A chain may come up 8% short before it is an
  error; `"split_output_tolerance"` changes that (Py jobs, checked under flow control, use 0.25: a breeding farm's
  0.05/s of fish onto two belts failed a block of production science at every size).
- **Heavy oil for lubricant.** The heavy-oil crackers are meant to work only on oil lubricant leaves, through a
  circuit condition, but every blueprint wrote the condition's switch as `circuit_enable_disable`, and 2.0 reads
  `circuit_enabled`: in game the crackers ignored their condition, took the heavy oil, and lubricant ran at about
  60%, so electric engines, robot frames and utility science fell short. The blueprint now writes 2.0's key. The
  control also needed a storage tank, and the 2/s factory's oil block had no room for one; a wired pipe reads the
  same fill level and needs no room, so one of the oil's pipes is wired instead.

With both fixed (blocks 48, 49 and 55 re-solved, 221 x 254), taking exactly 2/s of each pack after a 3 h warm-up
gives chemical 2.00/s, utility 1.99/s and the three others 2/s, but production 1.81/s: one of block 53's three
electric-furnace assemblers stands with full output while production science waits for furnaces, not traced yet.
The factory shown here is the original run.

![2 science/s factory, render](docs/examples/two_science_per_second/best.jpg)

### Modules and beacons

![Red + green science 2/s each, without modules and with productivity modules and 4 beacons per machine, same scale](docs/examples/beacons_red_green/side_by_side.png)

*Red + green science at 2/s each, drawn at the same scale. Left: no modules, 25 assemblers in 29 × 29. Right:
four productivity modules in every assembler and up to 4 beacons per machine, 10 assemblers in 20 × 20 with half
the plates in. Dark green squares are beacons; machines in reach of one are green, with the number of beacons in
range in their bottom-right corner (each has as many as its own rate needs).*

The same job, red + green science at 2/s each, with four productivity-module-3 in every assembler (speed-module-3
where a recipe takes no productivity) and beacons of two speed-module-3. The beacon runs searched for 4 minutes,
the two without beacons for 10 (they have far more machines); every box is the smallest that routed, the next size
down failed on every try. Power counts assemblers and beacons only: average with each machine working the share
of time its rate needs, peak with every machine running flat out.

| Setup | Machines | Beacons placed | Box | Iron / copper in (per s) | Belts | Inserters | Power (avg / peak) |
|-------|---------:|---------------:|----:|-------------------------:|------:|----------:|-------------------:|
| [No modules](docs/examples/beacons_red_green/no_modules) | 25 | 0 | 29 × 29 | 15.0 / 5.0 | 298 | 86 | 8.9 / 9.7 MW |
| [Modules, no beacons](docs/examples/beacons_red_green/modules_only) | 42 | 0 | 39 × 39 | 8.27 / 2.52 | 542 | 129 | 57.8 / 66.4 MW |
| [Modules, 1 beacon per machine](docs/examples/beacons_red_green/beacons_1) | 13 | 4 | 23 × 23 | 8.27 / 2.52 | 128 | 42 | 20.5 / 32.0 MW |
| [Modules, 2 beacons per machine](docs/examples/beacons_red_green/beacons_2) | 11 | 7 | 22 × 22 | 8.27 / 2.52 | 143 | 38 | 19.3 / 30.9 MW |
| [Modules, 4 beacons per machine](docs/examples/beacons_red_green/beacons_4) | 10 | 9 | 20 × 20 | 8.27 / 2.52 | 112 | 34 | 19.6 / 30.3 MW |

- Productivity cuts the plates needed by about half, whatever the beacons.
- Productivity modules alone are the worst choice: they slow each machine to 40 %, so the block needs 42 machines,
  6.5 times the power and almost twice the area of the one without modules.
- Beacons win back the speed. Area shrinks by 37 %, 42 % and 52 % with 1, 2 and 4 beacons per machine, but each
  step adds less: 2.0 weakens every beacon to $1/\sqrt{n}$ when $n$ reach a machine, so $n$ beacons give $\sqrt{n}$
  times one. Power stays about the same from 1 to 4 beacons, since fewer machines offset the extra beacons.
- Fewer beacons are placed than machines × `per_machine`: machine counts are rounded up, so each machine gets only
  what its own rate needs (some none), and one beacon usually serves several machines. In renders, machines in
  reach of a beacon are green and show the number of beacons in range in their bottom-right corner.

## How to run

The optimizer is a Rust workspace (`crates/`). It builds with a recent stable Rust ([rustup](https://rustup.rs)) on
macOS, Linux and Windows. Two libraries are built from source on the way: HiGHS, the planner's linear program
solver, and LuaJIT, which runs the flow combinators' programs in the flow model. They need CMake, a C and C++
compiler and libclang (Debian/Ubuntu: `sudo apt-get install -y cmake g++ libclang-dev`; macOS: the Xcode command line
tools and `brew install cmake`). A third, SCIP, the planner's integer program solver, comes prebuilt: the build
downloads it (45 MB, from the SCIP project's GitHub releases) into `target/`, and the programs find it there, so after
`cargo clean` they need building again. It needs the Fortran runtime (Debian/Ubuntu: `sudo apt-get install -y
libgfortran5`; macOS: `brew install gcc`).

```sh
cargo build --release          # -j 2 to keep it to two cores
```

This puts four programs in `target/release/`:

| Program | What it does |
|---------|--------------|
| `fo` | the optimizer: runs of jobs phase by phase, the browser UI and its job queue, the diagnostic tools, community blueprints (`fo bp`), the game data export |
| `fo-check` | the in-game check: a layout built and run in a headless Factorio, judged against its plan ([below](#checking-a-layout-in-the-real-game)), and the tools that read a check |
| `flow-sim` | the flow model: a check's hours in minutes, without the game ([below](#the-flow-simulator-a-checks-hours-in-minutes)) |
| `plan-sim` | plan-level simulators and readings of a check ([below](#starting-a-deep-factory-and-controlling-its-flow)) |

Run them from the repository root: job files name their game data by paths such as `data/pyanodon.json`, and the
check takes its game mods from `mods/`. (`cargo run --release --bin fo -- <args>` builds and runs in one go.)

Or open the folder in a GitHub Codespace or in VS Code with the Dev Containers extension: `.devcontainer/` uses the
Rust image, installs CMake and libclang and builds everything on creation.

Run a job:

```sh
target/release/fo run tests/jobs/t3.json
```

[jobs/](jobs/README.md) has quick jobs that each test the whole chain (`jobs/smoke_red_science.json` takes about a
minute), handy builds, and bigger runs for Krastorio 2, Pyanodon and Space Age.

A run is a folder, `runs/<job> <time>/` (`--runs <dir>`, `--name <name>`), and a sequence of phases. Each phase
reads what the earlier ones wrote, can be started, stopped and run again on its own, and records the hashes of what
it read, so a phase whose inputs changed since shows as stale:

| Phase | What it does |
|-------|--------------|
| `plan` | the production plan: recipes, machine counts, nets and ports |
| `search` | a job that fits one box: place, route, power and validate, shrinking the box for as long as it has time |
| `split`, `blocks`, `reshape` | a [factory of blocks](#big-jobs-a-factory-of-blocks): the plan split into blocks, every block searched in turns, blocks far from their floorplan's shape searched again |
| `stitch`, `merge` | the blocks floorplanned and routed together (on command only), then neighbouring blocks merged where the factory gets smaller |
| `emit` | the run's outputs, from the best result |
| `sim` | the flow model on the emitted test copy, at a help level |
| `check` | the in-game check of the emitted test copy |

`fo run` runs the phases in order up to `emit`, printing their progress lines. A factory of blocks stops after its
block search: stitching runs on command only (`--until stitch` or `--until emit` to include it, or `fo phase <run>
stitch` later). `sim` and `check` run when asked (`fo phase <run> check --level L1c`). The other commands:

```sh
fo new <job.json>                         # a run folder for a job, without running anything
fo phase <run> <phase> [--limit S] [--until-stopped] [--threads N] [--fresh] [--level L] [--check-flags "..."]
fo status <run>                           # every phase and where it stands
fo log <run> [--follow] [--all]           # the run's progress lines
fo cmd <run> <phase|*> <text...>          # a command to the running phase, and its answer
fo serve                                  # the browser UI and its job queue
fo tuning [--job J]                       # every tuning knob with the value the job would use
fo calibrate <job>... [--budget S]        # refits the placer's q(k) table and the search's area factor
fo verify-kit <dir>                       # the in-game verification blueprints (docs/VERIFY.md)
fo test-copy <dir> [--job J]              # a layout's test copy again, with this version's harness
fo diag | recheck | sweep | fuzz | templates ...    # the diagnostic tools (`fo help <tool>`)
fo bp analyze | testcopy | benchmark | fetch ...    # community blueprints (docs/COMMUNITY_BENCHMARK.md)
fo export-data <out.json> [--mods a,b]    # the game data, exported from your Factorio
```

`--limit S` gives a phase S seconds (default: the job's time budget, shared out); `--until-stopped` lets a search
or block search go on until it is stopped; `--fresh` starts a phase afresh without what it saved (the block search
otherwise goes on from every block's saved layouts, the check from its checkpoint). `fo phase <run> blocks` again
gives the blocks more time; a changed job or plan makes the phases after it stale.

`sim` and `check` run at a help level: `--level L1` (default: the job's `checks.level`, else L0; the levels are
listed under [Py science campaign](#py-science-campaign)). `--check-flags "..."` gives the check's options on top of
the level's, in game seconds where they are times: `fo phase <run> sim --level L1 --check-flags "--measure 1000
--history-s 60"` runs L1 with its two hours' warm-up and 1000 s measured. The options are `fo-check`'s (below; a
unique start of a name does, as `--meas`); the browser UI shows every one of them as a box.

The run's outputs are in `emit/`:

| File | Contents |
|------|----------|
| `best_output_string.txt` | Blueprint string of the best layout |
| `best_blueprint.json` | The same blueprint as readable JSON |
| `test_output_string.txt` | The same blueprint with test feeds on its ports, for trying it in the editor or the in-game check |
| `test_feeds.txt` | Ports the test copy could not feed (`every port fed` when there are none) |
| `ports.json` | Where each input and output enters or leaves the block (tile, edge, item, rate) |
| `blocks.json`, `factory_notes.txt` | A factory of blocks: where each block is, and what the stitch said |
| `layout.json` | The layout as the browser UI draws it |
| `levels/` | Each help level's blueprints: the factory with the parts the check builds at that level (overflow exits, real voids, deciders, flow combinators), and its test copy (`levels.json` says what each holds) |

The plan is in `plan/plan.json`; a search's log in `search/log.txt` and every trial in `search/attempts.tsv`
(a factory's blocks: `blocks/block_<n>/`); every phase's progress lines in the run's `events.jsonl` (`fo log`).
No pictures are written: the browser UI draws every layout.

### The browser UI

```sh
fo serve            # then open the address it prints: http://localhost:8765, or the next free port (--port <n>)
```

`--runs <dir>` (default `runs`) is where its runs live, `--cores N` how many cores its queue keeps busy (default all).
The page is built into the program (`FO_UI_DIR=ui` reads `ui/` instead, so it can be edited while the server runs).

- **Runs**: every run with its phases and where each stands (done, running, failed, stale), started from the page
  with their options (a time limit, until stopped, threads, fresh, and for `sim` and `check` the help level and
  every option of the check, below) through the queue, and stopped. A running phase's live status streams in as it happens (a factory's
  block table, the search's boxes, the check's game hours and packs by hour), with its controls; commands typed
  there show whether they were received and applied, or refused and why. The log follows the run.
- **Phase details**: click a phase to open it in the main window (it follows the run while it works).
  - **Plan**: the planner's steps over time, each with its whole-machine cost (the plan's score), against the lower
    bound (the relaxed program: no plan costs less); each search of the integer program with its best plan and its
    own bound, so the gap between them shows what is left to find; the rounds with their recipes and machines; the
    plan's machines by recipe.
  - **Split**: the blocks the plan was cut into, each with its machines, and the items that link them.
  - **Blocks** (and Reshape): every block's layout as a thumbnail with its size, machines and state; click one to see
    it in full.
  - **Search, Stitch, Merge, Emit**: the phase's layout in full (the whole stitch, with its blocks outlined), with
    its numbers; **Sim** and **Check**: their verdicts and history.
  - **Settings…** (next to the run's name): the job's settings that later phases still read, changed between phases
    (see [Changing a run's settings](#changing-a-runs-settings)). It shows only what can still change; with "only
    what can change" off, the rest is shown locked, with the phase that read it. **Queue the rest** queues the phases
    not done yet, up to the block search (a factory of blocks) or the emit (one box).
- **Layouts** of every phase drawn to scale (drag to pan, wheel to zoom, hover for details): belts as belts with
  their tier, curves, undergrounds and splitters, and optionally the planned items moving on both lanes at belt
  speed; machines with their recipe, ports with item and rate, a factory's blocks outlined, validation errors marked.
  With Factorio installed the game's own icons are used (`FACTORIO_DATA` points elsewhere).
- **Verdicts**: the flow model's and the game's, each port's packs against its plan, packs by hour, the recipes
  short; each help level's blueprints to copy.
- **Starting `sim` or `check`**: pick the help level (the job's `checks.level` first, else L0) and every option of
  the check is a box, by group (run, warm start and loop starters, overflows and voids, flow control from real
  parts, script rules, feeding and meters, the game run itself), filled in with the level's values: its warm-up and
  measured time under Run, in game seconds with the hours beside them, the options it turns on marked with its name.
  Hover a box for its help. What differs from the level goes as flags on top of the level's (the line under the
  boxes shows them); boxes you changed stay when you pick another level, and "reset to the level" clears them. An
  option the level turns on cannot be turned off here (the level names the verdict): pick a level with less. For
  the sim, the options the flow model runs without are greyed out (the script rules, meters, feeding and robots of
  levels 2 to 5; the game run's own settings are left out), and a level whose own options include some says so:
  the model then builds its real parts, voids and starters only, so its verdict there is not the game's. (Which
  options the model runs is measured, not guessed: `MODEL_OPTIONS` in crates/fo-run/src/phases/sim.rs, kept honest
  by crates/fo-run/tests/model_options.rs.)
- **History** (with `checks.history_s`, or the history-s box when starting `sim` or `check`): the flow model's or the
  game's run over game time. Each output's rate against its plan, over a window of game time before each moment
  (1 min to 6 h, or any number of minutes typed under "other…"; never shorter than the samples are apart), with the
  warm-up marked; and every recipe's crafts as a share of its plan, by window, as a heat map (red below plan, grey at
  it, blue above; the 30 lowest over the measured part first, or all), with the numbers as a table. The heat map's
  columns cover whole sample spacings, one a pixel at most, so a short window over a long run gets wider columns
  (the chart says so). Record finer history (a smaller `history_s`) to look at shorter windows.
- **New run**: the repository's job files (`jobs/`, `docs/examples/`, `docs/community_benchmark/jobs/`), or a new job
  ("New job"), edited and checked in place; create the run, or create and start it. A form next to the JSON sets the
  main settings (game data, machines, targets, inputs and outputs with their edges, belts and inserters, search time
  and threads, a factory of blocks, the sushi loop, the checks after emit, power, fluids, beacons and modules), with
  the names of the job's
  game data to pick from. The two follow each other: a form change rewrites the JSON (settings the form has no field
  for stay; an emptied field goes, so its default applies), a JSON change fills the form. **Create and plan** runs
  only the plan, so the later phases' settings can be set from what it planned before they run.
- **Queue**: what runs and waits, with its core budget and time limits (a phase over its limit is stopped, then
  killed).
- **Results**: every layout's verdicts by help level, grouped by what the layouts make (`fo results` prints the same
  table; `--legacy solves` adds the Py campaign's old check folders).

The page only starts phases as separate processes and reads the run folders, so runs started from a terminal show up
too. The queue is kept in `<runs>/queue.json`: a restarted server shows what ran and watches the phases still
running.

**Stopping a phase.** A running phase's card (and the Live panel) has three buttons:

- **Stop** ends it at its next stopping point and keeps its best result: a search once its trials finish their
  current step, a block search after its current turns, the plan as soon as the integer program reaches its next LP
  or node (it keeps the best plan found by then;
  the plan is then balanced and laid out as usual, about 15 s after the stop on a Py science). `fo cmd <run> plan
  stop` does the same from a terminal.
- **Stop now** ends a block search without waiting for its turns (in the other phases it is the same as Stop).
- **Kill** ends the phase's process at once (well under a second), whatever it is doing. What the phase saved before
  stays (a phase run again keeps its previous result until it finishes), what it was doing is lost, and the phase can
  be started again straight away. The queue says "killed from the page after …".

A phase whose process ended some other way (the Activity Monitor or Task Manager, a crash, the server killed with it)
ends in the queue as "failed" at the server's next look, a second or so (at once when the server starts), and its
`running.json` is cleared, so it can be started again. Until 2026-12-06 this did not happen on macOS: such a phase
stayed "running" for good and could not be started again. With an older build, pull, rebuild and restart `fo serve`,
and the stuck phase frees itself.

### Changing a run's settings

A run's `job.json` can change after a phase as long as nothing a phase that ran read changes: the later phases read
the new settings, and the phases that ran stay done. The page's **Settings…** does this (it locks what it cannot
change, and says which phase read it); so does editing `job.json` by hand, where a phase whose settings changed shows
stale. What each phase reads:

| Phase | Reads |
|-------|-------|
| plan | the job without `search`, `blocks`, `checks`, `box` and the rules below |
| split | `blocks` (but not its effort or stitch settings), `reserved`, `search.seed`, `box.aspect` |
| search | `box`, the rules |
| blocks, reshape | the rules |
| stitch, merge | the rules, `blocks.stitch`, `compact`, `wire_blocks`, `repack`, `merge`, `merge_max_machines` |

The rules are `engine`, `score`, `power`, `fluids`, `tricks`, `weave_tier`, `lane_sharing`, `test_mode`,
`forbidden_tiles` and `forbidden_places`. The effort settings change how long and how hard a phase looks, not what
it looks for, so they change any time (a running phase reads them when it starts): `search.time_budget_s`,
`threads`, `seeds_per_size`, `verbose`, `stop_after`; `blocks.lanes`, `park_after`, `restitch_share`, `refine_s`,
`compact_s`, `shape_variant_s`, `block_time_share`, `template_share`, `floorplan_tries`, `repack_share`,
`merge_share`; and `checks`. To change a setting a phase that ran read, edit `job.json` by hand and run that phase
again (`fo phase <run> <phase>`): it and the phases after it show stale until they run again. A new run is often
simpler.

### Watching and steering a factory run

A factory of blocks first gives every block one layout, then keeps shrinking blocks in turns until the time budget is
spent or it is stopped. Search time is shared fairly: the row with the least time for its weight goes next, weight 2
for blocks that set the factory's width or height (shrinking any other cannot shrink the factory), 1 for the others,
a fifth of that for parked rows. A block is parked after `park_after` turns without improving. Shape variants have
rows of their own (`3 x0.6`). The page's Live panel shows the block table: threads on each block, its first and
current size, turns, the time since it last got smaller, the time spent, its state.

Commands go to the running block search from the page, or from a terminal:

```sh
fo cmd <run> blocks "limit +600"
```

`stop` (after the current turns), `stop now`, `pause`, `resume`, `limit +600`, `limit -300`, `limit 3600` (seconds
from the start), `limit none`, `focus 3` (every thread on block 3 until `focus off`), `skip 3`, `unskip 3`,
`lanes 2` (`3:1` is block 3's first shape variant). Each is answered: applied, or refused with the reason. When the
time is up, focus, pause and skip end for blocks that still have no layout, so the search always finishes. Then
`fo phase <run> stitch` stitches the blocks (`fo phase <run> emit` writes the factory's blueprints from it).

Each block's search writes its lines and trials to `blocks/block_<n>/` (`log.txt`, `attempts.tsv`).

## Job config

Unknown keys are an error. Everything except `targets` has a default.

```json
{
  "targets": [{ "name": "electronic-circuit", "amount": 2.0 }],
  "machine": "assembling-machine-3",
  "machines": ["assembling-machine-3", "electric-furnace", "chemical-plant", "oil-refinery", "centrifuge"],
  "belt_tier": "fast",
  "weave_tier": "auto",
  "lane_sharing": false,
  "inserters": { "allowed": ["inserter", "long-handed-inserter", "fast-inserter"], "belt_pickup_derate": 0.7 },
  "research": { "inserter_capacity": 0, "productivity": { "steel-plate": 0.2 } },
  "raw_resources": null,
  "sources": [
    { "name": "iron-plate", "edge": "west", "from": 0, "to": 20 },
    { "name": "copper-plate", "x": -1, "y": 12 },
    { "name": "crude-oil", "edge": "south" }
  ],
  "outputs": [{ "name": "electronic-circuit", "edge": "east" }],
  "box": { "aspect": 1.0, "fixed_width": null, "start_size": null, "max_size": 80 },
  "sinks": { "mode": "port" },
  "fluids": { "mode": "pipes" },
  "power": { "mode": "set-cover", "pole": "medium-electric-pole", "allow_outside_ring": true },
  "beacons": { "mode": "lattice", "beacon": "beacon", "modules": ["speed-module-3", "speed-module-3"], "per_machine": 2,
               "machine_modules": ["productivity-module-3", "productivity-module-3", "productivity-module-3", "productivity-module-3"],
               "fallback_module": "speed-module-3", "recipes": null, "pitch": null,
               "quality": "normal", "module_quality": "normal" },
  "search": { "time_budget_s": 300, "seeds_per_size": 3, "threads": 4, "seed": 12345, "verbose": true, "stop_after": 0 },
  "score": { "belt": 0.3, "underground": 1.0, "inserter": 0.2 },
  "test_mode": false,
  "templates": true,
  "blocks": { "max_machines": 120, "size_by": "weight", "overflow_cost": 1.0, "hard_max": 1.5,
              "lanes": null, "park_after": 4, "restitch_share": 0.03,
              "split_at": ["iron-plate", "copper-plate"], "corridor": 4,
              "link_belt_share": 0.9, "belt_weight": 0.0, "fluid_weight": 0.75, "split_at_weight": 0.1, "block_time_share": 0.9,
              "link_cost": 1.0, "fluid_link_cost": 3.0, "block_cost": 4.0, "aspect_weight": 0.5, "wire_weight": 2.0,
              "pass_through": false, "lane_pairs": true, "rotate": true, "floorplan_tries": 3,
              "compact_s": null, "shape_variants": [], "shape_variant_s": null,
              "compact": true, "repack": false, "repack_share": 0.25, "merge": false, "merge_share": 0.3,
              "templates": true, "template_share": 0.25, "template_ingredients": 4, "template_min_machines": 4, "template_columns": 1,
              "shared_outputs": false },
  "reserved": [{ "w": 10, "h": 8, "corner": "south-east" }],
  "ports_on_ring": true,
  "marker_tile": "hazard-concrete-left",
  "recycling": { "mode": "off", "void_items": [] },
  "mixed_outputs": [{ "items": ["solid-fuel", "stone", "ice"], "edge": "south" }],
  "heat": { "mode": "off", "edge": "any", "poles": false, "ports": 4 },
  "tuning": { "route": { "p_mult": 1.1 }, "place": { "beta2": 1.0 } }
}
```

- Amounts are items (or fluid units) per second. Anything listed in `sources` enters the block at a port (a
  fixed tile, an edge segment, or `"edge": "any"`); everything else is made inside from ores, crude oil and
  water, which enter at ports anywhere on the edge. A port one tile wide carries one belt, which branches with
  splitters to all its consumers; give a busy input a few tiles of edge so it can enter on several belts.
  Fluid ports may touch: the generator starts them with pipe-to-ground, which you feed through its open side.
- `search.stop_after`: stop once this many valid layouts are found instead of using all of `time_budget_s`; `1`
  takes the first valid layout, good for checking that a job works at all. A factory of blocks then ends its block
  search `blocks.refine_s` (60 s) after every block has a first layout. `0` (default) uses the whole budget. Seeds
  run in parallel, so a few more may land in the same round. The phase says so when it starts; a phase started with a
  time limit or until stopped ignores it.
- Products and surplus by-products leave through output ports (`outputs` pins their edge; otherwise the
  generator picks one and reports it in `ports.json`). `"sinks": {"mode": "chest"}` puts products into chests
  instead, as in v1.
- `blocks.local_sinks` (items/s, off by default): a by-product the whole factory makes less of than this (an item,
  not a target) ends in a chest beside its block instead of running through the corridors to the factory's edge.
  Its port belt ends just outside the block, where an inserter puts what arrives into `blocks.local_sink_chest`
  (default `steel-chest`; an active provider chest lets bots carry it off). A by-product the factory also uses still
  passes its users first: only what gets past the last of them goes in. A port on a side its block keeps to the
  factory's edge moves to another side, and two items sharing a belt go local together or not at all. `ports.json`
  marks these outputs `"local": true` (edge `inside`); the test copy makes the chests infinity chests and the
  in-game check counts what arrives. Py production science with 0.1: 312 of 332 item outputs end in chests, the
  factory is 896 x 809 instead of 932 x 835, and the final stitch took 515 s instead of 757. In a real game a full
  chest backs its belt up like any full output, so empty them now and then (a steel chest holds 48 stacks: hours
  at these rates). A fluid does the same where the game data has a building that destroys it (Py's sinkhole for
  liquids, exhaust pipe for gases): past its port pipe an overflow valve (the block's own users keep what they need:
  it lets out only above 80% full), then that building, turned to take from it (fluids the program renamed,
  `steam#250` and other temperatures, too: the buildings take a fluid at any temperature). The test copy holds such a port at most half full
  with an infinity pipe instead, as for an overflow at the edge. Where no void fits beside a port (rare), the port is
  left a dead end and a note says so.
- `sinks.burn` (a list of items, `["*"]` for every item; off by default): surplus items are destroyed inside the
  factory instead of leaving it, where the game data has a building for that (Py's burner turns any item into a fifth
  of an ash). A named item may not leave as a by-product; what is left over of it goes to a burner planned like any
  other machine, with its fuel by belt and its ash to whoever uses ash, or burned in turn. A raw resource made as a
  by-product (`stone#byproduct`) is burned under its own name. Py has no burner recipe for items that are fuel
  (coal dust, logs, carbon black: they burn as the burner's fuel) or for filled barrels, so those still leave. Py
  logistic science with `["*"]`: 31 burners for 2,700 items an hour, 352 machines instead of 325, and one item port
  left on the factory's edge besides the pack's. With `blocks.local_sinks` for the fluids, nothing the plan knows of
  leaves the factory unplanned; what a machine makes beyond its plan in a game still needs somewhere to go (see the
  check's `--relief-exits`).
- `blocks.bot_links` (items/s, off by default): a small item between two blocks goes by logistic robots instead of
  a belt through the corridors (Py production science: 444 of its 636 links between blocks carry under 0.1/s). The
  sending block's port belt ends in an inserter into `blocks.bot_provider_chest` (default `passive-provider-chest`),
  the receiving block's port starts at a `blocks.bot_requester_chest` (default `requester-chest`, asking for ten
  minutes' worth, at least 10) and an inserter. Roboports go over all those chests as one network (each chest within
  a roboport's logistic area, the roboports joined along free corridor spots); the robots go in by hand (the in-game
  check puts 20 in each roboport, `--robots N`). `ports.json` lists the chests under `bots`, and flow control (check
  and mod, through the blueprint's tags) counts each item's provider and requester belts as one, so pull still reaches the
  makers behind a provider, and a requester holding less than its request counts as demand. Each provider chest may
  fill `blocks.bot_provider_slots` slots (default 2, its inventory bar; null: all): robots carry only what requesters
  ask for, and an unlimited provider took everything its makers sent. On a large factory raise `bot_links` until
  the belt links fit the corridors (Py utility science: at 0.1/s, 819 belt links between 59 blocks never routed; at
  1/s, 374).
- `blocks.overflow_after_stacks` (2; with `bot_links` and `local_sinks`): a machine's inserter toward its block's
  overflow chest works only once the robot network holds more than so many stacks of the item (a logistic condition),
  where the item has another way out of the machine. Without it the overflow's belt takes half of what a slow machine
  makes until it is full: hours of a craft-an-hour item. `blocks.provider_until_stacks` (off unless set; 2 in the Py
  runs): its inserter toward a provider chest works only while the network holds at most so many stacks, where the
  machine also feeds a user itself. Without it the two exits share half and half and the user beside the maker runs
  short while the chest fills. See `docs/NIGHT_LOG_2026-11-15.md`.
- `blocks.stitch` (`"router"`, the default, or `"global"`): how the corridors between blocks are routed. `"global"`
  first routes every corridor link on a coarse grid of 4 x 4 tile cells and widens the corridors wherever more links
  must pass than there are rows, before any fine routing; the fine router then keeps each link near its coarse
  route, and with 24 belt links or more routes them in groups side by side (the job's threads shared among the
  floorplans routing at once), then routes the links that clashed, and the pipes, around the others. See
  `docs/STITCH_REWRITE.md`.
- Oil cracking takes only what is left over: wherever heavy (light) oil is cracked and something else also uses it
  (lubricant, or oil leaving the block), one of that oil's pipes gets a red wire to the cracking plants, which work
  only while that pipe is more than half full (`fluids.surplus_only`, recipe -> fluid, `{}` turns it off;
  `fluids.surplus_level`). Machine counts are rounded up, so uncontrolled crackers run faster than the plan needs,
  starve lubricant and fill the petroleum pipes until the refineries stop. A wired pipe reads its own share of the
  fluid, which follows the fill level of the whole pipe network (50 in a line of 10 pipes or of 40 half full), so
  the threshold does not depend on pipe length, and nothing needs room (a storage tank, which reads the same, did
  not fit in the 2/s factory's packed oil block).
- `beacons` (optional) adds modules and beacons, placed much like electricity poles. `machine_modules` go in every
  electric machine's own slots; one the recipe refuses (productivity on belts, inserters…) becomes `fallback_module`,
  or the slot stays empty. Machines of `recipes` (default: every one that takes beacon effects) are planned with
  `per_machine` beacons of `modules`, using the 2.0 rules: speed × max(0.2, 1 + Σ machine modules + 1.5 · √n · Σ one
  beacon's modules), productivity from the machine's own modules, so the plan needs fewer machines and less input.
  Because machine counts are rounded up, many machines need fewer beacons than planned; each needs only enough
  for its own rate. In `"lattice"` mode (default) rows of beacon spots are kept free before placement, like the
  pole lattice (every `pitch` tiles, by default room for a row of machines on each side, or one row between two
  beacon rows when `per_machine` is above 4), and the placer pulls machines next to them; after routing, beacons
  that serve nobody go and machines still short get beacons on free tiles. `"set-cover"` places them only after
  routing (rerouting around machines left short, falling back to the lattice). Beacons are powered, the validator
  counts the beacons in range of every machine, and the blueprint requests the modules into their slots.
- **Quality of the buildings.** `quality` is the crafting machines' quality (a legendary assembler 3 crafts at
  3.125), `beacons.quality` the beacons' (distribution effectivity 1.5 + 0.2 a level, 2.5 legendary) and
  `beacons.module_quality` every module's (bonuses × (1 + 0.3 · level), ×2.5 legendary; penalties as they are).
  The plan counts machines with them, and the blueprint asks for machines, beacons and modules of that quality;
  machines still craft normal items (recipe quality normal). The module rule is marked VERIFY (v27).
- Fluids are routed in pipes and pipe-to-ground (`"fluids": {"mode": "infinity-pipe"}` puts an infinity pipe on
  every fluid connection instead, `"manual"` leaves the connection tiles free).
- `box.max_size` caps the box (the side of a square of the box's area): the search starts there and, if it
  fails, keeps trying new seeds at that size instead of growing. `box.start_size` sets where it starts
  (default: `max_size`, else twice the estimate from machine area). Either way it then shrinks the box.
- `weave_tier` is the second underground tier that may cross under the main tier's undergrounds ("auto":
  express under fast belts; "none" turns weaving off). A belt chain weaves only while its flow (each item's, on
  a lane pair) fits one lane of the weaving tier (`route.weave_belt_share`): nothing keeps both lanes evenly
  loaded, and a 40/s cable chain woven through express undergrounds carried 26/s on one 22.5/s lane.
  `lane_sharing: true` lets two items share a belt, one
  per lane (opt-in until the drop-lane facts are checked in game, see docs/VERIFY.md).
- `belt_stack_size` (Space Age, 1–4, default 1: off) stacks items on belts: every inserter dropping onto a belt is a
  stack inserter and items coming in are taken as stacked, so a belt carries that many times its items (a lane
  is counted in slots: a stack takes one, an item another inserter dropped takes one alone). See
  [Belt stacking](#belt-stacking).
- `spoilage.mode` (Gleba, "off" or "drain", default off) drains what spoils at belt ends and keeps machines from
  clogging with it; see [Gleba: spoilage](#gleba-spoilage).
- `quality_production` makes items of a better quality (targets like `"iron-gear-wheel@legendary"`), with quality
  modules and recyclers; see [Quality production](#quality-production).
- `research.inserter_capacity` (0–7) sets inserter hand sizes; `machines` picks one machine per recipe category.
- `research.productivity` adds research productivity per recipe on top of the machine's own (+50% in a foundry,
  electromagnetic plant or biochamber), capped at the recipe's maximum. Rates and machine counts follow from it.
- `raw_resources` lists what may enter without a listed source. By default that is ores, stone, coal, wood, crude
  oil, water and fish; `[]` means only `sources` enter (a space platform).
- `reserved` keeps empty areas for building by hand later: `w` × `h` at a `corner` (`north-west`, `north-east`,
  `south-west`, `south-east`; by default the corners in turn) or at a fixed `x`, `y`. Nothing is placed there,
  the box grows to fit, and the border is marked. In a factory of blocks they sit east of the blocks.
- `ports_on_ring` (default on) moves every input and output one tile out of the box, onto the ring around it,
  so ports stand out. `marker_tile` is the floor tile drawn around blocks and reserved areas in the blueprint
  (`"none"` for no tiles, e.g. on a space platform, where concrete cannot be placed).
- Every best layout also comes as a **test copy**, `test_output_string.txt`: the same blueprint, unchanged
  inside the box, with a feed on every port. An item input gets a loader pointing at its belt with an infinity
  chest of that item behind it, an item output a loader into a void infinity chest, and a fluid port an infinity
  pipe (a drain for outputs). Each feed runs straight out from its port, so ports side by side all fit. Paste it
  in the editor (`/editor`; loaders and infinity chests are editor items), add power (an
  electric-energy-interface), and it runs at once; production statistics (P) show the output rates. A belt
  carrying two items, one per lane, gets the inserter feeder of `test_mode` instead, where there is room.
  `test_feeds.txt` lists any port that got no feed.
- `test_mode` builds the feeds into the search instead: inputs from infinity chests with inserters, outputs into
  void chests, ports spaced out so every feeder fits. The layout differs from the real one; the test copy above
  is usually what you want.
- `templates` (on by default): a job of one recipe whose machines a ready-made column holds (see
  [Templates](#templates-ready-made-columns)) starts with that column as its best layout, and the search then tries
  smaller boxes only, so it never ends with a larger layout than the column. Not with `test_mode`, `reserved`,
  `forbidden_tiles` or a fixed box width or height.
- `tricks` toggles individual techniques (I1–I13, B1–B14, F1, F2, P1, P2, H1); v1 ones are on by default. B14, on by
  default, is the dead-end splitter pickup: a splitter on a belt whose second half leads nowhere, so an inserter
  beside the belt picks from that half (or a splitter at the end of a belt, picked from on both halves, up to five
  inserters). It lets a chain serve a consumer without running past its access tile; `route.stub_cost` prices it on
  top of `route.splitter_cost`. On chemical science at 37 x 37 it routed 2 of 6 seeds against 0 of 6 without it, at
  38 x 38 6 of 6 against 3 of 6.
- `recycling`, `mixed_outputs` and `heat`: see [Space Age](#space-age).
- `sushi`: low-rate items on one belt loop, see [Sushi loop](#sushi-loop-low-rate-items-on-one-belt).
- `checks`: what runs after every emit, see [Checks after emit](#checks-after-emit).
- The old CP-SAT fields (`forbidden_places`, source `force`) are still accepted so old job files load, but do nothing.

### Checks after emit

```json
"checks": { "sim": true, "game": false, "level": "L0", "history_s": 60 }
```

After every emit (from the browser UI's queue, or `fo run`), the flow model (`sim`, minutes) and the game check
(`game`, hours of real time; only where Factorio is found, see [Checking a layout in the real game](#checking-a-layout-in-the-real-game))
run at `level` (L5 to L0). With `history_s` each records, every that many game seconds, the crafts so far by recipe
and what each output took so far, into `sim/series.json` or `check/series.json`, which the UI's History panel draws
(the game check's flag for it is `--history-s`). The section's level and history also apply when `sim` or `check` is
started without its own. Defaults: `sim` on, `game` off, L0, no history.

### Sushi loop: low-rate items on one belt

```json
"sushi": { "max_rate": 0.01 }
```

Items the block both makes and uses up, each made at fewer than `max_rate` per second, share one belt that runs in
a loop instead of getting a belt each (Py logistic science: 58 of its 121 item belts carry under 0.01/s). The loop
passes every machine that makes one of them (each puts its item on with one inserter), then every machine that uses
some (each takes its own with one inserter, filtered to them), and runs back into its own start. Each maker's
inserter works only while the whole loop holds fewer than a few of its item. A belt of the loop reads all of it
("read entire belt") on a green wire to the makers' inserters near it, and each has the condition item < N: what its
users take in two laps, at least 2. A long loop is mostly undergrounds, which take no wire, so it gets as many readers
as its makers need, each on a network of its own. So nothing is lost into a chest, nothing piles up at an end, and no item can fill the
loop and shut the others out. A user's inserter waits for its own items among the others, so it is picked for three
times its rate.

Not on it: targets, fluids, what comes in or leaves (a by-product's surplus too), mixed outputs, ring carriers,
catalysts, and what spoils or is recycled. A machine puts at most one item on it, since its inserter has one gate (the
rarest item wins). The validator checks that the loop is closed, that every maker is gated by a belt of the loop, and
that every user picks up downstream of every maker of its items. There is one loop per box or block. In a factory of
blocks the split sees every item on its own, then each block puts on its loop the items that only its machines make
and use; items that cross blocks keep their own belts (the plan and split phases say which went where). On
`tests/jobs/t3.json` with `max_rate` 0.6 (circuits, inserters and transport belts on the loop) the flow model makes
both sciences at 100%. Py science 1 at `max_rate` 0.05 (12 items: agar, cellulose, the petri dishes, flask, latex,
stopper, ...) stitched to 65 x 65 and makes 100% in the flow model at L0, as it does without the loop at the same size,
but with 178 belts and undergrounds against 115: one loop past all 24 makers and users is longer than their short
belts were. Not yet checked in game.

### Big jobs: a factory of blocks

With a `blocks` section, a job with more than `max_machines` machines is built as several blocks connected by
belts and pipes, in one blueprint:

1. **Split.** The whole job is planned once, so every rate is exact, then its machines are divided into blocks.
   `max_machines` is a target, not a cap: machines count by how hard they are to connect (half their belt
   inserters plus 0.75 per pipe connection, at least 1, so a furnace with one input and one output counts 1 and a
   many-input assembler 2–3), and a block aims at `max_machines` machines of a typical recipe. It may grow past
   that at a price (`overflow_cost` ports for 20 % over, growing with the square) but never past `hard_max` times
   it. Simple blocks such as smelting columns grow, mixed ones stay about as they were, and each block's share of
   the search time follows its weight. `belt_weight` (default 0) adds that much weight per belt's worth of items a
   machine takes or makes, for blocks of machines that fill belts (foundries casting cable); on a ten-science job
   with foundries 1 to 2 changed the cable blocks little (6 foundries and 9 assemblers to 5 and 8), since the
   typical recipe gets heavier too. `fluid_weight` (default 0.75) is what each fluid a machine takes or makes
   weighs; pipes need more room than belts (no two fluids may touch), and a higher value makes blocks of many fluid
   machines smaller (Py's animal farms with three fluid inputs side by side). `"size_by": "machines"` keeps the old hard cap of `max_machines`
   machines. The split pays for what it cuts: every item a block makes more or less of than it uses
   is a port on that block and a belt (or pipe) through the corridors, so it costs `link_cost` per belt
   (`fluid_link_cost` per pipe port), plus a little per belt's worth of rate, plus `block_cost` per block.
   Items in `split_at` cost `split_at_weight` times as much (plates are natural cut points). A greedy merge of
   same-recipe groups gives a first split; simulated annealing then moves single machines, swaps two, and moves
   whole recipe groups between blocks. `factory.txt` reports the ports of the split against the greedy one.
   Machines joined by pipes may end up in different blocks: oil processing no longer has to be one block.
   Machine counts are rounded up, so most machines have room to spare; a linear program then lets machines of
   one recipe in different blocks run at different rates (within their crafting speed and planned inserters) so
   each block makes what it uses, instead of trading slivers like 0.06 cable/s on a belt of their own. The split
   kept is the one (greedy or annealed) that is cheapest after this; `plan_rebalanced.json` has its rates.
   Two fixes follow on the links. A link of a few hundredths of a belt (under 3 %) from a supplier whose output
   goes mostly elsewhere moves to the consumer's largest other supplier, if that one has the spare at full speed:
   in game a hungry consumer takes whatever the machines feeding its belt make, so a sliver belt drained half a
   furnace column (on the 2/s six-science split six such links go). And a block gets the machines its output
   belts need: every belt an item leaves on is fed by whole machines (a machine dropping on two belts counts as
   two halves), so a block whose machines cannot cover its belts (5 circuit assemblers for 19.36, 19.93 and
   3.51/s) gets copies of the producer, and the block's machines of that recipe share the work.
2. **Plan the floorplan.** The blocks, with shapes estimated from their machines' area, are arranged by
   simulated annealing over sequence pairs: any arrangement, not just rows. It minimises the factory's area,
   its distance from the job's `box.aspect` (`aspect_weight`), and the length of the belts between blocks
   (`wire_weight` per tile, to the factory's edge for inputs and outputs). This plan decides each block's shape
   and which side of the block each port goes on: towards the block it trades with, or towards the edge the job
   gives the item. A block that ends up on an allowed edge (`"any"`, or a whole side) takes that input or output
   straight through it; the others run through the corridors to the edge.
3. **Blocks.** Every belt between two blocks is a link with an exact rate (at most `link_belt_share` of a belt).
   With `pass_through`, what one supplier (a block, or the factory edge for raw inputs) sends to several blocks
   passes through them in a chain: the nearest block keeps its share and passes the rest on to the next, as long
   as the chain fits one belt and each next block is nearer the chain's end than the supplier. It is off by
   default: on six science the belts passing through made blocks bigger than the corridor belts they saved.
   Two items going between the same two blocks that each fit a lane share one belt (`lane_pairs`): the consumer
   takes them on one input belt, and next to the supplier their belts side-load onto it from either side.
   Every fluid traded between blocks gets one pipe tree through the corridors joining one port on each block
   that makes or uses it (and the factory edge, if it enters or leaves there), so any number of blocks can share
   a fluid. Each block is generated on its own, at its planned aspect. Blocks are searched in turns on `lanes`
   lanes side by side (default half of `search.threads`, sharing the threads): one layout each first, then a box
   size at a time from each block's best layout, blocks that set the factory's size getting twice the share, until the time for
   blocks is up (`block_time_share` of the budget, less repack and merge time; the final factory runs after it)
   or the run is stopped. A
   preview factory is stitched as soon as every block has a layout and again whenever their total area has
   dropped by `restitch_share` (see [watching and steering a factory run](#watching-and-steering-a-factory-run)).
4. **Floorplan and stitch.** The finished blocks are arranged again with their real sizes and port positions, each
   block turned in whichever quarter turn packs best (`rotate`; its ports turn with it),
   keeping free space around each block for the corridors (half a `corridor` plus room for that side's ports;
   none on a side whose ports leave the factory straight out, which must stay on the factory's edge). The belts
   and pipes are routed through the corridors. Where routing fails, the block sides near the trouble get more
   room and it tries again; once it routes, lines of corridor that stayed empty are given back, the blocks are
   rearranged with the corridors as measured, and single corridor lines are squeezed out one block side at a time
   while it still routes (for the stitching share of the time budget). This is done from `floorplan_tries`
   different floorplans and the smallest valid factory wins. Poles cover the whole factory and
   the result is validated end to end against the full plan. A pipe port right beside another fluid's pipe is
   left through a pipe-to-ground pair.

   Stitch time grows fast with the traffic between blocks, and widening near the trouble costs a whole routing each
   time (up to half an hour on a big factory). For Py's big sciences, start wide: Py science 3 (681 machines, 953
   ports between blocks, 60 a block) never stitched with corridors of 12 (1,300 to 3,200 conflicts after half an hour)
   and routed at the first try with `"corridor": 20` (612 x 653). The preview stitch took 44 s with 12 blocks
   (logistic), 64 s with 15, 5 minutes with 18 (chemical), and over 27 minutes, without routing, from 24 blocks up
   with corridors of 12. Bigger blocks mean fewer of them, but a block of 70 Py machines with many fluids did not
   route at any size: around 30 machines a block (`max_machines` 30 to 32, `fluid_weight` 1.5) is what worked.
5. Rows and columns that only straight belts, straight pipes or underground spans cross are removed
   (`compact`, on by default; the factory is validated again, and kept as stitched if that ever fails).
   Compaction then continues for `compact_s` seconds (`--compact=<s>` on the command line). By default it is the
   stitching share of the budget plus whatever the block search left of its own share (ended early: done, stopped,
   or its limit lowered from the page), so the two together take `search.time_budget_s`; the stitch's start dialog
   shows how long and why, and a limit there, or "until stopped", overrides it. Wherever every longest chain of blocks across the factory can lose a padding line, it
   does, as long as the corridors still route; when that stalls, the blocks are floorplanned again from where they
   are with a fresh seed and a lighter price on belt length. Every smaller valid factory is saved on the way.
   With `shape_variants` (e.g. `[0.6, 1.7]`) each block is also searched at its aspect times those factors, as
   rows of their own in the same rotation and at the same priority as their block (only first layouts go to the
   blocks first, so the preview is not held up), and previews and the final floorplan pick the shapes that pack
   best. `shape_variant_s` caps the search time a variant gets at that priority; after it, the variant is parked
   (a fifth of the share; no cap when not set, so each shape of a block gets an equal share).
6. With `repack`, a floorplan of the blocks' real areas with free shapes says which shape each block should have;
   blocks far from it are searched again at that aspect, and the floorplan then picks, per block, the layout that
   packs best. Kept if the factory gets smaller.
7. With `merge`, until the time budget runs out, two neighbouring blocks become one block, searched starting from
   their placements as they lie in the factory. Pairs that trade with each other or share recipes go first,
   lightest first, each searched for about one and a half times what its two blocks had. A full compaction takes
   minutes, so each merge is judged after a short one against the factory after the same short one; merges that
   win are kept and built on, and the result is compacted fully at the end and kept if it beats the best factory
   (a merged block weighs at most 2.5 times the target, or has at most `merge_max_machines` machines with
   `size_by` machines, default twice `max_machines`).

8. **Templates.** With `templates` (on by default) a block of one recipe of machines (any size) with one to four
   solid ingredients and one product (smelting, gears, science packs, engines…) is also offered as a ready-made
   column, next to whatever the search finds; the floorplan picks the layout that packs best, so nothing is forced
   (see [Templates](#templates-ready-made-columns)). The split keeps such recipes in blocks of their own (those with
   at most `template_ingredients` ingredients and at least `template_min_machines` machines), each within what one
   column's belts carry, and their search gets `template_share` of its share of the time, since the template is a
   layout already.
9. **Shared outputs (experimental, off).** With `shared_outputs` the links of one item leaving a block on one side
   share one output port (two or three links, up to a belt's worth): the block has fewer ports to reach, and in the
   corridors a short belt from the port leads to splitters that give each link its own belt. Small factories route
   and validate with it (`FactoryTest`); on six science (28 blocks) it found no valid factory yet: the splitters and
   their belt sit where the corridors are narrowest and wall off a consumer's port. Kept for further work.

Inputs and outputs take the edges in `sources` and `outputs`, belts and pipes alike, as for a single block, with
`from` and `to` counting tiles of the factory as stitched. Factory jobs take edges only, not `x` and `y`.
Reserved areas are placed by the floorplan in their corners. `rows` is ignored now (old job files still load).

Every smaller valid factory is saved as it is found, so stopping the run early keeps the best so far.

A factory run keeps the split in `split/`, each block's search in `blocks/block_<n>/` and each stitch in `stitch/`; its
outputs (`best_output_string.txt`, the test copy `test_output_string.txt`, `ports.json`, `blocks.json` with where each
block is, and `factory_notes.txt` with what the stitch said) are written to `emit/`.

#### Templates: ready-made columns

A block of one recipe whose machines take one to four solid ingredients (fuel counts) and make one product gets a
ready-made column, whatever the machine's size (2x2 furnaces to 5x5). Machines stand in two columns (or one), a
machine's height apart, with belts down the middle, in one of three styles (mw: the machine's width):

```
narrow (2 mw + 4):  |machine|in, out, pole|A|B|in, out, pole|machine|
split  (2 mw + 7):  |B1|out|machine|in|A|in|machine|out|B2|
wide   (2 mw + 8):  |B1|out|machine|in, in|A1|A2|in, in|machine|out|B2|
```

Narrow, for one or two ingredients: belt A carries the ingredients down the middle (two of them a lane each), belt B
the product. On each side one inserter stands next to the belt it serves and a long-handed one reaches across to the
other (left: short from A, long onto B; right: long from A, short onto B), and the third tile is free for a pole.
Twenty electric furnaces take 30 x 10 = 300 tiles, against 441–484 for the searched smelting blocks of the 2/s
factory; eight assembler 3s of red science 13 x 10.

Split, also for one or two ingredients (a classic smelting column): A down the middle, each machine putting its
product out of its other side onto an outer belt (a lane of it). Short inserters only, so it takes machines that
outrun long-handed inserters, or jobs that allow none; and small machines, whose sides have no room for a pole next
to two inserters (twenty stone furnaces, ore and coal a lane each: 22 x 11).

Wide, for three or four ingredients (or two that each need more than a lane): two ingredient belts down the middle
carry up to four items; each machine takes from the nearer with short inserters and from the farther with
long-handed ones, and puts its product out of its other side onto an outer belt. A2 may run the other way to A1, so
each has a header end of its own for its junction. Four engine units take 9 x 14, eight flying robot frames 14 x 17,
four electromagnetic plants of advanced circuits 16 x 19.

A machine gets as many inserters from a belt as its rates need (bulk inserters on a 4x4 electromagnetic plant, two
fast inserters on a fast assembler) as long as they fit along its side, the cheapest that do; the side's other tiles
take poles, and a machine whose sides keep no tile for one gets a row more. Each belt carries what its machines need
of an item (a lane of it, two items to a belt), and each side's machines put no more on their product lane than it
holds.

When one column's belts would overflow, two stand side by side (a double column), sharing their outer product belt,
or the beacons between them: thirty-two red science assemblers on basic belts take 20 x 28 as two narrow columns,
where one wide column would be 14 x 50. A double column needs ports that divide between its columns: an item from
one port goes onto one column's belt and branches off by a splitter to the other's; from several ports, either some
of them bring each column what it needs, or they all merge into one trunk belt that branches after the last merge.
Blocks of up to six machines are also offered one-sided (machines on one side of the belts only).

Short headers above and below the column run the port belts to whichever sides the block's ports are on (a small
belt search; an underground pair costs a tile more than belts over the same distance, so it only crosses other
belts, and straight runs are left where splitters can go). A belt of two ingredients gets them sideloaded from
either side of the belt just above its head, so each lands on a lane of its own whatever lanes it came on; so does
a belt of one item fed from two ports, each within a lane (a port carrying more runs straight into the head, the
others merging into it). Two ingredients coming on one belt already, a lane each (a factory's lane pair), run
straight into their belt's head, lanes kept. More input ports merge into their item's belt through splitters (a
merge only joins a side while it stays within a lane); more product ports branch off through splitters; product
belts without a port of their own meet the others through a splitter or a sideload (or meet first and branch to the
ports after, when the ports' rates are not what each belt carries). What the machines leave of an ingredient passes
on to its output port: out of the end of a belt it has to itself, or branched off its input belt by a splitter (so
any ingredient may pass through, also one sharing a belt; a factory with `pass_through` sends items on through
blocks). When ports sit on both ends of the column a bypass lane along it (one tile wider) carries a belt past the
machines. Every template is validated before it is offered.

A recipe with one fluid ingredient (and no fluid product) gets a pipe down each column's outer side, narrow style
(or a casting column, `|pipe|machine|out|B|out|machine|pipe|`, when the fluid is all it takes): each machine turned
so that its used fluid input faces the pipe and no connection faces the machines above and below it, pipe-to-ground
pairs passing its unused connections (which no pipe may touch), and the header piping the fluid from its port to the
top of every pipe column (under the belts by pipe-to-ground). Six foundries casting iron plates from molten iron take
16 x 15; chemical plants making plastic, batteries or explosives, and assemblers of electric engines (lubricant), get
one too. Fast foundries soon fill a lane: beaconed ones casting cable put out more than a fast lane holds.

Machines planned with beacons get a column of beacons outside each column of machines (16 wide narrow, 20 wide):
units of beacon, pole row, beacon, placed so every machine has the beacons its rate needs (with the default two per
machine, 2–4 each), the machines with their own modules. Biochambers take no column (their nutrients spoil).

In a factory, `template_ingredients` (default 4) and `template_min_machines` (default 4) pick the recipes the split
keeps in blocks of their own so they get a column; a block that happens to hold one recipe gets one anyway. The split
also keeps each such block within what one column carries: a recipe whose belts would overflow one column is split
over several blocks, each a column (57 beaconed advanced circuit assemblers on fast belts: blocks of at most 13, as
copper cable fills a belt). A recipe whose column holds fewer than half of `max_machines` (and not all its machines)
stays free to mix instead: many small blocks of it cost more links than their columns save. With `template_columns`
2 (default 1) the split sizes them for a double column instead: fewer, larger blocks, which get a column only where
their ports divide between the two (else they are searched). A job in one block starts
from its column (top-level `templates`, on by default) and searches only smaller boxes.

Six science at 1/s each from ore, 28 blocks sized by weight (`docs/status/six_science_ore_28_blocks.json`, 1600 s
plus 600 s of compaction, 2 threads each, same machine): **26,544 and 26,712 tiles in two runs with templates
against 29,928 without** (about 11 % smaller; an early version that gave a column to 7 of the 14 smelting blocks made
27,722, and one before the validator fix below 26,970). That 26,970 run rejected 20 factories for an iron lane over
capacity in front of a steel column fed by three smelting blocks: the validator split each upstream splitter by all
the demand reachable below each side, which counted the steel column's whole draw behind every one of its three
inputs. It now splits by what the max flow sends through to the consumers below each side, and the two runs since
rejected none.

With columns for two to four ingredients too (same job and machine, two runs at a time): **24,180 tiles** against
26,880 with single-ingredient columns only (35 blocks against 28: the split keeps 16 recipes apart). With lane pairs
(two ingredients on one belt from another block), input ports over a lane and the header search preferring belts,
27 of the 35 blocks got a column (all single-recipe blocks but production science, whose rails outrun a long-handed
inserter): **23,405 tiles**; a second run's final stitch did not route on any of its three floorplans (two corridor
conflicts each) and kept a 25,428-tile preview, and resuming it (`--resume`, 200 s) stitched the same blocks into
**23,103 tiles**. With columns for any machine (split, one-sided, double and piped columns, ingredients passing on,
blocks kept within what one column carries): **22,356 tiles** (35 blocks again; the chemical plants making plastic
get a piped column). Keeping every recipe a column holds apart, even with one or two machines, split the small T3 job
into four blocks instead of two, hence `template_min_machines` 4. `fo templates <run>` says why a
block got none; `TEMPLATE_DEBUG=1` traces the header search.

### Space Age

The foundry, electromagnetic plant and biochamber are supported (their sizes and fluid connections come from
the 2.0 game data). The crusher works on space platforms only. The cryogenic plant is placed like any other
machine; Aquilo's heating comes from [heat pipes](#aquilo-heat-pipes). List them in `machines`, in the order you
prefer them for recipes several machines can make. The planner counts their
built-in productivity, a biochamber burns nutrients like a furnace burns coal, and a machine with several
products (asteroid crushing returns part of its chunk) gets one filtered output inserter per product.

There is no special mode for space platforms; the normal options describe one:

```json
{
  "targets": [{ "name": "iron-gear-wheel", "amount": 2.0 }, { "name": "copper-cable", "amount": 4.0 }],
  "machines": ["crusher", "electric-furnace", "assembling-machine-3"],
  "raw_resources": [],
  "sources": [{ "name": "metallic-asteroid-chunk", "edge": "west" }],
  "forbidden_recipes": ["metallic-asteroid-reprocessing"],
  "research": { "productivity": { "iron-gear-wheel": 0.1 } },
  "box": { "fixed_width": 24, "max_size": 40 },
  "forbidden_tiles": [{ "x": 0, "y": 0, "w": 8, "h": 8 }],
  "reserved": [{ "w": 6, "h": 6, "corner": "north-east" }],
  "marker_tile": "none",
  "power": { "pole": "medium-electric-pole" }
}
```

#### Quality production

With `"quality_production": {}` targets may name a quality, `"iron-gear-wheel@legendary"` (normal keeps the plain
name), and so may `outputs`. Every machine making what they need takes `modules` (four quality modules 3 by default,
of `module_quality`), so a craft comes out one tier better with its quality chance and each further tier with 10 %
of that, the 2.0 way: four normal quality modules 3 give 10 %, so of a machine's gears 90 % are normal, 9 %
uncommon, 0.9 % rare. Items of each quality are items of their own to the planner, the router and the validator
("iron-plate@rare"), and every recipe in the targets' chain gets a variant per quality that takes ingredients of
that quality. With `recycle` (default) recyclers with `recycler_modules` take what is not wanted back to a quarter of
its ingredients, of that quality or better, and the planner loops items through them to climb. What leaves and is
not a target (the other qualities) shares one mixed belt on `leftovers`; such leftovers leave almost free in the
plan, or it would sooner turn them into something else. The blueprint sets each machine's recipe and recipe
quality, and filters inserters by quality (only that quality).

For 0.01 gears/s from normal plates (`QualityTest`): rare gears take 2.22 plates/s without recycling, 1.47 with
(3 assemblers and a recycler); legendary gears 200 plates/s and 50 assemblers without, 43.6 plates/s, 15 assemblers
and 3 recyclers with. A block of 0.2 uncommon gears/s routes and validates at 14 x 14, an inserter taking only the
uncommon gears to the port. The quality chance of a module effect (0.25 is 2.5 %) is marked VERIFY (v28). In a
factory of blocks each block hands its leftovers to the edge: straight out on `leftovers` where the block touches
it, else through the corridors to the nearest edge (mixed belts of two blocks are not merged).

Legendary gears at 0.01/s with recycling ([job](docs/examples/quality_legendary_gears.json)) route as one block at
41 x 41 in 20 minutes: 11 assemblers make gears of every quality from normal plates, three recyclers take the
uncommon, rare and epic ones back to plates of that quality or better, four assemblers (one per quality, legendary
plates included) make gears from those, and the legendary gears leave east; the normal gears (19.6/s) and the rest leave on the mixed belt at the bottom left.

![Legendary gears with recycling](docs/examples/quality_legendary_gears/best.png)

#### Gleba: spoilage

With `"spoilage": {"mode": "drain"}` what spoils is drained instead of being left to jam belts and machines. Items
that spoil (fruit, mash, jelly, bioflux, nutrients, agricultural science, fish; bacteria spoil into ore; eggs hatch)
are not in recipes.json, so their spoil results and times are in `GameConstants.SPOILS`, marked VERIFY (v26):

- At every dead end of a belt that may carry something spoiling (its own item, a lane-shared one, or what a machine
  holding something that spoils puts on it; the validator says which), a filter inserter takes the spoil result into
  a chest (`spoilage.chest`, steel by default). Where there is no room beside the end, the belt runs on a few tiles to
  where there is; where that fails too, the trial reroutes with room kept there (up to four times).
- A machine whose ingredients, fuel (a biochamber's nutrients) or products spoil hands its output to a belt through
  an inserter that takes the spoilage too: unfiltered, or, out of a machine with several products, a blacklist of the
  other products. It never hands straight to another machine (which would not take the spoilage), and no dead-end
  splitter stub holds a spoiling item.
- The validator checks both: `SPOILAGE_STUCK` at a belt end where spoilage would collect, `SPOILAGE_CLOGS` at a
  machine nothing can empty of it.

A block making 2 nutrients/s from yumako routes with a drain at the end of the yumako and mash belts at 16 x 16
(`SpoilageTest`). The Gleba example below (agricultural science and carbon fiber at 5/s each, 43 machines) with
drains: 66 x 66 after 10 minutes on 4 threads, against 50 x 50 without them after 15 minutes on 10. Chests fill in the end; empty them, or replace them with a heating tower or recycler of your own.

#### Belt stacking

With `belt_stack_size: 4` a turbo belt carries 240 items/s: the planner counts belts at that rate, the router drops
every product onto a belt through a stack inserter (no long-handed inserters there, as they would not stack) and
the validator counts lane slots, a stack taking one and an item from any other inserter one of its own, so a lane
mixing both holds less. Inputs are taken as arriving stacked. A block of 10 gears/s from plates takes its 20
plates/s on one yellow belt. The stack inserter's hand size and the stack height are marked VERIFY (v25).

#### Recyclers and mixed belts

`recycling.mode` is `"off"` by default: the plan never recycles. `"void"` allows only an item recycled into a quarter
of itself, for the items listed in `recycling.void_items`, which may then not leave the block: recyclers fed their
own output destroy what is left over of them (nothing else is ever destroyed). `"full"` adds every recycling recipe
(scrap on Fulgora, or taking items back apart into a quarter of their ingredients) to that. The recycler joins the
machines when needed. A recycler puts its results straight onto a belt or container in front of its output end
(seen in game), so the router keeps those tiles free and results leave through inserters; a recycler takes any item
it is given, so its input inserters are filtered.

`mixed_outputs` (a sushi belt): the listed surplus items leave together on one belt instead of a belt each, at an
output port named `mixed-1` (`mixed-2`...) on `edge`. Each machine making some of them puts them all on it with one
inserter, with a blacklist filter that leaves its other products in (Fulgora's scrap recycler makes twelve products;
twelve filtered inserters do not fit around it). Only items no machine of the block uses go on it, and not targets.
Whatever takes the belt must take everything on it, or the machines feeding it stop. Inside the block nothing picks
from a mixed belt, so it cannot jam: the validator treats the group as one item.

```json
{
  "targets": [{ "name": "iron-gear-wheel", "amount": 0.5 }],
  "machines": ["recycler"], "raw_resources": [],
  "sources": [{ "name": "scrap", "edge": "west" }],
  "recycling": { "mode": "full" },
  "mixed_outputs": [{ "items": ["solid-fuel", "concrete", "ice", "steel-plate", "battery", "stone", "holmium-ore"], "edge": "south" }]
}
```

#### Aquilo: heat pipes

With `"heat": {"mode": "pipes"}` everything that freezes (all but chests, test feeds and, unless `heat.poles`,
electric poles) must share an edge with a heat pipe joined to a heat port; touching only at a corner does not count.
Heat pipes are laid after routing: a tree grown from a port on the ring around the box (on `heat.edge`) over free
tiles and the ring itself. Heat pipes have no underground, so where a belt line would wall an area off, a run may
cross it where five belts go straight with nothing touching the middle three, which become an underground hop with
the heat pipe on the freed tile; an area still walled off may get its own port (at most `heat.ports`; all are in the
notes and the blueprint, bring heat to each). Heat goes in before the poles. In heat mode the router keeps a tile
beside each inserter for a heat pipe, placement keeps more room around machines and belts keep off machine
perimeters; a belt whose two side tiles are both taken costs the router more (`heat_wall_cost`), since a heat pipe
could reach it only at its ends. Where something stays cold the trial reroutes with room kept around it, up to four
times, and a box that still fails is retried bigger. A single gear assembler heats at 10 x 10. Denser blocks (three
cable inserters side by side feeding circuits, T2) used to leave a few things cold at any size; `heat.lattice: 7`
lays a row of heat pipe across the box every seven rows before placement, as Aquilo builds do: machines stay off
the rows, belts pass under them, inserters beside one need no tile of their own, and the tree joins each row whole.
T2 heats with it at 22 x 22 (every eight rows: 24 x 24; every five or six, too little room is left to route).

In a factory of blocks each block is searched heated (its heat from any side, with the lattice if set; templates
are off, as a column's inserters leave no tile for a pipe), the corridor router keeps a side of each belt free where
it can, and after compaction one heat network is laid over the whole factory from ports on `heat.edge`: it joins
every block's own pipes as they are and heats the corridors, crossing belt lines where it must. T3 as two blocks
heats at 31 x 31 (`HeatTest`). `ports.json` lists the heat ports (`heat_ports`), where heat must be brought in.

#### Space platforms

`raw_resources: []` keeps ore from simply entering, so the crushers make it (here advanced crushing, the only
platform source of copper); `sources` are where the chunks
arrive (an edge, or exact tiles next to your collectors); `forbidden_recipes` and `recipe_overrides` decide
which recipes may be used; `box`, `forbidden_tiles` and `reserved` fit the layout to the platform's shape and
leave room for what you build by hand. Not modelled: spoilage, the stack inserter's belt stacking, quality
outputs, and the space platform foundation itself.

### Rocket silos

Put `rocket-silo` in `machines` and ask for `rocket-part`: the silo (9 x 9) builds the parts from what its recipe
takes (with Space Age: one processing unit, low-density structure and rocket fuel each) and launches a rocket every
50 parts, so the parts leave through no port; the plan lists them under `launched`. One silo builds 1/3 part/s at
crafting speed 1, and it builds the next rocket while one launches (seen in game: 400 parts and 8 rockets in 20
minutes, flat out).

```json
{
  "targets": [{"name": "rocket-part", "amount": 0.1}],
  "machines": ["rocket-silo", "assembling-machine-3", "chemical-plant"],
  "sources": [{"name": "iron-plate", "edge": "west"}, {"name": "copper-plate", "edge": "west"},
              {"name": "steel-plate", "edge": "west"}, {"name": "plastic-bar", "edge": "west"},
              {"name": "solid-fuel", "edge": "north"}, {"name": "light-oil", "edge": "north"},
              {"name": "sulfuric-acid", "edge": "north"}]
}
```

That job (`jobs/rocket_silo_chain.json`): 20 x 20 with 9 assemblers making the parts' ingredients; in game 0.104
parts/s, 3 rockets in 20 minutes. The in-game check launches each finished rocket and counts the parts built. In a
real Space Age save the silo launches when a platform asks for something (or by hand); without Space Age, satellites
and space science are not modelled.

### Game data and mods

`data/recipes.json` is Factorio 2.1 with Space Age, written by the exporter mod in `mods/factorio-optimizer-exporter`
(it is built into the program, and a job without `data` uses it): recipes, items, fluids, quality, every crafting
machine with its fluid boxes, and the belts, inserters, poles and pipes of the game. To export a game with mods,
install them in Factorio (Mods -> Install; they may stay disabled there) and run

```
fo export-data data/krastorio2.json --mods Krastorio2
```

It enables those mods and their dependencies in a mod folder of its own (your mod list stays as it is), runs the game
headless with the exporter mod, asks for the data over RCON and stops the game (`FACTORIO` and `FACTORIO_USER_DIR`
say where the game and its mods are, as for the [in-game check](#checking-a-layout-in-the-real-game)). A job uses it
with `"data": "data/krastorio2.json"`.

What a mod brings is then known as the job is read: its crafting machines (size, speed, categories, modules and
fluid connections, from their fluid boxes), its belt tiers (`belt_tier` is the belt's name, e.g.
`"kr-advanced-transport-belt"`), its inserters (`inserters.allowed`; rate from the swing speed) and its poles
(`power.pole`). What a mod changes of the base game counts too: with Krastorio 2 express undergrounds reach 20 tiles
and substations supply 20 x 20. Krastorio 2 (exported with `--no-space-age`) routes 40 plastic/s from three of its
7 x 7 advanced chemical plants on its advanced belts in 19 x 19. A machine's fluid box with several connections uses
its first; mining drills, boilers and heat are not modelled.

#### Pyanodon and other big mods

Pyanodon's mods (export with `--mods pymodpack --no-space-age`: 10,000 recipes, 646 crafting machines) need more
than recipes and machine sizes, and the program handles it from the exported data:

- **Which box a fluid goes in.** Without `fluidbox_index` the game does not put a recipe's n-th fluid in a machine's
  n-th box (Py's fluidized bed reactor takes formamide's three fluids in input boxes 1, 3 and 4 of 4). The exporter
  builds every machine with several boxes of a kind with each recipe it can craft, and writes down where the game put
  each fluid when that differs (Py: 581 recipes); the planner and validator use it.
- **Temperatures.** A fluid made at several temperatures becomes fluids of their own, `steam#500`, `steam#250` (at its
  default temperature it keeps its plain name); an ingredient that takes a range becomes one recipe variant per
  temperature made in it. Blueprints get the game's names back.
- **Catalysts** (a recipe giving back some of what it takes: formamide's methanol, the ulric corral's bedding,
  plutonium transmutation's pu-241): a fluid's output and input join one pipe, so the machine feeds itself. An item
  gets the machine's own return loop, a belt from its output of the item round to its own input, as much as it gives
  back; what else it needs comes from the item's other belts through inserters that work only while that loop is
  empty (a green wire to the loop, whose belt reads what the whole belt holds: `item < 1`). So it always uses its
  returns first, and since it takes more than it gives back the loop never fills. Fed back from a shared belt, or
  from its loop while another belt kept its input full, its returns had no room: its output filled, the game stopped
  it, and nothing else emptied that belt (Py production science stood for good on its ulric corral, 2 bedding in its
  output). The validator calls both shapes `DEADLOCK`. When nothing else makes or brings it, the block gets a 0/s
  input to fill the loop once in a new build (the in-game check does that itself).
- **Farms** (machines with a -100% base speed that run on animals or plants as modules) are filled with their module
  (Py's own default for each farm), counted at that speed, and the blueprint asks for the modules.
- **Fuel**: burner machines' fuel leaves its burnt result (Py's ash), taken out like a product; machines burning a
  fuel fluid (Py's glassworks) get it piped into their energy box (`fluid_fuel`, default the raw fluid with the most
  energy).
- **Choosing**: `"machines": ["auto"]` takes, per recipe category, the data's fastest machine (`machine_tier:
  "slowest"` for the first tier), electric ones and farms first; raw resources default to what can be mined or
  pumped; hidden recipes and `skip_recipes` (default Py's TURD upgrade variants and voiding) are left out. With
  thousands of recipes the rate program is solved again with whole machines in mind (a recipe at 1% of a machine
  costs a machine), so it does not use hundreds of recipes for slivers of by-products. If no plan exists, the error
  names what the targets need that nothing allowed can make.
- **Raw by-products leave** (`raw_byproducts`, default `"leave"`): a raw resource a recipe makes besides other
  products (Py's copper screening gives stone) leaves the block as surplus (`stone#byproduct`), and what needs the
  resource takes it raw. Fed to the same machines as raw stone it would back up whenever they need less than both
  bring, and stop the copper with it. `"use"` lets the planner use it anyway.
- **Production loops** (Py's farms feed each other: fertilizer needs bones, bones need carcasses, ... seaweed needs
  fertilizer): a new build has none of any of it and never starts. The planner names a few items that start every
  loop ("production loops start only with some fertilizer, ... in them"; `seeds` in plan.json): put a few of each in
  by hand once. The in-game check does it itself.

A Py job can be as short as this (`jobs/py_red_auto.json`): Py's red science from ore, coal, stone, salt, water and
native flora, 24 machines, checked in game at its planned rate.

```json
{ "data": "data/pyanodon.json", "targets": [{ "name": "automation-science-pack", "amount": 0.5 }], "machines": ["auto"],
  "belt_tier": "express", "power": { "pole": "substation" } }
```

Checked in game so far (the in-game check, which starts the game with the job's mods): formamide with its methanol loop,
seaweed farms, gas-fired glassworks, and red science from raw resources. Py's chains are long: science pack 1 at
0.2/s from raw resources plans to about 750 machines (farms and their breeding included), chemical science at
0.05/s to about 480.

### Tuning knobs

Every algorithm knob (placer, router, search) has a measured default in `data/tuning.json` (built into the program). A
job overrides any of them in its `tuning` section, with the same layout and only the keys it changes; unknown
keys are an error. `fo tuning --job <job>` prints every knob with the value the job would use, and each run saves the
values it used as `tuning.json` in its run folder. The ones that matter most:

| Knob | Default | What it does |
|------|--------:|--------------|
| `route.p_mult` | 1.1 | How fast the price of a contested tile rises per routing iteration. Slower finds more solutions but needs more iterations (1.5 was the old default; 1.05 routes a bit more per trial but is slower per minute). |
| `route.max_iterations`, `route.stagnation_stop` | 120, 40 | Routing iterations, and how many without improvement end them early. Raise both with a lower `p_mult`. |
| `route.endgame_rounds`, `route.endgame_time_factor` | 30, 2 | Rip-up-and-reroute rounds after negotiation stalls, and their time cap (multiple of the negotiation's time). |
| `route.ug_penalty`, `route.turn_penalty` | 2.0, 0.2 | Cost of an underground pair and of a belt turn, in belt tiles: shape preferences. |
| `route.weave_penalty` | 1.0 | Extra cost of a second-tier underground (weaving). |
| `route.max_chain_visits` | 12 | Inserters one belt chain serves before an item's net is split into several chains. A port gets no more chains than it has tiles, so a one-tile port feeds a single belt that branches with splitters. |
| `route.chain_belt_share` | 0.9 | Share of a belt one chain may carry before the item gets another belt. |
| `route.unrouted_penalty` | 10 | How many tile conflicts one unrouted chain counts as when routing iterations and rounds are compared. |
| `route.max_expansions` | 3000000 | Search states one belt or pipe path search may expand before giving up. |
| `place.access_demand` | 1.0 | Room kept around machines for the belts that serve them (0 turns it off). |
| `place.beta2` | 1.0 | How strongly a failed route's congestion map moves machines in the next placement round. |
| `place.feedback_rounds` | 3 | Placement and routing rounds per trial before it counts as failed. |
| `place.moves_per_machine` | 20000 | Annealing effort per machine. |
| `place.near_miss_max`, `place.near_miss_attempts` | 4, 4 | A trial that ends within this many conflicts nudges a machine and retries this many times. |
| `place.initial` | random | Starting placement: "random", "columns" (machines of a recipe stacked in columns with belt corridors between them, `column_gap`, `column_spacing`, `column_moves_only`, `column_swap_across`, `column_t0_scale`), or "mixed" (columns on even seeds). Columns matched the random start in benchmarks; worth trying per job. |
| `place.belt_cost`, `place.path_weight` | hpwl, 1.0 | How a net's belt length is estimated: bounding box x q(k), or "path" (bounding box plus the detours of a path between the machines). |
| `search.grow_factor`, `search.grow_rounds` | 1.25, 2 | Box growth after a failed size, and seed rounds per size before growing. |
| `planner.access_share` | 0.75 | Share of the tiles around a machine its inserters may take; a recipe that would need more gets extra machines (fast Space Age machines with productivity hit this). |
| `planner.max_utilization` | 0.97 | The most of its full speed a machine is planned to run: machine counts round up past it, and block rebalancing stops there. A chain of machines planned at exactly 100% loses for good whatever one inserter swing costs (green science 1/s from plates made 0.92/s in game at 1; the 2/s six-science factory's rail and stick machines at 100% left production science 10% short). 1 plans the fewest machines. |
| `planner.headroom_check` | false | The validator lets a machine making an intermediate fill a belt at no more than `max_utilization` of its speed, so a belt only producers flat out can fill is rejected (a gear belt fed by two assemblers flat out left automation science 7% short in game). Off by default: where a block sends one item out on several belts, its whole machines may not divide between them at that speed (19 advanced-circuit assemblers for 8.79/s and 4.76/s need 20), and such a block never gets a layout. Targets are exempt. |
| `planner.fixed_charge_nodes` | 5000 | How hard the planner looks for the plan with the fewest whole machines when a job has over 1000 recipes to choose from (Pyanodon): SCIP's branch-and-bound nodes for each of its searches (`planner.fixed_charge_searches` in each of `planner.fixed_charge_rounds`). A work limit, so a job plans the same however busy the machine is. More nodes find cheaper plans and take longer: Py science 1's first search on an Apple M5 took 39 s at 5000 nodes (cost 302) and 107 s at 20 000 (295); its whole plan at 5000 with one search, 29 machines, took about 10 minutes on a shared 4-core cloud machine. |
| `planner.fixed_charge_rounds` | 3 | Rounds of that program at most. Each after the first starts from the best plan so far, which bounds every recipe's machine count far more tightly, and adds recipes that could replace part of its chain (one sap extractor for Py science 1's four-recipe tree farm); a reformulation the solver cannot make by itself. The rounds stop early once one finds nothing cheaper. 1: one search. |
| `planner.fixed_charge_searches` | 4 | Searches of that program in each round, each with its own random seed; the cheapest plan is kept (the lowest seed on a tie). The plan phase runs as many side by side as it has threads (the job's `search.threads`, at most this many); each search is limited by nodes alone, so the plan is the same however many run at once. Different seeds find different plans: Py science 1 planned with 4 to 157.3 (27 machines) in 661 s on a shared 4-core cloud machine, against 163.6 (29 machines) in 622 s with 1. |
| `route.weave_belt_share` | 0.98 | A chain may weave through the second underground tier while its flow fits this share of one of that tier's lanes. |
| `planner.upstream_utilization` | 1 | A further factor per level up the production chain (0.98: targets at 0.97, plates at 0.88), so suppliers flat out more than cover consumers flat out. Being tried on the 2/s six-science factory, whose remaining shortfalls are suppliers at 100% while the same recipe stands idle in other blocks. |
| `place.duos` | true | Cable into circuits by direct insertion: a consumer that needs one to two producers' output gets two of its own and sits between them (cable, circuit, cable). Electronic circuits 30/s: 47 x 46 instead of 53 x 52, 517 belt tiles instead of 919, 2 inserters per machine instead of 3.9. Changes nothing where no consumer needs it (science). |
| `planner.di_consumers_per_producer`, `place.clusters`, `place.cells` | 0, false, true | Direct-insertion clusters of every kind: producers per consumer (2 is a good value), consumers around their producers as fixed groups (sandwich, stack, duo, and cells: a row between two clusters). Measured on science jobs they cost more area than the belts they save (red + green 1.5/s: 44 x 44 against 32 x 32); worth it for circuits, where `place.duos` alone does the same. |
| `planner.beacon_side` | true | A machine planned with beacons in the lattice has one side against its beacon row, so `access_share` counts the other three. Beaconed assembler 3s making circuits from cable (9 inserters at hand size 2) get 5 each instead (10 machines for 45/s instead of 6); a single block of them then routed at 40 x 40 at once, against 50 x 50 after 3 minutes, and a block of 6 such machines with 5 cable machines did not route at all in a factory. |

The full list with explanations is in `crates/fo-core/src/config/tuning.rs`; measurements in
[docs/TUNING.md](docs/TUNING.md). The block options `link_belt_share` (a link between blocks above this share
of a belt gets a second belt), `split_at_weight` (how much `split_at` items' traffic counts when grouping
machines into blocks) and `block_time_share` (budget share for generating blocks; the rest, and what the block search leaves unused, is
for stitching)
sit in the job's `blocks` section.

### What the terminal shows

At the start the search prints the plan: machines per recipe, and per item its rate, inserters, belts and port
(with its tiles, and a note when one belt has to serve more inserters than `route.max_chain_visits`). Then, with
`search.verbose` (default on), one line per finished trial:

```
[   18.1s]   14x14 try 1: no route in 18.0s, 4 routing runs; closest: 3 conflicts, unrouted [copper-cable] (copper-plate/iron-plate x2 near (5,9))
[   41.0s]   14x14 try 3: ok in 6.5s, 2 routing runs, score 618.0
```

"closest" is the routing run that came nearest: tile conflicts left, chains it could not route, and where the
conflicts are, grouped by the items that meet there. After each box size comes the history of every box tried,
smallest first, with its tries, successes, and best score or closest miss. The same lines go to the run's
`search/log.txt` (`fo log <run>` prints them), and every trial is a row of `search/attempts.tsv` (box, seed, stage,
seconds, routing runs, conflicts, unrouted items, score, where). A box that fails every seed at the same spot,
whatever the size, points at the job (a port too narrow, fluids pinned side by side) rather than the box.

## How it works

The stages are modules of `crates/fo-core`; `crates/fo-run` runs them as the phases of a run folder, and `crates/fo`
is the command line and the browser UI's server.

| Stage | Module | What it does |
|-------|--------|--------------|
| 1 | `plan` | LP over recipe rates (by-products, recipe choice) → machine instances, terminals, nets and ports |
| 2 | `place` | Simulated annealing (VPR schedule) on HPWL × q(k), RUDY congestion, pin access, direct-insertion bonus, rotation and mirroring, fluid connection legality |
| 3 | `route` | Negotiated-congestion routing: belt chains leg by leg with A* over (tile, heading, belt/underground), splitter branches, pipe trees with pipe-to-ground, and a rip-up-and-reroute endgame around the last conflicts |
| 4 | `power` | Beacon lattice and set cover, pole set cover and MST wiring (lattice fallback), test-mode harness |
| 5 | `search` | Box size search (gentle growth to a first success, then bisection), K seeds per size in parallel, warm starts, anytime outputs, calibration |
| — | `validate` | Re-derives belts, lanes, splitters, underground pairing, items, order-aware rates, power, fluid networks and ports from the entity list alone; a machine putting one item onto separate belts divides it as the game does (by inserter speed, wherever there is room), not as planned; machines that give back what they take, wired so that their returns can get stuck for good, are a `DEADLOCK`. Lanes are checked per item and belt chain with a lane-true split (inserters drop on the far lane, sideloads on the near one); only an item whose draws that split cannot meet falls back to one that ignores lanes |
| — | `emit` | Blueprint 2.0 encode/decode, the in-game verification kit (no pictures: the browser UI draws every layout) |
| — | `blocks` | A factory of blocks: the split, the block search in turns, floorplan, stitching, merging, ready-made columns |

Two things go beyond the original plan and are described in [docs/TUNING.md](docs/TUNING.md): nets with many
inserter visits are split into several belt chains, and chains may interleave producers and consumers when the
supply upstream already covers a consumer.

## Tests

```sh
cargo test --workspace         # -j 2 to keep it to two cores; add --release for the slow ones
```

Each crate has its own tests (`crates/*/tests/`): game data, job and tuning reading, blueprint round trips, the
planner, validator, router, placer, power, searches, splits, stitching and templates against the regression data in
`tests/golden/` (written by the Kotlin version this one was ported from, and checked against it; with `FO_BLESS=1` the
fo-core tests write them anew from this version's output, after a change meant to alter them), runs of whole jobs
through their phases (`tests/jobs/` holds the small test jobs), the in-game check without the game (a stand-in
server), the flow model against the game's own exports, and the plan-level simulators. The Pyanodon plans and layouts
take hours and are left out unless asked for (`cargo test --release -p fo-core --test plan_parity -- --ignored`,
`FO_PLAN_FILTER=<text>` for the cases whose file name contains it). Most golden tests take such a filter
(`FO_TRIAL_FILTER`, `FO_VALIDATE_FILTER`, `FO_POWER_FILTER`, ...). Three of them (config_parity, blueprint_parity,
split_parity) and the Pyanodon plans also read job files and layouts of the campaign's own solves/ folder, which is
not in the repository: in a checkout without it they fail on the first missing file. Job files taken out of `jobs/`
stay, as they were, under `tests/golden/jobs_retired/` for the tests that read them.

The diagnostics are commands of their own (`fo help <command>`):

- `fo diag <job or run> --size 30 --seeds 3` runs single trials of a job, or of one block of a factory run
  (`--block N`), at a box size and prints why routing fails (`--item <item>` lists the plan's terminals and nets of an
  item, `--at <x>,<y>,<radius>` the entities around a tile); each trial's layout goes to the run's `diag/` folder for
  the browser UI.
- `fo sweep <spec file>` runs many trials in parallel for parameter sweeps (see [docs/TUNING.md](docs/TUNING.md)).
- `fo fuzz --minutes M` makes random jobs (base game, Space Age, space platform), builds each at a roomy size and
  records every planner or trial failure, invalid layout or failed blueprint round trip in `results.tsv`, saving the
  job for `fo diag`.
- `fo templates <run>` says why a factory run's blocks got no ready-made layout (see
  [Templates](#templates-ready-made-columns)).
- `fo recheck <run> [--block N] [--factory]` validates every layout a factory run saved for its blocks, against the
  block's own plan and (`--factory`) as the whole factory sees it, and prints the errors of each, for a block that
  keeps failing in the factory but not alone.

`LANE_DEBUG=1` prints each belt chain that has no lane-true split, with what it carries and what its draws need.

## Status

[docs/STATUS.md](docs/STATUS.md) maps every milestone acceptance test to the code. T1–T4 produce validated
layouts in seconds. Chemical science at 0.5/s from ore and crude oil (43 machines, oil processing included)
validates at 36 × 36 in about 5 minutes, and red + green + chemical science at 1/s from ore (110 machines) at
64 × 64 within 20 minutes. Six science at 1/s each from ore (618 machines) is built with the 2D floorplanner, rotation, lane pairs
and compaction as a factory of 44 blocks of at most 15 machines at 165 × 182, and as 28 blocks sized by
weight at 163 × 176. Six science from plates is 92 × 107 in 13 blocks. Six science at 2/s each from ore (1,220 machines) is
230 × 237 in 64 blocks and [ran for 9 hours in game](#in-game-2-sciences-for-9-hours) (measured, three of its six
packs fall short, see there); at 10/s each with
productivity modules and beacons (959 machines, 956 beacons) it is 279 × 291 in 34 blocks. See [More
layouts](#more-layouts).

Space Age layouts for Vulcanus, Fulgora and Gleba are in [More layouts](#more-layouts). Cryogenic science is
in [More layouts](#more-layouts), heated ([Aquilo: heat pipes](#aquilo-heat-pipes)) as a factory of two blocks.

## When the planner outsmarts you

The planner is a linear program that minimises machine area plus small costs for inputs and larger ones for
by-products leaving the block. It takes those costs literally, and several jobs came back technically optimal
and practically useless:

- **Vulcanus stone.** Melting lava for iron and copper leaves stone. Asked to make metallurgic science, the
  planner turned the stone into landfill, because three landfill machines cost less than stone leaving the
  block. Landfill forbidden: it made stone bricks and walls (27 furnaces). Those forbidden: stone furnaces.
  The fix was to make leftovers almost free (`planner.surplus_cost_item`), so stone simply leaves.
- **Selling the input back.** A test job asked for sulfuric acid and also allowed sulfuric acid in as a raw
  resource. The planner's cheapest "factory" was no machines at all: take the acid in on one edge and send it
  straight out the other, a bare pipe that the router could not even build. Targets are now always made inside
  the block, never passed through.
- **Space platforms.** Asked for iron on a platform, it ignored the crushers and imported iron ore, since ore
  was on the default list of raw resources. `raw_resources` now says exactly what may come in.
- **Fulgora plastic.** Electromagnetic science needs superconductors, superconductors need plastic, plastic
  needs coal, and Fulgora has none: no plan at all until plastic (from recycling) was allowed in.

- **Fulgora leftovers.** With recycling on, scrap made gears as asked, and the planner then turned holmium ore and
  stone into holmium solution and ice into water in chemical plants (a fluid leaving costs it less than an item), and
  with only recyclers allowed it took batteries, concrete and circuits back apart, a quarter at a time, to shrink
  what leaves. List what may leave in `mixed_outputs`, or keep the machines (and `forbidden_recipes`) to what you
  want built.

## Considered and left out

- **One assembler switching between two recipes** (circuit-set recipe) where two recipes each use less than half a
  machine. In the six-science plan only seven solid assembler recipes have a last machine under half used (pipe
  0.07, piercing rounds 0.20, grenades 0.20, transport belts 0.22, electric furnaces 0.33, robot frames 0.33,
  inserters 0.40): pairing them saves 3–4 assemblers, 60–100 tiles of about 27,000, and only where both end up in
  the same block. A recipe change also leaves the old ingredients in the machine's trash slots, which its output
  inserter then puts on the product belt. Not worth it for space.
- **Ingredients in recipe ratio on one lane** (sushi feeding a column of one recipe, so a science pack's three
  ingredients take one lane instead of three). Science blocks would shrink by about a third, a few percent of the
  factory. On a dead-end lane it is not safe: once the lane backs up, gaps open at the feed at the rate the
  machines consume, and the merge's priority decides which item fills them, not the recipe, so the mix drifts until
  every machine waits for an item stuck behind the others. Done safely it is a loop with one inserter per item
  allowed to add only while the loop holds fewer than N of it: the [sushi loop](#sushi-loop-low-rate-items-on-one-belt)
  does that for low-rate items. For a column's main ingredients the loop would carry full rates past inserters that
  wait for their item among the others; not tried.
- **Searching identical blocks once.** In the six-science split no two blocks are alike: the four copper columns
  have 32 furnaces each but different ore rates, port sides and outputs. It would take a split that makes blocks
  alike on purpose.
- **The underground side feed as a lane filter in the router.** The validator models it (only the lane on the
  entrance's open half gets in, the other backs up), so a hand-made one checks out, but the router does not build
  one: lane pairs already put two items on one belt at a sideload junction.

## Not verified in game yet

Some 2.0 facts are marked `VERIFY` in `crates/fo-core/src/data/game_constants.rs` (inserter rates, underground
pairing details, fluid input side, wire format, Space Age fluid connections, inserter filters, beacon profile and
module requests, which tile and lane a recycler drops on, whether poles freeze on Aquilo, blacklist filters).
[docs/VERIFY.md](docs/VERIFY.md) has a blueprint for each. The sushi loop (a belt reading the whole loop, gates on
its makers) has run in the flow model only.

### Checking a layout in the real game

`fo-check` runs a layout in Factorio itself, with no window and no clicking (`FACTORIO` is the game's binary,
`FACTORIO_USER_DIR` the folder its mods are installed in; by default the Steam install on macOS, `/opt/factorio` and
`/opt/factorio-user` on Linux):

```
fo-check runs/<run>                              # a run folder (its emit/ test copy); the check writes to check/
fo-check runs/<run> --warmup 600 --measure 300
fo-check runs/<run> --level L1c                  # with a help level's options (below) first
fo phase runs/<run> check --level L1c            # the same as the run's check phase (the browser UI shows it)
```

It takes the run's test copy (`test_output_string.txt`: the layout plus a loader from an infinity chest on every
input and into one on every output) and starts Factorio as a headless server, with a mod folder and data folder of
its own as the exporter does (your saves, settings and mod list stay as they are; it runs beside an open game). The
verify mod (`mods/factorio-optimizer-verify`) builds the blueprint on a lab-tile surface (every ghost revived,
modules put in), gives each electric network an energy interface, and runs the game as fast as it goes
(`game.speed`, driven over RCON): a warm-up (default 300 game seconds), then a measured window (default 300). It
reports:

- every machine: its usual status, crafts and crafts/min while measured, and crafting progress (grouped by recipe;
  all listed when there are 40 or fewer, or with `--machines`);
- items per second leaving at each output port and taken at each input port, next to the plan in `ports.json`
  (fluids drained at fluid outputs too; quality items as `name@quality`, mixed belts by what is on them);
- inserters that never moved while holding an item, and belts whose items never moved.

Outputs are taken at their planned rate (`--uncapped` empties the output chests without limit), so a factory cannot
look good by over-making one item while starving another. `--dump` adds every belt's lanes, every inserter and pipe
to the report, and then `fo-check starve <out>` explains each machine that waited for an ingredient: the belts that
bring it traced upstream, who makes it there and in what state, who else takes it on the way, and whether a producer
standing with full output can reach the machine at all. `fo-check chains <out> iron-plate` lists the belt networks of
one item as built: which producers reach which consumers, what each made and took in game against the plan, and the
blocks each network runs through (`--all` includes networks that kept up), so a network whose producers run flat out
while a consumer starves shows up as short. (`<out>` is the run folder, its `check/`, or the report file.)

`fo-check blocks runs/<run>` checks each block of a factory of blocks in game on its own (its test copy: every input
from an infinity chest, every output taken off without limit; `--parallel 3` at a time, 30 minutes warm-up and 10
measured by default). A factory's own check shows only the first thing that stops it, while here a machine standing
with a full output is stuck by its block's wiring alone; those holding one of their own ingredients in their output
(a returned catalyst that cannot go back) are listed as `DEADLOCK`. Each block's check goes to
`blocks/block_<n>/check/`, the summary to the run's `blocks_check.txt`.

`fo-check bench <job>...` does both for a set of jobs: solves each with `fo` (optionally with tuning overrides, a time
budget and threads), checks it in game, and writes one line per job (box, belts, undergrounds, inserters, what came
out, PASS or why not) to `results.tsv`, for comparing a change on, say, `docs/community_benchmark/jobs/*.json`.

It passes when everything was built, every machine crafted something, each output item reached its planned rate
(within `--tolerance`, default 5%) and no inserter stayed stuck. Belts that stand still are listed but do not fail
it: the end of a belt past its last inserter stands still in a working factory too. The full report, every machine
included, goes to `check/verify_report.json` (the check phase adds the verdict as `check/verdict.json`). Mods come
from the job's `data` file (`--mods`, `--no-space-age` to override), and the job's `research` and `belt_stack_size`
are applied to the game.

#### Starting a deep factory, and controlling its flow

A big modded factory (Py's logistic science: 325 machines, breeding and barrel loops, crafts every hour or three)
neither starts nor settles in a few game hours on its own, so the check has modes for both. None of them change the
blueprint: they are the check's own help or control, run by the verify mod.

- **Seeds** (always): items the plan's production loops need to start (`plan.json` "seeds") are put into the machines
  that take them, and topped up while the warm-up runs and their machine stands short. A loop's carriers (barrels,
  cages, heat bricks: every item its ring passes on one for one) get one craft's worth once and nothing after; too
  many lock a ring of machines passing items hand to hand.
- `--prime-all`: a warm start. Every machine gets two crafts' worth of what it takes (one of a carrier), burners five
  of their fuel. Furnace-type machines have no recipe until something arrives; their planned recipe comes along in the
  blueprint as a tag. `--prime-full`: the same with every fluid input box filled to the top, as in a factory that has
  run for a while (a box of 1,000 on a craft in three hours otherwise fills first, ahead of everyone on its pipe).
  `--seed-through`: loop starters are topped up while measuring too, and the report counts them by the hour.
- `--feed-short [plan|full]`: every machine that has stood short for a while (10 s, or two of its planned crafts' time)
  gets the ingredient it lacks, at most its planned use (`plan`, the default), or as much as it takes (`full`). The
  report then lists what was fed per second next to the plan's use: with supply never short, what still stands is the
  layout's own fault, and what had to be fed is where the factory's own supply falls short.
- `--feed-stop S`: feed for the first S game seconds only, as a player fills a new factory's loops by hand, then see
  whether it keeps itself going.
- `--governor [F]`: a machine ahead of F times its plan (default 2) plus 10 crafts waits while a machine on the same
  belt network stands short of one of its ingredients. It holds back the corridors' filling as well, and has not
  helped so far.
- `--pull`: production follows demand. A machine runs only while a machine that uses one of its products stands short
  of it (on a belt network it drops onto, a machine it hands to directly; for a fluid, anywhere; a burner without fuel
  counts as short of its fuel), or it makes a target. A machine whose every product has a way out (overflows, drained
  by-products) otherwise never stops and eats inputs others need.
- `--flow`: `--pull` plus quotas, overflows that keep an item while a machine on their belt waits for it, belt gates,
  and a carrier bootstrap. Quotas: a machine that has taken more of an item than 1.5 times its planned intake, plus two
  crafts' worth, has the inserters bringing it stopped while a machine still behind its own plan waits for that item
  anywhere in the factory; for a fluid the machine itself stops. Gates: the belt just past an overflow's last user
  stops while a user on it waits, or while no machine putting onto it stands with a full output, so items queue in
  front of their users and the overflow only takes what would stop a maker. A machine that has waited two minutes for a
  loop's carrier (barrels, cages, bricks) while no maker of it stands full gets five minutes of its planned use.
- `--pull-ahead N`: with `--pull` or `--flow`, a machine working with less than N crafts' worth of an item also counts
  as wanting it, so its makers run ahead of it (their crafts and the belt trip overlap its own) instead of starting
  only once it stands short.
- `--quota-window S`: with `--flow`, a quota counts what a machine took in the last S game seconds rather than since
  the start, so a machine that ran ahead early on is not held for hours (with 1800, chemical science made 17% of
  its plan while measured, where it had made nothing).
- `--no-pull`: with `--flow`, everything but pull (slower on Py's deep chains: pull is not what makes them slow).
- `--meter F`: every machine is held to F times its planned rate (the rebalanced plan's), as a meter on each would: a
  token bucket of one craft that fills at that rate. Needs neither `--pull` nor `--flow`. Unlike `--rate-cap` (ten
  minutes' plan plus three crafts) it holds the slow machines too. See `docs/WHY_NO_SCIENCE.md`: a Py plan run with
  ideal transport makes its target only when no machine runs past its plan.
- `--meter-file FILE` (with `--void-full`): meters at the rates of a plan with margins (`plan-sim margin`
  writes the file); its carriers are kept out of the virtual sinks. `--meter-start`: each meter starts with enough
  crafts in hand to give every user of its machine's products one craft's worth, so a new factory does not wait hours
  for slow machines' second crafts. See `docs/GO_NO_GO.md`. `--meter-start-factor F`: F crafts' worth for each user;
  `--meter-start-depth D`: the users' own allowances count too, D levels down (grows fast round Py's loops);
  `--meter-bucket S`: a machine that waits saves up to S seconds of its planned rate and catches up later (60 unless
  given). `--meter-fill K:H`: meters run K times faster for the first H game hours (a fast start).
- `--belt-pull`: with `--flow`, an inserter putting a machine's products onto a belt works only while a user on that
  belt holds less than its stock of one of them, so a metered machine's output goes to the belts that need it.
  `--virtual-bots` (a helper): items travel as through one robot network, moved from makers' outputs to machines in
  need and never made up; the machines' output inserters stand, belts carry the raw inputs, pipes the fluids.
  `--vb-buffer S`: with a storage holding S seconds of each item's use. `--vb-fluids` (with it, or alone over real
  robots): fluids move the same way and get the same stock, as storage on every fluid link would give them.
  `--vb-share small`: the smallest planned user of an item is served first (else first come first served); with
  `--vb-fluids` a machine short of a craft also takes from bigger users' boxes, which in its one long run made things
  worse (`docs/NIGHT_LOG_2026-11-14.md`).
- `--request-need` (robot links): a requester chest asks only for what its machines lack to one craft's worth (for
  fast machines: two minutes' flow in the chest and on the belt behind it), where as built it asks for ten minutes'
  worth and at least 10: need first, the start-up rule of `docs/GO_NO_GO.md`.
  `--request-trip N` (with it): and at least N robot trips' worth of the link's flow, the trip from the nearest
  provider chest of the item. An experiment: it takes the flow from the built request, which overstates slow links,
  and starved small users in one of its two runs (`docs/NIGHT_LOG_2026-11-15.md`).
- `--relief` (belt-built factories; `docs/NIGHT_LOG_2026-11-16.md`): overflow at the producer, by what a circuit at
  the machine can read. A product that stops a machine (at the game's limit in its output: two to five crafts' worth
  by the recipe's speed, or the next craft not fitting the stack; a fluid box with no room for a craft) is taken out
  while another product of that machine, one some machine uses, is still leaving. `--dead-end` with it: every port
  but a target's stays shut and every fluid port is a plain pipe end, so belts and pipes are stock and surplus leaves
  at machines only. `--relief-exits`: the same from real parts built in the game (a filter inserter into a chest of
  its own at each such machine, its filters set by a decider per product on a wire from the machine).
  `--relief-gate` and `--relief-built` let the surplus out through the layout's own ports instead, by script and
  from deciders, pole wires and gated belts; one maker's relief then moves a belt other makers share.
  `--relief-demand`: another product counts as wanted only while a user the machine can reach stands short of it;
  `--relief-main`: only while it is one the plan uses up. Neither made relief enough on its own.
  `--pull-built` (with `--flow --no-pull`): pull from real parts, a demand decider per machine and ingredient on a
  wire over the poles and an enable condition on each maker. `--bootstrap`: loop carriers alone, as `--flow` gives
  them. `--duty F`: a rate cap as an enable condition against a shared clock would give it (no saving up; `--meter F`
  is the cap with a token bucket).
- `--carrier-kit [warmup|run]` (with `--flow` or `--bootstrap`): loop carriers as a player's kit. Only the empty form
  is handed in (a carrier some recipe makes from no other carrier: barrel, cage, stone brick; a filled one came with
  its content, and a caged animal with the animal), and no overflow takes a carrier out of a machine. `warmup`
  (default): during the warm-up only, so a loop that leaks shows while measured; `run`: through the run, counted by
  the hour (timeline `boot`). `--seed-stop S`: loop starters only in the first S game seconds (and never past the
  warm-up). `--seed-budget H`: each machine is handed at most H hours of its planned use of a starter in all, a kit
  of known size. `--seed-kit N`: N crafts' worth at each machine once and nothing after (too little for a breeding
  loop: a stack of bones where the loop takes two thousand).
- `--real-voids`: each fluid output port ends as it would in a game: a pipe, Py's overflow valve (it opens above 80%
  full) and an exhaust pipe (gases, 1x1) or sinkhole (liquids, 3x3), which need no power and pick their recipe by
  what arrives, in place of the test copy's infinity pipe. Up to six more pipes where the first tiles are taken;
  the report's `real_voids` counts what each destroyed and the ports left as they were (`no_room`).
- `--out-share`: where a machine puts an item onto several belt networks, demand first and the plan's shares when
  nobody asks. Inserters share out by turns whatever each belt needs: Py logistic science's water-barrel filler has
  one onto a belt planned 94% of its barrels and one onto a belt planned 6%, and half went each way. For every item
  a machine puts onto two or more networks by inserters that carry nothing else: a network with a user waiting for
  the item (short of it, not held from it by a quota) takes it, and among those one ahead of its share is held while
  another that waits is behind its share and has room; a network nobody waits on is held while a waiting one has
  room, and otherwise while it is ahead of its share and one behind its share has room. Shares are the planned use
  of the users each network has been seen bringing the item to; kept as a balance per network with a slack of one
  inserter's hand. It reads its own inserters' hands and its users' waiting. `--out-share-mode strict` keeps a
  network nobody waits on held even when every other belt is blocked; `demand` is the first form, which let go
  whenever nobody waited. Report: `out_share`.
- `--cap-slow` (with `--rate-cap`, `--quota-window`): a machine planned for fewer than three crafts in the cap's ten
  minutes, or in the quota's window, is counted over the time three planned crafts take (four hours at most) with
  one craft over. The fixed allowance (three crafts over, two for a quota) lets a machine planned for two crafts an
  hour run at ten times its plan and take what a large user was planned for.
  Alone it starves the factory (`docs/NIGHT_LOG_2026-11-18.md`). `--cap-fill`: a machine at its cap keeps running
  while a user that is itself behind its plan waits for one of its products, and so do the makers behind it.
- `--loop-first [S]` (with `--flow`): a production loop feeds itself first. A user of an item whose own products
  come back to a maker of that item within three recipes (0: it makes the item itself, a farm and its catalyst) is
  the item's loop; any other user is held from the item while a user in the loop stands short of it and took less
  than its plan in the last S game seconds (default 1800). For plans whose loops have no margin: Py's scrondrix give
  11% more meat than breeding them takes, and the plan spends exactly that. Use with `--quota-window`, or the
  quotas, which count from the start of the run, lock a breeder out for having run ahead early. With it the
  overflow port of a belt that a loop's own item is put onto stays shut (and with `--carrier-kit`, of a belt that
  carries a carrier): a farm standing full of its product otherwise let its catalyst out with the surplus.
  `--reserve [N]`: a standing queue at each of a loop's own users: per loop item and belt network, the first plain
  belt tile past the last of the loop's users stays shut until a lane of the tile N back up the belt (default 4)
  takes nothing more, and opens for whatever fills it. Without it the loop's stock ends up past the users that need
  it (a belt serves a user only as items pass, and lean belts do not queue). `--reserve-all`: such a gate past every
  user's pickup tile, for every item.
  `--loop-stock K`: the other users also wait while a loop user that is switched on holds less than K crafts'
  worth. `--loop-quota`: a loop's own user gives way on its quota only to another of the loop's users.
  `--loop-strict`: the other users wait whenever a user in the loop stands short, not only while it is behind its
  plan (a loop that ran ahead on its starters was not protected when they ended). With `--flow`, machines the plan
  has only to feed a burner (`sinks.burn`: blood made into albumin to burn) take their ingredients last.
- `--belt-hold [K]`: each inserter from a machine onto a belt is wired to the belt tile it drops on (read whole belt,
  hold) and works only while the belt holds less than K crafts' worth (default 2) of the item; with several item
  products, a decider per product sets the inserter's filter. An experiment that failed as built: what rests at the
  end of a belt past its users counts as enough, and the maker stops feeding (`docs/NIGHT_LOG_2026-11-17.md`).
- `--overflow-last` (robot-built factories): a machine's exit to an overflow chest works only once the machine has
  stood full for a minute, where the item has another way out. `--provider-level STACKS`: its exit to a provider chest
  works only while the network holds at most so many stacks, where it also feeds a user itself. The planner writes
  both into the blueprint as logistic conditions (`blocks.overflow_after_stacks`, `blocks.provider_until_stacks`);
  the flags try them on a factory built without. `--void-wait S` (with `--void-full`): a machine must stand full so
  long before anything is deleted (30), and what a user still lacks is left ten minutes more.
- `--flow-mod`: the same pull, quotas, gates, loop-first, shares and slow-machine rule run by the **factory-flow
  mod** (`mods/factory-flow`), which a player can install: the test copy is tagged for the mod (`fo-check tag`) and
  built raising build events, as a player's build would. The check's `--rate-cap`, `--quota-window`, `--pull-stock`,
  `--loop-first`, `--out-share` and `--cap-slow` become the mod's settings (set through the mod itself; before
  2026-11-18 they were written from the check's mod, which the game ignores, and every such run used the defaults).
  `--export-built FILE` writes the test copy as built, with the overflow exits of `--relief-exits` and the fluid
  voids of `--real-voids`; `--with-built FILE` merges those into the test copy as blueprint parts, as
  `fo-check tag --built` does for the player's blueprint, and the check then builds none itself and only empties the
  exits' chests.

**Does a plan settle at all?** `plan-sim sim <run>/split/plan_rebalanced.json <target>` runs a plan as a factory
with ideal transport (one pool per item, machines at their real speed, no layout) under rules named on the command
line (`cap=1`: every machine held to its plan; `rule=stock`: pull; `noise=0.05`: meters 5% off; `outage=0.05:3:4`),
in about ten seconds. What fails there fails in any layout. `plan-sim margin <plan> <target> <prefix> <tolerance>`
computes rates with a margin (every item still in surplus with every rate that far off; solved with HiGHS, the
planner's solver), and `plan-sim sim2` runs them (`caps=`): whole crafts, late
deliveries, rate errors, outages, sharing rules, each machine's own two-craft input stock (`tank=2`), fluids without
storage (`fluidk`), room for carriers (`ringroom`), need first (`needfirst=1`), a fast start (`fill=K:H`)
(`docs/GO_NO_GO.md`). `plan-sim structure` counts what makes a plan fragile (how far machines can outrun their plan,
items balanced exactly, the biggest loop); `plan-sim waits` and `plan-sim balance` read an in-game report: what every
machine waits for, down to the roots, and what came in and left against the plan.

**The factory-flow mod** keeps your own factory near its plan the same way. Tag the blueprint, pack the mod, put the
zip in Factorio's mods folder, and build the tagged blueprint with the mod enabled (`mods/factory-flow/README.md`):

```bash
fo-check tag runs/<run> --job jobs/<job>.json    # writes runs/<run>/emit/flow_blueprint.txt
fo-check pack                                    # writes build/factory-flow_<version>.zip
```

The progress lines show the machines working, the targets' crafts so far, and what flow control holds back. "Machines
finished nothing" counts only machines the plan has crafting at least once while measured, and machines under half
their plan are listed. Under `--pull` and `--flow` most machines stand switched off at any moment; that is the point.

With `--dump` (and a mod recording belt networks: the current one does), these help find why:

```
fo-check why <out> logistic-science-pack --recipes data/pyanodon.json --depth 12   # what each machine waits for, down the chain
fo-check shortfall <out> --job jobs/py_sciences/logistic-science-pack.json         # the same from the targets, as a tree: crafts against plan, time in each status
fo-check nets <out> sand                                                           # each belt network of an item: makers, users, items on it, edge ports
fo-check stall <out> --recipes data/pyanodon.json                                  # items idle machines are short of
fo-check pipes <out>                                                               # fluid boxes joined to a pipe of another fluid
```

Py's logistic science so far (warm start, 4 hours' warm-up, 20 minutes measured): on its own 0 to 33% of its 0.02/s
(it varies from run to run); with `--flow` 100%, and under the factory-flow mod (`--flow-mod`) 100% (the check putting in
the barrel ring's carriers as a player would: 600 to 1,000 water barrels over the warm-up); fed up to its plan, 100%. Py science 1 and automation science pass on their own and under
`--flow` and `--flow-mod`. See `docs/NIGHT_LOG_2026-11-09.md` for what each mode found.

Tried so far: small vanilla test runs (red and green science, circuits from ore, plastic from oil with cracking,
uncommon gears with quality modules and a mixed output belt, processing units) pass, and so does the Krastorio 2
plastic job (40/s planned from three advanced chemical plants; the game makes 45/s, as every machine runs flat out).
It caught faults the validator missed. In the `acid_east` test copy the water feed sits east of a corner port
whose pipe-to-ground faces north, so the chemical plant gets no water (fed from the north it makes its 50/s). The
2/s six science factory above builds completely (21,572 entities, about 70 times real time) but falls short in
game: after an hour, chemical science comes out at 1.6/s, production at 1.9/s and utility at 1.1/s, with some 50
machines idle, some furnaces' output full, and output inserters stuck holding plates over full belts. Why is not
known yet.

#### The flow simulator: a check's hours in minutes

`flow-sim` (`crates/flow-sim`) runs a factory as the check builds it, without the game: belts with item positions
(transport lines, undergrounds, splitters, side-loads, loaders, gates), inserters, machines (speed, modules,
productivity, burners, the output limit), fluid segments and machine boxes, overflow valves and Py's voids, circuit
networks with deciders, and the flow combinators' own Lua programs (`mods/flow-combinator/programs`, run
unchanged in LuaJIT). The check's scripts that act at L1c are reimplemented from their spec
(`crates/flow-sim/CHECK_SCRIPTS.md`): sources and sinks with the target budget and overflow gating, loop starters,
the carrier kit, the relief script and exit chests. Py science 1 runs at about 750 times real time, logistic
science (34,729 entities) at about 35: a 12-hour check in 15 to 20 minutes.

The model is built from the layout with every part the check adds at a help level (a run's `sim` phase:
`fo phase runs/<run> sim --level L1c`), or exported by the check from the game right after building it; the two give
the same model on the layouts checked both ways.

```bash
fo phase runs/<run> sim --level L1c                       # the run's test copy in the flow model, at a help level
fo-check runs/<run> <flags> --export-only                 # build in the game, export check/flow_sim_model.json, stop
flow-sim runs/<run>/check/flow_sim_model.json --hours 12 --chain --report out.json
flow-sim compare <run> [--hours H]                        # against the game's report or a live run
flow-sim replay <run> [--hours H]                         # a past run, rebuilt with the code of its day
```

`--chain` prints what each stopped machine down the target's chain lacks at the end, with what its flow combinator
decided (`--chain-every H` every H game hours); `--where ITEM[,ITEM]` where items sit (machines, belts, chests);
`--trace-machine ID` what a machine's flow combinator read and decided each period; `--trace-seg ID` a fluid
segment; `--dump` every machine, segment and inserter; `--flow ITEM[,ITEM]` each maker and user of an item or fluid against its
plan; `--seed N` another start for the inserters' shuffle and random products (one seed gives one run: the maps and
LuaJIT's string hashes have fixed seeds: .cargo/config.toml at the repository root sets them for the build). The report has crafts by game hour, each recipe against plan, what ports took and sources gave, what was
voided, relieved, seeded and handed in.

`--diagnose` lists what holds a factory back: machines mostly idle and why their combinators kept them off (waiting
for nobody, at their rate cap, ...); machines bound by their inserters (starved or full while their inserters swing
all the time: a layout fault); machines that stopped for good; waits no maker answers (a wiring gap of the check's
builder, or a loop of its own); fluids at the wrong temperature; belt queues no inserter takes from; machines
standing full and who takes their products; the stock of every loop item by hour, with the loops that ran dry; what
ports and relief exits took while machines stood short of it; each item's balance. `flow-sim sweep` runs
variants of the flow program (literal edits of flow.lua) over several models and seeds and prints each variant's
verdicts and share of plan, so that a rule change is judged on more than one run's luck.

How close it is (2026-11-29): every past check run replayed with the code of its day gets the game's verdict, 10
of 10 (automation and military at L0, L1 and L1c, Py science 1 at L1 and L1c, one of them a fail in both, and
logistic science at L1c), with 44 to 50 of 50 (Py 1) and 13 of 13 (automation, military) recipes within 30% of the
game. Py science 1's pack crafts by hour are 58, 48, 24, 25, 24 against the game's 59, 46, 25, 24, 25; logistic
science's 8, 7, 7 against 10, 8, 9, with 285 of 385 recipes within 30% over three hours. A big looped factory still
parts from the game in its details within minutes (threshold rules on small amounts), so where the model and the
game disagree on a new layout, the game decides. Machine behaviour was measured in a sandbox game where it
mattered (`fo-check sandbox`): an assembler stops taking input once its output holds the
insertion limit's crafts (3 gears at 0.667 s a craft, 2 crafts for slow recipes); a machine's one-way fluid box
fills before its pipes, a pass-through box is part of the segment; a segment shares fluid among its input boxes by
the order they were built; "include in crafting" counts the craft's fluid; inserters' swing times and a bulk
inserter's 6.8 ticks per item onto a belt. What is known
and open is in `docs/FLOW_SIM_CONTEXT.md`.

## More layouts

Cryogenic science at 0.5/s (Space Age, Aquilo), heated: five cryogenic plants in two blocks fed ice, lithium plates
and cold fluoroketone, hot fluoroketone leaving. Each block was searched with a heat lattice every seven rows, and
one heat network over the factory joins their pipes and keeps every corridor belt and pipe warm: 29 x 35 in about
6 minutes ([job](docs/examples/aquilo_cryogenic_science.json)). Heat comes in at one heat pipe on the east side,
listed as `heat_ports` in [ports.json](docs/examples/aquilo_cryogenic_science/ports.json). Not built in game yet.

![Cryogenic science, heated](docs/examples/aquilo_cryogenic_science/best.png)

Electromagnetic science at 1.5/s (Space Age, Fulgora): electromagnetic plants with assemblers, chemical plants
and an oil refinery, no machines from other planets. Fulgora's real input is scrap, and a recycler turns it
into about a dozen products at once, too many for one block to take out, so the block is fed what Fulgora's
recyclers deliver instead: holmium ore, ice, stone, batteries, plastic, iron and copper plates, copper cable,
plus heavy oil from the ocean.

![Electromagnetic science](docs/examples/electromagnetic_science/best.png)

Built in game:

![Electromagnetic science, in game](docs/examples/electromagnetic_science/in_game.png)

Metallurgic science at 4/s (Space Age, Vulcanus), from what Vulcanus has: lava, calcite, coal, tungsten ore and
sulfuric acid. Foundries melt lava into molten iron and copper and cast tungsten plate and carbide, chemical
plants make carbon from coal. Melting lava leaves stone, which leaves the block as a by-product (33/s); the job
lowers `planner.surplus_cost_item` so the planner lets it go instead of turning it into landfill or walls.

![Metallurgic science](docs/examples/metallurgic_science/best.png)

Built in game:

![Metallurgic science, in game](docs/examples/metallurgic_science/in_game.png)

Agricultural science at 5/s and carbon fiber at 5/s (Space Age, Gleba): biochambers fed nutrients, foundries and
chemical plants. Yumako and jellynut seeds come out as by-products of processing the fruit (here 0.49 and 0.06
seeds/s, through output ports); to get more, add them to `targets` with the amount you want (for example
`{"name": "yumako-seed", "amount": 2.0}`), and the planner processes more fruit to make them.

![Agricultural science and carbon fiber](docs/examples/gleba_agricultural_carbon_fiber/best.png)

Built in game:

![Agricultural science and carbon fiber, in game](docs/examples/gleba_agricultural_carbon_fiber/in_game.png)

Six science at 1/s each from ore (618 machines), with the floorplanner that arranges blocks in any 2D layout: 44 blocks of at most 15 machines, about
30 s of search each, belts packed to the limit (two items per corridor belt where they fit a lane each), then 10
minutes of compaction squeezing corridor lines out and refloorplanning. 165 × 182 = 30,030 tiles. Block rotation, lane pairs and the multi-block fluid pipes are all in use; pass-through
chains were tried and left off (31,152 tiles with them).

![Six science from ore, 44 blocks](docs/status/six_science_ore_44_blocks/best.png)

The same job with blocks sized by weight (`max_machines` 15 as a target, see [the split](#big-jobs-a-factory-of-blocks)):
smelting blocks grow to about 29 furnaces while mixed blocks keep about 15 machines, so 28 blocks instead of 44 and
133 ports between blocks instead of 159. 163 × 176 = 28,688 tiles, against 30,438 for the 44-block split run with
the same code and budget (5.7 % smaller). The blocks themselves take 6 % more room (19,402 tiles against 18,258);
the corridors 24 % less (9,286 against 12,180). Merging neighbouring blocks on top of it (`merge`, 70 minutes)
found nothing smaller: merged blocks are about 25 % smaller than the box around their two halves, but each merge
changes the factory by less than floorplanning varies from one try to the next.

![Six science from ore, 28 blocks](docs/status/six_science_ore_28_blocks/best.png)

Six science from plates with blocks of at most 15 machines: 13 blocks, 92 × 107 = 9,844 tiles after 10 minutes of
compaction.

![Six science from plates, 13 blocks](docs/status/six_science_plates_13_blocks/best.png)

Six science at 10/s each from ore, five times the [2/s factory](#in-game-2-sciences-for-9-hours), with four
productivity-module-3 in every machine (two in furnaces) and beacons of two speed-module-3, up to 2 per machine:
959 machines (606 electric furnaces, 307 assemblers, 36 chemical plants, 10 oil refineries) and 956 beacons in 34
blocks sized by weight (`max_machines` 16; smelting blocks grow to 43 furnaces), 279 × 291 = 81,189 tiles. Crackers
work only on surplus oil, through one storage tank. The first run took 10 h 10 min and ended at 278 × 294 (81,732
tiles); resuming it twice (1 h 26 min and 5 h 16 min more) shrank it by only 0.7 %, so the first run was already
close to what this code finds.

| | 2/s, no modules | 10/s, modules and beacons |
|-|----------------:|--------------------------:|
| Machines | 1,220 | 959 + 956 beacons |
| Area | 54,510 tiles | 81,189 tiles (1.49 times) |
| Tiles per science pack/s | 4,543 | 1,353 (3.4 times denser) |
| Ore, stone and coal per science pack | 37.7 | 14.8 (61 % less) |
| Crude oil per science pack | 35.6 | 8.5 (76 % less) |
| Entities | 21,508 | 27,297 |
| Belts / undergrounds / inserters | 8,798 / 6,162 / 2,921 | 10,748 / 9,520 / 2,874 |
| Modules | 0 | 2,462 productivity-3, 2,028 speed-3 |

Five times the output takes fewer machines (plus about one beacon each) and only half again the area. Without
modules the same 10/s would need about 6,100 machines. Productivity also cuts what comes in: 454 iron ore, 229
copper ore, 135 stone and 68 coal per second, 511 crude oil and 1,026 water: about twice the 2/s factory's ore for
five times the science.

![Six science 10/s with beacons, render](docs/examples/ten_science_beacons/best.jpg)

Built in game:

![Six science 10/s with beacons, in game](docs/examples/ten_science_beacons/in_game.jpg)

## License

Copyright © 2026 Filip Hostinský. Licensed under the [GNU General Public License v3.0](LICENSE): you may use,
change and share this program, including commercially, as long as anything you distribute that is based on it
is also released under GPL-3.0 with its source code. `recipes.json` is extracted from Factorio's game data,
which belongs to Wube Software and is not covered by this license.
