# Probes for live check runs

Lua probes for watching and tracing an in-game check while it plays, run over RCON by `fo-check probe` in the
check's own mod (`storage.run` is the check's state). Lines starting with `--` are dropped (a probe goes over RCON as
one line). `<check>` is a running check's out folder or run folder, that folder's name, or `rcon-port:password`;
`fo-check running` lists the checks running now. Paths below are from the repository root; samples and snapshots can
go to `out/` here, which git ignores. (These probes are not copied into the game's mods folder with the mod.)

- A check of a copied layout in the background, as `go.sh` did: copy the run folder, then `fo-check <copy> --level L1c
  [flags] > <copy>/verify.out 2>&1 &` (or `fo phase <run> check --level L1c` for a run's own check phase).
- `fo-check probe <check> <probe.lua> [--set NAME=LUA]`: run a probe in a live check and print what it prints
  (`--set` replaces a name's value at the probe's top).
- `fo-check probe <check> mods/factorio-optimizer-verify/probes/ls.lua --every 120 --append
  mods/factorio-optimizer-verify/probes/out/samp2/<run>.jsonl`: the probe every two minutes while the check runs,
  each reply a line of the file, as `samp.sh` did (`ls.lua`: loop items on belts and in machines; `ls_logi.lua` is
  `ls.lua` with logistic's mukmoux loop items added). `fo-check samples <file>...` reads them: pack crafts and loop
  stocks by game hour. `flow-sim series <run>` reads `pf.lua`'s samples from `out/samp2/<run>.jsonl` by default.
- `fo-check sum <check> [hours]`: pack crafts by hour, how the recipes kept to plan over the last hours, what was
  handed in (`tl.lua`).
- `fo-check peek <check> [--chain RECIPE | --item ITEM]`: the recipes behind their plan now; from the target recipe
  down, what each stopped machine lacks right now; an item's makers and users (`peek.lua`).
- `fq.lua`, `mq.lua`, `nq.lua`, `sq2.lua`, `kt.lua`, `dt2.lua`, `gall.lua`, `why.lua`: one-off probes (a machine's
  inserters and belts, a belt network by id, reserve gates, loop users short under the time reserve, machines that
  place results directly, gates shut most of the run, why no gate was built). Edit the names or ids at their top.
- `fo-check stop <check>...`: stop checks (a checkpoint first) and delete the temp game folders no live game uses
  (`fo-check clean` alone). Never clean right after starting checks.

Queries for other mods (the flow combinators' `why.lua`, a machine chain's `walk.lua`, ...) are in `../live/`, run
with `fo-check live <check> <query.lua> --mod flow-combinator`.
