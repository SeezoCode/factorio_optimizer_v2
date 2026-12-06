# Py science campaign: progress by science

The 11 Pyanodon sciences, each at 0.02 packs/s from `jobs/py_sciences/`, laid out by the optimizer (2% planner
margin unless said) and run in Factorio 2.1.24 headless by the in-game check (verify.py then, `fo-check` now).
Levels from the most help to none are described in
[CAMPAIGN_CONTEXT.md](CAMPAIGN_CONTEXT.md#help-levels-most-help-first). The table is written by `fo results`
(progress.py then); the sections below it are written by hand as runs finish.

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

Updated 2026-12-04 19:55 UTC. Hours are game hours (warm-up included); a pass is the in-game check's verdict over the level's whole run. Builds drawn tile for tile: [the builds page](https://claude.ai/artifact/7rqXsL9UZFaMF8m7fdcyEk) (private link).
<!-- campaign:end -->

## Phase 2: L1 through circuit control (to 2026-12-06 19:00 UTC)

The user extended the campaign by a week with a new goal: each science at **L1**, real parts only, the factory run
by circuits. The tool for that is **mods/flow-combinator**, a small mod of our own: a combinator that runs a program
on what its wires carry (red and green apart) and sets its own output signals, nothing else. Level **L1c (circuit)**:
the check puts one beside each machine. Its red wire is the machine's own network (the machine reads out its
contents, its working signal and its recipe-finished pulse; it and its inserters read their enable signals there);
its green wire is the factory's bus over the poles, one channel per item and belt (users waiting there, of them
behind plan, makers full). The program runs the factory-flow mod's rules from those signals: pull with a craft's
stock, a rate cap that gives way to users behind plan (and behind passes up the chain), quotas, loop first and loop
keep, output shares by who waits, a machine's own items first, and overflow ports that open only to relieve a
blocked maker.

| Science | L1c so far |
|---|---|
| Automation | short test: **98%** (pass) |
| Py science 1 | **pass** (py1_circ, 2026-11-29 13:25 UTC): 99.9% of plan at the port over 10 measured hours, 73 of 73.5 packs in the last 3 hours, no starters after the warm-up |
| Logistic | **pass, 12 h in the game** (logi_g12g, 2026-12-02 20:58 UTC): 100.0% of plan at the port, 22 pack crafts in the last 3 hours of 18.4 planned, 6-8 crafts every hour (no starters while measured); --circuit-set relief_keep=true,fb_cap=8,target_cap=1.1,rate_cap=1.5, --exit-catalyst-all. The model: 27 of 30 seeds with loop_hold_s 300 + catalyst_fill added (game checks logi_g12h, logi_g12i running); **again under the corrected product chances** (logi_g12k, 2026-12-03 19:55 UTC, + share_strict): 100.0% at the port, 94 pack crafts over the 10 measured hours of 61.2 planned (8-10 every hour), 29 in the last 3 hours of 18.4 |
| Py science 2 | **L1c pass at the fair 2 h warm-up, 12 h in the game** (py2_g13b, 2026-12-05 02:45 UTC; py-science-pack-2_nb2, 437 machines): 100.0% of plan at the port over the 10 measured hours, 12 pack crafts in the last 3 hours of 12.2 planned, loop starters and the carrier kit in the first 2 h only; py2_g13a's set with loop_hold_s 900 and loop_out_cap 1.5 while a loop's own users wait (loop_out_short). Before it, **L1c with a 3 h warm-up, 13 h in the game** (py2_g13a, 2026-12-05 00:00 UTC): 100.0% of plan at the port over the 10 measured hours, 15 pack crafts in the last 3 hours of 12.2 planned; circuit control, loop starters and the carrier kit in the warm-up only, which ran 3 h instead of the fair 2 h (the fair 2 h run, py2_g13b, ends about 03:30 UTC); --circuit-set gain_keep, relief_keep, fb_cap 4, loop_quiet, loop_hold_s 300, catalyst_fill, ahead 3, cap_n 20, loop_keep 4. Before it, **L1s pass, 12 h in the game** (py2_g12e, 2026-12-03 18:05 UTC): 100.0% of plan at the port, 56 pack crafts over the 10 measured hours of 40.8 planned (4-9 every hour), 14 in the last 3 hours of 12.2; circuit control with the loop starters all along (--seed-through), ahead=3, product chances right. **L1c** (starters in the warm-up only) is blocked by the bacteria-1 loop (oleochemicals from skin, 10 in 11 out): resilin's fluid box drains the loop's stock while its cell holds it off; a re-plan without that recipe (py-science-pack-2_nb, bacteria-1 from the genlab) is solving |
| Chemical | **L1s pass, 12 h in the game** (chem_g12w, 2026-12-04 19:52 UTC; chem_cx3 layout): 96.1% of plan at the port over the 10 measured hours, 19 pack crafts in the last 3 hours of 18.4 planned; circuit control with the loop starters all along (--seed-through) and the carrier kit (354 barrels, 18 of them while measured); --circuit-set relief_keep=true,fb_cap=8,target_cap=1.1,rate_cap=1.1,loop_hold_s=300,catalyst_fill=true,loop_fluid_off=true,fill_cap_main=4,ahead=3,share_strict=true,busy_free=0.9,share_hands=true,share_sources=true,fill_cap=2. True L1c (starters and kit in the warm-up only) is parked: the plan has no barrel maker, and barrels drift between the barrel loops |
| Py science 3 | model: lives to hour 4 (after a model fix for splitters feeding splitters); next limit the gas bladders for hot air |

**Model results before 2026-12-03 03:36 UTC are optimistic.** The model exports took every product with a chance
below 1 (Factorio 2.0's independent_probability) as given every craft: chem's pu-238, 1 in 100 salt-solution crafts,
came every craft, so the model passed chem while the game (chem_g12s) stalled from hour 1.2 for want of nuclear
samples. Fixed in the exporter and the circuit rules; every export in solves/ patched (tools/flow-sim/fix_probs.py;
its first version, 03:47-10:05 UTC, under-counted recipes that give one item twice, such as the moondrop seed loop).
Game results stand as they were; model pass counts above are being re-run.

## Final report (deadline 2026-11-29 19:00 UTC)

**Where it stands.** Five of the eleven sciences pass with less help than the fed run: automation and military with
the plain blueprint (L0), Py science 1 with built parts only (L1), logistic and Py science 2 with the factory-flow
mod and loop starters all along (L2s). Chemical and Py science 3 pass only fed (L5). Production and Py science 4 are
laid out in blocks but not stitched into one factory. Utility and space were stopped: too big for this machine on
belts.

| Science | Fairest pass | Best try with less help | What holds it there |
|---|---|---|---|
| Automation | L0 plain | (none needed) | |
| Military | L0 plain | (none needed) | |
| Py science 1 | L1 built | L0 fails | the moss farm's coarse loop needs a built self-exit (2026-12-04: in the blueprint; **L0 pass**) |
| Logistic | L2s mod+starters | L2: 100% at the port, stood from hour 7.8 | the battery chain and the filtration-media / xyhiphoe / fish loop; at L1, the tin cycle and the water barrels |
| Py science 2 | L2s mod+starters (2026-12-05: **L1c**, the fair 2 h warm-up) | L2: stood at hour 6 | sand for the fish: a by-product of ore crushing, whose demand the mod does not hear |
| Chemical | L5 fed | L2s: 86% of plan | nuclear samples, rubber, plastic taken by users far above plan |
| Py science 3 | L5 fed | L2s: about half of plan | moss, limestone, acrylic, copper plate held off by the mod |
| Production | not stitched | 24 blocks laid out | the stitch did not converge in about 24 h of fine routing |
| Py science 4 | not stitched | 51 blocks laid out | its stitch waited on production's |
| Utility, space | stopped | utility planned in 170 blocks | 2,206 and 4,269 machines: beyond four cores on belts |

**A pass** means the pack reached the port at its planned rate within 5% over the measured window and was still
being made at the end (crafts in the last three game hours). Help is counted in every pass: the starters, the
carrier kit and the flags are listed with each science below.

**Changes made to the tools in this campaign** (all on this branch):

- Planner: multi-item inserter whitelists; fluid voids drain any temperature variant.
- Check, built parts for L1: `--pull-built`, `--self-exit-built`, `--reserve-built`, `--reserve-self`; the pull
  counts a heated fluid product even where the same fluid is an ingredient (the outlet-gas heat ring).
- Check and mod: `--loop-deep D` makes long Py loops (four to seven recipe steps) loop items, with users at the
  nearest distance only, at least half the plan use, and no target maker outside the loop.
- Check: the carrier kit (barrels, bricks, honeycombs) works without the mod; machines that place results on their
  own tile get a chest there, emptied into their output every ten ticks (they had been held to about one item a
  second); "waiting for space in destination" counts as a full output; the relief limit is one craft for them.
- Levels L3s, L2s and L1s (the level's help plus loop starters all along); the end-of-run rule in the verdict.
- Tools: the scheduler (launch.py; now the queue of `fo serve`), the results table and the builds page
  (progress.py, builds_page.py; now `fo results`), probes for live runs (now in mods/factorio-optimizer-verify/probes/,
  run with `fo-check probe`).

**What would come next**, in the order it would pay:

1. **The mod's pull for by-products.** Py-2 at L2 and py-3 stand on items made only as a by-product (sand from ore
   crushing, coke); the mod asks the main product's maker and never hears that demand. A pull that runs through
   the recipe's by-products is the next try for py-2 at L2.
2. **Plan shares for plastic and the other shared items in chemical.** Users take far above their plan while the
   packs wait; per-user caps by plan (the mod's quota idea, on plastic) are the next try for chemical below L5.
3. **The brick ring under reserve gates.** Built reserve gates gridlock logistic's brick carrier ring at hour 2
   (3 of 3 runs); the gate should let a carrier's return through.
4. **L1 for logistic and py-2.** A built barrel distributor that shares by plan (the fillers now share by turns),
   and a starter for the 15-recipe tin cycle that a player would also build.
5. **The big four.** Production's and py-4's stitch needs a long run on more cores (the desktop's ten) or a coarser
   corridor plan; utility and space need a robot-free routing scheme that scales past 170 blocks.

## Conquered

Sciences that passed at some level, newest last, with the fairest level they passed.

- **Automation science: L0, the plain blueprint** (2026-11-27 02:00 UTC). Passed at every level from L5 to L0; at
  L0 with a warm start and nothing else: 72 to 74 pack crafts every hour from hour 3 to 24 against 72 due, the
  port at 100% of plan. Layout `automation-science-pack_m2`: 13 machines in one 76 x 76 block.
- **Py science 1: L1, real parts only** (2026-11-27 08:30 UTC). Passed L5 to L2 and the built L1 (pull from deciders,
  a self-exit for the moss farm's coarse, overflow exits, Py's fluid voids, no script): 24 h, 24 to 25 pack crafts
  every hour from hour 6, the port at 100%. The plain blueprint (L0) fails on the coarse loop; see below.
- **Military science: L0, the plain blueprint** (2026-11-27 15:05 UTC). Passed every level from L5 to L0, each over
  its full window; at L1 and L0 36 to 38 pack crafts every hour (36.7 due).
- **Logistic science: L2s, the factory-flow mod with loop starters all along** (2026-11-28 03:45 UTC). 12 game
  hours (2 h warm-up, 10 h measured): 124 pack crafts against 73 due, 8 to 13 every hour from the first to the
  last, the port at 100% of plan. Help counted: loop starters while measuring (plan seeds topped up when a loop runs
  dry; 16,000 guar seeds, 7,700 seaweed, 7,000 biomass, 5,100 ash, and fluids, most of it tailings, sulfuric acid,
  oxygen and slacked lime), 100 barrels and 16 empty honeycombs as the player's carrier kit in the warm-up. Without
  the starters (L2, logi_L2d) the mukmoux bones loop drained at hour 3.5; L1 (built parts only) stands on the tin
  cycle and the water-barrel distribution. See below.
- **Py science 2: L2s, the factory-flow mod with loop starters all along** (2026-11-28 21:20 UTC, py2_L2se). 12 game
  hours (2 h warm-up, 10 h measured): 65 pack crafts against 49 due, 3 to 8 every hour, 12 in the last 3 hours
  (12.2 planned), the port at 100% of plan. Help counted: loop starters while measuring (24,700 coke, 19,300 moss,
  7,200 biomass, 5,800 seaweed, 3,900 ash, 3,700 fish, and fluids, most of them water-saline, steam, hydrogen and
  oxygen); the carrier kit through the run (127 barrels, 99 of them while measured, and 54 stone bricks); extras
  `--loop-deep 7 --carrier-kit run`. Without starters (L2) its bacteria loop drained at hour 6 (py2_L2, older code);
  py2_L2f (L2 with every fix of the 28th) is running.

## By science

### Automation science

13 machines in one block, 76 x 76 (2% margin). Every level passes, each over its full window:

| Level | Run | Result |
|---|---|---|
| L5 fed | auto_L5 | pass, 99.8% over 3 measured hours; the check fed 12 items, deleted surplus of 9 recipe/item pairs |
| L4 ideal | auto_L4 | pass, 100% over 6 measured hours; nothing deleted |
| L3 rules | auto_L3 | pass, 24 h, 100%; 72 to 75 crafts an hour from hour 5 |
| L2 mod | auto_L2 | pass, 24 h, 100% |
| L1f (old L1: built pull plus the check's quotas and gates) | auto_L1f | pass, 24 h, 100%; the built overflow exits took 4,000 ash in the last 4 h (a real chest would need emptying or a burner) |
| L1 built | auto_L1 | queued (rerun with real parts only) |
| L0 plain | auto_L0 | pass, 24 h, 100%; no flow control, nothing handed in after the warm-up |

Ahead of plan in the first hours at every level (the warm start's stocks), then exactly the port's rate.

### Py science 1

50 machines, 129 x 138 (2% margin).

| Level | Run | Result |
|---|---|---|
| L5 fed | py1_L5 | pass, 99.8% over 3 measured hours; 42 items fed |
| L4 ideal | py1_L4 | pass, 100% over 6 measured hours |
| L3 rules | py1_L3 | pass, 24 h, 100%: 24 to 25 pack crafts every hour from hour 3 (24.5 due) |
| L2 mod | py1_L2 | pass, 24 h, 100%, hour for hour as L3 |
| L1f | py1_L1f | stopped at hour 2.9: 4 pack crafts, no machine working (the old L1's script quotas with built pull) |
| L1 built (first form: pull only) | py1_L1 | **fail**: 66 pack crafts by hour 2.4, none after; stopped at hour 10 |
| L1 built (gates on every item) | py1_L1b | **fail**: 2 pack crafts by hour 6.4, the gates kept the slow items' belts still |
| L1 built (gates for loop items, pickup-tile gates) | py1_L1c | **fail**: the pickup-tile gate shut the moss farm's own coarse return (a deadlock of the check's making) |
| **L1 built** (pull, self-exit, gates for loop items) | py1_L1d | **pass, 24 h, 100%**: 24 to 25 every hour from hour 6 |
| L0 plain | py1_L0 | **fail**: 52 by hour 2.4, 2 after; stopped at hour 7 |
| L0 + the check's self-exit only | py1_L0s | pass, 12 h (2 h warm-up + 10 h): 97.5% of plan at the port, 73 of 73.5 crafts in the last 3 hours |
| **L0 plain** (the self-exit in the blueprint) | py1_L0b | **pass, 12 h** (2026-12-04 23:10 UTC): 97.5% of plan at the port, 73 of 73.5 crafts in the last 3 hours; nothing built or run by the check; the same blueprint without the wire (its first, mistaken run) stood at 50 crafts from hour 2.4 |

Why L1 and L0 fail: the moss farm's coarse loop. The farm takes 15 coarse a craft and gives coarse back (0.036/s made,
0.031/s used); the 2% surplus leaves by an output port at the end of the farm's belt, which takes its share whether
the farm is short or not. Once the farm fell behind, the port kept draining the loop and it never restarted; moss,
fawogae substrate and the pack stopped behind it. The rules and the mod shut that port for a loop's own item and
keep a reserve in front of the farm. The fair-level fix (L1): a **self-exit** from real parts. The farm's inserter
onto the port belt gets a green wire from the farm (reading its contents) and the condition coarse >= 30, so the
farm's own two-tile return fills first and only what it cannot hold leaves. For L0 the planner would have to put that
wire and condition into the blueprint itself.

**Py science 1 at L0** (2026-12-04): the wire and the condition are now in the blueprint: one green wire from the moss
farm (read contents, without the craft in hand) to its exit inserter, enabled while coarse >= 30, taken from a short
check's built copy (`verify.py --self-exit-built --export-built`) by `tools/factory-flow/tag.py --built --merge-only`,
into both strings (`solves/py1_L0b/best_output_string.txt` for a player, `test_output_string.txt` for the check). The
pure L0 check passes. The player's blueprint: `solves/py1_L0b/best_output_string.txt`.

### Military science

13 machines in one block, 78 x 78 (2% margin).

| Level | Run | Result |
|---|---|---|
| L5 fed | mil_L5 | pass, 99.8% over 3 measured hours; 14 items fed |
| L4 ideal | mil_L4 | pass, 100% over 6 measured hours |
| L3 rules | mil_L3 | pass, 24 h, 100% |
| L2 mod | mil_L2 | pass, 24 h, 100% |
| L1 built | mil_L1 | pass, 24 h, 100%: 36 to 38 pack crafts every hour; no self-exit needed, nothing overflowed |
| L0 plain | mil_L0 | pass, 24 h, 100% |

### Logistic, Py science 2, chemical, Py science 3

Laid out (386, 411, 487 and 569 machines). Each passed L5 (fed: 99.8% of plan over 3 measured hours, with 292, 310,
361 and 447 items fed). They run at 1.2 to 1.8 times real time, so a 12-hour window costs 7 to 10 hours of a slot.

What stands in their way below L5, as traced (details and dates in CAMPAIGN_LOG.md):

- **L4 (ideal transport)**: the virtual-robot helpers do not carry them (raw ores never arrive); dropped.
- **L3 (the check's flow rules)**: its governors hold the planned makers: logistic's two hot-air tin casters stood
  stopped by the hot-air quota, the plain tin furnace by the rate cap; no solder, no speakers, no bones.
- **L2 (the factory-flow mod)**: the best rung. Logistic ran ahead of plan until its starters stopped at hour 2,
  then the mukmoux bones loop drained by hour 3.5: what passed the loop's own users while they stood full (250 saps,
  148 bones, 46 mukmoux) lay backed up before switched-off outside users at dead ends. The loop rules had not seen
  it as a loop (its users are four to six recipe steps round; the rule looked three deep): `--loop-deep` fixes the
  classification. With starters all along (L2s) logistic passes. Py-2 at L2 ran at plan until hour 6, when its
  bacteria fluid loop (10 in, 11 out a craft) drained. Chemical at L2: its packs wait in turn on silicon, rubber and
  plastic; plastic goes to users far above their plan (fish food 269%, guar gum 577%), and the mod shares no
  ingredient among its users.
- **L1 (built parts only)**: three faults fixed (the outlet-gas heat ring had no pull, the carrier kit never acted,
  machines that place results on their own tile spilled onto the ground and stopped); what remains on logistic is
  one cycle of some 15 recipes through tin, coke, filtration media, xyhiphoe and blood back to the mukmoux, and the
  water barrels, which the fillers spread over four belts by turns where the mod would share them by plan. Every L1
  and L1s run of logistic stood within its first two hours (6 runs).
- **The throttle found on the 28th**: Py machines that place their results on a tile of their own (wood processing
  units, sand and limestone extractors, classifiers, casting units) had nothing there and were held to about one item
  a second; the check now sets a chest on each such tile and empties it into the machine's output every ten ticks.
  With that, logistic at plain L2 (no starters, logi_L2k) made 8 to 12 packs an hour to hour 7 and then stood on its
  battery chain (the filtration-media / xyhiphoe / fish loop): it delivered 100% of plan over the measured window but
  made none in the last three hours, a fail. Py-2 at plain L2 (py2_L2f) stood at hour 6 on sand for its fish.
- **Chemical** fell short at every level below L5: its best runs (L2s with the kit through the run and a rate cap of
  1.5) reached 86% of plan (chem_L2se) and about 85 to 91% in later samples; its packs wait in turn on nuclear samples
  (a long fluid chain through teos, ethanol and arqad honey), rubber (saps), plastic (taken by users far above their
  plan) and small parts.
- **Py-3** reached about half its plan at L2s (py3_L2sb, py3_L2sc) and less at L3s: its packs wait on moss, limestone,
  acrylic and copper plate the mod holds off.

### Production, Py science 4, utility, space

The big four. On belts only (no robot links, the user's rule) their stitch is the hard part: production has 880
machines in 24 blocks with about 600 belts between blocks. The default corridor router did not converge in 7 hours
of attempts (sinks at 0.1 or 1000, corridors of 20 or 40). Global routing (corridors sized on a coarse grid first)
fitted a floorplan within half an hour (2026-11-27), but fine routing then ran for about 24 hours of solver time
(paused a day for the user's priority, resumed on the 28th) without a stitched factory: its conflicts swung between
about 800 and 2,500 across three floorplans. It was left stopped after the container restart of 2026-11-28 12:05;
its blocks are kept (solves/production-science-pack_s3/resume) and the resume command is in CAMPAIGN_CONTEXT.md. Py
science 4: 51 blocks of at most 16 laid out; its stitch never ran (it waited for production's). Utility (170 blocks)
and space were stopped on the 27th: beyond this machine's four cores on belts.
