//! Port of tools/flow-combinator/test/sandbox.py: a small headless game with the base game and the flow-combinator
//! mod, for trying circuit mechanics over RCON.
//!
//! ```text
//! fo-check sandbox <lua file>
//! ```
//!
//! Starts a server on a fresh map (no other mods; Space Age, Quality, Elevated rails off), runs the Lua file's chunks
//! one by one as /sc commands (chunks are separated by a line `--- tick N`, which lets the game run N ticks first),
//! prints what each prints (rcon.print), then the log's error lines, and quits.
//!
//! Differences from the script: a chunk is sent as written, lines and all (the script dropped its comment lines and
//! joined the rest with spaces, so a comment at the end of a line silenced everything after it); --ticks, which the
//! script's usage named but never read, is gone. The game's folders are fo-check's (mods/mod-list.json also lists
//! the recycler, off).

use crate::inputs::GameEnv;
use crate::launch::{create_save, letters, start_server};
use crate::mods::{prepare_with, InGameMod, ModSelection};
use anyhow::{bail, Context, Result};
use std::path::Path;
use std::time::{Duration, Instant};

const MOD: InGameMod<'static> =
    InGameMod { dir: "tools/flow-combinator", ignore: &["test", "*.py", "*.md", "__pycache__"] };

/// The Lua file's chunks: (ticks to run first, code). The first chunk runs at once; each line `--- tick N` (spaces
/// after it allowed) starts the next, which waits N ticks.
pub fn chunks(lua: &str) -> Vec<(u64, String)> {
    let mut out = vec![(0, String::new())];
    for line in lua.split_inclusive('\n') {
        let marker = line
            .trim_end()
            .strip_prefix("--- tick ")
            .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok());
        match marker {
            Some(n) => out.push((n, String::new())),
            None => out.last_mut().expect("a chunk").1.push_str(line),
        }
    }
    out
}

/// Is there code in [chunk] (a line that is neither blank nor a comment)?
pub fn has_code(chunk: &str) -> bool {
    chunk.lines().any(|l| !l.trim().is_empty() && !l.trim().starts_with("--"))
}

/// The log lines that say error (as the script picked them: "Error" or "error" in the line), the last ten.
pub fn log_errors(log: &str) -> Option<String> {
    let err: Vec<&str> = log.lines().filter(|l| l.contains("Error") || l.contains("error")).collect();
    (!err.is_empty()).then(|| format!("LOG: {}", err[err.len().saturating_sub(10)..].join("\n")))
}

/// sandbox.py main(): runs the chunks of [lua] in a fresh game; what it prints goes to [say].
pub fn sandbox(lua: &str, env: &GameEnv, say: &mut dyn FnMut(&str)) -> Result<()> {
    let work = std::env::temp_dir().join(format!("fc-sandbox-{}", letters(8)));
    std::fs::create_dir_all(&work)?;
    let r = run(lua, &work, env, say);
    let _ = std::fs::remove_dir_all(&work);
    r
}

fn run(lua: &str, work: &Path, env: &GameEnv, say: &mut dyn FnMut(&str)) -> Result<()> {
    let sel = ModSelection { enabled: vec!["base".into()], have: Default::default() };
    let dirs = prepare_with(work, &sel, env, &[MOD], "fc")?;
    let save = work.join("s.zip");
    let log = work.join("log.txt");
    create_save(&dirs, &save)?;
    let mut game = start_server(&dirs, &save, &log)?;
    let result = (|| -> Result<()> {
        if !game.connect(Instant::now() + Duration::from_secs(120), &|| false)? {
            bail!("the server was stopped");
        }
        let r = game.rcon()?;
        // (the first console command only warns that achievements will be off)
        for _ in 0..2 {
            r.command("/sc rcon.print(1)")?;
        }
        let tick = |r: &mut crate::rcon::Rcon| -> Result<u64> {
            let t = r.command("/sc rcon.print(game.tick)")?;
            let t = t.trim();
            if t.is_empty() {
                return Ok(0);
            }
            t.parse().with_context(|| format!("game.tick: {t}"))
        };
        for (ticks, code) in chunks(lua) {
            if ticks > 0 {
                tick(r)?;
                let start = tick(r)?;
                while tick(r)?.saturating_sub(start) < ticks {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            if has_code(&code) {
                let out = r.command(&format!("/sc {code}"))?;
                say(out.trim_end());
            }
        }
        if let Some(e) = log_errors(&std::fs::read_to_string(&log).unwrap_or_default()) {
            say(&e);
        }
        Ok(())
    })();
    game.shut_down();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_by_tick_lines() {
        let lua = "local a = 1 -- one\n-- only a comment\n--- tick 5\nrcon.print(a)\n--- tick 12  \n-- nothing\n\n";
        let c = chunks(lua);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], (0, "local a = 1 -- one\n-- only a comment\n".to_string()));
        assert_eq!(c[1], (5, "rcon.print(a)\n".to_string()));
        assert_eq!(c[2], (12, "-- nothing\n\n".to_string()));
        assert!(has_code(&c[0].1) && has_code(&c[1].1) && !has_code(&c[2].1));
        // (not a marker: words after the number, or no number)
        assert_eq!(chunks("--- tick 5 x\n--- tick\n").len(), 1);
        assert_eq!(log_errors("a\nError x\nb error\n"), Some("LOG: Error x\nb error".into()));
        assert_eq!(log_errors("fine"), None);
    }
}
