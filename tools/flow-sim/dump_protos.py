#!/usr/bin/env python3
"""dump_protos.py <job.json or data file> -o crates/flow-sim/resources/protos_<name>.json.gz

The game's prototypes as the flow simulator's model builder needs them (crates/flow-sim/src/model): fluid box volumes
and connections, collision boxes, chest sizes, burners, inserter vectors and speeds, belt speeds, wire reaches, items'
fuel and burnt results, hidden flags, virtual signals, and the force bonuses of inserter-capacity research. Read from
the game itself with the same mods the in-game check enables for that job (tools/factorio-verify/verify.py's mod
choice, plus the flow-combinator mod), through the probe mod in tools/flow-sim/probe. One headless server, closed
after. Needs FACTORIO and FACTORIO_USER_DIR as verify.py does.
"""
import argparse
import gzip
import json
import os
import random
import shutil
import signal
import socket
import string
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(REPO, "tools", "factorio-verify"))
_argv, sys.argv = sys.argv, ["verify.py"]
import verify  # noqa: E402
sys.argv = _argv


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("job", help="a job file (its data file picks the mods) or a game data file")
    ap.add_argument("-o", "--output", required=True)
    ap.add_argument("--timeout", type=int, default=900)
    ap.add_argument("--by-recipe", help="also write here each crafting machine's fluid boxes for every recipe with a fluid "
                    "(the measurements the builder's capacity rule was checked against)")
    a = ap.parse_args()
    with open(a.job) as f:
        doc = json.load(f)
    job = doc if "targets" in doc else {"data": a.job}
    args = argparse.Namespace(mods="", no_space_age=False)
    enabled, have = verify.mods_for(args, job)
    work = tempfile.mkdtemp(prefix="flow-sim-protos-")
    try:
        base, user, settings = verify.prepare(work, enabled, have, circuit=True)
        mods_dir = os.path.join(work, "mods")
        probe = os.path.join(HERE, "probe")
        with open(os.path.join(probe, "info.json")) as f:
            info = json.load(f)
        shutil.copytree(probe, os.path.join(mods_dir, f"{info['name']}_{info['version']}"))
        with open(os.path.join(mods_dir, "mod-list.json")) as f:
            ml = json.load(f)
        ml["mods"].append({"name": info["name"], "enabled": True})
        with open(os.path.join(mods_dir, "mod-list.json"), "w") as f:
            json.dump(ml, f)
        save = os.path.join(work, "probe.zip")
        created = subprocess.run(base + ["--create", save], capture_output=True, text=True)
        if created.returncode != 0:
            sys.exit("creating the game failed:\n" + created.stdout[-3000:])
        port, password = verify.free_port(), "".join(random.choice(string.ascii_letters) for _ in range(20))
        log = os.path.join(work, "factorio.log")
        env = dict(os.environ, SteamAppId="427520", SteamGameId="427520")
        cmd = base + ["--start-server", save, "--server-settings", settings, "--port", str(verify.free_port(socket.SOCK_DGRAM)),
                      "--rcon-bind", f"127.0.0.1:{port}", "--rcon-password", password]
        with open(log, "w") as lf:
            game = subprocess.Popen(cmd, stdout=lf, stderr=subprocess.STDOUT, env=env)
        rcon = None
        try:
            deadline = time.time() + a.timeout
            while rcon is None:
                if game.poll() is not None or time.time() > deadline:
                    sys.exit(f"the server did not start:\n{verify.log_tail(log)}")
                if "RCON interface" in verify.log_tail(log, 10**7):
                    try:
                        rcon = verify.Rcon(port, password)
                    except OSError:
                        time.sleep(1)
                else:
                    time.sleep(1)
            rcon.sock.settimeout(a.timeout)  # (the per-recipe measurements take minutes with Pyanodon)
            reply = rcon.command("/flow_sim_protos").strip()
            print("probe:", reply[:300])
            src = os.path.join(user, "script-output", "flow-sim-protos.json")
            with open(src) as f:
                out = json.load(f)
        finally:
            if rcon is not None:
                try:
                    rcon.command("/quit")
                except Exception:
                    pass
                rcon.close()
            try:
                game.wait(30)
            except subprocess.TimeoutExpired:
                game.send_signal(signal.SIGTERM)
                try:
                    game.wait(20)
                except subprocess.TimeoutExpired:
                    game.kill()
    finally:
        shutil.rmtree(work, ignore_errors=True)
    by_recipe = {n: e.pop("by_recipe") for n, e in out["entities"].items() if "by_recipe" in e}
    if a.by_recipe:
        with gzip.open(a.by_recipe, "wt") as f:
            json.dump({"machines": by_recipe, "recipes": {n: r for n, r in out["recipes"].items() if "energy" in r}}, f,
                      sort_keys=True, separators=(",", ":"))
    # (Recipes: only their names and hidden flags; the rest comes from the optimizer's game data.)
    recipes = out.pop("recipes")
    out["recipes_hidden"] = sorted(n for n, r in recipes.items() if r.get("hidden"))
    out["recipes_shown"] = sorted(n for n, r in recipes.items() if not r.get("hidden"))
    with gzip.open(a.output, "wt") as f:
        json.dump(out, f, sort_keys=True, separators=(",", ":"))
    print(f"wrote {a.output} ({os.path.getsize(a.output):,} bytes): {len(out['entities'])} entities, {len(out['items'])} items")


if __name__ == "__main__":
    main()
