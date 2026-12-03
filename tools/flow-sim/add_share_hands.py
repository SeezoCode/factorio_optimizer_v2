#!/usr/bin/env python3
"""Give a flow-sim model export the share_hands shares (q.hshare, q.hamt) the check's builder writes since 2026-12-03.

With --circuit-set share_hands=true a maker's direct handover to machines beside it counts in its output shares:
q.hshare = what those machines plan to take / what it plans to make, and its belts' shares shrink by (1 - hshare).
An export made before then has belt shares among belts alone; this adds the handover to every product that has a
share group (two belts or more with counters). Products with one belt and a handover have no counter in such an
export and stay as they are. Run the model with --set share_hands=true to use them.

Usage: add_share_hands.py MODEL.json [MODEL.json ...] (rewritten in place).
"""
import json
import os
import sys

CRAFTERS = {"assembling-machine", "furnace", "rocket-silo"}


def add(path):
    m = json.load(open(path))
    ents = {e["id"]: e for e in m["entities"]}
    hands = {}
    for e in m["entities"]:
        if e["type"] == "inserter":
            a, b = ents.get(e.get("pickup")), ents.get(e.get("drop"))
            if a and b and a["type"] in CRAFTERS and b["type"] in CRAFTERS:
                hands.setdefault(a["id"], set()).add(b["id"])
    n = 0
    for e in m["entities"]:
        cell = ents.get(e.get("cell")) if e.get("cell") is not None else None
        fl = e.get("flow") or {}
        if not cell or "flow_cfg" not in cell or not fl.get("crafts") or e["id"] not in hands:
            continue
        rec = m["recipes"].get(e.get("recipe") or "", {})
        for q in cell["flow_cfg"].get("params", {}).get("prods", []):
            if not q["k"].startswith("item/"):
                continue
            item = q["k"][5:]
            grp = [o for o in q.get("outs", []) if o.get("share") is not None and o.get("cnt")]
            if len(grp) < 2:
                continue
            amt = sum(p.get("amount", (p.get("amount_min", 0) + p.get("amount_max", 0)) / 2) * p.get("probability", 1)
                      for p in rec.get("products", []) if p["name"] == item)
            h = sum((ents[u].get("flow") or {}).get("take", {}).get(item, 0) for u in hands[e["id"]])
            made = fl["crafts"] * amt
            if h <= 0 or made <= 0:
                continue
            f = min(h / made, 0.95)
            q["hshare"], q["hamt"] = f, amt
            for o in grp:
                o["share"] = o["share"] * (1 - f)
            n += 1
    tmp = path + ".tmp"
    with open(tmp, "w") as fh:
        json.dump(m, fh)
    os.replace(tmp, path)
    return n


if __name__ == "__main__":
    for p in sys.argv[1:]:
        print(f"{p}: share_hands on {add(p)} products")
