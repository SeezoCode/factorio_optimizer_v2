#!/usr/bin/env python3
"""Give the items of a flow-sim model export their fuel categories (items[].fuel_categories).

The exporter read Factorio 1.1's fuel_category, which 2.0 no longer has, so exports made before 2026-12-03 21:30 UTC
carry none, and the model put any fuel into any burner's fuel slot: chem's meat-to-phosphate atomizer burnt the meat
it works (a dingrit-food fuel) instead of coal, and the coal's ash, the planter box's supply, never came. The
categories come from data/pyanodon.json (the planner's export of the game).

Usage: add_fuel_cats.py MODEL.json [MODEL.json ...] (rewritten in place).
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
DATA = os.path.join(HERE, "..", "..", "data", "pyanodon.json")


def main():
    items = json.load(open(DATA))["items"]
    if isinstance(items, list):
        items = {i["name"]: i for i in items}
    for path in sys.argv[1:]:
        m = json.load(open(path))
        n = 0
        for name, it in m.get("items", {}).items():
            cs = (items.get(name) or {}).get("fuel_categories")
            if cs and it.get("fuel_categories") != cs:
                it["fuel_categories"] = cs
                n += 1
        tmp = path + ".tmp"
        with open(tmp, "w") as f:
            json.dump(m, f)
        os.replace(tmp, path)
        print(f"{path}: fuel categories on {n} items")


if __name__ == "__main__":
    main()
