#!/usr/bin/env python3
"""verdicts.py [run...] [--max-hours H]: every replayed run in the model beside the game's own report.

For each run with solves/<run>/flow_sim_replay_model.json (replay.py <run> --no-sim) and a finished game report
(solves/<run>/verify_report.json), runs the model over the run's warm-up and measure (at most H game hours, default
24) with that day's combinator programs, and prints: the game's verdict and target rate, the model's, and the
recipes whose measured crafts differ most. Run from the repository root."""
import glob, json, os, re, subprocess, sys
REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
os.chdir(REPO)
scratch = os.environ.get("FLOW_SIM_SCRATCH", "/tmp")
max_h = float(sys.argv[sys.argv.index("--max-hours") + 1]) if "--max-hours" in sys.argv else 24.0
runs = [a for a in sys.argv[1:] if not a.startswith("--") and not re.match(r"^[0-9.]+$", a)]
if not runs:
    runs = sorted(os.path.basename(os.path.dirname(p)) for p in glob.glob("solves/*/flow_sim_replay_model.json"))
def game_verdict(run):
    out = open(f"solves/{run}/verify.out").read() if os.path.exists(f"solves/{run}/verify.out") else ""
    v = "PASS" if re.search(r"^PASS", out, re.M) else ("FAIL" if re.search(r"^FAIL", out, re.M) else "?")
    rate = re.findall(r"total (\S+)\s+([0-9.]+)\s+planned\s+([0-9.]+)\s+([0-9.]+)%", out)
    return v, rate
for run in runs:
    model = f"solves/{run}/flow_sim_replay_model.json"
    rep = f"solves/{run}/verify_report.json"
    if not os.path.exists(model) or not os.path.exists(rep):
        print(f"{run}: no replay model or no game report"); continue
    m = json.load(open(model))
    hours = min(max_h, (m["warmup"] + m["measure"]) / 216000)
    progs = None
    for d in glob.glob(os.path.join(scratch, "replay_*")):
        pass
    # that day's programs: the worktree replay.py used (its commit is printed by replay; the newest worktree with
    # flow.lua that the run's start precedes is not tracked, so replay.py writes it next to the model)
    pf = f"solves/{run}/flow_sim_replay_programs.txt"
    if os.path.exists(pf):
        progs = open(pf).read().strip()
    args = ["tools/flow-sim/target/release/flow-sim", model, "--hours", f"{hours:.3f}", "--quiet", "--report", os.path.join(scratch, f"verdict_{run}.json")]
    if progs and os.path.exists(os.path.join(progs, "flow.lua")):
        args += ["--programs", progs]
    r = subprocess.run(args, capture_output=True, text=True)
    lines = r.stdout.strip().splitlines()
    sim_v = lines[-1].split()[-1] if lines else "?"
    sim_port = [l for l in lines if l.startswith("port ")]
    gv, grate = game_verdict(run)
    targets = m["params"].get("targets") or []
    grate = [x for x in grate if x[0] in targets]
    print(f"== {run}: game {gv} {' '.join(f'{a} {d}%' for a, b, c, d in grate)} | model {sim_v} {' '.join(p.split(':')[0][5:] + ' ' + p.split('(')[-1].rstrip(')') for p in sim_port)} ({hours:.1f} h)")
    if r.returncode:
        print("   ", r.stderr[-400:]); continue
    g = json.load(open(rep))
    gc = {}
    for x in g.get("machines", []):
        gc[x.get("recipe")] = gc.get(x.get("recipe"), 0) + (x.get("crafts") or 0)
    s = json.load(open(os.path.join(scratch, f"verdict_{run}.json")))
    sc = {x["recipe"]: x["crafts"] for x in s.get("recipes", [])}
    rows = []
    for k in set(gc) | set(sc):
        a, b = gc.get(k, 0), sc.get(k, 0)
        rows.append((abs(a - b) / max(1, a, b) * min(1, max(a, b) / 10), k, a, b))
    rows.sort(reverse=True)
    near = sum(1 for x in rows if x[0] < 0.3)
    print(f"   {near} of {len(rows)} recipes within 30%; most apart: " + ", ".join(f"{k} {a:.0f}/{b:.0f}" for d, k, a, b in rows[:6]))
