//! Port of tools/blueprints/fetch.py: search factorio.school and fetch blueprints from it, politely and cached.
//!
//! factorio.school (also factorioprints.com, the same site) serves the endpoints its own open-source frontend uses: a
//! search API at www.factorio.school/api/... and every blueprint as static JSON on a CDN
//! (factorio-blueprint-firebase-cdn.pages.dev). Its robots.txt allows all paths for ordinary user agents
//! (Content-Signal: search=yes, ai-train=no, use=reference). So, as fetch.py did:
//! - small numbers, and at most one request every 2 seconds. The time of the last request is kept in the cache
//!   (`.last_request`, under a lock), so separate runs, and runs side by side, keep the pace too (fetch.py kept it per
//!   process only);
//! - a cache, so nothing is fetched twice. A record is cached only when it is JSON, and written whole (to a temporary
//!   file, then renamed), so an error page or a cut-off download is not taken for a blueprint later;
//! - an honest User-Agent that names the tool and nothing else;
//! - nothing used for training and nothing republished: the cache lives outside the repository
//!   (~/.cache/factorio-optimizer/blueprints, FACTORIO_BP_CACHE overrides); commit only keys and metrics.
//!
//! A cached record is the site's JSON (title, tags, numberOfFavorites, descriptionMarkdown, blueprintString), which
//! `fo bp analyze` and `fo bp testcopy` read directly.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Names the tool and its pace, nothing about who runs it.
pub const USER_AGENT: &str = concat!(
    "factorio-optimizer-blueprint-tools/",
    env!("CARGO_PKG_VERSION"),
    " (layout metrics; 1 request per 2 s at most)"
);
pub const API: &str = "https://www.factorio.school/api/blueprintSummaries/search/page/";
pub const CDN: &str = "https://factorio-blueprint-firebase-cdn.pages.dev/";
/// The least time between two requests.
pub const DELAY: Duration = Duration::from_secs(2);

/// The cache folder: FACTORIO_BP_CACHE, else ~/.cache/factorio-optimizer/blueprints.
pub fn default_cache() -> PathBuf {
    if let Some(p) = std::env::var_os("FACTORIO_BP_CACHE").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".cache/factorio-optimizer/blueprints")
}

/// How a request goes out (a fake one in tests: no network there).
pub trait Transport {
    /// The body of a GET of [url], sent with [user_agent]; an error for anything but a success.
    fn get(&self, url: &str, user_agent: &str) -> Result<Vec<u8>>;
}

/// The clock the pace is kept by (a fake one in tests).
pub trait Clock {
    fn now(&self) -> SystemTime;
    fn sleep(&self, d: Duration);
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// HTTPS with the system's certificates (SSL_CERT_FILE too) through the proxy the environment names, if any.
pub struct Http {
    agent: ureq::Agent,
}

impl Http {
    pub fn new() -> Http {
        let agent = ureq::AgentBuilder::new().try_proxy_from_env(true).timeout(Duration::from_secs(60)).build();
        Http { agent }
    }
}

impl Default for Http {
    fn default() -> Self {
        Http::new()
    }
}

impl Transport for Http {
    fn get(&self, url: &str, user_agent: &str) -> Result<Vec<u8>> {
        let resp = match self.agent.get(url).set("User-Agent", user_agent).set("Accept", "application/json").call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => bail!("{url}: HTTP {code} {}", r.status_text()),
            Err(e) => bail!("{url}: {e}"),
        };
        let mut body = vec![];
        resp.into_reader().take(64 << 20).read_to_end(&mut body).with_context(|| format!("reading {url}"))?;
        Ok(body)
    }
}

/// A search's parameters, as the site's API takes them.
#[derive(Clone, Debug)]
pub struct Search {
    pub text: String,
    /// Game version filter ("2.0").
    pub version: Option<String>,
    /// Results per page.
    pub n: u32,
    pub page: u32,
    /// "Favorites" (most favourited first).
    pub order: String,
}

impl Search {
    pub fn new(text: &str) -> Search {
        Search { text: text.into(), version: None, n: 40, page: 1, order: "Favorites".into() }
    }

    /// The query string (in fetch.py's order).
    fn query(&self) -> Result<String> {
        let mut q =
            vec![("pageSize", self.n.to_string()), ("text", self.text.clone()), ("orderBy", self.order.clone())];
        if let Some(v) = &self.version {
            q.push(("gameVersionLong", version_long(v)?.to_string()));
        }
        Ok(q.iter().map(|(k, v)| format!("{k}={}", form_encode(v))).collect::<Vec<_>>().join("&"))
    }

    /// The URL of the search.
    pub fn url(&self) -> Result<String> {
        Ok(format!("{API}{}?{}", self.page, self.query()?))
    }
}

/// "2.0" -> Factorio's 64-bit version number (major << 48 | minor << 32 | patch << 16).
pub fn version_long(v: &str) -> Result<u64> {
    let mut parts = [0u64; 3];
    for (i, p) in v.split('.').enumerate() {
        if i >= 3 {
            bail!("version {v:?}: at most major.minor.patch");
        }
        parts[i] = p.trim().parse().with_context(|| format!("version {v:?}"))?;
    }
    Ok((parts[0] << 48) | (parts[1] << 32) | (parts[2] << 16))
}

/// application/x-www-form-urlencoded, as Python's urlencode: letters, digits and `_.-~` as they are, space as `+`.
fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// FNV-1a, 64 bits: a short stable name for a cached search.
fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// The key in a blueprint's page link (https://www.factorio.school/view/<key>, or factorioprints.com's), else [arg]
/// as given. A link is what a browser gives; it also gets round keys that start with '-' reading as flags.
pub fn key_of(arg: &str) -> &str {
    let a = arg.trim();
    match a.rsplit_once("/view/") {
        Some((site, key)) if site.contains("factorio.school") || site.contains("factorioprints.com") => {
            key.split(['?', '#']).next().unwrap_or(key).trim_end_matches('/')
        }
        _ => a,
    }
}

/// A blueprint key as the site has them ("-O5tYoVnbCXQNShamF6Y"): letters, digits, '-' and '_' only, so it cannot
/// name a path outside the cache.
pub fn check_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 64 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        bail!("{key:?} is not a factorio.school blueprint key (letters, digits, '-' and '_')");
    }
    Ok(())
}

/// The site's client: the cache, the pace, the transport.
pub struct Fetcher<T: Transport, C: Clock> {
    pub cache: PathBuf,
    pub transport: T,
    pub clock: C,
}

impl Fetcher<Http, SystemClock> {
    /// The real site, cached in [cache].
    pub fn http(cache: PathBuf) -> Self {
        Fetcher { cache, transport: Http::new(), clock: SystemClock }
    }
}

impl<T: Transport, C: Clock> Fetcher<T, C> {
    /// The record of blueprint [key], from the cache or else the CDN (then cached). Returns where it is cached, and
    /// the record.
    pub fn get(&self, key: &str) -> Result<(PathBuf, Value)> {
        check_key(key)?;
        let path = self.cache.join(format!("{key}.json"));
        let url = format!("{CDN}{}/{key}.json", key.chars().take(3).collect::<String>().to_lowercase());
        let v = self.cached_or_fetch(&path, &url)?;
        Ok((path, v))
    }

    /// The search's results page, from the cache or else the API (then cached).
    pub fn search(&self, s: &Search) -> Result<Value> {
        // Every parameter names the cached page, the page number too (fetch.py left it out: page 2 came back as 1).
        let id = format!("{}|{}|{}|{}|{}", s.text, s.version.as_deref().unwrap_or(""), s.n, s.page, s.order);
        let path = self.cache.join(format!("search_{:016x}.json", fnv1a(&id)));
        self.cached_or_fetch(&path, &s.url()?)
    }

    fn cached_or_fetch(&self, path: &Path, url: &str) -> Result<Value> {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(v) = serde_json::from_str(&text) {
                return Ok(v);
            }
        }
        let body = self.polite_get(url)?;
        let v: Value = serde_json::from_slice(&body)
            .with_context(|| format!("{url} did not answer with JSON (not cached): {}", preview(&body)))?;
        write_atomic(path, &body)?;
        Ok(v)
    }

    /// A GET at most once every [DELAY], over every run that shares the cache: under a lock on the cache, it waits
    /// until [DELAY] after the last request ended, makes its own and records when it ended (even when it failed).
    pub fn polite_get(&self, url: &str) -> Result<Vec<u8>> {
        std::fs::create_dir_all(&self.cache).with_context(|| format!("creating {}", self.cache.display()))?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.cache.join(".lock"))
            .context("the cache's lock file")?;
        lock.lock().context("locking the cache")?;
        let stamp = self.cache.join(".last_request");
        let last = std::fs::read_to_string(&stamp).ok().and_then(|s| s.trim().parse::<f64>().ok());
        if let Some(last) = last {
            let now = secs(self.clock.now());
            let wait = last + DELAY.as_secs_f64() - now;
            if wait > 0.0 {
                self.clock.sleep(Duration::from_secs_f64(wait.min(DELAY.as_secs_f64())));
            }
        }
        let r = self.transport.get(url, USER_AGENT);
        std::fs::write(&stamp, format!("{}\n", secs(self.clock.now()))).context("recording the request time")?;
        drop(lock);
        r
    }
}

fn secs(t: SystemTime) -> f64 {
    t.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// The start of a body, for an error message.
fn preview(body: &[u8]) -> String {
    let s: String = String::from_utf8_lossy(&body[..body.len().min(120)]).chars().filter(|c| !c.is_control()).collect();
    if s.is_empty() {
        "(empty)".into()
    } else {
        s
    }
}

/// Writes [path] whole: a temporary file next to it, renamed over it.
fn write_atomic(path: &Path, body: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| anyhow!("{} has no folder", path.display()))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        std::process::id()
    ));
    let mut f = std::fs::File::create(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
    f.write_all(body)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// fetch.py search's output: the page, then a line per blueprint (key, upvotes, title).
pub fn search_lines(v: &Value) -> Vec<String> {
    let p = &v["_metadata"]["pagination"];
    let mut out = vec![format!("page {} of {}", p["pageNumber"], p["numberOfPages"])];
    for b in v["_data"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let title: String = b["title"].as_str().unwrap_or("").chars().take(90).collect();
        out.push(format!(
            "  {}  {:5}  {title}",
            b["key"].as_str().unwrap_or("?"),
            b["voteSummary"]["numberOfUpvotes"].as_i64().unwrap_or(0)
        ));
    }
    out
}

/// fetch.py get's output: key, favourites, title, tags, and where the record is cached.
pub fn get_lines(key: &str, path: &Path, r: &Value) -> Vec<String> {
    let title: String = r["title"].as_str().unwrap_or("").chars().take(70).collect();
    let tags: Vec<String> =
        r["tags"].as_array().map_or(vec![], |t| t.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect());
    vec![
        format!("{key}  {:4} favs  {title}  [{}]", r["numberOfFavorites"].as_i64().unwrap_or(0), tags.join(", ")),
        format!("    -> {}", path.display()),
    ]
}
