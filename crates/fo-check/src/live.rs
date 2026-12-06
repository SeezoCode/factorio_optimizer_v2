//! Port of tools/factorio-verify/live.py and of the probes' helpers that talk to a running check
//! (tools/factorio-verify/probes: lua.py, samp.sh, stop.sh, clean.py): a Lua query run in a running game check over
//! RCON, the check stopped, the temporary game folders no check uses any more removed; and tools/flow-sim/
//! export_live.py: the flow simulator's model of a running check as it stands ([export_live]).
//!
//! live.py found a check's server by its verify.py process and read the RCON port and password from the server's
//! command line. A check run by this crate (fo-check, or a run's check phase) records them instead: its work folder
//! (`<temp>/factorio-verify-<letters>`) holds check.json with the launcher's and the game's process ids, the out
//! folder, the RCON port and password ([register]). [running] lists the checks whose launcher or game still runs, and
//! [find] picks one by its out folder (verify.py's out folder, a run folder or its check/), by the out folder's name,
//! or takes "port:password" as given.
//!
//! A query is sent with `/silent-command` (in a mod's Lua context with `__mod__`, the check's own mod for a probe:
//! `storage.run` is the check's state); it prints with `rcon.print`. A long answer is better written with
//! `helpers.write_file` (it lands in the game's script-output, under the work folder's user/).
//!
//! Differences from the scripts: lua.py dropped the query's comment lines and joined the rest with spaces, so a
//! comment at the end of a line silenced everything after it (the reply was empty); the query is sent as written.
//! live.py and lua.py found only a check that verify.py runs, by its process; clean.py ran on macOS only (it asserted
//! the temporary folder's macOS form) and took a folder as in use only when a command line named it in lowercase
//! (verify.py's folder names): a folder of a check this crate runs, whose name has capitals, would have been removed
//! under it. A folder is in use here while its check.json names a live launcher or game, and a folder without
//! check.json younger than the minimum age is left alone (a launcher copies the mods in before it records itself). stop.sh killed the check
//! at once; [stop] asks it to stop first, so it saves a checkpoint. export_live.py found only a check that verify.py
//! ran, named by its run in solves/, and copied whatever flow-sim-live.json the game's script-output held when the
//! export failed with "no run" (the reply still ended in its tick): here the old file is removed before the export,
//! and the copy goes to the check's out folder (a run folder's check/) unless a file is given.

use crate::py::dumps;
use crate::rcon::Rcon;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// The check's own mod (its Lua state holds `storage.run`, the check's state the probes read).
pub const VERIFY_MOD: &str = "factorio-optimizer-verify";
/// The file in a check's work folder that says who runs it and where its RCON listens.
pub const CHECK_FILE: &str = "check.json";
/// The file whose presence asks a running check to stop (after a checkpoint, when it has an out folder).
pub const STOP_FILE: &str = "stop";
/// The prefix of a check's work folder in the temporary folder.
pub const WORK_PREFIX: &str = "factorio-verify-";

/// A check that is running (or was: [Running::alive]).
#[derive(Clone, Debug)]
pub struct Running {
    pub work: PathBuf,
    pub launcher_pid: u32,
    pub game_pid: Option<u32>,
    pub port: Option<u16>,
    pub password: Option<String>,
    pub out: Option<PathBuf>,
    pub started: String,
}

impl Running {
    fn read(work: &Path) -> Option<Running> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(work.join(CHECK_FILE)).ok()?).ok()?;
        Some(Running {
            work: work.to_path_buf(),
            launcher_pid: v.get("launcher_pid")?.as_u64()? as u32,
            game_pid: v.get("game_pid").and_then(Value::as_u64).map(|p| p as u32),
            port: v.get("port").and_then(Value::as_u64).map(|p| p as u16),
            password: v.get("password").and_then(Value::as_str).map(str::to_string),
            out: v.get("out").and_then(Value::as_str).map(PathBuf::from),
            started: v.get("started").and_then(Value::as_str).unwrap_or_default().to_string(),
        })
    }

    /// Does its launcher or its game still run?
    pub fn alive(&self) -> bool {
        alive(self.launcher_pid) || self.game_pid.is_some_and(alive)
    }
}

/// Is process [pid] running?
pub fn alive(pid: u32) -> bool {
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Records a check in its work folder: the launcher (this process), its out folder, and once the game runs, the game's
/// process id and where its RCON listens. Readable by the owner only (it holds the RCON password).
pub fn register(work: &Path, out: Option<&Path>, game: Option<(u32, u16, &str)>, started: &str) -> Result<()> {
    let out = out.map(|o| o.canonicalize().unwrap_or_else(|_| o.to_path_buf()).display().to_string());
    let mut v = json!({"launcher_pid": std::process::id(), "out": out, "started": started});
    if let Some((pid, port, password)) = game {
        v["game_pid"] = json!(pid);
        v["port"] = json!(port);
        v["password"] = json!(password);
    }
    let path = work.join(CHECK_FILE);
    let tmp = work.join(format!("{CHECK_FILE}.tmp"));
    std::fs::write(&tmp, dumps(&v))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// The work folders of checks in the temporary folder [tmp], whether their check still runs or not.
pub fn work_folders(tmp: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(tmp)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with(WORK_PREFIX))
                .map(|e| e.path())
                .filter(|p| p.is_dir() && !p.is_symlink())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// The checks running now, from the work folders in [tmp].
pub fn running_in(tmp: &Path) -> Vec<Running> {
    work_folders(tmp).iter().filter_map(|w| Running::read(w)).filter(Running::alive).collect()
}

/// The checks running now.
pub fn running() -> Vec<Running> {
    running_in(&std::env::temp_dir())
}

/// A running check: where its RCON listens, its out folder and its work folder (none when it was named by port and
/// password).
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub port: u16,
    pub password: String,
    pub out: Option<PathBuf>,
    /// The check's work folder (the game's user/ folder, whose script-output/ gets what the game writes, is in it).
    pub work: Option<PathBuf>,
}

/// The running check [target] names: "port:password", an out folder (verify.py's, a run folder or its check/), or
/// the name of an out folder (or of the run whose check/ it is).
pub fn find_in(target: &str, checks: &[Running]) -> Result<Found> {
    if let Some((port, pw)) = target.split_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            if !pw.is_empty() && !Path::new(target).exists() {
                return Ok(Found { port, password: pw.to_string(), out: None, work: None });
            }
        }
    }
    let p = Path::new(target);
    let wanted: Vec<PathBuf> = if p.exists() {
        [p.to_path_buf(), p.join("check")].iter().filter_map(|q| q.canonicalize().ok()).collect()
    } else {
        vec![]
    };
    let named = |o: &Path| {
        let name = |q: &Path| q.file_name().is_some_and(|n| n == target);
        name(o) || (o.file_name().is_some_and(|n| n == "check") && o.parent().is_some_and(name))
    };
    let hits: Vec<&Running> = checks
        .iter()
        .filter(|c| c.out.as_deref().is_some_and(|o| wanted.iter().any(|w| w == o) || (wanted.is_empty() && named(o))))
        .collect();
    match hits.as_slice() {
        [] => bail!(
            "no running game check of {target}{}",
            if checks.is_empty() { String::new() } else { format!(" (running: {})", describe(checks).join("; ")) }
        ),
        [c] => match (c.port, &c.password) {
            (Some(port), Some(pw)) => {
                Ok(Found { port, password: pw.clone(), out: c.out.clone(), work: Some(c.work.clone()) })
            }
            _ => bail!(
                "the check of {target} has no server yet (its launcher, process {}, is starting it)",
                c.launcher_pid
            ),
        },
        _ => bail!(
            "{target} names more than one running check: {}",
            describe(&hits.into_iter().cloned().collect::<Vec<_>>()).join("; ")
        ),
    }
}

/// The running check [target] names (see [find_in]).
pub fn find(target: &str) -> Result<Found> {
    find_in(target, &running())
}

/// One line per check: its out folder, process ids, RCON port, when it started.
pub fn describe(checks: &[Running]) -> Vec<String> {
    checks
        .iter()
        .map(|c| {
            format!(
                "{} (launcher {}, game {}, rcon port {}, started {}, work {})",
                c.out.as_ref().map_or("no out folder".into(), |o| o.display().to_string()),
                c.launcher_pid,
                c.game_pid.map_or("not started".into(), |p| p.to_string()),
                c.port.map_or("-".into(), |p| p.to_string()),
                c.started,
                c.work.display()
            )
        })
        .collect()
}

/// live.py --set: every whole word [name] of [lua] replaced by [value] (an item list, a position).
pub fn substitute(lua: &str, name: &str, value: &str) -> String {
    if name.is_empty() {
        return lua.to_string();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = lua;
    let mut prev: Option<char> = None;
    while let Some(i) = rest.find(name) {
        let before = rest[..i].chars().last().or(prev);
        let after = rest[i + name.len()..].chars().next();
        let starts_word = name.chars().next().is_some_and(word);
        let ends_word = name.chars().last().is_some_and(word);
        let at_start = !starts_word || before.is_none_or(|c| !word(c));
        let at_end = !ends_word || after.is_none_or(|c| !word(c));
        out.push_str(&rest[..i]);
        if at_start && at_end {
            out.push_str(value);
        } else {
            out.push_str(name);
        }
        prev = name.chars().last();
        rest = &rest[i + name.len()..];
    }
    out.push_str(rest);
    out
}

/// The command that runs [lua] (in mod [module]'s Lua state when given).
pub fn command_for(lua: &str, module: Option<&str>) -> String {
    format!("/silent-command {}{lua}", module.map_or(String::new(), |m| format!("__{m}__ ")))
}

/// Runs [lua] in the game at [port] (RCON password [password]) and returns what it printed. A server sometimes answers
/// a new connection's first command with nothing: it is asked again then.
pub fn query(port: u16, password: &str, lua: &str, module: Option<&str>) -> Result<String> {
    let mut r = Rcon::connect(port, password, Duration::from_secs(120))
        .map_err(|e| anyhow::anyhow!("RCON 127.0.0.1:{port}: {e}"))?;
    let cmd = command_for(lua, module);
    let mut out = r.command(&cmd)?;
    if out.trim().is_empty() {
        out = r.command(&cmd)?;
    }
    Ok(out)
}

/// The flow simulator's model of a live check, as the check's own mod writes it (control.lua flow_sim_export), and
/// the game tick it stands at.
pub const EXPORT_LIVE_LUA: &str = "rcon.print(flow_sim_export(\"flow-sim-live.json\") .. \" tick \" .. game.tick)";
/// Where [EXPORT_LIVE_LUA] writes, in the game's script-output.
pub const EXPORT_LIVE_FILE: &str = "flow-sim-live.json";

/// The first `tick <digits>` of [reply] (export_live.py's `tick (\d+)`).
fn tick_of(reply: &str) -> Option<&str> {
    reply.match_indices("tick ").find_map(|(i, w)| {
        let rest = &reply[i + w.len()..];
        let n = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        (n > 0).then(|| &rest[..n])
    })
}

/// export_live.py: the flow simulator's model of the running check [c] as it stands now. The check's mod writes it to
/// the game's script-output (in the check's work folder); it is copied to [to], else to the check's out folder as
/// flow_sim_live_<game tick>.json. What the game answered and where it went go to [say]; returns the copy.
pub fn export_live(c: &Found, to: Option<&Path>, say: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    let Some(work) = &c.work else {
        bail!("the check was named by its port and password: its work folder, where the game writes, is unknown")
    };
    let src = work.join("user").join("script-output").join(EXPORT_LIVE_FILE);
    // (an export left from before must not pass for this one)
    let _ = std::fs::remove_file(&src);
    let reply = query(c.port, &c.password, EXPORT_LIVE_LUA, Some(VERIFY_MOD))?;
    let reply = reply.trim();
    say(reply);
    let tick = match tick_of(reply) {
        Some(t) if src.exists() => t,
        _ => bail!("the export did not come: {}", reply.chars().take(300).collect::<String>()),
    };
    let dst = match (to, &c.out) {
        (Some(p), _) => p.to_path_buf(),
        (None, Some(out)) => out.join(format!("flow_sim_live_{tick}.json")),
        (None, None) => bail!("the check has no out folder: say where the export goes"),
    };
    std::fs::copy(&src, &dst).with_context(|| format!("copying {} to {}", src.display(), dst.display()))?;
    let size = std::fs::metadata(&dst).map_or(0, |m| m.len());
    say(&format!("written {} {size} bytes", dst.display()));
    Ok(dst)
}

/// samp.sh: [lua] every [every] until the check is gone (or [rounds] times), each reply that is a JSON object
/// appended as a line to [to]. Returns how many were appended.
pub fn sample(
    target: &str,
    lua: &str,
    module: Option<&str>,
    every: Duration,
    rounds: Option<usize>,
    to: &Path,
) -> Result<usize> {
    let mut n = 0;
    let mut round = 0;
    loop {
        let Ok(c) = find(target) else { break };
        if let Ok(reply) = query(c.port, &c.password, lua, module) {
            let reply = reply.trim();
            if reply.starts_with('{') {
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new().create(true).append(true).open(to)?;
                writeln!(f, "{reply}")?;
                n += 1;
            }
        }
        round += 1;
        if rounds.is_some_and(|r| round >= r) {
            break;
        }
        std::thread::sleep(every);
    }
    Ok(n)
}

/// stop.sh: asks the check of [target] (an out folder or its name) to stop: its stop file is written, and the check
/// saves a checkpoint (when it has an out folder, so --resume goes on) and ends. With [kill], or when it has not ended
/// after [wait], its launcher and game are ended (SIGTERM). Returns what was done.
pub fn stop(target: &str, kill: bool, wait: Duration) -> Result<String> {
    stop_in(target, &running(), kill, wait)
}

/// [stop] among [checks].
pub fn stop_in(target: &str, checks: &[Running], kill: bool, wait: Duration) -> Result<String> {
    let p = Path::new(target);
    let wanted: Vec<PathBuf> =
        [p.to_path_buf(), p.join("check")].iter().filter_map(|q| q.canonicalize().ok()).collect();
    let hits: Vec<&Running> = checks
        .iter()
        .filter(|c| {
            c.out.as_deref().is_some_and(|o| {
                wanted.iter().any(|w| w == o)
                    || o.file_name().is_some_and(|n| n == target)
                    || (o.file_name().is_some_and(|n| n == "check")
                        && o.parent().and_then(|q| q.file_name()).is_some_and(|n| n == target))
            })
        })
        .collect();
    if hits.is_empty() {
        bail!("no running game check of {target}");
    }
    let mut said = vec![];
    for c in hits {
        if !kill {
            std::fs::write(c.work.join(STOP_FILE), "")?;
            let t = Instant::now();
            while t.elapsed() < wait && c.alive() {
                std::thread::sleep(Duration::from_millis(500));
            }
            if !c.alive() {
                said.push(format!("stopped the check of {} ({} s)", target, t.elapsed().as_secs()));
                continue;
            }
            said.push(format!("the check of {target} did not stop within {} s: ending it", wait.as_secs()));
        }
        for pid in [Some(c.launcher_pid), c.game_pid].into_iter().flatten() {
            let _ = Command::new("kill").arg("-TERM").arg(pid.to_string()).status();
        }
        // (The game takes a moment to quit: until it has, its work folder counts as in use and is not cleaned.)
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) && c.alive() {
            std::thread::sleep(Duration::from_millis(200));
        }
        said.push(format!("ended the launcher (process {}) and its game", c.launcher_pid));
    }
    Ok(said.join("\n"))
}

/// clean.py: removes the work folders in [tmp] that no running check uses (a check that was killed leaves its own,
/// with a copy of the game's mods). A folder is in use while its check's launcher or game runs, or while a process's
/// command line names it (a check started otherwise). A folder without a record younger than [min_age] is left
/// alone: a launcher copies the mods in before it records itself. Returns (removed, in use or new).
pub fn clean(tmp: &Path, min_age: Duration) -> Result<(Vec<PathBuf>, usize)> {
    let commands = process_commands();
    let (mut removed, mut live) = (vec![], 0);
    for w in work_folders(tmp) {
        let name = w.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let record = Running::read(&w);
        let in_use = record.as_ref().is_some_and(Running::alive) || commands.iter().any(|c| c.contains(&name));
        let young = record.is_none()
            && std::fs::metadata(&w).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < min_age));
        if in_use || young {
            live += 1;
            continue;
        }
        // (Only a folder right in [tmp] with the check's prefix, never a link: nothing else is removed.)
        if w.parent() == Some(tmp) && name.starts_with(WORK_PREFIX) && !w.is_symlink() {
            std::fs::remove_dir_all(&w).with_context(|| w.display().to_string())?;
            removed.push(w);
        }
    }
    Ok((removed, live))
}

/// Every process's command line (ps).
fn process_commands() -> Vec<String> {
    Command::new("ps")
        .args(["-axo", "command"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::to_string).collect())
        .unwrap_or_default()
}
