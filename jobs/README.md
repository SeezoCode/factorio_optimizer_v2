# Jobs

Job files to start runs from (`fo run jobs/<job>.json`, or **New run** in the browser UI, which lists this folder,
`jobs/py_sciences/`, `docs/examples/` and `docs/community_benchmark/jobs/`). The job format is in the readme's
[Job config](../readme.md#job-config).

## Handy and quick: does it all still work?

Each runs from plan to the flow model's verdict (`checks`), so one run tests the whole chain. Times are from a 4-core
Linux container (2026-12-06), the whole run with `fo run`.

| Job | What it makes | What it tries | Result here |
|-----|---------------|---------------|-------------|
| [smoke_red_science](smoke_red_science.json) | red science 1/s from plates, assembler 2, yellow belts | the quickest whole run: plan, search, emit, flow model with history every 30 s | 15 × 15, 100% in the flow model; 64 s |
| [green_circuits_15](green_circuits_15.json) | 15 green circuits/s (a yellow belt) from plates | a useful build at a common rate: 33 machines (22 cable, 11 circuit), one box | 29 × 29, 100%; 5 min 22 s |
| [plastic_from_oil](plastic_from_oil.json) | 4 plastic/s from crude oil, water and coal | fluids: advanced oil processing and both crackings (9 machines), pipes and pipe-to-ground, fluid ports | 18 × 18, 100%; 5 min 2 s |
| [sushi_red_green](sushi_red_green.json) | red and green science 0.5/s each from plates | the sushi loop (`sushi.max_rate` 0.6: circuits, inserters and belts share one looped belt), history every 60 s | 20 × 20, both 100%; 3 min 9 s |
| [factory_red_green_from_ore](factory_red_green_from_ore.json) | red and green science 1/s each from ore | a factory of blocks (at most 12 machines a block): split, block search, stitch, emit, flow model; two items a belt | 41 machines in 5 blocks, stitched to 33 × 34, both 100%; 13 min 49 s |

`fo run` stops a factory of blocks after its block search; give `--until sim` (or `--until emit`) to stitch and go on,
or use **Queue the rest** in the UI.

## Other games and bigger runs

| Job | What it makes |
|-----|---------------|
| [krastorio_red_green](krastorio_red_green.json) | Krastorio 2: red and green science 1/s each from ore and wood (`data/krastorio2.json`) |
| [krastorio_singularity](krastorio_singularity.json) | Krastorio 2: singularity tech cards 0.5/s from raw resources, a factory of blocks (hours) |
| [py_red_auto](py_red_auto.json) | Pyanodon: red science 0.5/s from raw resources, 24 machines, one box (the readme's short Py job) |
| [py_science_1](py_science_1.json) | Pyanodon: Py science 1 at 0.2/s, a factory of blocks; its plan takes seconds, so it is a quick Py factory to try the UI's phase views on |
| [rocket_silo_chain](rocket_silo_chain.json) | rocket parts 0.1/s from plates, oil products and solid fuel (checked in game: 3 rockets in 20 minutes) |
| [rocket_silo](rocket_silo.json) | Space Age: rocket parts 1/s from ore with modules and beacons, a factory of blocks (hours) |
| [py_sciences/](py_sciences) | the Py science campaign: all 11 Pyanodon science packs at 0.02/s from raw resources (readme: Py science campaign) |

## Retired

Older jobs (the chemical science margin runs `chem_margin*`, `py_stress`, `py_red_factory`, `rocket_silo_parts`,
`chem_science_block`, `new_job`) were taken out of this folder on 2026-12-06. The parity tests still read them, as they
were, from `tests/golden/jobs_retired/jobs/`; copy one back here to run it again.
