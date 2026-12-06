#!/usr/bin/env python3
"""Golden files for crates/fo-check, from the Python version of the in-game check (tools/factorio-verify/verify.py,
tools/py-campaign/launch.py, tools/factory-flow/tag.py). No game is started.

    python3 tests/golden/check/dump.py [params] [judge] [tag] [analysis] [probes]    (all five without arguments)

params    verify.py's own main() with run_game replaced: the params table it would send to the game, the lines it
          prints on the way, the mods it enables and the blueprint it would build (decoded, as a hash), for every run
          folder at every level of launch.py and with a few sets of loose options -> params_<run>.json.gz
judge     verify.py's main() with run_game handing back a saved report (solves/*/verify_report.json, and the reports
          in runs/): the verdict as it prints it -> judge.json.gz
tag       tag.py's main() on the run folders, with and without --built -> tag.json.gz
analysis  the analysis scripts beside verify.py (shortfall.py, stall.py, why.py, pipes.py, starve.py, chains.py,
          nets.py) on the reports in analysis/ (the game check of runs/t3 and runs/van_chem with --dump) ->
          analysis.json.gz
probes    the probe scripts that read a running check (probes/peek2.py, chainlive.py, item.py, sum.py, sa.py) on
          hand-made replies given instead of asked from the game, with those replies -> probes.json.gz

Run folders: the small vanilla ones in runs/ (committed) and Pyanodon factories in solves/ (local only: missing ones are
skipped, and so are their cases in the Rust tests). Paths in the output are written as <RUN> (the run folder), <REPO>
and <TMP> (the scratch folder). Python's set order follows string hashes, so this runs with PYTHONHASHSEED=0.
"""
import contextlib
import copy
import gzip
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile

if os.environ.get("PYTHONHASHSEED") != "0":
    os.environ["PYTHONHASHSEED"] = "0"
    os.execv(sys.executable, [sys.executable] + sys.argv)

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
os.environ.setdefault("FACTORIO", "/opt/factorio/bin/x64/factorio")
os.environ.setdefault("FACTORIO_USER_DIR", "/opt/factorio-user")
sys.path.insert(0, os.path.join(REPO, "tools", "factorio-verify"))
sys.path.insert(0, os.path.join(REPO, "tools", "py-campaign"))
import verify  # noqa: E402
import launch  # noqa: E402

sys.path.insert(0, os.path.join(REPO, "tools", "factory-flow"))
import tag as flow_tag  # noqa: E402

SOLVES = os.environ.get("FO_SOLVES", os.path.join(REPO, "solves"))

# (name, folder, layout): vanilla one-boxes, a Space Age one-box, a vanilla factory of blocks, a Rust run folder, and
# Pyanodon one-boxes and factories.
RUNS = [
    ("van_rg", os.path.join(HERE, "runs", "van_rg"), "kotlin"),
    ("van_chem", os.path.join(HERE, "runs", "van_chem"), "kotlin"),
    ("sa_metal", os.path.join(HERE, "runs", "sa_metal"), "kotlin"),
    ("van_t3", os.path.join(HERE, "runs", "van_t3"), "kotlin"),
    ("rs_rg", os.path.join(HERE, "runs", "rs_rg"), "rust"),
    ("auto_L0", os.path.join(SOLVES, "auto_L0"), "kotlin"),
    ("mil_L0", os.path.join(SOLVES, "mil_L0"), "kotlin"),
    ("py1_L1c", os.path.join(SOLVES, "py1_L1c"), "kotlin"),
    ("chem_L1", os.path.join(SOLVES, "chem_L1"), "kotlin"),
    ("logi_L2", os.path.join(SOLVES, "logi_L2"), "kotlin"),
    ("py2_g13b", os.path.join(SOLVES, "py2_g13b"), "kotlin"),
]

# Loose option sets (paths: <METER> is a meter caps file written for the run, <TMP> the scratch folder, <BUILT> the
# run's built copy in built/, when there is one).
LOOSE = {
    "A": "--input-cap 1.5 --dump --provider-level 2 --overflow-last --void-wait 10 --pull-ahead 2 --quota-factor 1.4 "
         "--robot logistic-robot --requester-demand --virtual-pumps --request-need --request-trip 2 --vb-share small "
         "--provider-slots 3 --no-quotas --fluid-gates --overflow-keep 0.7 --dead-end --self-exit-built --relief-demand "
         "--relief-built --relief-gate --debug-at 1,2 --debug-at 3,4 --real-voids --seed-budget 2 --seed-kit 3 "
         "--export-built <TMP>/built.txt --bootstrap --belt-hold --governor",
    "B": "--flow --side-cap --rate-cap 2 --relief-main --duty 1.5 --meter 1.1 --meter-fill 2:1 --meter-bucket 120 "
         "--cap-slow --cap-fill",
    "C": "--meter 1 --meter-start --meter-start-depth 2 --meter-start-factor 1.5 --vb-buffer 600 --virtual-bots "
         "--vb-stock 3 --vb-fluids",
    "D": "--feed-short plan --feed-items iron-plate,copper-plate --feed-stop 600 --prime-full --seed-add water,steam#165 "
         "--seed-stop 100 --seed-through",
    "E": "--flow --loop-first 900 --loop-tight --loop-deep 7 --loop-budget --loop-fluids --loop-strict --loop-quota "
         "--loop-valves --loop-port-catalyst --quota-fluid-net --reserve-gate-near --reserve-all --reserve-items "
         "--cap-fill-max 3 --exit-catalyst-all --relief-exits --exit-catalyst --carrier-kit run --kit-after 60",
    "F": "--flow-mod --mod-defaults --pull-ahead 2 --pull-stock 3 --quota-window 600 --quota-factor 1.3 --side-cap 1.4 "
         "--rate-cap 2 --reserve-built 5",
    "G": "--circuit --uncapped --pull --export-model <TMP>/model.json --circuit-set rate_cap=1.5,stock=2,fill=true",
    "H": "--meter-file <METER> --meter-start --vb-buffer 300 --side-cap 1.2 --void-full --prime-all",
    "I": "--flow --no-pull --out-share 1.3 --out-share-mode strict --loop-first --reserve --reserve-self --pull-built "
         "--quota-window 900 --uncapped --timeout 900 --speed 64 --tolerance 0.1",
    "J": "--flow-mod --mod-defaults --bootstrap --carrier-kit --kit-after 30 --seed-kit 2",
    "K": "--flow-mod --with-built <BUILT> --bootstrap",
    "err_with_built": "--flow-mod --with-built <BUILT> --relief-exits --real-voids",
    "err_circuit_mod": "--circuit --flow-mod",
    "err_mod_flow": "--flow-mod --flow",
    "err_choice": "--feed-short nothing",
}


def present(folder, layout):
    """Is the run folder there (with its test copy and plan)?"""
    sub = "emit/" if layout == "rust" else ""
    plan = "plan/plan.json" if layout == "rust" else "plan.json"
    return all(os.path.exists(os.path.join(folder, f)) for f in (sub + "test_output_string.txt", plan))


def kotlin_copy(name, folder, layout, tmp):
    """A copy of the run's files in the Kotlin layout (what verify.py and tag.py read), under tmp."""
    out = os.path.join(tmp, name)
    if os.path.exists(out):
        shutil.rmtree(out)
    os.makedirs(os.path.join(out, "resume"))
    if layout == "rust":
        pairs = [("emit/test_output_string.txt", "test_output_string.txt"),
                 ("emit/best_output_string.txt", "best_output_string.txt"),
                 ("job.json", "resume/job.json"), ("emit/ports.json", "ports.json"), ("plan/plan.json", "plan.json"),
                 ("split/plan_rebalanced.json", "plan_rebalanced.json")]
    else:
        pairs = [(f, f) for f in ("test_output_string.txt", "best_output_string.txt", "resume/job.json", "ports.json",
                                  "plan.json", "plan_rebalanced.json")]
    for a, b in pairs:
        if os.path.exists(os.path.join(folder, a)):
            shutil.copy(os.path.join(folder, a), os.path.join(out, b))
    return out


def meter_caps(folder, layout, path):
    """A meter caps file for --meter-file: a margin of 1.1 on every machine (none on every seventh), the plan's seeds
    exempt."""
    plan_file = os.path.join(folder, "plan/plan.json") if layout == "rust" else verify.built_plan_path(folder)
    plan = json.load(open(plan_file))
    n = len(plan.get("machines", []))
    caps = {"ratio": [0.0 if i % 7 == 3 else 1.1 for i in range(n)], "exempt": sorted(plan.get("seeds", []))[:3]}
    with open(path, "w") as f:
        json.dump(caps, f)


class Launched(Exception):
    pass


def run_main(argv, fake):
    """verify.main() with sys.argv = argv and run_game = fake: (printed text, exit code or message)."""
    old_argv, old_run = sys.argv, verify.run_game
    sys.argv, verify.run_game = argv, fake
    buf, err = io.StringIO(), io.StringIO()
    code = None
    try:
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(err):
            verify.main()
    except Launched:
        pass
    except SystemExit as e:
        code = e.code if e.code is not None else 0
        if isinstance(code, int) and code == 2:
            code = "argparse: " + err.getvalue().strip().splitlines()[-1]
    finally:
        sys.argv, verify.run_game = old_argv, old_run
    return buf.getvalue(), code


def bp_hash(bp):
    return hashlib.sha256(json.dumps(flow_tag.decode(bp), separators=(",", ":")).encode()).hexdigest()


def normalize(obj, run, tmp):
    text = json.dumps(obj)
    for path, tag in ((run, "<RUN>"), (tmp, "<TMP>"), (REPO, "<REPO>")):
        text = text.replace(json.dumps(path)[1:-1], tag)
    return json.loads(text)


def dump_params(tmp):
    levels = [k for k in launch.LEVELS]
    for name, folder, layout in RUNS:
        if not present(folder, layout):
            print(f"params: {name} skipped ({folder} is missing)")
            continue
        run = kotlin_copy(name, folder, layout, tmp)
        meter = os.path.join(tmp, f"meter_{name}.json")
        meter_caps(folder, layout, meter)
        test_copy = open(os.path.join(run, "test_output_string.txt")).read().strip()
        cases = [(lv, launch.flags_for(lv, [])) for lv in levels]
        built = os.path.join(HERE, "built", f"{name}.txt")
        cases += [(k, v.replace("<METER>", meter).replace("<TMP>", tmp).replace("<BUILT>", built).split())
                  for k, v in LOOSE.items() if "<BUILT>" not in v or os.path.exists(built)]
        cases.append(("bare", []))
        out = []
        for case, flags in cases:
            got = {}

            def fake(args, bp, params, enabled, have):
                got.update(bp=bp, params=params, enabled=enabled)
                raise Launched

            text, code = run_main(["verify.py", run] + flags, fake)
            entry = {"case": case, "flags": flags, "lines": text.splitlines(), "error": None, "params": None,
                     "mods": None, "bp": None}
            if code is not None:
                entry["error"] = code if isinstance(code, str) else f"exit {code}"
            else:
                entry["params"] = got["params"]
                entry["mods"] = got["enabled"]
                if got["bp"] != test_copy:
                    entry["bp"] = bp_hash(got["bp"])
            out.append(normalize(entry, run, tmp))
        # Big values (the same in most cases) are kept once: {"$ref": id} in a case's params, the value in "values".
        values = {}
        for entry in out:
            for k, v in (entry["params"] or {}).items():
                text = json.dumps(v, sort_keys=True)
                if len(text) > 400:
                    ref = k + ":" + hashlib.sha256(text.encode()).hexdigest()[:16]
                    values.setdefault(ref, v)
                    entry["params"][k] = {"$ref": ref}
        # The meter caps file goes with the goldens (the Rust test writes it again).
        res = {"run": name, "layout": layout, "meter_caps": json.load(open(meter)), "values": values, "cases": out}
        with gzip.open(os.path.join(HERE, f"params_{name}.json.gz"), "wt") as f:
            json.dump(res, f, indent=0)
        print(f"params: {name}: {len(out)} cases, {sum(1 for c in out if c['error'])} errors")


def judge_targets():
    """Saved reports: (name, run folder, flags) for every solves/* with verify_report.json and cmd.txt, and the runs/
    folders with a report (the end-to-end checks)."""
    found = []
    if os.path.isdir(SOLVES):
        for d in sorted(os.listdir(SOLVES)):
            folder = os.path.join(SOLVES, d)
            rep, cmd = os.path.join(folder, "verify_report.json"), os.path.join(folder, "cmd.txt")
            if os.path.exists(rep) and os.path.exists(cmd):
                found.append((d, folder, "kotlin", judge_flags(open(cmd).read().split()), rep))
    for d in sorted(os.listdir(os.path.join(HERE, "runs"))):
        folder = os.path.join(HERE, "runs", d)
        rep = os.path.join(folder, "verify_report.json")
        if os.path.exists(rep):
            cmd = os.path.join(folder, "cmd.txt")
            flags = judge_flags(open(cmd).read().split()) if os.path.exists(cmd) else []
            found.append((d, folder, "rust" if os.path.exists(os.path.join(folder, "job.json")) else "kotlin", flags,
                          rep))
    return found


def judge_flags(tokens):
    """The options judging reads (--uncapped, --tolerance, --machines, --belts), out of a run's cmd.txt (whose other
    options, and notes, do not change the verdict)."""
    out = []
    for i, t in enumerate(tokens):
        if t in ("--uncapped", "--machines"):
            out.append(t)
        elif t in ("--tolerance", "--belts") and i + 1 < len(tokens):
            out += [t, tokens[i + 1]]
    return out


def dump_judge(tmp):
    out = []
    for name, folder, layout, flags, rep in judge_targets():
        run = kotlin_copy("judge_" + name, folder, layout, tmp)
        saved = json.load(open(rep))
        marker = "\x00judge\x00"

        def fake(args, bp, params, enabled, have):
            print(marker)
            return copy.deepcopy(saved)

        text, code = run_main(["verify.py", run] + flags, fake)
        if marker not in text:
            print(f"judge: {name} skipped: {code}")
            continue
        verdict = text.split(marker + "\n", 1)[1]
        out.append(normalize({"name": name, "flags": flags, "text": verdict, "passed": code is None}, run, tmp))
    with gzip.open(os.path.join(HERE, "judge.json.gz"), "wt") as f:
        json.dump(out, f, indent=0)
    print(f"judge: {len(out)} reports, {sum(1 for o in out if o['passed'])} pass")


def tag_cases():
    """(case, run name, run folder, layout, built copy or None, extra flags)"""
    cases = []
    for name, folder, layout in RUNS:
        if not present(folder, layout):
            continue
        built = os.path.join(HERE, "built", f"{name}.txt")
        cases.append((name, name, folder, layout, None, []))
        cases.append((name + "_deep", name, folder, layout, None, ["--loop-deep", "6"]))
        if name.startswith("van") or name.startswith("sa") or name.startswith("rs"):
            cases.append((name + "_recipes", name, folder, layout, None,
                          ["--recipes", "src/main/resources/recipes.json"]))
        if os.path.exists(built):
            cases.append((name + "_built", name, folder, layout, built, []))
            cases.append((name + "_merge", name, folder, layout, built, ["--merge-only"]))
            cases.append((name + "_test_built", name, folder, layout, built, ["--blueprint", "test_output_string.txt"]))
    return cases


def dump_tag(tmp):
    out = []
    cwd = os.getcwd()
    os.chdir(REPO)
    try:
        for case, name, folder, layout, built, extra in tag_cases():
            run = kotlin_copy("tagrun_" + case, folder, layout, tmp)
            job = os.path.join(run, "resume", "job.json")
            dest = os.path.join(tmp, f"tag_{case}.txt")
            argv = ["tag.py", run, "--job", job, "-o", dest] + extra + (["--built", built] if built else [])
            old = sys.argv
            sys.argv = argv
            buf = io.StringIO()
            error = None
            try:
                with contextlib.redirect_stdout(buf):
                    flow_tag.main()
            except (Exception, SystemExit) as e:  # noqa: BLE001
                error = f"{type(e).__name__}: {e}"
            finally:
                sys.argv = old
            entry = {"case": case, "run": name, "layout": layout, "flags": extra, "built": built,
                     "lines": buf.getvalue().splitlines(), "error": error, "bp": None, "tags": None}
            if error is None:
                obj = flow_tag.decode(open(dest).read())
                entry["bp"] = hashlib.sha256(json.dumps(obj, separators=(",", ":")).encode()).hexdigest()
                ents = obj["blueprint"]["entities"]
                entry["tags"] = [[e["entity_number"], e["name"], e.get("tags")] for e in ents if e.get("tags")]
                entry["entities"] = len(ents)
                entry["wires"] = len(obj["blueprint"].get("wires", []))
            out.append(normalize(entry, run, tmp))
    finally:
        os.chdir(cwd)
    with gzip.open(os.path.join(HERE, "tag.json.gz"), "wt") as f:
        json.dump(out, f, indent=0)
    print(f"tag: {len(out)} cases, {sum(1 for o in out if o['error'])} errors")


# The reports of analysis/: the game check (fo-check <run> --dump --warmup 120 --measure 300, Factorio 2.1) of these
# committed run folders, so the belt, inserter and pipe dumps are there. t3 passes; van_chem's packs come out at none
# (its advanced circuits starve), which gives the tools something to find.
ANALYSIS = [("t3", "rust"), ("van_chem", "kotlin")]


def analysis_cases(report, recipes):
    """Each tool on the report: why on every recipe it runs, and chains, nets, starve and shortfall on every item its
    machines hold or their recipes use."""
    items, used = set(), []
    for m in report["machines"]:
        items.update((m.get("input") or {}).keys())
        items.update((m.get("output") or {}).keys())
        r = recipes.get(m["recipe"].split("#")[0].split("@")[0], {})
        items.update(i["name"] for i in r.get("ingredients", []) + r.get("products", []) if i.get("type", "item") == "item")
        if m["recipe"] not in used:
            used.append(m["recipe"])
    cases = [["shortfall"], ["stall"], ["pipes"], ["starve"], ["starve", "--slow"], ["starve", "--slow", "--share", "0.5"]]
    cases += [["why", r] for r in used]
    for it in sorted(items):
        cases += [["chains", it], ["chains", it, "--all"], ["nets", it], ["starve", "--item", it], ["shortfall", it]]
    return cases


def dump_analysis(tmp):
    """The analysis scripts on each report of analysis/, in a folder laid out as verify.py's out folder (the report, the
    built plan as plan.json, resume/job.json), with the base game's data: their output, exit code and last error line.
    The case's arguments are fo-check's (shortfall takes the targets from the folder's job there)."""
    recipes_file = os.path.join(REPO, "src", "main", "resources", "recipes.json")
    recipes = json.load(open(recipes_file))["recipes"]
    out = []
    for name, layout in ANALYSIS:
        run = os.path.join(HERE, "runs", name)
        d = os.path.join(tmp, "analysis", name)
        os.makedirs(os.path.join(d, "resume"))
        with gzip.open(os.path.join(HERE, "analysis", name + "_report.json.gz"), "rt") as f:
            report = json.load(f)
        with open(os.path.join(d, "verify_report.json"), "w") as f:
            json.dump(report, f)
        shutil.copy(os.path.join(run, "plan", "plan.json") if layout == "rust" else os.path.join(run, "plan.json"),
                    os.path.join(d, "plan.json"))
        job = os.path.join(run, "job.json") if layout == "rust" else os.path.join(run, "resume", "job.json")
        shutil.copy(job, os.path.join(d, "resume", "job.json"))
        for case in analysis_cases(report, recipes):
            tool, args = case[0], case[1:]
            argv = [sys.executable, os.path.join(REPO, "tools", "factorio-verify", tool + ".py"), d] + args
            if tool != "pipes":
                argv += ["--recipes", recipes_file]
            if tool == "shortfall" and not args:
                argv += ["--job", os.path.join(d, "resume", "job.json")]
            p = subprocess.run(argv, capture_output=True, text=True, cwd=REPO)
            error = (p.stderr.strip().splitlines() or [""])[-1] if p.returncode else None
            out.append({"run": name, "case": case, "out": p.stdout, "code": p.returncode, "error": error})
    with gzip.open(os.path.join(HERE, "analysis.json.gz"), "wt") as f:
        json.dump(out, f, indent=0)
    print(f"analysis: {len(out)} cases, {sum(1 for o in out if o['code'])} errors")


# The probes' readings on hand-made replies: the game data (as data/pyanodon.json, which peek2.py reads), the plan
# (plan_rebalanced.json), the job, peek2.py's reply, a finished report's timeline, tl.lua's replies and loop samples.
def _machine(recipe, crafts, products, demand):
    return {"recipe": recipe, "crafts": crafts, "products": products, "demand": demand}


def _entry(h, pf, seeded, voided, boot):
    return {"h": h, "phase": "measure", "pf": pf, "seeded": seeded, "voided": voided, "boot": boot}


def _item(name, amount):
    return {"type": "item", "name": name, "amount": amount}


def _fluid(name, amount):
    return {"type": "fluid", "name": name, "amount": amount}


PROBES = {
    "data": {"recipes": {
        "plate": {"name": "plate", "ingredients": [_item("ore", 1)], "products": [_item("plate", 1)]},
        "gear": {"name": "gear", "ingredients": [_item("plate", 2)], "products": [_item("gear", 1)]},
        "pack": {"name": "pack", "ingredients": [_item("gear", 1), _fluid("steam", 10)], "products": [_item("pack", 1)]},
        "boil": {"name": "boil", "ingredients": [_fluid("water", 10)], "products": [_fluid("steam", 10)]},
        "pump": {"name": "pump", "ingredients": [], "products": [_fluid("water", 100)]},
        "tiny": {"name": "tiny", "ingredients": [_item("gear", 1)], "products": [_item("toy", 1)]},
        "spare": {"name": "spare", "ingredients": [_item("plate", 1)], "products": [_item("gear", 1)]},
    }},
    "plan": {"machines": [
        _machine("plate#1", 1.0, {"plate#1": 1.0}, {"ore": 1.0}),
        _machine("plate#2", 1.0, {"plate": 1.0}, {"ore": 1.0}),
        _machine("gear", 0.5, {"gear": 0.5}, {"plate": 1.0}),
        _machine("pack@normal", 0.1, {"pack@normal": 0.1}, {"gear@normal": 0.1, "steam": 1.0}),
        _machine("boil", 0.2, {"steam": 2.0}, {"water": 2.0}),
        _machine("pump", 0.02, {"water": 2.0}, {}),
        _machine("tiny", 0.0001, {"toy": 0.0001}, {"gear": 0.0001}),
    ]},
    "job": {"targets": [{"name": "pack", "amount": 0.1}]},
    # peek2.py's reply an hour into measuring: gear lacks plate whose makers keep to plan (a root), the packs lack gear
    # and steam, the boilers water; spare is not in the plan, tiny is due less than two crafts.
    "peek": {"tick": 216000, "phase": "measure", "rec": {
        "plate": {"pf": 7000, "n": 2, "st": {"working": 2}, "lack": {}, "out": {}},
        "gear": {"pf": 600, "n": 1, "st": {"item_ingredient_shortage": 1}, "lack": {"plate": 1}, "out": {}},
        "pack": {"pf": 30, "n": 1, "st": {"fluid_ingredient_shortage": 1}, "lack": {"gear": 0, "[steam]": 3},
                 "out": {"pack": 2}},
        "boil": {"pf": 300, "n": 1, "st": {"fluid_ingredient_shortage": 1, "working": 1}, "lack": {"[water]": 0},
                 "out": {}},
        "pump": {"pf": 70, "n": 1, "st": {"working": 1}, "lack": {}, "out": {}},
        "tiny": {"pf": 0, "n": 1, "st": {"item_ingredient_shortage": 1}, "lack": {"gear": 0}, "out": {}},
        "spare": {"pf": 5, "n": 1, "st": {"working": 1}, "lack": {}, "out": {"gear": 1}},
    }, "stock": {"plate": 5, "gear": 0}, "fstock": {"steam": 120, "water": 0}, "seeded": {}, "voided": {}},
    "report": {"timeline": [
        _entry(1, {"pack": 100, "plate": 7000, "gear": 2000, "boil": 600, "pump": 70},
               {"plate": 10}, {"gear": 5, "[steam]": 100.5}, {}),
        _entry(2, {"pack": 250, "plate": 14200, "gear": 4900, "boil": 3200, "pump": 70},
               {"plate": 10, "gear": 3}, {"gear": 9, "[steam]": 300}, {"barrel": 2}),
        _entry(3, {"pack": 400, "plate": 21400, "gear": 7800, "boil": 5800, "pump": 70},
               {"plate": 12, "gear": 3}, {"gear": 30, "[steam]": 900, "plate": 2}, {"barrel": 2}),
        _entry(4, {"pack": 560, "plate": 28600, "gear": 10700, "boil": 8400, "pump": 70},
               {"plate": 12, "gear": 3}, {"gear": 70, "[steam]": 1300, "plate": 2}, {"barrel": 4}),
        _entry(5, {"pack": 700, "plate": 35800, "gear": 13600, "boil": 11000, "pump": 70},
               {"plate": 12, "gear": 3}, {"gear": 99, "[steam]": 1300, "plate": 2.5}, {"barrel": 4, "cell": 1}),
        _entry(6, {"pack": 850, "plate": 43000, "gear": 16500, "boil": 13600, "pump": 70},
               {"plate": 12, "gear": 3}, {"gear": 130, "[steam]": 2000, "plate": 3}, {"barrel": 6, "cell": 1}),
    ], "real_voids": {"built": [{"fluid": "steam", "voided": 25000}, {"fluid": "water", "voided": 1500},
                                {"fluid": "steam", "voided": 500}]}},
    # tl.lua's replies on a running check: the timeline as a list, then keyed by number (Lua's sparse table: read in
    # the keys' order as numbers, 10 after 2).
    "tl": [
        {"h": 2.5, "phase": "measure", "rv": {"steam": 1234.5},
         "tl": [_entry(1, {"pack": 100, "plate": 7000}, {"plate": 10}, {"gear": 5}, {}),
                _entry(2, {"pack": 250, "plate": 14200}, {"plate": 10}, {"gear": 9, "[steam]": 40}, {"barrel": 1})],
         "now": {"pf": {"pack": 330, "plate": 17800}, "seeded": {"plate": 11}, "voided": {"gear": 12, "[steam]": 70},
                 "boot": {"barrel": 2}}},
        {"h": 3.2, "phase": "warmup",
         "tl": {"2": _entry(2, {"pack": 20}, {}, {}, {}), "1": _entry(1, {"pack": 5}, {}, {}, {}),
                "10": _entry(3, {"pack": 60}, {}, {}, {})},
         "now": {"pf": {"pack": 75}, "seeded": None, "voided": {}}},
    ],
    # Loop samples (ls_logi.lua): the first in each game hour counts for that hour, the last is now.
    "samples": [
        {"h": 0.1, "nets": {"seaweed": {"1": 10, "2": 5}, "fish": {"3": 7}},
         "m": [["logistic-science-pack@normal@1,2", "working", 10, "seaweed<2=3 fish>2"],
               ["py-science-pack-1@normal@5,5", "working", 5, ""], ["other@9,9", "working", 99, "seaweed<1=4"]]},
        {"h": 0.6, "nets": {"seaweed": {"1": 1}},
         "m": [["logistic-science-pack@normal@1,2", "working", 12, "seaweed<2=1"]]},
        {"h": 1.2, "nets": {"seaweed": {"1": 30}, "fish-egg": {"4": 2}},
         "m": [["logistic-science-pack@normal@1,2", "working", 40, "seaweed<2=0 fish>5 fish-egg<1=1"],
               ["py-science-pack-2@normal@7,7", "working", 8, "sea-sponge>1"]]},
        {"h": 2.05, "nets": {}, "m": [["logistic-science-pack@normal@1,2", "working", 70, "fish>1"]]},
        {"h": 2.9, "nets": {"fertilizer": {"5": 12}},
         "m": [["logistic-science-pack@normal@1,2", "item_ingredient_shortage", 90, ""]]},
    ],
}

# The cases: peek2.py on the reply; chainlive.py and item.py from it; sum.py on the finished report and on tl.lua's
# replies (windows of 4, 1 and 12 hours); sa.py on the samples.
PROBE_CASES = (
    [["peek"]]
    + [["chain", r] for r in ["pack", "gear", "boil", "logistic-science-pack"]]
    + [["item", i] for i in ["gear", "plate", "steam", "water", "pack", "toy", "nothing"]]
    + [["sum", "report", w] for w in [4, 1, 5, 12]]
    + [["sum", "tl", i, w] for i in [0, 1] for w in [4, 1]]
    + [["samples"]]
)

# Runs a probe script with its reply given instead of asked from the game (cwd: a folder with tools/, data/ and
# solves/): lua.py's and peek2.py's runs answer with the reply, peek2.py's RCON query too; the scripts' own folder (their
# out/) is fake_probes/ in the cwd, not the repository's.
PROBE_RUNNER = r'''
import os, subprocess, sys
script, reply_file = sys.argv[1], sys.argv[2]
reply = open(reply_file).read() if reply_file != "-" else ""


class Done:
    stdout = reply


class FakeRcon:
    def __init__(self, *a): pass
    def command(self, *a): return reply
    def close(self): pass


subprocess.run = lambda *a, **k: Done()
src = open(script).read()
if script.endswith("peek2.py"):
    for old, new in [("assert target, 'no running check for ' + want", "target = (0, '')"),
                     ("r = v.Rcon(target[0], target[1])", "r = FakeRcon()")]:
        assert old in src, old
        src = src.replace(old, new)
sys.argv = [script] + sys.argv[3:]
exec(compile(src, script, "exec"), {"__name__": "__main__", "FakeRcon": FakeRcon,
                                    "__file__": os.path.abspath(os.path.join("fake_probes", os.path.basename(script)))})
'''


def dump_probes(tmp):
    """The probe scripts on PROBES (no game): their output, exit code and last error line, with the fixtures, ->
    probes.json.gz. The running check is "mini" (no report: sum.py asks tl.lua), the finished one "mini_done"."""
    d = os.path.join(tmp, "probes")
    os.makedirs(os.path.join(d, "data"))
    os.makedirs(os.path.join(d, "fake_probes", "out", "samp2"))
    os.symlink(os.path.join(REPO, "tools"), os.path.join(d, "tools"))
    with open(os.path.join(d, "data", "pyanodon.json"), "w") as f:
        json.dump(PROBES["data"], f)
    for run in ["mini", "mini_done"]:
        os.makedirs(os.path.join(d, "solves", run, "resume"))
        with open(os.path.join(d, "solves", run, "plan_rebalanced.json"), "w") as f:
            json.dump(PROBES["plan"], f)
        with open(os.path.join(d, "solves", run, "resume", "job.json"), "w") as f:
            json.dump(PROBES["job"], f)
    with open(os.path.join(d, "solves", "mini_done", "verify_report.json"), "w") as f:
        json.dump(PROBES["report"], f)
    with open(os.path.join(d, "peek.json"), "w") as f:
        json.dump(PROBES["peek"], f)
    shutil.copy(os.path.join(d, "peek.json"), os.path.join(d, "fake_probes", "out", "mini_st.json"))
    for i, r in enumerate(PROBES["tl"]):
        with open(os.path.join(d, f"tl{i}.json"), "w") as f:
            json.dump(r, f)
    with open(os.path.join(d, "fake_probes", "out", "samp2", "mini.jsonl"), "w") as f:
        f.write("".join(json.dumps(o) + "\n" for o in PROBES["samples"]))
    probes = os.path.join("tools", "factorio-verify", "probes")
    out = []
    for case in PROBE_CASES:
        kind = case[0]
        if kind == "peek":
            argv = [os.path.join(probes, "peek2.py"), "peek.json", "mini", "solves/mini/plan_rebalanced.json"]
        elif kind in ("chain", "item"):
            argv = [os.path.join(probes, "chainlive.py" if kind == "chain" else "item.py"), "-", "mini", case[1]]
        elif kind == "sum" and case[1] == "report":
            argv = [os.path.join(probes, "sum.py"), "-", "mini_done", str(case[2])]
        elif kind == "sum":
            argv = [os.path.join(probes, "sum.py"), f"tl{case[2]}.json", "mini", str(case[3])]
        else:
            argv = [os.path.join(probes, "sa.py"), "-", "mini"]
        p = subprocess.run([sys.executable, "-c", PROBE_RUNNER] + argv, capture_output=True, text=True, cwd=d)
        error = (p.stderr.strip().splitlines() or [""])[-1] if p.returncode else None
        out.append({"case": case, "out": p.stdout, "code": p.returncode, "error": error})
    with gzip.open(os.path.join(HERE, "probes.json.gz"), "wt") as f:
        json.dump({"fixtures": PROBES, "cases": out}, f, indent=0)
    print(f"probes: {len(out)} cases, {sum(1 for o in out if o['code'])} errors")


def main():
    what = sys.argv[1:] or ["params", "judge", "tag", "analysis", "probes"]
    tmp = tempfile.mkdtemp(prefix="fo-check-golden-")
    try:
        for w in what:
            {"params": dump_params, "judge": dump_judge, "tag": dump_tag, "analysis": dump_analysis,
             "probes": dump_probes}[w](tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
