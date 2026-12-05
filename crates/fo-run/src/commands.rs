//! Commands to a running phase, `commands.jsonl` in the run folder: one JSON object per line, `{"id", "to", "text",
//! "t"}` (`to`: a phase, or "*" for whichever runs). The UI or the CLI appends ([send]); the phase reads new lines
//! about ten times a second ([Inbox::poll]) and answers each in the event log: `received` at once, then `applied`
//! with what changed or `refused` with why. So the UI shows whether a command took effect, which the Kotlin version's
//! control file never told.

use crate::events::{now_s, EventLog};
use anyhow::{Context, Result};
use serde_json::json;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const COMMANDS: &str = "commands.jsonl";

/// A command for a phase.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub id: String,
    pub text: String,
}

/// Appends a command for phase [to] ("*": any) and returns its id.
pub fn send(run: &Path, to: &str, text: &str) -> Result<String> {
    let id = format!("c{}-{}", (now_s() * 1000.0) as u64, std::process::id() % 10000);
    let line = serde_json::to_string(&json!({ "id": id, "to": to, "text": text, "t": now_s() }))? + "\n";
    let path = run.join(COMMANDS);
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("{}", path.display()))?
        .write_all(line.as_bytes())?;
    Ok(id)
}

/// A phase's view of the commands: those sent after it started, to it or to any phase.
pub struct Inbox {
    path: PathBuf,
    offset: u64,
}

impl Inbox {
    /// From the end of the file as it is now: commands sent before the phase started were for an earlier one.
    pub fn open(run: &Path) -> Inbox {
        let path = run.join(COMMANDS);
        let offset = std::fs::metadata(&path).map_or(0, |m| m.len());
        Inbox { path, offset }
    }

    /// New commands for [log]'s phase, each answered `received`.
    pub fn poll(&mut self, log: &EventLog) -> Vec<Command> {
        let Ok((lines, next)) = crate::events::read_from(&self.path, self.offset) else { return vec![] };
        self.offset = next;
        let mut out = vec![];
        for (_, v) in lines {
            let to = v["to"].as_str().unwrap_or("*");
            if to != "*" && to != log.phase() {
                continue;
            }
            let (Some(id), Some(text)) = (v["id"].as_str(), v["text"].as_str()) else { continue };
            log.emit("command", json!({ "id": id, "state": "received", "text": text }));
            out.push(Command { id: id.to_string(), text: text.to_string() });
        }
        out
    }
}

/// Answers command [id]: applied (with what changed) or refused (with why).
pub fn answer(log: &EventLog, id: &str, applied: bool, message: &str) {
    log.emit("command", json!({ "id": id, "state": if applied { "applied" } else { "refused" }, "message": message }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{read_from, EVENTS};

    #[test]
    fn commands_reach_their_phase_and_are_answered() {
        let dir = std::env::temp_dir().join(format!("fo-commands-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [COMMANDS, EVENTS] {
            let _ = std::fs::remove_file(dir.join(f));
        }
        send(&dir, "blocks", "stop").unwrap(); // before the phase started: not for it
        let log = EventLog::open(&dir, "blocks").unwrap();
        let mut inbox = Inbox::open(&dir);
        let a = send(&dir, "blocks", "focus 2").unwrap();
        send(&dir, "stitch", "stop").unwrap();
        let b = send(&dir, "*", "pause").unwrap();
        let got = inbox.poll(&log);
        assert_eq!(
            got,
            vec![Command { id: a.clone(), text: "focus 2".into() }, Command { id: b, text: "pause".into() }]
        );
        assert!(inbox.poll(&log).is_empty());
        answer(&log, &a, false, "no block 2");
        let (ev, _) = read_from(&dir.join(EVENTS), 0).unwrap();
        let states: Vec<&str> = ev.iter().map(|(_, v)| v["state"].as_str().unwrap()).collect();
        assert_eq!(states, ["received", "received", "refused"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
