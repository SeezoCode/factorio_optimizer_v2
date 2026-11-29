#!/usr/bin/env python3
"""series.py <run> [model.json] [--every S]: where the simulator first parts from a sampled game.

The game's side is a time series of crafts by recipe, sampled while it runs (tools/factorio-verify/probes/samp_bash.sh
tools/factorio-verify/probes/pf.lua <run>, into tools/factorio-verify/probes/out/samp2/<run>.jsonl). The simulator
runs the run's model (solves/<run>/flow_sim_model.json, exported at the build) to the last sample with --series, and
for each game sample the recipes are set side by side at the nearest model time. Printed: how many recipes agree at
each sample (within 30%, or both under 10 crafts), and the recipes that part first, with when. Run from the
repository root."""
import bisect, json, os, subprocess, sys
run = sys.argv[1]
rest = sys.argv[2:]
args = [a for i, a in enumerate(rest) if not a.startswith('--') and not (i > 0 and rest[i - 1] == '--every')]
model = args[0] if args else f"solves/{run}/flow_sim_model.json"
every = int(sys.argv[sys.argv.index('--every') + 1]) if '--every' in sys.argv else 5
samp = f"tools/factorio-verify/probes/out/samp2/{run}.jsonl"
G = [json.loads(l) for l in open(samp) if l.startswith('{')]
G = [g for g in G if 'pf' in g and 't' in g]
G.sort(key=lambda g: g['t'])
hours = G[-1]['t'] / 216000 + 0.01
rep = f"/tmp/series_{run}.json" if not os.environ.get('FLOW_SIM_SCRATCH') else os.path.join(os.environ['FLOW_SIM_SCRATCH'], f"series_{run}.json")
r = subprocess.run(['tools/flow-sim/target/release/flow-sim', model, '--hours', f"{hours:.4f}", '--series', str(every), '--quiet', '--report', rep], capture_output=True, text=True)
if r.returncode:
    print(r.stdout[-1500:], r.stderr[-1500:]); sys.exit(1)
S = json.load(open(rep))['series']
ts = [x['t'] for x in S]
def close(a, b):
    return max(a, b) < 10 or abs(a - b) <= 0.3 * max(a, b)
first = {}
print("game min  agree/recipes   largest gaps")
for g in G:
    i = bisect.bisect_left(ts, g['t'])
    if i >= len(S): i = len(S) - 1
    if i > 0 and abs(ts[i - 1] - g['t']) < abs(ts[i] - g['t']): i -= 1
    s = S[i]['pf']
    keys = set(g['pf']) | set(s)
    bad = [(abs(g['pf'].get(k, 0) - s.get(k, 0)), k) for k in keys if not close(g['pf'].get(k, 0), s.get(k, 0))]
    for _, k in bad:
        first.setdefault(k, (g['t'], g['pf'].get(k, 0), s.get(k, 0)))
    bad.sort(reverse=True)
    print(f"{g['t'] / 3600:8.1f}  {len(keys) - len(bad):4d}/{len(keys):<4d}   " + ", ".join(f"{k} {g['pf'].get(k, 0)}/{s.get(k, 0)}" for _, k in bad[:4]))
print("\nfirst to part (game minute: game/sim then):")
for k, (t, a, b) in sorted(first.items(), key=lambda x: x[1][0])[:40]:
    print(f"  {t / 3600:7.1f}  {k:40s} {a}/{b}")
