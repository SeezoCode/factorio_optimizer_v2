#!/usr/bin/env python3
"""Golden files for crates/fo-check, from the Python version of the in-game check (tools/factorio-verify/verify.py,
tools/py-campaign/launch.py, tools/factory-flow/tag.py). No game is started.

    python3 tests/golden/check/dump.py [params] [judge] [tag]    (all three without arguments)

params  verify.py's own main() with run_game replaced: the params table it would send to the game, the lines it prints
        on the way, the mods it enables and the blueprint it would build (decoded, as a hash), for every run folder at
        every level of launch.py and with a few sets of loose options -> params_<run>.json.gz
judge   verify.py's main() with run_game handing back a saved report (solves/*/verify_report.json, and the reports in
        runs/): the verdict as it prints it -> judge.json.gz
tag     tag.py's main() on the run folders, with and without --built -> tag.json.gz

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


def main():
    what = sys.argv[1:] or ["params", "judge", "tag"]
    tmp = tempfile.mkdtemp(prefix="fo-check-golden-")
    try:
        for w in what:
            {"params": dump_params, "judge": dump_judge, "tag": dump_tag}[w](tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
