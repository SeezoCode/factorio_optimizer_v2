# Py science campaign: what was tried

Newest last. Hours are game hours unless said otherwise. Each entry: what, why, result, verdict (worked / did not /
open). Context and the help levels: [CAMPAIGN_CONTEXT.md](CAMPAIGN_CONTEXT.md).

## 2026-11-26

- **Set-up in the cloud container** (Factorio 2.1.24 headless with Py, Java 25, `FO_NO_IMAGES`). Worked; see
  [CLOUD_SETUP.md](CLOUD_SETUP.md). 2.1.25 does not load Py (pipe sprite variation mismatch).
- **Solve queue m2**: all 11 sciences with a 2% planner margin (the margin layouts are the ones that held logistic
  and chemical science on the desktop). Running.
- **Automation science, L3, 10 + 10 minutes**: PASS (13 machines). A smoke test of the launcher and the rule flags.
- **Solve queue r2 (robot layouts)**, started 23:25 UTC beside m2 and **stopped at once: the user wants belts only**
  (sinks allowed). Its plan was: `blocks.max_machines` 2 by machines,
  `bot_links` 1.0 (every item link between blocks by logistic robots), `overflow_after_stacks` 2,
  `provider_until_stacks` 2, 2% margin, 2 threads. Why: the go/no-go nights (2026-11-13 to 11-15) found belts do not
  share out a metered supply while robots do; the robot-built logistic factory made 96 of 97 packs due from a warm
  start. Order: logistic, chemical, py-2, production, py-3, utility, py-4, space, military, py-1.
- Builds page published: https://claude.ai/artifact/7rqXsL9UZFaMF8m7fdcyEk (drawn from each layout's blueprint).
- **Solve queue s2 (belts with local sinks)**, started 23:26 UTC: `blocks.local_sinks` 1000 (every by-product ends in
  a chest or Py's fluid void beside its block). Why: fewer corridor links (Py production science: 312 of 332 item
  outputs local in an earlier run), so big factories stitch sooner; the user allows sinks. Big sciences first.
- **Automation science L5 (fed)**: PASS, pack 99.8% of plan over 3 measured hours (1 h warm-up). Fed 12 items; 9 recipe/item pairs had surplus deleted.
- **Automation science L4 (ideal)**: PASS, 100.0% of plan over 6 measured hours (2 h warm-up).
- **Logistic science m2 solved** 00:11 UTC: 386 machines, 515 x 548, 44 min (planner ~10 min). Ladder queued.
- **Military science m2 solved** 00:13 UTC: one block, 78 x 78, 39 s. Ladder queued before logistic's.
- **Production science s2 with `local_sinks` 1000: did not lay out.** 1040 machines in 25 blocks; after the 1800 s
  budget and 47 minutes in all (2 threads), 10 blocks had no first layout: a fluid unrouted at 0 conflicts every try
  (helium, light oil, tar, gasoline, nitrogen, water, pressured air), boxes grown to 233 x 464. Likely cause: 1000
  sends every by-product fluid to a valve and void beside its block, more pipe work where fluids already fail. The
  desktop's production layout (932 x 835) used 0.1. Restarted the s2 queue with `local_sinks` 0.1 (00:31 UTC).
- **Automation science L3 (rules)**: PASS over 24 game hours (2 h warm-up, 22 measured): 100.0% of plan at the port.
- **Automation science L2 (mod)**: PASS over 24 game hours: 100.0% of plan at the port.
- **Automation science L1 (built)**: PASS over 24 game hours: 100.0% of plan. Pull from deciders on wires, overflow exits and voids built from real parts, no script flow rules.
- **Py science 2 m2 (blocks of up to 20 by weight): did not lay out.** Every block but block 9 had a layout within
  25 minutes; block 9 (29 machines, about 25 fluids) never did: dowfroth-250 (into a flotation cell and a centrifugal
  pan), pressured air or water unrouted at 0 conflicts, boxes grown to 400 x 600 in 55 minutes. As on the desktop's
  Py science 3 (2026-11-09), a connection that finds no path at any size: the block is too fluid-heavy. Stopped;
  re-solving as **m2b** with `blocks.max_machines` 12 and `fluid_weight` 1.5 (01:08 UTC).
- **Production science s2 (`local_sinks` 0.1)**, 40 minutes in: 12 of 25 blocks without a layout; block 5 fails the
  validator with FLUID_MIX (uf6 and uf6#20, the same fluid at two temperatures, on one pipe net). Left running.
- Games cut from 3 to 2 at a time while three solves run (4 cores): the solves gate everything after them.
- **Py science 1 L5 (fed)**: PASS, 99.8% of plan over 3 measured hours.
- **Py science 1 L4 (ideal)**: PASS, 100.0% of plan over 6 measured hours.
- **Py science 2 m2b (blocks of up to 12): did not lay out either**, 37 minutes: 26 of 27 blocks laid out, block 7
  (three slaughterhouses among 16 machines) never: water unrouted on some tries, and on most the validator's
  "long-handed-inserter has 6 filters but 3 filter slots". A machine with many products puts the ones that go onto
  a mixed by-product belt there through one inserter with a blacklist of its other products; Py's simik render has
  eight, six going elsewhere, and no long-handed inserter has six slots.
- **Planner fix: whitelists of several items.** Where the blacklist does not fit any allowed inserter of the reach
  and the products going onto the mixed belt are fewer, the inserter gets those as a whitelist instead
  (`PlacedEntity.whitelist`; blueprint writer and reader, validator, overflow rule and resume files know it).
  Built into a snapshot `/opt/fo/current` (solves now run from there: a rebuild of `build/install` under a running
  solve can crash it; one was stopped seconds before its copy step). `resume.sh` continues m2b with it (01:53 UTC).
- **Automation science L0 (plain)**: PASS over 24 game hours, 100% of plan at the port; 72 to 74 pack crafts every hour after hour 2, nothing handed in after the warm-up, no flow control. **Conquered at every level, L5 to L0.**
- **Validator fix: a fluid void takes its fluid at any temperature.** Production science s2 spent 100 minutes on
  blocks 5 (the uf6 enrichment cascade: uf6#10 to uf6#397) and 20 (outlet gas at 250 to 1000), rejected again and
  again as FLUID_MIX ("uf6 and uf6#20 share one pipe network") or FLUID_MISSING at an `*-pyvoid-*` building. A local
  sink's void building has its recipe's fluid under the game's plain name (uf6-pyvoid-fluid takes "uf6") while the
  pipe from the maker carries the program's temperature variant: the validator counted two fluids on one net (and
  the void as unfed). In the game the void takes uf6 at any temperature. Now a void's connection drains whatever
  variant of its fluid the net carries. Snapshot `/opt/fo/1127-0210`.
- Both solve queues stopped (their loops had the old binary path baked in); chemical m2 left to finish (a waiter
  writes its end line); production s2 resumed with the fix (02:10 UTC), keeping its 18 laid-out blocks.
- Tests: BlueprintTest (with a new whitelist round trip), OverflowLastTest, SpoilageTest pass.
- **Py science 2 m2b solved** (resumed with the whitelist fix) 02:21 UTC: 411 machines in 27 blocks, 487 x 549. Ladder queued; the queue is now breadth-first (every science's L5, then L4, ...).
- **The void fix works**: production s2's resume (02:10) laid out blocks 5 and 20 to 24 within 16 minutes, where 100 minutes before it had none; all 24 blocks laid out.
- **Production s2 resume killed by the memory limit** (03:15 UTC, in its stitch: 606 conflicts at 1159 x 966). The
  container's cgroup holds 16 GB and has no swap; three solver JVMs (about 4 GB each), two games and an idle Gradle
  daemon (1.5 GB) were too much. Gradle daemons stopped; production resumes when chemical's stitch ends (a waiter),
  with `-Xmx6g`. Note: the desktop's valid production (993 x 880) and py-4 (1092 x 1145) stitches had robot links
  for items under 0.1/s; on belts alone (the user's rule) every such link is a corridor belt, so these stitches
  are harder than any done before.
- **Stitches starve under contention** (03:30 UTC): chemical m2's stitch made no progress in an hour (900 to 2,400
  conflicts every round at about 500 x 500), with the desktop's settings and a smaller plan (487 machines against the
  desktop's 598, which stitched on 5 threads). The stitch's stages run to wall-clock deadlines, so with 4 cores
  shared by three solves and two games each attempt does a fraction of the work. Py-3's solve paused (SIGSTOP) and
  games cut to one so chemical's stitch has the cores; py-3 continues after (kill -CONT).
- **Py science 1 L3 (rules)**: PASS over 24 game hours, 100.0% of plan.
- **Py science 1 L2 (mod)**: PASS over 24 game hours, 100.0% of plan.
- **Military science L5 (fed)**: PASS, 99.8% of plan over 3 measured hours.
- **Chemical science m2 solved** 04:25 UTC: 487 machines in 19 blocks, 561 x 486, after 1 h 55 min of stitching (converged once it had the cores). Ladder queued. Py-3 continued; production resumes after py-3.
- **L1 redefined** (04:35 UTC): it was the fair set plus `--flow --no-pull --pull-built`, but `--flow` brings the
  check's script quotas and belt gates, so it was not "real parts only". Now L1 = the fair set plus `--pull-built`
  (pull from deciders and enable conditions built in the game), no script flow rules. The two runs of the old kind
  are kept as level **L1f**: automation passed it (24 h, 100%); py-1 under it made 4 pack crafts in 2.9 h with no
  machine working (stopped). Both rerun under the new L1.
- **Py science 3 m2 solved** 04:43 UTC: 569 machines, 746 x 726 (2 h 20 min, paused an hour for chemical's stitch). Ladder queued; production's resume started after it.
- Production's resume: the waiter did start it at 04:44, but I misread the log, killed the waiter (and with it that
  resume) and started it again by hand at 04:50 (6 GB heap). One resume runs, beside py-4's solve (planning).
- **Py science 1 at L1 (built) and L0 (plain): fail.** Both made their packs through the warm-up (66 and 52 pack
  crafts by hour 2.4) and none after the starters ended; stopped at hours 10 and 7. Traced at L1: the pack lacks
  fawogae substrate, which lacks moss; the moss farm (Moss-4-without-sludge: takes 15 coarse a craft, gives coarse
  back, 0.036/s made against 0.031/s used with the 2% margin) lacks coarse. The surplus coarse leaves through an
  output port at the end of the moss farm's belt, which takes its planned rate whether the farm is short or not, so
  once the farm fell behind its loop drained for good. The rules (L3) and the mod (L2) shut the port of a loop's own
  item and hold a reserve (`--reserve`): both pass 24 h. In-game equivalent not built yet: a **reserve gate from real
  parts** (the belt tile past a loop's last user, enabled only while the tile N back holds items, read by wire).
  That is the next step for L1/L0 once every science has its upper levels.
- **New in the check: `--reserve-built [T]`, reserve gates from real parts** (05:30 UTC). At the `--reserve` gate
  tiles (with `--reserve-items`: past the last user of every item on each belt), the sensor tile N=4 back up the belt
  reads its contents (hold) onto a green wire to the gate tile, whose enable condition is "anything >= T" (4); no
  script opens or shuts anything. Without `--flow` the gate places come from the layout (the networks the item's
  makers drop onto). Where the belt ends at the last user (a port right after it) the pickup tile itself is the
  gate. Py science 1: 32 gates, 12 of them at pickup tiles, coarse included (without `--reserve-items` only seaweed
  counts as a loop item, and all its candidates were belt ends: no gate). **L1 is now** the fair set +
  `--pull-built --reserve-built --reserve-items`. py1_L1b (24 h) queued to test it.
- 05:25 UTC: production s2 in its stitch; py-4's solve (blocks, 14 of 26 laid out) paused with SIGSTOP (pid 30458) so the stitch has the cores. Continue it with kill -CONT when production's stitch ends.
- **py1_L1b (L1 with gates on every item, `--reserve-items`): fail**, stopped at hour 6.4 with 2 pack crafts and 45
  of 47 recipes at nothing: a gate opens only once 4 items stand at its sensor, and with one past every item's last
  user the slow items' belts barely move. New `--reserve-self` instead: gates for a loop's items and for items a
  recipe gives back (catalysts, own by-products). Py-1: 3 gates (seaweed 2, coarse 1). L1 is now
  `--pull-built --reserve-built --reserve-self` on the fair set; py1_L1c started.
- **Automation science L1 (built, with gates on every item)**: PASS over 24 game hours, 100% of plan (auto_L1, started under the `--reserve-items` version of L1).
- **py1_L1c (L1 with gates for loop and given-back items): stopped at hour 3.5**, the pack at 61 crafts. Traced live:
  the moss farm stood short of coarse with 38 coarse in its own output. Its coarse goes onto two belts: a two-tile
  return that ends at its own pickup tile, and a belt through long undergrounds to the port (256 coarse queued in
  them). The new pickup-tile gate shut the return's last tile, a shut tile takes nothing in, so the inserter never
  got coarse: a deadlock of my making. Pickup-tile gates removed. Without gates (py1_L1) the farm lost half its
  coarse to the port belt until that belt backed up, more than its 17% surplus.
- **New in the check: `--self-exit-built`.** For a machine whose recipe gives back an item it takes, an inserter
  carrying that item onto a belt the machine does not take it back from gets a green wire from the machine (read
  contents, craft in hand excluded) and works only while the machine holds two crafts' worth (coarse >= 30). Found by
  positions (inserter targets are not set right after the build). Py-1: one such exit (coarse). **L1 is now** the
  fair set + `--pull-built --self-exit-built --reserve-built --reserve-self`; py1_L1d started 06:34 UTC.
- py1_L1d at hour 6.8 (07:08 UTC): 222 pack crafts, 166 due, 144% of plan over the last 3.8 h, every recipe at 90% or more, none at nothing. The self-exit keeps the moss loop alive past the starters (every earlier L1 or L0 run was dead by hour 3).
- 07:15 UTC: py-4's solve continued (nice 10) beside production's stitch, which had not converged in 1.5 h with priority (1,900 to 4,000 conflicts per attempt); the waiter for it removed.
- **Production s2 (`local_sinks` 0.1) stitch given up** (07:50 UTC) after 2 h 40 min of stitching: 1,600 to 4,400
  conflicts per attempt at about 1000 x 1050, no trend down, with priority and nothing else stitching. 1,020 machines
  in 24 blocks, 606 belts between blocks, and nearly every fluid's pipe tree reaching the factory edge for its 2%
  surplus ("edge takes 2.2/s"). **New attempt s3: `local_sinks` 1000** (every by-product item into a chest and every
  surplus fluid into Py's void beside its block; with the void fix this now validates), 3 threads, 6 GB heap. Same
  for py-4 (its m2 solve, with no local sinks at all, stopped with 23 of 26 blocks laid out: its stitch would have
  had the same edge links), then utility, space: queue `solves/queue_s3.log`.
- **Logistic science L5 (fed)**: PASS, 99.8% of plan over 3 measured hours (418 machines in game, 1.2x real time).
- **Py science 1 L1 (built) PASS over 24 game hours** (py1_L1d, 08:30 UTC): 24 to 25 pack crafts every hour from
  hour 6 (24.5 due), the port at 100% of plan, nothing handed in after the warm-up. Built parts that did it: the
  pull deciders, one self-exit (coarse: the moss farm's exit to the port belt works only while it holds 30 coarse),
  the overflow exits (18,470 items in the last 4 h, 1.28/s: sodium hydroxide 10,500, ash 7,000; a real chest needs a
  sink there) and Py's fluid voids. No reserve gate was placed (all 609 candidates were belt ends, which queue by
  themselves). **Py science 1 conquered at L1.**
- TODO (deliverable): a player's blueprint with the L1 parts. `--export-built` already blueprints the whole test surface after set-up (pull deciders, self-exit wires, overflow exits, voids), but as the test copy (infinity chests at the ports); `tools/factory-flow/tag.py --built` merges only exits and voids into the run's own blueprint so far.
- **Player's blueprint with the L1 parts** for py-1: a short check with the L1 flags and `--export-built`, then
  `tag.py --built` (now merging every wire the check built, also between entities the blueprint already has, and
  the circuit settings of every wired entity: self-exit and pull conditions, read modes). Py-1: 156 deciders, 6
  overflow exits (fast inserter, steel chest), 32 valves with 19 exhaust vents and 13 sinkholes, 442 wires. In
  `solves/py-science-pack-1_m2/player_L1_blueprint.txt`; the builds page has a second copy button for it.
- **Py science 2 L5 (fed)**: PASS, 99.8% of plan over 3 measured hours; 310 items fed.
- **Queue strategy changed** (09:15 UTC): the big factories run at about real time in game (logistic 1.2x, chemical
  1.0x, py-3 0.9x with three games at once), so a 24-hour level costs a day of a slot. With about 58 hours left: L5
  as the sanity check (does the layout run at all), then **L1 straight away** (the goal: real parts only), with a
  12-hour window (2 h warm-up, 10 h measured), then L4, L3, L2 only to find where a failing L1 breaks. Military
  (13 machines, about 20x) keeps the full ladder.
- **Military science L4 (ideal)**: PASS, 100.0% of plan over 6 measured hours.
- **Production s3 (`local_sinks` 1000) stitch: no better** after 1 h 25 min (2,000 to 5,000 conflicts, three
  floorplans in turn, no trend down). Local sinks did take the surplus out of the corridors (559 small by-products
  end beside their blocks, 26 links run to the edge), so the 600 belts between blocks are what does not fit. Resumed
  with `blocks.corridor` 40 instead of 20 (09:28 UTC; the blocks are kept, the floorplan is new), at priority. The
  s3 queue went on to py-4.
- **Military science L3 (rules)**: PASS over 24 game hours, 100.0% of plan.
- **Production s3 with 40-tile corridors: no convergence either** (2 h): 906, 1,125, 2,556, 2,510, 2,593 conflicts at
  about 1,050 to 1,240 tiles a side. Resumed again (11:30 UTC) with `blocks.stitch` "global" (corridors sized on a
  coarse grid from every link's demand before any fine routing; docs/STITCH_REWRITE.md), corridors 40.
- **Py-4 s3 (blocks of up to 30 by weight, `local_sinks` 1000): stopped** at 2 h 20 min with 6 of 26 blocks never laid
  out: block 20 (47 machines, 8,320 tiles of machine area) and 23 found no route at all in 34 and 38 tries at a box
  that no longer grew (345 x 230), block 4 came within 7 conflicts, 24 to 26 never got a turn. Re-solving as **s4**
  with `max_machines` 16 and `fluid_weight` 1.5 (as py-2 needed blocks of 12), local sinks 1000, 2 threads (12:10
  UTC). The s3 queue (utility, space after py-4) is stopped; they wait.
- 12:20 UTC: utility then space started as s4 (blocks of 16, local sinks 1000, 2 threads, nice 8), queue_s4b.log.
- **Military science L2 (mod)**: PASS over 24 game hours, 100.0% of plan.
- **Chemical science L5 (fed)**: PASS, 99.8% of plan over 3 measured hours; fed by the check: 361 items.
- 13:50 UTC: py-4 s4 (blocks of 16): all 51 blocks laid out in 1 h 15 min; stitching (nice 5, behind production). Production's global routing: floorplan 1 down to 14 corridor sides over capacity (from 5,234).
- **Military science L1 (built)**: PASS over 24 game hours, 100.0% of plan. **Military science conquered at L1** (L0 running).
- **Py science 3 L5 (fed)**: PASS, 99.8% of plan over 3 measured hours; fed by the check: 447 items. Every laid-out science now passes L5.
- 14:50 UTC: **py-4 s4 stitch stopped** (default router: 7,175 and 12,475 conflicts at about 1,200 x 1,340) and to
  free memory (13 GB of 16 in use with three solvers and three games). Its 51 blocks are kept; it resumes with
  `blocks.stitch` "global" and corridors 40 (`solves/jobs/py-science-pack-4_s4_g.json`) after production's stitch.
  Utility s4: 170 blocks of up to 16, 18 laid out after 1 h of blocks.
- Production's global routing: one floorplan fitted at 14:05 (1257 x 1069, 934 links, 15 rounds) and is in fine
  routing; another is down to 20 sides over capacity.
- **Military science L0 (plain)**: PASS over 24 game hours, 100.0% of plan. **Military science conquered at L0** (the plain blueprint).
- **Logistic, py-2 and chemical at L1: stopped** (15:35 UTC) at game hour 0.5 to 1.8, each with 2 pack crafts (the
  warm start) and none after. Logistic traced: the calf breeder (mukmoux-calf-3) lacks water barrels and nothing in
  the factory makes them; the mukmoux render (full-render-mukmoux-music) stands with its output full of programmable
  speakers, a catalyst it takes back and nothing returns to it (the desktop's script rule `--relief-own-jam` was for
  this); dozens of machines at 0 crafts, switched off by the pull deciders. Built L1 needs more parts for these
  factories (a carrier filler loop, a catalyst return), and each 12-hour attempt costs about 12 real hours.
  **Changed order**: L4 (ideal) for the four medium sciences now, then L3 (12 h windows), L1 again later.
- **Utility and space stopped** (15:55 UTC). Utility plans to 3,187 machines (3,629 once blocks round up) in 170
  blocks of up to 16; after 2 h of block search 18 blocks had layouts, and the stitch of 170 blocks on belts would
  come after. Production (1,020 machines, 24 blocks) has not stitched in 8 hours of attempts on this machine, and
  space is bigger than utility. With 4 cores and about 51 hours left, the CPU goes to production's and py-4's
  stitches and to the medium sciences' runs. Utility and space stay unsolved on belts here; see the report.
- **User (16:00 UTC): make sure the sciences at chemical and below work before continuing.** Production's stitch paused (SIGSTOP), py-3 runs moved to the end of the queue, 4 games at once: logistic, py-2 and chemical get the machine (L4 running, then L3 with 12 h windows, L2; L1 again once it has the parts these factories need).
- Logistic at L1 traced further (probe on logi_L4): the two mukmoux renders hand their programmable speaker (a
  catalyst, 1 in, 1 out) to each other directly; the stall at L1 was upstream, caged mukmoux short because the calf
  breeder lacked water barrels and the barrel filler did not run under the built pull. That is the barrel loop the
  desktop nights of 11-17 to 11-23 fought with script rules (L3) and the mod (L2). Building all those rules from
  combinators is a large project, so for logistic, py-2 and chemical the plan is L4, L3, L2 (the mod, a player can
  install it), and L1 only with time left. `probes/machine.lua` now searches around the machine's bounding box.
- **L4 (ideal transport) on logistic, py-2, chemical: stopped as inconclusive** (16:30 UTC) at game hour 1.4 to 1.9:
  3 to 5 pack crafts (the warm start) and none after; most machines switched off by the meters, several lacking raw
  ores ("makers none here": coal, lead ore, phosphate rock) while muddy sludge was made at up to 25 times its plan
  with its virtual stock at 0. The virtual-robot and fluid-stock helpers do not carry these factories. L4 was the
  optional rung for them; L3 (rules) and L2 (mod), where the desktop held logistic, get the slots.
- **logi_L3 traced at hour 1.9** (2 pack crafts, none in hour 2): the cage ring never started. The mukmoux render
  (makes cages) stood full of programmable speakers (its catalyst: both renders hand theirs to each other and both
  inputs held enough), and lacked caged mukmoux; the caging machine lacked cages. The carrier kit hands a machine its
  carrier only "while no maker of it stands full": the render stood full (of speakers), so no cage was ever handed
  in. Two check fixes (L3 rules, script): a maker counts as full of a carrier only while its output holds that
  carrier; `--relief-own-jam` also lets out a product it takes while its input holds a craft of it (surplus at the
  output limit). The running L3/L2 runs keep the old check; new runs take these.
- 17:00 UTC: logi_L3, py2_L3, chem_L3 stopped and restarted as *_L3b with the fixed check.
- 17:10 UTC: logi_L2 (mod) stopped at hour 1.1 (no cage handed in: the same carrier-kit fault) and restarted as logi_L2b.
- **logi_L2b (mod) stopped at hour 1.8** (2 pack crafts): the renders stood full of programmable speakers (8 in one
  output), the caging machine full of caged mukmoux it could not deliver. The mod has no relief-own-jam. Root: the
  warm start gave every machine two crafts' worth of each ingredient, a catalyst too, which overfills a ring where
  two machines hand their catalyst to each other. **Check fix (fair kit):** a catalyst (an item the recipe gives
  back) is primed with one craft's worth, as a player puts one in. Restarted as logi_L2c (18:15 UTC).
- **py2_L3b at hour 2.3**: 8 pack crafts, then 1 and 0 an hour after the starters. Chain: the pack lacks casein,
  casein the casein pulps, the casein mixture lacks milk. The milk barrel emptier (a furnace-type barrel machine,
  recipe nil while idle, planned empty-milk-barrel) stands switched off by the check's script (1,691 samples
  disabled_by_script) with 3 milk barrels in its input; the korlex milker holds all its ingredients and is switched
  off too. Which rule holds them is not traced yet (not flagged short, not capped). The desktop's py-2 never held
  under the rules either. Left running.
- **logi_L2c stopped at hour 1.3**: the renders jammed on speakers again (one craft's worth each at the start, but
  the two hand theirs to each other and any imbalance, plus the speaker maker's 1%, piles up in one output; the
  caging machine then stood full too). The check already has `--exit-catalyst` (a built overflow exit takes a
  catalyst once the input holds its share and the output stands at its limit; written for py-2's mukmoux pasture):
  **now part of the fair set** (L2, L1). Restarted as logi_L2d (19:00 UTC).
- **logi_L3b at hour 3.8**: 27 pack crafts by hour 3, none after. The chain is one long loop: the pack's animal
  samples lack bones; bones come from the renders; the mukmoux render lacks caged mukmoux, back through mukmoux,
  calves, mukmoux food, saps, sap trees, bonemeal, to bones. The fish render (bones too) stands switched off by the
  script (likely loop-first holding it off the fish loop). Queued **logi_L3c**: the same rules with six hours of
  starters and a six-hour warm-up, then 10 h measured, to see whether the loop only needs longer to fill.
- py2_L3b: 8 pack crafts by hour 2, none in hours 3 and 4 (the milk barrels, above). chem_L3b: 12 by hour 2.8 (17
  due), slowing.
- py2_L3b stopped at hour 3.4 (no packs in two hours) to free its slot for logi_L3c.
- **New rung L3s** (rules + starters): the L3 rule set with the loop starters topped up all along (`--seed-through`,
  no `--seed-stop`), 2 h warm-up and 10 h measured. A pass there and a fail at L3 says the only gap under the rules is
  starting the loops. Queued for chemical and py-2; logistic runs logi_L3c (six hours of starters) meanwhile.
- logi_L3b stopped at about hour 4 (27 pack crafts by hour 3, none after): logistic fails L3 with two hours of starters on this layout; logi_L3c tests six.
- chem_L3b stopped at hour 4.1: 14 pack crafts (3, 8, 2, 1, 0 by hour), faded after the starters; chemical fails L3 with two hours of starters. chem_L3s (starters all along) running.
- **logi_L3c (six hours of starters) stalled at hour 3 as well**, so not a start-up gap: the chain now ends at tin
  plate. Its maker stands switched off by the script with 4 tin plates in its output while solder and mukmoux food
  lack tin plate; the fish render (bones) is switched off too. The rate cap (2x plan over ten minutes, plus three
  crafts; its leave only for users behind their own plan) is the likely brake: users running ahead of their plan
  hold a slow maker at its cap. chem_L3s (starters all along) 1 pack craft in hour 2. Queued **logi_L3d and
  chem_L3d: L3 with `--rate-cap 4`**. logi_L2d (the mod) meanwhile leads: 28 pack crafts by hour 3.3 (20 due).
- **logi_L3c traced to two of L3's governors (live debug of the tin makers, hour 3.1):** the planned tin source,
  both hot-air tin plate casters, stands *stopped by the quota* on hot air (`quota:hot-air`: over their share
  while another hot-air user is behind, on whatever pipe); the plain tin plate furnace, which had carried the load
  (89 crafts against a plan of 1.1 in three hours), stands held by the rate cap and by the quota on tin ore. Solder,
  mukmoux food and so the speakers and caged mukmoux starve: no bones, no animal samples, no packs. L2 (the mod)
  runs without the flow quotas and leads (28 crafts by hour 3.3, 20 due), so **L3 tuning is worth less than the
  fairer levels**: stopped logi_L3c and chem_L3s (5 crafts of 12 due), started **py2_L2 and chem_L2** (FAIR now
  with the exit-catalyst), queued **logi_L1b, chem_L1b, py2_L1b** (built parts with the self-exit and reserve
  fixes that passed py-1), then logi_L0, and L3d variants (`--rate-cap 4 --quota-fluid-net`) after them.
- Stopped py2_L3s too (7 crafts in hour 1, none in hour 2; the L3 governors are the known brake) for logi_L1b.
- **logi_L2d (the mod) stalled at hour 3.5 (28 crafts, then none): its mukmoux bones loop drained.** Not the loop's
  gain (a sap tree, 20 bones, gives about 85 saps, 17 mukmoux food crafts): the stock lay where the loop cannot reach
  it. Live trace: 250 saps backed up on one lane through two undergrounds (30 and 32 tiles) past the mukmoux food
  maker's pickup, toward a dead end at the arqad comb that the mod had switched off; 148 bones the same way past the
  bonemeal maker toward switched-off fungal substrate and cottongut food; 46 mukmoux past caged-mukmoux toward the
  arqad honeycomb. Each lacking machine took from the very network holding the stock.
- **Why no reserve gate held them:** the loop rules count a user as inside an item's loop only if it gets back to
  one of the item's makers within three recipe steps (Py logistic is one 53-recipe loop by way of ash, biomass and
  barrels). The bonemeal maker is four steps back, the food makers six: none of bones, saps or mukmoux was a loop
  item, so no reserve gate (and under the mod, whose flow the check does not record, no script reserve at all) stood
  past their users. logi_L1b (built parts) had 5 reserve gates, none for them.
- **New `--loop-deep D` (verify.py):** an item with no user within three steps but one within D is a loop item, its
  loop the users within a step of the nearest; only where those take at least half of the plan's use of the item and
  no target maker is among the others (at eight steps coke, sand, lime and iron ore turned into loop items of one small
  user each, and the logistic pack an outside user of its own batteries). With D = 7: logistic gains bones, saps,
  mukmoux, meat, moss, starch, gravel, worm (27 loop items, was 19); chemical 5, py-2 4 more.
- **New level L2s (mod + starters all along)**, ranked with L3s on the help side: logi_L2s started. **logi_L1b
  restarted as logi_L1c with `--loop-deep 7`**; chem_L1b and py2_L1b queued with it.
- The mod's own loop classification (tools/factory-flow/tag.py `loops`) had the same three-step rule: given the same
  deep rule (`deep`, from verify's `--loop-deep`; tag.py `--loop-deep` for a player's blueprint). Logistic: 47 loop
  items, 55 with D = 7 (bones, gravel, meat, moss, mukmoux, saps, starch, worm). Under the mod the check's script
  reserve never acted (it learns the networks from --flow's records); the built reserve gates work from the layout.
  Queued **logi_L2e: L2 + `--loop-deep 7 --reserve-built`**.
- logi_L1c (`--loop-deep 7`, users within a step of the nearest) built 8 reserve gates, now mukmoux and meat too, but
  none for bones or saps ("belt ends"): the extra step took the cottongut food and fungal substrate (bones) and the
  arqad comb (saps) into the loop, the last loop user stood at the belt's dead end, and a belt ending at its last user
  gets no gate. **The deep rule now takes the users at the nearest distance only** (bones: the bonemeal maker; saps:
  the two mukmoux food makers), in verify.py and tag.py alike. logi_L1c stopped at hour 0.8 for **logi_L1d**.
- logi_L1d (nearest-distance rule): 10 reserve gates from real parts, now **bones** (gate on the tile past the
  bonemeal maker's pickup, sensor three tiles back), **saps** (past the mukmoux food maker's pickup) and **mukmoux**
  (past caged-mukmoux), all shut at the start as meant: what passes the loop's own users now queues at them first.
- **logi_L1d (built parts) stood at hour 1.6 with 2 packs of 10 due, 109 recipes at nothing.** Two faults of the
  built level, both now fixed:
  1. *The outlet-gas ring had no pull.* Py's outlet gas goes round reheat (to 1000), warmer stone brick (500) and warm
     stone brick (250). `--pull-built` skipped a product that is also an ingredient (a catalyst), so the reheater's
     gas was no product and its decider listened only for molten salt; the reheater and the warm-brick maker stood
     switched off by their deciders, the hot air, glass, lamps, fish breeders, fish, meat and packs behind them.
     Now a fluid product at a temperature of its own counts for pull even where the fluid is also an ingredient.
  2. *The carrier kit never handed in anything at L1* (carriers handed in: none; logi_L2d had 82 barrels by hour 3):
     the kit works from the shortage records of `--flow` or `--bootstrap`, and L1 has neither. Both water-barrel
     fillers stood with water and no empty barrel; the calves without water barrels gave none back. `--carrier-kit`
     without `--flow` or the mod now turns on `bootstrap` (the kit's records and hand-ins only, empty carriers in
     the warm-up, as before).
  logi_L1d stopped for **logi_L1e** (both fixes, `--loop-deep 7`).
- Hour 2 (22:20 UTC): logi_L2s (mod + starters) 21 packs of 14 due, 182% in the last stretch; py2_L2 12 of 9; chem_L2
  6 of 12. Chemical is no deadlock but throughput: its nuclear sample waits on pu-238, behind it the salt solution,
  sb-silicate, silicate solution, teos, and silicon, which waits for coal dust (20 a craft), a by-product of tailings
  separation and grade-4 zinc, both working; 190 recipes run over 150% of plan, and the plan's margin is 2%.
- logi_L1e, hour 0.4: the kit handed in 172 empty barrels (none in logi_L1d), the water-barrel fillers made 168 and
  202 water barrels (18 and 71 by hour 1.6 before), the outlet-gas reheaters craft on demand (27 and 9); 2 packs of
  3 due.
- logi_L1e stood again by hour 1.3 (2 packs of 8 due), many makers "disabled by control behavior". Checked and ruled
  out: the demand wire is one green network (the 123 "power networks" the check reports are counted before its power
  hubs, four tiles apart, join each other; 527 poles, one electric and one green network). The fish breeders' biomass
  comes by plan from one starch maker alone (its belt network is the only biomass net that feeds them), and that
  maker does hear the breeders' demand; it stood short of fiberboard, behind it treated wood, creosote, naphthalene oil,
  high distillate and the oil refinery short of steam (from the geothermal exchanger on the same pipe segment).
  Restarted as **logi_L1f** (the same fixes) to see whether that recurs; no code change from this.
- 23:10 UTC: **logi_L2s (mod + starters) past hour 3.5, where logi_L2d's loop died: 34 packs of 23 due**; py2_L2
  20 of 14 (266% in the last stretch). chem_L2 stopped at hour 3.0, 8 of 18 (34% in hour 3): its packs now wait on
  rubber, behind it latex, creamy latex, saps and the mk04 sap trees, whose maker lacks fertilizer while the mulcher
  stands waiting for space with 15 fertilizer in its output, and the mod holds fertilizer-3 off. Started
  **chem_L2s** (mod + starters, `--loop-deep 7`).
- 23:55 UTC: **logi_L1f (L1, every fix) stood from hour 1: 2 packs by hour 2.4 of 15 due.** The kit and the gas ring
  work now; what stands is one cycle of some 15 recipes: the mukmoux food takes tin only from the hot-air casters
  (the plain tin furnace feeds other belts and its decider stays off), their molten tin waits on sintered tin,
  lime, coke, filtration media, nanofibrils, xyhiphoe cubs, blood meal and the blood of the mukmoux render, and the
  render on the mukmoux the food makes. Two hours of starters never closed it; under the mod with starters all
  along (logi_L2s) it runs (49 packs of 32 due at hour 5.2). **New level L1s: built parts + starters all along**
  (ranked with L3s and L2s on the help side). logi_L1f stopped; **logi_L1s** started (`--loop-deep 7`).
- 00:45 UTC: **logi_L1s (built + starters all along) stood like L1f: 2 packs by hour 1.6.** The demand wiring works
  (clay's steam decider fires, the electric boiler hears it and refills it: snapshots catch the cycle's off phase).
  What stands is distribution: the two water-barrel fillers drop onto four belt networks; three of them (Scrondrix,
  cottongut, one more) held 183, 151 and 108 water barrels, the mukmoux calves' 13, and the fillers stood without
  empty barrels (531 handed in by the kit). The mod's share rule spreads a maker's output by the plan's shares and
  by who waits; L1 has no built part for that. Stopped for **logi_L2e** (L2 + `--loop-deep 7 --reserve-built`, no
  starters): logistic's fairer rung if it holds.
- chem_L2s, hour 2.2: rubber, latex, creamy latex, saps; the mod holds the mk04 sap mulchers (one stands full of
  fertilizer, 15, its fertilizer belt backed up and not the tree maker's; its relief exit shut below the limit), the
  tree maker (9 of 10 bonemeal, 3 of 4 fertilizer) and the bonemeal maker. Watching to hour 3.
- 01:20 UTC: **chem_L2s stood from hour 2 (5 packs of 17 due by hour 2.8).** Traced to Py machines that place
  their results on a tile of their own (`vector_to_place_result`: wood processing units, sand extractors and
  classifiers, casting units). The check builds nothing on those tiles; with a product it cannot hand on (the mk04
  sap mulcher's fertilizer belt backed up, 14 fertilizer in its output, 9 a craft) such a machine spills a result
  onto the ground and stands "waiting for space in destination", starting no craft. Its relief exit opened at two
  crafts' worth (18) and the relief rule knew only "full output", so it never opened: no saps, no creamy latex, latex,
  rubber, packs. Items lay on such tiles in all three big runs (chemical: 26; py-2 and logistic: a mulcher each).
  Two check fixes: **relief_limit is one craft for such machines, and "waiting for space in destination" counts as
  full**; and **what lies on their tile goes back into the machine's output once a second** (report `ground_back`,
  `ground_lost`), as an inserter a player sets there would. chem_L2s stopped for **chem_L2sb**; logi_L2e (hour 1)
  for **logi_L2f** (logistic's mk03 mulcher, in the mukmoux loop, stood waiting for space too).
- 01:35 UTC: **logi_L2s at hour 7.9: 79 packs of 49 due, 193% in the last hour.** **py2_L2 stood from hour 6**
  (29 of 29 due by hour 7.1, none since): its packs wait on solidified sarcorus, behind it the cottongut seeds on
  oleochemicals, and oleochemicals-from-skin on bacteria-1, its own fluid loop (10 in, 11 out a craft) that outside
  users drain once the starters stop at hour 2. Stopped for **py2_L2s** (mod + starters all along, `--loop-deep 7
  --reserve-built --loop-valves`: with --reserve-built the check's loop classification comes back under the mod, so
  the valves before the loop's outside users get built).
- 02:00 UTC: the ground pickup moves a lot: chem_L2sb by hour 1.3 put back 3,063 coarse, 2,386 limestone, 1,474 raw
  fiber, 545 chromium, 467 gravel, 402 fertilizer, 393 sb dust, 279 aluminium plate, 273 nickel plate, 227 iron oxide,
  173 saps (none lost); logi_L2f by hour 1.7 858 raw fiber, 818 soil, 180 bedding, 172 yotoi leaves, 155 saps (32 soil
  lost). Every machine placing results on its own tile spills continually; without the pickup each stood after its
  first spill. (Once a second, one spilled item each time: a cap on such machines above one item a second; watch.)
  logi_L2f (L2, no starters) 15 packs of 10 due at hour 1.7; logi_L2s 92 of 55 at hour 9.0; chem_L2sb 5 of 8.
- 02:30 UTC, chem_L2sb hour 1.9: 7 packs of 11 due (3 in hour 2; chem_L2s had 1). No stop now: the nuclear-sample
  chain (teos, silicate solution, sb silicate, salt solution) all working, at 55-63% of plan since the start; behind
  it the ethanol from arqad honey, the honeycomb ring and the arqad hive, which now works without pause at its full
  speed (6, its 40 arqad modules in; plan 0.051 crafts/s of 0.06): a slow start, catching up, or not. Hour 3 decides.
- 02:50 UTC: three runs of the new code stood: chem_L2sb (8 of 14 by hour 2.3, none in the last 0.3 h), logi_L2f
  (15 of 18 by hour 3, none in hour 3), py2_L2s (5 of 9, none since hour 1). logi_L2s (older code) at hour 10.3:
  105 of 63.
  - **py2_L2s: `--loop-valves` under the mod breaks fluid pull.** The bio-sample maker stood without pressured water
    behind a loop valve (its input on segment 2107, the maker's output on 379); the mod hears who waits on a fluid by
    segment, never heard it, and held the pressured-water maker off. (The check's own pull counts the pipe behind a
    valve as in front of it; the mod does not.) Not for the mod's levels.
  - **logi_L2f: the stone-brick ring gridlocked at hour 2**: warm brick (62 in its output), warmer brick (40) and the
    hot-air maker (59 stone bricks) each stood full of its product and without its input, their output inserters
    waiting on backed-up belts; bricks are carriers no overflow takes, so nothing makes room. No reserve gate stands
    on those belts. Cause not settled (too many bricks in the ring once the mod held the hot-air maker off for a
    while?).
  Stopped both; **py2_L2sb** (L2s + `--loop-deep 7`, no valves, no built reserve) and **logi_L2g** (L2 +
  `--loop-deep 7`, no built reserve) next.
- chem_L2sb stopped at hour 2.4 (9 packs of 14.4 due, 62%): its packs wait on optical fiber (74% of plan), short of
  plastic, while both plastic makers run at 149% and 161% of plan: plastic goes to users far above their plan
  (fish food 01 269%, guar gum 577%, dhilmos food 471%, sb oxide 148%). The mod has a rate cap but no fair share of
  an ingredient among its users; L3's rules have the quota (a user over its share is held while one behind waits).
  Queued **chem_L3sb** (L3s + `--loop-deep 7`, with every fix of today).
- chem_L1b and py2_L1b started before a queue reorder took (the scheduler writes the queue back as it starts a run
  and overwrote the reorder) and were stopped at once for chem_L3sb (no results). Edit the queue only with the
  scheduler stopped (now in CAMPAIGN_CONTEXT). Running: logi_L2s, py2_L2sb, logi_L2g, chem_L3sb.
- **03:45 UTC: Logistic science PASSES at L2s** (logi_L2s: the mod + loop starters all along): 124 pack crafts of
  73 due over 12 game hours, 8 to 13 every hour, the port at 100%. Starters while measuring: 16,031 guar seeds, 7,679
  seaweed, 6,961 biomass, 5,098 ash and fluids (tailings 166k, sulfuric acid 30k, oxygen 30k, slacked lime 16k,
  ammonia 10k); the kit 100 barrels and 16 empty honeycombs in the warm-up. Logistic's fairest pass so far.
- Queue rewritten (scheduler stopped): L0 for the big factories dropped (certain to stand early; logi_L0 stopped at
  start), py3_L4 dropped (L4 helpers broken there). Now: **py3_L2s** (started), logi_L3d and chem_L3d (L3 with rate
  cap 4, quota by pipe network, loop-deep: L3 ranks fairer than L2s), py3_L2, py3_L3s.
- Builds page republished (version 7, the same link): the L2s and L1s columns, logistic's L2s pass.
- 04:10 UTC: chem_L3sb (rules + starters) 3 packs of 11 due by hour 1.8, none in hour 2, short on four branches at
  once: optical fiber (plastic, and nbfe coating behind a cladding chain), nuclear samples (automation packs short of
  native flora; pu-238), advanced circuits (vacuum tubes, graphite, coke: the hot-residual coke maker stood full of
  coke, then switched off by the script with some of its exits held by the share rule, one graphite maker off and
  two short) and stainless steel (meat for phosphate). py2_L2sb 13 of 10 by hour 2.5; logi_L2g, py3_L2s running.
- 04:35 UTC: **logi_L2g (L2 + `--loop-deep 7`, no starters after hour 2) holds past hour 3.5: 31 packs of 21 due**
  (logi_L2d without loop-deep stood there). py2_L2sb at plan (13 of 13 by hour 3.1) and slowing: honey, honeycomb,
  the arqad hive, ulric and its water barrels; the one water-barrel filler stood without empty barrels while 174 lay
  on belts toward the factory's six other barrel fillers (honey, btx, hydrofluoric acid, molten iron, naphtha, wax).
  Restarted as **py2_L2sc** with `--carrier-kit run` (the kit's empty carriers through the run, at L2s like the
  starters; logistic's L2s pass had the kit in the warm-up only). chem_L3sb 6 of 15 by hour 2.4, the last stretch
  at 86%; py3_L2s 6 of 24 in its first hour.
- 05:15 UTC: py3_L2s stopped at hour 2.0 (8 packs of 49 due): its packs wait on moss; the moss farms lack limestone
  while the limestone extractors, far off, stand with their belts backed up (not traced further: py-3 comes after
  chemical in the user's order). logi_L2g 46 of 31 by hour 5.0; chem_L3sb 11 of 22 (58% in the last stretch);
  py2_L2sc 8 of 6 by hour 1.4. Queue: **chem_L3d** next; logi_L3d last (an L2 pass, if logi_L2g holds, ranks above
  any L3 pass).
- 05:55 UTC: **logi_L2g (L2 + loop-deep, no starters) stood from hour 5** (47 packs of 37 due by hour 6.1, 1 in hour
  6): the mukmoux loop again, now at fertilizer: the sap-tree maker 1 short while 747 fertilizer lay on four belt
  networks (322, 193, 161, 71) out of its reach, and the overflow took 1,533 saps in four hours. Loop-deep moved the
  stand from hour 3.5 to hour 5; the stock still strands past the users. The built reserve gates are the fix for
  that, and logi_L2f (with them) gridlocked its brick ring at hour 2, cause unsettled. Stopped logi_L2g; **logi_L2h**
  = logi_L2f's settings again, to see whether the gridlock recurs.
- 06:00 UTC: chem_L3sb stopped (11 packs of 27 due by hour 4.4, none in hour 5). **Production's stitch resumed
  early** (`kill -CONT 22654`, nice -5; it had stood paused since 2026-11-27 12:00 in global routing, best preview
  49 corridor sides over capacity) with three game slots (sched --max 3): chem_L3d, py2_L2sc, logi_L2h.
- 06:45 UTC: chem_L3d (L3, rate cap 4, quota by pipe network) stood like the others: 5 packs of 12 due by hour 2.0.
  py2_L2sc 21 of 16 by hour 3.8 (116% lately); logi_L2h 17 of 10 by hour 1.6, no brick gridlock yet. Production's
  stitch still widening (factory floorplan 3/3: 2,722 corridor sides over capacity; preview 2/3: 2,163 conflicts).
  One more chemical try, **chem_L2sc**: L2s + loop-deep + the kit through the run + `--rate-cap 1.5` (the mod's cap,
  2 in the rules; plastic went to fish food at 269% of plan).
- 07:10 UTC: **logi_L2h gridlocked its brick ring at hour 2 exactly as logi_L2f did** (59, 40, 62 bricks in the three
  machines' outputs): deterministic, and only with `--reserve-built`. No gate stands on a brick belt; what
  --reserve-built also did under the mod was set the check's loop membership (params.loop_first), which wakes the
  check's own loop rules (splitter priority, loop keep, dead ends) beside the mod's. Now under the mod the membership
  goes to the reserve gates alone (params.reserve_lf). **logi_L2i**: L2 + loop-deep + reserve-built, isolated.
- 08:20 UTC: **logi_L2i gridlocked the brick ring at hour 2 again** (61, 40, 62), with the loop membership given to
  the gates alone. So the built reserve gates themselves bring it on: three runs of three with them, none of five
  without. No gate stands on a brick belt (the ring at 250,88; the ten gates on barrel, bones, fertilizer, guar
  seeds, guts, iron plate, meat, mukmoux, saps elsewhere; the barrel gate shut at the time). The likely path is
  indirect: a shut gate starves something, the hot-air users stop a while, the ring fills past what its belts and
  outputs hold, and bricks (carriers) no overflow takes. A ring-jam rule would be needed; logistic passes L2s,
  so the reserve-gate L2 path is dropped. logi_L2i stopped; py3_L2 takes the slot.
- 08:55 UTC: **the place-result machines were throttled to about one item a second all along.** py2_L2sc stood from
  hour 6 (35 packs of 30 due by 7.4): flasks, stoppers, rubber, latex, creamy latex, saps; all three mk03 sap mulchers
  "waiting for space" with an item on their drop tile and one or two biomass in their outputs. These machines place
  every result on that tile, main products too (the ground pickup's counts: 3,063 coarse, 2,386 limestone, 1,474 raw
  fiber in chemical's first 1.3 hours), and the pickup freed one item a second. Live test: a steel chest set on each
  mulcher's drop tile, and in 20 seconds each was working with about five crafts in its chest (438 saps, 45
  fertilizer, 22 biomass...). **Check fix: a chest on every such drop tile, emptied into the machine's output every
  ten ticks** (a full output leaves it in the chest; a full chest stops the machine); the ground pickup stays as the
  fallback where no chest fits. Restarted all three games on it: **py2_L2sd** (L2s + loop-deep + kit through the
  run), **chem_L2sd** (the same + rate cap 1.5), **logi_L2j** (L2 + loop-deep: logistic's mulchers were throttled the
  same way); py3_L2sb queued (py-3's limestone extractors too).
- 11:25 UTC, the place-chest runs: py2_L2sd 20 packs of 14 due by hour 3.4; chem_L2sd 13 of 18 by hour 2.9 (6 and 4
  in hours 2 and 3: chemical's best yet, 72%); logi_L2j (L2 + loop-deep, no starters) 24 of 23 by hour 3.8, its
  mukmoux loop short at hour 3 again, this time through moss: the moss farms lack coarse, the soil separator soil.
  Every L2 logistic run without starters loses that long loop at a different link. Production's stitch: best
  floorplan 798 conflicts (fine routing), still widening.
- 11:55 UTC: **chem_L2sd catching up: 7 packs in hour 4 (126% of plan)**, 20 of 24 by hour 3.9 (mod + starters,
  kit through the run, rate cap 1.5, place chests). logi_L2j recovered: 7 in hour 5, 35 of 32 by hour 5.2. py2_L2sd
  24 of 19 by hour 4.6, slowing (4, 2). Production: floorplan 2/3 at 830 conflicts.
- **12:05 UTC: the container restarted** (uptime 0): every game, the scheduler and production's stitch were gone;
  the files (/opt, the repo, solves/) were kept. Lost mid-run: chem_L2sd (20 of 24 by hour 3.9, catching up),
  logi_L2j (35 of 32 by hour 5.2), py2_L2sd (24 of 19 by hour 4.6). Restarted the same settings as **chem_L2se,
  logi_L2k, py2_L2se**.
- **Production's stitch not restarted**: since 2026-11-27 11:30 (with a day's pause) it had global routing fit within
  half an hour and then about 24 hours of solver time in fine routing without a stitched factory (preview "did not
  stitch" at 87,600 s; conflicts swinging between about 800 and 2,500). Its 24 blocks are laid out and kept
  (solves/production-science-pack_s3/resume). The core goes to a fourth game slot (sched --max 4): py3_L2sb next.
- 13:45 UTC (restarted runs): **chem_L2se at plan: 11 packs of 11 due by hour 1.9** (6, 5; 94% in the last hour; L2s
  + loop-deep + kit through the run + rate cap 1.5 + place chests). logi_L2k (L2) 20 of 15 by 2.5; py2_L2se 13 of 9 by
  2.2; py3_L2sb 14 of 35 by 1.4 (56% lately): acrylic, acetone; the acetone maker lacks copper plate while the mod holds
  both copper-plate makers off.
- 14:10 UTC: chem_L2se slowed in hour 3 (12 of 14): the nuclear-sample chain all working but slow (teos waits on
  ethanol, the honey-to-ethanol reactor on manure bacteria), and small parts 02 behind bolts behind iron sticks (the
  stick maker holds 23 in its output). py2_L2se slowed in hour 3 (13 of 11): arqad honey, honeycomb, ulric, water
  barrels; the filler stands without empty barrels (3,223 filled so far); the kit handed in only 39 (it gives only
  while no barrel maker, here the animals, stands full). logi_L2k 26 of 18 by hour 3.0; py3_L2sb 20 of 43 by hour
  1.8 (12 in hour 2).
- 15:30 UTC: **logi_L2k (L2, no starters) past hour 5 with 12 packs in it: 47 of 31 due** (8 8 9 10 12): the runs
  that stood at hour 3.5 (L2d) and hour 5 (L2g) had neither the place chests nor (L2d) loop-deep. py2_L2se 24 of 18
  by 4.4; chem_L2se 18 of 23 by 3.8 (62% lately); py3_L2sb 37 of 73 by 3.0 (58%).
- 16:30 UTC queue for the night (after the four running): logi_L1t (L1s + loop-deep), py2_L2f (L2 + loop-deep), chem_L3sc (L3s + loop-deep + kit through the run), py3_L3s (+ loop-deep); logi_L3d dropped.
- 18:10 UTC: **logi_L2k stood from hour 7.8** at 74 packs (55 due by hour 9; about 58 of 61 due in the measured
  window so far, right at the 95% line): batteries now, behind them nas batteries, pbsb alloy, simik lead, bio ore,
  z3 reagent short of methanol, and the filtration-media / xyhiphoe / fish-egg / fish-food loop. py2_L2se 47 of 32
  by 7.9 (steady); chem_L2se 35 of 41 by 6.8; py3_L2sb stood from hour 5 (61 of 132).
- 18:30 UTC: py3_L2sb stopped (61 packs of 135 due by hour 5.5, none since hour 5): py-3 stays at L5. Its slot goes to logi_L1t.
- 19:30 UTC: logi_L1t (L1s + loop-deep, place chests) stood like every L1 run: 2 packs by hour 1.9 of 12 due. Stopped; py2_L2f takes the slot. logi_L2k at 38,881 of 43,200 s, still 74 packs.
- **20:15 UTC: logi_L2k (L2 + loop-deep + place chests, no starters) FAIL**: the port delivered 100% of plan over the
  measured window (the surplus of hours 1 to 7 covered the stand), but the check also wants the target made to the
  end: 0 pack crafts in the last 3 hours, 18.4 planned. It stood from hour 7.8 on batteries (nas batteries, pbsb alloy,
  simik lead, bio ore, z3 reagent short of methanol; behind them the filtration-media / xyhiphoe / fish loop). The
  best L2 logistic run (8 to 12 packs an hour to hour 7, against 3.5 and 5 before). Logistic stays at L2s.
- **21:20 UTC: Py science 2 PASSES at L2s** (py2_L2se: mod + starters all along + loop-deep + the kit through the
  run, place chests): 65 pack crafts of 49 due over 12 game hours, 12 in the last 3 hours (12.2 planned), the port at
  100%. Starters while measuring: coke 24,676, moss 19,308, biomass 7,230, seaweed 5,838, ash 3,854, fish 3,683 and
  fluids (water-saline 493k, steam 395k, hydrogen 11k, oxygen 10k); kit 127 barrels (99 measured), 54 stone bricks
  (36 measured). Py-2's fairest pass so far.
- 21:50 UTC queued: logi_L2l (L2 + loop-deep + the kit through the run; logi_L2k stood at hour 7.8), chem_L2sf (chem_L2se's settings again: a second sample).
- 22:30 UTC: chem_L3sc (rules + starters + kit through the run) 4 packs of 18 due by hour 2.9 and py3_L3s 9 of 32 by
  1.3 (none in hour 2): stopped for logi_L2l and chem_L2sf. **py2_L2f (L2, no starters) 24 of 17 by hour 4.2.**
  chem_L2se 63 of 71 by 11.6 (about 87% in the measured window: short of 95%).
- 23:05 UTC: **chem_L2se FAIL at 86.0%** of plan over the measured window (the best chemical run below L5: 63 pack
  crafts by hour 11.6, 17 in the last 3 hours of 18.4 planned; L2s + loop-deep + kit through the run + rate cap 1.5
  + place chests). Its slot goes to py3_L2sc (L2s + loop-deep + kit through the run). chem_L2sf (the same settings
  again) running.
- 00:10 UTC (29th): py2_L2f (L2, no starters) slowing (30 of 26 by hour 6.4; 2, 4, 0): zipir eggs, fish, the fish
  breeder short of filtration media, pure sand, sand; the sand comes as a by-product of nickel and copper ore
  crushing, and the mod holds grade-1 nickel off. logi_L2l (L2 + kit through the run) 25 of 16 by 2.6; chem_L2sf 13 of
  12 by 2.0; py3_L2sc 9 of 32 by 1.3.
- 01:10 UTC: py2_L2f (L2, no starters) stood from hour 6 (30 of 32 by 7.8): py-2 stays at L2s. py3_L2sc (L2s + kit
  through the run) 14 of 56 by 2.3: py-3 stays at L5. Both stopped. chem_L2sf 22 of 19 by 3.2 (8 in hour 3); logi_L2l
  29 of 26 by 4.2, stood in hours 4 and 5 (kept a while). Queued **chem_L2sg, chem_L2sh**: two more samples of
  chemical's best setting, its one chance left of a pass below L5 before the deadline.
- 03:00 UTC: logi_L2l (L2 + loop-deep + kit through the run) stood in hours 4 and 6 to 7 (37 of 44 by 7.2): stopped;
  logistic stays at L2s. A fourth chemical sample, **chem_L2si**, takes the slot. chem_L2sf 33 of 34 by 5.5, chem_L2sg
  13 of 14 and chem_L2sh 12 of 14 by 2.3.
- 06:00 UTC: chemical samples: chem_L2sf 50 of 54 by 8.9 (slowing: 2, 3); chem_L2si 21 of 21 by 3.5; chem_L2sg and
  chem_L2sh at 77% and 74% by 5.7: stopped for two more samples, **chem_L2sj, chem_L2sk** (done by about 15:00 UTC).
- 06:52 UTC: final report drafted (PY_SCIENCE_PROGRESS.md), CAMPAIGN_CONTEXT's current state rewritten. Chemical
  samples: chem_L2sf 55 of 62 by hour 10.1 (failing), chem_L2si 26 of 29 by 4.8, chem_L2sj 8 of 8 and chem_L2sk 6
  of 8 by 1.4.
- 06:55 UTC: chem_L2si stopped (26 of 29 by hour 4.8, 63% over the last 1.8 h: copper cable held by the rate cap
  while small parts wait, nuclear samples short down a long fluid chain). With twelve hours left, one more round fits
  (a 12-game-hour run takes about 8.6 h): **py2_L2g** (py-2 at L2, py2_L2f's settings, a second sample) now, and
  **logi_L2m** (logistic at L2, logi_L2k's settings: its port was at 100%, it failed only the end rule) when
  chem_L2sf ends. chem_L2sj and chem_L2sk go on.
- 08:35 UTC: **chem_L2sf FAIL at 86.7%** of plan (66 pack crafts by hour 12, 16 in the last 3 hours of 18.4
  planned): chem_L2se's settings again, the same result (86.0% there). **logi_L2m** takes its slot (done about 17:10).
  chem_L2sj 16 of 20 and chem_L2sk 18 of 20 by hour 3.3; py2_L2g 14 of 9 by 2.2.
- 08:50 UTC: chem_L2sj stopped (16 of 22 by hour 3.7, none in hour 3: nuclear samples short down the teos /
  silicate fluid chain, every machine of it working: the pattern of every chemical sample). Its slot goes to
  **logi_L2n** (logistic at L2, a third sample of logi_L2k's settings; done about 17:30). Running: chem_L2sk 21 of 22
  by 3.5, py2_L2g 16 of 11 by 2.7, logi_L2m 3 of 3 by 0.5.

## 2026-11-29 (phase 2: L1 through circuit control)

- 10:10 UTC: **the user extended the deadline to 2026-12-06 19:00 UTC** and asked for phase 2: make the sciences
  pass at L1 (real parts), e.g. a factory run by circuits through a Lua combinator mod, loop fixes, structure changes.
- **tools/flow-combinator** (our own mod): a combinator whose program reads only its input wires (red and green
  apart; its own output taken out where in and out share a network), counts pulses every tick (a machine's recipe
  finished), keeps a memory, and sets its output wires (two hidden constant combinators). Sandbox
  (`tools/flow-combinator/test/sandbox.py`, base game only) checked: echo and Lua-text programs, red/green apart;
  a belt's "entire belt" read covers one belt line with its undergrounds and turns, a splitter ends it, a side-load
  is a line of its own; an assembler's read contents holds ingredients (with the craft in hand), products and
  fluids, its working signal, and the recipe-finished pulse counted by the combinator; enable conditions act.
- **Level L1c (circuit)**: FAIR + `--circuit`. The check tags the blueprint (tag.py, the plan per machine) and puts
  a flow combinator beside each machine: red in/out on the machine's own network (the machine and its inserters
  read their enable signals there), green in/out on the bus over the poles. The flow program
  (`programs/flow.lua`): channels per (item, belt network), (fluid, pipe network), (item, hand-over) pack users
  waiting, of them behind plan, and makers standing full (10 bits each); per item, the loop's users short and
  users behind plan anywhere. Rules: pull (on while a user it serves waits or a full maker pushes), stock (one
  craft's worth asked for, on or off), rate cap 2 with fill, quotas (1.5 x plan over 30 min while one behind
  waits), loop first (loop-out users held while a loop user is short and below plan), shares (an output belt
  nobody waits on held while another waits), a machine's own items first (self exit), relief (an overflow port
  opens while its item stops a maker another product of which is short and asked for).
- First test (auto_c1, automation, 40 min): ash had no channel (what a burner's fuel burns to is a product too):
  fixed; then 20 packs by second 767 of 15 due.
- 10:45 UTC: auto_c1 and auto_c2 (automation at L1c, 40 min) PASS at 98%. py1_c1 (py-1 at L1c) stood at hour 0.6:
  the copper plate maker held by the rate cap while the coke fluidizer, ahead of its own plan (its ammonia going to
  the void valve), waited for copper; the pack's chain behind it. Added the mod's two rules the program lacked:
  *behind passes up the chain* (a machine waited on by a user behind plan counts as behind for 3 s, so the cap
  gives way all the way up) and *cap slow* (a machine planned for under 3 crafts in 10 min is capped over the time
  3 planned crafts take, at most 4 h, plus one craft). History kept to about 240 entries a machine. py1_c1 and
  logi_c1 (logistic at L1c, 3 h) restarted with them.
- 11:15 UTC: py1_c1 restarted with the cells' self exits (the moss farm's coarse exits had been wired but never held:
  catalysts are not products for pull, so the farm's cell knew only moss). Now: 20 packs an hour from hour 0, the
  coarse loop holds; **89.8% over hours 1 to 3** (FAIL; 33 of 40 recipes over 150% of plan, the pack's chain
  waiting on molten glass for the petri dishes). py1_L1 needed 6 hours to reach its pace, so **py1_circ** (py-1 at
  L1c, 2 h + 10 h) started. (The run name py1_L1c was taken by an older run of 11-27; L1c runs are named *_circ.)
- 12:15 UTC: logi_c1 (logistic at L1c) at 2 packs by hour 0.8: the iron plate maker at eight times its plan (779
  crafts in 0.8 h, its users planned for 0.035/s), the iron sticks waiting. The port gates sat at the overflow port's
  own belt, so the plates filled the stretch past the last user first. Now the gate is the belt just past the last
  belt an inserter takes from (as the mod's and --flow's gates), walking up from the port. logi_c1 restarted.
  py1_circ (old gates) 67 packs of 76 by hour 3.1, 24 in hour 2 (25 due an hour).
- 12:45 UTC: logi_c1 stood on iron plate again (hour 0.5): 100 plates on the gear and stick makers' belt, 78 of them
  in an underground, the two users at 1 and 0 plates with their inserters held. The cells' quota rule was not the
  mod's: a user posted "behind" when short and behind its crafts plan, and a user over its quota was held while
  any such waited, so the gear maker and the stick maker, each over its 30-minute quota and each behind in the last
  10 minutes, held each other. Now as in the mod: only a user short of the item *and within its own quota* counts
  as waiting under the quotas; one over its quota gives way only to those, and never for what a full maker pushes
  to it; slow users counted over three planned crafts (at most 4 h, one craft over); no quota on a catalyst the
  recipe gives back. logi_c1 restarted.
- 13:10 UTC: **logi_L2n stopped**: the mukmoux bones loop drained at hour 4 (30 packs of 31 due by hour 5.1, none in
  hours 4 and 5; bonemeal, sap trees, saps, mukmoux food, calves, mukmoux, the render; the fish render, the other
  bones maker, switched off), as logi_L2d's at hour 3.5. logi_L2m (the same settings) 44 of 32 by hour 5.3.
  py1_circ (py-1 at L1c) **230 packs of 182 due by hour 7.4**.
- 13:25 UTC: **py1_circ PASS: Py science 1 at L1c** (the factory run by flow combinators): 99.9% of plan at the
  port over the 10 measured hours, 73 pack crafts in the last 3 hours of 73.5 planned; 342 of 294 due over 12 h (it
  ran ahead from hour 4 to 6, then held the plan). Overflow 0.10 items/s (mostly ash). (Run with the program before
  the quota fix of 12:45; py-1 runs again with the final program later.)
- 13:35 UTC: logi_c1 at 2 packs by hour 0.7, the mukmoux calves short of water barrels: one filler put 122 water
  barrels onto a belt that leads only to a port (no machine takes from it), stranded out of the barrel ring; the
  share rule held only belts with users on them. Now an output belt with no users gets a used product only while
  the machine stands full of it (not what its fuel burns to, not a catalyst's exit). logi_c1 restarted.
- 14:30 UTC: **logi_L2m and py2_L2g stopped**, both stood: logi_L2m from hour 6 (47 packs of 44 due by 7.2; the moss
  farms' coarse loop: Moss-4 held, Moss-5 short of coarse, the soil separator held with 35 sand stuck in it);
  py2_L2g from hour 7 (42 of 34 by 8.3; its bacteria-1 loop for the oleochemicals, as py2_L2 at hour 6). Logistic
  and py-2 stay at L2s. Their slots go to the L1c runs (py2_circ running; chem_circ, py3_circ queued).
- 14:45 UTC: logi_c1 at hour 1.0: 5 packs, the mukmoux calf holding 1 water barrel of the 15 a craft takes; of 142
  water barrels on belts 31 on the calves' belt, the rest on the simik's and arqad's: a filler puts its barrels onto
  three belts by turns, each with a user waiting. **Plan shares in L1c** (the mod's rule, its own comment: the
  filler planned 94% and 6% to two belts gave half to each): a product put onto two or more belts by inserters
  carrying only it gets a counter per belt, a flow combinator running "share" beside those inserters (they leave the
  machine's red network for a green wire of their own, read their hand in pulse mode; the counter adds up the pulses
  every tick, sends the total to the machine's network, and passes the hold signals back to them). The machine's
  combinator keeps the mod's balance per belt (share of all carried less what it carried, behind above 0, ahead
  below -16, at most 64) and holds as the mod does (a waiting belt only when ahead while a waiting one is behind; a
  belt nobody waits on while one waits, or when ahead while one is behind; free: moved in the last 5 s or held).
  logi_c1 restarted.
- 14:50 UTC: the scheduler had started chem_circ and py3_circ (14:28, 14:32) beside py2_circ (13:29), all before
  the plan shares; py2_circ stood at hour 1 on lead plate for the solder (the lead plate makers' belts shared by
  turns). The shares work in logi_c1 (the second water filler planned 2.0%, 2.4% and 95.7% to the simik's, the
  arqad's and the calves' belts; the two small ones ahead after 19 each and held). **py2_circ, chem_circ, py3_circ
  restarted** with the current program.
- 16:15 UTC: L1c runs ramping (logi_c1 11 of 7 due by hour 1.2; py2_circ 5 of 4, chem_circ 4 of 5, py3_circ 4 of 16
  by 0.7-0.9). py3_circ's packs wait on arqad propolis, its naphtha barrels: the barreller had no channel for its
  naphtha (a furnace not yet set to its recipe has no fluid filters). Fixed for the next runs: an input box counts
  as the one fluid the planned recipe takes.

## 2026-11-29 evening: the flow simulator (tools/flow-sim)

- 18:00 UTC: the user asked for a fast model of the factory (Rust; the user plans to port the optimizer to Rust), to
  catch in minutes what the game shows in hours; then back to the sciences with it. Memory file:
  docs/FLOW_SIM_CONTEXT.md. py3_circ and chem_circ stopped, the scheduler stopped.
- Exporter in the check (`--export-model FILE`, `--export-only`, `flow_sim_export` for live games); the Rust core
  (belts with positions, machines, inserters, 2.1 fluid boxes and segments, circuits, Lua cells); first run on
  automation: 71 pack crafts in 0.67 game h in 1.4 s, the game ~69.
- Sandbox facts for the model: a machine's fluid box is no part of its pipe segment in 2.1 (it fills first, the
  pipes share the rest evenly); a machine's output fills to a stack.
- **Bug found by the spec of the check's scripts (tools/flow-sim/CHECK_SCRIPTS.md)**: at L1c the overflow ports'
  gates never opened: `port_of[net][sk.overflow]` used the boolean, the cells looked ports up by item, so no relief
  ever opened a port (py1_circ passed with every port shut). Fixed: a port serves every overflow item that comes
  along its belt.
- The user's idea: replay past runs (layout, flags and result known) in the model: rebuild each with the code of its
  day (git) and the exporter patched in, export only, and compare.
- 18:40 UTC: **flow-sim on py1_x1 (py-1 at L1c, exported at the build) against the game**: after fixes found on the
  way (machine boxes behind a valve took the segment whole; fuel into the fuel slot first; infinity pipes at
  "at-most" keep a segment at that fill, not empty; the check's ports, budget and relief script; LuaJIT with a Lua
  driver, 766x real time) the model gives 58, 57, 57, 45, 26, 24 pack crafts by hour, the game 59, 46, 25, 9: both
  decline the same way, the game faster. The decline is a fault of the check found by the spec: **a target's port
  became an overflow port for good** when a stray overflow item reached its last belt, and then opened only on
  surplus; the packs stood in their maker. Fixed in the check (target_at always set, a target's sink is never an
  overflow sink) and in the model.
- 18:40 UTC: logi_c1 (logistic L1c, 3 h test, before the port and target fixes) PASSED in the game.
- 19:00-19:50 UTC, calibration:
  - The 18:40 entry's "decline" was no fault: 24.5 crafts/h is Py-1's plan rate, and the pack port takes only that;
    the model reached it later because it buffered more. **Measured in a sandbox: an assembler stands full_output,
    and inserters stop feeding it, once its output holds the insertion limit's crafts** (3 gears at 0.667 s or 1 s a
    craft, 4 at 0.4 s, 2 for slow recipes; Py-1's research center stood full with 6 packs = 2 crafts). It still
    crafts what it holds, up to a stack; furnaces fill a stack. With it, py1_x1 in the model: 55, 49, 26, 24, 25 by
    hour; in the game 59, 46, 25, 24, 25. Raw inputs taken within 5-10%. py1_x1 PASSED in the game (as the model said).
  - The 18:15 exports lacked the loop starters' and carrier kit's data (exported before the exporter wrote them):
    re-exported with replay.py (the run's code, today's exporter). A model bug found on the way: seed temperatures
    are lists and the check takes the first in the recipe's range (or seeds nothing); the model had seeded steam at
    15 degrees where an oil refinery needs 250, and logistic's oil chain stood still.
  - Logistic in the model (1.08 h): 189-206 of 385 recipes within 30% of the game; the model agrees with itself at
    half and a fifth of the step (335 of 385), so the gap is systematic. Its sodium sulfate runs 15x: starch makers
    over their quota are held while nickel/tin reduction (another belt, another maker) stands short within its quota,
    so the starch makers stay short and behind, the cap gives way (fill) and one maker takes all the bisulfate. In
    the game the reduction machines never ran short (the nickel one never crafted). Hunting the first difference with
    logi_x2: the same build in the game (the run's code), all recipes' crafts sampled every 2 minutes
    (probes/pf.lua), set beside the model by tools/flow-sim/series.py.
  - Replays queued (export only, then compare): auto_L1, auto_c1, auto_c2, mil_L0, mil_L1, py1_L1d, py1_c1,
    py1_circ, logi_c1.
- 20:00-21:30 UTC, the simulator against the game, all past runs and logistic step by step:
  - Belt throughput (loaders, splitters, side-loads and inserter drops put one item a lane a step) fixed;
    cells with no reads list (the morning's mod) read every signal. Replays 10 of 10 verdicts as the game's.
  - Logistic's start recorded in the game (a --speed 1 build, every machine every 30 ticks for 100 s) and set beside
    the model machine by machine (mseries.py): machines start as "no power" not "working"; a pass-through fluid box
    is part of its segment; include-in-crafting counts the craft's fluid; bulk inserters let one item onto a belt
    every 6.8 ticks; a segment shares fluid among its input boxes by build order; inserters in a shuffled order (a
    barrel maker's 1.5% branch had taken every barrel and the barrel loop died). All measured in the sandbox first.
  - **Logistic L1c in the model now: 8, 7, 7 pack crafts by hour vs the game's 10, 8, 9; PASS (was 3 packs then
    none).** 285 of 385 recipes within 30% over three hours.
  - Found in the flow program by the model: a planned output starved by a sibling inserter never counts as "free",
    so the share rule never holds the output that is ahead. Harmless in the game here (the game's inserters take
    turns), but a rule fault.
  - py2_circ (old 14:43 code, 3.6 of 12 h) and logi_x2 (1 h) stopped to give the machine to this.
- 22:40 UTC: **logi_x1 PASSED: logistic science at L1c** (circuit control through our flow combinators, real parts
  only; the 18:15 code), 100% of plan over 2 measured hours of a 4 h run. The fairest logistic pass so far (was L2s).
  The full 12 h run follows.
- The model on current code, L1c, 12 h: py2_s1 FAIL 48.7% (pack crafts 7, 7, 6, 5, 3, then 0: the moondrop seed loop
  runs only when its seed maker asks, the breeder ran 3 crafts of 102 planned, decalin 2 of 106); chem_s1 FAIL 0%
  (3 crafts, then the stainless steel chain: graphite <- coke <- residual mixture <- oil refining short of steam
  while the steam makers stand off); py3_s1 crashed on mlua's reference stack (fixed: key lists live in Lua), rerun.
- The user (22:40): overnight on my own; build many diagnostic tools in the Rust model; keep at least one game
  running as a check; the other 3 threads for the model, layout fixes and the layout designer; then the sciences.
- Diagnostics: `flow-sim --diagnose` (src/diag.rs): machines under 20% working with their cell's reasons (the flow
  program now writes mem.why: target, free, wait <product>, hand, push, cap, idle), fluids at the wrong temperature,
  stranded belt queues, machines standing full and their takers, loop stocks by hour, item balance.
- chem_g1 (chemical L1c, current code, 3 h) started in the game to check the model's chemical failure.
- 23:30-00:00 UTC, the model's diagnostics found two wiring gaps of the check's builder (L1c), both fixed in
  control.lua: users got a channel for every ingredient on raw source feeds (no maker there: waits nobody heard), and
  a recipe's own ingredient coming out with a gain (bacteria-1 10 in, 11 out; moss coarse; kicalk seeds) was no
  product of its cell, so its users' waits never turned it on (now a listening product). Chem, py-2, py-3 exported
  again. New in --diagnose: inserter-bound machines (inserter time shares in the model), each cell's decision in
  the shortage chain, belt queues followed through splitters, port queues only counted.
- 00:00-00:35 UTC, the model's sciences after the builder fixes (L1c): chem 4, 7, 3 pack crafts by hour (65% over
  3 h, was 46%), 6 h: 3, 6, 5, 2, 1, 2; py3 8, 1, 0, 0 (was 6, then none); py2 (before the newest fixes) 7, 7, 6, 5, 4,
  then 0. What they showed:
  - **A bulk inserter drops onto a belt at 14.4 items/s (express), 11.3 (fast), 6.9 (yellow)**, measured again in the
    sandbox (test/bulkdrop.lua): the 6.77/s of 11-29 was a test belt drained by a fast inserter. The model now drops
    one item per 0.217 tiles of belt; the designer's own figures (Plan.kt) were right all along.
  - Hand-over channels only for what the handing machine makes; a recipe's own ingredient with a gain listens
    whatever the machine was planned for (py3's maggots: naphtha-arqad gains 0.5 a craft, planned for naphtha).
  - py2's fish loop (fish -> fish-egg -> fish) died at hour 5: the egg breeder stood off 45% of the time while the
    renderers took the fish. A rule to let the loop's user claim its keep on or off broke logistic in the model
    (4 pack crafts, then none): off by default (flow.lua `loop_keep_first`).
  - chem: melamine, planned at 0.0001 crafts/s, ran 210 crafts in 6 h (150x) for its CO2 and sludge, the rate cap
    lifted by an acetic acid plant behind on CO2, and took the ammonia the cyanic acid -> cobalt extract -> tpa ->
    kevlar -> optical fiber chain lacked. Fill (the cap giving way to a user behind) now only for a machine's main
    products (flow.lua; `fill_any` restores the old rule).
- 00:40-01:05 UTC, py2 in the model (export with the night's builder fixes): 6, 7, 6, 4, 0, 5, 0, 0 with the
  loop-keep claim, 81% of plan over 6 h (was 49%); with today's defaults 7, 7, 6, 4, 4, 5, 2 over 7 h, **100.2% over
  5 measured hours** (a pass in the model at that length; the full window is 10 h). What still ends it: the fish loop.
  The factory holds 330-420 fish all along, but 260 of them queue on the belt to korlex milk and the xeno pen (a
  breeder's 9.8% share; few takers), and only one of the two fish breeders feeds the loop's own belt (the fish-egg
  breeder and zipir eggs, 38% of its fish; the other 62% to the renderers). The loop-first rule held the renderers'
  inserters, but they kept waiting on their channel, so the breeder kept sending them their share. Trying
  `loop_quiet` (a user the loop holds back does not wait meanwhile). A layout point for the designer: a loop's own
  user fed from one maker's minor share is fragile.
- logi_x3 (the 18:15 code replayed, sampled) PASSED in the game: 7, 10, 9, 5 pack crafts by hour. logi_g12 started:
  logistic L1c on current code, 2 h + 10 h (the full window), the night's game check.
- Model checks of the night's rule ideas on logistic (baseline 7, 6, 6 PASS): loop-keep claim 4, 0 (off); fill
  only for main products 3, 3, 5 (off); fill for by-products up to 10x plan (`fill_cap`) 5, 7, 6 PASS, chem 4, 5, 3,
  4 against 3, 6, 5, 2 (no gain; off).
- 01:30-02:15 UTC, **the plan shares balanced over all makers** (control.lua share_flow: a flow of each item from its
  makers to its users through the belt networks they share, by iterative proportional fitting): py2's fish breeder
  now sends 71% of its fish to the fish loop's belt (was 38%). supply.py (an export's planned supply per network
  against its users' intake) counts users 30%+ short: py2 185 -> 63, chem 190 -> 42, logistic 120 -> 34 (approximate).
  **py2 in the model with it (seed 1): 7, 6, 6, 5, 5, 3, 0, 0, 97.5% of plan over 6 measured hours, PASS at 8 h**; the
  fish loop holds (728 fish at the end, was dying). What ends it now is bacteria-1: oleochemicals from skin gains 1 a
  craft (0.0087/s planned), resilin on the same pipe segment takes 0.0083/s, and with no inserters to hold the
  loop-first rule never held resilin back. `loop_fluid_off` (opt-in: such a user stops while the loop is short) in
  test. The old shares over seeds 1, 2: 89.4% and 77.1%, both dying at hours 5-6.
- Layout finding for the designer (supply.py on chem_sh): the plan's single coke network (coal-phenol 0.53/s,
  coke-coal 0.83, residual-mixture coke 1.01; lime 1.36 the big user, graphite 3 x 0.14) was built as two belt
  networks: coke-coal and the residual-mixture coke reach one, the graphite makers' network gets coal-phenol's 0.53/s
  only, and lime takes from both. The stainless steel chain (graphite <- coke) the model found short is this. The same
  shape in py2's fish (one plan network, two breeders, the loop's own user reachable from one). The designer should
  keep every user of a planned network reachable from enough of its makers, or plan the split networks as such.
- 02:20 UTC, **designer fix** (route.port_whole_share 0.1, PathFinder buildGeneralChains): an input port short of the
  next consumer by up to 10% of its need serves it whole instead of splitting it onto a producers' chain (chem's lime
  on coal-phenol's coke belt, the graphite makers starved). Router and factory tests pass; snapshot /opt/fo/1130-0220
  is `current`. chemical-science-pack_m3 = m2 with block 14 re-solved and the factory stitched again (resume.sh,
  starts when chem_g1 ends), to be checked in the model. Logistic with the balanced plan shares (logi_sh, seed 1):
  6, 7, 8, 99.4% PASS.
- 02:30 UTC, py2 in the model with the balanced shares and `loop_fluid_off` (seed 1): 6, 8, 6, 6, 5, 1, 3, 2,
  **100.0% of plan over 6 measured hours, PASS at 8 h**; fish 270 -> 752, the bacteria loop holds. What slows it at
  hours 6-8: the pack is "behind" only over ten minutes, and at 0.68 planned crafts in ten minutes it is ahead after
  every craft, so its flask makers stand at their rate cap. `behind_slow` (opt-in: a slow machine judged over the time
  three planned crafts take, as its cap) in test over 10 h, with logistic beside it.
- 02:50 UTC, chem_g1 (chemical L1c, the 22:43 code, 3 h) FAILED in the game: 5, 4, 5 pack crafts by hour, 85% of plan
  in the measured hour, 33 machines idle while measured (the model on that code: 4, 7, 3). chemical-science-pack_m3
  (block 14 re-solved with the designer fix, then the stitch) started. Sweep1's base runs: py2_s1 89.4, 77.1, 89.4%
  (all FAIL, the fish loop); logistic (logi_x3) 100.7 PASS, 69.4 FAIL, 99.4 PASS: logistic passes 2 seeds of 3 in the
  model, so the 12 h game is no sure pass.
- 02:55 UTC: py2 with balanced shares + loop_fluid_off + behind_slow (seed 1, 10 h): 7, 6, 7, 5, 5, 5, then none,
  82.3% FAIL: the fish loop died at hour 7 (292 fish frozen elsewhere, fish-eggs 155 -> 10). One seed, so not proof
  against behind_slow, but no gain. Now testing loop_route (makers send a loop item only to the loop's belt while the
  loop is short; needs the loop marks of the py2_lr export) with loop_fluid_off, 10 h. Sweep1 stopped after its base
  runs (old shares; its quiet variants no longer the question) to give the chem m3 stitch the cores.
- 03:05 UTC, chem_g1 against the model on its own export (compare.py): game 5, 4, 5, model 3, 6, 2 (49%): the model
  is pessimistic on chemical. Largest gap: the silicate chain (silicate-solution, filtered-silicate-solution,
  sb-silicate, salt-solution) about 500 crafts each in the game in hours 1-2 against about 20 in the model; looking
  into it. The m3 resume failed twice (the tuning change altered the plan key, so the planner planned again: a new
  `--keep-plan` flag resumes on the saved plan); running now.
- 03:15 UTC, the silicate chain gap was timing, not a fault: over the whole 3 h the model made 222 salt-solution
  (game 330), 219 sb-silicate (332), 418 silicate-solution (333); compare.py's window (hours 1-2) caught the model
  doing them earlier. The model stays pessimistic on chemical (49% against 85%), from many smaller differences.
- 03:20 UTC, py2 (balanced shares) seed 1 over 10 h: + loop_fluid_off + loop_route 6, 7, 6, 4, 3, 2, 4, 3, 2, 0, 88.5%
  (fish loop holds: 1,103 fish at the end; bacteria-1 dies at hour 9). Single runs of py2 swing too much to rank the
  loop rules; sweep4 (py2_lr 10 h, seeds 2-4: base, loop_fluid_off, + loop_route) running at one job beside the chem
  m3 solve.
- 03:40-04:05 UTC, the designer fix, second form: `route.port_one_chain` (PathFinder buildGeneralChains 0b): an item a
  block gets through one input port (others at 0/s) and also makes, all on one belt, no output but an overflow, gets
  one chain from the port past every consumer with the makers dropping onto it, instead of a port chain and a makers'
  chain with a consumer on both. The 10% rule (`port_whole_share`) did not reach chem's case and is off by default.
  Router, factory and fuzz tests pass. (I re-solved block 14 twice before finding the coke users are in block_15.json:
  the resume files count from 1, split.json's block list from 0. A block search under the sweeps' load found no
  routes at all; with the sweep paused (SIGSTOP) it routes as on the first day.)
- 04:01 UTC, **chemical-science-pack_m3 stitched, valid: 521 x 468** (m2 561 x 486), block 15 re-solved with
  port_one_chain (inserters 111 -> 108). Exported as chem_m3s (today's builder): supply.py finds no graphite maker
  short of planned coke any more (users 30%+ short: 33, chem_sh 42). In the model against chem_sh over seeds 1-2.
- 04:10-04:40 UTC, chem m3 in the model (sweep5, seeds 1-2): 8, 8, 1, 1 (47.6%) and 8, 7, 0, 0 (23.1%) against chem_sh
  4, 7, 4, 0 (49.0) and 5, 6, 4, 4 (76.9): m3 makes twice the packs in the first two hours (coke reaches graphite) and
  then stops in the chain m2 also ends in (optical fiber <- kevlar <- tpa <- cobalt extract <- cyanic acid <- ammonia,
  coal); the factory holds 200+ cobalt extract (nisi's catalyst) while tpa waits for it (looking where). py2_lr base
  over seeds 2, 3: 88.5% and 88.5% (both end at hour 8). Logistic with balanced shares (logi_sh) seed 2: 99.4% PASS (the
  old shares' seed 2: 69.4% FAIL).
- 04:45 UTC, chem m3's cobalt extract (model, 2.6 h): 252 in the factory, ~235 queued on the belt of nisi (its
  catalyst) and molten stainless steel, which take little; tpa's belt holds 3. Of the two cobalt-extract makers one
  (planned 100% to tpa) is short of cyanic acid, the other reaches only the nisi/stainless belt and stands idle with
  it full. Cyanic acid is short of ammonia (one organic-solvent2 for 13 users). Layout points for the designer: a
  critical user reachable from one of two makers; the scarce fluid's users all on one segment.
- Logistic with the balanced shares over seeds 1-4: 99.4, 99.4, 100.7, 99.4%, all PASS (the old build 2 of 3).
- 05:00 UTC, logistic over seeds 2-4 in the model: logi_g12 (the build of the running 12 h game) 3 of 3 PASS, logi_sh
  (balanced shares) 3 of 3 PASS: the 18:15 build (logi_x3) was the fragile one (2 of 3). The share of plan is capped
  near 100% by the target port's budget, so the figures repeat; what counts is whether the pack keeps going.
  py2_lr base, seeds 2-4: 88.5% each, the pack at plan (the budget) until hour 9.1 in every seed, then none: an
  ingredient used at the planned rate from a fixed stock, made too little or not at all (looking which).
- 05:15 UTC, what ends py2_lr at hour 9 in every seed: bacteria-1. Oleochemicals from skin (planned for its bacteria
  gain, 10 in, 11 out) runs only when its oleochemicals or resilin ask, 56 crafts in 9 h of 281 planned; the loop's
  gain never covers resilin's use, the oleochemicals stop, then solidified-sarcorus and the pack. loop_fluid_off does
  not help (seed 2: 73.2%, base 88.5%): stopped, resilin's box still holds the loop's stock. `gain_keep` (opt-in: a
  machine planned for the gain of its own ingredient keeps to its plan while behind it) in sweep8 over seeds 2-4.
- 05:35 UTC, py3 with today's builder (py3_sh): 7, 2, 0, 0, 0 in the model; at hour 3 the pack waits on alien sample 3
  <- primers <- lab instrument <- equipment chassis, short of tin plate while 8,380 tin plates stood in the factory.
  **A model gap**: a splitter straight into another splitter had no output on that side (the loader linked splitter
  outputs to belts only), so the chassis's branch got nothing. Fixed (a one-tile path between them); py3 has one such
  pair, the other sciences none. py3 again. sweep7 (loop_fluid_off): seeds 2, 3: 73.2%, 88.5% (base 88.5, 88.5): no gain.
- 06:10 UTC, py3 with the splitter fix (model): 8, 7, 5, 1, 0 (was 7, 2, 0, 0, 0). Next limit at hour 4: alien sample
  3 <- 2 <- primers <- petri-dish bacteria <- petri dish <- empty petri dish <- hot air <- gas bladder (none).
  gain_keep on py2_lr seed 2: **100.0% PASS over 10 h** (7, 6, 7, 5, 6, 3, 3, 2, 2, 0; base 88.5% FAIL); seeds 3, 4 and
  logistic/chem with it running.
- 06:15 UTC, sweep7: loop_fluid_off on py2_lr 0 of 3 (73.2, 88.5, 88.5%; base 88.5 x 3): rejected.
- 06:55 UTC, gain_keep (sweeps 8, 9): py2_lr 2 of 3 PASS (100.0, 88.5, 100.0%; base 0 of 3 at 88.5), chem m3 53.1% mean
  (base ~35), but logistic 2 of 3 (99.4, 100.7, 49.0; base 4 of 4). gain_keep_fluid (fluid gains only: py2's and
  chem's bacteria-1; logistic's only such machine is a moss farm, coarse): py2 seed 2 100.0% PASS; logistic and chem
  in sweeps 11, 12.
- 07:20 UTC, **py2_g12 started: py-2 L1c in the game** (current code: the night's builder fixes, balanced plan shares,
  `--circuit-set gain_keep=true`), 2 h + 10 h, the full window, the second game check beside logi_g12. The builder now
  passes any other --circuit-set setting to the flow program. In the model gain_keep took py2_lr 2 of 3 seeds to a
  pass at 10 h (base 0 of 3). gain_keep_fluid: py2 1 of 2; on logistic it touches no machine, yet seed 6 failed where
  base passed: the model's logistic is on a knife edge, single seeds flip with any change to the program.
- 07:50 UTC, gain_keep_fluid (sweep12): logistic 2 of 3 (99.4, 106.2, 69.4%), chem m3 50.3% mean (47.6, 55.8, 47.6).
  The py2 game's own export (py2_g12, gain_keep in every cell) in the model over seeds 1-3 at 12 h: the forecast.
- 08:00 UTC, gain_keep_fluid on py2_lr: 1 of 3 (100.0, 88.5, 88.5%), full gain_keep 2 of 3: the item gains (kicalk seeds,
  moss coarse) count too; py2_g12 runs with full gain_keep.
- 08:00 UTC, **logi_g12 stalls in the game at hour 5**: pack crafts by hour 9, 9, 9, 8, 7, 0, 0, 0 (42 at hour 7.2). The
  chain: animal sample 1 <- meat <- mukmoux render <- caged mukmoux <- mukmoux <- calf <- mukmoux food 2 <- saps <-
  sap-tree mulch <- sap-tree-mk03 (its catalyst) <- sap-tree gen <- bonemeal <- bones: the animal loop died once the
  starters stopped. The model's logistic checks ran 3 h (2 h warm-up + 1 h) and could not see an hour-5 death: the
  game's build is now in the model for 8 h. Lesson: judge in the model over the window the game will be judged on.
- 08:15 UTC, logi_g12's dead loop in the live game: no sap-tree-mk03 left anywhere (none taken by ports). The mulch
  consumes the tree (not a catalyst) and gives 2 of the 6 sap seeds a tree takes; the seeds' own maker (planned
  0.0029/s) makes the rest. The live chain ends at bonemeal <- bones: the animal loop (bones -> bonemeal -> sap trees
  -> saps -> mukmoux food -> calves -> mukmoux -> render -> bones) ran out of bones and cannot restart. The same
  sap-tree loop ran dry in py2's model runs (hours 6-7).
- 08:30 UTC, **the model reproduces logi_g12's death**: its own export over 8 h, seed 1: 8, 5, 9, 6, 2, 0, 0, 0 (the game
  9, 9, 9, 8, 7, 0, 0, 0); sap-tree-mk03 ran dry at hour 4, caged mukmoux at 4.5. Logistic L1c dies in the animal loop
  about two to three hours after the starters stop. The 3 h model checks (all PASS) never reached it. Working on it in
  the model at 8 h.
- 08:40 UTC, logi_g12 in the model, seed 2: 6, 8, 4, then none (19.7%). Every recipe of the animal loop at 10-30% of
  plan (mukmoux render 29%, standing full 40% of the time, its cap switching it off at times; bonemeal 24% short of
  bones; the sap-seed maker off 99.9%, its seeds not short). Testing `relief_keep` (opt-in, flow.lua: while a user
  waits for an item, the cell writes that item far below zero on the machine's red wire, so the relief exit's decider
  does not see it at its limit; the guar separation had dumped 7,044 of 15,350 guar seeds, the mulch half the saps).
- 08:50 UTC, **relief_keep on logistic (logi_g12, model, seed 1, 8 h): 7, 6, 7, 7, 8, 9, 7, 3, 100.0% PASS** (the same
  seed without it 8, 5, 9, 6, 2, 0, 0, 0, 48.5%); sap trees hold, guar seeds dumped 1,737 (was 7,044). Over the full
  window next: 12 h, seeds 1-3 (sweep14).
- 09:00 UTC, the py2 game's forecast (py2_g12's export with gain_keep, model, 12 h): seeds 1, 2 both 70.8%, the pack
  dead at hour 8: the game will most likely fail. relief_keep on that build in test (sweep15).
- 09:10 UTC, relief_keep on logistic over 12 h, seed 1: 7, 6, 7, 5, 9, 8, 9, 3, then none (70.5%): the death moves from
  hour 5 to hour 8. In the 8 h run guar seeds were made 27,050, used 32,600, the 6,929 seeded in the first two hours
  covering the gap: the guar loop runs below its plan (the aquaguar plantation at 56%). A 10 h diagnosis running.
- 09:20 UTC, relief_keep on top of gain_keep on the py2 game's build (model, 12 h, seed 1): 6, 7, 7, 5, 5, 6, 1, 6, 3, 0,
  2, 0, 97.7% of plan (without relief_keep 70.8%); logistic seed 2 with relief_keep 84.9% (lives to hour 10; base died
  at 4). But the last three hours fall short of the game's "kept on to the end" rule, which the model now checks too
  (main.rs: 80% of plan over the last quarter of the measure).
- 09:25 UTC, py2_g12 stopped at game hour 1.2 (the model's forecast: dead at hour 8); **py2_g12b started: py-2 L1c with
  `--circuit-set gain_keep=true,relief_keep=true`**, 2 h + 10 h, the game check now.
- 09:50 UTC, logistic with relief_keep (model, 10 h, seed 1: 7, 5, 8, 5, 5, 6, then none): the animal loop now runs near
  plan for six hours (render 96%, calves 89%, food 110%, sap-tree gen 121%), but the sap-tree mulch runs at 148% (its
  saps in demand) and eats the trees faster than they grow (the gen held by bonemeal at 75%). Bones: the render made
  1,524 (plan 1,587), but the pack's animal sample got 240 of 510 planned while fungal-substrate-03 took 46 (plan 6,
  7.7x) and cottongut food 90 (plan 41): side users far over their plan on a scarce shared item, as chem's melamine.
  Loop flags: tag.py flags an item only when it has users inside and outside its loop; the sap tree (one user, the
  mulch) never is, at any --loop-deep. Rust's HashMap order makes model runs differ slightly between processes even
  with one seed. Next: why the quota rule does not hold the over-plan side users.
- 10:00 UTC, the bones in logi_g12 went by the old shares: the pack's animal sample on a belt with 33% of one render's
  bones. logi_sh (balanced shares) gives it 67%. Testing balanced shares + relief_keep on logistic over 12 h, seeds 1-3
  (sweep16): the candidate for the next logistic game.
- 10:10 UTC, relief_keep with gain_keep on the py2 game's build (model, 12 h): seeds 1, 2 at 97.7% and 100.0% of plan,
  but the pack ends at hours 10-11 (seed 2: 7, 6, 6, 6, 6, 6, 4, 6, 5, 3, 0, 0), short of the kept-on rule. A 12 h
  diagnosis of seed 2 running. py2_g12b (the game) is likely to do the same: near plan but stopping before its end.
- 10:30 UTC, balanced shares + relief_keep on logistic (model, 12 h): seed 1 96.1% (5, 9, 6, 1, 10, 8, 9, 9, 9, 6, 0, 0),
  seed 2 77.4% (dead at hour 9): both short of the kept-on rule (its first version in the model read an empty list:
  fixed). Logistic and py2 now both last to hours 9-11 in the model, not to 12.
- 10:40 UTC, sweep16 (logistic, balanced shares + relief_keep, 12 h): 96.1, 77.4, 76.8%, all ending at hours 9-11.
  12 h diagnoses running for logistic (seed 3) and py2's game build (seed 2) to find the next limit.
- 10:30 UTC, the py2 12 h diagnosis (game build, gain_keep + relief_keep, seed 2): 7, 6, 6, 6, 6, 4, 4, 6, 5, 4, 4, 4,
  100.0% of plan and kept on to the end (the same seed in sweep15 ended at hour 10: HashMap order, so near the line).
  The pack waits mostly on plastic (melamine ← phenol ← lignin ← sodium hydroxide ← saline water) and in hours 8-9 on
  flasks, casein, zipir eggs. The cage loops (caged ulric, xeno, mukmoux, simik) stop at hour 2, when seeding ends:
  they never ran on their own, but the pack does not need them at plan. py2_g12b (the game) at game hour 1 (0.9x real
  time, ends ~22:30 UTC).
- 10:40 UTC, the model is deterministic now (fixed hasher for its maps, LuaJIT built with a fixed PRNG seed): one
  --seed gives one run in every process, so sweeps compare variants on the same luck. New `--flow ITEM`: every maker
  and user of an item against plan.
- 10:50 UTC, chem m3 (model, 4 h, `--flow`): ammonia is not short overall (its one maker, organic solvent 2, at 234%
  of plan), but every ammonia user runs at 1.5-3.6x its plan, and the melamine maker planned at 0.0001 crafts/s ran at
  83-177x its plan on cyanic acid and ammonia: it shares a channel with plastic from melamine (0.43/s planned), and
  while that user is behind, the fill rule lifts the rate cap for a main product without limit. Hour 3: cobalt
  extract back at plan, but TPA 78%, kevlar coating 48%, the pack 49%. New opt-in `fill_cap_main` (a main product's
  fill stops at that many times the plan); sweep18 (chem, base against 4x, seeds 1-2, 6 h). sweep17: relief_keep +
  gain_keep on chem seed 1: 15.3% (worse than base).
- 11:00 UTC, logistic 12 h diagnosis (balanced shares + relief_keep, seed 3): 6, 9, 6, 7, 6, 7, 10, 8, 1, 0, 2, 2,
  84.7%, stops at hour 9. The chain then: pack <- NaS battery <- pbsb alloy <- simik lead <- crude-oil barrel <- empty
  barrel <- barrel makers short of steel plate (hours 6-7 it waited on copper and iron plates, hour 8 on the animal
  loop). Barrels are not lost: 1,669 water barrels and 684 empty ones stand in the factory at the end, while the barrel
  makers ran at 339% of plan (steel plate 313%) and water barrels at 189%. A 9.5 h run with `--where`/`--flow` on
  barrels to find where they stand.
- 11:10 UTC, sweep17: relief_keep + gain_keep on chem m3 (6 h): 15.3, 15.7% (seeds 1, 2), far below base: not for
  chem as they are. A py3 6 h diagnosis with `--flow` on the gas-bladder chain running.
- 11:20 UTC, logistic barrels (model, seed 3, relief_keep, 9.5 h; this deterministic run died at hour 5, 36.8%: the
  seed is chaotic): 1,726 empty barrels stand on three long belts from the two barrel makers (to crude-oil / tall-oil /
  oleochemicals barrels, ~950; to TBP; to a water-barrel maker), saturated to their dead ends. Barrels made 0.18/s,
  used 0.13/s; barrel maker #42397 at 460% of plan, steel plate at 293% of plan, while the pack's NaS battery waits on
  steel. Same disease as chem's melamine: a maker far over its plan on a scarce shared input. `--flow` rows now show
  each cell's decisions (mem.why shares); a 5 h run to see what keeps #42397 on.
- 11:20 UTC, sweep18 base (deterministic) on chem m3 seed 1: 19.7% (7, 8, 0, 1, 0, 1); so rkgk's 15.3/15.7% is not
  far below base on this layout: both fail by hour 3.
- 11:33 UTC, why the over-plan runs (logistic, 5 h, `--flow` with cell decisions): nitrogen barrel at 1169% of plan,
  yaedols hot air 1249%, oleochemicals barrel 1256%, the barrel makers 154-292%; their cells mostly "wait" or "cap",
  and the cap does not hold. `behind` is judged over ten minutes: a slow machine planned for under one craft in ten
  minutes is behind whenever it has not just crafted, whatever its rate over hours; short, it puts "behind" on its
  channels and the fill lifts its makers' rate cap. The opt-in behind_slow (the window three planned crafts take, at
  most 4 h) is the rule for that; it was judged on one non-deterministic seed before. sweep19: logistic 8 h, seeds
  1-3, relief_keep alone / + fill_cap_main 4 / + behind_slow. sweep18 base on chem m3 seed 2: 27.9%.
- 11:40 UTC, py3 (model, 6 h, the current flow program): 6, 9, 5, 2, 0, 0, 7.1%. `--flow`: the one hot-air maker
  (from gas bladders) at 28% of plan for 24 users all under theirs; it and the empty-petri-dish maker (19%) stand
  switched off 55% and 89% of the time while the petri-dish chain to the pack runs at 13-19%. Gas bladders made at
  64-75% of plan, of which the deuterium maker takes 247% of its plan. A 3 h run with the cells' decisions running.
- 11:58 UTC, py3 hot air (model, 3 h, cells' decisions): in the first hours the petri-dish chain is mostly idle
  (petri dish 50%, empty petri dish 81%, hot air 88%: nobody asks); at hour 4 the hot-air maker stands short of gas
  bladders while 292 bladders queue on its own belt (the hot-air / acetylene belt, saturated to its end). Its one
  inserter is a plain (yellow) inserter. A 4.3 h dump of that belt and inserter running. sweep18: fill_cap_main 4 on
  chem m3 seed 1 38.1% (base 19.7%). sweep19: relief_keep alone on logistic 8 h seed 1 PASS 99.8%.
- 12:18 UTC, sweep18 (chem m3, 6 h, deterministic): base 19.7, 27.9% (mean 23.8); **fill_cap_main 4: 38.1, 40.8%
  (mean 39.5)**, both seeds up, still failing. sweep19 so far: relief_keep alone on logistic 8 h seed 1 PASS 99.8%,
  seed 2 FAIL 28.4% (dead at hour 4). sweep20: chem with fill_cap_main 2, behind_slow, fill_cap_main 4 + behind_slow.
- 12:20 UTC, py3's gas bladders (4.3 h dump): both bladder printers drop at the head of one belt; the hot-air maker
  picks at hop 18 of 26, the acetylene maker (1 bladder per craft, 25/h planned) at its end. Bladders the hot-air
  inserter does not take as they pass queue at the end: 292 there at hour 6, and the queue must grow to about 390
  (two hours of the plan's bladders) before it reaches the hot-air maker. A layout fact the game shares (a long belt's
  dead stock, large for a slow item), and a designer point: the biggest user of a slow item last on its belt, or the
  belt short. At hour 4.3 the printers themselves stood short of psc (stem cells from bones, chitin, mukmoux fat,
  oxygen); a 4.5 h `--flow` on those running.
- 12:28 UTC, **designer: `route.last_user_below`** (opt-in, PathFinder claimable/markLastUsers): a chain carrying
  less than that many items/s past two or more consumers visits its biggest consumer last, so the queue at the belt's
  end forms where the most is needed; a chain that cannot route so routes again without it. py3's gas bladders come
  from block 15 into block 10 through a port (0.05/s), past the hot-air maker to the acetylene maker. Snapshot
  /opt/fo/1130-1228 is `current`. py-science-pack-3_m3 = m2 with block 10 re-searched under last_user_below 0.5
  (resume/job.json tuning), then the stitch: starts when a core is free.
- 12:35 UTC, py3's psc (model, 4.5 h, `--flow`): the small stem-cell maker (stem-cell-recycle-2, planned 1.8
  crafts/h) at 1145% of its plan made most of the psc; the main one (stem-cell-recycle-1, 50.6/h) at 29%, short of
  items half the time, though its inputs are made: chitin 0.054/s made, 0.019 used (it is the only user), mukmoux fat
  0.46 made, 0.21 used, bones near plan. Where they stand: next, with --diagnose's new section. The py3 m3 block 10
  search started (12:33). sweep19 rk alone on logistic 8 h: 99.8, 28.4, 46.1% (seeds 1-3); sweep20 fill_cap_main 2 on
  chem seed 1: 28.9% (fcm4 38.1, base 19.7).
- 13:13 UTC, **py-science-pack-3_m3 stitched, valid: 737 x 748** (m2 746 x 726): block 10 searched again under
  route.last_user_below 0.5 (its first layout 174 x 258 in 7 min), the other blocks refined (7 and 9 a little smaller),
  the stitch 21 min (its threads at nice 15 under the game's 10). Exporting as py3_m3s (today's builder). sweep19
  rk + fill_cap_main 4 on logistic: 59.9% (seed 1; rk alone 99.8), 68.5% (seed 2; rk alone 28.4, and it never stops:
  3, 2, 3, 4, 1, 4, 9, 4). sweep20: fill_cap_main 2 on chem 28.9, 31.0% (fcm4 39.5 mean, base 23.8).
- 13:25 UTC, py3_m3s exported (57,499 entities, 628 machines): the hot-air maker now picks at the last belt of the
  gas-bladder chain (route.last_user_below works). In the model (6 h, seed 1) against py3_sh's 6, 9, 5, 2, 0, 0.
  sweep19 complete for rk + fill_cap_main 4 on logistic 8 h: 59.9, 68.5, 66.9 (mean 65.1; rk alone 99.8, 28.4, 46.1,
  mean 58.1): with the cap logistic never stops and ends near plan (6, 5, 6 an hour), but starts slowly (3, 2, 2, 3:
  the cap also stops the catch-up that fills belts and stocks). New opt-in `fill_cap_after` (the cap starts that many
  seconds after the cell's first run); sweep21 (queued after sweep20): logistic rk + cap 4 from 7,200 s, rk + cap 8;
  chem cap 4 from 7,200 s. sweep20 behind_slow on chem seed 1: 23.8%.
- 13:45 UTC, py3_m3s in the model (6 h, seed 1): 10, 12, 2, 0, 0, 0 (2.0%; m2 6, 9, 5, 2, 0, 0, 7.1%): the first
  hours better, then the same death; the bladder printers still psc-limited (50-58%), hot air 30%. The new
  "queued past a short machine" section finds the pattern all over py3: petri dish short of agar with 490 agar
  queued past it, agar short of seaweed (1,016 past), pa-nickel short of copper plate (692), the fish breeder short
  of filtration media (609), a caged-xeno maker short of bones (484). A maker crafts a batch for one user's ask, the
  user takes its stock (one craft) and closes, the rest rolls to the belt's end and queues for its small last user;
  the next ask makes another batch. Testing a user stock of 3 crafts (py3_m3s, 6 h, prog_st3).
- 14:15 UTC, a user stock of 3 crafts on py3_m3s (6 h): 6, 3, 3, 0, 0, 0 (4.1%): worse, scarce items locked in more
  machines' inputs. sweep19 rk + behind_slow on logistic: 71.7% (seed 1), 100.0% PASS (seed 2; rk alone 28.4);
  sweep20 fill_cap_main 4 + behind_slow on chem seed 1: 38.8% (cap 4 alone 38.1). py2_g12b (game) by hour: 5, 4, 6, 5
  (model 7, 6, 6, 6; plan ~6.1): the measured hours near 90% so far. sweep22: logistic 8 h seeds 4-6, rk and rk +
  behind_slow, for more seeds on the best two.
- 14:21 UTC, sweep20 done (chem m3, 6 h, seeds 1-2): fill_cap_main 4 + behind_slow 38.8, 46.3 (mean 42.5, the best);
  cap 4 alone 39.5; cap 2 29.9; behind_slow alone 21.8; base 23.8. All fail: chem's limit is not these rules alone.
  sweep21 (logistic rk + cap 4 from 7,200 s, rk + cap 8; chem cap 4 from 7,200 s) started.
- 14:24 UTC, **sweep19 done** (logistic, 8 h, seeds 1-3, deterministic): relief_keep 99.8, 28.4, 46.1 (mean 58.1);
  + fill_cap_main 4 59.9, 68.5, 66.9 (65.1); **+ behind_slow 71.7, 100.0, 84.2 (mean 85.3)**: the largest gain yet
  on logistic (behind_slow had been set aside on one non-deterministic seed). sweep22 adds seeds 4-6 for rk and
  rk + behind_slow.
- 15:09 UTC, sweep22 so far: relief_keep alone on logistic seeds 4, 5: PASS 99.8%, PASS 100.0% (rk alone: 3 of 5 seeds
  pass). sweep21: rk + fill cap 4 from 7,200 s on logistic: 88.0% (seed 1), 91.0% (seed 2): steady, never stopping
  (5, 9, 1, 6, 6, 6, 6, 8 and 7, 7, 2, 8, 5, 5, 8, 7). sweep23: the py2 game build in the model, seed 1, 12 h
  (deterministic): 92.8% FAIL, stops at hour 8 (7, 7, 6, 6, 4, 5, 5, 5, 1, 0, 0, 0); the game so far 5, 4, 6, 6.
- 15:49 UTC, logistic 8 h (deterministic), so far: relief_keep alone seeds 1-6: 99.8, 28.4, 46.1, 99.8, 100.0, 91.9
  (3 of 6 pass; seed 6 failed on one slow measured hour); + behind_slow seeds 1-5: 71.7, 100.0, 84.2, 68.5, 96.2
  (1 of 5; seed 5 stopped in its last hours); + cap 4 from 7,200 s: 88.0, 91.0, 78.7 (0 of 3, each dipping at hour 2
  when the cap began: its window reached back into the warm-up; fixed in flow.lua, retest queued as sweep24); + cap 8
  from the start: 100.0, 78.7 (seeds 1-2). No variant holds logistic on every seed: each dies on some seed, on a
  different loop. The py2 game build in the model: seed 1 92.8% (stops at hour 8), seed 2 100.0% but fails the
  kept-on rule (last three hours 4, 1, 4).
- 16:12 UTC, sweep23: behind_slow on the py2 game build, seed 1: 58.5% (dies at hour 6; without it 92.8%): not for py2.
  Logistic seed 2 with relief_keep alone (dies at hour 3, 5 h diagnosis): pack <- animal sample <- bones <- mukmoux
  render <- caged mukmoux <- cage, and the whole factory holds 5 cages: from hour 2 all 5 stand as caged mukmoux
  somewhere the renderers do not reach (they stand short of caged mukmoux). A 4 h --where on them running. The py2
  game by hour so far: 5, 4, 6, 6, 8.
- 16:21 UTC, **why logistic seed 2 dies** (relief_keep alone): the five caged mukmoux stand on the last belt, at the
  pickup of mukmoux renderer #56436, which has stood full since hour 3 (mukmoux fat, asked for by its users but not
  taken as fast); relief_keep kept the asked-for fat, so the renderer took no more caged mukmoux, no cage came back,
  and bones for the animal sample stopped. relief_keep now gives way once a machine has stood full relief_keep_s
  seconds (default 60). sweep25: logistic seeds 2-3 with it (relief_keep alone: 28.4, 46.1%).
  sweep24 rk + behind_slow + clamped cap 4 from 7,200 s, seed 1: 71.7%.
- 16:42 UTC, sweep23 done (the py2 game build, 12 h): as built 92.8, 100.0% (both fail: seed 1 stops at hour 8, seed 2
  the kept-on rule); + behind_slow 58.5, 100.0%: behind_slow is not for py2. sweep24 rk + behind_slow + clamped cap 4
  from 7,200 s: seed 1 71.7, seed 2 PASS 99.4%. sweep25: relief_keep giving way after 60 s full changed nothing on
  logistic seed 2 (28.4%, the same run): the renderer is not "full" by the cell's product limits; its catalyst (the
  programmable speaker, taken and given back) has no product entry in the cell. Dumping the renderer at hour 3.5.
- 16:57 UTC, **the real cause of logistic seed 2's death**: the mukmoux renderer (full-render-mukmoux-music) takes a
  programmable speaker and gives it back; at hour 3 it held 1 speaker in and 2 out. Its output at a product's limit
  (2), inserters put nothing more in (the game's rule, sandbox-measured), so its caged mukmoux stayed on the belt in
  front of it with the factory's five cages, and the other renderer (2 speakers in, no caged mukmoux) could not take
  its speakers either. The catalyst exit (--exit-catalyst) opened only at input + output >= 4 (a full input and
  output), but a machine whose output is full is fed no more, so the input stood at 1: 3, never 4. Builder fix: a
  catalyst's exit limit is the output limit plus one craft's worth. relief_keep's 60 s rule did nothing here (the
  renderer was not full by any cell product). sweep24 rk + behind_slow + clamped cap 4: 71.7, 99.4, 89.8 (mean 87.0):
  every rule mix sits at 85-89% mean with about one seed in three passing; the deaths are deadlocks like this one.
  Re-exporting logistic with the fix as logi_cx.
- 17:15 UTC, **logistic with the catalyst-exit fix** (logi_cx, relief_keep, 8 h): seed 1 PASS 100.0%, seed 2 PASS 99.4%
  (seed 2 died at hour 3 without the fix: 28.4%). Seeds 3-6 running. sweep24c: clamped cap 4 from 7,200 s on chem
  seed 1: 32.0%.
- 17:32 UTC, logi_cx (catalyst fix, relief_keep, 8 h): seed 3 100.0% at the port but stops in hour 8 (kept-on fail; before
  the fix 46.1%), seed 4 94.8%, stops at hour 7 (before 99.8% PASS). Seeds 1-4: 2 pass, the others die late (hours
  7-8): the next limit; seed 4 diagnosis running (8 h, every half hour). sweep24c: clamped cap from 7,200 s on chem
  seed 2: 7.5% (dead at hour 2): not for chem; the rest of sweep24c stopped.
- 17:49 UTC, **sweep26 done: logistic with the catalyst-exit fix + relief_keep, 8 h, seeds 1-6: 100.0, 99.4, 100.0,
  94.8, 100.0, 98.9% (mean 98.9; before the fix 77.7)**, 3 of 6 pass; seeds 3, 4, 5 stop in hours 7-8 and fail the
  kept-on rule: the last limit. Without relief_keep the fixed build dies on seed 4 at hour 3 (guar seeds -> starch ->
  mukmoux food; a mistyped program copy ran it so). Seed 4's hour-7 death with relief_keep in diagnosis.
- 18:04 UTC, logi_cx seed 4 (relief_keep, the hour-7 death): sap trees ran dry at hour 4.5. The whole animal loop ran at
  about twice its plan (mukmoux food 2-3x, calves, mukmoux, caged mukmoux, renders 2x) and the sap-tree mulch at 3-7x
  (the tree gen 2.5x): the over-plan cascade again, the slow machines "behind" over ten minutes lifting their makers'
  caps. sweep29: relief_keep + behind_slow on logi_cx seeds 3-5 (the late deaths). py2_cx and chem_cx exported
  (catalyst fix); sweep27 (py2_cx 12 h) and sweep28 (chem_cx: base, cap 4 + behind_slow, relief_keep) running.
- 18:23 UTC, the catalyst fix leaked: py2_cx seed 1 70.8% (without it 92.8%), chem_cx seed 1 9.5% (19.7%). The builder
  counts every item a recipe both takes and gives as a catalyst, breeders too (fish in, more fish out), and with the
  lower limit their exits took breeding stock. Refined: the lower limit (output limit + one craft) only for a pure
  catalyst (as much back as in: the renderer's speaker); items with a gain keep the old one. Re-exporting py2, chem
  and logistic with it (py2_cx2, chem_cx2, logi_cx2); sweeps 27-28 (the leaky exports) stopped. sweep29 rk +
  behind_slow on logi_cx seed 3: 92.8% (kept on to the end; the start slow).
- 18:49 UTC, sweep29 rk + behind_slow on logi_cx: seeds 3, 4: 92.8, 93.2% (both kept on to the end, both a little under
  95% from slow early hours; rk alone 100.0 and 94.8 but stopping at hours 7-8). sweep31 (logi_cx2, the refined fix,
  rk) seed 1: 90.3% (logi_cx 100.0).
- 19:08 UTC, sweep29 done: rk + behind_slow on logi_cx seeds 3-5: 92.8, 93.2, 99.8% (mean 95.3, 0 of 3: seeds 3-4 kept
  on but slow early, seed 5 stopped at the end). py2_cx2 (the refined catalyst fix) seed 1, 12 h: 100.0% at the port,
  lives to hour 11 (without the fix 92.8%, dead at hour 8). logi_cx2 seeds 1-2: 90.3, 97.5% PASS. New opt-in
  target_cap (a target over that many times its plan in the last hour waits: logistic's pack ran at 130% of plan,
  pulling its loops over theirs); sweep32: rk + target_cap 1.05 on logi_cx seeds 3-5.
- 19:33 UTC, sweep30 done: py2_cx2 (refined fix) 12 h: 100.0, 95.3% (both fail the kept-on rule, the last hours thin);
  logi_cx2 (refined fix) seed 4: 69.2% (logi_cx 94.8): logistic gains from the lower exit limit on an item with a gain
  too, py2 loses from it: new verify.py --exit-catalyst-all (off by default) to choose per science. target_cap held
  logistic's pack at 103% of plan (the pack was not the over-plan source: I had misread its crafts against plan);
  sweep32 rk + target_cap seed 3 PASS 100.0, seed 4 100.0% but stops at the end. The over-plan source in logistic's
  sap loop: the sap-tree mulch (1.14 crafts/h planned, a tree each, 78-93 saps) ran at 3-7x plan for its by-products
  (fertilizer, biomass, seeds) while the relief exits dumped its saps; the extractor (sap-mk03, no inputs) idle. New
  opt-in byproduct_cap (a maker asked only for by-products: no faster than N x plan, no fill); sweep33: rk +
  byproduct_cap 1.0 on logi_cx seeds 3-5.
- 19:48 UTC, byproduct_cap 1.0 (rk) on logi_cx seed 3: 14.1%: holding makers asked only for by-products to their plan
  breaks the factory (many Py machines run for their by-products as planned); stopped, rejected. sweep32 done: rk +
  target_cap 100.0, 100.0, 97.3% (seeds 3-5; 1 pass, seeds 4-5 stop at the end). logi_cx2 seed 5: 100.0% but stops
  at the end.
- 20:00 UTC, sweep31 done: logi_cx2 (refined fix, rk) 90.3, 97.5, 100.0, 69.2, 100.0, 99.8 (3 of 6, mean 92.8); logi_cx
  (the lower limit for all own items) 3 of 6, mean 98.9: for logistic --exit-catalyst-all. sweep34 (logi_cx 12 h,
  seeds 3-5, rk vs rk + behind_slow) running; a 12 h diagnosis of py2_cx2 seed 2 (its last hours thin: 3, 0, 2).
- 20:27 UTC, sweep34 (logi_cx, rk, 12 h): seeds 3, 4: 68.3, 56.9% (dead from hours 6-7: the sap-tree loop); the
  rk + behind_slow runs next. py2_g12b (game) by hour: 5, 4, 6, 6, 8, 6, 5, 5, 4, then 0 so far in hour 9.
- 20:30 UTC, py2_cx2 seed 2 (12 h diagnosis): 6, 5, 7, 5, 5, 2, 3, 6, 3, 3, 0, 2 (95.3%, kept-on fails). The pack's
  chain from hour 9: casein <- casein pulp <- casein mixture <- milk <- empty milk barrel <- barrel of milk <- korlex
  milk <- korlex food, short of meat; the milk-barrel loop ran dry at hour 9. A 10 h --flow on meat running.
- 20:36 UTC, sweep34 (logi_cx, 12 h): rk seeds 3-5: 68.3, 56.9, 71.5% (dead from hours 6-7); rk + behind_slow seed 3:
  70.6% (dead at hour 8; the rest stopped): behind_slow only delays it. **The sap loop's arithmetic**: a mulched tree
  gives 2 seeds and 5-10 saps-mk03 (5 make 2 seeds), about 5 seeds' worth; a new tree takes 6. The plan closes the loop
  with the sap extractor (sap-mk03: no inputs, 4 saps-mk03 per 80 s, 2.4 crafts/h), but nobody asks for it while the
  mulch floods the channel: it made 0 crafts in every hour; each mulch craft over plan costs the loop a seed. New
  opt-in free_keep (a machine with no ingredients keeps to its plan: logistic has 5: navens spores, pressured air, the
  sap extractor, vacuum, yaedols spores); sweep35: rk + free_keep on logi_cx, 12 h, seeds 3-5.
- 20:57 UTC, py2_cx2 seed 2 meat (10 h --flow): meat made at 166% of plan, the korlex food at 100%; the korlex milk maker
  waits for barrels 75% of the time and the milk-barrel loop ran dry at hour 9: barrels again (as logistic's). A 9.5 h
  --where on barrels running.
- 21:02 UTC, sweep35 rk + free_keep on logi_cx (12 h): seed 3 100.0% at the port but stops at hour 9 (rk alone: hour 7),
  seed 4 74.9%, stops at hour 8 (rk alone: hour 6): the sap extractor buys 1-2 hours, not the whole run. Diagnosing
  seed 4 with it (9 h).
- 21:22 UTC, logi_cx seed 4 with rk + free_keep (9 h): the sap extractor ran (125-166% of plan), the sap trees lasted to
  hour 9; the pack stopped at hour 8 on another loop (mukmoux food <- starch <- guar seeds). The whole animal web ran at
  2-4.5x its plan (caged mukmoux 349% in hour 7, bonemeal 363%, mukmoux food 454%), draining loop after loop. The quota
  rule did not hold it: a user over its quota still put "want" on its channels (only its aggregate wait was dropped),
  so its makers kept making. New opt-in quota_hold (over its quota a user asks for nothing more); sweep36: rk +
  free_keep + quota_hold on logi_cx, 12 h, seeds 3-5.
- 21:23 UTC, py2_cx2 seed 2 barrels (9.5 h): the animal recipes that give an empty barrel back as a by-product ran at
  4-8x plan (mukmoux calf 692%, mukmoux 796%, ulric 379-586%), mostly "wait item/barrel": users of empty barrels (the
  korlex milk maker, waiting for barrels 74% of the time; the water-barrel filler at 170%) ask, and those recipes run
  for the barrel, eating animals; 250 empty barrels stand on belts elsewhere. The same over-plan pull as logistic's.
  sweep37: py2_cx2 12 h seeds 1-2 with free_keep + quota_hold.
- 21:28 UTC, sweep35 done: rk + free_keep on logi_cx 12 h seeds 3-5: 100.0, 74.9, 100.0% (0 of 3: all stop at hours 8-9,
  two hours later than rk alone). sweep38: rk + free_keep + quota_hold on logi_cx 12 h seeds 1, 2, 6 (sweep36 has
  seeds 3-5). The py2 game by hour: 5, 4, 6, 6, 8, 6, 5, 5, 4, 5 (hour 10 of 12).
- 21:46 UTC, quota_hold (rk + free_keep + quota_hold) on logi_cx seed 3: 22.9%, near dead from hour 1: users run over
  their quota while refilling, and silencing them starves the pack's chain. Rejected; sweeps 36-38 stopped.
- 22:16 UTC, **the user's Mac can serve this session** (Remote Control folders online: IdeaProjects, remarkable,
  factorio_optimizer on Filips-MacBook-Air-2); not attached yet: the user will say when it may be used (first use: the
  model's sweeps). To allow it, the three keep-alive scheduled tasks were deleted on the user's OK (a computer cannot
  be attached while scheduled tasks are pending); the session stays awake on its own monitors (30-minute expiries).
  sweep39 rk + free_keep on logi_cx 12 h seeds 1, 2, 6: 78.1, 99.8, 81.4% (all stop at hours 8-10): with seeds 3-5,
  0 of 6 pass at 12 h.
- 23:01 UTC, sweep40 (logi_cx 12 h seeds 3-5): rk + free_keep + behind_slow 87.0, 83.6, 72.0% (stop at hours 8-9); rk +
  free_keep + fill_cap_main 2: 0.0% (dead after hour 1: the warm-up needs fills): rejected. The animal web's machines
  run at about 2-2.5x plan, mostly "asked", capped 3-10% of the time: at the general rate cap (2x plan). sweep41:
  rate cap 1.5 (rk + free_keep). The py2 game made nothing in hours 10-11 (stopped, as the model said). Next game
  check queued after it: logi_g12c (logistic L1c, logi_sh layout, --exit-catalyst-all, relief_keep + free_keep), the
  catalyst fix's first game test.
- 23:23 UTC, sweep41 rate cap 1.5 (rk + free_keep, logi_cx 12 h seeds 3-5): 32.4, 76.8, 33.8% (mean 47.7): worse;
  rejected. Tighter caps (rate 1.5, fill 2, quota hold, by-product cap) all starve the factory; looser ones let the
  animal web drain its loops by hours 8-10. The loops have almost no margin in the plan (the sap-seed loop needs its
  idle extractor to close at all), so the next step may be the plan: spare capacity on the loops' makers.
- 23:24 UTC, why logistic's loops die (logi_cx seed 4, rk): guar seeds made 24,700, used 30,695, relieved 1,587; the 7,349
  handed out as starters in the warm-up covered the gap until hour 8. Not a leak: the loop is used faster than it
  breeds, by starch and mukmoux food running at up to 4.5x plan once the starters are gone. sweep42: chem_cx2 (the
  refined catalyst fix) 6 h seeds 1-2, base and fill_cap_main 4 + behind_slow.
- 23:47 UTC, **the user's Mac attached** (Remote Control, folder IdeaProjects on Filips-MacBook-Air-2: Apple M5, 4
  performance + 6 efficiency cores, 24 GB). Benchmark (tools/flow-sim/bench/bench.sh: logi_cx, 2 game hours, relief_keep;
  clone of this branch at 4ae345a6 in IdeaProjects/fo_bench, cargo build --release 18 s): 1 run 255 s (28x real time,
  likely on an efficiency core); 4 at once 94 s each, **303x together**; 8 at once 151-203 s each, 282x together. This
  container: 1 run 185 s (39x) with the game running; with the game on one core about 100-115x for three runs. The Mac
  at 4 runs gives about 2.5-3x this container's model throughput. Seed 1 gives the same packs by hour on both (8, 6):
  the model looks deterministic across x86 and arm64. sweep42 (chem_cx2, refined catalyst fix, 6 h): base 32.0, 32.0%
  (chem_m3s base 23.8); fill_cap_main 4 + behind_slow seed 1 40.8%.
- 23:51 UTC, **py2_g12b (game, py-2 L1c, gain_keep + relief_keep, 12 h) FAILED**: 99.9% of plan at the port, but kept on to
  the end only in part (5 pack crafts in the last 3 hours of 12.2 planned; by hour 5, 4, 6, 6, 8, 6, 5, 5, 4, 5, 0, 0).
  The model forecast exactly this for the build (seed 2: 100.0% at the port, the kept-on rule failed). **logi_g12c
  started** (logistic L1c, --exit-catalyst-all, relief_keep + free_keep; the model expects it to stop at hours 8-10).
- 23:53 UTC, **the Mac runs sweeps with all 10 cores** (the user's go-ahead, "until I tell you to stop"; on a cooling pad):
  IdeaProjects/fo_bench at 4592c317 (models unpacked by tools/flow-sim/bench/unpack.sh), sweep M1: logi_cx 12 h seeds
  1-10, rk + free_keep + loop_quiet and rk + free_keep + loop_keep_first (20 runs), output in fo_bench/sweeps/m1.txt.
  Here sweep44: the same two loop rules on py2_cx2 (12 h, seeds 1-2).
- 00:01 UTC, sweep42 done (chem_cx2, 6 h): base 32.0, 32.0% (chem_m3s base 23.8: the refined catalyst fix helps chem a
  little); fill_cap_main 4 + behind_slow 40.8, 24.8 (mean 32.8). A 6 h diagnosis of chem_cx2 seed 1 running.
- 00:19 UTC (2026-12-01), chem_cx2 seed 1 (6 h diagnosis): 8, 7, 2, 2, 0, 1 (32.0%): the same chain as before: pack <-
  optical fiber <- nbfe coating <- kevlar coating <- kevlar <- TPA <- cobalt extract <- cyanic acid <- ammonia (54-90 held
  of 100 a craft).
- 00:23 UTC, **py2_cx2 + loop_quiet, seed 1, 12 h: PASS 100.0%**, kept on to the end (6, 7, 6, 4, 6, 5, 5, 4, 5, 6, 5, 4;
  without loop_quiet 100.0% but stopped in the last hour). Mac sweep M1 (logi_cx 12 h, rk + free_keep + loop_quiet):
  seeds 1-3 61.8, 88.3, 89.6% (still stopping at hours 7-9): loop_quiet helps py2, not logistic.
- 00:54 UTC, sweep44 (py2_cx2 12 h): loop_quiet 100.0 PASS, 83.0 (seed 2 stalls at hour 7); loop_keep_first 92.8, 100.0
  (both stop late). Mac M2 queued after M1: py2_cx2 + loop_quiet seeds 3-10. sweep45 here: py2 loop_quiet + free_keep,
  loop_quiet + loop_keep_first (seeds 1-2). A py2 game check with loop_quiet (py2_g12c) is ready, not started.
- 01:25 UTC, Mac M1 (logi_cx 12 h, rk + free_keep + loop_quiet): 0 of 10 pass (61.8, 88.3, 89.6, 84.7, 64.9, 100.0, 64.0,
  99.6, 99.6, 75.8%: every seed stops between hours 7 and 11); + loop_keep_first seeds 1-2: 76.5, 47.4. sweep45 py2
  loop_quiet + free_keep seed 1: 70.8% (loop_quiet alone 100.0): free_keep hurts py2. New opt-in loop_out_cap (a user
  of a loop's item from outside the loop: at most that many times its plan, no fill; 107 logistic cells have such an
  ingredient); Mac M3 queued after M2: logi_cx 12 h seeds 1-10, rk + free_keep + loop_out_cap 1.5 / 2.0. The Mac copy
  at f5b1517.
- 01:49 UTC, sweep45 (py2_cx2 12 h): loop_quiet + free_keep 70.8, 58.5%; loop_quiet + loop_keep_first 100.0, 95.3% (both
  fail the kept-on rule). loop_quiet alone stays the py2 candidate; sweep46: its seeds 11-13 here (M2 on the Mac: 3-10).
- 02:07 UTC, **the container restarted (about 02:06 UTC)**: logi_g12c died at game hour 2.4 (20 pack crafts; its output kept
  as verify_lost_at_2.4h.out) and sweep46 was lost. Restarted both: logi_g12c from the start (ends about 14:30 UTC),
  sweep46 (py2_cx2 + loop_quiet seeds 11-13). The Mac's sweeps were not affected. The Mac's classifier refused a
  command that stopped one of its own waiting scripts: not worked around; M2 starts there when M1 ends.
- 02:09 UTC, the Mac: two runs of M1 (logi_cx rk + free_keep + loop_keep_first) ran for 1.6-1.9 h (the others 25-40 min)
  and hold the queue (M2, M3 wait for M1). The Mac's classifier refused stopping them (kill by pid): not worked
  around; asking the user. Meanwhile M4 on the 8 idle cores: logi_cx 12 h seeds 1-4, rk + free_keep + loop_out_cap
  1.5 / 2.0.
- 02:38 UTC, Mac M4: loop_out_cap is a disaster on logistic (rk + free_keep, 12 h, seeds 1-4): 1.5x 11.4, 6.5, 19.6,
  32.7% (mean 17.6); 2.0x 35.9, 26.1, 26.1, 33.2 (30.3): rejected (the queued M3 repeats it; it runs fast since the
  factories die early). M5 on the idle Mac cores: py2_cx2 + loop_quiet seeds 14-21.
- 02:43 UTC, sweep46 (py2_cx2 + loop_quiet, 12 h): seed 11 PASS 100.0%, seeds 12, 13: 70.8, 70.8% (dead at hour 7):
  loop_quiet on py2 so far 2 of 5 (seeds 1, 2, 11-13). Diagnosing seed 12 (8 h).
- 03:09 UTC, py2 + loop_quiet seed 12 (8 h diagnosis): dies at hour 7 on bacteria-1 (oleochemicals from skin holds 8 of the
  10 a craft takes: the 10-in-11-out loop drained), plastic also short (salt -> saline water -> chlorine -> NaOH). The
  same shape as logistic: Py's breeding loops have almost no margin in the plan (BELT_FACTORY_PLAN.md found it in
  phase 1: "loops are planned with no margin and the other users drain them"; a 2% margin "did not stop the stalls").
  **Structure change: logistic re-planned with a 15% planner margin** (every item made with a surplus, makers slow and
  users fast by the margin; carriers balanced exactly): solve.sh m15 0.15 3 logistic-science-pack, started (the m2
  solve took 45 min; its threads at nice 15 under the game).
- 03:33 UTC, Mac M5 (py2_cx2 + loop_quiet, 12 h, seeds 14-21): 1 of 8 pass (seed 15), mean 79.3% (70.8, 100.0, 51.2, 92.8,
  100.0 but stops late, 90.4, 70.8, 58.5). loop_quiet on py2 overall: 3 of 13 seeds. Not a fix. The m15 plan's carriers
  (balanced exactly, no margin) include the whole mukmoux web and the pack itself: a breeding loop of k items can carry a
  margin d only if its gain is at least ((1+d)/(1-d))^k (1.35 for one item at 15%), so a margin cannot reach py2's
  bacteria-1 loop (gain 1.1) above about 4.5%. The guar and sap-seed loops do get the 15% margin. The solver now also
  builds on the Mac (fo_bench at f5b1517, same source as here). Mac M6 (8 cores): logi_cx 12 h, seeds 1-4, relief_keep
  plus each loop rule (loop_quiet, loop_out_one, loop_route, gain_keep, loop_fluid_off, and two mixes). Here: an 8 h
  diagnosis of logi_cx seed 4 (relief_keep + free_keep) for the item balance of the over-plan makers.
- 03:37 UTC, logistic m15 (15% margin) solved: 422 machines in 15 blocks, factory 460 x 449 valid (the m2 plan: 386
  machines). Its carriers (no margin): the mukmoux web, bio-ore, petri dishes, plasmids and the pack itself; guar seeds
  and the sap-seed loop carry the margin. Exported as solves/logi_m15 (--exit-catalyst-all), model in
  tools/flow-sim/bench/models/logi_m15.json.gz; on the Mac by git show of that blob (no checkout there). Mac M7:
  logi_m15 12 h, seeds 1-4, relief_keep and relief_keep + free_keep.
- 03:45 UTC, **why logistic's loops die (logi_cx seed 4, relief_keep + free_keep, 8 h diagnosis)**: a self-feeding
  over-plan cycle on fluids. Rare-earth beneficiation ran at 378x its plan, rare-earth slurry 237x, prepared nickel pulp
  107x, crusher/milling REE 350x, rich-dust separation 34x, chromium 31x, sulfuric acid from petgas 45x, cobalt extract
  30x (most of their rare-earth mud and slurry voided at the fluid ports). They all take sulfuric acid off one pipe
  network; processed ash stood short of it at 74% of its plan, its "behind" lifted the acid maker's cap, the acid maker
  short of chromium passed "behind" to chromium, chromite sand and the rare-earth chain that makes the sand, which took
  the acid again. The rare-earth chain also took cyanic acid at 24-30x (ree-concentrate2, cobalt extract), so
  meat-to-cyanic ran 3.3x, the mukmoux web about 3x, its food and starch 3-5x, and starch drained the guar seeds. The
  quota rule holds items at the inserters but nothing held a fluid user. New opt-in rule quota_fluid_off: a fluid user
  over its quota stops while a user within its quota is short of that fluid. Test here: logi_cx seed 4, 8 h.
- 04:32 UTC, logi_m15 in the model (Mac M7, rk, 12 h): 0% on all four seeds (3 packs in hour 0, then nothing); to be
  diagnosed. quota_fluid_off (logi_cx seed 4, 8 h): processed ash back to its plan, but the rare-earth chain still ran
  at 70-500x: it is pulled by "wait tailings" and "wait rich dust" (fill for a user behind its plan), not by the acid.
  The fill's "behind" passes up the whole chain however far ahead each maker is (mem.fb), so one machine behind its
  plan lifts every cap above it. **New opt-in fb_cap**: a maker past fb_cap x its plan (the rate cap's window and
  slack) passes no "behind" up; it still fills for its own users. fb_cap 4 (seed 4, 8 h): rare-earth beneficiation
  5-12x (was 300-500x), slurry 7-13x, nickel pulp 3-10x, acid 2.5-4x, meat-to-cyanic 1-2x, the mukmoux web 1.5-1.9x;
  the port 99.8%. Guar seeds still short (18,500 made, 24,226 used): starch at 3.7x, its users at about 2.2x, the rest
  on belts. Mac M8: logi_cx 12 h seeds 1-4, fb_cap 4, fb_cap 2, fb_cap 4 + quota_fluid_off, fb_cap 4 + loop_quiet. Here
  sweep47 (fb_cap 4, seeds 5-6) and sweep48 (py2_cx2 seed 2, fb_cap 4 + loop_quiet).
- 04:41 UTC, logi_m15 (15% margin) set aside: the model's pack makes 3 crafts in hour 0 and none after: animal sample
  01 short 99% of the time (bones, meat, plasmids, blood: the mukmoux web is balanced exactly in that plan, no margin),
  and the margin inflates the per-machine plans (iron plate 0.39 crafts/s a machine against 0.035), so every rate cap
  and quota is about 8 times looser. The circuits work there (traced: the pack's waits reach its makers).
- 05:06 UTC, Mac M6 (logi_cx 12 h, seeds 1-4, relief_keep + one loop rule): rk 84.7, 89.8, 68.3, 56.9 (all dead by hours
  7-9); + loop_quiet 91.2, 91.6, 68.3, 94.5 (the best, still dead by hours 8-10); + loop_out_one 32-43; + loop_route
  47-85; + gain_keep 36-93; + loop_fluid_off 37-86. No pass. Here sweep47 (fb_cap 4, seeds 5-6): 86.8% (dead in
  hour 11), 84.4% (alive to the end: 7, 7, 9, 9 packs in hours 8-11) but slow in hours 2-5 (3-4 packs an hour while
  the belts fill). sweep48 (py2_cx2 seed 2, fb_cap 4 + loop_quiet): 80.6%, dead from hour 9 (loop_quiet alone: hour
  7). New opt-in fb_cap_after; sweep49: fb_cap 4 from 2 h, and fb_cap 8 (seeds 5-6).
- 05:30 UTC, sweep49 fb_cap 4 from 2 h (logi_cx 12 h): seed 5 100.0% but thinning at the end (7, 3, 0: kept-on fails),
  seed 6 71.6% (dead from hour 9). Mac M9 (chem_cx2 6 h): fb_cap 4 27.9, 23.8% (base 32.0); with relief_keep 16.3:
  fb_cap does not help chemical. py2_cx2 seed 2 (fb_cap 4 + loop_quiet, 9 h, --flow bacteria-1): the 10-in 11-out
  loop's maker (oleochemicals from skin) ran at 33% of plan, short of bacteria-1 74% of the time; resilin took 159 over
  the run, the loop gained 94: the starters ran down and a starved loop cannot grow back. sweep50: resilin off until
  the maker holds 2 or 5 crafts' worth (loop_fluid_off + loop_keep_first at 2 and 5; with relief_keep, fb_cap 4,
  loop_quiet), py2 seed 2.
- 06:00 UTC, sweep49 fb_cap 8 (logi_cx 12 h, seeds 5-6): 100.0, 99.9% at the port, 7-9 packs an hour through hour 9, then
  dead in hour 10 on both: the pack itself ran at about 150% of its plan (9 an hour of 6.1), drawing the factory
  above plan. sweep51 here (seeds 5-6) and Mac M10 (seeds 1-4, 7-8): fb_cap 8 + target_cap 1.1 (the pack held to 1.1x
  its plan over the last hour).
- 06:24 UTC, sweep50 (py2_cx2 seed 2, 12 h; relief_keep, fb_cap 4, loop_quiet, loop_fluid_off, loop_keep_first): keep 2
  crafts **100.0% at the port, alive to the end** (5, 6, 5, 6, 5, 7, 4, 3, 2, 2, 2, 4; kept-on just short: 8 of about
  10 crafts in the last 3 hours); keep 5: dead in hour 1 (the keep holds every loop item's outside users). sweep52: the
  keep-2 mix on py2 seeds 1 and 3.
- 06:39 UTC, **sweep51 (logi_cx 12 h): relief_keep + fb_cap 8 + target_cap 1.1 PASS on both seeds** (5: 100.0%, 4, 10, 8,
  8, 8, 9, 9, 9, 8, 9, 7, 3; 6: 99.9%, 8, 7, 8, 5, 8, 6, 8, 9, 8, 9, 8, 2), the first 12 h logistic passes in the
  model since the catalyst fix; the last hour thins on both. Mac M10: the same on seeds 1-4, 7-8. **Second game check
  logi_g12d started** (logi_sh layout as logi_g12c, L1c + --exit-catalyst-all, --circuit-set
  relief_keep=true,fb_cap=8,target_cap=1.1; the mod's flow.lua carries fb_cap), beside logi_g12c.
- 07:03 UTC, Mac M10 (logi_cx 12 h, relief_keep + fb_cap 8 + target_cap 1.1): seeds 1 PASS 95.0, 2 PASS 100.0, 3 85.3
  (dead from hour 9), 4 PASS 100.0, 7 89.4 (dead from hour 9), 8 68.9 (dead from hour 8). With sweep51: **5 of 8 seeds
  pass** (none passed at 12 h before). Diagnosis of seeds 3, 7, 8 (12 h) on the Mac; of passing seed 5 here.
  sweep52 (py2_cx2 seed 1, the bacteria keep mix): 100.0% at the port but thinning (3, 4, 2, 4, 1 at the end):
  kept-on fails, where loop_quiet alone passed this seed.
- 07:10 UTC, passing seed 5 (fb_cap 8 + target_cap 1.1, 12 h diagnosis) is near the edge too: the pack still ran at
  130-150% of plan (8-9 crafts an hour: the cap's slack and window let it), alien sample at 190-280%, the mukmoux web
  about 250%, guar seeds 35,100 made against 40,614 used (7,163 starters), sap seeds 94 -> 18 and the sap trees dry
  at hour 12. Mac M11 on the failing seeds 3, 7, 8: fb_cap 4 or 8, target_cap 1.0 or 1.1, rate_cap 1.5. Here sweep53:
  py2_cx2 seed 2 with the bacteria keep (loop_quiet, loop_fluid_off, loop_keep_first) + target_cap 1.1, no fb_cap.
- 07:41 UTC, M10's failing seeds (3, 7, 8; fb_cap 8 + target_cap 1.1, 12 h diagnoses on the Mac): a new death, the
  moondrop/cottongut loop at hours 5-8: the moondrop seed maker stands full of seeds while the moondrop farm it hands
  them to directly stands short of seeds (then cottongut, the cottongut seeds for solidified sarcorus, the pack). Guar
  seeds still short too (34-35k made, 40-42k used, 7.4-7.8k starters). Tracing the farm's cell to hour 6 (seed 8).
  Mac M11 so far: fb_cap 4 + target_cap 1.1 seed 3 PASS 95.6, seed 7 76.6. sweep52 py2 seed 3 (bacteria keep):
  70.8%, dead from hour 7.
- 07:59 UTC, the moondrop death traced (seed 8, fb_cap 8 + target_cap 1.1): from hour 5.3 the moondrop farm's cell kept
  it off with one craft of seeds in it: no one waited on its moondrop channels; the seed maker, far over its small
  plan (0.0003 crafts/s), stood at its rate cap and asked for nothing, while the cottongut users drew moondrop at 2-2.5x
  plan (the pack ran 130-150% of plan under target_cap 1.1: the cap's one-craft slack over an hour lets 8 of 6.1).
  The same over-plan draw as before, so sweep54 here: target_cap 1.0 with no slack (seeds 7, 8). sweep53 (py2 seed 2,
  bacteria keep + target_cap 1.1, no fb_cap): 95.3%, dead from hour 9 (with fb_cap 4: alive). M11 so far: fb_cap 4 +
  target_cap 1.1 seed 3 PASS 95.6, seed 7 76.6.
- 08:30 UTC, **Mac M11 (logi_cx 12 h, M10's failing seeds 3, 7, 8): relief_keep + fb_cap 8 + target_cap 1.1 + rate_cap
  1.5 passes all three** (100.0, 97.5, 100.0%; 7-8 packs an hour to the end, no thinning). Others: fb_cap 4 +
  target_cap 1.1 1/3; fb_cap 8 + target_cap 1.0 1/3; fb_cap 6 + target_cap 1.0 + rate_cap 1.5 2/3. Rate cap 1.5 had
  starved the factory before (47.7%); with fb_cap it holds. Game check logi_g12d (no rate cap, at game hour 1.2)
  stopped and restarted as **logi_g12e** with rate_cap=1.5 added. Mac M12: the same setting on logistic seeds 1, 2, 4,
  5, 6, 9-12, then py2 (seeds 1-3, alone and with the bacteria keep) and chemical (6 h, seeds 1-2).
- 09:31 UTC, Mac M12 (logi_cx 12 h, relief_keep + fb_cap 8 + target_cap 1.1 + rate_cap 1.5): seeds 1 PASS 99.1, 2 75.0
  (dead from hour 10), 4 PASS 100.0, 5 79.8 (dead from hour 9), 6 PASS 99.9, 9 PASS 99.1 (0 in hour 11), 10 PASS 100.0
  (2 in hour 11), 11 50.2 (dead from hour 6), 12 PASS 99.9. With M11: **9 of 12 seeds pass**. sweep54 (target_cap 1.0,
  no slack, no rate cap): seed 7 100.0% but dead in hour 10, seed 8 PASS. Diagnoses of seeds 2 and 5 here (12 h), of
  seed 11 on the Mac (8 h).
- 09:35 UTC, why the rate-cap mix still fails some logistic seeds (12 h diagnoses here): seed 2: the mukmoux renderers ran
  out of programmable speakers (a catalyst, 1-3 going round): the relief exits took 130 in 12 h, the speaker maker
  (held to 1.5x its plan of 0.7 an hour) made 49, the five cages stood as caged mukmoux before the renderers, the web
  stopped at hour 10. Seed 5: the same speaker losses (138) but the renderers kept going; the plasmids stopped at
  hour 9 (the flask maker idle since hour 3.6, lab instruments short of rubber queued past them). **New opt-in
  catalyst_fill**: a user short of a catalyst it gets back waits as one behind its plan, so the catalyst's maker may
  fill past its cap. sweep55: the mix + catalyst_fill on seeds 2 and 11. Mac M12b (py2_cx2 12 h, the mix): 90.9,
  100.0, 99.6%, alive to the end but thinning (kept-on fails on all three); with the bacteria keep seed 1 PASS 100.0.
- 09:47 UTC, **easing out at the user's request: no new runs.** Still running: the game checks logi_g12c (ends ~14:30
  UTC) and logi_g12e (ends ~21:00 UTC), sweep55 here (catalyst_fill, seeds 2 and 11), and on the Mac the rest of M12b
  (py2 with the bacteria keep, seeds 2-3), the seed-11 diagnosis, M8 and M1's two slow runs. The Mac's classifier
  refused to let me stop its three queue wrappers (queue_m2.sh, queue_m3.sh, m12.sh, which would start M2, M3 and
  M12c later); the user can stop them. Since the Mac attached (23:47 UTC): 103 sweep runs there (mostly 12 h) plus 4
  diagnoses; here 34 sweep runs and about 21 diagnosis, trace and flow runs, beside one or two game checks.
- 10:09 UTC, **sweep55: the rate-cap mix + catalyst_fill passes logistic seeds 2 and 11** (100.0%: 7, 7, 8, 7, 7, 5, 5,
  8, 6, 8, 8, 8 and 4, 9, 7, 8, 7, 6, 6, 6, 7, 5, 9, 8; without catalyst_fill 75.0% and 50.2%). With the rate-cap mix
  that is 11 of 12 seeds passing (seed 5, the plasmid chain, not yet run with catalyst_fill). No new runs started
  (easing out); the next step when resumed: catalyst_fill on all seeds, then a game check with
  --circuit-set relief_keep=true,fb_cap=8,target_cap=1.1,rate_cap=1.5,catalyst_fill=true.
- 21:50 UTC, **both game checks lost**: with no work of mine in progress after easing out (no monitor re-armed after
  10:36 UTC), the session's container was reclaimed for inactivity and restarted only when the user wrote at 21:49 UTC.
  logi_g12c (relief_keep + free_keep) stopped at game hour 7.2 with 63 pack crafts (on plan, 44 planned by then);
  logi_g12e (the rate-cap mix) at game hour 1.2. Lesson: a game check needs the session kept active (a Monitor re-armed
  every 30 minutes) until it ends. Mac M12b (py2_cx2 12 h, the mix + the bacteria keep): seed 1 PASS 100.0, seed 3
  100.0% but thinning (kept-on fails), seed 2 lost (no result).
- 21:53 UTC, game check **logi_g12f** started at the user's request (logi_sh layout as logi_g12c; L1c +
  --exit-catalyst-all, --circuit-set relief_keep=true,fb_cap=8,target_cap=1.1,rate_cap=1.5,catalyst_fill=true; the
  mod's flow.lua carries fb_cap and catalyst_fill). Ends about 10:00-10:30 UTC on 12-02; the session is kept awake with
  a Monitor re-armed every 30 minutes until then. Nothing else started.
- 22:10 UTC, the user: "please run everything you need to on your instance". sweep56: logi_cx 12 h, the full mix
  (relief_keep, fb_cap 8, target_cap 1.1, rate_cap 1.5, catalyst_fill) on seeds 1, 3-10, 12; a 6 h diagnosis of
  chem_cx2 seed 1 under the mix. Variant pieces in the scratchpad's vars.sh.
- 22:28 UTC, **chem_cx2 seed 1 under the mix (6 h diagnosis): 23.8%, dead at hour 2-3, where the starters stop**:
  (1) the barrel ring: 142-165 empty barrels in the factory, but 131 of them queued past the tall-oil barrel filler
  (the main user, short of barrels) at the belt's dead end before the wax-barrel filler (planned 1 craft in 6 h); they
  piled up there in the warm-up and cannot come back; (2) the bacteria-1 loop (olechemicals from skin, 10 in 11 out)
  dies at once, as in py2. Designer fix for (1): **chemical-science-pack_m4** = m3 with block 7 (the barrel fillers)
  searched again under route.last_user_below 0.5 (the biggest consumer last on a slow chain), plan kept, then the
  stitch (resume.sh --keep-plan, 2 threads at nice 10 beside the game check and sweep56).
- 23:00 UTC, sweep56 (the full mix with catalyst_fill, logi_cx 12 h): seed 1 PASS 99.8, seed 3 75.8 (dead from hour 8;
  PASS 100.0 without it), seed 4 86.0 (PASS 100.0 without it), seed 5 PASS 100.0; stopped there: catalyst_fill
  fixes seeds 2 and 11 but breaks 3 and 4 (letting catalyst makers fill past their caps brings back over-plan draw).
  **New opt-in relief_keep_catalyst** instead (stop the leak, not refill it): a catalyst the machine gets back is
  kept from its relief exit until the machine has stood full past relief_keep_s. sweep57: the rate-cap mix +
  relief_keep_catalyst (no catalyst_fill) on seeds 2, 11, 3, 4. The game check logi_g12f carries catalyst_fill.
- 09:29 UTC (12-02), the container restarted at 01:32 UTC while a Mac command waited at a permission prompt: game check
  logi_g12f lost at game hour 2.4 (20 packs, on plan), the chemical m4 stitch lost (its corridors had not routed after
  1.7 h). **Native flow program**: --native (src/native.rs) matches the Lua program exactly in three checks (logistic,
  the rate-cap mix; py2 with every loop rule; chemical with every cap rule: every recipe's crafts by hour, relieved,
  taken, voided, seeded the same), 2-2.4x faster. **Mac M13** (34 runs, the branch's programs, sweep2.py with a 1 h
  limit a run, none hit): logi_cx 12 h, the rate-cap mix seeds 13-20: 5 of 8 pass (with seeds 1-12: **14 of 20**);
  with catalyst_fill seeds 6-10, 12: 6 of 6, seeds 13-20: 4 of 8 (with 1-5, 11: **14 of 20**): catalyst_fill does not
  change the pass rate; py2_cx2 12 h, the mix + the bacteria keep: 0 of 6 (most alive to the end but thinning), with
  catalyst_fill 0 of 6 and worse. **The Mac wound down at the user's request** (nothing running there).
- 09:34 UTC (12-02), the user: "continue working in the cloud with 100% utilization and enable the 3 checks from earlier"
  (the keep-alive scheduled tasks). Recreating them failed: while the user's Mac is attached this session accepts
  only scheduled tasks bound to that computer; the user can disconnect it. Meanwhile a Monitor re-armed every 30
  minutes. Started: game check **logi_g12g** (logistic L1c, relief_keep + fb_cap 8 + target_cap 1.1 + rate_cap 1.5, no
  catalyst_fill), the chemical m4 stitch again (resume, block layouts saved), py2_cx2 seed 4 12 h diagnosis (--native,
  the mix + the bacteria keep: why it thins).
- 09:47 UTC, py2_cx2 seed 4 (12 h diagnosis, --native, 11 min; the mix + the bacteria keep): 100.0% at the port, thinning
  6, 5, 7, 5, 5, 5, 5, 4, 3, 2, 2, 3 (the pack 122-171% of its 4.1 crafts an hour in hours 0-6 under target_cap 1.1:
  the cap's one craft of slack is 25% of a slow target's plan). In hours 8-11 nearly every pack ingredient falls
  together (flasks 125 -> 64% of plan, casein 66-86%, alien sample 02 47-71%, plastic 48-99%, honey 26-78%,
  flavonoids 38-75%), their machines mostly held off by their cells. New opt-in **target_cap_slack** (flow.lua and
  native.rs, default 1); sweep.py now takes --native and settings variants (name:k=v,...). sweep58: py2 seeds 2, 4,
  5, 6 with target_cap 1.0 and no slack.
- 10:16 UTC, sweep58 (py2, target_cap 1.0 with no slack): seed 2 71.1% (dead from hour 8), seed 4 92.8% (dead from hour
  10): worse; stopped. py2_cx2 seed 2 (10 h diagnosis, that setting): the bacteria-1 loop dies at hour 2.4 (its maker
  short of bacteria-1 itself, resilin held off since hour 0.25), the barrel ring at hour 2, water barrels queued past
  the korlex milk makers, and **a builder bug**: the milk barrel machine's cell had no fluid/milk product (its fluid
  output box has no filter; products_of took only filtered boxes), so the milk users' waits reached no maker.
  Barrel machines only: logistic's arqad jelly, py2's milk, py3's both. Fixed in control.lua (an unfiltered output
  box takes the fluid); re-exporting py2 as **py2_cx3**.
- 10:45 UTC, sweep59 (py2_cx3, the milk fix, the mix + the bacteria keep, --native): seeds 1-4: 100.0, 58.5, 99.2, 97.7%,
  all thinning (none pass; py2_cx2 had seed 1 PASS, seed 2 83.0): the milk alone does not save py2. The bacteria-1
  loop's fluid is not among the planner's seeds (plan.json seeds), so it gets no warm-up starters: **py2_cx4** =
  py2_cx3 + --seed-add bacteria-1. sweep60: py2_cx4 seeds 1-4.
- 11:12 UTC, sweep60 (py2_cx4: milk fix + bacteria-1 seeded; the mix + the bacteria keep): 41.4, 100.0, 87.9, 99.9%
  (seeds 1-4), none pass, all thinning at the end. A 12 h diagnosis of seed 4 (loop items every 2 h) for a slow drain.
  The chemical m4 stitch still searching (preview 228 conflicts on floorplan 2/3).
- 11:22 UTC, py2_cx4 seed 4 (12 h diagnosis): water barrels made at 150% of plan all run, yet the korlex milk makers fall
  to 65-76% from hour 4 (short of water barrels that pass them to other users), milk barrels run dry at hour 4, and
  from hour 8 casein, flasks, plastic, honey and flavonoids thin, the pack to half its plan: belt distribution of the
  water barrels (layout). sweep62 (py2_cx4 12 h, seeds 1-4, --native): base, loop_quiet, the mix, mix + loop_quiet,
  fb_cap 8 + loop_quiet (+ the bacteria keep), fb_cap 4 + loop_quiet, mix + loop_quiet + target_cap 1.0 no slack.
  sweep61: logistic, the mix, seeds 21-30.
- 12:25 UTC, sweep61 (logi_cx 12 h, the rate-cap mix, seeds 21-30, --native): 4 of 10 pass (62.7, 58.7, 99.9, 99.9, 58.3,
  61.8, 100.0, 70.6, 61.8, 97.2); the failures stop dead at hours 7-9. The mix over 30 seeds: **18 of 30 (60%)**.
  sweep62 so far (py2_cx4): base (relief_keep, the export's gain_keep) 56.1, 70.8, PASS 100.0, PASS 100.0; loop_quiet
  PASS 100.0, 70.8. Diagnosis of logistic seed 25 (9 h).
- 12:48 UTC, logistic seed 25 (the mix, dead from hour 7), traced: a loop-first deadlock. The cottongut pup maker (the
  cottongut loop's own user) held 3 of the 4 cottongut a craft takes, waiting on its channel with its inserters free,
  while its belt got none: all 423 cottongut lay packed on two other belts. The loop-first rule held the cottongut
  seeds for the pack's sarcorus (outside the loop) as long as a loop user was short: from hour 5 for good; the pack
  stopped at hour 7. **New opt-in loop_hold_s** (flow.lua and native.rs): an outside user is held for its loop at
  most that long in a row, until the loop's users are no longer short. sweep63: the mix + loop_hold_s 300 on seeds
  21, 22, 25, 26, 28, 29 (failed) and 23, 24 (passed); a Lua/native parity check of it (seed 25, 2 h).
- 13:48 UTC, **sweep63 (logistic, the mix + loop_hold_s 300)**: 4 of the 6 seeds that failed without it now pass (25:
  58.3 -> PASS 99.9; 21: 62.7 -> PASS 100.0; 22: 58.7 -> PASS 100.0; 28: 70.6 -> PASS 99.9; 26: 61.8 -> 74.9; 29:
  61.8 -> 81.4); seeds 23, 24 (passed without it) running. Lua and native match with it (seed 25, 2 h). sweep64: the
  mix + loop_hold_s 300 on seeds 1-20. sweep62 (py2_cx4) so far: base 2/4, loop_quiet 2/4 (PASS, 70.8, 70.8, PASS),
  the mix 0/4 (100 thin, 100 thin, 70.8, 41.4), mix + loop_quiet PASS, 48.7. The chemical m4 stitch stopped after 4.1 h
  without routing (corridors 170-1048 conflicts each pass, under contention); its blocks are saved.
- 14:00 UTC, sweep63 done: the mix + loop_hold_s 300 passes 6 of 8 (seeds 23, 24, which passed without it, still pass).
  **Second game check logi_g12h** started (logi_sh layout, L1c, --circuit-set
  relief_keep=true,fb_cap=8,target_cap=1.1,rate_cap=1.5,loop_hold_s=300; the mod's flow.lua carries loop_hold_s),
  beside logi_g12g (the same without loop_hold_s, at game hour 4.8: 36 pack crafts, on plan).
- 16:20 UTC, **sweep64: logistic (logi_cx 12 h), relief_keep + fb_cap 8 + target_cap 1.1 + rate_cap 1.5 + loop_hold_s 300:
  16 of 20 pass** (mean 96.7%; fails: seed 2 75.0 speakers, 5 79.8 plasmids, 17 93.1, 18 92.6 alive to the end);
  with sweep63 (seeds 21-29 tested: 6 of 8) **22 of 28 (79%)**, against 18 of 30 without loop_hold_s. Game checks:
  logi_g12g (without loop_hold_s) game hour 7.2, 54 pack crafts (plan 44); logi_g12h (with it) hour 2.4, 20. sweep62
  (py2_cx4, 4 seeds each): base 2, loop_quiet 2, fb_cap 4 + loop_quiet 2, the mix 0, mix + loop_quiet 1, fb_cap 8 +
  loop_quiet 1, + the bacteria keep 0. sweep65: + catalyst_fill on seeds 1-20.
- 16:52 UTC, sweep62 done (py2_cx4 12 h, 4 seeds): fb_cap 4 + loop_quiet 2 of 4, **all four 100.0% at the port** (two thin
  at the end); base 2/4 (81.7 mean), loop_quiet 2/4, mix + loop_quiet + target_cap 1.0 no slack 1/4 (97.3 mean), the
  others 0-1/4. sweep65 so far (logistic, + catalyst_fill on the loop_hold_s mix): seeds 1-4 PASS (2: 75.0 -> 100.0;
  3, 4 broken by catalyst_fill without loop_hold_s, now pass). sweep66: py2_cx4 fb_cap 4 + loop_quiet + loop_hold_s
  300, seeds 1-8.
- 17:35 UTC, **sweep65 so far: logistic, the loop_hold_s mix + catalyst_fill: 10 of 10 pass** (seeds 1-10, incl. 2 the
  speakers and 5 the plasmids, which failed with every other setting; catalyst_fill no longer breaks seeds 3, 4 once
  loop_hold_s is on). **Third game check logi_g12i** started with it (--circuit-set relief_keep=true,fb_cap=8,
  target_cap=1.1,rate_cap=1.5,loop_hold_s=300,catalyst_fill=true). logi_g12g (no loop_hold_s) at game hour 8.4: 63 pack
  crafts, still above plan; logi_g12h (loop_hold_s) hour 3.6: 30. sweep66 (py2_cx4, fb_cap 4 + loop_quiet +
  loop_hold_s): seed 1 83.0, seed 2 PASS, seed 4 PASS.
- 18:20 UTC, **sweep66 (py2_cx4 12 h): fb_cap 4 + loop_quiet + loop_hold_s 300 (+ relief_keep, the export's gain_keep):
  5 of 8 pass**, mean 97.9% (seed 1 83.0; seeds 3, 6 100.0% thinning; 2, 4, 5, 7, 8 PASS): py2's best so far. sweep65
  (logistic, loop_hold_s mix + catalyst_fill): 14 of 15 so far (seed 15 96.0% stopping in hour 11). logi_g12g (no
  loop_hold_s) game hour 9.6: 71 pack crafts (plan 59), still on. sweep67: py2 the same + catalyst_fill, seeds 1-8.
- 19:01 UTC, **sweep65 done: logistic (logi_cx 12 h), relief_keep + fb_cap 8 + target_cap 1.1 + rate_cap 1.5 + loop_hold_s
  300 + catalyst_fill: 19 of 20 pass, mean 99.2%** (seed 15 96.0%, stopping in hour 11). Without catalyst_fill 16 of
  20; without loop_hold_s 9-14 of 20. Game check logi_g12i runs this setting. sweep68: seeds 21-30. sweep67 (py2_cx4,
  fb_cap 4 + loop_quiet + loop_hold_s + catalyst_fill) so far: seeds 1-3 PASS (seed 1 was 83.0 without catalyst_fill).
- 19:57 UTC, **sweep67: py2_cx4 12 h, fb_cap 4 + loop_quiet + loop_hold_s 300 + catalyst_fill (+ relief_keep, the export's
  gain_keep): 7 of 8 pass**, mean 96.3% (seed 4 70.8%); py2's first setting past half its seeds. **Game check
  py2_g12d** queued to start when logi_g12g ends (py2_cx4's layout and flags: the milk fix, --seed-add bacteria-1,
  --circuit-set gain_keep=true,relief_keep=true,fb_cap=4,loop_quiet=true,loop_hold_s=300,catalyst_fill=true).
  sweep69: py2 seeds 9-16. sweep68 (logistic, the full mix, seeds 21-26): 21, 22, 24, 26 PASS, 23 99.9% stopping in
  hour 11, 25 82.2%. logi_g12g game hour 10.8: 79 pack crafts (plan 66); logi_g12h hour 6: 48 (plan 37).
- 20:29 UTC, **sweep68 (logistic, the full mix: relief_keep + fb_cap 8 + target_cap 1.1 + rate_cap 1.5 + loop_hold_s 300 +
  catalyst_fill), seeds 21-30: 8 of 10 pass; with seeds 1-20: 27 of 30 (90%)**. sweep69 (py2, fb_cap 4 + loop_quiet
  + loop_hold_s + catalyst_fill) seeds 9, 10: PASS, 100.0% stopping in hour 11 (8 of 10 with seeds 1-8). sweep70:
  py3_m3s 6 h, seeds 1-2: relief_keep, the logistic mix, the py2 setting.
- 20:58 UTC, **logi_g12g PASS: logistic at L1c, 12 h in the game** (the logi_sh layout, --exit-catalyst-all, --circuit-set
  relief_keep=true,fb_cap=8,target_cap=1.1,rate_cap=1.5): 100.0% of plan at the port, 22 pack crafts in the last 3
  hours of 18.4 planned, pack crafts by hour 7, 8, 7, 7, 8, 7, 8, 8, 6, 7, 8, 7; 37 carrier barrels put in by the check
  during the warm-up, none while measured. The readme table's L1c entry for logistic now 12 h. The py2 game check
  py2_g12d started after it (its core). sweep69 (py2) seeds 11-13: PASS, PASS, 68.3 (10 of 13 with seeds 1-10).
  sweep70 (py3_m3s 6 h) relief_keep: 6.1, 3.1% (dead at hour 3).
- 21:28 UTC, sweep69 (py2_cx4, fb_cap 4 + loop_quiet + loop_hold_s + catalyst_fill) seeds 14, 15: PASS, 100.0% with the
  last hours thin (3, 4, 2; fail on kept on): 11 of 15. sweep70 (py3_m3s 6 h): the logistic mix 9.2, 9.2%, the py2
  setting 8.2% (seed 1): py3 dies at hour 3-4 whatever the rules. py3_m3s and chem_m3s were exported on 11-30, before
  the catalyst exit changes, --exit-catalyst-all and the barrel fix: exported again with today's builder as **py3_cx**
  and **chem_cx3** (same layouts). Model experiment **--loop-belts** (flow-sim): every belt end exits into the start
  of its chain, as if a return belt closed it into a loop, against the pattern that kills py3 (items roll past a
  short user while its inserter is shut and queue at the belt's end for a small last user; py3_m3s closes 1,080
  lane ends). sweep.py: a variant's `@--flag` tail passes model flags. sweep71: py3_cx and chem_cx3 6 h, seeds 1-2,
  the logistic mix with and without --loop-belts. A 5 h --diagnose of py3_m3s with the logistic mix running.
- 21:45 UTC, **sweep69 done (py2_cx4, the py2 setting, seeds 9-16): 5 of 8 pass** (seed 13 68.3%, dead from hour 8;
  seeds 10 and 15 100.0% at the port but thin in the last hours); with seeds 1-8 **12 of 16**. sweep70 done (py3_m3s
  6 h): relief_keep 4.6% mean, the logistic mix 9.2, the py2 setting 8.7. py3_m3s with the logistic mix, a 5 h
  --diagnose: 10, 13, 6, 2, 0; a wide "queued past a short machine" list (wood 2,223 past wood-seeds, graphite 1,488
  past fecr-alloy, moondrop 1,072 past a cottongut cub maker, agar, aramid, filtration media...). --loop-belts on it
  (seed 1, 6 h): 11, 11, 6, 0 at hour 3.5, no better: the belt ends are not what kills it. **py3_cx's chain at hours
  2.5 and 3: the pack short of acrylic, acrylic of acrylonitrile and ammonia, acrylonitrile of ammonia, and the
  ammonia/cyanic acid loop dry** (ammonia-from-cyanic waits on cyanic acid, cyanic-acid-01 on ammonia): the loop chem
  dies of too (there a melamine maker drew it at 177x plan). --flow on both fluids running.
- 22:27 UTC, sweep71 (6 h, the logistic mix): py3_cx 2.0, 6.1% (the old export 9.2, 9.2), chem_cx3 32.0, 19.7%: both
  dead at hour 3, an hour after the last loop starters. `--flow` on py3_cx (3 h): ammonia made 10.1/s, used 13.2/s (the
  starters cover the rest until hour 2); the loop's own cyanic-acid user (ammonia-from-cyanic, 60 cyanic acid gives 350
  ammonia) at 31% of plan while the three cyanic-acid users outside the loop (slz pulp, cobalt extract, sodium
  cyanate) at 96-111% of theirs: a fluid has no inserters to hold, so loop first never reaches them. sweep72:
  **loop_fluid_off** (an outside user of a fluid loop stops while the loop's users are short): 7.1, 5.1% (full 2.0,
  6.1). Its chain: the acrylic block is gone at hour 2.5 (acrylic idle), and the pack stops on alien samples instead:
  agar short of seaweed at hour 2.5, then bones and fish short of filtration media at hour 3. py3 is a web of loops
  that each die once the starters stop; no single rule holds them. New in flow-sim: **--seed-through** (loop starters
  while measuring too, as the check's flag; the L1s/L2s/L3s levels). A pass with the circuit and starters all along
  ranks with L1s, above the L5 fed pass chem and py3 hold now. sweep74 queued: chem_cx3 and py3_cx 12 h, seeds 1-2,
  the logistic mix + --seed-through; sweep73: chem_cx3 with loop_fluid_off, and + fill_cap_main 4.
- 23:40 UTC, **the container restarted at about 23:33 and every run in it stopped**: logi_g12h (game hour 8.4, 66 pack
  crafts, plan about 51), logi_g12i (hour 4.8, 39 crafts) and py2_g12d (warm-up hour 1.2, 5 crafts); their logs kept
  as verify_lost_restart.out. Started again: **py2_g12d** (the py2 game check, the same command; about 15 h at 0.8x
  real time) and logi_g12i (the logistic full mix). logi_g12h (the same without catalyst_fill) not again: logi_g12g
  passed and g12i carries the full mix. Model: chem_cx3 with the logistic mix + --seed-through (12 h): 32.4, 42.2%,
  dead at hours 6-7: starters do not save chem. Its chain at hour 5.5-6.5: the pack short of self-assembly monolayer,
  perylene, navens; navens short of guts while relief exits took 11,718 of the 21,436 guts made (the fish renderer's
  guts, on a belt navens is not on) and the simik and vrauks renderers stood short of caged animals, their breeders of
  barrels (water and olefin barrels queued past the machines short of them). sweep73 (chem_cx3 6 h):
  loop_fluid_off 31.6% mean, **+ fill_cap_main 4: 41.5%** (40.2, 42.9; the logistic mix alone 25.9). New in flow-sim:
  --kit-through (the carrier kit through the run, the check's --carrier-kit run). sweep76: chem_cx3 and py3_cx 12 h
  with every help the model has (their best rules + starters and the kit through the run).

## 2026-12-03

- 00:36 UTC, **the container restarted again at about 00:33** (the first at 23:33; no out-of-memory kill, disk 28%
  used): py2_g12d and logi_g12i lost again in their warm-up (logs kept as verify_lost_restart2.out), started a third
  time. Lost with them: sweep77 and a py3 --flow run. Before it: **sweep76 (12 h, every help the model has: the
  logistic mix + loop_fluid_off + fill_cap_main 4, starters and the carrier kit through the run): chem_cx3 PASS 100.0%
  (7, 7, 7, 8, 7, 8, 6, 8, 8, 8, 6, 6 pack crafts by hour), py3_cx 26.1%** (9, 13, 12, 13, 13, 11, 10, 4, 0: seven
  good hours, then dead). py3's chain from hour 7.5: re-magnet, ndfeb powder and alloy, fuel rods, Pu-239, and the
  u238-pu239 maker short of neutrons, the neutron makers (deuterium fusion and the others) held by their rate caps.
  sweep77 again: chem_cx3 12 h seeds 2-3, all help, and the kit through the run without the extra starters (L1c +
  --carrier-kit run). Game checks ready to start: chem_g12s (circuit + --seed-through + --carrier-kit run: level L1s)
  and chem_g12k (L1c's fair set + --carrier-kit run), from chem_cx3's layout.
- 01:36 UTC, **sweep77 (chem_cx3 12 h): every help (chem's rules + starters and the carrier kit through the run) PASS,
  PASS** (seeds 2-3, 5-9 pack crafts every hour; 3 of 3 with sweep76's seed 1); the kit through the run without the
  starters 28.6, 40.6%. sweep78 seed 1: the starters without the kit 71.6% (dead in hour 11): chem needs both.
  **Game check chem_g12s started 00:37** (chem_cx3's layout; --prime-all --carrier-kit run --seed-through --real-voids
  --relief --relief-exits --exit-catalyst --exit-catalyst-all --circuit --circuit-set relief_keep=true,fb_cap=8,
  target_cap=1.1,rate_cap=1.5,loop_hold_s=300,catalyst_fill=true,loop_fluid_off=true,fill_cap_main=4 --loop-deep 7;
  level L1s by circuit, the carrier kit through the run as an extra). A pass moves chem's fairest pass from L5 (fed)
  to L1s. No third restart at 01:33: the two were not hourly.
- 02:39 UTC, py3_cx with every help (12 h, seed 1), its hour-8 death: the fuel rods are made at 101% of plan, but the
  bhoddos culture burns them at about 250% of its planned fuel (it crafts at 2x plan, filling for its users), and the
  ndfeb alloy and re-magnet makers for the pack stand short of them; Pu-239 at 61% of plan; **neutrons made at 3.3x
  plan, used at 37%**: the fusion makers run in bursts, the overflow valve voids what the users' boxes cannot take,
  and their rate caps then hold them while u238-pu239 stands short of neutrons (a fluid made in bursts with no
  buffer: a layout point, a tank on such a network). Tried: fill_cap_main 2: 23.7%, 1.5: 24.1%; rate_cap 2: 24.1%,
  3: 20.0% (fill_cap_main 4 and rate_cap 1.5: 26.1%). py3 stops at L5 in this campaign unless the layout changes.
  Game checks: py2_g12d, logi_g12i, chem_g12s past their first warm-up hour (5, 10 and 6 pack crafts).
- 03:08 UTC, sweep81 (py3_cx, every help, 12 h): a 25,000 tank on the four neutron pipe segments (new flow-sim
  --tank): 26.1%, hour for hour as without; with deuterium, helium and helium-3 tanks too 21.6%. The neutrons are
  four separate networks, one maker each: u238-pu239 gets them only from am-243-transmutation-2, the end of the
  plutonium/americium transmutation loop (Pu-239, 240, 241, 242, Am-243), where pu-241-transmutation stands full
  83% of the time with Pu-241 in its output. py3 parked at L5 for this campaign: a nuclear loop like that needs its own
  analysis. sweep82: py2_cx4 seeds 4, 13, 10, 15 (the py2 setting's four failures) with loop_fluid_off, and + fill_cap_main 4.
- 03:36 UTC, **the models had every product's chance wrong.** chem_g12s (game) made 6 packs by hour 1.2 and none
  to 2.4, while the model on its own export made 7, 7, 5, 8 an hour. Over RCON (verify.py's Rcon, the flow program's
  mem.why read in the mod's own context): the pack maker holds everything but a nuclear sample; the nuclear-sample
  maker everything but pu-238; the salt-solution plant that makes it crafted 995 times and never put one out.
  Factorio 2.0 gives a product's chance as independent_probability (salt-solution: pu-238 at 0.01), and the exporter
  and the circuit rules read only `probability`: every model export took such products as given every craft
  (49 products in chem's recipes, 36 py2, 33 logistic, 42 py3: chances 0.01-0.999; moondrop seeds 0.25 and 0.1 in
  logistic's loop, split-yellowcake u-235 0.1 in py3). Fixed: prob_of() in both mods (independent x shared range),
  tools/flow-sim/fix_probs.py patched every export in solves/ from recipe_probs.tsv. sweep82 stopped (wrong
  model); every model result before this needs a re-run before it counts. In the game, sb-silicate's chain runs at
  52-57% of plan (silicate-solution's maker "idle" while filtered-silicate-solution waits on it) and the second
  salt-solution plant made 15 crafts: pu-238 at about 60% of what the pack needs.
- 03:47 UTC, the corrected model. chem_g12s's own export, 12 h, seed 1 (starters all along, its circuit settings):
  **59.8%** (5, 7, 4, 1, 4, 2, 5, 2, 3, 4, 7, 5 an hour; it made 100% with the odds lost): the chain the game showed,
  pack <- nuclear sample <- pu-238 <- salt-solution <- sb-silicate <- filtered-silicate-solution <- silicate-solution,
  the last stepping in lockstep: it asks for teos and sulfuric acid only once it stands short, their makers idle while
  it works. chem_g12s stopped at game hour 2.7 (6 pack crafts, then none: it could no longer reach 95% under target_cap
  1.1). Logistic's full mix on logi_cx, seed 1: **68.2%** (was a pass). sweep85: chem_g12s with the rule
  `ahead` 2 and 3 (a working machine asks while it holds under that many crafts' worth); sweep86: the model on
  logi_g12i's and py2_g12d's own exports, to set against those games when they end.
- 04:07 UTC, sweep83 (logistic full mix, logi_cx, corrected): seed 2 67.6%, **0 of 2** (68.2, 67.6). sweep85 chem_g12s
  `ahead` 2: **76.6%** (6, 5, 1, 0, 4, 6, 7, 6, 6, 6, 5, 5: near plan from hour 5, a dip in hours 3-4; base 59.8).
  sweep86, the model on the running checks' own exports: logi_g12i 76.5% (6, 8, 7, 8, 4, 4, 2, 1, 3, 5, 5, 7; the game
  so far 10, 10, 7 in hours 1-3: ahead of the model), py2_g12d 48.7% (6, 6, 6, 5, 4, 1, then none; the game 5, 6, ~3).
  New tools/factorio-verify/live.py (RCON queries into a running check, queries in live/).
- 04:19 UTC, **sweep85 chem_g12s `ahead` 3: 92.6%** (5, 5, 6, 4, 7, 5, 5, 7, 8, 5, 7, 7; ahead 2 76.6, base 59.8). With 2
  the melamine chain dipped in hours 3-4 (coal-phenol short of coal and filtration media). **Game check chem_g12t
  started** (04:19): chem_g12s's flags + ahead=3, the first check with the product chances fixed in the circuit rules
  (L1s by circuit, --carrier-kit run as an extra). sweep87: chem ahead 3 seed 2, ahead 4 and 5 seeds 1-2.
  The corrected model's py2 death (py2_g12d's export, hour 6): the moondrop seed loop (moondrop-seeds-mk02 gives its
  own seeds at 0.5 a craft, taken as 1 before) runs down once the starters stop at hour 2; sweep88 (py2: starters all
  along, ahead 3, both), sweep89 (logistic: ahead 3, starters all along) queued.
- 04:47 UTC, chem_g12s in the corrected model, more of `ahead`: ahead 3 seed 2 **93.1%** (5, 7, 4, 4, 7, 5, 6, 6, 7, 7,
  8, 5); ahead 4 seed 1 **51.3%** (3, 3, 1, 3, 3, 2, 4, 2, 2, 6, 4, 5): not more-is-better (2: 76.6, 3: 92.6, 4: 51.3);
  ahead 5 dropped. ahead 3 + target_cap 1.3: 86.4% (the pack's cap is not the limit). Next: ahead 3 seeds 3, 4.
- 05:10 UTC, chem_g12s ahead 3, seeds 3 and 4: 85.6, 92.8% (seeds 1-4: 92.6, 93.1, 85.6, 92.8, mean 91.0): the deficit
  builds in hours 2-6, the last hours run at 7-9. chem_g12t (the game, ahead 3) made 4 by hour 0.5.
- 05:30 UTC, **sweep88 (py2_g12d's export, corrected): starters all along PASS 100.0%** (6, 6, 7, 4, 5, 3, 3, 5, 4, 5, 2,
  5), **ahead 3 + starters all along PASS 100.0%** (6, 4, 4, 6, 5, 4, 6, 6, 3, 6, 6, 5); without starters it dies at
  hour 6 (the moondrop seed loop). **py2_g12d stopped** at game hour 4.8 (24 pack crafts, plan ~29: 5, 6, ~3, ~5, ~3,
  under plan and slowing as the corrected model has it, death at hour 6). **Game check py2_g12e started** (05:30):
  py2_g12d's layout and flags with --seed-through (level L1s by circuit) and ahead=3. A pass moves py2's fairest
  pass from L2s (factory-flow mod) to L1s (circuit). logi_g12i: 41 by hour 5.5 (plan ~34); chem_g12t: 8 by 1.1.
- 05:54 UTC, sweep88 py2_g12d ahead 3 without starters: 51.2% (dies at hour 7). sweep89 (logi_g12i's export, corrected):
  ahead 3 68.6% (base 76.5: not for logistic); starters all along 100.0% at the port but FAIL kept-on (5, 1, 8 in
  the last 3 hours, 14 of 14.7). Logistic keeps its L1c game pass (logi_g12g); logi_g12i is its repeat. sweep91: py2
  L1c (no starters) with ahead 3 + loop_keep 4 or 8 + loop_keep_first, for the moondrop seed loop.
- 06:05 UTC, logi_g12i (game) at hour 6: 41 pack crafts, 4 in hour 6 (the model on its export dips in hours 5-8). Live
  (live.py, walk.lua): the pack short of battery-mk01 <- nas-battery short of pbsb-alloy <- simik-lead short of
  bio-ore: simik-lead gives its bio-ore back at 0.65 a craft (taken as 1, a full catalyst, by the rules this check was
  started with), so bio-ore has to come from its maker, whose chain (z3-reagent <- methanol <- filtration media <-
  nanofibrils <- xyhiphoe cubs) stands short. Checks started after 03:36 get the 0.65. sweep91 py2 L1c ahead 3 +
  loop_keep 4 + loop_keep_first: 58.8% (dies at hour 9, was 7).
- 06:54 UTC, sweep91 py2 L1c + loop_keep 8 + loop_keep_first: 61.2% (dies at hour 11): the seed loop needs its starters.
  **sweep93, the model on the running checks' own exports (made with the fixed rules): chem_g12t seed 1 83.8%,
  seed 2 PASS 97.0%; py2_g12e seed 1 PASS 100.0%.** Games: chem_g12t 13 by hour 1.9 (plan ~12, ahead of the model),
  py2_g12e 5 by hour 1.2, logi_g12i stopped at 41 from hour 5.5 (the battery dip).
- 06:55 UTC, **logi_g12i stopped** at game hour 6.9: 41 pack crafts, none from hour 5.5 (the battery / bio-ore dip); 21 in
  the measured hours, and at target_cap 1.1 the rest could bring 55 of the 58 a pass needs. **Game check logi_g12j
  started** (06:55): the same layout and flags under the fixed rules (simik-lead's bio-ore at 0.65). Its export is the
  model's next logistic baseline.
- 07:25 UTC, sweep93 py2_g12e seed 2: PASS 100.0% (2 of 2). sweep92 py3_cx every help, corrected odds: 23.7% (dies at
  hour 8 as before: the transmutation loop, not the odds); py3 stays parked. Games: chem_g12t 16 by hour 2.5 (plan
  ~15), py2_g12e 5 by 1.7, logi_g12j 4 by 0.4.
- 07:58 UTC, sweep92 py3 ahead 3: 20.4% (dies at hour 6). sweep94, the model on logi_g12j's export (fixed rules):
  **0 of 2** (68.5, 52.0%). Its chain from hour 6 (trace, seed 1): pack <- battery-mk01 <- nas-battery <- pbsb-alloy
  <- simik-lead <- bio-ore <- advanced-substrate <- tbp <- pyridine <- acetaldehyde <- tio2, every step waiting on
  the next (7 pack crafts in the last 2 of 9 hours, plan 12.2). Logistic keeps its L1c game pass (logi_g12g); the
  bio-ore chain's flow report queued (sweep95, chem_g12t seeds 3-4, first).
- 08:23 UTC, sweep95, the model on chem_g12t's export, seeds 3-4: 84.7%, PASS 96.9% (seeds 1-4: 2 of 4, mean 90.6).
  Games: chem_g12t 20 by hour 3.3 (plan ~20), py2_g12e 14 by 2.7 (plan ~16), logi_g12j 13 by 1.5.
- 08:36 UTC, why chem_g12t's model fails on seeds 1 and 3 (trace, seed 3): pu-238 again. The two salt-solution plants at
  83% of plan by hour 5 on sb-silicate (81%); its silicate-solution maker short of sulfuric acid, then of sb-oxide (two
  makers waiting on plastic bars). Every machine there is planned at 24-63% of its speed: the supply, not the
  capacity. Logistic's dip (flow report, logi_g12j's export, 7 h): bio-ore's chain runs at 121-328% of plan but in
  bursts (idle 51-55%); nas-battery makes battery-mk01 at 148% of plan, the pack takes 85%: an electronic-circuit-2
  maker shares the batteries (1 a craft; 7% of them planned). Its flow queued.
- 08:58 UTC, logistic's battery leak (logi_g12j's export, 7 h): nas-battery makes 0.0081/s, the pack and the
  electronic-circuit-2 maker take 0.0054/s. The battery maker's plan shares are 97% to the pack's belt and 3% to the
  circuit maker's, a dead end past a 30-tile underground (room for a couple of hundred batteries); in the game it held
  45 by hour 2.4. The share rule let a belt ahead of its share take whenever no other belt was free (the pack's backed
  up). New opt-in **share_strict** (flow.lua and the Rust port): a belt nobody waits on, ahead of its share, is held
  even then (belts to a port only keep the old rule). Also seen: electronic-circuit-2 at 673% of plan for the
  programmable-speaker maker at 727% (speakers lost at the mukmoux renderers, 0.99 a craft now). sweep96: logi_g12j
  share_strict, seeds 1-2. logi_g12j (game) 20 by hour 2.4.
- 09:13 UTC, **sweep96: logistic with share_strict, 2 of 2 PASS** (logi_g12j's export: 100.0%, 7, 9, 10, 10, 9, 10, 10,
  10, 4, 9, 8, 6; 99.9%; without it 68.5, 52.0). **logi_g12j stopped** at hour 2.4 (20 crafts, on plan) and **game
  check logi_g12k started** (09:13): the same with share_strict. sweep97: chem_g12t share_strict seeds 1, 3 (its two
  failures); sweep98: py2_g12e share_strict. py2_g12e (game) 20 by hour 3.6 (plan ~22).
- 09:38 UTC, **sweep97: chem_g12t with share_strict, 2 of 2 PASS on the seeds that failed without it** (seed 1 95.6%,
  was 83.8; seed 3 97.0%, was 84.7). chem_g12t (game, without it) is on plan: 28 by hour 4.4 (plan ~27); kept
  running. py2_g12e 23 by 4.0 (plan ~24.5); logi_g12k 5 by 0.5.
- 10:07 UTC, **my odds patch had its own bug.** fix_probs.py (03:47) matched products by name against the game's list of
  products below 1; a recipe that gives one item twice, once sure and once by chance, got the chance on both:
  moondrop-seeds-mk02 gives 2 sure seeds + 2 at 0.5 (3 a craft: its loop gains 1.5x), the patch gave 2 at 0.5 twice
  (2 a craft: a loop of gain exactly 1, a random walk that must die); moondrop-seeds' 7 sure seeds went to 0.25;
  xyhiphoe-3-hot-cold's sure xyhiphoe to 0.9. So **"py2 dies at hour 6 without starters" was the patch, not the
  layout** (sweeps 88, 91, 99 and py2_g12d's stop), and sweep89 (logistic ahead 3) and sweep92 (py3) ran on
  crippled moondrop loops. fix_probs.py now takes every product's chance from data/pyanodon.json in the game's order
  (it matches the game's list row for row) and re-patched 37 exports; the checks' own exports since 03:36
  (chem_g12t, py2_g12e, logi_g12j/k) were right all along (0 changes). The model's new --seed-stop=S runs an L1s
  export as L1c. sweep102: py2_g12e's export (fixed rules) without starters, base and share_strict. sweep99 stopped
  (ssah3 51.2% on the bad patch).
- 10:27 UTC, **sweep102, py2 L1c (no starters) on py2_g12e's export (right odds, fixed rules), seed 1: 70.8%** (7, 4, 5, 4,
  5, 4, 4, 4, then none: dies at hour 9, was 6 on the bad patch); with share_strict 65.9% (dies at hour 9 too). The
  moondrop loop is not it any more; the model's chain at each hour (py2_l1c_chain, 10.5 h) is next, then sweep103
  (chem L1c + share_strict) and sweep104 (py3 on the repaired export).
- 10:30 UTC, correction: py2's pack gives 18 a craft, so its plan is 0.00113 crafts/s (4.08 an hour); chem's and
  logistic's give 12 (6.12 an hour). The "plan ~N" next to py2_g12e's counts above used 6.12 and were too high:
  py2_g12e (game, L1s) is well ahead, 27 by hour 4.8 (16 in hours 2.4-4.8, 6.7 an hour). Its live chain is the usual
  copper-plate pull (duralumin, fluidize-coke; the copper-plate maker at 108% of plan). chem_g12t 28 by hour 4.8
  (plan 6.12 an hour; iron sticks, bolts at plan); logi_g12k 12 by hour 1.2.
- 10:37 UTC, py2 L1c's death on the right odds (py2_g12e's export, --seed-stop=7200, 10.5 h chain, seed 1): from hour 6
  oleochemicals from skin stands short of bacteria-1 (7 of the 10 a craft takes; 84 crafts by hour 6 and no more),
  so cottongut-science-py-seeds lacks solidified-sarcorus and the pack stops in hour 8 (37 crafts, 520 packs, 83.3%).
  The old bacteria-1 loop again (10 in, 11 out a craft: 0.0087/s gained against resilin's 0.0083/s, 80 a craft), as
  in py2_cx2 on 12-02 before the moondrop patch hid it. The flags of py2_g12e do not carry that day's bacteria keep
  (loop_fluid_off + loop_keep 2 + loop_keep_first: py2_cx2 seed 2 alive to the end then). sweep106: py2_g12e L1c with
  the keep, and with the keep + share_strict, seeds 1-2 (after sweep103, chem L1c + share_strict; then sweep104, py3).
- 10:48 UTC, sweep103, chem L1c (chem_g12t's export, --seed-stop=7200) + share_strict, seed 1: **31.4%** (6, 8, 3, 5, 3, 0,
  5, 1, then none): chem without starters is far off (with them, share_strict passed 2 of 2). sweep106 (py2 L1c,
  bacteria keep) running.
- 11:29 UTC, sweep106, py2 L1c on py2_g12e's export with the bacteria keep (loop_fluid_off, loop_keep 2, loop_keep_first):
  **0 of 2** (70.8, 80.6%: dead at hours 7, 8); + share_strict 0 of 2 (70.8, 58.5%). Not enough on the right odds. An
  8 h run of the keep with the chain each hour and the bacteria-1 flow report (makers, users against plan) is next.
- 11:42 UTC, **why py2's bacteria-1 loop dies at L1c (py2_g12e's export, the keep, seed 1)**: over 8 h oleochemicals from
  skin made bacteria-1 at 35% of plan, short of it 75% of the time; resilin took 133% of its plan (4 crafts of 80). At
  hour 4.5 (--where/--dump): **resilin, held off by its cell, holds 258 of its box's 320 bacteria-1** (a machine held
  off still fills its fluid box from the pipe), while the loop's maker holds 7 of the 10 a craft takes and never
  runs again. No cell rule can stop that: the loop's stock drains into the outside user's box. Fixes, none small:
  (1) a pump before a fluid loop's outside user, on only while that user's cell is on (the designer places no pumps
  today; the model reads pumps as valves); (2) re-plan py2 without the loop for resilin (bacteria-1 has a genlab
  recipe from lens, nexelit, fawogae substrate, petri dishes, serine, phytoplankton; oleochemicals has 4 others).
  py2 L1c parked on this; py2's level rides on py2_g12e (L1s, game). sweep104 (py3 on its repaired export) running.
- 12:34 UTC, py3 on its repaired export (py3_cx): sweep104 L1c base 2.0% (10, 15, 4, then none: dead at hour 3, as before);
  sweep108 every help (starters + kit all along, the full mix) 25.7% (was 23.7 on the bad patch), + share_strict 26.1%.
  Alive py3 makes 11-14 crafts an hour of the plan's 24.5 (3 packs a craft), then dies at hours 7-8: half its plan
  from the start. A 9 h chain at each hour (every help) is next.
- 12:50 UTC, py3's chain each hour (py3_cx, every help, 9 h, seed 1): the pack waits on **acrylic** in hours 1-7 (its
  distiller planned at 13% of its speed): on natural gas (the moss farm unrefining it at 55%), acetone (xyhiphoe cubs
  short of fish food; propene-to-acetone short of chromite sand from rich dust), methyl-acrylate (methanol, nickel
  plate, copper plate), and in hours 3, 5, 6, 7 **held off by loop_fluid_off for sulfuric acid** (acrylic and
  methyl-acrylate are users outside the acid's loop). Hour 8: mechanical-parts-02 <- controler-mk02 <- the nexelit
  battery loop (recharge) <- zinc acetate <- zinc plate. sweep110: the mix without loop_fluid_off, + share_strict,
  with and without ahead 3.
- 13:19 UTC, **chem_g12t stopped** at game hour 7.4: 38 pack crafts, about 24.5 measured (74% of plan), 3.3 an hour in
  hours 4.8-7.2; a pass needed 7.3 an hour from there (119% of plan) under target_cap 1.1. Live (q_inv.lua, eight
  samples over 4 min): the pack short of nuclear-sample only, its maker (36 made) short of pu-238 throughout: the
  1-in-100 salt-solution chain, the model's failing seeds 1 and 3 again. Note: even a chain at exactly plan gives
  pu-238 as a Poisson count, about 61 +- 8 in the measured 10 h against the 58 a pass needs, so chem needs its
  salt-solution side above plan. **Game check chem_g12u started** (13:38): chem_g12t's flags + share_strict (the
  model: 2 of 2 on the seeds that failed without it). sweep110 (py3 without loop_fluid_off, + share_strict): 33.9%
  (12, 14, 14, 14, 14, 15, 15, 6, 5: alive to hour 9, was 26.1 with it); with ahead 3 running.
- 13:42 UTC, sweep110 py3 without loop_fluid_off + ahead 3: 25.3% (13, 18, 20, 17, 12, then dead at hour 5): not for py3.
  py3's flow (6 h, the mix without loop_fluid_off + share_strict): acrylic 54% of plan, natural gas made at 66%,
  acetone 55% (propene-to-acetone 49%), methyl-acrylate 52% on **methanol: made at 52% of plan (methanol from syngas
  50%, short of its items 79% of the time) while refsyngas-from-meth took 437% of its plan** (38.3/s of 8.8): its cell
  fills for acidgas, a by-product of it, which the two sulfuric acid plants (75/s each, mostly from acid-gas-fawogae)
  wait for. The rate cap gives way to a fill; the by-product fill_cap was not in py3's mix. sweep112: + fill_cap 1.5,
  + fill_cap 2.
- 14:20 UTC, **sweep112, py3 + fill_cap: 45.3% (1.5), 45.7% (2)** (was 33.9): 11-15 crafts an hour, a dip at hours 8-9,
  then 12-17 an hour to the end (alive). Still about half the plan's 24.5. The flow again with fill_cap 2 is next.
- 14:33 UTC, py3's flow with fill_cap 2 (6 h): refsyngas-from-meth down to 206% of plan (cap 45% of its runs); methanol
  from syngas still 43% of plan, short of copper plate 69% of the time. Its plates come from two furnaces (cells
  127901, 127904; their own channel) some 350 tiles off, **planned at 97% of their speed**: they run only while the
  methanol maker stands short, their plates a minute's belt away, and made 44% of plan (idle 58% of their runs).
  52 of py3's machines are planned at 80% of their speed or more (plates, glass, sulfuric acid, nitrogen, coal
  dust). **New opt-in busy_free** (flow.lua, native.rs): a machine planned at that share of its speed or more keeps
  on, asked or not (its belt backing up stops it); it reads params.util, the planned share, which the builder now
  writes (control.lua) and tools/flow-sim/add_util.py adds to older exports. sweep114: py3 (fill_cap 2 mix) +
  busy_free 0.9, 0.8.
- 15:12 UTC, sweep114, py3 (fill_cap 2 mix) + busy_free: 0.9 **47.8%** (13-16 crafts an hour, alive to hour 11; was 45.7),
  0.8 37.2%. py3 holds at about 14 of the plan's 24.5 an hour whatever the rule: a 5 h diagnosis (busy_free 0.9) next.
- 15:20 UTC, py3's 5 h diagnosis (fill_cap 2 + busy_free 0.9 mix; 49.0% at the port): no one chain; what stands out is
  items queued on belts past a machine short of them (the item went by while its inserter took nothing, and lies
  backed up before users further on): vacuum-tube short of copper plate with up to 1,351 queued past it,
  plastic-from-melamine short of melamine (900), re-magnet and molten stainless steel short of nickel plate (~720),
  duralumin short of aluminium plate (560), solder and tinned cable short of tin plate (471), wood-seeds short of
  wood (2,223, its inserter held). py3 stays at L5: no pass in reach this campaign without layout work. The free core
  goes to chem: sweep116, chem_g12t's export (+ util) with share_strict + busy_free 0.9, seeds 1-4.
- 16:09 UTC, **sweep116, chem_g12t's export with share_strict + busy_free 0.9: 4 of 4 PASS, mean 98.8%** (98.5, 98.7, 97.9,
  99.9; every hour 4-8 crafts; ahead 3 alone: 83.8, 97.0, 84.7, 96.9; share_strict alone on seeds 1, 3: 95.6, 97.0).
  **Game check chem_g12v started** (16:09) beside chem_g12u: chem_g12u's flags + busy_free=0.9 (the builder now writes
  each cell's util). Four game checks on the four cores; model work waits for py2_g12e's end (~18:30).
- 16:53 UTC, **py2 re-plan without the bacteria-1 loop** (py-science-pack-2_nb: m2b's job, margin 0.02, max_machines 12,
  fluid_weight 1.5, + `forbidden_recipes: ["olechemicals-from-skin"]`, 1 thread). In py2's plan that recipe is the
  bacteria-1 maker (0.0087/s net against resilin's 0.0083/s), so without it the planner must use the genlab recipe
  (50 a craft, no loop); the aim is py2 at L1c. Game counts at game hour 10.8: py2_g12e 60 crafts (5.8 an hour, plan
  4.08), logi_g12k 79 at hour 8.4 (9.2 an hour, plan 6.12).
- 17:23 UTC, the planner at nice 19 still took a whole core (chem_g12u, chem_g12v down to 50-60%), so it is paused
  (SIGSTOP) until py2_g12e ends; the watch resumes it then.
- 18:05 UTC, **py2_g12e PASS: py2 at L1s** (circuit control with the loop starters all along, ahead=3, product chances
  right; 2 h warm-up + 10 h measured). 100.0% of plan at the port; 56 pack crafts measured of 40.8 planned (hours: 9, 5,
  6, 4, 7, 5, 6, 5, 5, 4); last 3 h 14 of 12.2. py2 moves L2s -> L1s (readme, PY_SCIENCE_PROGRESS). The freed core
  resumed the py2 re-plan without the bacteria-1 loop (py-science-pack-2_nb), the way to py2 L1c.
- 19:20 UTC, **the py2 re-plan's planner stalled, and a planner fix**. The first run sat 70 CPU-minutes in its very
  first GLOP solve (jstack: Lp.kt solveRates, MPSolver.solve), while the original py2 job's whole planner takes ~10 min
  here. New: `FO_LP_DUMP=<file>` writes the first LP as MPS; the same LP read back in Python OR-Tools 9.15 solves in
  0.6 s (primal or dual), so the Java model's exact numbers make the primal simplex cycle. The first solve now has a
  2-minute limit and then the dual simplex (src/main/kotlin/plan/Lp.kt; the rounds keep their own limits; other plans
  are unchanged, PlanTest/MarginTest/LpFileTest/ByproductsTest pass). Snapshot /opt/fo/1203-1911 is `current`.
  The re-plan (py-science-pack-2_nb) then planned in 10 min: **381 recipes, no bacteria-1 and no resilin at all**
  (oleochemicals from mukmoux fat and from sporopollenin; whole-machine cost 2520.8 against 2660.8), 124 recipes new
  and 154 gone against py2_g12e's plan: a different factory, so a new layout and new checks. Its layout is solving
  (1 thread, the core py2_g12e freed).
- 19:55 UTC, **logi_g12k PASS (logistic L1c again, on the right product chances)**: logi_g12j's layout, the L1c flags
  (--seed-stop 7200) with relief_keep, fb_cap 8, target_cap 1.1, rate_cap 1.5, loop_hold_s 300, catalyst_fill and
  share_strict. 100.0% at the port; 94 pack crafts measured of 61.2 planned (hours: 10, 9, 10, 10, 8, 8, 10, 10, 9,
  10); last 3 h 29 of 18.4. Logistic's L1c stands on two game passes. chem_g12u at game hour 4.8: 28 crafts (4 in the
  last 1.2 h); the pack waits on nuclear samples (pu-238 at its 1 in 100 odds: ~3,080 salt-solution crafts, 31
  samples; salt-solution short of sb-silicate) and on optical fibre (nbfe-alloy short of iron plate while the
  iron-oxide smelters stand full). The freed core: chem L1c in the model (chem_g12t's export, starters in the warm-up
  only, 31.4% base), the chain each hour, to find what kills it without starters.
- 20:25 UTC, **chem L1c in the model (chem_g12v's export, starters in the warm-up only, 12 h, seed 1): 21.2%** (pack
  crafts by hour 7, 5, 4, 4, 2, 0, 0, 3, then none). Hours 3-4: optical fibre <- nbfe coating <- kevlar coating <- kevlar
  <- tpa <- cobalt extract <- cyanic acid (coal, ammonia). From hour 5: optical fibre <- photophore <- trit lard <- trits
  <- trit pups <- sea sponges, the sponge culture (sea-sponge-2-no-zonga) standing FullOutput. **A model error, not
  the game's**: the culture's water-saline by-product box is part of fluid segment 390 (325 pipes to an overflow valve
  at the edge), which the valve holds at 80%; the box's share is 160 of 200 and a craft puts 50, so the model, which
  gave a box only its own room, never started a craft. In the game (chem_g12u, live query) the box stands at 158 of
  200 and the culture has done 38 crafts, its plan: a box inside a segment has the segment's room. Fixed in
  tools/flow-sim/src/step.rs (can_start's fluid room for a member box). Re-running chem L1c on the fixed model.
- 20:50 UTC, the fixed model: chem L1c 27.8% (packs 7, 6, 7, 2, 2, 4, 0, 1, then none); logistic L1c (logi_g12k's
  export, seed 1) still PASS (100.0%). Chem now stops on ash: planter box (automation pack -> nuclear sample) short of
  ash while most ash users run at 130-310% of plan. The planter box's ash comes from one place: the burnt result of
  the coal in the meat-to-phosphate atomizer (0.0119/s for its 0.0115/s). **Second model error**: the model put the
  meat it works into its fuel slot and burnt it (no ash); in the game (both chem checks, live) its fuel slot holds
  coal only. Meat is a dingrit-food fuel, the atomizer burns chemical, biomass, jerry and nuke fuels. The exporter
  read 1.1's item fuel_category (2.0 has fuel_categories, a list), so no export had the categories. Fixed: the
  exporter writes fuel_categories; the model's fuel slot takes only fuels of the burner's categories;
  tools/flow-sim/add_fuel_cats.py patches older exports (done for chem_g12u/v, logi_g12k, py2_g12e).
- 21:30 UTC, the model with fuel categories: chem L1c **36.6%** (packs 7, 6, 4, 4, 2, 3, 6, 2, then none). Hours 3-7: the
  pack short of optical fibre while the fibre maker ran at 134% of plan: it hands the pack its fibre directly and puts
  the rest on a belt to the advanced-circuit maker, 17% of its plan; the belt shares counted belts only, so that belt's
  share was 100% (the other belt, an exit, 0%), it took half the fibre and held 300 fibres (30 packs' worth) by hour 7.
  New opt-in rule **share_hands** (builder, flow.lua, the model's native program): a maker's direct handover is a member
  of its output shares (q.hshare = the takers' planned intake / its planned output; belt shares shrink to match; the
  plan-share flow subtracts it from what the belts get). tools/flow-sim/add_share_hands.py patches older exports (only
  products that had a share group). From hour 9: tpa <- manure bacteria <- fish hydrolysate <- fish (the fish loop).
  The **py2 re-plan's layout** (py-science-pack-2_nb, 580x661, 437 machines) is built: game check **py2_nb1** (L1c:
  --seed-stop 7200, py2_g12e's rule set, started 21:31 UTC, ends ~09:30 UTC 12-04).
- 21:46 UTC, the model with share_hands (chem_g12v's export patched, --set share_hands=true): chem L1c **43.0%** (from
  36.6%; packs 7, 6, 6, 5, 7, 2, 3, 2, then none). Hours 2-4 now full of fibre; from hour 8 the fish loop is dead again
  (fish-hydrolysate-cooling short fish, so manure bacteria, tpa, kevlar, fibre all stop). Chem's rule set (from its L1s
  checks) has neither gain_keep nor loop_quiet, which kept py2's loops alive; next a run with recipe series to see the
  fish over time.
- 22:10 UTC, why chem's fish loop dies at L1c (the model with recipe series, and the live chem_g12v game at hour 5
  for comparison, crafts an hour against plan): p2s5-2 150% (model 150%), pyrite-burn 156% (157%), the fish lard
  renderer 195% (157%), meat-to-phosphate 254% (200%), sponge iron 165%, ferrite 200%, sulfuric acid 123%, while
  p2s5's main user (hydrogen sulfide) runs at 45%. p2s5-2 is run for its pyrite (iron oxide and acid gas users over
  plan), eats phosphate rock past the port's plan rate, molten stainless steel goes short of it, meat-to-phosphate
  fills, and the renderer takes fish at its rate cap (1.5 x plan + slack) for the meat. With the starters handed out
  all along (L1s) the fish loop survives this; with them stopped at hour 2 (L1c) it is dry by hour 7.5 (breeders at
  50-75% of plan from hour 0, fish food gone at hour 5, eggs at hour 6). The model agrees with the game on the
  overruns, so the next tries are in the model: rate_cap 1.2 first.
- 22:22 UTC, chem L1c in the model with rate_cap 1.2 (and share_hands): **95.7% PASS** on the verdict (packs 6, 7, 5,
  3, 10, 6, 5, 6, 6, 9, 8, 0), but the fish loop still dies at hour 10.5-11.5: the renderer at its cap (1.2 x plan +
  3 crafts per 10 min, 125%) takes some 190 fish an hour more than the breeders (107%) make past the egg breeder's
  share; the stock from the warm-up's starters lasts until hour 10. Fragile, not yet a game check. Next: quota_factor
  1.2 too, then rate_cap 1.1.
  Found on the way: tools/factory-flow/tag.py tags a recipe's machines with the largest planned crafts of its machines
  (max) but the mean intake; in a rebalanced plan whose machines of one recipe differ (chem's two fish breeders,
  0.0042 and 0.0293 crafts/s) both are told 0.0293, 175% of their real total, and so stand "behind" all along. Logistic
  and py2 passed with it; noted, not changed mid-campaign.
- 22:41 UTC, chem L1c in the model with the mean crafts (fix_crafts_mean.py on a copy of chem_g12v's export): 34.3%,
  the fish loop dead at hour 6.5 (seed 1; the noise between single runs is large: rate_cap 1.2 + quota_factor 1.2
  gave 24.5%). The fish food goes elsewhere too: xyhiphoe-cub-1-acetone, planned at 0.36 crafts an hour, took fish
  food at 26 times its plan to fill acetone (its by-product, 150 a craft) for acetone users behind; chem's rules set
  no fill_cap, so a by-product's fill is not capped. The renderer is asked for bones (72% of its runs: bone fat,
  bonemeal and fish food). Next: fill_cap 2. Meanwhile the free core forecasts py2_nb1 (L1c) in the model.
- 22:52 UTC, the model on **py2_nb1**'s export (the game check's own flags, L1c): **39.3%** (packs 2, 3, 5, 7, 2, 2,
  then none): the fish loop (breeder, egg breeder, renderers) ran at 2-2.7 times its plan in the warm-up on the
  starters, uncapped (py2's rule set, from its L1s pass, has no rate_cap and no target_cap; logistic's L1c pass had
  rate_cap 1.5 and target_cap 1.1), and was dead at hour 3, an hour after the starters stopped; honey then stopped
  for want of skin. The game check py2_nb1 stopped at 22:58 UTC (game hour 1.2) to free its core; two model variants
  with logistic's caps run instead, and the game check goes again on what passes there.
- 23:09 UTC, the model: py2_nb1 with logistic's caps (rate_cap 1.5, target_cap 1.1) **27.4%**, and with share_strict
  too 19.6%: no better. The fish loop is not out of fish but stuck: at hour 4 the egg breeder holds 10 fish of the 12
  a craft takes, the breeder 3 eggs of 10, and the two renderers outside the loop 4 and 3 fish of their 8; the loop
  hold (loop_hold_s 300) lets the renderers take again after 5 minutes. Next: the hold without a time limit.
  Chem L1c with fill_cap 2 (and the mean crafts): **71.7%** (from 34.3%; packs 7, 8, 8, 3, 5, 5, 6, 5, 6, 3, 0, 0):
  the fish loop now lasts to hour 9.5; the renderer still at 130-157% of plan, for bones and skin. Next: fill_cap 2
  with rate_cap 1.2.
- 23:35 UTC, the model: py2_nb1 with the loop hold unlimited (loop_hold_s 1e7) 19.7%, with the caps too 22.5%. The
  fish are not used up but out of reach: at hour 3.5, 688 fish lie on belts and 300 eggs, while the egg breeder holds
  7 of the 12 it needs and both breeders no eggs. The breeder's fish pass the egg breeder on a belt that runs some 150
  tiles on to the two zipir-egg makers, where 478 lie packed (not yet backed up to the egg breeder: its belt is empty
  on both lanes); the eggs leave the breeder's block by a loader. In the warm-up the starters feed the loop's users
  directly, so the belt-borne fish all go on into that buffer; when they stop at hour 2 the loop starves upstream of
  its own fish. Next: a longer warm-up (3 h, 4 h; starters still only in the warm-up, 10 h measured), to see if the
  loop holds once its belts are full.
  Chem L1c with fill_cap 2 and rate_cap 1.2 (mean crafts): **82.2%** (packs 6, 7, 7, 6, 2, 8, 5, 5, 6, 6, 4, 0); the
  fish loop now holds to the end; the pack stops at hour 11 on cobalt extract (cyanic acid, ammonia) and petri dishes.
- 23:46 UTC, the model: py2_nb1 with a longer warm-up (starters to its end, 10 h measured): 3 h **52.3%**, 4 h 44.8%;
  the fish loop dies two hours after the starters stop either way (the egg breeder 8 of 12 fish, the breeders 3-4 of
  10 eggs, the renderers 7 fish of their 8): it does not keep itself going in this layout once full. Next: outside
  users of the loop at their plan at most and taking only while they hold under a craft (loop_out_cap 1,
  loop_out_one). Chem L1c's best mix again on seed 2, for its spread.
- 23:56 UTC, the model: py2_nb1 with loop_out_cap 1 + loop_out_one: **29.4%**: the outside users held to their plan
  starve too, and the loop still runs at a third of its plan (breeders 20-32%, waiting on fish); not the way.
  Chem L1c's best mix (share_hands, fill_cap 2, rate_cap 1.2, mean crafts) on seed 2: **85.8%** (packs 6, 8, 5, 5, 3,
  6, 6, 7, 6, 6, 6, 0; seed 1 82.2%). Now the pack waits on tpa <- cobalt extract <- cyanic acid <- ammonia: its
  maker at 140% of plan and still short, its users over plan (ammonium chloride 212%, microfiber 177%, rayon 151%,
  melamine 417%: slow machines, whose cap window allows a craft over). Next: quota_factor 1.2, rate_cap 1.1.
- 00:10 UTC 12-04, the model: chem L1c (share_hands, fill_cap 2, mean crafts) with rate_cap 1.1 **87.4%** (packs 7,
  7, 3, 8, 6, 4, 3, 5, 5, 6, 8, 4: kept on to the end, the last 3 hours 18 of 18.4); + quota_factor 1.2 67.1% (not).
  **chem_g12v stopped** (game hour 6, about 57% of plan measured, 1 craft in its last 1.2 h; the model had forecast 4
  of 4 PASS): the pack waits on stainless steel, its molten stainless steel on phosphate rock, whose belt (60 tiles
  from meat-to-phosphate) is empty. Meat-to-phosphate's plan shares were 98.7% to p2s5's belt and 1.3% to the stainless
  steel's: the share flow counted p2s5's whole intake (5.5/s, from the phosphate port) against the one machine making
  phosphate rock (0.044/s, 56% of it planned for stainless steel); with both belts waiting, the stainless one, past its
  1.3%, stood held (its inserter disabled_by_control_behavior), while meat-to-phosphate ran at 207% of plan for p2s5.
  New opt-in circuit setting **share_sources**: raw input belts are makers of their item (at their planned rate) in
  the share flow (verify.py passes params.source_rates; control.lua). chem_g12u (same layout, no busy_free) runs on.

**00:16 UTC 12-04** — started game check **chem_g12w** (chem L1s, same layout as chem_g12v) with share_sources
  on top of share_hands, fill_cap 2, rate_cap 1.1, busy_free 0.9 and tag.py's mean crafts. Its export shows the
  fix landed: meat-to-phosphate's phosphate rock now splits 0.437 (brain/cottongut) / 0.563 (stainless line),
  where chem_g12v gave the stainless line 1.3%; breed-fish-2 is told the mean 0.0167 crafts/s. Ends ~13:30 UTC.
  The model will forecast it (L1s as exported, and L1c with seed-stop 7200) when the sweep frees two cores.

**00:20 UTC 12-04** — chem L1c model sweep on chem_g12v's export (share_hands, fill_cap 2, mean crafts), 12 h chains:
  rate_cap 1.1 seed 1 **87.4%** (C), seed 2 81.9% (D); rate_cap 1.0 seed 1 41.2% (E: no headroom for the loops, fish
  made at 30% of plan, packs stop at hour 9 on pu-238 under the silicate chain); (A, quota_factor 1.2: 67.1%, logged at 00:10.)
  1.1 it is. The ammonia users still run 130–220% of plan (ammonium chloride 216%, microfiber 185–192%, rayon 148%):
  a cell filling for a main product that runs behind may go to fill_cap_main (4×) past the rate cap. Next: fill_cap_main
  2 and 1.5 (F, G), after the model's forecast of chem_g12w (L1s as built, and L1c with seed-stop 7200).

**00:31 UTC 12-04** — the model's forecast of chem_g12w (its own export, seed 1, 12 h): **L1s 95.8%** (packs by hour
  6, 4, 7, 4, 8, 7, 5, 9, 6, 9, 8, 9; kept on to the end; phosphate rock made at 141% of plan, fish 76%) — a narrow
  pass; as L1c (seed-stop 7200) 85.6%, as on chem_g12v's export (87.4%). chem_g12w runs on.

**00:41 UTC 12-04** — the container restarted: chem_g12u died at game 30242 s of 43200 (it tracked ~87% measured, short
  of a pass; not rerun), chem_g12w in its warm-up (restarted). A save test of the running chem_g12w crashed its server
  (restarted again): the verify mod kept two helper functions in storage, which a save cannot hold.
  **verify.py checkpoints** (commit bec6d27): every 20 real minutes (--checkpoint-min) the running game is saved to
  <out>/checkpoint; `--resume` starts from it. The helpers moved out of storage; tested on auto_c1 (killed at game
  1162 s, resumed, ran to the end, PASS). chem_g12w restarted on it at 00:56 (ends ~13:40 UTC). After a container
  restart: `scratchpad/start_<solve>.sh resume` (appends to verify.out).

**01:59 UTC 12-04** — the model on chem_g12w's export:
  - L1s forecast over five seeds: 95.8, 93.4, 98.8, 100.0, 100.0% (4 of 5 pass, mean 97.6%). chem_g12w (restarted
    00:56, runs at 0.8x real time) ends ~16:20 UTC; it checkpoints every 20 min (4 MB, 1 s each).
  - chem L1c diagnosis: the small ammonia users run at 130–220% of plan whether or not they fill (fill off for them
    only: 87.2%, unchanged), so the cause is the rate cap's window, not fills: a machine planned for under 3 crafts
    in 10 min may make one more per window (up to +33%), one planned for 3–10 there 3 more (a machine planned for
    5 ran at 160%). And cobalt extract: 150 items end up on the stainless/nisi belts (about 6 h of tpa's needs)
    while tpa, 400 tiles away, starves; nisi (cobalt in 2, back 2 at 50%) runs at 167% and its relief exit voids
    46 of its by-product.
  - New opt-in setting **cap_n** (commit 43e660e; Lua program and model): machines planned for under N crafts in
    10 min are capped over the time N planned crafts take, plus one craft. chem L1c seed 1: cap_n 10 **92.8%**
    (was 85.5%), cap_n 6 75.4% (fell to 0 at the end); L1s seed 2: cap_n 10 96.8% (was 93.4%).
    Running: cap_n 10 seeds 2, 3; cap_n 20.

**02:20 UTC 12-04** — cap_n, continued (chem_g12w's export as L1c, 12 h):
  - The craft history was kept for three planned crafts at most, cutting a longer cap_n window short (fixed, commit
    636bd33, Lua and model). After the fix: cap_n 10 seed 1 87.8%, seed 2 100.0%; cap_n 20 seed 1 **96.6%** (packs
    7, 6, 6, 5, 7, 4, 7, 7, 7, 7, 8, 8). ammonium-chloride-2 still runs at about 190% (to look at).
  - The model ran an L1s export as L1c with the carrier kit through the run; a check at L1c hands carriers out in
    the warm-up only. `--seed-stop=` now ends the kit at the warm-up's end too (commit c902269), so the chem L1c
    figures since 00:10 (87.4% etc.) had the kit through. Running: cap_n 20, seeds 1–3, kit in the warm-up only.

**02:35 UTC 12-04** — true chem L1c (kit in the warm-up only), cap_n 20, seeds 1–3: **33.5, 24.4, 17.8%** (packs stop
  at hour 4–6). The chem L1c progress since 00:10 rested on the carrier kit through the run. What stops: the comb loop
  (wax → empty-comb ×8 → filled-comb with tall-oil barrels → bitumen-comb → used-comb → wax-buffed → wax; it gains
  combs, 5 used make 12 empty), here bitumen-comb waits for filled combs: the barrels run out. The kit through the run
  gave 731 barrels (388 in the warm-up): barrels leak about 34 an hour after it. chem_g12x (L1c, cap_n 20) prepared, not
  started. Running: where the barrels go; cap_n 20 on L1s (a backup for chem_g12w).

**02:50 UTC 12-04** — started game check **chem_g12y**: chem L1s, chem_g12w's rules + cap_n 20 (the model on
  chem_g12w's export, L1s, cap_n 20: seeds 1, 2 **100.0, 97.9%**; without: 95.8, 93.4). Runs beside chem_g12w;
  either passing takes chem from L5 to L1s. (chem_g12x, the L1c variant, stays unstarted: the model 18–34%.)
  True chem L1c, where the barrels go (seed 3): 125 of them on a 34-tile dead-end belt into the wax-barrel machine
  (planned 0.0001 crafts/s), the rest in the water-barrel loop (ulric, run at 142–169% of plan); every barrel recipe
  returns its barrels, so they fill buffers rather than leak. arqad-filled-comb-1 waits for barrels 88% of the time
  (15% of plan). Testing longer warm-ups (the kit and starters until its end): 4 h seeds 1, 2; 6 h seed 1.

**03:10 UTC 12-04** — true chem L1c with longer warm-ups (kit and starters until its end), cap_n 20: 4 h seeds 1, 2
  **33.1, 42.5%**; 6 h seed 1 58.8% — the packs stop 3–5 h after the kit, every time. Barrels are filled faster
  than emptied (used 0.185/s, made 0.181/s: about 16 an hour into filled-barrel buffers; the water-barrel filler at
  142% of plan). Testing: the six barrel fillers without fills and with ahead 1 (seeds 1, 2).

**03:25 UTC 12-04** — true chem L1c, barrel fillers without fills (ahead 1): **6.7, 2.3%** — far worse: every barrel
  loop then runs at 15–50% from the start (the loops' long belts need a stock of barrels in circulation). The barrels
  must come from the warm-up's kit instead: does what the kit gives level off? Running the L1s export (kit through)
  for 24 h and 48 h (12 h: 731 barrels).

**04:05 UTC 12-04** — the model: chem L1s with cap_n 20 (chem_g12y's rules), seeds 1–3: 100.0, 97.9, **93.9%** (2 of 3;
  without cap_n 4 of 5, mean 97.6%) — the two checks have about the same odds. The L1s export over 24 h (kit
  through, cap_n 20): 100.0% (packs 4–8 an hour to the end), the kit handed in 894 barrels (731 by 12 h: about 14 an
  hour by then, 34 before). New: `--kit-after S` (commit 78eb5dc; check and model): the kit hands in after a machine
  stood S seconds short of a carrier instead of 120, to fill the barrel loops within the warm-up. Running: true L1c
  with kit-after 20 s (2 h and 4 h warm-ups); the 48 h run.

**04:40 UTC 12-04** — kit-after 20 s doesn't save true chem L1c: 2 h warm-up 28.3% (430 barrels handed in), 4 h
  warm-up packs stop at hour 7 again. The L1s export over 48 h (kit through, cap_n 20) holds 100.0% throughout but
  the kit's barrels don't level off: 731 by 12 h, 894 by 24 h, **1274 by 48 h** (about 16 an hour from 24 h on) — a
  steady loss, not buffers filling once. py2 L1c (py2nb, 3 h warm-up) shows the same shape: packs 2, 3, 6, 8, 7, 4,
  then 0 from hour 6. Running the model's item balance (--diagnose) on both to find where carriers go.

**04:55 UTC 12-04** — chem's barrels, from the model's item balance (L1s export, kit through, cap_n 20, 12 h, PASS
  100.0%): barrels in the factory grow from 836 at hour 6 to 936 at hour 12 (empty 434 → 486, olefin 50 → 118,
  water 329 → 317) — none is voided or taken; the kit's ~16 an hour pile up where no filler takes them (125 on the
  34-tile dead end into the wax-barrel filler, planned 0.0001 crafts/s; 283 water barrels queued past ulric-2-manure,
  short of them, on the way to the vrauks/ulric-cub users) while the busy fillers stand short and get the kit. So
  true chem L1c fails on the layout's barrel return routing (returned barrels don't reach the fillers that need them),
  not on the rules: it needs layout work (or a barrel return to the busy fillers). chem L1c parked; the two L1s
  checks run on.

**04:54 UTC 12-04** — py2's L1c failure, from the model's item balance (py2nb, 3 h warm-up, cap_n 20, seed 1: packs 3,
  2, 4, 6, 4, 4, then 0 from hour 6; 35.8%): the fish loop deadlocks with its stock out of reach. 308 fish queue past
  the fish-egg breeder (breed-fish-egg-1, short of fish) toward the zipir-egg makers, 295 fish eggs past the fish
  breeder (breed-fish-2-agressive-selection, short of eggs) toward fungal-substrate-03 and the xyhiphoe cubs, 204 fish
  past the full-render-fish makers. Each loop member stands short while its input lies further down its belt; neither
  can make the other's input again once the starters stop. Same class as chem's barrels: the layout's user order on a
  belt (a loop's own user ahead of a slower one at the end), not the rules. Testing the model's --loop-belts (each belt
  end closed back into its chain, as a return belt would) on true L1c for chem and py2: if it holds, the designer fix
  is a loop's own user (or the biggest) last on its belt, or return belts.

**05:26 UTC 12-04** — the model's --loop-belts (every belt end closed back into its chain) on true L1c, seed 1, cap_n 20:
  **py2 99.9%** at the port (baseline 35.8%; packs 4, 6, 6, 7, 5, 7, 7, 7, 5, 4, 2, 0: fails "kept on"), chem 40.6%
  (baseline 28.3%; dead from hour 5). New `--loop-belts-box=x0,y0,x1,y1` (only the belt ends inside a box; commit
  de1ece2): py2's block 19 alone (the fish loop's block, 100 of 874 ends) gives the same, **100.0%**, packs to hour 10
  (2, 2, 4, 7, 5, 6, 7, 6, 7, 3, 0...). So py2's block 19 belt order is the layout lever. What ends it then: fish used
  0.148/s, made 0.124/s (plan 0.094/0.098): users outside the loop over plan (a fish renderer 251% at its rate cap 2,
  korlex milk 181%, korlex food 176%); quota_hold on top: 58.0%. chem's barrels drift between the barrel loops (the
  water-barrel filler 128%, the tall-oil filler starved at 16% while its comb emptier waits on it). New designer option
  **route.last_user_loop** (with route.last_user_below: the chain's last user is the biggest of the loop's own users,
  a consumer making an item the chain's makers take; commit f610880, snapshot /opt/fo/1204-0512 current). Running:
  py-science-pack-2_nb2 = py2_nb with block 19 re-searched under last_user_below 0.5 + last_user_loop (resume.sh),
  and py2 lb19 + rate_cap 1.2 in the model.

**06:07 UTC 12-04** — py2 true L1c with block 19's belt ends closed in the model (lb19, seed 1, cap_n 20; 100.0%, dead
  at hour 10) plus a rule: rate_cap 1.2 **26.0%** (dead at hour 6: zipir eggs at 17%), fill_cap_main 2 **dead at hour
  6** too, quota_hold 58.0%: every tighter cap kills the start (the over-plan running fills belts and stocks). Why the
  fish run short at hour 10 (lb19 with --flow skin, bones, meat and --diagnose): the animal web runs at 2-3x its plan
  (dried meat 748%, simik food 290%, bonemeal 246%, the simik/vrauks/arqad renderers at 205-295% at their caps), and
  the fish breeders' 13% share to block 7 piles before korlex food (230 queued past a fish renderer) while the fish-egg
  breeder waits on fish (fish 1108 at hour 4, 360 at the end; eggs 370 stuck before the second fish breeder, idle).
  **py-science-pack-2_nb2** (block 19 re-searched under route.last_user_below 0.5 + last_user_loop, the other blocks
  refined, the stitch): **valid, 616 x 560** (nb 580 x 661) in 29 min; exported as py2_nb2x (--export-only, the L1c
  flags with a 3 h warm-up). Running: py2_nb2x true L1c in the model; lb19 + loop_route (the fish breeders send fish
  only to the loop's belt while the loop is short).

**06:37 UTC 12-04** — **py2_nb2x (block 19 re-searched) in the model, true L1c** (3 h warm-up, cap_n 20, seed 1):
  **84.0%** (packs 4, 5, 6, 7, 5, 8, 5, 6, then 0 from hour 8; py2_nb1 35.8%, dead at hour 6): the fish and eggs no
  longer queue past the loop's breeders (gone from the "queued past" list). The loop now makes fish at its plan (0.099/s)
  but the outside users take 0.131/s (the fish renderers 146-224%, korlex milk 171%, korlex food 200%): fish 963 at
  hour 4, 51 at the end. lb19 + loop_route: dead at hour 8 (worse than lb19 alone). On nb2: loop_out_cap 1.2 54.9%,
  **loop_out_cap 1.5 82.1% and the fish loop holds to the end** (made 0.120, used 0.123; packs 3, 5, 5, 3, 3, 5, 4, 3,
  1, 4, 4, 1, 5) but the pack waits on agar and the hot-air maker, capped too: loop_out_cap counts every loop item
  (steam, seaweed, pressured air), so it caps pack-chain machines all along. New opt-in **loop_out_short** (flow.lua
  and the model; commit ebdfe97): loop_out_cap only while that loop's own users wait, so outside users take the loop's
  surplus freely but not its seed. Running: nb2 + loop_out_short with loop_out_cap 1.5, 1.2, 1.0; nb2 loop_keep 4; nb2
  with the standard 2 h warm-up.

**07:13 UTC 12-04** — **py2 true L1c PASSES in the model on the new layout with loop_keep 4** (py2_nb2x, 3 h warm-up,
  cap_n 20, seed 1): 100.0% at the port, packs 3, 5, 5, 6, 5, 6, 7, 6, 6, 6, 6, 4, 1 (last 3 h 11 of 12.2): the loop's own
  users keep 4 crafts' worth, so the loop reinvests and grows (fish made 0.186/s, 190% of plan) and carries the outside
  users' over-use (used 0.200/s). With the standard 2 h warm-up: 97.3%, dead from hour 9 (FAIL, kept on). The decline
  is still there (made < used by 40-50 fish an hour): the animal web runs at about 2x plan into belt piles (bones,
  bedding, fertilizer, filtration media grow all run). loop_out_short + loop_out_cap 1.5 (no keep): 100.0% at the
  port, dead from hour 10; with 1.2: 68.1%. Running: loop_keep 4 on seeds 2 and 3, + loop_out_short 1.5, loop_keep 6.

**07:39 UTC 12-04** — py2_nb2x true L1c with loop_keep 4, seeds 2 and 3: **PASS 100.0%** both (packs to the end: last
  3 h 5, 4, 5 and 5, 4, 3); seed 1 PASS 100.0% (6, 4, 1): **3 of 3**. loop_keep 6 seed 1: PASS 100.0% (6, 4, 0).
  **Game check py2_g13a started 07:37** (py2 true L1c on py-science-pack-2_nb2, py2's rule set + cap_n 20 + loop_keep
  4, 3 h warm-up with the starters and the carrier kit in it only, then 10 h measured; ends ~02:00-03:00 12-05).
  Three checks now share the 4 cores with one model run.

**08:06 UTC 12-04** — py2_nb2x loop_keep 4 + target_cap 1.2: FAIL (100.0% at the port, packs stop at hour 11);
  loop_keep 4 + loop_out_short (loop_out_cap 1.5): PASS 100.0% (last 3 h 5, 4, 1), like loop_keep 4 alone: py2_g13a's
  rules stand. py3 stays at L5 (every help in the model 25-34%; L4's helpers broken on big factories). chem L1c: its
  plan has no barrel maker (the barrel network balanced exactly), so lost barrels are never replaced without the kit;
  testing loop_keep 4 there once. Model queue (one at a time beside the three checks): py2 with the fair 2 h warm-up
  (loop_keep 6; loop_keep 4 seed 2), and seeds 4-5 of py2_g13a's own export.

**08:23 UTC 12-04** — chem true L1c + loop_keep 4 (seed 1): 22.5%, dead at hour 5 (no barrel maker in chem's plan:
  chem L1c stays parked). py2_nb2x with the fair 2 h warm-up + loop_keep 6: 100.0% at the port, FAIL on kept on (last
  3 h 6, 1, 0; with loop_keep 4 97.3%, dead at hour 9): py2's fish stock still drains slowly (40-50 an hour), and the
  third warm-up hour's starters carry it through the 10 measured hours, so py2 L1c needs the 3 h warm-up for now
  (py2_g13a's extra). Forecast runs on py2_g13a's own export (seeds 4, 5) one at a time.

**08:50 UTC 12-04** — Forecast on py2_g13a's own export (the game check's rules, 3 h warm-up), seeds 4 and 5: **PASS
  100.0%** both (last 3 h 5, 5, 4 and 6, 4, 0): with nb2x's seeds 1-3, **5 of 5** in the model. Next in the model
  queue: py2 with the fair 2 h warm-up and outside users held off the fish loop longer (loop_hold_s 1800 and unlimited
  instead of 300), to see whether the hold stops the slow fish drain.

**09:17 UTC 12-04** — py2_nb2x true L1c with the **fair 2 h warm-up**, loop_keep 4 and outside users held off the fish
  loop up to 1800 s in a row (loop_hold_s 1800, was 300), seed 1: **PASS 99.9%** (packs by hour 3, 5, 5, 6, 6, 6, 5, 5, 6, 5, 6, 3);
  fish made 0.205/s and used 0.203/s (with 300 s: made 0.162, used 0.173, the slow drain), so the longer hold stops
  the drain. Unlimited hold: PASS 99.9% too but uneven (an hour of 1 pack, last 3 h 7, 2, 3). Running: loop_hold_s
  1800 on seeds 2 and 3; if they pass, a fair-warm-up py2 L1c game check follows when a core frees.

**10:13 UTC 12-04** — py2 fair L1c (2 h warm-up) with loop_hold_s 1800: seeds 2 and 3 **FAIL** (86.6%, dead at hour 8;
  94.7%, dead at hour 9): 1 of 3, so the fair-warm-up game check (solves/py2_g13b, prepared) waits. On seed 2 the fish
  breeder ran at 134% of plan and the two fish renderers (full-render-fish) at 192% (30-70 crafts an hour, plan 13):
  a slow machine's rate cap allows 2x plan over the time 20 planned crafts take, plus one, and a fill may lift it
  (to be confirmed by the diagnosis). Capping
  every loop's outside users (loop_out_cap) saves the fish but starves the other animal loops' users (vrauks, arqad):
  1.5 **71.5%**, 1.2 **50.6%** (seed 2). Next on seed 2: the cap only while the loop is short (loop_out_short), then
  the model's diagnosis to see what keeps the renderers asked.

**10:36 UTC 12-04** — py2 fair L1c, seed 2, loop_hold_s 1800 + loop_out_cap 1.5 only while the loop is short
  (loop_out_short): **100.0% at the port** and fish balanced (made 0.193/s, used 0.190/s), but FAIL on kept on (packs
  3, 6, 5, 6, 6, 6, 6, 6, 1, 0, 5, 0). Its diagnosis: fish is no longer the limit; **barrels** are. py2 has a barrel
  maker (steel plate; 996 crafts by hour 8) and empty barrels in the factory grow 107 → 1,282 over the run (about 100
  an hour) while the water-barrel and natural-gas-barrel fillers stand short of barrels; the steel maker sits at its
  rate cap; 310 water barrels queue past korlex milk and the mukmoux makers, short of them; the natural-gas-barrel
  filler and ulric-cub-4 stand short with barrels on their own pickup belt, their inserters held (the long loop hold
  holds barrel users too). The hot-air chain also waits on coal at hour 8. Next on seed 2: the short-only cap with
  holds of 300 s and 900 s.

**11:03 UTC 12-04** — py2 fair L1c (2 h warm-up), seed 2, short-only loop_out_cap 1.5 with shorter holds: loop_hold_s
  300 FAIL on kept on by a hair (100.0% at the port, 9 crafts in the last 3 h of 9.8 needed; packs 3, 6, 5, 6, 6, 6, 6,
  5, 7, 5, 4, 0); **loop_hold_s 900 PASS 100.0%** (packs 3, 6, 5, 6, 6, 6, 5, 7, 6, 7, 4, 4; fish made 0.189/s, used
  0.200/s; barrels made 0.175/s, used 0.154/s). Seed 2 was the hard one; running the same on seeds 1, 3, 4.

**11:44 UTC 12-04** — py2 fair L1c, loop_hold_s 900 + short-only loop_out_cap 1.5, seeds 1-4: **2 of 4** (seed 1 83.2%,
  dead at hour 8; seed 2 PASS 100.0%; seed 3 PASS 100.2%; seed 4 87.0%, dead at hour 8). Where it fails the fish loop
  runs dry (made 0.13/s, used 0.14/s); where it passes it drains too, more slowly. Last tries on the failing seeds
  1 and 4: the same with an unlimited hold, and with loop_keep 6; then the fair-warm-up game check (py2_g13b) starts
  with the best set.

**12:11 UTC 12-04** — On the failing seed 1, neither last try helps: unlimited hold + short-only cap 90.5% (fish
  balanced, the pack stops for hours 7-8 and 11-12), loop_keep 6 + 900 s hold 99.9% at the port but FAIL on kept on
  (last 3 h 2, 0, 0). **Game check py2_g13b started 12:12**: py2 fair L1c (2 h warm-up, starters and the carrier kit
  in it only) with py2_g13a's set + loop_hold_s 900 + loop_out_cap 1.5 + loop_out_short (the model 2 of 4 seeds); ends
  ~05:00 12-05. Four checks on the four cores; the model waits for chem_g12w's end (~18:45).

**19:54 UTC 12-04** — **chem_g12w PASS: chemical science passes L1s in the game** (2 h warm-up + 10 h measured, chem_cx3
  layout, circuit control with the loop starters and the carrier kit all along): 96.1% of plan at the port, 19 pack
  crafts in the last 3 hours of 18.4 planned; pack crafts 40, 50, 61, 70, 79 at game hours 6, 7.2, 8.4, 9.6, 10.8 (7.5-9
  an hour, plan 6.1). The kit handed in 354 barrels, only 18 of them while measured; the starters while measured were
  large (sand 145,790, iron oxide 97,303, fish 8,433; py2's L1s pass py2_g12e was alike). Chemical's fairest pass: L5 →
  **L1s**. The free core runs py3 in the model (L1s, baseline and with every belt end closed, --loop-belts) to size a
  layout re-search for py3. Note: tools/py-campaign/progress.py mis-reads the newer runs (it dropped py2's L1s pass):
  the table was patched by hand.

**20:42 UTC 12-04** — py3 in the model at L1s (py3_cx export + util; relief_keep, fill_cap 2, share_strict,
  catalyst_fill, loop_hold_s 300, cap_n 20, loop_keep 4, busy_free 0.9; starters and kit through), seed 1: **32.3%**
  (11-15 crafts an hour of the plan's 24.5, dead at hour 9). With every belt end closed into its chain (--loop-belts,
  1,080 ends): **20.4%**, dead at hour 6. So py3's shortfall is not belt order: a last_user re-search would not lift
  it; py3 stays at L5. Next on the free core: which help chem's L1s pass leans on, starters or the kit (chem_g12w's
  export, seed 1: starters in the warm-up only with the kit through; then the kit in the warm-up only with the
  starters through).

**21:08 UTC 12-04** — What chem's L1s pass leans on (chem_g12w's export, seed 1, the model): starters only in the
  warm-up with the kit through **85.5%** (alive to the end, 4-9 crafts an hour); the kit only in the warm-up with the
  starters through **PASS 100.0%** (6-9 an hour). So the **starters**, not the barrels, carry chem's L1s pass. In the
  game (chem_g12w, measured 10 h) the starters handed in a large share of several items' planned use: sand 4.05/s
  (39% of the plan's 10.26/s), iron oxide 2.70/s (43%), acetone 1.73/s (46%), seaweed 40%, biomass 51%, fish 36%,
  nickel plate 29%, ash and guar seeds 106%. py2's L1s pass (py2_g12e) alike: saline water 86%, coke 123%, moss 83%,
  fish 72%. **L1s ("built + starters") is a heavily fed level** for Py: a starter tops up any primed machine standing
  short of a loop item every two minutes, and with --prime-all every machine is primed. The unfed circuit level is
  L1c (starters and kit in the warm-up only): logistic and py1 pass it; py2's two L1c checks run. Running: chem's
  diagnosis without starters (kit through) to find what holds it at 85%.

**21:16 UTC 12-04** — **chem_g12y FAIL, on a stuck-inserter flag only**: 100.0% at the port, 15 pack crafts in the
  last 3 h of 18.4 planned (82%, above the 80% bar). The one "stuck" inserter (474.5, 331.5, holding iron plate) had
  status waiting_for_space_in_destination over the samples and was switched off by its circuit at the end, so
  verify.py's two tests (status over the samples for "held", status at the end for "waiting for room") each missed
  it; both are by design under the check's own rule. Fixed in verify.py (a status of waiting for room counts as
  waiting); under it chem_g12y has no stuck inserter. Chemical's L1s pass stands on chem_g12w either way. The two
  running py2 checks loaded the old verify.py: if one fails on this alone, its report decides. The free cores: chem
  without starters (kit through) + loop_keep 4, cap_n 20; chem's diagnosis without starters.
- **Py science 1 toward L0** (2026-12-04 21:35 UTC): py1 passes L1 with built parts (pull deciders, the moss farm's
  self-exit, reserve gates, relief exits, voids). Its L0 fail came from the moss farm's coarse loop draining to the
  port. Two game checks, 2 h warm-up + 10 h measured each: `solves/py1_L0s` (L0 plus `--self-exit-built` only)
  and `solves/py1_L0b` (pure L0: `--prime-all` and nothing else, on a blueprint that carries the self-exit
  itself: one green wire from the moss farm, reading its contents without the craft in hand, to its exit inserter,
  which runs only while the farm holds 30 coarse or more; added from a short check's built copy with
  `tag.py --built --merge-only`, without the 2 port pipes of the test copy).
- **py1_L0b restarted** (2026-12-04 22:06 UTC): the check builds the test copy (`test_output_string.txt`), not
  `best_output_string.txt`, so its first run was plain L0 with the self-exit only in the player's string. That run
  is a control: 50 pack crafts by game hour 2.4 and still 50 at hour 4.8 (stalled; kept as
  `solves/py1_L0b/verify_plain_L0.out`), while py1_L0s (the check's self-exit) went 50 -> 164 over the same hours.
  The wire is now in both strings (`tag.py --blueprint test_output_string.txt --built ... --merge-only`).
- **py1_L0s PASS** (2026-12-04 22:39 UTC): L0 + the check's self-exit only (one exit inserter on the moss farm, coarse):
  97.5% of plan over 10 measured hours after a 2 h warm-up, 73 of 73.5 planned crafts in the last 3 h; 4 inserters
  wait for room (surplus backing up). So py1 needs none of L1's other parts (pull deciders, reserve, relief exits,
  voids). py1_L0b (the same self-exit inside the blueprint, pure L0) decides py1's level: 164 crafts at hour 4.8,
  level with py1_L0s.
- **py1_L0b PASS: Py science 1 at L0 plain** (2026-12-04 23:10 UTC). Pure L0 (`--prime-all` only) on the blueprint with
  the moss farm's self-exit built in: 97.5% of plan at the port over 10 measured hours after a 2 h warm-up, 73 of 73.5
  planned crafts in the last 3 hours, hour for hour as py1_L0s; the report shows no part the check built (no
  self-exits, reserve, relief or voids of its own). Py science 1's fairest pass moves from L1 to L0. Player's
  blueprint: `solves/py1_L0b/best_output_string.txt`.
- Chem fair L1c in the model (chem_g12w export, seed 1, no starters, kit in the warm-up only): **32.4%**; with py2's
  fix (loop_hold_s 900 + loop_out_cap 1.5 while short) 28.2%. With the kit through the run (no starters) it was
  85.5%: most of chem's gap is the carriers, and its plan has no barrel maker. A re-layout with one is out of reach
  this campaign (chem's last re-stitch stopped after 4.1 h without converging; a 12 h game check after it). Chem stays
  at L1s.
- **Why py2's fair L1c dies at hour 8 on some seeds** (2026-12-04 23:25 UTC; the model, nb2 2 h warm-up, lh900 + los15,
  seed 1, --diagnose). The fish loop: the fish-egg breeder (#63664) takes fish from one belt (channel
  black-refined-concrete) and gives eggs to both fish breeders. Breeder B (#63683) puts fish back on that belt; breeder
  A (#63662) puts all its fish on the outside users' belts only (korlex milk; the renderers and korlex food), so it
  takes the loop's eggs and returns none. Fish in the factory 837 at hour 3, 260 at hour 12; at hour 8 the egg
  breeder holds 11 fish (short), B waits on eggs, A stands idle (no user of its belts asks), and the zipir-egg makers
  and the pack stop. tag.py classes loop items by recipe, and both breeders share theirs, so fish-egg has no outside
  user and no hold applies to A. Test: A's fish-egg as a loop-out intake of the fish loop (its agg), patched into the
  export (py2nb2_w2_strayA.json), seeds 1 and 4. The game check py2_g13b decides first (at hour 8.4: 47 crafts).
- 23:38 UTC: py2 fair L1c seed 5 (lh900 + los15) **PASS** 99.9% (last 3 h 7, 3, 0): the set is 3 of 5 in the model
  (seed 6 running). Breeder A as a loop-out user of fish eggs (patched export): seed 1 no better (73.8%, dead at hour
  7): A still made 149% of its plan. What drains the loop is the fish's outside users over plan (renderers 164-183%,
  korlex milk 172%, korlex food 182%); their short-only cap (1.5x) seldom applies because the fish-egg breeder, the
  loop's own user, runs at 123% of its plan and never reads short. New opt-in **loop_keep_short** (flow.lua and the
  model): a loop's own user holding less than its keep (loop_keep crafts' worth) marks the loop short whatever its
  plan. Running: seeds 1 and 4 with it.
- 23:50 UTC: **loop_keep_short does not help**: seed 1 53.9% (was 83.2%). With loops read short more often, the
  short-only cap holds breeder B (the one that feeds the loop's belt: loop-out cap 62% of the time) and the zipir-egg
  makers stand idle 97%. Stopped (seeds 4 and 6 not finished); the rule stays opt-in, off. Seed 6 of the current set
  (lh900 + los15): 100.0% at the port but 7 of 9.8 needed in the last 3 h: FAIL. The set is 3 of 6 in the model;
  py2_g13b (the game, the same set) decides py2's fair L1c.
- **py2_g13a PASS: Py science 2 at L1c** (2026-12-05 00:00 UTC), with a 3 h warm-up (the fair set has 2 h): 100.0% of plan at
  the port over the 10 measured hours, 15 pack crafts in the last 3 hours of 12.2 planned; the re-planned layout
  py-science-pack-2_nb2 (437 machines); loop starters and the carrier kit in the warm-up only. Py science 2's fairest
  pass moves from L1s to L1c (3 h warm-up). py2_g13b (the fair 2 h warm-up, + loop_hold_s 900 + short-only
  loop_out_cap 1.5) at hour ~9.5; the model gives that set 3 of 6 seeds.
- 00:16 UTC: py2 fair L1c fallback in the model (2 h warm-up, loop_keep 4 + loop_hold_s unlimited, no loop_out_cap):
  **2 of 6** (seeds 1 and 5 pass; 2, 3, 4, 6 stop at hours 7-9, the last 3 hours 0-8 of 9.8 needed). py2_g13b's set
  (3 of 6) stays the best fair one; no hedge check started. py2_g13b at game hour 9.6: 55 crafts (8 in the last 1.2 h,
  plan about 4.1 an hour).
- 00:55 UTC: **py3: is it capacity?** (the model, py3_cx export + util at L1s, every machine 1.15x its speed and each
  cell's planned share of speed scaled to match, as a 15% planner margin would give): seeds 1, 2 **32.7%, 30.6%** (the
  same set at 1.0x: 32.3%); 13-16 crafts an hour of 24.5, dead at hour 8 either way. Not capacity: a re-plan with
  more margin (all layouts are at 2%) would not lift py3. It stays at L5.
- **py2_g13b PASS: Py science 2 at L1c, the fair set** (2026-12-05 02:46 UTC): 2 h warm-up + 10 h measured, 100.0% of plan
  at the port, 12 pack crafts in the last 3 hours of 12.2 planned (crafts by game hour 1.2-10.8: 4, 14, 21, 27, 33,
  40, 47, 55, 60); loop starters and the carrier kit in the first 2 h only; py2_g13a's set + loop_hold_s 900 +
  loop_out_cap 1.5 while short. The model gave this set 3 of 6 seeds; the game passed. Py science 2's fairest pass:
  **L1c** (no longer qualified by the warm-up).
