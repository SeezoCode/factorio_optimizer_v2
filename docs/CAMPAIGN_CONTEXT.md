# Py science campaign: persistent context

This file is the working memory of the campaign that started 2026-11-26 23:00 UTC in a Claude Code cloud
session. It is written so that work can resume from it alone (after a context reset or in a new container). Keep it
current; the log of what was tried is [CAMPAIGN_LOG.md](CAMPAIGN_LOG.md), the results table is in the
[readme](../readme.md#py-science-campaign) and the detail per science in [PY_SCIENCE_PROGRESS.md](PY_SCIENCE_PROGRESS.md).

**Since 2026-12-06 the optimizer is the Rust workspace alone**: the Kotlin program and the Python tools were removed
(they are in the history up to commit a1f46bc). The Environment, Tools and help-level sections below give today's
commands; the dated notes under "Current state" keep the commands as they were run then. Old to new: the /opt/fo
snapshots of `./gradlew installDist` → `cargo build --release -j 2`; solve.sh, solve_queue.sh → `fo run <job>` (or
the `fo serve` queue); resume.sh → `fo phase <run> blocks`; verify.py → `fo-check`; go.sh → `fo-check <copy>
<flags>` or `fo phase <run> check`; launch.py's levels → `--level L`; tag.py → `fo-check tag`; live.py and
probes/lua.py → `fo-check live`, `fo-check probe`; probes/sum.py, chainlive.py, sa.py → `fo-check sum`, `fo-check
peek --chain`, `fo-check samples`; samp.sh, samp_bash.sh → `fo-check probe ... --every S --append FILE`; stop.sh →
`fo-check stop`; the tools/flow-sim scripts → `flow-sim compare|replay|sweep|...`; progress.py → `fo results`;
builds_page.py (the builds page below) → the Results tab of `fo serve`. The mods moved from tools/ to mods/
(factorio-optimizer-verify, factory-flow, flow-combinator, factorio-optimizer-exporter, flow-sim-probe).

## The task (from the user, 2026-11-26)

- Make **every Py science work**: the 11 jobs in `jobs/py_sciences/` (automation, py-1, logistic, py-2, military,
  chemical, py-3, production, py-4, utility, space), each at 0.02 packs/s.
- **Start with a lot of help from the check/mod and work down to fair in-game mechanics** where a science holds.
- Progress table in the readme plus a detailed explanation; report each science that is conquered.
- This file as persistent context; [CAMPAIGN_LOG.md](CAMPAIGN_LOG.md) for what was tried, what worked, what not.
- Save storage: no images (`FO_NO_IMAGES=1`, see below).
- Give the user a link to look at the builds: **https://claude.ai/artifact/7rqXsL9UZFaMF8m7fdcyEk** (private to
  the user). Rebuild with `python3 tools/py-campaign/builds_page.py <scratchpad>/builds` and republish that
  folder's `index.html` with `root` = the folder and `files` = `status.json` plus every `data/<science>.json`
  (same file path keeps the URL; from a new session pass the URL as `url`).
- Keep-alive: the user worries the container stops after 30 idle minutes. Three hourly scheduled check-ins fire
  into this session at :07, :27 and :47 (trig_01Ea9ZbET52dNvSMRFxCnHL7, trig_018cG15oJoz8fTM8NfK78W9W,
  trig_01Sx2onJBB9rXDpDoAhCujUu). Delete them at the end (2026-12-06 19:00 UTC report).
- Use all the CPU. Let runs take as long as they need.
- **Belts only, no robots** (user, 2026-11-26 23:26): layouts must be belt-built; **sinks are allowed**
  (`blocks.local_sinks`: by-products end in a chest or Py's fluid void beside their block).
- **Chemical and below first** (user, 2026-11-27 16:00): make sure automation, py-1, logistic, military, py-2 and
  chemical work before continuing with py-3, production, py-4 (utility and space were stopped earlier).
  Production's stitch is paused (SIGSTOP, pid in `pgrep -f resume=solves/production`), py-3 runs at the queue's end.
- Push only to the branch `claude/practical-davinci-i6iqkj-6m4aie` (the user chose that; not main).
- **Do not stop** unless (a) stuck and progress stalls, (b) a very important decision, (c) the deadline: then
  report progress. The user is in exam season and will not intervene much. The deadline was 2026-11-29 20:00 CET;
  **the user extended it to 2026-12-06 20:00 CET (19:00 UTC)** (2026-11-29 10:10 UTC).

## Phase 2 (from the user, 2026-11-29 10:10 UTC)

"once that's done, could i ask you to work the sciences, and make them work? like fixing the loop issues, or doing
structures so that lower levels work (L1 is sufficient)? maybe like circuit network controlled factory through a
lua combinator mod (so it's not gigantic) and maybe some structure changes so that... i'll extend the deadline from
sunday 20:00 to next sunday 6.12 20:00"

- Goal: each science passes at **L1** (real built parts, the factory run by circuits; no script switching machines).
- "Once that's done": the last round of phase 1 runs (ending about 17:30 UTC on the 29th) finishes first.
- **The Lua combinator**: our own small mod (downloading one needs the user's mod portal login; the user may push
  one to the `mods-upload` branch instead). Fair use: its script reads only the signals wired to it and writes only
  its own output signals (plus its own memory); machines, inserters and belts act on circuit conditions as a player
  would wire them. Starters only as a player's one-time kit in the warm-up.
- Plan: (1) the mod; (2) why logistic stands at L1 (barrel distribution, the tin cycle) in detail; (3) the flow
  mod's rules (pull, quotas, loop first, shares, gates) as wired combinators, built by the check from the plan
  (level L1c); (4) structure fixes where a rule cannot be wired (barrel distribution by plan, loop buffers, planner
  rings); (5) logistic, then py-2, chemical, py-3 at L1; then production and py-4's stitch if time is left.

## Overnight instructions (from the user, 2026-11-29 ~22:40 UTC)

- "okay, i'll leave it to you overnight. if you haven't, build a lot of diagnostic tools in the rust model. i would
  like to ask you to have at least one game instance running (as a check) and with the remaining 3 threads do
  whatever you need to. work on fixing the layout issues and improving the layout designer, then continue with the
  original goal until 6.12"
- So: **at least one Factorio check running at all times** (a confirmation of what the model says); the other 3
  cores for the model, its diagnostics, layout fixes and the layout designer (the Kotlin planner/solver), then the
  sciences at L1 until 2026-12-06 19:00 UTC (report then; delete the three keep-alive triggers).

## Environment (cloud container, 4 cores, 16 GB, ~60 GB disk allowance)

Set up as in [CLOUD_SETUP.md](CLOUD_SETUP.md); the container is lost when the session ends, so redo it there.

- Build: `cargo build --release -j 2` (HiGHS and LuaJIT need cmake, g++ and libclang-dev; SCIP, downloaded prebuilt,
  libgfortran5) gives
  `target/release/{fo,fo-check,flow-sim,plan-sim}`. Keep `-j 2` while game checks run: the cores are shared.
- Factorio 2.1.24 headless `/opt/factorio`, mods `/opt/factorio-user/mods` (23 Py mods; graphics mods without
  images from branch `mods-upload`), `/usr/share/factorio -> /opt/factorio/data`.
- `FACTORIO=/opt/factorio/bin/x64/factorio FACTORIO_USER_DIR=/opt/factorio-user` for `fo-check` and
  `fo export-data` (these are also their defaults on Linux).
- The shell profile cannot be edited (blocked); set variables per command.
- No pictures are written (the browser UI, `fo serve`, draws every layout).

## Tools of the campaign (`fo`, `fo-check`, `flow-sim`)

- Solve: `fo run jobs/py_sciences/<science>.json --name <science>_<suffix>` makes `runs/<science>_<suffix>/` and runs
  plan, split and the block search (`--limit S`, `--until-stopped`); a factory of blocks is stitched on command
  (`fo phase runs/<run> stitch`, then `fo phase runs/<run> emit`). More block time: `fo phase runs/<run> blocks` (it
  goes on from the saved layouts). Steering: `fo cmd runs/<run> blocks "limit +600"` (or the page).
- Queue: `fo serve --cores 4` keeps the cores busy with queued phases, each with a time limit; the queue is in
  `runs/queue.json`.
- A game check at a level: `fo phase runs/<run> check --level L1c [--check-flags "..."]` (into `check/`, with the
  verdict), or `fo-check <folder> --level L1c <flags>` on any run or old check folder. A stopped check saves a
  checkpoint and goes on from it when started again (`--resume`; the check phase unless `--fresh`).
- The flow model first: `fo phase runs/<run> sim --level L1c` (minutes; `sim/verdict.json`), `flow-sim` for more
  (`compare`, `replay`, `sweep`, `verdicts`, `series`; README "The flow simulator").
- Watching: the page's Live panel, `fo log runs/<run> --follow`, `fo-check running`, `fo-check sum <check>` (packs by
  hour of a live or finished check).
- Probes in `mods/factorio-optimizer-verify/probes` (README there): `fo-check probe <check> <probe.lua>`; queries in
  `mods/factorio-optimizer-verify/live`: `fo-check live <check> <query.lua> [--mod flow-combinator]`.
- The results table: `fo results --legacy solves --write readme.md` (between the campaign markers; `--legacy` adds
  this campaign's old check folders in solves/).

## Help levels (most help first)

| Level | Name | Flags (`Level` in crates/fo-check/src/options.rs) | Warm-up / measured |
|---|---|---|---|
| L5 | fed | `--prime-full --feed-short full --void-full` | 1 h / 3 h |
| L4 | ideal | `--prime-full --flow --virtual-bots --vb-fluids --meter 1.02 --meter-start --void-full` | 2 h / 6 h |
| L3s | rules + starters | fair set without `--seed-stop`, + rule set + `--seed-through` (loop starters all along) | 2 h / 10 h |
| L2s | mod + starters | the same with the factory-flow mod (`--flow-mod`) in place of `--flow` | 2 h / 10 h |
| L1s | built + starters | L1 + `--seed-through` (starters all along) | 2 h / 10 h |
| L3 | rules | fair set + the rule set (script) | 2 h / 22 h (big factories 10 h) |
| L2 | mod | fair set + `--flow-mod` + the rule set less `--flow` | 2 h / 22 h (big factories 10 h) |
| L1c | circuit | fair set + `--circuit`: a flow combinator (mods/flow-combinator) beside each machine runs the flow program on its wires (the machine's own red network; the bus over the poles); real parts, a programmable combinator | 2 h / 10 h |
| L1 | built | fair set + `--pull-built --self-exit-built --reserve-built --reserve-self` (real parts only; before 04:35 on 11-27 it had `--flow --no-pull --pull-built`: those runs are level L1f) | 2 h / 22 h (big factories 10 h) |
| L0 | plain | `--prime-all` only | 2 h / 22 h |

Ranking for "fairest pass" (`fo results`; launch.py and builds_page.py then): L5, L4, L3s, L2s, L1s, L3, L2, L1c, L1,
L0 (a level with starters all along counts as more help than any level without). Extras a run adds (`--loop-deep 7`,
`--carrier-kit run`, `--rate-cap 1.5`, ...) are listed per run in solves/<run>/cmd.txt; check fixes (place chests,
ground pickup, relief limits, heated fluids, the kit's bootstrap) apply to every run started after them.

Fair set: `--prime-all --carrier-kit --seed-stop 7200 --real-voids --relief --relief-exits --exit-catalyst` (a warm start, empty
carriers and loop starters in the first two hours only, Py's own voids for fluids, overflow exits built from real
parts). Rule set (from the night logs of 2026-11-17 to 11-25): `--flow --quota-window 1800 --loop-first --out-share
--rate-cap 2 --cap-slow --cap-fill --loop-stock 2 --reserve 4 --loop-keep 2 --loop-share --loop-fluids
--loop-keep-time 3600 --quota-catalyst --loop-short-on --loop-short-reach --loop-dead-end --seed-carrier-cut
--share-wait-on --seed-own-wait --relief-own-jam --splitter-priority`. The exact command lines of the desktop runs
were lost with the desktop's scratchpad; this is reconstructed from the logs.

"Works" at a level: the check's verdict passes (every machine crafted, the pack at its planned rate within 5% at the
port over the measured window) over the level's full measured window.

## State before the campaign (from the night logs, desktop, 10 cores)

- Py science 1: 24 h at plan on fair help, under the check and the mod (2026-11-18).
- Logistic science (2% margin layout): 24 h passes, 4 of 6 check runs and 2 of 2 mod runs (2026-11-23/24).
- Py science 2: at plan 2 to 3 h after starters, then stops (long belts, loops with no margin).
- Chemical science (2% margin): at or above plan to hour 7 to 10 (fish loop), 2026-11-25.
- Automation science: passes alone and under the mod (2026-11-09).
- Military, py-3, production, py-4, utility, space: no record of a run that made packs. Production science made 0%
  in the ideal-transport model unless every machine is held to its plan (WHY_NO_SCIENCE.md).
- None of the desktop's layouts (`solves/`, not in git) came along: everything is solved again here.

## Current state

(Rewrite this section as the campaign goes; history is in CAMPAIGN_LOG.md.)

As of 2026-12-05 02:50 UTC (the campaign ends 2026-12-06 19:00 UTC; the cloud container only, 4 cores):

- **The user's Mac is disconnected** (the user, 2026-12-03): do not use it. Keep 4 cores busy (game checks first),
  a Monitor armed (re-arm at each 30-minute expiry). The container restarted twice on 12-02 (~23:33, ~00:33 UTC):
  restart killed checks with their start scripts in the scratchpad.
- **Every model result before 2026-12-03 03:36 UTC is optimistic.** Exports and circuit rules read a product's
  `probability`; Factorio 2.0 has `independent_probability` (+ `shared_probability`). Fixed (prob_of() in
  tools/factorio-verify/control.lua and tools/factory-flow/control.lua); tools/flow-sim/fix_probs.py patches an
  export from data/pyanodon.json, product by product in the game's order (run it on any export made by a check
  started before the fix). Its first version (03:47-10:05 UTC) matched duplicate products by name and gave a
  recipe's sure copy the chance of its other copy (moondrop-seeds-mk02's 2 sure seeds at 0.5, moondrop-seeds' 7
  at 0.25): model runs on patched exports in that window under-count farm loops (py2 without starters "died" on
  the moondrop seed loop because of it). Exports made by checks started after 03:36 were always right. The
  planner was always right (Kotlin `chance`). The model's `--seed-stop=S` runs an L1s export as L1c.
- Corrected model: chem_g12s's export 59.8% (matches the game, stalled at the nuclear sample: pu-238 is 1 in 100
  salt-solution crafts, and the silicate chain under it steps in lockstep); logistic's full mix on logi_cx 0 of 2
  (68%, was 27 of 30). Game results stand: logistic L1c PASS (logi_g12g; again on the right odds + share_strict: logi_g12k, 12-03), py1 L1c, automation, military; py2 L1s PASS (py2_g12e).
- **py2 L1c PASS at the fair 2 h warm-up** (py2_g13b, 02:45 UTC 12-05: 100.0%, 12 of 12.2 in the last 3 h; py2_g13a,
  3 h warm-up, passed too). No game check running; nothing left in reach this campaign beyond the report (py3: not
  capacity, 15% faster machines no better; chem L1c: needs a barrel maker in the plan; production: no stitch).
  Keep-alive (12-05 09:00): scheduled tasks are still refused ("only bound to its own computer"), so a background
  wait (until 2026-12-06 18:30 UTC, 2 h timeout) re-invokes the session every 2 h; re-arm it each time; at 18:30
  write the final report (fairest pass per science, what moved, what stopped where and why, builds page, blueprints).
  **chem L1s PASS in the game** (chem_g12w, 19:52 UTC 12-04: 96.1%, 19 of 18.4 crafts in the last 3 h). **Running** (07:40 UTC 12-04): three game checks. chem_g12w (done: PASS; chem L1s by circuit + ahead=3 + share_strict +
  busy_free=0.9 + share_hands + share_sources + fill_cap 2 + rate_cap 1.1 + mean crafts; restarted 00:56, ends ~18:40
  UTC; on plan at game hour 4.3; the model 4 of 5 seeds, mean 97.6%). chem_g12y (chem_g12w + cap_n 20; ends ~21:00).
  **py2_g13a** (py2 true L1c on py-science-pack-2_nb2, block 19 re-searched under route.last_user_below 0.5 +
  route.last_user_loop; py2's rule set + cap_n 20 + loop_keep 4; 3 h warm-up (an extra over the fair 2 h), then 10 h;
  started 07:37, ends ~02:00-03:00 12-05; the model 5 of 5 seeds PASS 100.0%). **py2_g13b** (12:12; py2 fair L1c:
  py2_g13a's set with loop_hold_s 900 instead of 300 + loop_out_cap 1.5 with loop_out_short (outside users of a loop
  capped at 1.5x plan only while the loop is short), the fair 2 h warm-up; the model 2 of 4 seeds, the failures the
  fish loop running dry at hour 8; ends ~05:00 12-05). Four checks on the four cores: model work waits for
  chem_g12w's end (~18:45). Start scripts: scratchpad/start_chem_g12w.sh, start_chem_g12y.sh, start_py2_g13a.sh,
  start_py2_g13b.sh (each takes `resume`). **py1 at L0 PASS** (py1_L0b, 23:10 12-04: pure L0 on a blueprint carrying
  the moss farm's self-exit, 97.5%; py1_L0s, L0 + the check's self-exit, also passed). chem fair L1c in the model
  32.4% (the kit through: 85.5%; no barrel maker in its plan): chem stays at L1s. Builds page republished (v10,
  00:00 12-05): runs now map to layouts by blueprint string (chem_cx3 = chemical m3, logi_sh = logistic m2, py2_cx4 =
  py2 m2b), the L1c column, py1's L0 blueprint button; republish after the py2 verdicts (`builds_page.py <dir>`, then
  publish index.html + status.json + data/*.json to the same URL). chem L1c (true) is
  parked: its barrels drift between the barrel loops (the water-barrel loop over plan, the tall-oil loop starved);
  closing every belt end in the model gives 40.6% only. py2's L1c fix (12-04): the fish loop's stock queued past its
  own breeders (layout), then outside users over plan (loop_keep 4 lets the loop grow to carry them).
- **Checkpoints**: the check saves the running game every 20 real minutes to <out>/checkpoint; after a container
  restart start it again with `--resume` (`fo phase <run> check` does unless `--fresh`; then: the scratchpad's
  `start_<solve>.sh resume`, which passed --resume and appended to verify.out). Keep functions out
  of the verify mod's storage (a save cannot hold them; the server dies).
  New since 20:00: share_hands (a maker's direct handover in its output shares), fix_crafts_mean.py (tag.py tags the
  max crafts of a recipe's machines: chem's fish breeders 175% of plan; to be changed to the mean).
  Start scripts: scratchpad start_<solve>.sh (re-run one after a container restart, renaming the old verify.out).
  `ahead` (a working machine asks while it holds under N crafts' worth) is not more-is-better: chem 2: 76.6, 3: 92.6,
  4: 51.3%. A java planner here ignores nice (it took a whole core from the checks at nice 19): pause one with
  kill -STOP while four checks run.
- **Live game queries**: `fo-check live SOLVE QUERY.lua [--mod flow-combinator] [--set K=V]` (then live.py) finds a
  running check's server and runs Lua over RCON; queries in mods/factorio-optimizer-verify/live/ (why.lua: every cell's
  decision, run with --mod flow-combinator; walk.lua: a machine chain behind items, --set 'ITEMS="a,b"'; trace.lua:
  a belt from a position; cell.lua: two cells' bus channels; probs.lua: every recipe chance to script-output).
  Factorio 2.0 API notes: defines.inventory.crafter_input/crafter_output; get_fluid_contents() (not fluidbox);
  underground neighbour via pcall.
- py3 parked at L5 (the nuclear transmutation loop); chem at L5 (fed) until a circuit pass in the game.

**The user's Mac (from 2026-11-30 23:50 UTC, all 10 cores until the user says stop)**: attached via Remote Control
(folder IdeaProjects; Bash/Read with `_host: filips-macbook-air-2`, zsh, 10 min per foreground command; background jobs
there never notify: start them with nohup and read their output files). Work copy: ~/IdeaProjects/fo_bench, a clone of
this branch (push here, then on the Mac `git fetch --no-tags --depth 1 origin <branch>`, rev-parse, `git diff --raw HEAD
<sha>`, `git checkout <sha>`, `tools/flow-sim/bench/unpack.sh` for models in tools/flow-sim/bench/models). Sweeps:
`FLOW_SIM_SCRATCH=.../fo_bench/tmp nohup python3 tools/flow-sim/sweep.py ... --jobs 10 > sweeps/mN.txt &`. Speed: 4 runs at
once 76x each (303x together), 10 at once about 35-47x each; one seed gives the same run there as here.

As of 2026-12-01 09:50 UTC: **eased out at the user's request (no new runs)**. Still running: game checks logi_g12c
(ends ~14:30 UTC) and logi_g12e (ends ~21:00 UTC, the rate-cap mix); sweep55 (catalyst_fill, logistic seeds 2, 11).
Logistic 12 h model with relief_keep + fb_cap 8 + target_cap 1.1 + rate_cap 1.5: 9 of 12 seeds pass. New opt-in
catalyst_fill (speaker losses at the mukmoux renderers' relief exits). On the Mac the queue wrappers queue_m2.sh,
queue_m3.sh and m12.sh are left for the user to stop (the classifier refused kill).

As of 2026-12-01 08:40 UTC:

- **Logistic's late deaths found and (in the model) mostly fixed.** The cause was an over-plan cascade. "Behind"
  passed up every chain however far ahead each maker was (mem.fb), so one machine behind its plan uncapped everything
  above it. Logistic's sulfuric acid / rare earths / chromite sand / chromium cycle ran at 100-500x plan, drawing
  cyanic acid, meat, the mukmoux web and the guar seeds. New opt-in rules in flow.lua:
  - `fb_cap` (a maker past N x its plan passes no "behind" up), plus `fb_cap_after`;
  - `quota_fluid_off` (a fluid user over its quota stops while one within quota is short).
  With `relief_keep=true,fb_cap=8,target_cap=1.1,rate_cap=1.5`, logi_cx 12 h passed seeds 3, 7 and 8, all of which
  failed without the rate cap; Mac M12 runs seeds 1, 2, 4-6 and 9-12. Without the rate cap: 5 of 8.
- **Game checks**: logi_g12c (relief_keep + free_keep, ends ~14:30 UTC; the model says it dies at hours 8-11) and
  **logi_g12e** (the setting above, started 08:35 UTC, ends ~21:00 UTC).
- **py2**: py2's bacteria-1 loop (10 in, 11 out) starves once its starters run down. The best mix so far: relief_keep
  + fb_cap 4 + loop_quiet + loop_fluid_off + loop_keep_first: seed 2 100% alive, seed 1 100% thinning, seed 3 70.8%.
- **Chemical**: fb_cap does not help (27.9, 23.8% vs base 32); its death is elsewhere (hour 3).
- **logi_m15** (15% planner margin) set aside: the per-machine plans inflate about 8x and the mukmoux web stays exact.
- **Mac**: fo_bench is at f5b1517 (not checked out further without the user). New flow.lua rules go in as sweep.py
  `old=>new` replacements of that file (see sweeps/m8.sh-m12.sh there). New models come over as blobs: `git fetch`
  there, then `git show <sha>:tools/flow-sim/bench/models/X.json.gz | gunzip > solves/X/flow_sim_model.json`.
  The solver also builds there (`./gradlew installDist`). Its classifier has refused kill/pkill and once a plain
  `cat m11.txt m8.txt; ps ...`: read result files with Read (_host) instead. M8 (fb_cap without the target cap)
  printed nothing for hours: some variant runs very slowly.

As of 2026-11-30 22:20 UTC: **no keep-alive scheduled tasks any more** (deleted on the user's OK so that their Mac
can be attached; a computer cannot be attached while scheduled tasks are pending). Keep a Monitor armed at all times
(they wake the session at their 30-minute expiry). The final report is still due 2026-12-06 19:00 UTC. The user's Mac
(Filips-MacBook-Air-2, Remote Control folders IdeaProjects, remarkable, factorio_optimizer; the user chose **IdeaProjects**) may be used only once the
user says so: request_computer_folder, then run the model's sweeps there (needs the repo and a Rust toolchain).

As of 2026-11-30 14:30 UTC (the campaign ends 2026-12-06 19:00 UTC):

- **Game check**: py2_g12b (py-2 L1c, `--circuit-set gain_keep=true,relief_keep=true`, ends ~23:30 UTC): pack crafts
  by hour 5, 4, 6, 5 so far (plan ~6.1, model 7, 6, 6, 6): near 90% in the measured hours.
- **The model is deterministic** (fixed hasher, LuaJIT PRNG seed 0): one seed, one run; compare variants on seeds.
  New tools: `--flow ITEM` (makers/users against plan, with the cells' decisions), `--diagnose` section 8 (an item
  queued on a belt past a machine short of it), the report's timeline gives per-recipe crafts per hour.
- **Flow rules in test (all opt-in params)**: behind_slow (a slow machine judged behind over the time three planned
  crafts take): logistic 8 h with relief_keep 85.3% mean over seeds 1-3 (relief_keep alone 58.1): the best logistic
  candidate; seeds 4-6 in sweep22, py2 in sweep23. fill_cap_main N (a main product's fill stops at N x plan): chem
  39.5% mean with 4 (base 23.8), with behind_slow 42.5; on logistic it steadies but slows the start (fill_cap_after,
  the cap from N s after the cell's first run, in sweep21).
- **Over-plan cascade** (why factories die): `behind` over ten minutes made slow machines always "behind", and fill
  lifted their makers' caps (logistic barrels at 3-5x plan on scarce steel; chem's 0.0001 crafts/s melamine maker at
  177x plan on cyanic acid and ammonia).
- **Items queued past their users** (py3 above all): a maker crafts a batch for one ask, the user takes its one-craft
  stock, the rest rolls to the belt's end. Designer `route.last_user_below` (opt-in) puts a slow chain's biggest
  consumer last; py-science-pack-3_m3 (block 10 re-searched with it, 737 x 748, export py3_m3s) put the hot-air
  maker last, but py3 is psc-limited (stem cells from bones, chitin, mukmoux fat) and dies at hour 3 either way.
- Designer snapshot /opt/fo/1203-1911 (`current`; 1130-1228 + the planner's first-solve limit and dual-simplex fallback, FO_LP_DUMP). Build with JAVA_HOME=/opt/jdk/jdk-25.0.5.1+2 (see Setup).
- Log times: take them from `date -u`, not from memory (several were ahead and were corrected).

As of 2026-11-30 10:40 UTC (the campaign ends 2026-12-06 19:00 UTC):

- **Game check**: py2_g12b (py-2 L1c with `--circuit-set gain_keep=true,relief_keep=true`, 2 h + 10 h; started 09:25,
  0.9x real time, ends ~22:30 UTC). logi_g12 (logistic, old shares) stalled at game hour 5 as the model forecast.
- **Flow program**: relief_keep (an item a channel or hand-over asks for is not relieved) is the morning's key rule:
  py2 70.8% -> 97.7-100% over 12 h, logistic's death moves from hour 5 to hours 9-11. gain_keep (a cell behind on a
  net-gain own ingredient keeps making it) helps py2. Both opt-in via `--circuit-set`; candidates for defaults.
- **Model**: the "kept on to the end" rule is in main.rs (80% of plan over the last quarter). Runs of one seed still
  differ between processes (HashMap order): judge over seeds and the full 12 h, never 3 h.
- **Logistic**: balanced shares (share_flow) + relief_keep: 96.1, 77.4, 76.8% (seeds 1-3), ending at hours 9-11 on the
  animal loop (bones -> bonemeal -> sap trees -> saps -> mukmoux food -> calves -> mukmoux -> render -> bones).
- **Chemical** (m3 layout): dies at hour 3 in the cobalt-extract / cyanic-acid / ammonia chain; sweep17 tests rkgk.
- **py-3**: lives to hour 4 after the splitter->splitter model fix; next limit the gas bladders.
- Waiters: `pgrep -f` in `bash -c` matches itself; use `pgrep -f '[v]erify.py ...'`.

As of 2026-11-30 04:50 UTC (overnight, on my own; the campaign ends 2026-12-06 19:00 UTC):

- **Game check**: logi_g12 (logistic L1c, the 00:37 code, 2 h + 10 h, the full window; ends about 13:00 UTC). Its
  build has the night's first builder fixes but not the balanced shares (share_flow came at 01:32).
- **Builder (control.lua) since**: share_flow (plan shares balanced over all makers and users; on). In the model it is
  the night's best change: logistic 4 of 4 seeds PASS (old build 2 of 3), py2 88.5-100% over 6-8 h (old 77-89%),
  the fish loop holds. **The next game checks should use it.**
- **Flow program (flow.lua) opt-in rules**, all off by default: loop_keep_first (broke logistic), fill_main (hurt
  logistic, chem), fill_cap (neutral), loop_quiet, loop_out_one, loop_route, loop_fluid_off (py2 seed 1: 100% over 6 h;
  in sweep7 over seeds 2-4), behind_slow (one seed, worse). Sweeps in the scratchpad (sweepN.txt).
- **Designer**: route.port_one_chain (on; an item a block gets through one port and also makes: one chain), route.
  port_whole_share (0, off). Snapshot /opt/fo/1130-0300 (current) has them. `--keep-plan` resumes on a saved plan.
  chemical-science-pack_m3 = m2 with block 15 re-solved (lime no longer on coal-phenol's coke belt), 521 x 468:
  in the model it doubles the first two hours, then stops in the cobalt-extract/cyanic-acid/ammonia chain.
  Block files: resume/block_N.json counts from 1, split.json's block list from 0.
- **py2 in the model** (py2_lr = py2_s1's layout with today's builder): ends at hours 7-9 on a loop each time (fish,
  bacteria-1, ...), at 88-100% over the measured hours so far.
- Next: read sweep7 (loop_fluid_off over seeds); if it helps, make it the default; then a py2 game run (share_flow +
  the rule) as the second check; chem: the ammonia supply and the cobalt-extract reach (designer).

As of 2026-11-29 22:00 UTC (phase 2, with the flow simulator; the campaign ends 2026-12-06 19:00 UTC):

- **The flow simulator** (tools/flow-sim, memory docs/FLOW_SIM_CONTEXT.md) agrees with the game on every replayed
  past run (10 of 10 verdicts) and tracks logistic L1c by hour. Use it first: `verify.py <run> <flags>
  --export-only` (minutes), then `flow-sim <model> --hours 12 --chain` (15-40 min), the game only to confirm.
- Running now: logi_x1 (logistic L1c, the 18:15 code, 4 h; on plan at hour 3: the first fair logistic pass if it
  holds), logi_x3 (the same build, sampled), the model on py2_s1, chem_s1, py3_s1 (current code, L1c, 12 h).
- Next: for each of py-2, chemical, py-3: read the model's verdict and chain; fix what it shows (flow program or the
  check's builder); re-export and re-run the model; confirm a model pass in the game.

As of 2026-11-29 15:50 UTC:

- **Results** (fairest pass): automation L0, military L0, py-1 L1 (and L1c), logistic L2s, py-2 L2s, chemical L5,
  py-3 L5. Production and py-4 laid out in blocks, not stitched; utility and space stopped. Phase 1's last runs:
  logi_L2m/n and py2_L2g stood on loops (L2 without starters); chem_L2sf failed at 86.7%; chem_L2sk running to its end.
- **Phase 2 (L1c)**: tools/flow-combinator + `--circuit` (see the levels table and CAMPAIGN_LOG.md for the rules
  and every fix). Py-1 passed (py1_circ). Running: logi_c1 (logistic, 3 h test), py2_circ, chem_circ, py3_circ (12
  h each, started 14:50). Probes: `probes/cs.lua` (the build's counts, the cells' state), `probes/cell.lua` (each
  cell's channels and bus values; edit RECIPE), and the scratchpad's nets.lua / share.lua patterns.
- **Naming**: L1c runs are `<science>_circ` (py1_L1c is an older L1 run); tests `<science>_c<n>` with level "test".
- **Laid out** (solves/): automation_m2 (13 machines), py-science-pack-1_m2 (50), military_m2 (13), logistic_m2
  (386), py-science-pack-2_m2b (411), chemical_m2 (487), py-science-pack-3_m2 (569). Production's 24 blocks in
  solves/production-science-pack_s3/resume (resume with `resume.sh production-science-pack_s3
  --config=solves/jobs/production-science-pack_s3_c40g.json`: global routing, corridors 40); py-4's 51 blocks in
  solves/py-science-pack-4_s4.
- **Check fixes** (all levels): `--loop-deep D` (verify.py and the mod's tag.py); the heated-fluid pull; the carrier
  kit without the mod; place chests for machines that place results on their own tile (`vector_to_place_result`),
  relief limit one craft for them, "waiting for space in destination" counts as full. `--loop-valves` breaks the
  mod's fluid pull (not for L2). Built reserve gates under the mod gridlock logistic's brick ring at hour 2 (3 of 3).
- **Check additions**: `--reserve-built`, `--reserve-self`, `--self-exit-built`. L1 = fair set + `--pull-built
  --self-exit-built --reserve-built --reserve-self`. Planner: multi-item inserter whitelists; fluid voids drain any
  temperature variant. Snapshot /opt/fo/1127-0210 (`current`).
- **Scheduler**: `launch.py sched --max 4` (one copy only: `pgrep -af launch.py`). It writes the queue back each
  time it starts a run: stop it (`kill`) before editing `solves/campaign_queue.json`, restart it after (`nohup
  python3 tools/py-campaign/launch.py sched --max 4 >> solves/sched.log 2>&1 &`). Restart it after editing
  launch.py (LEVELS is read once).
- **After a container restart**: background tasks are gone. Restart the scheduler; verify runs cannot resume, start
  them under new names.
- **Waiters**: `while pgrep -f 'X'; do sleep; done; next` inside `bash -c "..."` matches its own command line and
  never ends; write the pattern as `'[X]...'` (e.g. `'[v]erify.py solves/run'`).
- **Probes worth knowing**: `probes/sum.py <run>`, `probes/chainlive.py <run> <pack>`, `probes/lua.py <run> <file>`
  (Lua 5.2: no `//`; in Factorio 2.1 an entity has no `fluidbox` key, use `fluids_count`, `get_fluid(i)`,
  `get_fluid_box_prototype(i)`, `has_fluid_segment(i)`), `probes/samp_bash.sh` with `ls_logi.lua`.
- **One stitch at a time, with the cores**: a factory's stitch works to wall-clock deadlines; under contention it does
  not converge. Pause other solves (`kill -STOP <pid>`, later `kill -CONT`) and run few games while one stitches.
- **Memory**: the container is held to 16 GB, no swap (an OOM kill ends a solve silently). At most two solver JVMs
  at once (about 4 GB each; `JAVA_OPTS=-Xmx6g` for a big stitch), and no Gradle daemon left running (build with
  `--no-daemon`, or `./gradlew --stop` after).
- **Known hard cases**: big fluid-heavy blocks (pressured air, water unrouted at 0 conflicts): smaller blocks help;
  the uf6 cascade block of production; utility and space planned to 2,206 and 4,269 machines on the desktop
  (2026-11-09: "beyond what the stitcher manages").
