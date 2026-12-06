# Flow combinator

A Factorio 2.1 mod: a combinator that runs a program. The program sees only what a combinator sees, the signals on
its input wires, and sets only its own output signals. With it a factory laid out by factorio_optimizer runs by its
plan from real parts: machines, inserters and belts act on the combinators' signals through their own circuit
conditions, as a player would wire them. (The factory-flow mod, `mods/factory-flow`, runs the same rules by script
with the whole game in view; this is the fair version, level L1c of the Py campaign.)

## The combinator

`flow-combinator` has an arithmetic combinator's body: input and output connectors, red and green each. The
arithmetic combinator itself has no parameters and outputs nothing; two hidden constant combinators under it, one
wired to the output's red connector and one to its green, carry what the program sets.

Each combinator runs its program once every `flow-combinator-period` ticks (a map setting, 30 by default; spread
over the ticks). Its configuration (kept in blueprints as the entity tag `flow_combinator`):

| Key | What |
|---|---|
| `program` | a library program (`flow`, `share`, `echo`), or |
| `code` | Lua text: the body of a function of `ctx` returning two tables (red, green), with math, table, string and the basic functions only |
| `params` | the program's settings |
| `count` | signals added up every tick (`"red:virtual/signal-F"`): for pulses such as a machine's recipe-finished signal |
| `reads` | `{ red = { keys }, green = { keys } }`: read only these signals (a bus of thousands read whole by hundreds of combinators slows the game) |

`ctx` holds `red` and `green` (the input, signal key to count; where an input and the output of a colour are one
network, the combinator's own output is taken out again), `count` (the running totals), `p` (params), `mem` (its own
memory), `tick` and `dt`. Signal keys are `"<type>/<name>"`: `item/iron-plate`, `fluid/water`, `virtual/signal-A`.
An unpowered combinator does nothing.

Remote interface `flow-combinator`: `set(unit, cfg)`, `adopt(entity, cfg)` (a combinator built by script without
`raise_built`), `get(unit)` (its configuration, memory, last error and outputs), `stats()`, `programs()`.

## The flow program (`programs/flow.lua`)

One combinator beside each machine. Red, in and out: the machine's own network (the machine reads its contents with
the craft in hand, its working signal `W` and its recipe-finished pulse `F` onto it; it reads its enable signal `R`
there, and its inserters theirs). Green, in and out: the factory's bus over the poles.

The bus has a channel per (item, belt network), (fluid, pipe network) and (item, machine handing it over): one
signal packing three 10-bit counts, users there waiting for the item, of them those behind their own plan, and
makers there standing full with it stuck. Per item one signal packs the loop's own users short of it and users
within their quota waiting for it. An overflow port's signal opens its gate.

The rules, from the factory-flow mod's: pull (on while a user it serves waits, or a full maker pushes what it
takes), stock (one craft's worth asked for, on or off), loop keep (two crafts' worth for a loop's own users), a rate
cap (2 x plan over 10 minutes, slow machines over three planned crafts) that gives way to a user behind its plan,
with behind passing up the chain; quotas (1.5 x plan over 30 minutes while a user within its quota waits, not for
what a full maker pushes, not for a catalyst); loop first (a loop's outside users held while its own users are short
and below plan); output shares (by who waits, and by the plan's shares where a counter per belt is built); a
machine's own items first (exits for an item it takes back hold below two crafts' worth); nothing used onto a belt
without users unless full; relief (a port opens while its item stops a maker another used product of which is short
and asked for).

## The share program

Beside the inserters putting one product onto one belt, for plan shares: the inserters read their hand in pulse mode
onto its green wire; it adds the pulses up every tick, sends the total onto the machine's red network for the flow
program, and passes the flow program's hold signals back to the inserters.

## Built by the check

`fo-check <run> --circuit` (level L1c: `fo-check <run> --level L1c`, or a run's `fo phase <run> check --level L1c`)
tags the blueprint with the plan (fo-check's tag.rs) and builds the combinators, wires and settings in the game
(`mods/factorio-optimizer-verify/control.lua`, `params.circuit`). `--circuit-set k=v,...` changes the program's
settings. Probes, run with `fo-check probe <check> <probe.lua>`: `mods/factorio-optimizer-verify/probes/cs.lua` (what
was built, how many combinators are on), `probes/cell.lua` (each combinator's channels and the bus there). The flow
simulator runs these programs too (`crates/flow-sim`), and the emit phase writes the L1c blueprint with the
combinators in it (`emit/levels/`).

## Trying it

`fo-check sandbox <file.lua>`: a headless game with base and this mod; the file's chunks run as console commands,
`--- tick N` between them lets the game run (`test/bulkdrop.lua` is one: the items per second each inserter kind
drops onto each belt tier).
