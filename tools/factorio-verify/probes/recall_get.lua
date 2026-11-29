local rc = storage.recall
rcon.print(rc and table.concat(rc.rows, "\n") or "none")
