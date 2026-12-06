//! The factorio.school client against a fake transport and clock (no network in tests): the cache, the pace of one
//! request per 2 s (kept across clients sharing the cache), what is and is not cached, keys, the search URL and the
//! User-Agent.

mod common;

use anyhow::bail;
use common::*;
use fo_blueprints::fetch::{
    check_key, get_lines, key_of, search_lines, version_long, Clock, Fetcher, Search, Transport, USER_AGENT,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A clock that moves only when slept on (or told to); it keeps the sleeps.
#[derive(Clone, Default)]
struct FakeClock {
    t: Rc<RefCell<f64>>,
    sleeps: Rc<RefCell<Vec<f64>>>,
}

impl FakeClock {
    fn at(t: f64) -> FakeClock {
        let c = FakeClock::default();
        *c.t.borrow_mut() = t;
        c
    }
    fn advance(&self, s: f64) {
        *self.t.borrow_mut() += s;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs_f64(*self.t.borrow())
    }
    fn sleep(&self, d: Duration) {
        self.sleeps.borrow_mut().push(d.as_secs_f64());
        *self.t.borrow_mut() += d.as_secs_f64();
    }
}

/// Answers from a list of bodies by URL ending; keeps the requests (URL, User-Agent) and when they came. A request
/// takes [took] seconds of the clock.
#[derive(Clone)]
struct FakeSite {
    pages: Vec<(&'static str, Result<String, String>)>,
    seen: Rc<RefCell<Vec<(String, String, f64)>>>,
    clock: FakeClock,
    took: f64,
}

impl Transport for FakeSite {
    fn get(&self, url: &str, ua: &str) -> anyhow::Result<Vec<u8>> {
        let t = *self.clock.t.borrow();
        self.seen.borrow_mut().push((url.to_string(), ua.to_string(), t));
        self.clock.advance(self.took);
        match self.pages.iter().find(|(end, _)| url.ends_with(end)) {
            Some((_, Ok(body))) => Ok(body.clone().into_bytes()),
            Some((_, Err(e))) => bail!("{url}: {e}"),
            None => bail!("{url}: HTTP 404 Not Found"),
        }
    }
}

fn record() -> String {
    std::fs::read_to_string(fixtures().join("record.json")).unwrap()
}

fn site(clock: &FakeClock) -> FakeSite {
    FakeSite {
        pages: vec![
            ("/-fi/-FixtureBook01.json", Ok(record())),
            ("/-fi/-FixtureOther02.json", Ok(record())),
            ("/-fi/-FixtureHtml03.json", Ok("<html>Rate limited</html>".into())),
            ("/-fi/-FixtureDown04.json", Err("connection refused".into())),
        ],
        seen: Rc::default(),
        clock: clock.clone(),
        took: 0.5,
    }
}

#[test]
fn a_record_is_fetched_once_then_read_from_the_cache() {
    let cache = scratch("fetch-once");
    let clock = FakeClock::at(1000.0);
    let s = site(&clock);
    let f = Fetcher { cache: cache.clone(), transport: s.clone(), clock: clock.clone() };
    let (path, r) = f.get("-FixtureBook01").unwrap();
    assert_eq!(path, cache.join("-FixtureBook01.json"));
    assert_eq!(r["numberOfFavorites"], 12);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), record(), "the site's JSON as it came");
    let (_, again) = f.get("-FixtureBook01").unwrap();
    assert_eq!(again, r);
    let seen = s.seen.borrow();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "https://factorio-blueprint-firebase-cdn.pages.dev/-fi/-FixtureBook01.json");
    let lines = get_lines("-FixtureBook01", &path, &r);
    assert_eq!(
        lines[0],
        "-FixtureBook01    12 favs  Fixture science book (hand-made for tests)  [/production/science/, /belt/transport-belt/]"
    );
}

#[test]
fn at_most_one_request_every_two_seconds() {
    let cache = scratch("fetch-pace");
    let clock = FakeClock::at(1000.0);
    let s = site(&clock);
    let f = Fetcher { cache: cache.clone(), transport: s.clone(), clock: clock.clone() };
    f.get("-FixtureBook01").unwrap(); // at 1000, ends at 1000.5
    f.get("-FixtureOther02").unwrap(); // waits until 1002.5
    clock.advance(5.0);
    f.get("-FixtureBook01").unwrap(); // cached: no request, no wait
    let s2 = FakeSite { took: 0.0, ..site(&clock) };
    s2.seen.borrow_mut().clear();
    // Another client on the same cache (another run, or one beside it) keeps the pace too.
    std::fs::remove_file(cache.join("-FixtureOther02.json")).unwrap();
    let g = Fetcher { cache: cache.clone(), transport: s2.clone(), clock: clock.clone() };
    g.get("-FixtureOther02").unwrap(); // at 1008: the last ended at 1003, no wait
    g.get("-FixtureHtml03").unwrap_err(); // ended at 1008: waits until 1010
    let times: Vec<f64> = s.seen.borrow().iter().chain(s2.seen.borrow().iter()).map(|x| x.2).collect();
    assert_eq!(times, vec![1000.0, 1002.5, 1008.0, 1010.0]);
    assert_eq!(*clock.sleeps.borrow(), vec![2.0, 2.0]);
    for w in times.windows(2) {
        assert!(w[1] - w[0] >= 2.0, "{times:?}");
    }
}

#[test]
fn a_failed_request_counts_for_the_pace_and_caches_nothing() {
    let cache = scratch("fetch-fail");
    let clock = FakeClock::at(50.0);
    let s = FakeSite { took: 0.0, ..site(&clock) };
    let f = Fetcher { cache: cache.clone(), transport: s.clone(), clock: clock.clone() };
    let e = f.get("-FixtureDown04").unwrap_err().to_string();
    assert!(e.contains("connection refused"), "{e}");
    let e = format!("{:#}", f.get("-FixtureHtml03").unwrap_err());
    assert!(e.contains("did not answer with JSON (not cached): <html>Rate limited</html>"), "{e}");
    assert!(!cache.join("-FixtureHtml03.json").exists());
    assert!(!cache.join("-FixtureDown04.json").exists());
    // Asked again, it is asked again (an error page is not a blueprint), two seconds later.
    f.get("-FixtureHtml03").unwrap_err();
    let times: Vec<f64> = s.seen.borrow().iter().map(|x| x.2).collect();
    assert_eq!(times, vec![50.0, 52.0, 54.0]);
    // No temporary files are left.
    let names: Vec<String> =
        std::fs::read_dir(&cache).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
}

#[test]
fn a_cut_off_cache_file_is_fetched_again() {
    let cache = scratch("fetch-cut");
    std::fs::write(cache.join("-FixtureBook01.json"), &record()[..100]).unwrap();
    let clock = FakeClock::at(0.0);
    let s = site(&clock);
    let f = Fetcher { cache: cache.clone(), transport: s.clone(), clock };
    assert_eq!(f.get("-FixtureBook01").unwrap().1["numberOfFavorites"], 12);
    assert_eq!(s.seen.borrow().len(), 1);
}

#[test]
fn keys_cannot_leave_the_cache() {
    let cache = scratch("fetch-keys");
    let clock = FakeClock::at(0.0);
    let s = site(&clock);
    let f = Fetcher { cache: cache.join("c"), transport: s.clone(), clock };
    for k in ["../outside", "a/b", "", "-ok..", "x y"] {
        assert!(f.get(k).is_err(), "{k:?}");
    }
    assert!(s.seen.borrow().is_empty());
    assert!(check_key("-O5tYoVnbCXQNShamF6Y").is_ok());
    assert!(check_key("-N8_DKC5AVE1L5tfVX4l").is_ok());
}

#[test]
fn a_page_link_gives_its_key() {
    assert_eq!(key_of("https://www.factorio.school/view/-O5tYoVnbCXQNShamF6Y"), "-O5tYoVnbCXQNShamF6Y");
    assert_eq!(key_of("factorioprints.com/view/-N8_DKC5AVE1L5tfVX4l/?x=1"), "-N8_DKC5AVE1L5tfVX4l");
    assert_eq!(key_of("www.factorio.school/view/-Abc#top"), "-Abc");
    assert_eq!(key_of(" -Abc "), "-Abc");
    // Another site's link is left whole, and check_key turns it down.
    assert!(check_key(key_of("https://example.com/view/-Abc")).is_err());
}

#[test]
fn searches_are_cached_by_every_parameter_the_page_too() {
    let cache = scratch("fetch-search");
    let clock = FakeClock::at(0.0);
    let body = std::fs::read_to_string(fixtures().join("search.json")).unwrap();
    let s = FakeSite {
        pages: vec![("Favorites", Ok(body.clone())), ("562949953421312", Ok(body))],
        seen: Rc::default(),
        clock: clock.clone(),
        took: 0.0,
    };
    let f = Fetcher { cache, transport: s.clone(), clock };
    let mut q = Search::new("green circuit");
    let v = f.search(&q).unwrap();
    f.search(&q).unwrap();
    q.page = 2;
    f.search(&q).unwrap();
    q.version = Some("2.0".into());
    f.search(&q).unwrap();
    let urls: Vec<String> = s.seen.borrow().iter().map(|x| x.0.clone()).collect();
    assert_eq!(
        urls,
        vec![
            "https://www.factorio.school/api/blueprintSummaries/search/page/1?pageSize=40&text=green+circuit&orderBy=Favorites",
            "https://www.factorio.school/api/blueprintSummaries/search/page/2?pageSize=40&text=green+circuit&orderBy=Favorites",
            "https://www.factorio.school/api/blueprintSummaries/search/page/2?pageSize=40&text=green+circuit&orderBy=Favorites&gameVersionLong=562949953421312",
        ]
    );
    assert_eq!(
        search_lines(&v),
        vec![
            "page 1 of 3",
            "  -FixtureBook01     12  Fixture science book (hand-made for tests)",
            "  -FixtureOther02      3  Another fixture",
        ]
    );
    assert_eq!(
        Search::new("a&b=c/é").url().unwrap().split('?').nth(1).unwrap(),
        "pageSize=40&text=a%26b%3Dc%2F%C3%A9&orderBy=Favorites"
    );
}

#[test]
fn versions() {
    assert_eq!(version_long("2.0").unwrap(), 2 << 48);
    assert_eq!(version_long("1.1.110").unwrap(), (1 << 48) | (1 << 32) | (110 << 16));
    assert!(version_long("two").is_err());
}

#[test]
fn the_user_agent_names_the_tool_and_nothing_else() {
    assert!(USER_AGENT.starts_with("factorio-optimizer-blueprint-tools/"), "{USER_AGENT}");
    for s in ["github", "@", "http", "mailto"] {
        assert!(!USER_AGENT.contains(s), "{USER_AGENT}");
    }
    let cache = scratch("fetch-ua");
    let clock = FakeClock::at(0.0);
    let s = site(&clock);
    Fetcher { cache, transport: s.clone(), clock }.get("-FixtureBook01").unwrap();
    assert_eq!(s.seen.borrow()[0].1, USER_AGENT);
}
