#!/usr/bin/env python3
"""mseries.py <run> <game recall file>: machine by machine, the simulator against a recorded game start.

The game's side: tools/factorio-verify/probes/recall_start.lua injected right after the build (a --speed 1 run),
read back with recall_get.lua into a file. The model: solves/<run>/flow_sim_model.json with --mseries 30. For each
machine: when its cell first decided "on" and its crafts at a few times, game against model; listed the machines that
part first (a gap of 2 crafts or more), with their recipe. Run from the repository root."""
import json, os, subprocess, sys
run, gfile = sys.argv[1], sys.argv[2]
model = f"solves/{run}/flow_sim_model.json"
m = json.load(open(model))
rec = {e["id"]: (e.get("recipe") or e.get("plan_recipe")) for e in m["entities"] if e.get("speed") is not None}
def parse(lines):
    out = []
    for l in lines:
        p = l.split()
        if not p or not p[0].isdigit():
            continue
        t = int(p[0]); d = {}
        for x in p[1:]:
            u, fin, st, on = x.split(":")
            d[int(u)] = (int(fin), st, on)
        out.append((t, d))
    return out
G = parse(open(gfile).read().splitlines())
rep = os.path.join(os.environ.get("FLOW_SIM_SCRATCH", "/tmp"), f"mseries_{run}.json")
subprocess.run(["tools/flow-sim/target/release/flow-sim", model, "--hours", "0.03", "--mseries", "30", "--quiet", "--report", rep], capture_output=True)
S = parse(json.load(open(rep))["mseries"])
st = {t: d for t, d in S}
def first_on(series, u):
    for t, d in series:
        if u in d and d[u][2] == "1":
            return t
    return None
rows = []
for u in G[0][1]:
    gt = [(t, d[u][0]) for t, d in G if u in d]
    sm = [(t, st[min(st, key=lambda x: abs(x - t))].get(u, (0,))[0]) for t, _ in gt] if st else []
    part = None
    for (t, a), (_, b) in zip(gt, sm):
        if abs(a - b) >= 2:
            part = (t, a, b); break
    rows.append((part[0] if part else 10**9, u, rec.get(u), first_on(G, u), first_on(S, u), part))
rows.sort()
print("first gap (tick)  machine  recipe  first on game/model  crafts game/model at the gap")
for t, u, r, ga, sa, part in rows[:40]:
    if part is None: break
    print(f"  {t:6d}  #{u}  {r:34s} on {ga}/{sa}  {part[1]}/{part[2]}")
print(sum(1 for x in rows if x[5] is None), "of", len(rows), "machines never 2 crafts apart over the record")
