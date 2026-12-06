//! The tools for a running check (live.rs) without a game: a check's record found by its out folder, that folder's
//! name or a port and password; a query over a stand-in RCON server; a check asked to stop; the work folders no check
//! uses removed.

mod common;

use common::scratch;
use fo_check::live::{self, Found, Running, CHECK_FILE, STOP_FILE, WORK_PREFIX};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

/// The process id of a process that has ended (and was reaped), so no check of it runs.
fn dead_pid() -> u32 {
    let mut c = Command::new("true").spawn().unwrap();
    let pid = c.id();
    c.wait().unwrap();
    pid
}

/// A process that runs until it is ended or [stop_file] appears (reaped by a thread of its own, so that once ended it
/// is gone, not a zombie that still answers `kill -0`).
fn stand_in_launcher(stop_file: &Path) -> (u32, std::thread::JoinHandle<std::process::ExitStatus>) {
    let script = format!("while [ ! -e '{}' ]; do sleep 0.1; done", stop_file.display());
    let mut c: Child = Command::new("sh").args(["-c", &script]).spawn().unwrap();
    let pid = c.id();
    (pid, std::thread::spawn(move || c.wait().unwrap()))
}

fn record(tmp: &Path, letters: &str, json: &str) -> PathBuf {
    let w = tmp.join(format!("{WORK_PREFIX}{letters}"));
    std::fs::create_dir_all(&w).unwrap();
    std::fs::write(w.join(CHECK_FILE), json).unwrap();
    w
}

#[test]
fn a_check_is_found_by_its_out_folder_its_name_or_port_and_password() {
    let d = scratch("live-find");
    let tmp = d.join("tmp");
    let run = d.join("runs/t3_rust");
    std::fs::create_dir_all(run.join("check")).unwrap();
    let old = d.join("solves/van_chem");
    std::fs::create_dir_all(&old).unwrap();

    // A check of a Rust run folder (its out folder is the run's check/), recorded as the launcher records it.
    let w1 = tmp.join(format!("{WORK_PREFIX}AbCdEfGh"));
    std::fs::create_dir_all(&w1).unwrap();
    live::register(&w1, Some(&run.join("check")), None, "2026-12-06 01:00:00 UTC").unwrap();
    // Its game is not up yet: the check cannot be asked anything.
    let checks = live::running_in(&tmp);
    assert_eq!(checks.len(), 1);
    let err = live::find_in("t3_rust", &checks).unwrap_err().to_string();
    assert!(err.contains("has no server yet"), "{err}");
    live::register(&w1, Some(&run.join("check")), Some((std::process::id(), 34197, "pw1")), "2026-12-06 01:00:00 UTC")
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(w1.join(CHECK_FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the record holds the RCON password: the owner's only");
    }
    // A check of a Kotlin run folder (verify.py's layout: the run folder is the out folder).
    let old_out = old.canonicalize().unwrap();
    record(
        &tmp,
        "ijklmnop",
        &format!(
            r#"{{"launcher_pid": {}, "game_pid": {}, "port": 40000, "password": "pw2", "out": "{}", "started": "s"}}"#,
            std::process::id(),
            dead_pid(),
            old_out.display()
        ),
    );
    // A check that ended (neither its launcher nor its game runs), a folder without a record, another folder.
    record(&tmp, "qrstuvwx", &format!(r#"{{"launcher_pid": {}, "out": "{}"}}"#, dead_pid(), old_out.display()));
    std::fs::create_dir_all(tmp.join(format!("{WORK_PREFIX}norecord"))).unwrap();
    std::fs::create_dir_all(tmp.join("factorio-other")).unwrap();

    let checks = live::running_in(&tmp);
    assert_eq!(checks.len(), 2, "{checks:?}");
    let first = Found {
        port: 34197,
        password: "pw1".into(),
        out: Some(run.join("check").canonicalize().unwrap()),
        work: Some(w1.clone()),
    };
    // By the run folder, by its check/ folder, by the run's name.
    assert_eq!(live::find_in(run.to_str().unwrap(), &checks).unwrap(), first);
    assert_eq!(live::find_in(run.join("check").to_str().unwrap(), &checks).unwrap(), first);
    assert_eq!(live::find_in("t3_rust", &checks).unwrap(), first);
    // The Kotlin run by its folder and its name; a check whose game runs though its launcher is gone would count too.
    let second = Found {
        port: 40000,
        password: "pw2".into(),
        out: Some(old_out.clone()),
        work: Some(tmp.join(format!("{WORK_PREFIX}ijklmnop"))),
    };
    assert_eq!(live::find_in(old.to_str().unwrap(), &checks).unwrap(), second);
    assert_eq!(live::find_in("van_chem", &checks).unwrap(), second);
    // A port and password as given.
    assert_eq!(
        live::find_in("27015:secret", &checks).unwrap(),
        Found { port: 27015, password: "secret".into(), out: None, work: None }
    );
    // A name no running check has: the running ones are listed.
    let err = live::find_in("py3_L5", &checks).unwrap_err().to_string();
    assert!(err.starts_with("no running game check of py3_L5 (running: "), "{err}");
    assert!(err.contains("rcon port 34197") && err.contains("rcon port 40000"), "{err}");

    let lines = live::describe(&checks);
    assert!(lines[0].starts_with(&format!(
        "{} (launcher {}, game {}",
        first.out.as_ref().unwrap().display(),
        std::process::id(),
        std::process::id()
    )));
    assert!(lines[0].contains("started 2026-12-06 01:00:00 UTC"), "{}", lines[0]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn set_replaces_whole_words() {
    // As live.py's re.sub(r"\bNAME\b", ...) for a name of letters, digits and underscores.
    assert_eq!(
        live::substitute("local ITEMS = ITEMS_X or ITEMS; x.ITEMS(ITEMS)", "ITEMS", "{\"a\"}"),
        "local {\"a\"} = ITEMS_X or {\"a\"}; x.{\"a\"}({\"a\"})"
    );
    assert_eq!(live::substitute("aaa aa", "aa", "b"), "aaa b");
    // A name that starts with another character is replaced wherever it stands: the regex's \b only matched it after
    // a letter ("x@pos"), never at the start of a word ("(@pos").
    assert_eq!(live::substitute("f(@pos) x@pos @pos", "@pos", "{1,2}"), "f({1,2}) x{1,2} {1,2}");
    assert_eq!(live::substitute("same", "", "x"), "same");
    assert_eq!(live::command_for("rcon.print(1)", None), "/silent-command rcon.print(1)");
    assert_eq!(
        live::command_for("rcon.print(1)\n-- a comment\nrcon.print(2) -- at the end", Some(live::VERIFY_MOD)),
        "/silent-command __factorio-optimizer-verify__ rcon.print(1)\n-- a comment\nrcon.print(2) -- at the end"
    );
}

/// An RCON server that takes the login, answers the first command with nothing and later ones with their text; it
/// returns the commands it got.
fn stand_in_rcon(listener: TcpListener) -> std::thread::JoinHandle<Vec<String>> {
    stand_in_rcon_with(listener, |n, _| if n == 0 { String::new() } else { format!("{{\"n\": {n}}}\n") })
}

/// An RCON server that takes the login and answers the [n]th command [text] with [answer](n, text); it returns the
/// commands it got.
fn stand_in_rcon_with(
    listener: TcpListener,
    answer: impl Fn(usize, &str) -> String + Send + 'static,
) -> std::thread::JoinHandle<Vec<String>> {
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let read = |s: &mut TcpStream| -> Option<(i32, i32, String)> {
            let mut len = [0u8; 4];
            s.read_exact(&mut len).ok()?;
            let mut rest = vec![0u8; i32::from_le_bytes(len) as usize];
            s.read_exact(&mut rest).ok()?;
            let id = i32::from_le_bytes(rest[0..4].try_into().unwrap());
            let kind = i32::from_le_bytes(rest[4..8].try_into().unwrap());
            Some((id, kind, String::from_utf8_lossy(&rest[8..rest.len() - 2]).into_owned()))
        };
        let reply = |s: &mut TcpStream, id: i32, body: &str| {
            let mut p = vec![];
            p.extend_from_slice(&(body.len() as i32 + 10).to_le_bytes());
            p.extend_from_slice(&id.to_le_bytes());
            p.extend_from_slice(&0i32.to_le_bytes());
            p.extend_from_slice(body.as_bytes());
            p.extend_from_slice(b"\0\0");
            s.write_all(&p).unwrap();
        };
        let (id, kind, pw) = read(&mut s).unwrap();
        assert_eq!((kind, pw.as_str()), (3, "pw"));
        reply(&mut s, id, "");
        let mut got = vec![];
        while let Some((id, _, text)) = read(&mut s) {
            let a = answer(got.len(), &text);
            got.push(text);
            reply(&mut s, id, &a);
        }
        got
    })
}

#[test]
fn export_live_copies_what_the_game_wrote_to_the_check_out_folder() {
    let d = scratch("live-export");
    let out = d.join("runs/t3/check");
    let work = d.join(format!("{WORK_PREFIX}exporting"));
    let script_output = work.join("user/script-output");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::create_dir_all(&script_output).unwrap();
    // A game that writes the export as the command runs, and says so with its tick.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let so = script_output.clone();
    let server = stand_in_rcon_with(listener, move |_, _| {
        std::fs::write(so.join(live::EXPORT_LIVE_FILE), "{\"version\": 1}").unwrap();
        "wrote flow-sim-live.json (3 entities, 14 bytes) tick 4321\n".into()
    });
    let c = Found { port, password: "pw".into(), out: Some(out.clone()), work: Some(work.clone()) };
    let mut said = vec![];
    let dst = live::export_live(&c, None, &mut |l| said.push(l.to_string())).unwrap();
    assert_eq!(dst, out.join("flow_sim_live_4321.json"));
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "{\"version\": 1}");
    assert_eq!(
        said,
        vec![
            "wrote flow-sim-live.json (3 entities, 14 bytes) tick 4321".to_string(),
            format!("written {} 14 bytes", dst.display())
        ]
    );
    assert_eq!(
        server.join().unwrap(),
        vec![format!("/silent-command __{}__ {}", live::VERIFY_MOD, live::EXPORT_LIVE_LUA)]
    );

    // A check without a run (the export says "no run", and still its tick): the file left from before is not taken.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = stand_in_rcon_with(listener, |_, _| "no run tick 99\n".into());
    std::fs::write(script_output.join(live::EXPORT_LIVE_FILE), "old").unwrap();
    let c = Found { port, password: "pw".into(), out: Some(out.clone()), work: Some(work.clone()) };
    let err = live::export_live(&c, Some(&d.join("x.json")), &mut |_| {}).unwrap_err().to_string();
    assert_eq!(err, "the export did not come: no run tick 99");
    assert!(!d.join("x.json").exists());
    assert_eq!(server.join().unwrap().len(), 1);
    // Named by port and password, the check's work folder is unknown.
    let c = Found { port, password: "pw".into(), out: None, work: None };
    assert!(live::export_live(&c, None, &mut |_| {}).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_query_is_asked_again_when_its_first_reply_is_empty() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = stand_in_rcon(listener);
    let reply = live::query(port, "pw", "rcon.print(helpers.table_to_json({n = 1}))", Some("flow-combinator")).unwrap();
    assert_eq!(reply, "{\"n\": 1}\n");
    let got = server.join().unwrap();
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|c| c == "/silent-command __flow-combinator__ rcon.print(helpers.table_to_json({n = 1}))"));
}

#[test]
fn stop_asks_first_and_ends_a_check_that_does_not_stop() {
    let d = scratch("live-stop");
    let out = d.join("runs/t3");
    std::fs::create_dir_all(&out).unwrap();
    let out = out.canonicalize().unwrap();
    let w = d.join(format!("{WORK_PREFIX}stopping"));
    std::fs::create_dir_all(&w).unwrap();

    // A check that ends when its stop file appears (as the launcher does after its checkpoint).
    let (pid, ended) = stand_in_launcher(&w.join(STOP_FILE));
    let checks = vec![Running {
        work: w.clone(),
        launcher_pid: pid,
        game_pid: None,
        port: Some(1),
        password: Some("x".into()),
        out: Some(out.clone()),
        started: String::new(),
    }];
    let said = live::stop_in("t3", &checks, false, Duration::from_secs(30)).unwrap();
    assert!(said.starts_with("stopped the check of t3 ("), "{said}");
    assert!(ended.join().unwrap().success());

    // One that does not: it is ended once the wait is over.
    let (pid, ended) = stand_in_launcher(&d.join("never"));
    let _ = std::fs::remove_file(w.join(STOP_FILE));
    let checks = vec![Running { launcher_pid: pid, ..checks[0].clone() }];
    let said = live::stop_in(out.to_str().unwrap(), &checks, false, Duration::from_secs(1)).unwrap();
    assert!(w.join(STOP_FILE).exists());
    assert!(
        said.contains("did not stop within 1 s: ending it")
            && said.contains(&format!("ended the launcher (process {pid})")),
        "{said}"
    );
    assert!(!ended.join().unwrap().success());

    // --kill: at once.
    let (pid, ended) = stand_in_launcher(&d.join("never"));
    let checks = vec![Running { launcher_pid: pid, ..checks[0].clone() }];
    let said = live::stop_in("t3", &checks, true, Duration::from_secs(30)).unwrap();
    assert_eq!(said, format!("ended the launcher (process {pid}) and its game"));
    assert!(!ended.join().unwrap().success());

    assert!(live::stop_in("other", &checks, true, Duration::ZERO)
        .unwrap_err()
        .to_string()
        .contains("no running game check of other"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn clean_removes_the_work_folders_no_check_uses() {
    let d = scratch("live-clean");
    let tmp = d.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let alive = record(&tmp, "AliveOne", &format!(r#"{{"launcher_pid": {}}}"#, std::process::id()));
    let ended = record(&tmp, "EndedOne", &format!(r#"{{"launcher_pid": {}}}"#, dead_pid()));
    let bare = tmp.join(format!("{WORK_PREFIX}NoRecord"));
    std::fs::create_dir_all(bare.join("mods")).unwrap();
    let other = tmp.join("factorio-other");
    std::fs::create_dir_all(&other).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, tmp.join(format!("{WORK_PREFIX}link"))).unwrap();

    // A young folder without a record is left alone (a launcher copies the mods in before it records itself); one
    // whose record names processes that have ended goes, whatever its age.
    let (removed, in_use) = live::clean(&tmp, Duration::from_secs(3600)).unwrap();
    assert_eq!(removed, vec![ended.clone()]);
    assert_eq!(in_use, 2);

    let (removed, in_use) = live::clean(&tmp, Duration::ZERO).unwrap();
    assert_eq!(removed, vec![bare.clone()]);
    assert_eq!(in_use, 1);
    assert!(alive.exists() && !ended.exists() && !bare.exists() && other.exists());
    assert!(tmp.join(format!("{WORK_PREFIX}link")).exists(), "a link is never followed or removed");
    let _ = std::fs::remove_dir_all(&d);
}
