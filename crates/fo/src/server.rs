//! The browser UI's server (`fo serve`, then http://localhost:8765). It reads and writes run folders and starts phases
//! through the job queue (queue.rs); the phases run as their own processes, so the server knows nothing of the solver
//! and a run started from a terminal shows the same. Live progress is each run's event log streamed as Server-Sent
//! Events (the byte offset as the event id: a page that reconnects goes on where it was); commands are appended to
//! the run's commands.jsonl and their answers come back through the same stream.
//!
//! The page (ui/) is built into the binary; with FO_UI_DIR set it is read from that folder instead, so it can be
//! edited while the server runs.

use crate::queue::{self, Queue, Shared};
use anyhow::{Context, Result};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use fo_run::events::{read_from, EVENTS};
use fo_run::{Phase, PhaseOptions, RunDir};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The time now (UTC) as "2026-12-05 19-40-12", for run names.
pub fn stamp() -> String {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}-{:02}-{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

#[derive(Clone)]
struct App {
    runs: PathBuf,
    queue: Shared,
    /// Where the game's icons are (FACTORIO_DATA, or a usual install), if anywhere.
    game_data: Option<PathBuf>,
    /// The campaign's old check folders, for the Results tab (`--legacy`).
    legacy: Option<PathBuf>,
    /// The Results tab's items and notes (`--campaign`).
    campaign: Arc<crate::results::Campaign>,
}

/// An error as a JSON body with its status.
struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
    }
}

type ApiResult<T> = std::result::Result<T, ApiError>;

fn not_found(what: impl Into<String>) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, what.into())
}

/// A run folder by name: a plain name under the runs folder (no paths).
fn run_of(app: &App, name: &str) -> ApiResult<RunDir> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return Err(ApiError(StatusCode::BAD_REQUEST, format!("bad run name {name:?}")));
    }
    RunDir::open(&app.runs.join(name)).map_err(|e| not_found(format!("{e:#}")))
}

pub fn serve(
    port: u16,
    runs: &Path,
    cores: Option<i32>,
    legacy: Option<PathBuf>,
    campaign: Option<PathBuf>,
) -> Result<()> {
    let campaign = match &campaign {
        Some(p) => serde_json::from_str(&std::fs::read_to_string(p)?)
            .map_err(|e| anyhow::anyhow!("the campaign file {}: {e}", p.display()))?,
        None => crate::results::Campaign::default(),
    };
    std::fs::create_dir_all(runs)?;
    let cores = cores.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get() as i32));
    let q: Shared = Arc::new(Mutex::new(Queue::load(runs, cores)));
    queue::start(q.clone());
    let game_data = std::env::var("FACTORIO_DATA")
        .ok()
        .map(PathBuf::from)
        .into_iter()
        .chain(
            [
                "/opt/factorio/data",
                "~/.steam/steam/steamapps/common/Factorio/data",
                "~/Library/Application Support/Steam/steamapps/common/Factorio/factorio.app/Contents/data",
                "C:/Program Files (x86)/Steam/steamapps/common/Factorio/data",
            ]
            .iter()
            .map(|p| PathBuf::from(p.replace('~', &std::env::var("HOME").unwrap_or_default()))),
        )
        .find(|p| p.join("base/graphics/icons").is_dir());
    let app = App { runs: runs.to_path_buf(), queue: q, game_data, legacy, campaign: Arc::new(campaign) };
    let router = Router::new()
        .route("/", get(page_index))
        .route("/app.js", get(page_js))
        .route("/style.css", get(page_css))
        .route("/api/runs", get(api_runs).post(api_new_run))
        .route("/api/runs/:name", get(api_run))
        .route("/api/runs/:name/events", get(api_events))
        .route("/api/runs/:name/file", get(api_file))
        .route("/api/runs/:name/start", post(api_start))
        .route("/api/runs/:name/command", post(api_command))
        .route("/api/runs/:name/kill", post(api_kill))
        .route("/api/runs/:name/settings", get(api_settings).post(api_edit_job))
        .route("/api/runs/:name/continue", post(api_continue))
        .route("/api/queue", get(api_queue))
        .route("/api/queue/:id/cancel", post(api_cancel))
        .route("/api/jobs", get(api_jobs))
        .route("/api/job", get(api_job))
        .route("/api/validate", post(api_validate))
        .route("/api/game", get(api_game))
        .route("/api/icon/:name", get(api_icon))
        .route("/api/info", get(api_info))
        .route("/api/check-options", get(api_check_options))
        .route("/api/results", get(api_results))
        .with_state(app);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build()?;
    rt.block_on(async move {
        // The port asked for, or the next free one of the 20 after it (another UI already running).
        let mut listener = None;
        for p in port..port.saturating_add(20) {
            if let Ok(l) = tokio::net::TcpListener::bind(("127.0.0.1", p)).await {
                listener = Some((l, p));
                break;
            }
        }
        let (listener, used) = listener
            .with_context(|| format!("ports {port} to {} are all in use; pick another with --port", port + 19))?;
        println!("the UI is at http://localhost:{used} (runs in {}, {cores} cores for the queue)", runs.display());
        axum::serve(listener, router).await.context("the server")
    })
}

// --- the page ------------------------------------------------------------------------------------------------------

fn asset(name: &str, built_in: &'static str, mime: &'static str) -> Response {
    let text = std::env::var("FO_UI_DIR")
        .ok()
        .and_then(|d| std::fs::read_to_string(Path::new(&d).join(name)).ok())
        .unwrap_or_else(|| built_in.to_string());
    ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], text).into_response()
}

async fn page_index() -> Response {
    asset("index.html", include_str!("../../../ui/index.html"), "text/html; charset=utf-8")
}
async fn page_js() -> Response {
    asset("app.js", include_str!("../../../ui/app.js"), "text/javascript; charset=utf-8")
}
async fn page_css() -> Response {
    asset("style.css", include_str!("../../../ui/style.css"), "text/css; charset=utf-8")
}

// --- runs ----------------------------------------------------------------------------------------------------------

/// A run in short: its phases and where they stand, its kind, its best result.
fn run_summary(run: &RunDir) -> Value {
    let states = run.states().unwrap_or_default();
    let blocks = run.blocks_run().unwrap_or(false);
    let best = [Phase::Emit, Phase::Merge, Phase::Stitch, Phase::Search]
        .iter()
        .filter_map(|p| {
            let f = run.dir(*p).join("result").join("layout.json");
            let f = if *p == Phase::Emit { run.dir(*p).join("layout.json") } else { f };
            std::fs::read_to_string(f).ok()
        })
        .next()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| json!({ "w": v["w"], "h": v["h"], "title": v["title"] }));
    let modified = std::fs::metadata(run.root.join(EVENTS))
        .or_else(|_| std::fs::metadata(run.root.join("job.json")))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64());
    json!({
        "name": run.name(),
        "kind": if blocks { "blocks" } else { "box" },
        "phases": states.iter().map(|s| json!({ "phase": s.phase, "state": s.state, "summary": s.summary, "changed": s.changed })).collect::<Vec<_>>(),
        "running": states.iter().any(|s| s.state == "running"),
        "best": best,
        "modified": modified,
    })
}

async fn api_runs(State(app): State<App>) -> ApiResult<Json<Value>> {
    let runs = app.runs.clone();
    let list = tokio::task::spawn_blocking(move || {
        let mut out: Vec<Value> = std::fs::read_dir(&runs)
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| e.path().join("job.json").is_file())
                    .filter_map(|e| RunDir::open(&e.path()).ok())
                    .map(|r| run_summary(&r))
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by(|a, b| {
            b["modified"].as_f64().partial_cmp(&a["modified"].as_f64()).unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!(list)))
}

#[derive(Deserialize)]
struct NewRun {
    /// The job's text, or a job file of the repository.
    job: Option<String>,
    job_path: Option<String>,
    name: Option<String>,
    tuning: Option<String>,
    /// Phases to queue at once ("plan", or every phase up to blocks/search).
    #[serde(default)]
    start: Vec<String>,
}

async fn api_new_run(State(app): State<App>, Json(b): Json<NewRun>) -> ApiResult<Json<Value>> {
    let (text, stem) = match (&b.job, &b.job_path) {
        (Some(t), _) => (t.clone(), "job".to_string()),
        (None, Some(p)) => {
            let path = safe_repo_path(p)?;
            (
                std::fs::read_to_string(&path).map_err(|e| not_found(format!("{p}: {e}")))?,
                path.file_stem().map_or("job".into(), |s| s.to_string_lossy().into_owned()),
            )
        }
        _ => return Err(ApiError(StatusCode::BAD_REQUEST, "a job (its text or job_path)".into())),
    };
    let name = b.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("{stem} {}", stamp()));
    let name = name.replace(['/', '\\'], "-");
    let run = RunDir::create(&app.runs, &name, &text, b.tuning.as_deref())?;
    let start: Vec<Phase> = if b.start.iter().any(|s| s == "auto") {
        auto_phases(&run)?
    } else {
        b.start
            .iter()
            .map(|p| Phase::parse(p).ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, format!("no phase {p}"))))
            .collect::<ApiResult<_>>()?
    };
    let mut queued = vec![];
    for phase in start {
        queued.push(app.queue.lock().unwrap().add(&name, phase, PhaseOptions::default())?);
    }
    Ok(Json(json!({ "name": run.name(), "queued": queued })))
}

/// "auto": every phase up to the search (and its emit) for a one-box job; up to the block search (and the reshape, if
/// the job has one) for a factory, whose stitch is started by hand.
fn auto_phases(run: &RunDir) -> Result<Vec<Phase>> {
    let phases = run.phases()?;
    let last = if !run.blocks_run()? {
        Phase::Emit
    } else if phases.contains(&Phase::Reshape) {
        Phase::Reshape
    } else {
        Phase::Blocks
    };
    let n = phases.iter().position(|p| *p == last).map_or(phases.len(), |i| i + 1);
    Ok(phases[..n].to_vec())
}

/// Queues the "auto" phases ([auto_phases]) not yet run (done or stopped), running or queued: after "Create and plan",
/// once the settings for the rest are right.
async fn api_continue(State(app): State<App>, UrlPath(name): UrlPath<String>) -> ApiResult<Json<Value>> {
    let run = run_of(&app, &name)?;
    let r = run.clone();
    let (auto, states) = tokio::task::spawn_blocking(move || -> Result<(Vec<Phase>, Vec<fo_run::PhaseState>)> {
        Ok((auto_phases(&r)?, r.states()?))
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    let mut q = app.queue.lock().unwrap();
    let mut queued = vec![];
    for p in auto {
        let st = states.iter().find(|s| s.phase == p).map_or("", |s| s.state.as_str());
        let in_queue =
            q.items.iter().any(|i| i.run == name && i.phase == p && (i.state == "queued" || i.state == "running"));
        if matches!(st, "done" | "stopped" | "running") || in_queue {
            continue;
        }
        queued.push(q.add(&name, p, PhaseOptions::default())?);
    }
    Ok(Json(json!({ "queued": queued })))
}

async fn api_run(State(app): State<App>, UrlPath(name): UrlPath<String>) -> ApiResult<Json<Value>> {
    let run = run_of(&app, &name)?;
    let q: Vec<Value> =
        app.queue.lock().unwrap().items.iter().filter(|i| i.run == name).rev().take(20).map(|i| json!(i)).collect();
    let v = tokio::task::spawn_blocking(move || {
        let mut s = run_summary(&run);
        s["job"] = json!(run.job_text().unwrap_or_default());
        s["root"] = json!(run.root.display().to_string());
        let mut files: Vec<String> = vec![];
        for p in Phase::ALL {
            let d = run.dir(p);
            if let Ok(es) = std::fs::read_dir(&d) {
                for e in es.flatten() {
                    if e.path().is_file() {
                        files.push(format!("{}/{}", p.name(), e.file_name().to_string_lossy()));
                    }
                }
            }
        }
        files.sort();
        s["files"] = json!(files);
        // The blocks: each one's best layout so far.
        let mut blocks = vec![];
        for b in 1.. {
            let f = run.dir(Phase::Blocks).join(format!("block_{b}/result/layout.json"));
            if !run.dir(Phase::Blocks).join(format!("block_{b}")).is_dir() {
                break;
            }
            blocks.push(
                json!({ "block": b, "layout": f.is_file().then(|| format!("blocks/block_{b}/result/layout.json")) }),
            );
        }
        s["blocks"] = json!(blocks);
        // How long a stitch started now compacts by default, and why (the start dialog says so).
        if let Some(c) = run.config().ok().filter(|c| c.blocks.is_some()) {
            let (secs, why) = fo_run::phases::stitch::compact_time(&run, &c, &PhaseOptions::default());
            s["stitch_time"] = json!({ "secs": secs, "why": why });
        }
        // Every layout there is to show, with when it last changed.
        let mut layouts = vec![];
        let mut rels: Vec<String> =
            [
                "emit/layout.json",
                "merge/result/layout.json",
                "stitch/result/layout.json",
                "stitch/last/layout.json",
                "search/result/layout.json",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
        rels.extend((1..=blocks.len()).map(|b| format!("blocks/block_{b}/result/layout.json")));
        rels.extend((1..=blocks.len()).map(|b| format!("reshape/block_{b}/result/layout.json")));
        // Merged blocks as searched (merge/<n>_blocks_<a>_<b>/result).
        if let Ok(es) = std::fs::read_dir(run.dir(Phase::Merge)) {
            let mut ds: Vec<String> = es
                .flatten()
                .filter(|e| e.path().join("result/layout.json").is_file())
                .map(|e| format!("merge/{}/result/layout.json", e.file_name().to_string_lossy()))
                .collect();
            ds.sort();
            rels.extend(ds);
        }
        // The diagnostic tools' trials (fo diag: diag/<name>/layout.json).
        if let Ok(es) = std::fs::read_dir(run.root.join("diag")) {
            let mut ds: Vec<String> = es
                .flatten()
                .filter(|e| e.path().join("layout.json").is_file())
                .map(|e| format!("diag/{}/layout.json", e.file_name().to_string_lossy()))
                .collect();
            ds.sort();
            rels.extend(ds);
        }
        for rel in rels {
            let modified = std::fs::metadata(run.root.join(&rel))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            if let Some(m) = modified {
                layouts.push(json!({ "file": rel, "modified": m.as_secs_f64() }));
            }
        }
        s["layouts"] = json!(layouts);
        s
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut v = v;
    v["queue"] = json!(q);
    Ok(Json(v))
}

#[derive(Deserialize)]
struct FileQ {
    path: String,
    /// A file that may not be there (a phase's series, a verdict): null then, not an error.
    #[serde(default)]
    optional: bool,
}

async fn api_file(
    State(app): State<App>,
    UrlPath(name): UrlPath<String>,
    Query(q): Query<FileQ>,
) -> ApiResult<Response> {
    let run = run_of(&app, &name)?;
    if q.path.split('/').any(|c| c == ".." || c.is_empty()) || q.path.starts_with('/') {
        return Err(ApiError(StatusCode::BAD_REQUEST, "bad path".into()));
    }
    let p = run.root.join(&q.path);
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(_) if q.optional => return Ok(Json(Value::Null).into_response()),
        Err(_) => return Err(not_found(format!("no file {}", q.path))),
    };
    let mime = match p.extension().and_then(|e| e.to_str()) {
        Some("json") => "application/json",
        Some("jsonl") => "application/x-ndjson",
        _ => "text/plain; charset=utf-8",
    };
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], bytes).into_response())
}

#[derive(Deserialize)]
struct EventsQ {
    /// Byte offset to start from; negative: that many bytes before the end (to the next whole line).
    from: Option<i64>,
}

async fn api_events(
    State(app): State<App>,
    UrlPath(name): UrlPath<String>,
    Query(q): Query<EventsQ>,
    headers: HeaderMap,
) -> ApiResult<Sse<impl futures_util::Stream<Item = std::result::Result<Event, Infallible>>>> {
    let run = run_of(&app, &name)?;
    let path = run.root.join(EVENTS);
    let len = std::fs::metadata(&path).map_or(0, |m| m.len());
    let last: Option<u64> = headers.get("last-event-id").and_then(|v| v.to_str().ok()).and_then(|s| s.parse().ok());
    let start = match (last, q.from) {
        (Some(o), _) => o.min(len),
        (None, Some(f)) if f < 0 => {
            // Back from the end, then on to the start of the next line.
            let at = len.saturating_sub((-f) as u64);
            if at == 0 {
                0
            } else {
                let bytes = std::fs::read(&path).unwrap_or_default();
                bytes[at as usize..].iter().position(|&b| b == b'\n').map_or(len, |i| at + i as u64 + 1)
            }
        }
        (None, Some(f)) => (f as u64).min(len),
        (None, None) => 0,
    };
    let stream = futures_util::stream::unfold(
        (path, start, VecDeque::<(u64, Value)>::new(), true),
        |(path, mut off, mut buf, first)| async move {
            // A first event tells the page where the stream starts (and that it is live).
            if first {
                let ev = Event::default().event("hello").data(json!({ "from": off }).to_string());
                return Some((Ok(ev), (path, off, buf, false)));
            }
            loop {
                if let Some((o, v)) = buf.pop_front() {
                    let ev = Event::default().id(o.to_string()).data(v.to_string());
                    return Some((Ok(ev), (path, off, buf, false)));
                }
                let p = path.clone();
                match tokio::task::spawn_blocking(move || read_from(&p, off)).await {
                    Ok(Ok((lines, next))) if !lines.is_empty() => {
                        off = next;
                        buf.extend(lines);
                    }
                    _ => tokio::time::sleep(Duration::from_millis(250)).await,
                }
            }
        },
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[derive(Deserialize)]
struct StartReq {
    phase: String,
    limit_s: Option<f64>,
    #[serde(default)]
    until_stopped: bool,
    threads: Option<i32>,
    #[serde(default)]
    fresh: bool,
    /// sim and check: the help level and the check's flags (one string, split at whitespace, or a list of
    /// arguments: the start form sends a list, so a value may hold spaces).
    level: Option<String>,
    #[serde(default)]
    check_flags: Flags,
}

/// The check's flags as a string or a list of arguments.
#[derive(Deserialize)]
#[serde(untagged)]
enum Flags {
    Line(String),
    Args(Vec<String>),
}

impl Default for Flags {
    fn default() -> Self {
        Flags::Args(vec![])
    }
}

impl Flags {
    fn args(self) -> Vec<String> {
        match self {
            Flags::Line(s) => s.split_whitespace().map(str::to_string).collect(),
            Flags::Args(v) => v,
        }
    }
}

async fn api_start(
    State(app): State<App>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<StartReq>,
) -> ApiResult<Json<Value>> {
    run_of(&app, &name)?;
    let phase =
        Phase::parse(&b.phase).ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, format!("no phase {}", b.phase)))?;
    let opts = PhaseOptions {
        limit_s: b.limit_s,
        until_stopped: b.until_stopped,
        threads: b.threads,
        fresh: b.fresh,
        level: b.level.filter(|l| !l.trim().is_empty()),
        check_flags: b.check_flags.args(),
    };
    let id = app.queue.lock().unwrap().add(&name, phase, opts)?;
    Ok(Json(json!({ "queued": id })))
}

/// Which of the job's settings (`?paths=a.b,c`, dotted) a phase that ran (or runs) has read, so they cannot change
/// in this run any more: { "locks": { path: phase or null }, "effort": settings that never lock, "settled": the phases
/// that ran }.
async fn api_settings(
    State(app): State<App>,
    UrlPath(name): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let run = run_of(&app, &name)?;
    let paths: Vec<String> = q
        .get("paths")
        .map_or(vec![], |p| p.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect());
    let v = tokio::task::spawn_blocking(move || -> Result<Value> {
        let locks = run.locks(&paths)?;
        let settled: Vec<&str> = run.settled()?.iter().map(|p| p.name()).collect();
        Ok(json!({
            "locks": locks.iter().map(|(k, p)| (k.clone(), json!(p.map(|p| p.name())))).collect::<serde_json::Map<_, _>>(),
            "effort": fo_run::rundir::EFFORT,
            "settled": settled,
        }))
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct EditJob {
    job: String,
}

/// The run's job replaced, for the phases still to run: refused if a phase that ran read a setting it changes
/// (RunDir::edit_job). { "changed": [dotted settings] }.
async fn api_edit_job(
    State(app): State<App>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<EditJob>,
) -> ApiResult<Json<Value>> {
    let run = run_of(&app, &name)?;
    let changed = tokio::task::spawn_blocking(move || run.edit_job(&b.job))
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(json!({ "changed": changed })))
}

#[derive(Deserialize)]
struct CommandReq {
    to: String,
    text: String,
}

async fn api_command(
    State(app): State<App>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<CommandReq>,
) -> ApiResult<Json<Value>> {
    let run = run_of(&app, &name)?;
    let running: Vec<Phase> = Phase::ALL.into_iter().filter(|p| run.running(*p).is_some()).collect();
    let target_running =
        if b.to == "*" { !running.is_empty() } else { Phase::parse(&b.to).is_some_and(|p| running.contains(&p)) };
    if !target_running {
        return Err(ApiError(
            StatusCode::CONFLICT,
            if b.to == "*" { "no phase of this run is running".into() } else { format!("{} is not running", b.to) },
        ));
    }
    let id = fo_run::commands::send(&run.root, &b.to, &b.text)?;
    Ok(Json(json!({ "id": id })))
}

async fn api_queue(State(app): State<App>) -> Json<Value> {
    let q = app.queue.lock().unwrap();
    let items: Vec<&queue::Item> = q.items.iter().rev().take(100).collect();
    Json(json!({ "cores": q.cores, "items": items }))
}

async fn api_cancel(State(app): State<App>, UrlPath(id): UrlPath<u64>) -> ApiResult<Json<Value>> {
    let msg = app.queue.lock().unwrap().cancel(id)?;
    Ok(Json(json!({ "message": msg })))
}

#[derive(Deserialize)]
struct KillReq {
    phase: String,
}

/// Kills a running phase's process at once (crate::queue::Queue::kill), for a phase that does not stop when told.
async fn api_kill(
    State(app): State<App>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<KillReq>,
) -> ApiResult<Json<Value>> {
    run_of(&app, &name)?;
    let phase =
        Phase::parse(&b.phase).ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, format!("no phase {}", b.phase)))?;
    let msg = app.queue.lock().unwrap().kill(&name, phase)?;
    Ok(Json(json!({ "message": msg })))
}

// --- jobs ----------------------------------------------------------------------------------------------------------

/// A path inside the repository (the server's folder), with no way out of it.
fn safe_repo_path(p: &str) -> ApiResult<PathBuf> {
    let root = std::env::current_dir().map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if p.starts_with('/') || p.split(['/', '\\']).any(|c| c == "..") {
        return Err(ApiError(StatusCode::BAD_REQUEST, format!("bad path {p}")));
    }
    Ok(root.join(p))
}

/// The job files to start a run from: the handy ones (jobs/README.md), the Py campaign's, the examples, the community
/// benchmark's. (The tests' jobs stay out of the list.)
async fn api_jobs() -> Json<Value> {
    let mut out = vec![];
    for d in ["jobs", "jobs/py_sciences", "docs/examples", "docs/community_benchmark/jobs"] {
        let Ok(es) = std::fs::read_dir(d) else { continue };
        let mut fs: Vec<String> = es
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("\"targets\"")))
            .map(|e| format!("{d}/{}", e.file_name().to_string_lossy()))
            .collect();
        fs.sort();
        out.extend(fs);
    }
    Json(json!(out))
}

async fn api_job(Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let p = q.get("path").ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "path".into()))?;
    let path = safe_repo_path(p)?;
    let text = std::fs::read_to_string(&path).map_err(|e| not_found(format!("{p}: {e}")))?;
    Ok(Json(json!({ "path": p, "text": text })))
}

async fn api_validate(body: String) -> Json<Value> {
    match fo_core::config::RunConfiguration::parse(&body) {
        Ok(_) => Json(json!({ "ok": true })),
        Err(e) => Json(json!({ "ok": false, "error": format!("{e:#}") })),
    }
}

/// What the job form offers: the game data files (data/*.json exports, as a job names them; the base game's is built
/// in), and of one of them (`?data=`, by default recipes.json) its items and fluids, belt tiers, crafting machines, inserters, modules, beacons and poles. Loaded
/// once per file (Pyanodon's takes a few seconds), off the async threads.
async fn api_game(Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let name = q.get("data").filter(|d| !d.is_empty()).cloned().unwrap_or_else(|| "recipes.json".into());
    if name.contains("..") || name.starts_with('/') {
        return Err(ApiError(StatusCode::BAD_REQUEST, format!("bad data file {name:?}")));
    }
    let v = tokio::task::spawn_blocking(move || -> Result<Value> {
        let files: Vec<String> = std::fs::read_dir("data")
            .map(|es| {
                let mut fs: Vec<String> = es
                    .flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                    .filter(|e| {
                        // A game export starts with its version; jobs and tunings do not.
                        let mut head = [0u8; 256];
                        std::fs::File::open(e.path())
                            .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
                            .is_ok_and(|n| String::from_utf8_lossy(&head[..n]).contains("\"game_version\""))
                    })
                    .map(|e| format!("data/{}", e.file_name().to_string_lossy()))
                    // (The base game's is built in, as the default.)
                    .filter(|f| f != "data/recipes.json")
                    .collect();
                fs.sort();
                fs
            })
            .unwrap_or_default();
        let data = fo_core::data::load_root_data(&name)?;
        let tables = fo_core::data::game_constants::GameTables::from_data(&data);
        let mut items: Vec<&str> = data.items.keys().map(|s| s.as_str()).collect();
        items.sort_unstable();
        let mut fluids: Vec<&str> = data.fluids.keys().map(|s| s.as_str()).collect();
        fluids.sort_unstable();
        let kind = |t: &str| -> Vec<&str> {
            let mut v: Vec<&str> =
                data.entities.values().filter(|e| e.type_() == t).map(|e| e.name()).collect();
            v.sort_unstable();
            v
        };
        let mut machines: Vec<&str> = data
            .entities
            .values()
            .filter(|e| matches!(e.type_(), "assembling-machine" | "furnace" | "rocket-silo"))
            .map(|e| e.name())
            .collect();
        machines.sort_unstable();
        let mut modules: Vec<&str> =
            data.items.values().filter(|i| i.type_ == "module").map(|i| i.name.as_str()).collect();
        modules.sort_unstable();
        let lg = data.logistics.as_ref();
        Ok(json!({
            "data": name,
            "files": files,
            "items": items,
            "fluids": fluids,
            "belt_tiers": tables.belt_tiers.keys().collect::<Vec<_>>(),
            "machines": machines,
            "beacons": kind("beacon"),
            "modules": modules,
            "inserters": lg.and_then(|l| l.inserters.as_ref()).map_or(vec![], |v| v.iter().map(|i| i.name.as_str()).collect()),
            "poles": lg.and_then(|l| l.poles.as_ref()).map_or(vec![], |v| v.iter().map(|i| i.name.as_str()).collect()),
        }))
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(v))
}

/// What the page needs to know of the server: whether it has the game's icons, where the runs are, the core budget.
async fn api_info(State(app): State<App>) -> Json<Value> {
    let cores = app.queue.lock().unwrap().cores;
    Json(json!({ "icons": app.game_data.is_some(), "runs": app.runs.display().to_string(), "cores": cores }))
}

/// The sim and check phases' options for the start form: every option of the check (flag, kind, default, help,
/// group, and whether the flow model builds or runs it), the groups, and the levels with every option's value under
/// each and the flags of it the model runs without.
async fn api_check_options() -> Json<Value> {
    use fo_run::phases::sim::{not_in_model, DEFAULT_LEVEL, MODEL_OPTIONS};
    let options: Vec<Value> = fo_check::Options::specs()
        .into_iter()
        .map(|s| {
            let model = MODEL_OPTIONS.contains(&s.flag);
            let mut v = serde_json::to_value(s).unwrap_or_default();
            v["model"] = json!(model);
            v
        })
        .collect();
    let levels: Vec<Value> = fo_check::Level::all()
        .iter()
        .map(|l| {
            let mut v = l.to_json();
            v["not_in_model"] = json!(not_in_model(l));
            v
        })
        .collect();
    let groups: Vec<Value> = fo_check::GROUPS.iter().map(|(id, title)| json!({ "id": id, "title": title })).collect();
    Json(json!({ "options": options, "groups": groups, "levels": levels, "default_level": DEFAULT_LEVEL }))
}

/// Every layout's verdicts by level, grouped by what the layouts make (crate::results). It reads the run folders (and
/// the old campaign folders) afresh: a few hundred small files, off the async threads.
async fn api_results(State(app): State<App>) -> ApiResult<Json<Value>> {
    let r = tokio::task::spawn_blocking(move || crate::results::collect(&app.runs, app.legacy.as_deref(), &app.campaign))
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(serde_json::to_value(r).map_err(anyhow::Error::from)?))
}

/// An item's or fluid's icon from the game's files, when the game is installed here.
async fn api_icon(State(app): State<App>, UrlPath(name): UrlPath<String>) -> ApiResult<Response> {
    let name = name.trim_end_matches(".png");
    if !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
        return Err(ApiError(StatusCode::BAD_REQUEST, "bad icon name".into()));
    }
    let g = app.game_data.as_ref().ok_or_else(|| not_found("the game is not installed here (FACTORIO_DATA)"))?;
    let f = ["base", "space-age", "quality", "elevated-rails"]
        .iter()
        .flat_map(|m| [format!("{m}/graphics/icons/{name}.png"), format!("{m}/graphics/icons/fluid/{name}.png")])
        .map(|p| g.join(p))
        .find(|p| p.is_file())
        .ok_or_else(|| not_found(format!("no icon for {name}")))?;
    let bytes = std::fs::read(f).map_err(|e| not_found(e.to_string()))?;
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=86400")], bytes).into_response())
}
