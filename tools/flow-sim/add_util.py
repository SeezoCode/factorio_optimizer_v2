#!/usr/bin/env python3
"""Give each flow cell of a flow-sim model export its machine's planned share of its speed (params.util).

The flow program's opt-in busy_free rule keeps a machine planned at that share of its speed or more on, asked or not;
it reads params.util, which the check's builder writes since 2026-12-03 (tools/factorio-verify/control.lua). This
adds it to an export made before then: util = planned crafts a second x recipe energy / (speed x (1 + productivity)).

Usage: add_util.py MODEL.json [MODEL.json ...] (rewritten in place).
"""
import json
import os
import sys


def add_util(path):
    m = json.load(open(path))
    ents = {e["id"]: e for e in m["entities"]}
    n = 0
    for e in m["entities"]:
        cid, r = e.get("cell"), e.get("recipe")
        cell = ents.get(cid) if cid is not None else None
        if not cell or not r or not e.get("speed") or "flow_cfg" not in cell:
            continue
        p = cell["flow_cfg"].get("params", {})
        crafts = p.get("crafts")
        energy = m["recipes"].get(r, {}).get("energy")
        if not crafts or not energy:
            continue
        p["util"] = crafts * energy / (e["speed"] * (1 + (e.get("productivity") or 0)))
        n += 1
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(m, f)
    os.replace(tmp, path)
    return n


if __name__ == "__main__":
    for path in sys.argv[1:]:
        print(f"{path}: util on {add_util(path)} cells")
