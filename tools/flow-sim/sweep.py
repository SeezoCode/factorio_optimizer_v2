#!/usr/bin/env python3
"""sweep.py: rule variants of the flow program against several models and seeds, in the simulator.

    python3 tools/flow-sim/sweep.py --models logi_x3:3,chem_s1:4,py2_s1:8 --seeds 1,2,3 [--jobs 2] \
        --variant base --variant 'quiet:p.loop_quiet == true=>p.loop_quiet ~= false' [--out file.json]

A variant is `name` (the programs as they are) or `name:old=>new[;;old=>new...]`: literal replacements in
tools/flow-combinator/programs/flow.lua (each `old` must occur). Each model `run:hours` is solves/<run>/
flow_sim_model.json run that many game hours. Prints per variant and model the verdicts, the port's share of plan
per seed and their mean, and the pack crafts by hour; with --out, all of it as JSON.

Why: one run of a big looped factory is luck in part (which inserter swings first, random products); a rule change
is worth keeping when it helps over several seeds without hurting the factories that pass.
"""
import argparse, concurrent.futures as cf, json, os, re, shutil, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SIM = os.path.join(ROOT, "tools/flow-sim/target/release/flow-sim")
PROGS = os.path.join(ROOT, "tools/flow-combinator/programs")


def make_variant(spec, base_dir, progs=None):
    """(name, programs dir, settings): `name:old=>new;;...` replaces text in flow.lua; `name:k=v,k=v` passes the
    settings to every flow cell (the sim's --set, the check's --circuit-set), the programs as they are. A tail
    `@--flag @--flag` passes model flags (e.g. `name:k=v@--loop-belts`, `name@--loop-belts`)."""
    spec, *flags = spec.split("@")
    flags = [f.strip() for f in flags if f.strip()]
    name, _, reps = spec.partition(":")
    d = os.path.join(base_dir, name)
    shutil.copytree(progs or PROGS, d)
    if reps and "=>" not in reps and "=" in reps:
        return name, (d, reps, flags)
    if reps:
        p = os.path.join(d, "flow.lua")
        s = open(p).read()
        for r in reps.split(";;"):
            old, _, new = r.partition("=>")
            if old not in s:
                sys.exit(f"variant {name}: not found in flow.lua: {old!r}")
            s = s.replace(old, new)
        open(p, "w").write(s)
    return name, (d, "", flags)


# (A run's wall-clock limit: game hours x 3600 / LIMIT_SPEED seconds, 15 minutes at least. Runs go 25-115x real
# time; some rule variants put the model into a state where it crawls, and two such runs held Mac cores for 5 hours.)
LIMIT_SPEED = 12.0


NATIVE = False


def run_one(variant, vdir, run, hours, seed):
    vdir, sets, flags = vdir
    model = os.path.join(ROOT, "solves", run, "flow_sim_model.json")
    cmd = [SIM, model, "--hours", str(hours), "--quiet", "--programs", vdir, "--seed", str(seed)] + flags
    if sets:
        cmd += ["--set", sets]
    if NATIVE:
        cmd += ["--native"]
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=max(900.0, hours * 3600 / LIMIT_SPEED)).stdout
    except subprocess.TimeoutExpired:
        return {"variant": variant, "run": run, "hours": hours, "seed": seed, "by_hour": [], "pct": None, "verdict": "TIMEOUT"}
    m = re.search(r"pack crafts by game hour: \[([^\]]*)\]", out)
    hours_l = [int(x) for x in m.group(1).split(",")] if m and m.group(1).strip() else []
    m = re.search(r"planned \(([\d.]+)%\)", out)
    pct = float(m.group(1)) if m else None
    verdict = "PASS" if re.search(r"real time\); PASS", out) else ("FAIL" if "FAIL" in out else "?")
    return {"variant": variant, "run": run, "hours": hours, "seed": seed, "by_hour": hours_l, "pct": pct, "verdict": verdict}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--models", required=True)
    ap.add_argument("--seeds", default="1,2,3")
    ap.add_argument("--variant", action="append", default=[])
    ap.add_argument("--jobs", type=int, default=2)
    ap.add_argument("--out")
    ap.add_argument("--native", action="store_true", help="the flow program in Rust (the sim's --native: same runs, faster)")
    ap.add_argument("--progs", help="the programs to vary (default tools/flow-combinator/programs)")
    ap.add_argument("--limit-speed", type=float, default=LIMIT_SPEED,
                    help="kill a run slower than this many times real time (default %(default)s)")
    a = ap.parse_args()
    globals()["LIMIT_SPEED"] = a.limit_speed
    globals()["NATIVE"] = a.native
    models = [(x.split(":")[0], float(x.split(":")[1])) for x in a.models.split(",")]
    seeds = [int(x) for x in a.seeds.split(",")]
    tmp = tempfile.mkdtemp(prefix="sweep_", dir=os.environ.get("FLOW_SIM_SCRATCH"))
    variants = [make_variant(v, tmp, a.progs) for v in (a.variant or ["base"])]
    jobs = [(vn, vd, r, h, s) for vn, vd in variants for r, h in models for s in seeds]
    res = []
    with cf.ThreadPoolExecutor(a.jobs) as ex:
        for r in ex.map(lambda j: run_one(*j), jobs):
            res.append(r)
            print(f"  {r['variant']:12} {r['run']:10} seed {r['seed']}: {r['verdict']} {r['pct']}% {r['by_hour']}", flush=True)
    print()
    print(f"{'variant':12} {'model':10} {'pass':>5} {'mean %':>7}  per seed")
    for vn, _ in variants:
        for run, _ in models:
            rs = [r for r in res if r["variant"] == vn and r["run"] == run]
            pcts = [r["pct"] for r in rs if r["pct"] is not None]
            mean = sum(pcts) / len(pcts) if pcts else float("nan")
            print(f"{vn:12} {run:10} {sum(r['verdict'] == 'PASS' for r in rs):>2}/{len(rs):<2} {mean:7.1f}  "
                  + "  ".join(f"{r['pct']}" for r in rs))
    if a.out:
        json.dump(res, open(a.out, "w"), indent=1)
    shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
