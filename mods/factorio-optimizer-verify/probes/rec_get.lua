local rec = storage.rec
rcon.print(rec and table.concat(rec.rows, "\n") or "none")
