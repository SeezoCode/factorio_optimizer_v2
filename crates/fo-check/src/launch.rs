//! Port of tools/factorio-verify/verify.py run_game, wait_game, save_checkpoint and log_tail, and of the end of main()
//! (the report written next to the run, judged): the headless game server the check runs in, driven over RCON.
//!
//! The game runs as a headless server (no window) with a data folder and mod folder of its own, like export.py, and
//! is driven over RCON: the blueprint is sent in chunks, /verify_start gets the params table, /verify_status is asked
//! every two seconds until the check is done, and the report is read from the game's script-output folder.
//!
//! What verify.py prints goes to the caller's `on_line`, one line at a time. A stop flag ends the check early: with a
//! checkpoint folder, the game is saved there first, so --resume goes on from it.

use crate::inputs::{CheckInputs, GameEnv};
use crate::judge::{judge, JudgeOptions, Verdict};
use crate::mods::{mods_for, prepare, ModSelection, WorkDirs};
use crate::options::Options;
use crate::params::{build_params, Prepared};
use crate::py::{dumps, dumps_indent, fixed, repr_value, str_opt, str_value, thousands, truthy, PyNum};
use crate::rcon::{free_tcp_port, free_udp_port, ConnectError, Rcon};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The report file the check's script writes into script-output.
pub const REPORT: &str = "factorio-optimizer-verify.json";
/// Blueprint characters per RCON command.
pub const CHUNK: usize = 3000;

/// How a check reports and is stopped: every line verify.py prints goes to `on_line`; setting `stop` ends the check
/// (after a checkpoint when there is a folder for one).
pub struct Control<'a> {
    pub on_line: &'a (dyn Fn(&str) + Sync),
    pub stop: &'a AtomicBool,
}

impl Control<'_> {
    fn say(&self, s: &str) {
        for l in s.split('\n') {
            (self.on_line)(l);
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// How a game run ended.
#[derive(Debug)]
pub enum GameEnd {
    /// The check ran to its end: its report.
    Report(Value),
    /// --export-only: the flow-sim model was written, nothing was run.
    ExportOnly,
    /// The stop flag was set (with a checkpoint saved when there was a folder for it).
    Stopped,
}

/// A finished check: the report (as written to verify_report.json) and its verdict.
#[derive(Debug)]
pub struct CheckResult {
    pub report: Value,
    pub verdict: Verdict,
    /// Where the report was written (verify_report.json in the out folder), if there is an out folder.
    pub report_path: Option<PathBuf>,
}

/// How a check ended.
#[derive(Debug)]
pub enum CheckEnd {
    Done(Box<CheckResult>),
    ExportOnly,
    Stopped,
}

/// verify.py log_tail: the last [n] characters of the game's log.
pub fn log_tail(log: &Path, n: usize) -> String {
    let bytes = std::fs::read(log).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(n)).collect()
}

/// The log from byte [off] on.
fn log_from(log: &Path, off: u64) -> String {
    let mut s = vec![];
    if let Ok(mut f) = std::fs::File::open(log) {
        if f.seek(SeekFrom::Start(off)).is_ok() {
            let _ = f.read_to_end(&mut s);
        }
    }
    String::from_utf8_lossy(&s).into_owned()
}

/// A random string of [n] ASCII letters (the RCON password; the folder name).
pub(crate) fn letters(n: usize) -> String {
    const ABC: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let state = RandomState::new();
    (0..n)
        .map(|i| {
            let mut h = state.build_hasher();
            h.write_usize(i);
            h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
            ABC[(h.finish() % ABC.len() as u64) as usize] as char
        })
        .collect()
}

/// time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime()).
fn utc_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Days to the civil date (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn num(v: Option<&Value>) -> f64 {
    v.map_or(0.0, |x| PyNum::of(x).f())
}

/// A running game: the server process, its log, its user folder, the RCON connection, and where RCON listens.
pub(crate) struct Game {
    child: Child,
    pub(crate) log: PathBuf,
    pub(crate) user: PathBuf,
    rcon: Option<Rcon>,
    port: u16,
    password: String,
}

impl Game {
    /// The file whose presence asks this check to stop (`fo-check stop` writes it in the work folder).
    fn stop_file(&self) -> PathBuf {
        self.user.parent().unwrap_or(&self.user).join(crate::live::STOP_FILE)
    }

    pub(crate) fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    pub(crate) fn rcon(&mut self) -> Result<&mut Rcon> {
        self.rcon.as_mut().ok_or_else(|| anyhow!("no RCON connection"))
    }

    /// Waits up to [secs] for the server to end.
    fn wait_for(&mut self, secs: u64) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if self.exited() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.exited()
    }

    /// /quit, then SIGTERM after 20 s, then kill after 20 s more.
    pub(crate) fn shut_down(&mut self) {
        if let Some(mut r) = self.rcon.take() {
            let _ = r.command("/quit");
        }
        if self.wait_for(20) {
            return;
        }
        let _ = Command::new("kill").arg("-TERM").arg(self.child.id().to_string()).status();
        if self.wait_for(20) {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn json(&mut self, text: &str) -> Result<Value> {
        self.rcon()?.json(text)
    }

    /// Waits until the server's RCON answers (the server says "RCON interface" in its log first): true when connected,
    /// false when [stopped] said to stop first. Fails when the server ends, the password is refused or [deadline]
    /// passes.
    pub(crate) fn connect(&mut self, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<bool> {
        while self.rcon.is_none() {
            if stopped() {
                return Ok(false);
            }
            if self.exited() || Instant::now() > deadline {
                bail!("the server did not start (log in {}):\n{}", self.log.display(), log_tail(&self.log, 3000));
            }
            if log_tail(&self.log, 10_000_000).contains("RCON interface") {
                match Rcon::connect(self.port, &self.password, Duration::from_secs(120)) {
                    Ok(r) => self.rcon = Some(r),
                    Err(ConnectError::Auth) => bail!("RCON authentication failed"),
                    Err(ConnectError::Io(_)) => std::thread::sleep(Duration::from_secs(1)),
                }
            } else {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        Ok(true)
    }
}

/// The game's command line: the binary with its config and mod folder ([dirs]), then [extra].
pub(crate) fn game_command(dirs: &WorkDirs, extra: &[String]) -> Command {
    let mut c = Command::new(&dirs.base[0]);
    c.args(&dirs.base[1..]).args(extra);
    c
}

/// `--create`: a new map at [save] with the mods of [dirs].
pub(crate) fn create_save(dirs: &WorkDirs, save: &Path) -> Result<()> {
    let created = game_command(dirs, &["--create".into(), save.display().to_string()])
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("starting {}", dirs.base[0]))?;
    if !created.status.success() || !save.exists() {
        let out = String::from_utf8_lossy(&created.stdout);
        let count = out.chars().count();
        bail!("creating the game failed:\n{}", out.chars().skip(count.saturating_sub(3000)).collect::<String>());
    }
    Ok(())
}

/// A headless server on [save] (Steam's app id set, so it does not ask Steam), its output in [log], RCON on a free
/// port of 127.0.0.1 with a random password. Not connected yet: [Game::connect].
pub(crate) fn start_server(dirs: &WorkDirs, save: &Path, log: &Path) -> Result<Game> {
    let (port, password) = (free_tcp_port()?, letters(20));
    let lf = std::fs::File::create(log)?;
    let child = game_command(
        dirs,
        &[
            "--start-server".into(),
            save.display().to_string(),
            "--server-settings".into(),
            dirs.settings.display().to_string(),
            "--port".into(),
            free_udp_port()?.to_string(),
            "--rcon-bind".into(),
            format!("127.0.0.1:{port}"),
            "--rcon-password".into(),
            password.clone(),
        ],
    )
    .env("SteamAppId", "427520")
    .env("SteamGameId", "427520")
    .stdin(Stdio::null())
    .stdout(lf.try_clone()?)
    .stderr(lf)
    .spawn()
    .with_context(|| format!("starting {}", dirs.base[0]))?;
    Ok(Game { child, log: log.to_path_buf(), user: dirs.user.clone(), rcon: None, port, password })
}

/// verify.py save_checkpoint: saves the running game (/server-save) and copies it to [ck_dir], with the state the
/// check needs to go on from it (--resume). The check's own state lives in the save (storage), so a restart costs only
/// the time since.
fn save_checkpoint(game: &mut Game, ck_dir: &Path, started: &Value, st: &Value, ctl: &Control) -> Result<()> {
    let off = std::fs::metadata(&game.log).map_or(0, |m| m.len());
    let t = Instant::now();
    game.rcon()?.command("/server-save verify-checkpoint")?;
    let src = game.user.join("saves/verify-checkpoint.zip");
    let mut text = String::new();
    while t.elapsed() < Duration::from_secs(600) {
        if game.exited() {
            bail!("the game stopped while saving (log in {}):\n{}", game.log.display(), log_tail(&game.log, 3000));
        }
        text = log_from(&game.log, off);
        if text.contains("Saving finished") || text.contains("Saving failed") {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    if !text.contains("Saving finished") || !src.exists() {
        let count = text.chars().count();
        let last: String = text.chars().skip(count.saturating_sub(300)).collect();
        ctl.say(&format!("  checkpoint not saved: {}", last.trim()));
        return Ok(());
    }
    std::fs::create_dir_all(ck_dir)?;
    std::fs::copy(&src, ck_dir.join("verify.zip.tmp"))?;
    let game_s = st.get("game_s").cloned().unwrap_or(json!(0));
    let ck = json!({"started": started, "game_s": game_s, "phase": st.get("phase").cloned().unwrap_or(Value::Null),
                    "saved_at": utc_now()});
    std::fs::write(ck_dir.join("checkpoint.json.tmp"), dumps(&ck))?;
    std::fs::rename(ck_dir.join("verify.zip.tmp"), ck_dir.join("verify.zip"))?;
    std::fs::rename(ck_dir.join("checkpoint.json.tmp"), ck_dir.join("checkpoint.json"))?;
    ctl.say(&format!(
        "  checkpoint at {} game seconds ({} bytes, {} s)",
        fixed(num(Some(&game_s)), 0),
        thousands(std::fs::metadata(&src).map_or(0, |m| m.len())),
        fixed(t.elapsed().as_secs_f64(), 0)
    ));
    Ok(())
}

/// verify.py run_game: starts the game with the mods of [sel] (and the factory-flow or flow-combinator mod when the
/// options ask for it), builds [bp] with [params] and runs the check to its end. Checkpoints go to
/// `<out_dir>/checkpoint` (and --resume starts from there).
pub fn run_game(
    o: &Options,
    bp: &str,
    params: &Value,
    sel: &ModSelection,
    env: &GameEnv,
    out_dir: Option<&Path>,
    ctl: &Control,
) -> Result<GameEnd> {
    let work = std::env::temp_dir().join(format!("{}{}", crate::live::WORK_PREFIX, letters(8)));
    std::fs::create_dir_all(&work)?;
    // (Who runs the check, recorded first: `fo-check clean` leaves the folder alone while this process runs.)
    crate::live::register(&work, out_dir, None, &utc_now())?;
    let result = run_in(&work, o, bp, params, sel, env, out_dir, ctl);
    if o.keep {
        ctl.say(&format!("work folder kept: {}", work.display()));
    } else {
        let _ = std::fs::remove_dir_all(&work);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn run_in(
    work: &Path,
    o: &Options,
    bp: &str,
    params: &Value,
    sel: &ModSelection,
    env: &GameEnv,
    out_dir: Option<&Path>,
    ctl: &Control,
) -> Result<GameEnd> {
    let dirs = prepare(work, sel, env, o.flow_mod, o.circuit)?;
    let save = work.join("verify.zip");
    let log = work.join("factorio.log");
    let ck_dir = out_dir.map(|d| d.join("checkpoint"));
    let resume = o.resume && ck_dir.as_ref().is_some_and(|d| d.join("verify.zip").exists());
    if o.resume && !resume {
        ctl.say("resume: no checkpoint found, starting afresh");
    }
    if resume {
        std::fs::copy(ck_dir.as_ref().expect("resume needs a checkpoint folder").join("verify.zip"), &save)?;
    } else {
        create_save(&dirs, &save)?;
        if let Some(d) = ck_dir.as_ref().filter(|d| d.exists()) {
            let _ = std::fs::remove_dir_all(d); // an old run's checkpoint
        }
    }
    let mut game = start_server(&dirs, &save, &log)?;
    // Where its RCON listens, for queries into the running check (`fo-check live`).
    let started = utc_now();
    if let Err(e) = crate::live::register(work, out_dir, Some((game.child.id(), game.port, &game.password)), &started) {
        ctl.say(&format!("  the check's RCON port was not recorded: {e}"));
    }
    let r = drive(&mut game, o, bp, params, sel, resume, ck_dir.as_deref(), ctl);
    game.shut_down();
    r
}

#[allow(clippy::too_many_arguments)]
fn drive(
    game: &mut Game,
    o: &Options,
    bp: &str,
    params: &Value,
    sel: &ModSelection,
    resume: bool,
    ck_dir: Option<&Path>,
    ctl: &Control,
) -> Result<GameEnd> {
    let log = game.log.clone();
    let deadline = Instant::now() + Duration::from_secs(o.timeout.max(0) as u64);
    let stop_file = game.stop_file();
    if !game.connect(deadline, &|| ctl.stopped() || stop_file.exists())? {
        return Ok(GameEnd::Stopped);
    }
    let enabled = sel.enabled.join(", ");
    if resume {
        let ck_dir = ck_dir.expect("resume needs a checkpoint folder");
        let ck: Value = serde_json::from_str(&std::fs::read_to_string(ck_dir.join("checkpoint.json"))?)?;
        let started = ck.get("started").cloned().unwrap_or(Value::Null);
        ctl.say(&format!(
            "server up ({enabled}); resumed from the checkpoint at {} game seconds ({}, saved {})",
            fixed(num(ck.get("game_s")), 0),
            str_opt(ck.get("phase")),
            str_opt(ck.get("saved_at"))
        ));
        return wait_game(game, o, params, Some(ck_dir), &started, ctl);
    }
    ctl.say(&format!(
        "server up ({enabled}); sending the blueprint ({} characters)",
        thousands(bp.chars().count() as u64)
    ));
    game.json("/verify_clear")?;
    let chars: Vec<char> = bp.chars().collect();
    for chunk in chars.chunks(CHUNK) {
        game.json(&format!("/verify_append {}", chunk.iter().collect::<String>()))?;
    }
    let started = game.json(&format!("/verify_start {}", dumps(params)))?;
    if let Some(e) = started.get("error") {
        bail!("verify failed to start: {} (log in {})", str_value(e), log.display());
    }
    let b = &started["build"];
    ctl.say(&format!(
        "built {} of {} entities, {} machines, {} power networks; running {} s warm-up + {} s measuring",
        str_opt(b.get("revived")),
        str_opt(b.get("ghosts")),
        str_opt(started.get("machines")),
        str_opt(b.get("power_networks")),
        str_opt(params.get("warmup_s")),
        str_opt(params.get("measure_s"))
    ));
    let script_output = game.user.join("script-output");
    // (The built copy first: verify.py returned for --export-only before copying it.)
    if let Some(to) = params.get("export_built").filter(|v| truthy(v)) {
        let built = script_output.join("factorio-optimizer-built.txt");
        let to = str_value(to);
        if built.exists() {
            std::fs::copy(&built, &to)?;
            ctl.say(&format!("built copy written to {to}"));
        } else {
            let warnings: Vec<String> = started
                .get("warnings")
                .and_then(|w| w.as_array())
                .map(|w| w.iter().map(str_value).collect())
                .unwrap_or_default();
            ctl.say(&format!("the built copy was not written: {}", warnings.join("; ")));
        }
    }
    if let Some(to) = params.get("export_model").filter(|v| truthy(v)) {
        // The flow simulator's model (crates/flow-sim), written by the game right after the build.
        let exp = script_output.join("flow-sim-model.json");
        let to = str_value(to);
        if exp.exists() {
            std::fs::copy(&exp, &to)?;
            ctl.say(&format!(
                "flow-sim model written to {to} ({} bytes)",
                thousands(std::fs::metadata(&exp).map_or(0, |m| m.len()))
            ));
        } else {
            ctl.say(&format!("the flow-sim model was not written: {}", str_opt(started.get("export_result"))));
        }
        if o.export_only {
            return Ok(GameEnd::ExportOnly);
        }
    }
    wait_game(game, o, params, ck_dir, &started, ctl)
}

/// verify.py wait_game: runs the started check to its end (with a checkpoint every --checkpoint-min real minutes) and
/// reads its report.
fn wait_game(
    game: &mut Game,
    o: &Options,
    params: &Value,
    ck_dir: Option<&Path>,
    started: &Value,
    ctl: &Control,
) -> Result<GameEnd> {
    let ck_every = 60.0 * o.checkpoint_min.f();
    let mut ck_last = Instant::now();
    let t0 = Instant::now();
    let mut last: i64 = -1;
    let mut g0: Option<f64> = None;
    let limit = o.timeout as f64 + (num(params.get("warmup_s")) + num(params.get("measure_s"))) * 2.0;
    loop {
        if let Some(d) = ck_dir {
            if ck_every > 0.0 && ck_last.elapsed().as_secs_f64() >= ck_every {
                let st = game.json("/verify_status")?;
                save_checkpoint(game, d, started, &st, ctl)?;
                ck_last = Instant::now();
            }
        }
        if game.exited() {
            bail!("the game stopped (log in {}):\n{}", game.log.display(), log_tail(&game.log, 3000));
        }
        let st = game.json("/verify_status")?;
        let game_s = num(st.get("game_s"));
        let g0 = *g0.get_or_insert(game_s); // (resumed: from the checkpoint's)
        if st.get("phase").and_then(|p| p.as_str()) == Some("done") {
            break;
        }
        if ctl.stopped() || game.stop_file().exists() {
            if let Some(d) = ck_dir {
                save_checkpoint(game, d, started, &st, ctl)?;
            }
            ctl.say(&format!("stopped at {} game seconds", fixed(game_s, 0)));
            return Ok(GameEnd::Stopped);
        }
        if t0.elapsed().as_secs_f64() > limit {
            bail!("timed out at {} (log in {})", repr_value(&st), game.log.display());
        }
        let total = st.get("total_s").map_or(1.0, |x| PyNum::of(x).f());
        let pct = (100.0 * game_s / total.max(1.0)) as i64;
        if pct.div_euclid(10) != last.div_euclid(10) {
            let rate = (game_s - g0) / t0.elapsed().as_secs_f64().max(1e-9);
            let mut extra = String::new();
            if st.get("machines").is_some_and(truthy) {
                extra = format!(
                    "; {} of {} machines working, target crafts {}",
                    st.get("working").map_or_else(|| "0".into(), str_value),
                    str_opt(st.get("machines")),
                    st.get("target_crafts").map_or_else(|| "0".into(), str_value)
                );
                for (k, label) in [
                    ("off", "switched off"),
                    ("held", "inserters held"),
                    ("stopped", "held on fluids"),
                    ("gates", "gates closed"),
                    ("capped", "capped for side products"),
                    ("metered", "held by the meter"),
                    ("belt_held", "output inserters held"),
                    ("fgates_open", "fluid overflows open"),
                ] {
                    if let Some(v) = st.get(k).filter(|v| !v.is_null()) {
                        extra += &format!(", {} {label}", str_value(v));
                    }
                }
            }
            ctl.say(&format!(
                "  {}: {} of {} game seconds ({}x real time){extra}",
                str_opt(st.get("phase")),
                fixed(game_s, 0),
                fixed(num(st.get("total_s")), 0),
                fixed(rate, 1)
            ));
            last = pct;
        }
        // Two seconds, looking at the stop flag meanwhile.
        for _ in 0..20 {
            if ctl.stopped() || game.stop_file().exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let report_file = game.user.join("script-output").join(REPORT);
    let text = std::fs::read_to_string(&report_file).with_context(|| format!("{}", report_file.display()))?;
    let mut report: Value = serde_json::from_str(&text)?;
    // Lua writes an empty list as {}.
    for k in ["machines", "outputs", "inputs", "fluid_outputs", "stuck_inserters", "stuck_belts", "warnings"] {
        if let Some(Value::Object(m)) = report.get(k) {
            let list: Vec<Value> = m.values().cloned().collect();
            report[k] = Value::Array(list);
        }
    }
    report["started"] = started.clone();
    Ok(GameEnd::Report(report))
}

/// What a check sends and with which mods: the params table, the blueprint and the lines verify.py prints while
/// putting them together.
pub struct Plan {
    pub prepared: Prepared,
    pub mods: ModSelection,
}

/// verify.py main() up to launching the game: the mods to enable and the params table.
pub fn plan(inputs: &CheckInputs, o: &Options, env: &GameEnv) -> Result<Plan> {
    let mods = mods_for(&o.mods, o.no_space_age, inputs.job.as_ref(), env)?;
    let prepared = build_params(inputs, o, env)?;
    Ok(Plan { prepared, mods })
}

/// verify.py main(): the check of [inputs] with options [o], to its verdict. The report goes to verify_report.json in
/// the inputs' out folder (made if missing), the lines verify.py prints to `ctl.on_line` (the verdict's lines and
/// its tail too).
pub fn check(inputs: &CheckInputs, o: &Options, env: &GameEnv, ctl: &Control) -> Result<CheckEnd> {
    let Plan { prepared, mods } = plan(inputs, o, env)?;
    for l in &prepared.lines {
        ctl.say(l);
    }
    let out = inputs.out.as_deref();
    if let Some(d) = out {
        std::fs::create_dir_all(d)?;
    }
    let end = run_game(&prepared.options, &prepared.blueprint, &prepared.params, &mods, env, out, ctl)?;
    let mut report = match end {
        GameEnd::Report(r) => r,
        GameEnd::ExportOnly => return Ok(CheckEnd::ExportOnly),
        GameEnd::Stopped => return Ok(CheckEnd::Stopped),
    };
    report["mods"] = json!(mods.enabled);
    let report_path = out.map(|d| d.join("verify_report.json"));
    if let Some(p) = &report_path {
        std::fs::write(p, dumps_indent(&report, 1))?;
    }
    let launched_plan = if out.is_some() { inputs.plan.as_ref() } else { None };
    let jo = JudgeOptions::new(&prepared.options, inputs.targets(), launched_plan);
    let verdict = judge(&report, inputs.ports.as_ref(), inputs.plan.as_ref(), &jo);
    let text = verdict.text.strip_suffix('\n').unwrap_or(&verdict.text).to_string();
    ctl.say(&text);
    let tail = verdict.tail(report_path.as_ref().map(|p| p.display().to_string()).as_deref());
    ctl.say(tail.strip_suffix('\n').unwrap_or(&tail));
    Ok(CheckEnd::Done(Box::new(CheckResult { report, verdict, report_path })))
}

/// A check that is already over: [report] (a verify_report.json) judged again with the run's inputs, as verify.py
/// judged it after the run.
pub fn judge_saved(report: &Value, inputs: &CheckInputs, o: &Options) -> Verdict {
    let launched_plan = if inputs.out.is_some() { inputs.plan.as_ref() } else { None };
    let jo = JudgeOptions::new(o, inputs.targets(), launched_plan);
    judge(report, inputs.ports.as_ref(), inputs.plan.as_ref(), &jo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        let d = utc_now();
        assert_eq!(d.len(), 23);
        assert!(d.ends_with(" UTC"));
        let p = letters(20);
        assert_eq!(p.len(), 20);
        assert!(p.chars().all(|c| c.is_ascii_alphabetic()));
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
    }
}
