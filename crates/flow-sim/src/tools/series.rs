//! Ports of tools/flow-sim/series.py and mseries.py: where the simulator parts from a game sampled while it ran.
//!
//! ```text
//! flow-sim series <run> [model.json] [--every S] [--samples FILE] [--data FILE | --no-upgrade]
//! flow-sim mseries <run> <game recall file> [--model FILE] [--data FILE | --no-upgrade]
//! ```
//!
//! series: the game's side is a time series of crafts by recipe sampled while the check ran (fo-check probe <run>
//! mods/factorio-optimizer-verify/probes/pf.lua --every S --append FILE; by default the file where samp_bash.sh wrote
//! them, mods/factorio-optimizer-verify/probes/out/samp2/<run>.jsonl). The model runs to the last sample with crafts
//! by recipe every S game seconds (default 5), and each game sample is set beside the model's nearest in time: how many
//! recipes agree (within 30%, or both under 10 crafts), the largest gaps, and the recipes that part first, with when.
//!
//! mseries: the game's side is mods/factorio-optimizer-verify/probes/recall_start.lua injected right after the build
//! (a --speed 1 run), read back with recall_get.lua into a file (`<tick> <unit>:<crafts>:<status>:<on> ...` a line).
//! The model runs its first 6000 ticks with every machine's crafts, status and cell decision every 30 ticks. For each
//! machine: when its cell first decided "on", game against model, and the first time their crafts are 2 or more apart;
//! the machines that part first are listed with their recipe.
//!
//! Changed from the scripts: the runs go in this process (no report files in the scratch folder); series takes the
//! samples from --samples FILE too. Of recipes that part at the same sample, series lists them by name (the script:
//! in its set's order, which Python's string hashing changed from run to run). Fixed: a sample whose crafts are an
//! empty table (`[]` from the game) counts as no crafts (the script stopped with AttributeError); a model run that
//! gives no series is said (IndexError); a machine of the record with no recipe in the model is listed as "None" (the
//! script stopped on formatting None).

use super::RunDir;
use crate::run::Options;
use crate::upgrade::Data;
use anyhow::{anyhow, bail, Context, Result};
use fo_check::py::fixed;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

pub const USAGE: &str = "flow-sim series <run> [model.json] [--every S] [--samples FILE] [--data FILE | --no-upgrade]";
pub const MUSAGE: &str = "flow-sim mseries <run> <game recall file> [--model FILE] [--data FILE | --no-upgrade]";

#[derive(Clone, Debug)]
pub struct SeriesArgs {
    pub run: String,
    pub model: Option<PathBuf>,
    pub every: u64,
    pub samples: Option<PathBuf>,
    pub data: Data,
}

pub fn parse(args: &[String]) -> Result<SeriesArgs> {
    let mut a = super::Args::new(args, USAGE);
    let every = a.num::<u64>("--every")?.unwrap_or(5);
    let samples = a.value("--samples")?.map(PathBuf::from);
    let data = super::compare::data_arg(&mut a)?;
    let pos = a.positionals(1, 2)?;
    Ok(SeriesArgs { run: pos[0].clone(), model: pos.get(1).map(PathBuf::from), every, samples, data })
}

/// A sample: ticks since the check's start and crafts by recipe.
pub type Sample = (i64, BTreeMap<String, i64>);

/// The game's samples in [text] (JSON lines with t and pf; others skipped), by time.
pub fn samples(text: &str) -> Result<Vec<Sample>> {
    let mut g = vec![];
    for l in text.lines().filter(|l| l.starts_with('{')) {
        let v: Value = serde_json::from_str(l).context("a sample")?;
        let (Some(t), Some(pf)) = (v.get("t"), v.get("pf")) else { continue };
        g.push((super::int(Some(t)), crafts(pf)));
    }
    g.sort_by_key(|s| s.0);
    Ok(g)
}

/// Crafts by recipe (an empty table, `[]`, is none).
pub fn crafts(pf: &Value) -> BTreeMap<String, i64> {
    pf.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), super::int(Some(v)))).collect()).unwrap_or_default()
}

/// Within 30% of each other, or both under 10.
fn close(a: i64, b: i64) -> bool {
    a.max(b) < 10 || ((a - b).abs() as f64) <= 0.3 * a.max(b) as f64
}

/// series.py's lines, from the game's samples [g] and the model's [s] (both by time).
pub fn series_lines(g: &[Sample], s: &[Sample]) -> Result<Vec<String>> {
    if s.is_empty() {
        bail!("the model's run gave no series");
    }
    let ts: Vec<i64> = s.iter().map(|x| x.0).collect();
    let mut first: BTreeMap<String, (i64, i64, i64)> = BTreeMap::new();
    let mut out = vec!["game min  agree/recipes   largest gaps".to_string()];
    for (t, gpf) in g {
        // the model's sample nearest in time (bisect_left, then the one before when it is nearer)
        let mut i = ts.partition_point(|x| x < t).min(s.len() - 1);
        if i > 0 && (ts[i - 1] - t).abs() < (ts[i] - t).abs() {
            i -= 1;
        }
        let spf = &s[i].1;
        let keys: BTreeSet<&String> = gpf.keys().chain(spf.keys()).collect();
        let at = |m: &BTreeMap<String, i64>, k: &str| m.get(k).copied().unwrap_or(0);
        let mut bad: Vec<(i64, &String)> = keys
            .iter()
            .filter(|k| !close(at(gpf, k), at(spf, k)))
            .map(|k| ((at(gpf, k) - at(spf, k)).abs(), *k))
            .collect();
        for (_, k) in &bad {
            first.entry((*k).clone()).or_insert((*t, at(gpf, k), at(spf, k)));
        }
        bad.sort_by(|a, b| b.cmp(a));
        let gaps: Vec<String> =
            bad.iter().take(4).map(|(_, k)| format!("{} {}/{}", k, at(gpf, k), at(spf, k))).collect();
        out.push(format!(
            "{:>8}  {:4}/{:<4}   {}",
            fixed(*t as f64 / 3600.0, 1),
            keys.len() - bad.len(),
            keys.len(),
            gaps.join(", ")
        ));
    }
    out.push(String::new());
    out.push("first to part (game minute: game/sim then):".into());
    let mut firsts: Vec<(&String, &(i64, i64, i64))> = first.iter().collect();
    // (by time; at the same time by name)
    firsts.sort_by_key(|(_, v)| v.0);
    for (k, (t, a, b)) in firsts.into_iter().take(40) {
        out.push(format!("  {:>7}  {:40} {}/{}", fixed(*t as f64 / 3600.0, 1), k, a, b));
    }
    Ok(out)
}

/// The default samples file of [run] (where samp_bash.sh wrote them), in the working directory or the repository.
fn default_samples(run: &str) -> PathBuf {
    let rel = Path::new("mods/factorio-optimizer-verify/probes/out/samp2").join(format!("{run}.jsonl"));
    if rel.exists() {
        rel
    } else {
        crate::upgrade::repo().join(rel)
    }
}

/// series.py: lines go to [say].
pub fn series(a: &SeriesArgs, say: &mut dyn FnMut(&str)) -> Result<()> {
    let dir = RunDir::find(&a.run);
    let model_path = a.model.clone().unwrap_or_else(|| dir.model());
    let samp = a.samples.clone().unwrap_or_else(|| default_samples(&dir.name));
    let text = std::fs::read_to_string(&samp).with_context(|| samp.display().to_string())?;
    let g = samples(&text)?;
    let last = g.last().ok_or_else(|| anyhow!("no samples in {}", samp.display()))?.0;
    // (the hours as the script passed them on the command line: four decimals)
    let hours: f64 = fixed(last as f64 / 216000.0 + 0.01, 4).parse()?;
    let model = super::read_model(&model_path, &a.data)?;
    let o = Options { hours: Some(hours), series_every_s: Some(a.every), ..Options::default() };
    let (_, rep) = super::run(&model, &super::programs(None), &o, None);
    let s: Vec<Sample> =
        rep.series.iter().map(|x| (super::int(x.get("t")), x.get("pf").map(crafts).unwrap_or_default())).collect();
    for l in series_lines(&g, &s)? {
        say(&l);
    }
    Ok(())
}

/// A machine at a moment: crafts, status, cell decision ("1" on, "0" off, "-" no cell).
pub type MState = (i64, String, String);
/// Records by time: each machine's state by unit number.
pub type MSeries = Vec<(i64, Vec<(u64, MState)>)>;

/// Records as recall_get.lua and --mseries write them: `<tick> <unit>:<crafts>:<status>:<on> ...`; lines not
/// starting with a number are skipped.
pub fn mrecords<'a>(lines: impl IntoIterator<Item = &'a str>) -> Result<MSeries> {
    let mut out = vec![];
    for l in lines {
        let mut p = l.split_whitespace();
        let Some(t) = p.next().filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())) else { continue };
        let mut d = vec![];
        for x in p {
            let f: Vec<&str> = x.split(':').collect();
            let [u, fin, st, on] = f.as_slice() else { bail!("not unit:crafts:status:on: {x}") };
            let u: u64 = u.parse().with_context(|| format!("a unit number: {x}"))?;
            let fin: i64 = fin.parse().with_context(|| format!("crafts: {x}"))?;
            match d.iter_mut().find(|(k, _): &&mut (u64, MState)| *k == u) {
                Some(e) => e.1 = (fin, st.to_string(), on.to_string()),
                None => d.push((u, (fin, st.to_string(), on.to_string()))),
            }
        }
        out.push((t.parse()?, d));
    }
    Ok(out)
}

/// The first time machine [u]'s cell decided "on".
fn first_on(series: &MSeries, u: u64) -> Option<i64> {
    series.iter().find(|(_, d)| d.iter().any(|(k, s)| *k == u && s.2 == "1")).map(|(t, _)| *t)
}

/// mseries.py's lines, from the game's records [g], the model's [s] and the model's recipe by machine [rec].
pub fn mseries_lines(g: &MSeries, s: &MSeries, rec: &HashMap<u64, String>) -> Result<Vec<String>> {
    let Some((_, first)) = g.first() else { bail!("no records in the game's file") };
    let get = |d: &[(u64, MState)], u: u64| d.iter().find(|(k, _)| *k == u).map(|(_, s)| s.clone());
    let mut rows = vec![];
    for (u, _) in first {
        let gt: Vec<(i64, i64)> = g.iter().filter_map(|(t, d)| get(d, *u).map(|s| (*t, s.0))).collect();
        // the model's record nearest in time (the first of equally near ones)
        let sm: Vec<i64> = if s.is_empty() {
            vec![]
        } else {
            gt.iter()
                .map(|(t, _)| {
                    let mut best = 0;
                    for (i, (ts, _)) in s.iter().enumerate() {
                        if (ts - t).abs() < (s[best].0 - t).abs() {
                            best = i;
                        }
                    }
                    get(&s[best].1, *u).map_or(0, |x| x.0)
                })
                .collect()
        };
        let part = gt.iter().zip(sm.iter()).find(|((_, a), b)| (a - *b).abs() >= 2).map(|((t, a), b)| (*t, *a, *b));
        rows.push((
            part.map_or(1_000_000_000, |p| p.0),
            *u,
            rec.get(u).cloned(),
            first_on(g, *u),
            first_on(s, *u),
            part,
        ));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut out =
        vec!["first gap (tick)  machine  recipe  first on game/model  crafts game/model at the gap".to_string()];
    let opt = |x: Option<i64>| x.map_or("None".to_string(), |v| v.to_string());
    for (t, u, r, ga, sa, part) in rows.iter().take(40) {
        let Some((_, a, b)) = part else { break };
        out.push(format!("  {t:6}  #{u}  {:34} on {}/{}  {a}/{b}", r.as_deref().unwrap_or("None"), opt(*ga), opt(*sa)));
    }
    out.push(format!(
        "{} of {} machines never 2 crafts apart over the record",
        rows.iter().filter(|r| r.5.is_none()).count(),
        rows.len()
    ));
    Ok(out)
}

#[derive(Clone, Debug)]
pub struct MSeriesArgs {
    pub run: String,
    pub game: PathBuf,
    pub model: Option<PathBuf>,
    pub data: Data,
}

pub fn parse_m(args: &[String]) -> Result<MSeriesArgs> {
    let mut a = super::Args::new(args, MUSAGE);
    let model = a.value("--model")?.map(PathBuf::from);
    let data = super::compare::data_arg(&mut a)?;
    let pos = a.positionals(2, 2)?;
    Ok(MSeriesArgs { run: pos[0].clone(), game: PathBuf::from(&pos[1]), model, data })
}

/// The recipe of each machine (an entity with a speed) of [model], by unit number: its recipe, else the one its plan
/// gave it.
pub fn recipes_of(model: &Value) -> HashMap<u64, String> {
    let mut rec = HashMap::new();
    for e in super::list(model.get("entities")) {
        if e.get("speed").is_some_and(|s| !s.is_null()) {
            // (recipe or plan_recipe, as Python's `or` takes them: an empty name counts as none)
            let name = |k: &str| e.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
            let r = name("recipe").or_else(|| name("plan_recipe"));
            if let (Some(id), Some(r)) = (e.get("id").and_then(Value::as_u64), r) {
                rec.insert(id, r.to_string());
            }
        }
    }
    rec
}

/// mseries.py: lines go to [say].
pub fn mseries(a: &MSeriesArgs, say: &mut dyn FnMut(&str)) -> Result<()> {
    let dir = RunDir::find(&a.run);
    let model_path = a.model.clone().unwrap_or_else(|| dir.model());
    let model = super::read_model(&model_path, &a.data)?;
    let rec = recipes_of(&model);
    let text = std::fs::read_to_string(&a.game).with_context(|| a.game.display().to_string())?;
    let g = mrecords(text.lines())?;
    let o = Options { hours: Some(0.03), mseries_every: Some(30), ..Options::default() };
    let (_, rep) = super::run(&model, &super::programs(None), &o, None);
    let s = mrecords(rep.mseries.iter().map(String::as_str))?;
    for l in mseries_lines(&g, &s, &rec)? {
        say(&l);
    }
    Ok(())
}
