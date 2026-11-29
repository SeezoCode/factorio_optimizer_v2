#!/usr/bin/env python3
"""compare.py <run> [model.json] [--hours H]: the simulator against the game on one run.

Runs flow-sim on the run's model (solves/<run>/flow_sim_model.json, exported at the build with --export-model) and
compares with the game's own report (solves/<run>/verify_report.json; a live run's timeline through
tools/factorio-verify/probes/tl.lua): crafts of the target by game hour, and each recipe's crafts per hour, game vs
model, the largest differences first. Run from the repository root."""
import json, os, subprocess, sys
run = sys.argv[1]
rest = sys.argv[2:]
args = [a for i, a in enumerate(rest) if not a.startswith('--') and not (i > 0 and rest[i - 1] in ('--hours', '--programs'))]
model = args[0] if args else f"solves/{run}/flow_sim_model.json"
extra = []
if '--hours' in sys.argv:
    extra += ['--hours', sys.argv[sys.argv.index('--hours') + 1]]
if '--programs' in sys.argv:
    extra += ['--programs', sys.argv[sys.argv.index('--programs') + 1]]
rep = f"solves/{run}/flow_sim_report.json"
r = subprocess.run(['tools/flow-sim/target/release/flow-sim', model, '--report', rep, '--quiet'] + extra, capture_output=True, text=True)
print(r.stdout.strip())
if r.returncode != 0:
    print(r.stderr[-2000:]); sys.exit(1)
sim = json.load(open(rep))
gp = f"solves/{run}/verify_report.json"
if os.path.exists(gp):
    game_tl = json.load(open(gp))['timeline']
else:
    out = subprocess.run(['python3', '-I', 'tools/factorio-verify/probes/lua.py', run, 'tools/factorio-verify/probes/tl.lua'], capture_output=True, text=True).stdout
    g = json.loads(out); game_tl = g.get('tl') or []
    if isinstance(game_tl, dict): game_tl = [game_tl[k] for k in sorted(game_tl, key=int)]
sim_tl = sim['timeline']
def per_hour(tl):
    rows = []
    prev = {}
    for t in tl:
        pf = t['pf'] if isinstance(t['pf'], dict) else {}
        rows.append((round(t['h']), {k: v - prev.get(k, 0) for k, v in pf.items()}))
        prev = pf
    return rows
G = dict(per_hour(game_tl)); S = dict(per_hour(sim_tl))
targets = None
mp = json.load(open(model))['params'].get('targets') or []
print('hour  game-target  sim-target')
for h in sorted(set(G) | set(S)):
    gt = sum(v for k, v in G.get(h, {}).items() if any(k.startswith(t) for t in mp))
    st = sum(v for k, v in S.get(h, {}).items() if any(k.startswith(t) for t in mp))
    print(f"{h:4d}  {gt:11d}  {st:10d}")
# recipes over the hours both have
hs = sorted(set(G) & set(S))
tot_g, tot_s = {}, {}
for h in hs:
    for k, v in G[h].items(): tot_g[k] = tot_g.get(k, 0) + v
    for k, v in S[h].items(): tot_s[k] = tot_s.get(k, 0) + v
rows = []
for k in set(tot_g) | set(tot_s):
    g, s = tot_g.get(k, 0), tot_s.get(k, 0)
    rows.append((abs(g - s) / max(1, g, s), k, g, s))
rows.sort(reverse=True)
print(f"recipes over hours {hs[:1]}..{hs[-1:]} (largest differences): recipe game sim")
for d, k, g, s in rows[:25]:
    print(f"  {k:40s} {g:7d} {s:7d}  {'+' if s > g else '-'}{100*d:.0f}%")
