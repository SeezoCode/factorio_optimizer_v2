#!/usr/bin/env python3
"""A small headless game with base and the flow-combinator mod, for trying circuit mechanics over RCON.

    python3 tools/flow-combinator/test/sandbox.py <lua file> [--ticks N]

Starts a server on a fresh map (no Py mods), runs the Lua file's chunks one by one as /sc commands (chunks are
separated by a line `--- tick N`, which lets the game run N ticks first), prints what each prints (rcon.print), and
quits. Run from the repository root.
"""
import json, os, random, re, shutil, socket, string, subprocess, sys, tempfile, time
import importlib.util
os.environ.setdefault("FACTORIO", "/opt/factorio/bin/x64/factorio"); os.environ.setdefault("FACTORIO_USER_DIR", "/opt/factorio-user")

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
spec = importlib.util.spec_from_file_location("verify", os.path.join(REPO, "tools", "factorio-verify", "verify.py"))
sys_argv = sys.argv; sys.argv = ["verify.py"]
v = importlib.util.module_from_spec(spec); spec.loader.exec_module(v)
sys.argv = sys_argv
MOD = os.path.join(REPO, "tools", "flow-combinator")


def main():
    lua = open(sys.argv[1]).read()
    work = tempfile.mkdtemp(prefix="fc-sandbox-")
    mods = os.path.join(work, "mods"); os.makedirs(mods)
    info = json.load(open(os.path.join(MOD, "info.json")))
    shutil.copytree(MOD, os.path.join(mods, f"{info['name']}_{info['version']}"), ignore=shutil.ignore_patterns("test", "*.py", "*.md"))
    json.dump({"mods": [{"name": "base", "enabled": True}, {"name": "flow-combinator", "enabled": True},
                        {"name": "space-age", "enabled": False}, {"name": "quality", "enabled": False},
                        {"name": "elevated-rails", "enabled": False}]}, open(os.path.join(mods, "mod-list.json"), "w"))
    user = os.path.join(work, "user"); os.makedirs(user)
    ini = os.path.join(work, "config.ini")
    open(ini, "w").write(f"[path]\nread-data=__PATH__system-read-data__\nwrite-data={user}\n")
    st = os.path.join(work, "server-settings.json")
    json.dump({"name": "fc", "description": "", "visibility": {"public": False, "lan": False}, "require_user_verification": False,
               "auto_pause": False, "autosave_interval": 100000, "autosave_slots": 1, "only_admins_can_pause_the_game": True}, open(st, "w"))
    base = [v.BINARY, "--config", ini, "--mod-directory", mods]
    save = os.path.join(work, "s.zip")
    c = subprocess.run(base + ["--create", save], capture_output=True, text=True)
    if c.returncode: print(c.stdout[-3000:]); sys.exit(1)
    port, pw = v.free_port(), "".join(random.choice(string.ascii_letters) for _ in range(16))
    log = os.path.join(work, "log.txt")
    g = subprocess.Popen(base + ["--start-server", save, "--server-settings", st, "--port", str(v.free_port(socket.SOCK_DGRAM)),
                                 "--rcon-bind", f"127.0.0.1:{port}", "--rcon-password", pw], stdout=open(log, "w"), stderr=subprocess.STDOUT)
    r = None
    try:
        t0 = time.time()
        while r is None:
            if g.poll() is not None or time.time() - t0 > 120: print(open(log).read()[-3000:]); sys.exit(1)
            if "RCON interface" in open(log).read():
                try: r = v.Rcon(port, pw)
                except OSError: time.sleep(1)
            else: time.sleep(1)
        # (The first console command only warns that achievements will be off.)
        for _ in range(2): r.command("/sc rcon.print(1)")
        chunks = re.split(r"^--- tick (\d+)\s*$", lua, flags=re.M)
        todo = [(0, chunks[0])] + [(int(chunks[i]), chunks[i + 1]) for i in range(1, len(chunks), 2)]
        for ticks, code in todo:
            if ticks:
                r.command("/sc rcon.print(game.tick)")
                start = int(r.command("/sc rcon.print(game.tick)").strip() or 0)
                while True:
                    now = int(r.command("/sc rcon.print(game.tick)").strip() or 0)
                    if now - start >= ticks: break
                    time.sleep(0.05)
            body = " ".join(l for l in code.split("\n") if not l.strip().startswith("--"))
            if body.strip():
                out = r.command("/sc " + body)
                print(out.rstrip())
        err = [l for l in open(log).read().splitlines() if "Error" in l or "error" in l]
        if err: print("LOG:", "\n".join(err[-10:]))
    finally:
        try: r and r.command("/quit")
        except Exception: pass
        try: g.wait(20)
        except Exception: g.kill()
        shutil.rmtree(work, ignore_errors=True)


main()
