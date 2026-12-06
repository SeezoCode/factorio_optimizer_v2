//! Port of tools/blueprints/benchmark.py: community designs against the optimizer's layouts for the same jobs, as
//! markdown tables.
//!
//! designs.json (docs/community_benchmark) lists each design: its factorio.school key and pick path, and the job that
//! matches it (same products and rates, machine and belt tier, modules and beacons). For each one this takes the
//! blueprint (fetch, cached), measures it (analyze), measures the optimizer's layout for the job and, where there are
//! in-game check logs (`fo check` or verify.py on `fo bp testcopy`'s test copy), adds what the game made.
//!
//! The optimizer's layout for job `<name>` (the job file's name) is looked for in `<solves>/<name>/`: a run folder of
//! `fo run` (emit/best_output_string.txt) or an old out folder (best_output_string.txt). Its in-game log is
//! `<solves>/<name>.verify.log`, a community test copy's `<dir>/<id>.verify.log` for each `--verify LABEL=DIR`.

use crate::analyze::{analyze, AnalyzeOptions, Metrics};
use crate::fmt::{fixed, g_prec};
use crate::gamedata::BpData;
use crate::input::{decode, pick, walk};
use anyhow::{anyhow, Context, Result};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// One design of designs.json.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Design {
    pub id: String,
    /// The factorio.school key of its blueprint (or book).
    pub key: String,
    /// The blueprint in the book (an index path, as `fo bp analyze --list` shows), none for a lone blueprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book: Option<String>,
    pub url: String,
    /// The job file the optimizer ran for it (relative to the repository).
    pub job: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub furnace_recipe: Option<String>,
}

/// What an in-game check log says: the verdict (PASS, FAIL, ? when it has none), what came out per second by item,
/// and the faults.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VerifyResult {
    pub verdict: String,
    pub outputs: IndexMap<String, f64>,
    pub reasons: String,
}

/// One design measured.
#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub design: Design,
    pub favorites: i64,
    pub community: Metrics,
    pub solver: Option<Metrics>,
    pub verify: Vec<Option<VerifyResult>>,
    pub solver_verify: Option<VerifyResult>,
}

/// Where to look.
pub struct Sources<'a> {
    /// Folder with a run (or out) folder per job name, and `<job>.verify.log`.
    pub solves: PathBuf,
    /// LABEL, folder of `<id>.verify.log` for the community test copies.
    pub verify: Vec<(String, PathBuf)>,
    /// Folders a relative job path is tried against, in order (the working folder, the repository).
    pub bases: Vec<PathBuf>,
    /// A factorio.school record by key (fetch, cached).
    pub record: &'a dyn Fn(&str) -> Result<Value>,
}

/// The file names a job's layout may be in, in the order they are tried.
pub fn solver_blueprint(solves: &Path, job: &str) -> Option<PathBuf> {
    [solves.join(job).join("emit/best_output_string.txt"), solves.join(job).join("best_output_string.txt")]
        .into_iter()
        .find(|p| p.is_file())
}

/// A job's name: its file name without the extension.
pub fn job_name(job: &str) -> String {
    Path::new(job).file_stem().map_or_else(|| job.to_string(), |s| s.to_string_lossy().into_owned())
}

fn resolve(bases: &[PathBuf], p: &str) -> PathBuf {
    let path = Path::new(p);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    bases.iter().map(|b| b.join(path)).find(|q| q.is_file()).unwrap_or_else(|| path.to_path_buf())
}

/// The job's targets, comma separated: from the design's job file, else the run folder's job.json.
fn job_products(src: &Sources, d: &Design) -> Result<String> {
    let run_job = src.solves.join(job_name(&d.job)).join("job.json");
    let path = resolve(&src.bases, &d.job);
    let path = if path.is_file() { path } else { run_job };
    let job: Value = serde_json::from_str(&std::fs::read_to_string(&path).with_context(|| format!("job {}", d.job))?)
        .with_context(|| format!("job {}", path.display()))?;
    let names: Vec<&str> =
        job["targets"].as_array().map_or(vec![], |t| t.iter().filter_map(|t| t["name"].as_str()).collect());
    Ok(names.join(","))
}

/// The community design measured, and its favourites.
pub fn measure_community(d: &Design, data: &BpData, src: &Sources) -> Result<(Metrics, i64)> {
    let rec = (src.record)(&d.key).with_context(|| format!("design {}: blueprint {}", d.id, d.key))?;
    let s =
        rec["blueprintString"].as_str().ok_or_else(|| anyhow!("design {}: the record has no blueprintString", d.id))?;
    let obj = decode(s).with_context(|| format!("design {}", d.id))?;
    // (benchmark.py stopped with a bare StopIteration when the pick was not in the book.)
    let b = pick(&obj, Some(d.pick.as_deref().unwrap_or("")).filter(|p| !p.is_empty()))
        .with_context(|| format!("design {}: pick {:?}", d.id, d.pick.as_deref().unwrap_or("")))?;
    let o = AnalyzeOptions { product: d.product.clone(), furnace_recipe: d.furnace_recipe.clone(), research_prod: 0.0 };
    Ok((analyze(b.blueprint, data, &o), rec["numberOfFavorites"].as_i64().unwrap_or(0)))
}

/// The optimizer's layout for the design's job measured, if it is there.
pub fn measure_solver(d: &Design, data: &BpData, src: &Sources) -> Result<Option<Metrics>> {
    let Some(f) = solver_blueprint(&src.solves, &job_name(&d.job)) else { return Ok(None) };
    let text = std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?;
    let obj = decode(&text).with_context(|| format!("{}", f.display()))?;
    let all = walk(&obj);
    let b = all.first().ok_or_else(|| anyhow!("{}: no blueprint in it", f.display()))?;
    let o = AnalyzeOptions { product: Some(job_products(src, d)?), ..Default::default() };
    Ok(Some(analyze(b.blueprint, data, &o)))
}

/// An in-game check log read (none when there is no such file).
pub fn read_verify(path: &Path) -> Option<VerifyResult> {
    let bytes = std::fs::read(path).ok()?;
    Some(parse_verify(&String::from_utf8_lossy(&bytes)))
}

/// The verdict, outputs and faults of a check log (verify.py's or `fo check`'s text, the same words).
///
/// Outputs are the "Outputs (per second):" section: a planned port's line ("item at (x,y) edge got planned want
/// pct") counts its got rate, an unplanned output's ("(output) at (x,y) item v, item v") each of its items. Any item
/// name is read, temperatures and qualities included ("steam#500", benchmark.py's pattern took only a-z, 0-9 and
/// '-'), and any number form ("1e-05").
pub fn parse_verify(text: &str) -> VerifyResult {
    let lines: Vec<&str> = text.lines().collect();
    let verdict = if lines.iter().any(|l| l.trim_end() == "PASS") {
        "PASS"
    } else if lines.iter().any(|l| l.trim_end() == "FAIL") {
        "FAIL"
    } else {
        "?"
    };
    let mut outs: IndexMap<String, f64> = IndexMap::new();
    if let Some(start) = lines.iter().position(|l| l.trim_end() == "Outputs (per second):") {
        for l in &lines[start + 1..] {
            if l.trim().is_empty() || !l.starts_with(char::is_whitespace) {
                break;
            }
            let t = l.trim_start();
            // After "at (x,y)".
            let after_at = t.find(" at (").and_then(|i| t[i..].find(')').map(|j| &t[i + j + 1..]));
            let Some(rest) = after_at else { continue };
            if t.starts_with("(output)") || t.starts_with("(not a planned port)") {
                for pair in rest.split(", ") {
                    let mut w = pair.split_whitespace();
                    if let (Some(item), Some(v)) = (w.next(), w.next()) {
                        if let Ok(v) = v.parse::<f64>() {
                            *outs.entry(item.to_string()).or_default() += v;
                        }
                    }
                }
            } else {
                let item = t.split_whitespace().next().unwrap_or("");
                let words: Vec<&str> = rest.split_whitespace().collect();
                if let Some(k) = words.iter().position(|w| *w == "planned") {
                    if let Some(v) = k.checked_sub(1).and_then(|i| words[i].parse::<f64>().ok()) {
                        *outs.entry(item.to_string()).or_default() += v;
                    }
                }
            }
        }
    }
    let reasons: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("  - ")).collect();
    VerifyResult { verdict: verdict.into(), outputs: outs, reasons: reasons.join("; ") }
}

/// Every design measured.
pub fn measure_all(designs: &[Design], data: &BpData, src: &Sources) -> Result<Vec<Row>> {
    let mut rows = vec![];
    for d in designs {
        let (community, favorites) = measure_community(d, data, src)?;
        let solver = measure_solver(d, data, src)?;
        let verify = src.verify.iter().map(|(_, dir)| read_verify(&dir.join(format!("{}.verify.log", d.id)))).collect();
        let solver_verify = read_verify(&src.solves.join(format!("{}.verify.log", job_name(&d.job))));
        rows.push(Row { design: d.clone(), favorites, community, solver, verify, solver_verify });
    }
    Ok(rows)
}

/// The figures one table row takes from a layout's metrics.
struct Figures {
    bbox: String,
    area: i64,
    machines: usize,
    beacons: usize,
    belts: usize,
    inserters: usize,
    poles: usize,
    /// Area per item/s of the products.
    area_per: Option<f64>,
    /// Inserters from a machine straight into another.
    di: usize,
}

fn figures(m: &Metrics) -> Figures {
    let rate: f64 = m.products_supported.values().sum();
    Figures {
        bbox: format!("{}×{}", m.bbox[0], m.bbox[1]),
        area: m.area,
        machines: m.n_machines,
        beacons: m.beacons,
        belts: m.belt_tiles,
        inserters: m.n_inserters,
        poles: m.n_poles,
        area_per: (rate != 0.0).then(|| m.area as f64 / rate),
        di: m.inserter_links.get("machine->machine").copied().unwrap_or(0),
    }
}

/// A product's short name in the tables ("automation", "circuit", "iron").
pub fn short(item: &str) -> String {
    item.replace("-science-pack", "").replace("electronic-circuit", "circuit").replace("-bar", "")
}

fn verify_cell(v: Option<&VerifyResult>, products: &[&String]) -> String {
    let Some(v) = v else { return "–".into() };
    let got: Vec<String> = v
        .outputs
        .iter()
        .filter(|(k, _)| products.contains(k))
        .map(|(k, x)| format!("{} {}", short(k), fixed(*x, 2)))
        .collect();
    let rate = if got.is_empty() { "nothing".to_string() } else { got.join(", ") };
    if v.verdict == "PASS" {
        rate
    } else {
        format!("{rate} ✗")
    }
}

/// The pattern columns: inserters and belt tiles per machine, undergrounds, splitters, direct insertion, long-handed
/// over a belt, belts with 2+ items, belts served from both sides.
fn pattern_cells(m: &Metrics) -> [String; 8] {
    let per_machine = |n: usize| fixed(n as f64 / m.n_machines.max(1) as f64, 1);
    let p = &m.pattern_counts;
    [
        per_machine(m.n_inserters),
        per_machine(m.belt_tiles),
        m.undergrounds.values().sum::<usize>().to_string(),
        m.splitters.values().sum::<usize>().to_string(),
        p.direct_insertion.to_string(),
        p.long_over_belt.to_string(),
        p.multi_item_belts.to_string(),
        p.two_sided_belts.to_string(),
    ]
}

/// The three tables: sizes and parts (community, optimizer, area per item/s compared), in-game results, layout
/// patterns ("community / optimizer").
pub fn tables(rows: &[Row], verify_labels: &[String]) -> String {
    let mut t1 = vec![
        "| design | made /s | community box = area | machines | beacons | belt tiles | inserters (DI) | poles \
         | solver box = area | machines | beacons | belt tiles | inserters (DI) | poles | solver ÷ community, area per item/s |"
            .to_string(),
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|".to_string(),
    ];
    // (benchmark.py's header had one cell too many for its separator when no --verify was given.)
    let mut head2 = vec!["design".to_string()];
    for (i, l) in verify_labels.iter().enumerate() {
        head2.push(if i == 0 { format!("community in game: research {l}") } else { format!("research {l}") });
    }
    head2.push("solver in game".into());
    let mut t2 = vec![format!("| {} |", head2.join(" | ")), format!("|{}", "---|".repeat(head2.len()))];
    let mut t3 = vec![
        "| design | inserters per machine (C / S) | belt tiles per machine | undergrounds | splitters | direct insertion \
         | long-handed over a belt | belts with 2+ items | belts served from both sides |"
            .to_string(),
        "|---|---|---|---|---|---|---|---|---|".to_string(),
    ];
    for r in rows {
        let d = &r.design;
        let c = figures(&r.community);
        let s = r.solver.as_ref().map(figures);
        let products: Vec<&String> = r.community.products_supported.keys().collect();
        let made = r
            .community
            .products_supported
            .iter()
            .map(|(k, v)| format!("{} {}", short(k), g_prec(*v, 3)))
            .collect::<Vec<_>>()
            .join(", ");
        let ratio = match (&s, c.area_per) {
            (Some(s), Some(ca)) if ca != 0.0 => s.area_per.map_or("–".into(), |sa| fixed(sa / ca, 2)),
            _ => "–".into(),
        };
        let sp = match &s {
            Some(s) => format!(
                "{} = {} | {} | {} | {} | {} ({}) | {}",
                s.bbox, s.area, s.machines, s.beacons, s.belts, s.inserters, s.di, s.poles
            ),
            None => "– | | | | |".into(),
        };
        t1.push(format!(
            "| [{}]({}) {} | {made} | {} = {} | {} | {} | {} | {} ({}) | {} | {sp} | {ratio} |",
            d.id, d.url, d.title, c.bbox, c.area, c.machines, c.beacons, c.belts, c.inserters, c.di, c.poles
        ));
        let mut cells: Vec<String> = r.verify.iter().map(|v| verify_cell(v.as_ref(), &products)).collect();
        cells.push(verify_cell(r.solver_verify.as_ref(), &products));
        t2.push(format!("| {} | {} |", d.id, cells.join(" | ")));
        let cc = pattern_cells(&r.community);
        let sc = r.solver.as_ref().map(pattern_cells);
        let pairs: Vec<String> =
            (0..8).map(|i| format!("{} / {}", cc[i], sc.as_ref().map_or("–", |s| s[i].as_str()))).collect();
        t3.push(format!("| {} | {} |", d.id, pairs.join(" | ")));
    }
    format!("{}\n\n{}\n\n{}", t1.join("\n"), t2.join("\n"), t3.join("\n"))
}
