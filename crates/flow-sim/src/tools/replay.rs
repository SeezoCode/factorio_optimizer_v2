//! Port of tools/flow-sim/replay.py: a past check run in the flow simulator, with the code of its day.
//!
//! ```text
//! flow-sim replay <run> [--hours H] [--no-sim] [--data FILE | --no-upgrade]
//! ```
//!
//! The run's layout and flags are in its cmd.txt (solves/<run>/cmd.txt); its start is that file's time, or the commit
//! that added it if that is earlier (a fresh clone's files carry the clone's time). The repository is checked out at
//! the last commit before the start (a git worktree in the scratch folder, `replay_<commit>`; one there already is
//! used as it is); when that commit's verify.py lacks one of the run's flags (a run often started from changes
//! committed only after it), the first of the next 40 commits that has them all. Only today's model exporter is
//! patched in (control.lua's flow_sim_export, and verify.py's --export-model/--export-only where that day's lacks
//! them); that day's check then rebuilds the run in the game with its own flags, export only (minutes, not hours), into
//! the run's flow_sim_replay_model.json (kept: a second replay does not ask the game again). The simulator runs it with
//! that day's combinator programs (named in flow_sim_replay_programs.txt for `flow-sim verdicts`), and compare sets it
//! against the game's report. One more change to that day's verify.py: it is kept from finding today's
//! data/recipes.json, a file it never found on its day ([without_todays_recipes]).
//!
//! The check of that day is that day's verify.py, a Python script from the repository's history: the export needs
//! python3 (the Rust launcher builds today's params, not that day's). Runs the model cannot replay: --flow-mod (the
//! factory-flow mod) and --flow (the check's own flow rules), scripts with the whole game in view; and runs checked
//! after the Python check was removed from the repository (2026-12-06): no commit from then on has a verify.py.
//!
//! Changed from the script: the run may be named by its folder; the repository is the one that holds the run folder
//! (else FO_REPO, else this program's); the export's time limit (2 hours) ends that day's check and its game
//! (the script left the game running when verify.py timed out). Fixed: today's exporter calls prob_of, a local of
//! today's control.lua outside the exporter, which a day before 2026-12-03 03:35 UTC lacks; the script's patch left it
//! out, so that day's check wrote no model (the error stayed inside the hook's pcall). It is carried in now.

use super::compare::{compare, CompareArgs};
use super::RunDir;
use crate::upgrade::Data;
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const USAGE: &str = "flow-sim replay <run> [--hours H] [--no-sim] [--data FILE | --no-upgrade]";

/// Where today's exporter starts in control.lua, and what follows it. (The comment line it starts with still names
/// tools/flow-sim, as every day's control.lua does: it is found by this text in both.)
pub const EXPORTER_START: &str = "-- The flow simulator's model (tools/flow-sim)";
pub const EXPORTER_END: &str = "commands.add_command(\"verify_clear\"";
/// The line of that day's control.lua the export is hooked to.
const HOOK_AT: &str = "  storage.run = run\n";
const HOOK: &str = "  storage.run = run
  if params.export_model then
    local ok, msg = pcall(flow_sim_export, \"flow-sim-model.json\")
    run.export_result = ok and msg or (\"failed: \" .. tostring(msg))
  end
";
/// The locals of today's control.lua that today's exporter calls from outside its block (prob_of since 2026-12-03
/// 03:35 UTC): carried into that day's file before the exporter where that day's has none.
const HELPERS: &[&str] = &["prob_of"];

#[derive(Clone, Debug, Default)]
pub struct ReplayArgs {
    pub run: String,
    pub hours: Option<f64>,
    pub no_sim: bool,
    pub data: Data,
}

pub fn parse(args: &[String]) -> Result<ReplayArgs> {
    let mut a = super::Args::new(args, USAGE);
    let hours = a.num::<f64>("--hours")?;
    let no_sim = a.flag("--no-sim");
    let data = super::compare::data_arg(&mut a)?;
    let pos = a.positionals(1, 1)?;
    Ok(ReplayArgs { run: pos[0].clone(), hours, no_sim, data })
}

/// `git -C repo args...`: its output, trimmed (empty when git fails).
fn git(repo: &Path, args: &[&str]) -> String {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// The repository that holds [dir] (else FO_REPO, else this program's).
pub fn repo_of(dir: &Path) -> PathBuf {
    let top = git(dir, &["rev-parse", "--show-toplevel"]);
    if top.is_empty() {
        crate::upgrade::repo()
    } else {
        PathBuf::from(top)
    }
}

/// A time as git and Python's isoformat() write it: 2026-11-29T18:02:58+00:00 (with microseconds when it has them).
/// The microseconds as Python has them from a file's time: its st_mtime float, rounded half to even.
fn iso(t: std::time::SystemTime) -> String {
    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let f = d.as_secs() as f64 + d.subsec_nanos() as f64 * 1e-9;
    let (mut secs, mut micros) = (f.trunc() as i64, (f.fract() * 1e6).round_ties_even() as u32);
    if micros >= 1_000_000 {
        secs += 1;
        micros -= 1_000_000;
    }
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (y, m, dd) = civil_from_days(days);
    let frac = if micros > 0 { format!(".{micros:06}") } else { String::new() };
    format!("{y:04}-{m:02}-{dd:02}T{:02}:{:02}:{:02}{frac}+00:00", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The civil date of a day count since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Seconds since the epoch of an ISO 8601 time with an offset (git's %cI: 2026-11-29T18:02:58+00:00).
fn epoch_of(s: &str) -> Option<i64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, dd) = (d.next()??, d.next()??, d.next()??);
    let (clock, sign, off) = match time.find(['+', '-']) {
        Some(i) => (&time[..i], if &time[i..i + 1] == "-" { -1 } else { 1 }, &time[i + 1..]),
        None => (time.trim_end_matches('Z'), 1, "00:00"),
    };
    let mut c = clock.split(':');
    let (hh, mm) = (c.next()?.parse::<i64>().ok()?, c.next()?.parse::<i64>().ok()?);
    let ss = c.next()?.parse::<f64>().ok()? as i64;
    let mut o = off.split(':');
    let off_s = o.next()?.parse::<i64>().ok()? * 3600 + o.next().unwrap_or("0").parse::<i64>().ok()? * 60;
    // days from the civil date (inverse of civil_from_days)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + dd - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss - sign * off_s)
}

/// The run's start (cmd.txt's time, or the commit that added it if earlier) as an ISO time, and its UTC minute for
/// the message.
fn start_of(repo: &Path, cmd: &Path) -> Result<(String, String)> {
    let mtime = std::fs::metadata(cmd).and_then(|m| m.modified()).with_context(|| cmd.display().to_string())?;
    let mut start = iso(mtime);
    let rel =
        cmd.canonicalize().ok().and_then(|c| c.strip_prefix(repo.canonicalize().ok()?).ok().map(Path::to_path_buf));
    if let Some(rel) = rel {
        let added = git(repo, &["log", "--diff-filter=A", "--format=%cI", "--", &rel.display().to_string()]);
        if let Some(a) = added.split_whitespace().last() {
            if epoch_of(a) < epoch_of(&start) {
                start = a.to_string();
            }
        }
    }
    let e = epoch_of(&start).ok_or_else(|| anyhow!("a time: {start}"))?;
    let (days, rem) = (e.div_euclid(86400), e.rem_euclid(86400));
    let (y, m, d) = civil_from_days(days);
    Ok((start, format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)))
}

/// Has commit [c]'s verify.py every one of [flags] (as an option it declares)?
fn has_flags(repo: &Path, c: &str, flags: &[String]) -> bool {
    let v = git(repo, &["show", &format!("{c}:tools/factorio-verify/verify.py")]);
    flags.iter().filter(|f| f.starts_with("--")).all(|f| v.contains(&format!("\"{f}\"")))
}

/// The commit whose code the run ran with: the last before [start], or the first of the 40 after it whose verify.py
/// has all the run's flags. Also says when it took a later one.
pub fn commit_for(repo: &Path, start: &str, flags: &[String], run: &str, say: &mut dyn FnMut(&str)) -> Result<String> {
    let commit = git(repo, &["rev-list", "-1", &format!("--before={start}"), "HEAD"]);
    if !commit.is_empty() && has_flags(repo, &commit, flags) {
        return Ok(commit);
    }
    let later = git(repo, &["rev-list", "--reverse", &format!("--after={start}"), "HEAD"]);
    match later.split_whitespace().take(40).find(|c| has_flags(repo, c, flags)) {
        Some(c) => {
            say(&format!(
                "(the commit before the start lacks a flag of the run: taking {}, after it)",
                &c[..9.min(c.len())]
            ));
            Ok(c.to_string())
        }
        // (the time as Python's str() of it)
        None => bail!("no commit near {} has all of {run}'s flags", start.replacen('T', " ", 1)),
    }
}

/// Today's definition of the local function [name] (`local function name(` to its first line `end`).
fn helper(today: &str, name: &str) -> Option<String> {
    let s = today.find(&format!("local function {name}("))?;
    let e = s + today[s..].find("\nend\n")? + "\nend\n".len();
    Some(today[s..e].to_string())
}

/// That day's control.lua with today's exporter in place of its own (or before verify_clear where it had none) and
/// the export hooked to the build. A helper the exporter calls from outside its block ([HELPERS]) and that day's file
/// lacks goes in before it (replay.py left it out: the export failed inside the hook's pcall and the replay said only
/// "no model").
pub fn patch_control(lua: &str, today: &str) -> Result<String> {
    let a = today.find(EXPORTER_START).ok_or_else(|| anyhow!("today's control.lua has no exporter"))?;
    let b = today.find(EXPORTER_END).ok_or_else(|| anyhow!("today's control.lua has no verify_clear command"))?;
    let mut exporter = String::new();
    for h in HELPERS {
        if today[a..b].contains(&format!("{h}(")) && !lua.contains(&format!("function {h}(")) {
            let def = helper(today, h).ok_or_else(|| anyhow!("today's control.lua has no local function {h}"))?;
            exporter += &def;
            exporter += "\n";
        }
    }
    exporter += &today[a..b];
    let end = lua.find(EXPORTER_END).ok_or_else(|| anyhow!("that day's control.lua has no verify_clear command"))?;
    let mut lua = match lua.find(EXPORTER_START) {
        // (that day had an exporter already: today's replaces it, so the model carries everything the simulator reads)
        Some(s) if s < end => format!("{}{}{}", &lua[..s], exporter, &lua[end..]),
        _ => format!("{}{}{}", &lua[..end], exporter, &lua[end..]),
    };
    if !lua.contains("params.export_model then") {
        if !lua.contains(HOOK_AT) {
            bail!("that day's control.lua has no 'storage.run = run' line to hook the export to");
        }
        lua = lua.replacen(HOOK_AT, HOOK, 1);
    }
    Ok(lua)
}

/// That day's verify.py with --export-model and --export-only, where it lacks them.
pub fn patch_verify(v: &str) -> Result<String> {
    if v.contains("--export-only") {
        return Ok(v.to_string());
    }
    let anchors = [
        "    ap.add_argument(\"--export-built\"",
        "        if params.get(\"export_built\"):",
        "    report = run_game(args, bp, params, enabled, have)",
    ];
    for a in anchors {
        if !v.contains(a) {
            bail!("that day's verify.py lacks {:?}: patch the export in by hand", a.trim());
        }
    }
    let v = v.replacen(
        anchors[0],
        "    ap.add_argument(\"--export-model\", default=None)
    ap.add_argument(\"--export-only\", action=\"store_true\")
    ap.add_argument(\"--export-built\"",
        1,
    );
    let v = v.replacen(
        anchors[1],
        "        if params.get(\"export_model\"):
            exp = os.path.join(user, \"script-output\", \"flow-sim-model.json\")
            if os.path.exists(exp):
                shutil.copy(exp, params[\"export_model\"])
                print(f\"flow-sim model written to {params['export_model']}\", flush=True)
            else:
                print(\"the flow-sim model was not written\", flush=True)
            return None
        if params.get(\"export_built\"):",
        1,
    );
    let v = v.replacen(
        anchors[2],
        "    if getattr(args, \"export_model\", None):
        params[\"export_model\"] = os.path.abspath(args.export_model)
    report = run_game(args, bp, params, enabled, have)
    if report is None:
        sys.exit(0)",
        1,
    );
    Ok(v)
}

/// What that day's verify.py looks for as the game data of a job that names none, and what it looks for in a replay.
const TODAYS_RECIPES: &str = "\"data/recipes.json\"";
const NO_RECIPES: &str = "\"data/recipes.json (not there on that day)\"";

/// That day's verify.py, kept from finding today's data/recipes.json. It looks for that file (relative to the folder
/// it runs in, today's repository in a replay, then to its own tree) to tag the makers of a job's targets for the
/// flow combinators (--circuit); on its day there was none (the built-in data was src/main/resources/recipes.json),
/// so the run had no such tags, and the replay must not have them either.
pub fn without_todays_recipes(v: &str) -> String {
    v.replace(TODAYS_RECIPES, NO_RECIPES)
}

/// The checkout of [commit] in the scratch folder (made with `git worktree add --detach` unless it is there), with
/// today's exporter patched into its check and today's data/recipes.json kept out of it. (Paths in that day's tree
/// are that day's: the check and its mods were in tools/ then; today's are in mods/.)
pub fn checkout(repo: &Path, commit: &str) -> Result<PathBuf> {
    let wt = super::scratch().join(format!("replay_{}", &commit[..9.min(commit.len())]));
    if !wt.exists() {
        let st = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["worktree", "add", "--detach"])
            .arg(&wt)
            .arg(commit)
            .output()
            .context("git worktree add")?;
        if !st.status.success() {
            bail!("git worktree add {}: {}", wt.display(), String::from_utf8_lossy(&st.stderr).trim());
        }
    }
    let today = std::fs::read_to_string(repo.join("mods/factorio-optimizer-verify/control.lua"))
        .context("today's control.lua")?;
    let lp = wt.join("tools/factorio-verify/control.lua");
    let lua = std::fs::read_to_string(&lp).with_context(|| lp.display().to_string())?;
    let patched = patch_control(&lua, &today)?;
    if patched != lua {
        std::fs::write(&lp, patched)?;
    }
    let vp = wt.join("tools/factorio-verify/verify.py");
    let v = std::fs::read_to_string(&vp).with_context(|| vp.display().to_string())?;
    let patched = without_todays_recipes(&patch_verify(&v)?);
    if patched != v {
        std::fs::write(&vp, patched)?;
    }
    Ok(wt)
}

/// That day's check run in the game, export only, into [model]: the lines it printed about the model and the build.
fn export(repo: &Path, wt: &Path, dir: &Path, flags: &[String], model: &Path, say: &mut dyn FnMut(&str)) -> Result<()> {
    let vp = wt.join("tools/factorio-verify/verify.py");
    let env = fo_check::GameEnv::from_env();
    let out = std::env::temp_dir().join(format!("flow-sim-replay-{}.log", std::process::id()));
    let log = std::fs::File::create(&out)?;
    // (the run's own out folder for its plan; nothing there is written but the model)
    let target = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let model_abs = std::env::current_dir()?.join(model);
    let mut c = Command::new("python3");
    c.arg(&vp)
        .arg(&target)
        .args(flags)
        .arg("--export-model")
        .arg(&model_abs)
        .arg("--export-only")
        .current_dir(repo)
        .env("FACTORIO", &env.binary)
        .env("FACTORIO_USER_DIR", &env.user_dir)
        .env("FO_NO_IMAGES", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // (its own process group: on the time limit the check and the game it started are ended together)
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    let mut child = c.spawn().context("starting that day's verify.py (python3)")?;
    let t = Instant::now();
    let limit = Duration::from_secs(7200);
    let timed_out = loop {
        if child.try_wait()?.is_some() {
            break false;
        }
        if t.elapsed() > limit {
            let _ = Command::new("kill").arg("-TERM").arg(format!("-{}", child.id())).status();
            std::thread::sleep(Duration::from_secs(20));
            let _ = Command::new("kill").arg("-KILL").arg(format!("-{}", child.id())).status();
            let _ = child.wait();
            break true;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    for l in text.lines().filter(|l| l.contains("flow-sim model") || l.contains("built ")) {
        say(l);
    }
    if timed_out || !model.exists() {
        let n = text.chars().count();
        say(&text.chars().skip(n.saturating_sub(4000)).collect::<String>());
        bail!("no model{}", if timed_out { " (that day's check took over 2 hours)" } else { "" });
    }
    Ok(())
}

/// replay.py: lines go to [say].
pub fn replay(a: &ReplayArgs, say: &mut dyn FnMut(&str)) -> Result<()> {
    let dir = RunDir::find(&a.run);
    let cmd_path = dir.dir.join("cmd.txt");
    let cmd_text = std::fs::read_to_string(&cmd_path).with_context(|| cmd_path.display().to_string())?;
    let cmd: Vec<String> = cmd_text.split_whitespace().map(str::to_string).collect();
    let (layout, flags) = cmd.split_first().ok_or_else(|| anyhow!("{} is empty", cmd_path.display()))?;
    for bad in ["--flow-mod", "--flow"] {
        if flags.iter().any(|f| f == bad) {
            bail!("{} runs {bad}: a script with the whole game in view, which the model does not run", dir.name);
        }
    }
    let repo = repo_of(&dir.dir);
    let (start, minute) = start_of(&repo, &cmd_path)?;
    let commit = commit_for(&repo, &start, flags, &dir.name, say)?;
    say(&format!("{}: {} {}", dir.name, layout, flags.join(" ")));
    say(&format!("started {minute} UTC; code at {}", &commit[..9.min(commit.len())]));
    let wt = checkout(&repo, &commit)?;
    let model = dir.dir.join("flow_sim_replay_model.json");
    if !model.exists() {
        export(&repo, &wt, &dir.dir, flags, &model, say)?;
    }
    let mut programs = wt.join("tools/flow-combinator/programs");
    if !programs.join("flow.lua").exists() {
        // (no cells that day; the model needs the files)
        programs = repo.join("mods/flow-combinator/programs");
    }
    // (share.lua came later: that day's share program was inside the mod; the simulator runs share natively anyway)
    if !programs.join("share.lua").exists() {
        std::fs::copy(repo.join("mods/flow-combinator/programs/share.lua"), programs.join("share.lua"))?;
    }
    std::fs::write(dir.dir.join("flow_sim_replay_programs.txt"), format!("{}\n", programs.display()))?;
    if a.no_sim {
        return Ok(());
    }
    compare(
        &CompareArgs {
            run: dir.dir.display().to_string(),
            model: Some(model),
            hours: a.hours,
            programs: Some(programs.display().to_string()),
            report: None,
            data: a.data.clone(),
        },
        say,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todays_exporter_patched_in() {
        let today = format!("x\n{EXPORTER_START}\nfunction flow_sim_export(path) return 2 end\n{EXPORTER_END}, 1)\n");
        // that day without an exporter: today's goes before verify_clear, the export hooked to the build
        let old = format!("local function f()\n  storage.run = run\nend\n{EXPORTER_END}, 0)\n");
        let p = patch_control(&old, &today).unwrap();
        assert_eq!(
            p,
            format!("local function f()\n{HOOK}end\n{EXPORTER_START}\nfunction flow_sim_export(path) return 2 end\n{EXPORTER_END}, 0)\n")
        );
        // with an exporter of its own (and its hook): today's replaces it, nothing else changes
        let old2 = format!("a\n  if params.export_model then end\n{EXPORTER_START}\nold\n{EXPORTER_END}, 0)\n");
        assert_eq!(
            patch_control(&old2, &today).unwrap(),
            format!("a\n  if params.export_model then end\n{EXPORTER_START}\nfunction flow_sim_export(path) return 2 end\n{EXPORTER_END}, 0)\n")
        );
        assert!(patch_control("no hook\n", &today).is_err());
        // today's exporter calls prob_of, a local near the top of today's file: carried in where that day lacks it
        let prob = "local function prob_of(p)\n  return p.probability or 1\nend\n";
        let today2 = format!(
            "{prob}x\n{EXPORTER_START}\nfunction flow_sim_export(path) return prob_of({{}}) end\n{EXPORTER_END}, 1)\n"
        );
        let p = patch_control(&old, &today2).unwrap();
        assert_eq!(
            p,
            format!("local function f()\n{HOOK}end\n{prob}\n{EXPORTER_START}\nfunction flow_sim_export(path) return prob_of({{}}) end\n{EXPORTER_END}, 0)\n")
        );
        // (patched again, as a second replay of that day does: the same)
        assert_eq!(patch_control(&p, &today2).unwrap(), p);
        // a day that has it keeps its own
        let has = format!("{prob}{old}");
        assert_eq!(patch_control(&has, &today2).unwrap().matches("function prob_of(").count(), 1);
        // verify.py: the options and the early return where it lacks them; one that has them is left alone
        let v = "    ap.add_argument(\"--export-built\", x)\n        if params.get(\"export_built\"):\n    report = run_game(args, bp, params, enabled, have)\n";
        let pv = patch_verify(v).unwrap();
        assert!(pv.contains("ap.add_argument(\"--export-only\", action=\"store_true\")"));
        assert!(pv.contains("    if report is None:\n        sys.exit(0)"));
        assert_eq!(patch_verify(&pv).unwrap(), pv);
        assert!(patch_verify("nothing").is_err());
    }

    #[test]
    fn todays_recipes_kept_out() {
        // the two lookups every day's verify.py has (--circuit, --flow-mod), and nothing else changed
        let v = "x = 1\n        data_file = find_file((job or {}).get(\"data\") or \"data/recipes.json\")\n";
        let p = without_todays_recipes(v);
        assert_eq!(
            p,
            "x = 1\n        data_file = find_file((job or {}).get(\"data\") or \"data/recipes.json (not there on that day)\")\n"
        );
        // (patched again, as a second replay of that day does: the same)
        assert_eq!(without_todays_recipes(&p), p);
        // today's file is there, and what that day's check looks for instead is not
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(root.join("data/recipes.json").exists());
        assert!(!root.join(NO_RECIPES.trim_matches('"')).exists());
    }

    #[test]
    fn times() {
        let t = std::time::UNIX_EPOCH + Duration::from_secs(1_764_439_378);
        assert_eq!(iso(t), "2025-11-29T18:02:58+00:00");
        assert_eq!(epoch_of("2025-11-29T18:02:58+00:00"), Some(1_764_439_378));
        assert_eq!(epoch_of("2025-11-29T19:02:58+01:00"), Some(1_764_439_378));
        assert_eq!(epoch_of("2025-11-29T18:02:58.250000+00:00"), Some(1_764_439_378));
        let t = std::time::UNIX_EPOCH + Duration::from_micros(1_764_439_378_000_250);
        assert_eq!(iso(t), "2025-11-29T18:02:58.000250+00:00");
        assert_eq!(epoch_of("2024-02-29T00:00:00+00:00"), Some(1_709_164_800));
        assert_eq!(iso(std::time::UNIX_EPOCH + Duration::from_secs(1_709_164_800)), "2024-02-29T00:00:00+00:00");
    }
}
