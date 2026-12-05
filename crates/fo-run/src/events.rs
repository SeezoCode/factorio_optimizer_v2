//! The run's event log, `events.jsonl`: one JSON object per line, appended and never rewritten. Everything a phase
//! says or finds goes here (progress lines, status snapshots, better layouts, command answers, phase starts and ends);
//! the browser UI streams it (Server-Sent Events, the byte offset of the next line as the event id, so a page that
//! reconnects goes on where it was).
//!
//! Every line has `t` (seconds since the Unix epoch), `phase` and `kind`; the rest depends on the kind:
//!
//! | kind | fields |
//! |---|---|
//! | `phase` | `state` (started, done, stopped, failed), `message` |
//! | `say` | `text`: a progress line |
//! | `status` | `status`: the phase's state (the block engine's [fo_core::blocks::EngineStatus], a search's box) |
//! | `command` | `id`, `state` (received, applied, refused), `message` |
//! | `layout` | `what` (block 3, factory, search), `file` (run-relative path of its layout view), `w`, `h` |
//! | `trial` | a search trial's attempts.tsv row, as fields |
//!
//! Several processes may append (a phase and the server answering for a phase that is not running): each line goes
//! out in one write on a file opened for appending, so lines never interleave.

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const EVENTS: &str = "events.jsonl";

pub fn now_s() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Appends events for one phase (or "run" for what concerns the whole run).
pub struct EventLog {
    path: PathBuf,
    file: Mutex<File>,
    phase: String,
}

impl EventLog {
    pub fn open(run: &Path, phase: &str) -> Result<EventLog> {
        let path = run.join(EVENTS);
        let file =
            OpenOptions::new().create(true).append(true).open(&path).with_context(|| format!("{}", path.display()))?;
        Ok(EventLog { path, file: Mutex::new(file), phase: phase.to_string() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn phase(&self) -> &str {
        &self.phase
    }

    /// One event of [kind] with [fields] (an object; other values go under "value").
    pub fn emit(&self, kind: &str, fields: Value) {
        let mut o = Map::new();
        o.insert("t".into(), json!((now_s() * 1000.0).round() / 1000.0));
        o.insert("phase".into(), json!(self.phase));
        o.insert("kind".into(), json!(kind));
        match fields {
            Value::Object(m) => o.extend(m),
            Value::Null => {}
            v => {
                o.insert("value".into(), v);
            }
        }
        let mut line = serde_json::to_string(&Value::Object(o)).expect("json");
        line.push('\n');
        // (A full disk must not end a search: the event is lost, the run goes on.)
        let mut f = self.file.lock().unwrap();
        if let Err(e) = f.write_all(line.as_bytes()) {
            eprintln!("events.jsonl: {e}");
        }
    }

    pub fn say(&self, text: &str) {
        self.emit("say", json!({ "text": text }));
    }

    pub fn phase_state(&self, state: &str, message: &str) {
        self.emit("phase", json!({ "state": state, "message": message }));
    }
}

/// The complete lines of [path] from byte [offset] on, each with the offset after it; and the offset to read from
/// next (a line still being written is left for then).
pub fn read_from(path: &Path, offset: u64) -> Result<(Vec<(u64, Value)>, u64)> {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], offset)),
        Err(e) => return Err(e.into()),
    };
    let len = f.metadata()?.len();
    if offset >= len {
        return Ok((vec![], offset.min(len)));
    }
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::with_capacity((len - offset) as usize);
    f.take(len - offset).read_to_end(&mut buf)?;
    let mut out = vec![];
    let mut start = 0usize;
    for (i, &b) in buf.iter().enumerate() {
        if b == b'\n' {
            let line = &buf[start..i];
            if !line.is_empty() {
                // (A line that is not JSON, from a crash mid-write before this version, is skipped.)
                if let Ok(v) = serde_json::from_slice::<Value>(line) {
                    out.push((offset + i as u64 + 1, v));
                }
            }
            start = i + 1;
        }
    }
    Ok((out, offset + start as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_and_reads_back_from_an_offset() {
        let dir = std::env::temp_dir().join(format!("fo-events-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join(EVENTS));
        let log = EventLog::open(&dir, "plan").unwrap();
        log.say("one");
        log.emit("status", json!({"status": {"left": 3}}));
        let (lines, next) = read_from(&dir.join(EVENTS), 0).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].1["text"], "one");
        assert_eq!(lines[1].1["status"]["left"], 3);
        assert_eq!(lines[1].0, next);
        // A half-written line waits.
        std::fs::OpenOptions::new().append(true).open(dir.join(EVENTS)).unwrap().write_all(b"{\"kind\":").unwrap();
        let (more, next2) = read_from(&dir.join(EVENTS), next).unwrap();
        assert!(more.is_empty() && next2 == next);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
