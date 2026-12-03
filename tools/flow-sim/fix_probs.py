#!/usr/bin/env python3
"""Give every product in a flow-sim model export its chance from the game's recipe data.

Factorio 2.0 gives a product's chance as independent_probability (and a shared_probability range); the exporter read
only the older field, probability, until 2026-12-03 03:36 UTC, so every export made before then took such a product as
given on every craft: chem's pu-238, 1 in 100 salt-solution crafts, came every craft, and the model made nuclear
samples the game could not.

The chances come from data/pyanodon.json (the planner's export of the game: its recipes list every product, in the
game's order). A product's chance is independent x (max - min). Products are matched by position, so a recipe that
gives the same item twice keeps each one's own chance (moondrop-seeds-mk02 gives 2 seeds for sure and 2 more at 0.5).
The first version of this script matched by name against a list of the products below 1 only, and gave both of those
the 0.5: patched models' farm loops (moondrop, fish, vrauks, ...) lost a third of their gain. This version rewrites
every product, so it also repairs a model the first version patched. recipe_probs.tsv (the game's own list of products
below 1) is kept as a cross-check.

Usage: fix_probs.py MODEL.json [MODEL.json ...] (rewritten in place).
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
DATA = os.path.join(HERE, "..", "..", "data", "pyanodon.json")


def chance(p):
    if p.get("probability") is not None:
        return p["probability"]
    s = p.get("shared_probability")
    return p.get("independent_probability", 1) * ((s["max"] - s["min"]) if s else 1)


def load_recipes(path=DATA):
    recs = json.load(open(path))["recipes"]
    if isinstance(recs, list):
        recs = {r["name"]: r for r in recs}
    return {n: [(p["name"], chance(p)) for p in r.get("products", [])] for n, r in recs.items()}


def fix(model_path, recipes):
    m = json.load(open(model_path))
    changed, unmatched = [], []
    for name, rec in m.get("recipes", {}).items():
        game = recipes.get(name)
        prods = rec.get("products", [])
        if game is None:
            continue
        if [n for n, _ in game] != [p["name"] for p in prods]:
            unmatched.append(name)
            continue
        for p, (_, c) in zip(prods, game):
            old = p.get("probability", 1)
            if abs(old - c) > 1e-12:
                if c >= 1:
                    p.pop("probability", None)
                else:
                    p["probability"] = c
                changed.append(f"{name}->{p['name']}:{old:g}->{c:g}")
    if changed:
        tmp = model_path + ".tmp"
        with open(tmp, "w") as f:
            json.dump(m, f)
        os.replace(tmp, model_path)
    return changed, unmatched


def main():
    recipes = load_recipes()
    verbose = "-v" in sys.argv
    for path in [a for a in sys.argv[1:] if a != "-v"]:
        changed, unmatched = fix(path, recipes)
        print(f"{path}: {len(changed)} products given their chance" + (f", {len(unmatched)} recipes unmatched: {unmatched[:5]}" if unmatched else ""))
        if verbose:
            for c in changed:
                print("   ", c)


if __name__ == "__main__":
    main()
