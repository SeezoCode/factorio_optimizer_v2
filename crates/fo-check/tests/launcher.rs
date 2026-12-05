//! The launcher against a fake game: a shell script in the game's place that records its command line, makes a save
//! on --create and, as a server, says it has RCON up and waits for /quit; and a thread in the test that answers on the
//! RCON port the launcher chose as the check's mod would (/verify_clear, /verify_append, /verify_start,
//! /verify_status, /server-save), writing the report and the save where the game writes them.

mod common;

use common::{root, scratch};
use fo_check::inputs::{CheckInputs, GameEnv};
use fo_check::launch::{check, run_game, CheckEnd, Control, GameEnd};
use fo_check::mods::mods_for;
use fo_check::options::Options;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const SCRIPT: &str = r#"#!/bin/sh
D='@DIR@'
printf '%s\n' "$*" >> "$D/calls.txt"
prev=
for a in "$@"; do
  if [ "$prev" = "--create" ]; then
    @CREATE@
  fi
  prev=$a
done
@START@
"#;

const CREATE_OK: &str = r#"echo "fresh save" > "$a"; exit 0"#;
const START_OK: &str = r#"echo "   0.900 Info RemoteCommandProcessor.cpp:133: Starting RCON interface at IP ADDR:({0.0.0.0:0})"
i=0
while [ ! -e "$D/quit" ] && [ $i -lt 900 ]; do sleep 0.1; i=$((i+1)); done
echo "   9.000 Goodbye""#;

/// A fake game in a folder of its own: the script, the user folder (no mods installed), what it was called with.
struct FakeGame {
    dir: PathBuf,
}

impl FakeGame {
    fn new(name: &str, create: &str, start: &str) -> FakeGame {
        let dir = scratch(name);
        std::fs::create_dir_all(dir.join("user/mods")).unwrap();
        let script =
            SCRIPT.replace("@DIR@", &dir.display().to_string()).replace("@CREATE@", create).replace("@START@", start);
        let bin = dir.join("factorio");
        std::fs::write(&bin, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGame { dir }
    }

    fn env(&self) -> GameEnv {
        GameEnv { binary: self.dir.join("factorio"), user_dir: self.dir.join("user"), repo: root() }
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("calls.txt")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// Answers on the RCON port of the server it was started as, as [mod_] says.
    fn serve(&self, mod_: Mod) -> JoinHandle<Seen> {
        let dir = self.dir.clone();
        std::thread::spawn(move || serve(&dir, mod_))
    }
}

impl Drop for FakeGame {
    fn drop(&mut self) {
        let _ = std::fs::write(self.dir.join("quit"), "");
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the check's mod answers: /verify_start's reply, /verify_status's replies in turn (the last one again after
/// them), the report it writes when the check is done, and the files it writes on /verify_start.
#[derive(Clone, Default)]
struct Mod {
    started: Value,
    statuses: Vec<Value>,
    report: Value,
    built: Option<String>,
    model: Option<String>,
}

/// What the fake game saw.
#[derive(Debug, Default)]
struct Seen {
    commands: Vec<String>,
    blueprint: String,
    params: Value,
    password: String,
    work: PathBuf,
}

fn arg_after<'a>(args: &'a [&'a str], flag: &str) -> &'a str {
    args.iter().position(|a| *a == flag).map(|i| args[i + 1]).unwrap_or_else(|| panic!("no {flag} in {args:?}"))
}

fn read_packet(s: &mut TcpStream) -> Option<(i32, i32, String)> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).ok()?;
    let mut rest = vec![0u8; i32::from_le_bytes(len) as usize];
    s.read_exact(&mut rest).ok()?;
    let id = i32::from_le_bytes(rest[0..4].try_into().unwrap());
    let kind = i32::from_le_bytes(rest[4..8].try_into().unwrap());
    Some((id, kind, String::from_utf8_lossy(&rest[8..rest.len() - 2]).into_owned()))
}

fn reply(s: &mut TcpStream, id: i32, body: &str) {
    let mut p = vec![];
    p.extend_from_slice(&(body.len() as i32 + 10).to_le_bytes());
    p.extend_from_slice(&id.to_le_bytes());
    p.extend_from_slice(&0i32.to_le_bytes());
    p.extend_from_slice(body.as_bytes());
    p.extend_from_slice(b"\0\0");
    s.write_all(&p).unwrap();
}

fn serve(dir: &Path, m: Mod) -> Seen {
    // The server's command line: where its RCON port is, the password, the work folder.
    let t = Instant::now();
    let line = loop {
        let calls = std::fs::read_to_string(dir.join("calls.txt")).unwrap_or_default();
        if let Some(l) = calls.lines().find(|l| l.contains("--start-server")) {
            break l.to_string();
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the server was never started");
        std::thread::sleep(Duration::from_millis(50));
    };
    let args: Vec<&str> = line.split(' ').collect();
    let port: u16 = arg_after(&args, "--rcon-bind").strip_prefix("127.0.0.1:").unwrap().parse().unwrap();
    let mut seen = Seen {
        password: arg_after(&args, "--rcon-password").to_string(),
        work: Path::new(arg_after(&args, "--start-server")).parent().unwrap().to_path_buf(),
        ..Default::default()
    };
    let user = seen.work.join("user");
    let out = user.join("script-output");
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (mut s, _) = listener.accept().unwrap();
    let (id, kind, pw) = read_packet(&mut s).unwrap();
    assert_eq!((kind, &pw), (3, &seen.password));
    reply(&mut s, id, "");
    let mut statuses = m.statuses.iter();
    let mut last = Value::Null;
    while let Some((id, kind, text)) = read_packet(&mut s) {
        assert_eq!(kind, 2);
        let (cmd, rest) = text.split_once(' ').unwrap_or((&text, ""));
        seen.commands.push(cmd.to_string());
        let answer = match cmd {
            "/verify_clear" => {
                seen.blueprint.clear();
                String::new()
            }
            "/verify_append" => {
                seen.blueprint.push_str(rest);
                String::new()
            }
            "/verify_start" => {
                seen.params = serde_json::from_str(rest).unwrap();
                std::fs::create_dir_all(&out).unwrap();
                if let Some(b) = &m.built {
                    std::fs::write(out.join("factorio-optimizer-built.txt"), b).unwrap();
                }
                if let Some(b) = &m.model {
                    std::fs::write(out.join("flow-sim-model.json"), b).unwrap();
                }
                format!("[verify] started\n{}", m.started)
            }
            "/verify_status" => {
                if let Some(st) = statuses.next() {
                    last = st.clone();
                }
                if last["phase"] == "done" {
                    std::fs::create_dir_all(&out).unwrap();
                    std::fs::write(out.join("factorio-optimizer-verify.json"), m.report.to_string()).unwrap();
                }
                last.to_string()
            }
            "/server-save" => {
                assert_eq!(rest, "verify-checkpoint");
                std::fs::write(user.join("saves/verify-checkpoint.zip"), "checkpoint save").unwrap();
                let mut log = std::fs::OpenOptions::new().append(true).open(seen.work.join("factorio.log")).unwrap();
                writeln!(log, "  12.000 Info AppManagerStates.cpp:2104: Saving finished").unwrap();
                String::new()
            }
            "/quit" => {
                std::fs::write(dir.join("quit"), "").unwrap();
                reply(&mut s, id, "");
                break;
            }
            other => panic!("unexpected command {other}"),
        };
        reply(&mut s, id, &answer);
    }
    seen
}

/// Lines said, and a stop flag that is set once a line starting with [stop_at] is said.
struct Said {
    lines: Mutex<Vec<String>>,
    stop: AtomicBool,
    stop_at: Option<&'static str>,
}

impl Said {
    fn new(stop_at: Option<&'static str>) -> Said {
        Said { lines: Mutex::new(vec![]), stop: AtomicBool::new(false), stop_at }
    }

    fn on_line(&self, l: &str) {
        if self.stop_at.is_some_and(|s| l.starts_with(s)) {
            self.stop.store(true, Ordering::Relaxed);
        }
        self.lines.lock().unwrap().push(l.to_string());
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    fn has(&self, prefix: &str) -> bool {
        self.lines().iter().any(|l| l.starts_with(prefix))
    }
}

fn status(phase: &str, game_s: i64) -> Value {
    json!({"phase": phase, "game_s": game_s, "total_s": 120})
}

fn started() -> Value {
    json!({"build": {"revived": 10, "ghosts": 10, "power_networks": 1}, "machines": 3, "warnings": ["no room"]})
}

/// The work folder the launcher kept (--keep), from its line.
fn kept(said: &Said) -> PathBuf {
    let l = said.lines().into_iter().find(|l| l.starts_with("work folder kept: ")).expect("the work folder kept");
    PathBuf::from(&l["work folder kept: ".len()..])
}

#[test]
fn a_check_runs_to_its_verdict() {
    let game = FakeGame::new("launch-check", CREATE_OK, START_OK);
    let run = scratch("launch-check-run");
    for f in ["job.json", "plan/plan.json", "emit/ports.json", "emit/test_output_string.txt"] {
        std::fs::create_dir_all(run.join(f).parent().unwrap()).unwrap();
        std::fs::copy(root().join("tests/golden/check/runs/t3").join(f), run.join(f)).unwrap();
    }
    let inputs = CheckInputs::from_run_folder(&run).unwrap();
    let o = Options::from_flags(&["--warmup", "60", "--measure", "60", "--keep"]).unwrap();
    // (Lua writes an empty list as {}.)
    let report = json!({
        "build": {"revived": 10, "ghosts": 10, "blueprint_entities": 10, "power_networks": 1, "failed": {}},
        "measured_s": 60, "warmup_s": 60, "machines": {}, "stuck_inserters": {}, "stuck_belts": {}, "warnings": {},
        "inserters": 0, "belts": 0,
        "outputs": [{"x": 13.5, "y": -0.5, "per_s": {"automation-science-pack": 0.5}},
                    {"x": 14.5, "y": 17.5, "per_s": {"logistic-science-pack": 0.5}}],
        "inputs": [{"x": -0.5, "y": 0.5, "per_s": {"copper-plate": 1.25}}, {"x": -0.5, "y": 13.5, "per_s": {"iron-plate": 3.75}}]
    });
    let fake = game.serve(Mod {
        started: started(),
        statuses: vec![status("warmup", 0), status("measure", 60), status("done", 120)],
        report,
        ..Default::default()
    });
    let said = Said::new(None);
    let on_line = |l: &str| said.on_line(l);
    let ctl = Control { on_line: &on_line, stop: &said.stop };
    let end = check(&inputs, &o, &game.env(), &ctl).unwrap();
    let seen = fake.join().unwrap();
    let CheckEnd::Done(r) = end else { panic!("not done: {end:?}") };
    assert!(r.verdict.passed, "{:?}\n{}", r.verdict.fails, said.lines().join("\n"));
    // The report as written next to the run: the lists made lists, the mods and the start's reply added.
    let path = run.join("check/verify_report.json");
    assert_eq!(r.report_path.as_deref(), Some(path.as_path()));
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(written, r.report);
    assert_eq!(written["machines"], json!([]));
    assert_eq!(written["warnings"], json!([]));
    assert_eq!(written["started"], started());
    assert_eq!(written["mods"], json!(["base", "elevated-rails", "quality", "recycler", "space-age"]));
    assert!(std::fs::read_to_string(&path).unwrap().starts_with("{\n \"build\": {\n  \"revived\": 10,"));
    // The params and the blueprint as sent.
    assert_eq!(seen.blueprint, inputs.blueprint);
    assert_eq!(seen.params["warmup_s"].as_f64(), Some(60.0));
    assert_eq!(seen.params["targets"], json!(["automation-science-pack", "logistic-science-pack"]));
    assert_eq!(
        seen.commands,
        [
            "/verify_clear",
            "/verify_append",
            "/verify_start",
            "/verify_status",
            "/verify_status",
            "/verify_status",
            "/quit"
        ]
    );
    let lines = said.lines();
    assert!(said.has(
        "server up (base, elevated-rails, quality, recycler, space-age); sending the blueprint (2,201 characters)"
    ));
    // (The times as the options give them: floats.)
    assert!(
        said.has("built 10 of 10 entities, 3 machines, 1 power networks; running 60.0 s warm-up + 60.0 s measuring")
    );
    assert!(said.has("  warmup: 0 of 120 game seconds ("));
    assert!(said.has("  measure: 60 of 120 game seconds ("));
    assert!(said.has("Build: 10 of 10 entities built"));
    assert_eq!(
        lines[lines.len() - 3..],
        [format!("full report: {}", path.display()), String::new(), "PASS".to_string()]
    );
    // The game's folders: the mods enabled, the verify mod beside them, a data folder of its own, the server's settings.
    let work = kept(&said);
    assert_eq!(work, seen.work);
    let mod_list: Value =
        serde_json::from_str(&std::fs::read_to_string(work.join("mods/mod-list.json")).unwrap()).unwrap();
    assert_eq!(
        mod_list,
        json!({"mods": [{"name": "base", "enabled": true}, {"name": "elevated-rails", "enabled": true},
                        {"name": "quality", "enabled": true}, {"name": "recycler", "enabled": true},
                        {"name": "space-age", "enabled": true}, {"name": "factorio-optimizer-verify", "enabled": true}]})
    );
    let verify_mod = work.join("mods/factorio-optimizer-verify_0.1.0");
    assert!(verify_mod.join("control.lua").exists() && verify_mod.join("info.json").exists());
    assert!(!verify_mod.join("verify.py").exists() && !verify_mod.join("__pycache__").exists());
    assert_eq!(
        std::fs::read_to_string(work.join("config.ini")).unwrap(),
        format!("[path]\nread-data=__PATH__system-read-data__\nwrite-data={}\n", work.join("user").display())
    );
    let settings: Value =
        serde_json::from_str(&std::fs::read_to_string(work.join("server-settings.json")).unwrap()).unwrap();
    assert_eq!(settings["auto_pause"], json!(false));
    assert_eq!(settings["visibility"], json!({"public": false, "lan": false}));
    // The game's command lines: a new save, then the server on it.
    let w = work.display().to_string();
    let base = format!("--config {w}/config.ini --mod-directory {w}/mods");
    let calls = game.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0], format!("{base} --create {w}/verify.zip"));
    let start = format!("{base} --start-server {w}/verify.zip --server-settings {w}/server-settings.json --port ");
    assert!(calls[1].starts_with(&start), "{}", calls[1]);
    assert!(
        calls[1].contains(" --rcon-bind 127.0.0.1:")
            && calls[1].ends_with(&format!(" --rcon-password {}", seen.password))
    );
    assert_eq!(seen.password.len(), 20);
    assert_eq!(std::fs::read_to_string(work.join("verify.zip")).unwrap(), "fresh save\n");
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&run);
}

#[test]
fn the_blueprint_goes_in_chunks_and_the_built_copy_and_model_come_back() {
    let game = FakeGame::new("launch-chunks", CREATE_OK, START_OK);
    let env = game.env();
    let sel = mods_for("", true, None, &env).unwrap();
    assert_eq!(sel.enabled, ["base"]);
    let bp: String = (0..7000).map(|i| (b'a' + (i % 26) as u8) as char).collect();
    let built_to = game.dir.join("built.txt");
    let model_to = game.dir.join("model.json");
    let params = json!({"warmup_s": 60, "measure_s": 60, "export_built": built_to.display().to_string(),
                        "export_model": model_to.display().to_string()});
    let fake = game.serve(Mod {
        started: started(),
        statuses: vec![status("done", 120)],
        built: Some("0eNbuilt".into()),
        model: Some("{\"model\": 1}".into()),
        ..Default::default()
    });
    let said = Said::new(None);
    let on_line = |l: &str| said.on_line(l);
    let ctl = Control { on_line: &on_line, stop: &said.stop };
    // --export-only: the model is written and nothing is run (the built copy is still copied); --resume without a
    // checkpoint folder starts afresh.
    let o = Options::from_flags(&["--export-only", "--resume"]).unwrap();
    let end = run_game(&o, &bp, &params, &sel, &env, None, &ctl).unwrap();
    let seen = fake.join().unwrap();
    assert!(matches!(end, GameEnd::ExportOnly), "{end:?}");
    assert_eq!(seen.blueprint, bp);
    assert_eq!(seen.params, params);
    assert_eq!(
        seen.commands,
        ["/verify_clear", "/verify_append", "/verify_append", "/verify_append", "/verify_start", "/quit"]
    );
    assert_eq!(std::fs::read_to_string(&built_to).unwrap(), "0eNbuilt");
    assert_eq!(std::fs::read_to_string(&model_to).unwrap(), "{\"model\": 1}");
    assert_eq!(
        said.lines(),
        [
            "resume: no checkpoint found, starting afresh".to_string(),
            "server up (base); sending the blueprint (7,000 characters)".into(),
            "built 10 of 10 entities, 3 machines, 1 power networks; running 60 s warm-up + 60 s measuring".into(),
            format!("built copy written to {}", built_to.display()),
            format!("flow-sim model written to {} (12 bytes)", model_to.display()),
        ]
    );
    // The work folder is gone without --keep.
    assert!(!seen.work.exists());
}

#[test]
fn a_stopped_check_saves_a_checkpoint_and_resumes_from_it() {
    let out = scratch("launch-resume-out");
    let params = json!({"warmup_s": 60, "measure_s": 60});
    let bp = "0eNblueprint";
    // Stopped once measuring: saved at the next status (90 game seconds).
    let game = FakeGame::new("launch-stop", CREATE_OK, START_OK);
    let sel = mods_for("", true, None, &game.env()).unwrap();
    let fake = game.serve(Mod {
        started: started(),
        statuses: vec![status("warmup", 0), status("measure", 60), status("measure", 90), status("done", 120)],
        ..Default::default()
    });
    let said = Said::new(Some("  measure: 60"));
    let on_line = |l: &str| said.on_line(l);
    let ctl = Control { on_line: &on_line, stop: &said.stop };
    let o = Options::from_flags(&["--checkpoint-min", "0"]).unwrap();
    let end = run_game(&o, bp, &params, &sel, &game.env(), Some(&out), &ctl).unwrap();
    let seen = fake.join().unwrap();
    assert!(matches!(end, GameEnd::Stopped), "{end:?}");
    assert_eq!(seen.commands[seen.commands.len() - 3..], ["/verify_status", "/server-save", "/quit"]);
    let ck = out.join("checkpoint");
    assert_eq!(std::fs::read_to_string(ck.join("verify.zip")).unwrap(), "checkpoint save");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(ck.join("checkpoint.json")).unwrap()).unwrap();
    assert_eq!(saved["started"], started());
    assert_eq!((saved["game_s"].clone(), saved["phase"].clone()), (json!(90), json!("measure")));
    let saved_at = saved["saved_at"].as_str().unwrap().to_string();
    assert!(saved_at.ends_with(" UTC") && saved_at.len() == 23, "{saved_at}");
    assert!(!ck.join("verify.zip.tmp").exists() && !ck.join("checkpoint.json.tmp").exists());
    assert!(said.has("  checkpoint at 90 game seconds (15 bytes, "), "{:?}", said.lines());
    assert_eq!(said.lines().last().unwrap(), "stopped at 90 game seconds");
    drop(game);

    // --resume: the server starts on the checkpoint's save (no new game, no blueprint sent) and goes on from it, with a
    // checkpoint every --checkpoint-min.
    let game = FakeGame::new("launch-resume", CREATE_OK, START_OK);
    let fake = game.serve(Mod {
        started: Value::Null,
        statuses: vec![status("measure", 100), status("measure", 110), status("done", 120)],
        report: json!({"machines": [], "measured_s": 60}),
        ..Default::default()
    });
    let said = Said::new(None);
    let on_line = |l: &str| said.on_line(l);
    let ctl = Control { on_line: &on_line, stop: &said.stop };
    let o = Options::from_flags(&["--resume", "--checkpoint-min", "0.0001", "--keep"]).unwrap();
    let end = run_game(&o, bp, &params, &sel, &game.env(), Some(&out), &ctl).unwrap();
    let seen = fake.join().unwrap();
    let GameEnd::Report(r) = end else { panic!("no report: {end:?}") };
    assert_eq!(r["started"], started(), "the start's reply comes from the checkpoint");
    assert_eq!(r["measured_s"], json!(60));
    let calls = game.calls();
    assert_eq!(calls.len(), 1, "no new game: {calls:?}");
    assert!(calls[0].contains(" --start-server "));
    assert_eq!(std::fs::read_to_string(seen.work.join("verify.zip")).unwrap(), "checkpoint save");
    assert!(!seen.commands.iter().any(|c| c.starts_with("/verify_start") || c.starts_with("/verify_append")));
    assert!(seen.commands.contains(&"/server-save".to_string()));
    assert_eq!(
        said.lines()[0],
        format!("server up (base); resumed from the checkpoint at 90 game seconds (measure, saved {saved_at})")
    );
    // (A checkpoint before a status once --checkpoint-min passed: the checkpoint is the resumed run's own now.)
    assert!(said.has("  checkpoint at 1"), "{:?}", said.lines());
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(ck.join("checkpoint.json")).unwrap()).unwrap();
    assert!(saved["game_s"].as_i64().unwrap() >= 100, "{saved}");
    assert_eq!(saved["started"], started());
    let _ = std::fs::remove_dir_all(kept(&said));
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn games_that_fail() {
    let params = json!({"warmup_s": 60, "measure_s": 60});
    let said = Said::new(None);
    let on_line = |l: &str| said.on_line(l);
    let ctl = Control { on_line: &on_line, stop: &said.stop };
    let o = Options::from_flags::<&str>(&[]).unwrap();

    let game = FakeGame::new("launch-no-create", r#"echo "boom: no data"; exit 1"#, START_OK);
    let sel = mods_for("", true, None, &game.env()).unwrap();
    let e = run_game(&o, "0eN", &params, &sel, &game.env(), None, &ctl).unwrap_err().to_string();
    assert_eq!(e, "creating the game failed:\nboom: no data\n");

    let game = FakeGame::new("launch-no-server", CREATE_OK, r#"echo "Error: the map is broken"; exit 1"#);
    let e = run_game(&o, "0eN", &params, &sel, &game.env(), None, &ctl).unwrap_err().to_string();
    assert!(e.starts_with("the server did not start (log in "), "{e}");
    assert!(e.ends_with("factorio.log):\nError: the map is broken\n"), "{e}");

    let game = FakeGame::new("launch-no-start", CREATE_OK, START_OK);
    let fake = game.serve(Mod { started: json!({"error": "the blueprint string is not valid"}), ..Default::default() });
    let e = run_game(&o, "0eN", &params, &sel, &game.env(), None, &ctl).unwrap_err().to_string();
    let seen = fake.join().unwrap();
    assert!(e.starts_with("verify failed to start: the blueprint string is not valid (log in "), "{e}");
    assert_eq!(seen.commands.last().unwrap(), "/quit", "the server is shut down");

    // A game binary that is not there.
    let mut env = game.env();
    env.binary = game.dir.join("missing");
    let e = run_game(&o, "0eN", &params, &sel, &env, None, &ctl).unwrap_err().to_string();
    assert_eq!(e, format!("starting {}", env.binary.display()));
}
