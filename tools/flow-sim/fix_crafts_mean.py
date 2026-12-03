#!/usr/bin/env python3
"""Set each flow cell's planned crafts (params.crafts, params.util) to the mean of its recipe's machines in the plan.

tools/factory-flow/tag.py tagged a recipe's machines with the largest planned crafts among them (max) but their mean
intake. In a rebalanced plan whose machines of one recipe differ, the slower ones were told the faster one's rate:
chem's two fish breeders (0.0042 and 0.0293 crafts/s) were both told 0.0293, 175% of their real total, stood behind
all along and had their fish food filled at 159% of plan, whose skin and bones ran the fish renderer at its cap and
drained the fish loop. tag.py now writes the mean; this patches an export made before.

Usage: fix_crafts_mean.py MODEL.json PLAN.json (the plan the factory was built from: plan_rebalanced.json if there).
"""
import collections
import json
import os
import sys


def main(model_path, plan_path):
    m = json.load(open(model_path))
    plan = json.load(open(plan_path))
    tot, n = collections.defaultdict(float), collections.Counter()
    for pm in plan.get("machines", []):
        r = pm["recipe"].split("#")[0].split("@")[0]
        tot[r] += pm.get("crafts", 0.0)
        n[r] += 1
    mean = {r: tot[r] / n[r] for r in n}
    ents = {e["id"]: e for e in m["entities"]}
    changed = collections.Counter()
    for e in m["entities"]:
        cell = ents.get(e.get("cell")) if e.get("cell") is not None else None
        r = e.get("recipe")
        if not cell or not r or "flow_cfg" not in cell or r not in mean:
            continue
        p = cell["flow_cfg"].get("params", {})
        if not p.get("crafts") or abs(p["crafts"] - mean[r]) <= 1e-9 * max(1.0, mean[r]):
            continue
        old = p["crafts"]
        p["crafts"] = mean[r]
        if p.get("util") is not None:
            p["util"] = p["util"] * mean[r] / old
        changed[r] += 1
    tmp = model_path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(m, f)
    os.replace(tmp, model_path)
    for r, k in sorted(changed.items()):
        print(f"{r}: {k} cells to {mean[r]:.6g} crafts/s")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
