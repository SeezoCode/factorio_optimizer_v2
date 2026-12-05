#!/usr/bin/env python3
"""Writes the campaign's builds page: tools/py-campaign/builds_page.html plus one data file per science.

    python3 tools/py-campaign/builds_page.py <out dir>

For each of the 11 sciences: the best solved layout (solves/<science>_<suffix>, newest suffix with a layout wins
unless BUILDS_SUFFIX is set), drawn from its blueprint (entities as compact rows), its blueprint string, and the
campaign's runs on it by help level (verdict, hours, pack crafts). Publish <out dir> as an artifact
(index.html + data/*.json + status.json).
"""
import hashlib, subprocess, json, os, re, shutil, sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
SCI = ["automation-science-pack", "py-science-pack-1", "logistic-science-pack", "military-science-pack",
       "py-science-pack-2", "chemical-science-pack", "py-science-pack-3", "production-science-pack",
       "py-science-pack-4", "utility-science-pack", "space-science-pack"]
LEVELS = ["L5", "L4", "L3s", "L2s", "L1s", "L3", "L2", "L1c", "L1", "L0"]


def category(name, ent):
    if "splitter" in name: return 3
    if "underground-belt" in name: return 2
    if "transport-belt" in name or name.endswith("-belt") or "loader" in name: return 1
    if "inserter" in name: return 4
    if "pipe" in name or name in ("pump", "offshore-pump") or "valve" in name or "tank" in name: return 5
    if "pole" in name or name == "substation" or "substation" in name: return 6
    if "combinator" in name or "chest" in name or "roboport" in name or "lamp" in name: return 7
    if ent and (ent.get("crafting_categories") or ent.get("type") in ("furnace", "assembling-machine", "rocket-silo", "mining-drill", "lab")):
        return 8
    return 9


def layout_dirs(s):
    """Every solved layout of a science (solves/<science>_<suffix>), oldest first."""
    cands = [d for d in os.listdir(os.path.join(ROOT, "solves")) if d.startswith(s + "_")
             and os.path.exists(os.path.join(ROOT, "solves", d, "best_blueprint.json"))]
    cands.sort(key=lambda d: os.path.getmtime(os.path.join(ROOT, "solves", d, "best_blueprint.json")))
    return cands


def layout_dir(s):
    c = layout_dirs(s)
    return c[-1] if c else None


LIVE = " ".join(l + " " for l in subprocess.run(["ps", "-eo", "args"], capture_output=True, text=True).stdout.splitlines() if "verify.py" in l)


def _bp_key(p):
    f = os.path.join(p, "best_output_string.txt")
    return hashlib.md5(open(f, "rb").read().strip()).hexdigest() if os.path.exists(f) else None


_LAYOUT_OF_BP = None


def layout_of_run(p):
    """The layout a run was checked on: the layout whose blueprint string the run's own copy matches (later runs sit in
    folders named for themselves, chem_g12w on chem_cx3, a copy of chemical-science-pack_m3), else the first word of
    its cmd.txt (a run whose blueprint got parts of its own, py1_L0b's self-exit)."""
    global _LAYOUT_OF_BP
    if _LAYOUT_OF_BP is None:
        _LAYOUT_OF_BP = {}
        for s in SCI:
            for d in layout_dirs(s):
                k = _bp_key(os.path.join(ROOT, "solves", d))
                if k: _LAYOUT_OF_BP.setdefault(k, d)
    k = _bp_key(p)
    if k in _LAYOUT_OF_BP:
        return _LAYOUT_OF_BP[k]
    words = open(os.path.join(p, "cmd.txt")).read().split()
    return words[0] if words else None


def runs_for(layout):
    out = {}
    for d in sorted(os.listdir(os.path.join(ROOT, "solves"))):
        p = os.path.join(ROOT, "solves", d)
        if not os.path.exists(os.path.join(p, "cmd.txt")) or not os.path.exists(os.path.join(p, "level.txt")):
            continue
        if layout_of_run(p) != layout:
            continue
        lvl = open(os.path.join(p, "level.txt")).read().strip()
        txt = open(os.path.join(p, "verify.out")).read() if os.path.exists(os.path.join(p, "verify.out")) else ""
        verdict = "pass" if re.search(r"^PASS", txt, re.M) else "fail" if re.search(r"^FAIL", txt, re.M) else "running"
        # (A run stopped by hand has no verdict line: running only while its check still runs.)
        if verdict == "running" and ("solves/" + d + " ") not in LIVE:
            verdict = "fail"
        prog = re.findall(r"(warmup|measure): (\d+) of (\d+) game seconds", txt)
        hours = 0.0
        if prog:
            hours = int(prog[-1][1]) / 3600  # game seconds since the start, warm-up included
        full = re.search(r"running ([\d.]+) s warm-up \+ ([\d.]+) s measuring", txt)
        if full and re.search(r"^(PASS|FAIL)", txt, re.M):
            hours = (float(full.group(1)) + float(full.group(2))) / 3600  # a checked run: its whole length
        # (A warm-up of 2 h or less is the fair set's; py2_g13a passed L1c on 3 h before py2_g13b on 2 h.)
        fair = not full or float(full.group(1)) <= 7200
        rate = re.search(r"total " + re.escape(layout.rsplit("_", 1)[0]) + r"\s+([\d.]+)\s+planned\s+([\d.]+)\s+([\d.]+)%", txt)
        r = {"run": d, "verdict": verdict, "hours": round(hours, 1), "pct": float(rate.group(3)) if rate else None,
             "checked": bool(re.search(r"^(PASS|FAIL)", txt, re.M)), "fair": fair}
        prev = out.get(lvl)
        # a level's shown run: a pass beats a running run beats a fail; within those, the fair warm-up, then the longest
        rank = {"pass": 2, "running": 1, "fail": 0}
        if prev is None or (rank[r["verdict"]], r["fair"], r["hours"]) > (rank[prev["verdict"]], prev.get("fair", True), prev["hours"]):
            out[lvl] = r
    return out


def main():
    dst = sys.argv[1]
    os.makedirs(os.path.join(dst, "data"), exist_ok=True)
    data = json.load(open(os.path.join(ROOT, "data", "pyanodon.json")))
    ents = data["entities"]
    status = []
    for s in SCI:
        row = {"science": s, "name": data["items"].get(s, {}).get("translated_name", s), "layouts": []}
        for d in layout_dirs(s):
            p = os.path.join(ROOT, "solves", d)
            bp = json.load(open(os.path.join(p, "best_blueprint.json")))["blueprint"]
            names, recipes, rows = [], [], []
            for e in bp["entities"]:
                n = e["name"]
                ent = ents.get(n, {})
                w, h = ent.get("width", 1), ent.get("height", 1)
                dr = e.get("direction", 0)
                if dr in (4, 12):
                    w, h = h, w
                if n not in names: names.append(n)
                rc = e.get("recipe", "")
                if rc and rc not in recipes: recipes.append(rc)
                x, y = e["position"]["x"] - w / 2, e["position"]["y"] - h / 2
                rows.append([category(n, ent), round(x, 1), round(y, 1), w, h, dr // 4, names.index(n), recipes.index(rc) if rc else -1])
            plan = json.load(open(os.path.join(p, "plan.json")))
            bstr = open(os.path.join(p, "best_output_string.txt")).read().strip()
            xs = [r[1] for r in rows] + [r[1] + r[3] for r in rows]
            ys = [r[2] for r in rows] + [r[2] + r[4] for r in rows]
            # (The player's blueprint with the parts its fairest pass needs: player_L0_blueprint.txt, the plain blueprint
            # with what L0 needs wired in (Py science 1: the moss farm's self-exit), else player_L1_blueprint.txt.)
            pl, plv = None, None
            for v in ("L0", "L1"):
                if os.path.exists(os.path.join(p, f"player_{v}_blueprint.txt")):
                    pl, plv = os.path.join(p, f"player_{v}_blueprint.txt"), v
                    break
            bl1 = open(pl).read().strip() if pl else None
            json.dump({"names": names, "recipes": recipes, "e": rows, "bp": bstr, "bp_l1": bl1, "bp_level": plv}, open(os.path.join(dst, "data", d + ".json"), "w"), separators=(",", ":"))
            job = json.load(open(os.path.join(ROOT, "solves", "jobs", d + ".json"))) if os.path.exists(os.path.join(ROOT, "solves", "jobs", d + ".json")) else {}
            kind = "belts, local sinks" if (job.get("blocks") or {}).get("local_sinks") else "belts"
            row["layouts"].append({"layout": d, "kind": kind, "machines": len(plan["machines"]), "entities": len(rows),
                                   "w": round(max(xs) - min(xs)), "h": round(max(ys) - min(ys)), "margin": plan.get("margin"), "runs": runs_for(d),
                                   "l1": pl is not None})
        # the board shows, per level, the best run over all layouts
        rank = {"pass": 2, "running": 1, "fail": 0}
        best = {}
        for L in row["layouts"]:
            for lvl, r in L["runs"].items():
                r = dict(r, layout=L["layout"], kind=L["kind"])
                if lvl not in best or (rank[r["verdict"]], r.get("fair", True), r["hours"]) > (rank[best[lvl]["verdict"]], best[lvl].get("fair", True), best[lvl]["hours"]):
                    best[lvl] = r
        row["runs"] = best
        status.append(row)
    json.dump({"levels": LEVELS, "sciences": status}, open(os.path.join(dst, "status.json"), "w"), indent=1)
    shutil.copy(os.path.join(os.path.dirname(__file__), "builds_page.html"), os.path.join(dst, "index.html"))
    print("wrote", dst, [L["layout"] for r in status for L in r["layouts"]])


if __name__ == "__main__":
    main()
