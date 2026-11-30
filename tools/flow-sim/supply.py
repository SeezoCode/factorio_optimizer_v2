#!/usr/bin/env python3
"""supply.py: the planned supply of each item on each belt network of a built factory, against what its users there
plan to take (from an export's flow combinator settings, no simulation).

    python3 tools/flow-sim/supply.py solves/<run>/flow_sim_model.json [--min 0.2] [--item NAME]

Each maker's planned output of an item (crafts a second x amount x probability x (1 + productivity)) goes onto its
belts by the plan shares the check's builder set (o.share; an only output takes it all); each user's planned intake
of the item is split evenly over the channels it takes it from. A network whose supply falls short of its users'
intake by more than --min (default 20%) is listed: its users starve however well the factory runs. With the shares
balanced over all makers (control.lua share_flow), what is left is the layout's: a network only makers with too little
output reach. Networks with no maker are raw feeds or hand-overs (not listed).
"""
import argparse, collections, json, sys


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("model")
    ap.add_argument("--min", type=float, default=0.2)
    ap.add_argument("--item")
    a = ap.parse_args()
    m = json.load(open(a.model))
    E = {e["id"]: e for e in m["entities"]}
    R = m["recipes"]
    lst = lambda x: x if isinstance(x, list) else list(x.values())
    mach_of_cell = {e["cell"]: e for e in m["entities"] if e.get("cell")}
    supply = collections.defaultdict(float)   # (item key, channel) -> per second
    makers = collections.defaultdict(list)
    demand = collections.defaultdict(float)
    users = collections.defaultdict(list)
    for c in m["entities"]:
        cfg = c.get("flow_cfg")
        if not cfg or cfg.get("program") != "flow":
            continue
        p = cfg["params"]
        mach = mach_of_cell.get(c["id"])
        if not mach:
            continue
        crafts = p.get("crafts") or 0
        r = R.get(mach.get("recipe"))
        for q in p.get("prods", []):
            if q.get("listen") or q.get("catalyst"):
                continue
            k = q["k"]
            amt = 0
            for pr in lst(r["products"]) if r else []:
                if ("fluid/" if pr["type"] == "fluid" else "item/") + pr["name"] == k:
                    a_ = pr.get("amount")
                    if a_ is None:
                        a_ = (pr.get("amount_min", 0) + pr.get("amount_max", 0)) / 2
                    amt += a_ * (pr.get("probability") or 1)
            rate = crafts * amt * (1 + (mach.get("productivity") or 0))
            outs = [o for o in q["outs"] if o.get("ch")]
            shared = [o for o in outs if o.get("share") is not None]
            for o in outs:
                if shared:
                    s = o.get("share") or 0
                else:
                    s = 1.0 / len(outs)
                supply[(k, o["ch"])] += rate * s
                makers[(k, o["ch"])].append((mach["id"], mach.get("recipe"), round(s, 3)))
        for g in p.get("ings", []):
            chs = g.get("ch") or []
            if not chs or not g.get("take"):
                continue
            for ch in chs:
                demand[(g["k"], ch)] += g["take"] / len(chs)
                users[(g["k"], ch)].append((mach["id"], mach.get("recipe")))
    rows = []
    for key, d in demand.items():
        if key not in supply or d <= 0:
            continue
        if a.item and key[0].split("/", 1)[1] != a.item:
            continue
        s = supply[key]
        if s < d * (1 - a.min):
            rows.append((s / d, key, s, d))
    rows.sort()
    print(f"{len(rows)} networks short of their users' planned intake by more than {a.min:.0%}:")
    for ratio, (k, ch), s, d in rows:
        print(f"  {k:36} channel {ch:40} supply {s:9.4f}/s intake {d:9.4f}/s ({ratio:.0%})")
        print(f"      makers {makers[(k, ch)][:4]}  users {[u[1] for u in users[(k, ch)]][:6]}")


if __name__ == "__main__":
    try:
        main()
    except BrokenPipeError:
        pass
