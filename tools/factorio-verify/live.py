#!/usr/bin/env python3
"""Run a Lua query in a running game check (verify.py's headless server) over RCON.

    live.py SOLVE QUERY.lua [--mod flow-combinator] [--set NAME=LUA ...]

SOLVE is the solve the check runs (e.g. chem_g12s): the server is found by its verify.py process, its RCON port and
password read from the server's command line. --mod runs the query in that mod's context (its `storage`: the flow
program's cells, each cell's mem.why). --set replaces the word NAME in the query with LUA (an item list, a position).
The query prints with rcon.print; a long answer is better written with helpers.write_file (it lands in the server's
script-output under /tmp/factorio-verify-*/user/). Queries for chains, decisions, belts and recipes: live/*.lua.
"""
import argparse
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from verify import Rcon  # noqa: E402


def find_server(solve):
    """(port, password) of the server a check of SOLVE runs."""
    pids = [p for p in os.listdir("/proc") if p.isdigit()]
    tmp = None
    for p in pids:
        try:
            args = open(f"/proc/{p}/cmdline").read().split("\0")
        except OSError:
            continue
        if any(a.endswith("verify.py") for a in args) and any(a.rstrip("/").endswith("solves/" + solve) or a.rstrip("/") == solve for a in args):
            # The check's server is its child: a factorio process with --rcon-port in its command line.
            for q in pids:
                try:
                    st = open(f"/proc/{q}/stat").read()
                    if int(st.rsplit(")", 1)[1].split()[1]) != int(p):
                        continue
                    a2 = open(f"/proc/{q}/cmdline").read().split("\0")
                except (OSError, ValueError, IndexError):
                    continue
                if "--rcon-password" in a2:
                    bind = a2[a2.index("--rcon-bind") + 1] if "--rcon-bind" in a2 else a2[a2.index("--rcon-port") + 1]
                    return int(bind.rsplit(":", 1)[-1]), a2[a2.index("--rcon-password") + 1]
            tmp = p
    sys.exit(f"no running game check of {solve}" + (f" (verify.py pid {tmp} has no server yet)" if tmp else ""))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("solve")
    ap.add_argument("query")
    ap.add_argument("--mod", default=None)
    ap.add_argument("--set", action="append", default=[])
    a = ap.parse_args()
    lua = open(a.query).read()
    for s in a.set:
        k, _, v = s.partition("=")
        lua = re.sub(r"\b" + re.escape(k) + r"\b", v, lua)
    port, pw = find_server(a.solve)
    r = Rcon(port, pw)
    prefix = "/silent-command " + (f"__{a.mod}__ " if a.mod else "")
    out = r.command(prefix + lua)
    if not out.strip():
        # (A server sometimes answers a new connection's first command with nothing: ask again.)
        out = r.command(prefix + lua)
    print(out)


if __name__ == "__main__":
    main()
