#!/usr/bin/env python3
"""export_live.py <run> [out.json]: the flow simulator's model of a live check run, as it stands now.

Calls flow_sim_export in the run's game (tools/factorio-verify/control.lua) over RCON and copies the file it writes
from the game's script-output to solves/<run>/flow_sim_live_<game tick>.json (or out.json). Run from the repository
root. The simulator then plays the run on from that tick: `flow-sim solves/<run>/flow_sim_live_<tick>.json`.
"""
import os, re, shutil, subprocess, sys

run = sys.argv[1]
ps = subprocess.run(["ps", "-axo", "pid,ppid,command"], capture_output=True, text=True).stdout.splitlines()
procs = {}
for l in ps:
    m = re.match(r"\s*(\d+)\s+(\d+)\s+(.*)", l)
    if m:
        procs[int(m.group(1))] = (int(m.group(2)), m.group(3))
work = None
for pid, (ppid, cmd) in procs.items():
    if "--rcon-bind" in cmd and ppid in procs and ("solves/" + run + " ") in procs[ppid][1] + " ":
        m = re.search(r"--mod-directory (\S+)/mods", cmd)
        if m:
            work = m.group(1)
if not work:
    sys.exit("no live game for " + run)
probe = "/tmp/flow_sim_export_probe.lua"
with open(probe, "w") as f:
    f.write('rcon.print(flow_sim_export("flow-sim-live.json") .. " tick " .. game.tick)\n')
out = subprocess.run(["python3", "tools/factorio-verify/probes/lua.py", run, probe], capture_output=True, text=True).stdout.strip()
print(out)
m = re.search(r"tick (\d+)", out)
src = os.path.join(work, "user", "script-output", "flow-sim-live.json")
if not m or not os.path.exists(src):
    sys.exit("the export did not come: " + out[:300])
dst = sys.argv[2] if len(sys.argv) > 2 else os.path.join("solves", run, f"flow_sim_live_{m.group(1)}.json")
shutil.copy(src, dst)
print("written", dst, os.path.getsize(dst), "bytes")
