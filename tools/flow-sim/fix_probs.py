#!/usr/bin/env python3
"""Put the products' chances into a flow-sim model export made before 2026-12-03.

Factorio 2.0 gives a product's chance as independent_probability (and a shared_probability range); the exporter read
only the older field, probability, so every export took such a product as given on every craft: chem's pu-238, 1 in
100 salt-solution crafts, came every craft, and the model made nuclear samples the game could not.

recipe_probs.tsv (next to this script) lists every recipe product with a chance below 1 in the game:
recipe, product, independent_probability, shared range min-max, probability. Its chance is
independent x (max - min). Usage: fix_probs.py MODEL.json [MODEL.json ...] (rewritten in place).
"""
import json
import os
import sys


def load_probs(path):
    probs = {}
    for line in open(path):
        parts = line.rstrip("\n").split("\t")
        if len(parts) < 5:
            continue
        recipe, product, ip, sp, p = parts
        if p != "nil":
            chance = float(p)
        else:
            chance = float(ip) if ip != "nil" else 1.0
            if sp != "-":
                lo, hi = (float(x) for x in sp.split("-"))
                chance *= hi - lo
        probs.setdefault((recipe, product), []).append(chance)
    return probs


def fix(model_path, probs):
    m = json.load(open(model_path))
    changed = []
    for name, rec in m.get("recipes", {}).items():
        seen = {}
        for p in rec.get("products", []):
            i = seen.get(p["name"], 0)
            seen[p["name"]] = i + 1
            chances = probs.get((name, p["name"]))
            if not chances:
                continue
            chance = chances[min(i, len(chances) - 1)]
            if chance < 1 and abs(p.get("probability", 1) - chance) > 1e-12:
                p["probability"] = chance
                changed.append(f"{name}->{p['name']}@{chance:g}")
    if changed:
        tmp = model_path + ".tmp"
        with open(tmp, "w") as f:
            json.dump(m, f)
        os.replace(tmp, model_path)
    return changed


def main():
    probs = load_probs(os.path.join(os.path.dirname(os.path.abspath(__file__)), "recipe_probs.tsv"))
    for path in sys.argv[1:]:
        changed = fix(path, probs)
        print(f"{path}: {len(changed)} products given their chance")


if __name__ == "__main__":
    main()
