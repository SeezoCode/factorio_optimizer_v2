//! The results view: every layout and its verdicts by help level, grouped by what the layouts make (their targets), and
//! for each level the best verdict of any of them. It is the page's Results tab (GET /api/results) and `fo results`,
//! which prints the table or writes it into markdown files between `<!-- campaign:start -->` and
//! `<!-- campaign:end -->` (tools/py-campaign/builds_page.py and progress.py, ported).
//!
//! Layouts come from two places:
//! - run folders: a run's emitted layout, the flow model's verdicts (sim/levels) and the game's (check/levels), see
//!   fo_run::verdicts;
//! - the campaign's old check folders (`--legacy solves`): a layout is a folder with best_blueprint.json, a check a
//!   folder with cmd.txt and level.txt whose verify.out holds the verdict, matched to the layout it checked by its
//!   blueprint string.
//!
//! A campaign file (`--campaign`, JSON) can list the items to show in order, each with a note for when it has no layout
//! yet and the name to show: `{"items": [{"item": "py-science-pack-4", "name": "pY science pack 4", "note": "51 blocks
//! laid out; stitch not run"}]}`. With one, only the old folders of its items count as layouts.

use anyhow::{Context, Result};
use fo_run::rundir::{sha256_hex, Phase, RunDir};
use fo_run::verdicts::{self, LevelVerdict};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The levels as the table shows them, most help first (the campaign's columns: the levels with starters all along
/// before the plain ones).
pub const LEVEL_ORDER: &[&str] = &["L5", "L4", "L3s", "L2s", "L1s", "L3", "L2", "L1c", "L1", "L0"];

#[derive(Clone, Debug, Serialize)]
pub struct LevelName {
    pub name: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Results {
    pub levels: Vec<LevelName>,
    pub sciences: Vec<Science>,
}

/// What a group of layouts makes, its layouts, and the best verdict at each level.
#[derive(Clone, Debug, Serialize)]
pub struct Science {
    /// The targets, joined: "automation-science-pack".
    pub item: String,
    pub name: String,
    /// The campaign file's note, shown while there is no layout.
    pub note: Option<String>,
    pub layouts: Vec<LayoutRow>,
    /// Level -> the best of its layouts' verdicts there.
    pub best: BTreeMap<String, Best>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Best {
    /// The game's best verdict and the layout it was given to.
    pub game: Option<(String, LevelVerdict)>,
    /// The flow model's.
    pub model: Option<(String, LevelVerdict)>,
    /// A layout being checked at this level now.
    pub running: Option<String>,
}

/// One layout: a run folder (or an old campaign folder) and its verdicts.
#[derive(Clone, Debug, Default, Serialize)]
pub struct LayoutRow {
    /// The run's name (the folder's, for an old campaign folder).
    pub run: String,
    /// An old campaign folder (no run to open in the page).
    pub legacy: bool,
    pub machines: Option<usize>,
    pub entities: Option<usize>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// Level -> the game's latest verdict there.
    pub game: BTreeMap<String, LevelVerdict>,
    /// Level -> the flow model's.
    pub model: BTreeMap<String, LevelVerdict>,
    /// Levels a check or sim runs at now.
    pub running: Vec<String>,
}

/// The campaign file: the items to show, in order, with notes.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Campaign {
    #[serde(default)]
    pub items: Vec<CampaignItem>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct CampaignItem {
    pub item: String,
    /// The name to show (the game's: "pY science pack 1"); else one made from the item's.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// "py-science-pack-1" -> "Py science pack 1".
pub fn display_name(item: &str) -> String {
    let s = item.replace('-', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

/// Every layout under [runs] (and [legacy]), grouped and ranked.
pub fn collect(runs: &Path, legacy: Option<&Path>, campaign: &Campaign) -> Result<Results> {
    let labels: BTreeMap<String, String> =
        fo_check::Level::all().into_iter().map(|l| (l.name.to_string(), l.label.to_string())).collect();
    let mut level_names: Vec<String> = LEVEL_ORDER.iter().map(|s| s.to_string()).collect();
    for l in labels.keys() {
        if !level_names.contains(l) {
            level_names.push(l.clone());
        }
    }
    let mut groups: BTreeMap<String, Vec<LayoutRow>> = BTreeMap::new();
    for (key, row) in run_layouts(runs)?.into_iter().chain(match legacy {
        Some(d) => legacy_layouts(d, campaign)?,
        None => vec![],
    }) {
        groups.entry(key).or_default().push(row);
    }
    // The campaign's items first, in its order (with or without layouts), then the rest by name.
    let mut order: Vec<String> = campaign.items.iter().map(|c| c.item.clone()).collect();
    for k in groups.keys() {
        if !order.contains(k) {
            order.push(k.clone());
        }
    }
    let notes: BTreeMap<&str, &str> =
        campaign.items.iter().filter_map(|c| c.note.as_deref().map(|n| (c.item.as_str(), n))).collect();
    let names: BTreeMap<&str, &str> =
        campaign.items.iter().filter_map(|c| c.name.as_deref().map(|n| (c.item.as_str(), n))).collect();
    let sciences = order
        .into_iter()
        .map(|item| {
            let layouts = groups.remove(&item).unwrap_or_default();
            let best = best_by_level(&layouts);
            Science {
                name: names
                    .get(item.as_str())
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| item.split(" + ").map(display_name).collect::<Vec<_>>().join(" + ")),
                note: notes.get(item.as_str()).map(|s| s.to_string()),
                item,
                layouts,
                best,
            }
        })
        .collect();
    Ok(Results {
        levels: level_names
            .into_iter()
            .map(|n| LevelName { label: labels.get(&n).cloned().unwrap_or_default(), name: n })
            .collect(),
        sciences,
    })
}

/// For each level: the best game verdict of the layouts, the best model verdict, and a layout running there.
fn best_by_level(layouts: &[LayoutRow]) -> BTreeMap<String, Best> {
    let mut best: BTreeMap<String, Best> = BTreeMap::new();
    for l in layouts {
        for (lv, v) in &l.game {
            let b = best.entry(lv.clone()).or_default();
            if b.game.as_ref().is_none_or(|(_, o)| v.rank() > o.rank()) {
                b.game = Some((l.run.clone(), v.clone()));
            }
        }
        for (lv, v) in &l.model {
            let b = best.entry(lv.clone()).or_default();
            if b.model.as_ref().is_none_or(|(_, o)| v.rank() > o.rank()) {
                b.model = Some((l.run.clone(), v.clone()));
            }
        }
        for lv in &l.running {
            best.entry(lv.clone()).or_default().running.get_or_insert_with(|| l.run.clone());
        }
    }
    best
}

/// The run folders under [runs] that have a layout (emitted, or at least searched): (what they make, the row).
fn run_layouts(runs: &Path) -> Result<Vec<(String, LayoutRow)>> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(runs) else { return Ok(out) };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("job.json").is_file()).collect();
    dirs.sort();
    for d in dirs {
        let Ok(run) = RunDir::open(&d) else { continue };
        let Ok(config) = run.config() else { continue };
        let emit = run.dir(Phase::Emit);
        if !emit.join("best_output_string.txt").is_file() {
            continue;
        }
        let mut targets: Vec<String> = config.targets.iter().map(|t| t.name.clone()).collect();
        targets.sort();
        let mut row = LayoutRow { run: run.name(), ..Default::default() };
        row.machines = json_file(&run.dir(Phase::Plan).join("plan.json"))
            .and_then(|p| p["machines"].as_array().map(|a| a.len()));
        row.entities = json_file(&emit.join("best_blueprint.json"))
            .and_then(|b| b["blueprint"]["entities"].as_array().map(|a| a.len()));
        if let Some(l) = json_file(&emit.join("layout.json")) {
            row.width = l["w"].as_f64();
            row.height = l["h"].as_f64();
        }
        row.game = verdicts::latest(&run, Phase::Check);
        row.model = verdicts::latest(&run, Phase::Sim);
        if let Ok(states) = run.states() {
            for s in states.iter().filter(|s| s.state == "running" && matches!(s.phase, Phase::Sim | Phase::Check)) {
                let lv = std::fs::read_to_string(run.dir(s.phase).join("level.txt"))
                    .map(|t| t.trim().to_string())
                    .unwrap_or_default();
                if !lv.is_empty() && !row.running.contains(&lv) {
                    row.running.push(lv);
                }
            }
        }
        out.push((targets.join(" + "), row));
    }
    Ok(out)
}

fn json_file(p: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// The campaign's old folders under [solves]: each layout (a folder with best_blueprint.json, named
/// <science>_<suffix>), oldest first, with the checks run on it. With a campaign file, only the layouts of its items
/// (a check's own folder can hold a copy of the blueprint too; it is not another layout).
fn legacy_layouts(solves: &Path, campaign: &Campaign) -> Result<Vec<(String, LayoutRow)>> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(solves)
        .with_context(|| format!("the old campaign folder {}", solves.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let name_of = |p: &Path| p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let bp_key = |p: &Path| std::fs::read(p.join("best_output_string.txt")).ok().map(|b| sha256_hex(b.trim_ascii()));
    // Layouts, oldest first (a later layout with the same blueprint string is the same layout: the first one keeps it).
    let science_of_dir = |d: &Path| {
        let name = name_of(d);
        solves_targets(solves, &name).unwrap_or_else(|| science_of(&name))
    };
    let mut layouts: Vec<(PathBuf, f64)> = dirs
        .iter()
        .filter(|d| d.join("best_blueprint.json").is_file())
        .filter(|d| campaign.items.is_empty() || campaign.items.iter().any(|c| c.item == science_of_dir(d)))
        .map(|d| (d.clone(), mtime(&d.join("best_blueprint.json"))))
        .collect();
    layouts.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut by_key: BTreeMap<String, String> = BTreeMap::new();
    for (d, _) in &layouts {
        if let Some(k) = bp_key(d) {
            by_key.entry(k).or_insert_with(|| name_of(d));
        }
    }
    let mut rows: IndexMap<String, (String, LayoutRow)> = IndexMap::new();
    for (d, _) in &layouts {
        let name = name_of(d);
        let science = science_of_dir(d);
        let mut row = LayoutRow { run: name.clone(), legacy: true, ..Default::default() };
        row.machines = json_file(&d.join("plan.json")).and_then(|p| p["machines"].as_array().map(|a| a.len()));
        if let Some(bp) = json_file(&d.join("best_blueprint.json")) {
            let es = bp["blueprint"]["entities"].as_array().cloned().unwrap_or_default();
            row.entities = Some(es.len());
            let xs: Vec<f64> = es.iter().filter_map(|e| e["position"]["x"].as_f64()).collect();
            let ys: Vec<f64> = es.iter().filter_map(|e| e["position"]["y"].as_f64()).collect();
            if !xs.is_empty() {
                let span = |v: &[f64]| v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min) + 1.0;
                row.width = Some(span(&xs).round());
                row.height = Some(span(&ys).round());
            }
        }
        rows.insert(name, (science, row));
    }
    // Checks: matched to the layout whose blueprint string they ran, else the first word of their cmd.txt (a check whose
    // copy got parts of its own).
    for d in dirs.iter().filter(|d| d.join("cmd.txt").is_file() && d.join("level.txt").is_file()) {
        let layout = bp_key(d).and_then(|k| by_key.get(&k).cloned()).or_else(|| {
            std::fs::read_to_string(d.join("cmd.txt")).ok().and_then(|t| t.split_whitespace().next().map(str::to_string))
        });
        let Some((science, row)) = layout.and_then(|l| rows.get_mut(&l)) else { continue };
        let level = std::fs::read_to_string(d.join("level.txt")).unwrap_or_default().trim().to_string();
        let Some(v) = legacy_verdict(d, &level, science) else { continue };
        // The level's shown check: the best of those on the layout.
        if row.game.get(&level).is_none_or(|o| v.rank() > o.rank()) {
            row.game.insert(level, v);
        }
    }
    Ok(rows.into_values().collect())
}

/// What an old layout folder's job (solves/jobs/<name>.json) makes, if it is there.
fn solves_targets(solves: &Path, name: &str) -> Option<String> {
    let j = json_file(&solves.join("jobs").join(format!("{name}.json")))?;
    let mut t: Vec<String> = j["targets"].as_array()?.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect();
    t.sort();
    (!t.is_empty()).then(|| t.join(" + "))
}

/// "py-science-pack-1_m2" -> "py-science-pack-1".
fn science_of(name: &str) -> String {
    name.rsplit_once('_').map_or(name, |(a, _)| a).to_string()
}

fn mtime(p: &Path) -> f64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

/// An old check's verdict from its verify.out: PASS or FAIL (none: stopped by hand, or still running under the old
/// launcher), the game hours it ran, the target's rate in percent of plan.
fn legacy_verdict(d: &Path, level: &str, science: &str) -> Option<LevelVerdict> {
    let txt = std::fs::read_to_string(d.join("verify.out")).ok()?;
    let line_starts = |w: &str| txt.lines().any(|l| l.starts_with(w));
    let (pass, checked) = (line_starts("PASS"), line_starts("PASS") || line_starts("FAIL"));
    // "running 7200 s warm-up + 79200 s measuring": the whole run's length.
    // (Inside a line: "built 2293 of 2293 entities, ...; running 7200.0 s warm-up + 36000.0 s measuring".)
    let window = txt.lines().find_map(|l| {
        let (_, rest) = l.split_once("running ")?;
        let (w, rest) = rest.split_once(" s warm-up + ")?;
        let (m, _) = rest.split_once(" s measuring")?;
        Some((w.trim().parse::<f64>().ok()?, m.trim().parse::<f64>().ok()?))
    });
    // "measure: 12966 of 43200 game seconds (11.1x real time); ...": how far it got (game seconds since the start,
    // warm-up included).
    let progress = txt.lines().rev().find_map(|l| {
        let rest = ["warmup: ", "measure: "].iter().find_map(|k| l.split_once(k).map(|(_, r)| r))?;
        let (n, rest) = rest.split_once(" of ")?;
        let (_, rest) = rest.split_once(' ')?;
        rest.starts_with("game seconds").then_some(())?;
        n.trim().parse::<f64>().ok()
    });
    let hours = match (checked, window, progress) {
        (true, Some((w, m)), _) => (w + m) / 3600.0,
        (_, _, Some(s)) => s / 3600.0,
        _ => 0.0,
    };
    // "total <science>   0.0500   planned 0.0500   100.0%"
    let pct = txt.lines().filter_map(|l| {
        let rest = l.trim().strip_prefix("total ")?.trim_start().strip_prefix(science)?;
        // The whole name: py-science-pack-1 is not py-science-pack-10.
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let words: Vec<&str> = rest.split_whitespace().collect();
        if words.len() >= 4 && words[1] == "planned" {
            words[3].trim_end_matches('%').parse::<f64>().ok()
        } else {
            None
        }
    });
    let mut ports = BTreeMap::new();
    if let Some(p) = pct.last() {
        ports.insert(science.to_string(), p);
    }
    let fails: Vec<String> =
        txt.lines().filter_map(|l| l.trim().strip_prefix("FAIL").map(|r| r.trim_start_matches(':').trim().to_string())).collect();
    Some(LevelVerdict {
        level: level.to_string(),
        label: String::new(),
        kind: "game".into(),
        pass,
        stopped: !checked,
        hours,
        warmup_hours: window.map_or(0.0, |(w, _)| w / 3600.0),
        ports,
        fails: fails.into_iter().filter(|f| !f.is_empty()).collect(),
        at: mtime(&d.join("verify.out")),
    })
}

/// A table cell: the game's verdict at a level ("**pass** 24 h", "fail, 63%", "stopped, 63%", "running, 3 h").
fn cell(b: Option<&Best>) -> String {
    let Some(b) = b else { return "·".into() };
    match &b.game {
        Some((_, v)) if v.pass => format!("**pass** {} h", trim_num(v.hours)),
        _ if b.running.is_some() => "running".into(),
        Some((_, v)) => {
            let pct = v.ports.values().cloned().fold(None, |m: Option<f64>, p| Some(m.map_or(p, |m| m.min(p))));
            format!("{}{}", if v.stopped { "stopped" } else { "fail" }, pct.map(|p| format!(", {}%", p.round())).unwrap_or_default())
        }
        None => "·".into(),
    }
}

fn trim_num(x: f64) -> String {
    let s = format!("{:.1}", x);
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

/// The table in markdown: a row per science, its machines (each layout's), the fairest level it passed in the game,
/// and each level's best game verdict.
pub fn markdown(r: &Results) -> String {
    let mut rows = vec![
        format!(
            "| Science | Machines | Fairest pass | {} |",
            r.levels.iter().map(|l| format!("{} {}", l.name, l.label)).collect::<Vec<_>>().join(" | ")
        ),
        format!("|---|---:|---|{}", "---|".repeat(r.levels.len())),
    ];
    for s in &r.sciences {
        if s.layouts.is_empty() {
            rows.push(format!(
                "| {} | {} | | {} |",
                s.name,
                s.note.as_deref().unwrap_or("no layout yet"),
                vec!["·"; r.levels.len()].join(" | ")
            ));
            continue;
        }
        let machines: Vec<String> = s.layouts.iter().map(|l| l.machines.map_or("?".into(), |m| m.to_string())).collect();
        let fairest = r.levels.iter().rev().find(|l| s.best.get(&l.name).and_then(|b| b.game.as_ref()).is_some_and(|(_, v)| v.pass));
        rows.push(format!(
            "| {} | {} | {} | {} |",
            s.name,
            machines.join(" / "),
            fairest.map_or("—".into(), |l| format!("**{} {}**", l.name, l.label)),
            r.levels.iter().map(|l| cell(s.best.get(&l.name))).collect::<Vec<_>>().join(" | ")
        ));
    }
    rows.join("\n")
}

/// Replaces what is between the campaign markers in [text] with [table]; None when the markers are not there.
pub fn put_between_markers(text: &str, table: &str) -> Option<String> {
    let (a, b) = ("<!-- campaign:start -->", "<!-- campaign:end -->");
    let i = text.find(a)?;
    let j = i + text[i..].find(b)?;
    Some(format!("{}{a}\n{table}\n{}", &text[..i], &text[j..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(level: &str, pass: bool, hours: f64, warmup: f64, at: f64) -> LevelVerdict {
        LevelVerdict {
            level: level.into(),
            kind: "game".into(),
            pass,
            hours,
            warmup_hours: warmup,
            at,
            ports: [("x".to_string(), if pass { 100.0 } else { 63.4 })].into(),
            ..Default::default()
        }
    }

    #[test]
    fn each_level_shows_the_best_layout_and_the_table_its_fairest_pass() {
        let a = LayoutRow {
            run: "a".into(),
            machines: Some(50),
            game: [("L1c".to_string(), v("L1c", true, 12.0, 2.0, 1.0)), ("L0".to_string(), v("L0", false, 24.0, 2.0, 1.0))]
                .into(),
            ..Default::default()
        };
        let b = LayoutRow {
            run: "b".into(),
            machines: Some(48),
            // A pass on a longer warm-up does not beat a fair pass.
            game: [("L1c".to_string(), v("L1c", true, 30.0, 6.0, 2.0))].into(),
            running: vec!["L0".into()],
            ..Default::default()
        };
        let best = best_by_level(&[a.clone(), b.clone()]);
        assert_eq!(best["L1c"].game.as_ref().unwrap().0, "a");
        assert_eq!(best["L0"].running.as_deref(), Some("b"));
        let r = Results {
            levels: ["L1c", "L0"].iter().map(|n| LevelName { name: n.to_string(), label: "x".into() }).collect(),
            sciences: vec![
                Science {
                    item: "x".into(),
                    name: "X".into(),
                    note: None,
                    layouts: vec![a, b],
                    best,
                },
                Science { item: "y".into(), name: "Y".into(), note: Some("not laid out".into()), layouts: vec![], best: Default::default() },
            ],
        };
        let t = markdown(&r);
        assert!(t.contains("| X | 50 / 48 | **L1c x** | **pass** 12 h | running |"), "{t}");
        assert!(t.contains("| Y | not laid out | | · | · |"), "{t}");
        let doc = "intro\n<!-- campaign:start -->\nold\n<!-- campaign:end -->\nafter";
        assert_eq!(put_between_markers(doc, "new").unwrap(), "intro\n<!-- campaign:start -->\nnew\n<!-- campaign:end -->\nafter");
        assert!(put_between_markers("no markers", "new").is_none());
    }

    #[test]
    fn an_old_check_reads_its_verdict_from_verify_out() {
        let d = std::env::temp_dir().join(format!("fo-results-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("verify.out"),
            "running 7200 s warm-up + 79200 s measuring\nwarmup: 3600 of 7200 game seconds\n\
             total py-science-pack-1   0.0500   planned 0.0500   100.0%\nPASS\n",
        )
        .unwrap();
        let v = legacy_verdict(&d, "L0", "py-science-pack-1").unwrap();
        assert!(v.pass && !v.stopped && (v.hours - 24.0).abs() < 1e-9 && v.fair());
        assert_eq!(v.ports["py-science-pack-1"], 100.0);
        std::fs::write(d.join("verify.out"), "running 7200 s warm-up + 79200 s measuring\nmeasure: 10800 of 79200 game seconds\n").unwrap();
        let v = legacy_verdict(&d, "L0", "py-science-pack-1").unwrap();
        assert!(!v.pass && v.stopped && (v.hours - 3.0).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&d);
    }
}
