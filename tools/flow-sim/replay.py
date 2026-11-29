#!/usr/bin/env python3
"""replay.py <run> [--hours H] [--no-sim]: a past check run in the flow simulator, with the code of its day.

The run's layout and flags are in solves/<run>/cmd.txt; its start is that file's time. This checks the repository
out at the last commit before that start (a git worktree under the scratch dir), patches in only today's model
exporter (control.lua's flow_sim_export and verify.py's --export-only), rebuilds the run in the game with its own
flags (export only: minutes, not hours), runs the simulator on the model with that day's combinator programs, and
compares with the game's report (solves/<run>/verify_report.json). Run from the repository root.

Levels the model can run: L0 (plain), L1 (built parts), L1c (flow combinators); not L2 (the factory-flow mod) or
L3 (the check's own --flow rules), which are scripts with the whole game in view.
"""
import datetime, os, re, shutil, subprocess, sys, tempfile

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
run = sys.argv[1]
hours = sys.argv[sys.argv.index("--hours") + 1] if "--hours" in sys.argv else None
cmd = open(os.path.join(REPO, "solves", run, "cmd.txt")).read().split()
layout, flags = cmd[0], cmd[1:]
for bad in ("--flow-mod", "--flow"):
    if bad in flags:
        sys.exit(f"{run} runs {bad}: a script with the whole game in view, which the model does not run")
# (the start: cmd.txt's time, or the commit that added it if that is earlier: a fresh clone's files carry the clone's time)
start = datetime.datetime.fromtimestamp(os.path.getmtime(os.path.join(REPO, "solves", run, "cmd.txt")), datetime.timezone.utc)
added = subprocess.run(["git", "-C", REPO, "log", "--diff-filter=A", "--format=%cI", "--", f"solves/{run}/cmd.txt"], capture_output=True, text=True).stdout.split()
if added:
    start = min(start, datetime.datetime.fromisoformat(added[-1]))
commit = subprocess.run(["git", "-C", REPO, "rev-list", "-1", f"--before={start.isoformat()}", "HEAD"], capture_output=True, text=True).stdout.strip()
# (A run often started from changes committed only after it: when that commit's verify.py lacks one of the run's
# flags, the first later commit that has them all.)
def has_flags(c):
    v = subprocess.run(["git", "-C", REPO, "show", f"{c}:tools/factorio-verify/verify.py"], capture_output=True, text=True).stdout
    return all(f'"{f}"' in v for f in flags if f.startswith("--"))
if not has_flags(commit):
    later = subprocess.run(["git", "-C", REPO, "rev-list", "--reverse", f"--after={start.isoformat()}", "HEAD"], capture_output=True, text=True).stdout.split()
    ok = [c for c in later[:40] if has_flags(c)]
    if not ok:
        sys.exit(f"no commit near {start} has all of {run}'s flags")
    print(f"(the commit before the start lacks a flag of the run: taking {ok[0][:9]}, after it)")
    commit = ok[0]
print(f"{run}: {layout} {' '.join(flags)}\nstarted {start:%Y-%m-%d %H:%M} UTC; code at {commit[:9]}")

scratch = os.environ.get("FLOW_SIM_SCRATCH", tempfile.gettempdir())
wt = os.path.join(scratch, f"replay_{commit[:9]}")
if not os.path.exists(wt):
    subprocess.run(["git", "-C", REPO, "worktree", "add", "--detach", wt, commit], check=True, capture_output=True)

# Patch today's exporter into that day's check.
cur_lua = open(os.path.join(REPO, "tools/factorio-verify/control.lua")).read()
exporter = cur_lua[cur_lua.index("-- The flow simulator's model (tools/flow-sim)"):cur_lua.index('commands.add_command("verify_clear"')]
lp = os.path.join(wt, "tools/factorio-verify/control.lua")
lua = open(lp).read()
if "-- The flow simulator's model (tools/flow-sim)" in lua:
    # (that day had an exporter already: today's replaces it, so the model carries everything the simulator reads)
    a = lua.index("-- The flow simulator's model (tools/flow-sim)")
    lua = lua[:a] + exporter + lua[lua.index('commands.add_command("verify_clear"'):]
    open(lp, "w").write(lua)
else:
    i = lua.index('commands.add_command("verify_clear"')
    lua = lua[:i] + exporter + lua[i:]
    open(lp, "w").write(lua)
hook = '''  storage.run = run
  if params.export_model then
    local ok, msg = pcall(flow_sim_export, "flow-sim-model.json")
    run.export_result = ok and msg or ("failed: " .. tostring(msg))
  end
'''
if "params.export_model then" not in lua:
    assert "  storage.run = run\n" in lua, "that day's control.lua has no 'storage.run = run' line to hook the export to"
    lua = lua.replace("  storage.run = run\n", hook, 1)
    open(lp, "w").write(lua)
vp = os.path.join(wt, "tools/factorio-verify/verify.py")
v = open(vp).read()
if "--export-only" not in v:
    for anchor in ('    ap.add_argument("--export-built"', '        if params.get("export_built"):', '    report = run_game(args, bp, params, enabled, have)'):
        assert anchor in v, f"that day's verify.py lacks {anchor.strip()!r}: patch the export in by hand"
    v = v.replace('    ap.add_argument("--export-built"', '''    ap.add_argument("--export-model", default=None)
    ap.add_argument("--export-only", action="store_true")
    ap.add_argument("--export-built"''', 1)
    v = v.replace('''        if params.get("export_built"):''', '''        if params.get("export_model"):
            exp = os.path.join(user, "script-output", "flow-sim-model.json")
            if os.path.exists(exp):
                shutil.copy(exp, params["export_model"])
                print(f"flow-sim model written to {params['export_model']}", flush=True)
            else:
                print("the flow-sim model was not written", flush=True)
            return None
        if params.get("export_built"):''', 1)
    v = v.replace('''    report = run_game(args, bp, params, enabled, have)''', '''    if getattr(args, "export_model", None):
        params["export_model"] = os.path.abspath(args.export_model)
    report = run_game(args, bp, params, enabled, have)
    if report is None:
        sys.exit(0)''', 1)
    open(vp, "w").write(v)

model = os.path.join(REPO, "solves", run, "flow_sim_replay_model.json")
if not os.path.exists(model):
    env = dict(os.environ, FACTORIO=os.environ.get("FACTORIO", "/opt/factorio/bin/x64/factorio"),
               FACTORIO_USER_DIR=os.environ.get("FACTORIO_USER_DIR", "/opt/factorio-user"), FO_NO_IMAGES="1")
    # (the run's own out folder for its plan; nothing there is written but the model)
    r = subprocess.run(["python3", vp, os.path.join("solves", run)] + flags + ["--export-model", model, "--export-only"],
                       cwd=REPO, env=env, capture_output=True, text=True, timeout=7200)
    print("\n".join(l for l in r.stdout.splitlines() if "flow-sim model" in l or "built " in l))
    if not os.path.exists(model):
        print(r.stdout[-2000:], r.stderr[-2000:])
        sys.exit("no model")
programs = os.path.join(wt, "tools/flow-combinator/programs")
if not os.path.exists(os.path.join(programs, "flow.lua")):
    programs = os.path.join(REPO, "tools/flow-combinator/programs")  # (no cells that day; the model needs the files)
# share.lua came later: that day's share program was inside the mod; the simulator runs share natively anyway
if not os.path.exists(os.path.join(programs, "share.lua")):
    shutil.copy(os.path.join(REPO, "tools/flow-combinator/programs/share.lua"), os.path.join(programs, "share.lua"))
open(os.path.join(REPO, "solves", run, "flow_sim_replay_programs.txt"), "w").write(programs + "\n")
if "--no-sim" in sys.argv:
    sys.exit(0)
open(os.path.join(REPO, "solves", run, "flow_sim_replay_programs.txt"), "w").write(programs + "\n")
args = ["python3", os.path.join(REPO, "tools/flow-sim/compare.py"), run, model, "--programs", programs]
if hours:
    args += ["--hours", hours]
os.execvp("python3", args)
