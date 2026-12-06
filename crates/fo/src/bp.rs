//! Community blueprints next to the optimizer's (fo-blueprints, ports of tools/blueprints/*.py), and the game data
//! export (fo-check's export.rs, port of tools/factorio-exporter/export.py).
//!
//! ```text
//! fo bp analyze <bp> [--list] [--pick P] [--product X] [--json] [--map] [--data F] [--furnace-recipe R]
//! fo bp testcopy <bp> [--pick P] [--product X] [--out test.txt] [--keep-decor] [--data F]
//! fo bp benchmark <designs.json> --solves DIR [--verify LABEL=DIR]... [--json out.json] [--data F]
//! fo bp fetch search <text> [--version 2.0] [--n 40] [--page 1]
//! fo bp fetch get <key or page link>...
//! fo export-data <out.json> [--mods a,b] [--no-space-age] [--timeout 300] [--keep]
//! ```
//!
//! A blueprint argument is a blueprint string, a file holding one (a run's best_output_string.txt), the blueprint's
//! JSON, a cached factorio.school record, or "-" for stdin.

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use fo_blueprints::benchmark::{self, Design, Sources};
use fo_blueprints::fetch::{self, Fetcher, Search};
use fo_blueprints::testcopy::{self, TestCopyOptions};
use fo_blueprints::{analyze, decode, pick, read_input, AnalyzeOptions, BpData};
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum BpTool {
    /// Community blueprints: metrics and layout patterns, test copies for the in-game check, the benchmark against
    /// the optimizer's layouts, and factorio.school search and download.
    #[command(subcommand)]
    Bp(BpCommand),
    /// The game data the optimizer reads, exported from the local Factorio with any mods (base game and Space Age
    /// unless told otherwise). The game runs headless, in folders of its own; the user's mod list is left alone.
    ExportData(ExportArgs),
}

#[derive(Subcommand)]
pub enum BpCommand {
    /// A blueprint's footprint, parts, throughput (modules and beacons counted) and layout patterns.
    Analyze(AnalyzeArgs),
    /// A test copy of a blueprint for the in-game check: feeds on the belts that enter it, sinks on those that leave.
    Testcopy(TestcopyArgs),
    /// Community designs against the optimizer's layouts for the same jobs, as markdown tables.
    Benchmark(BenchmarkArgs),
    /// factorio.school search and download, at most one request per 2 s, cached outside the repository.
    #[command(subcommand)]
    Fetch(FetchCommand),
}

#[derive(Args)]
pub struct DataArg {
    /// Game data (recipes.json or an exporter file; default: the optimizer's built-in recipes.json).
    #[arg(long)]
    data: Option<PathBuf>,
}

#[derive(Args)]
pub struct AnalyzeArgs {
    /// Blueprint string, file, cached factorio.school record, or - for stdin.
    blueprint: String,
    /// List the blueprints in a book.
    #[arg(long)]
    list: bool,
    /// Index path (e.g. 2/5) or a piece of the label of one blueprint in a book.
    #[arg(long)]
    pick: Option<String>,
    /// Product(s) to measure, comma separated (default: made and not used inside).
    #[arg(long)]
    product: Option<String>,
    /// Recipe of furnaces that have none (blueprints leave it out; the optimizer's record it in a tag).
    #[arg(long)]
    furnace_recipe: Option<String>,
    /// Research productivity added to every recipe that takes productivity (0.1 = 10%).
    #[arg(long, default_value_t = 0.0)]
    research_prod: f64,
    /// The metrics as JSON.
    #[arg(long)]
    json: bool,
    /// Also draw the blueprint as text, one character per tile.
    #[arg(long)]
    map: bool,
    #[command(flatten)]
    data: DataArg,
}

#[derive(Args)]
pub struct TestcopyArgs {
    blueprint: String,
    /// Blueprint in a book, as `fo bp analyze --list` shows.
    #[arg(long)]
    pick: Option<String>,
    /// Product(s), comma separated (default: made and not used inside).
    #[arg(long)]
    product: Option<String>,
    /// Recipe of furnaces that have none.
    #[arg(long)]
    furnace_recipe: Option<String>,
    /// Write the test blueprint string here, and what was fed beside it (<name>_feeds.json); default: print it.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Keep lamps and combinators (default: left out).
    #[arg(long)]
    keep_decor: bool,
    #[command(flatten)]
    data: DataArg,
}

#[derive(Args)]
pub struct BenchmarkArgs {
    /// The designs (docs/community_benchmark/designs.json).
    designs: PathBuf,
    /// Folder with a run folder (or old out folder) per job name, and <job>.verify.log.
    #[arg(long)]
    solves: PathBuf,
    /// LABEL=DIR: a folder of <id>.verify.log for the community test copies (repeatable).
    #[arg(long)]
    verify: Vec<String>,
    /// Also write every metric here.
    #[arg(long)]
    json: Option<PathBuf>,
    /// The blueprint cache (default: FACTORIO_BP_CACHE, else ~/.cache/factorio-optimizer/blueprints).
    #[arg(long)]
    cache: Option<PathBuf>,
    #[command(flatten)]
    data: DataArg,
}

#[derive(Subcommand)]
pub enum FetchCommand {
    /// Search titles and descriptions, most favourited first.
    Search {
        text: String,
        /// Game version filter, e.g. 2.0.
        #[arg(long)]
        version: Option<String>,
        #[arg(long, default_value_t = 40)]
        n: u32,
        #[arg(long, default_value_t = 1)]
        page: u32,
        #[arg(long)]
        cache: Option<PathBuf>,
    },
    /// Fetch blueprints by key into the cache.
    Get {
        /// Keys, or the page links (https://www.factorio.school/view/<key>). Most keys start with '-', which reads
        /// as a flag: put keys after `--` (fo bp fetch get -- -Abc), or pass the links.
        #[arg(required = true)]
        keys: Vec<String>,
        #[arg(long)]
        cache: Option<PathBuf>,
    },
}

#[derive(Args)]
pub struct ExportArgs {
    /// Where to write the data (a .json file).
    out: PathBuf,
    /// Comma-separated mod names to enable from the game's mods folder (their required dependencies come too).
    #[arg(long, default_value = "")]
    mods: String,
    /// Base game only (no Space Age, quality, recycler, elevated rails).
    #[arg(long)]
    no_space_age: bool,
    /// Seconds to wait for the game to start, and again for the export.
    #[arg(long, default_value_t = 300)]
    timeout: u64,
    /// Keep the work folder (mods, save, the game's log).
    #[arg(long)]
    keep: bool,
}

pub fn run(t: BpTool) -> Result<()> {
    match t {
        BpTool::Bp(BpCommand::Analyze(a)) => run_analyze(&a),
        BpTool::Bp(BpCommand::Testcopy(a)) => run_testcopy(&a),
        BpTool::Bp(BpCommand::Benchmark(a)) => run_benchmark(&a),
        BpTool::Bp(BpCommand::Fetch(f)) => run_fetch(f),
        BpTool::ExportData(a) => run_export(&a),
    }
}

fn run_analyze(a: &AnalyzeArgs) -> Result<()> {
    let obj = decode(&read_input(&a.blueprint)?)?;
    if a.list {
        for l in fo_blueprints::input::list_lines(&obj) {
            println!("{l}");
        }
        return Ok(());
    }
    let data = BpData::load(a.data.data.as_deref())?;
    let b = pick(&obj, a.pick.as_deref())?;
    let o = AnalyzeOptions {
        product: a.product.clone(),
        furnace_recipe: a.furnace_recipe.clone(),
        research_prod: a.research_prod,
    };
    let m = analyze(b.blueprint, &data, &o);
    if a.json {
        println!("{}", serde_json::to_string_pretty(&m)?);
    } else {
        println!("{}", fo_blueprints::analyze::text(&m));
    }
    if a.map {
        println!("{}", fo_blueprints::analyze::ascii_map(b.blueprint, &data));
    }
    Ok(())
}

fn run_testcopy(a: &TestcopyArgs) -> Result<()> {
    let obj = decode(&read_input(&a.blueprint)?)?;
    let data = BpData::load(a.data.data.as_deref())?;
    let b = pick(&obj, a.pick.as_deref())?;
    let o = TestCopyOptions {
        product: a.product.clone(),
        furnace_recipe: a.furnace_recipe.clone(),
        keep_decor: a.keep_decor,
    };
    let (copy, report) = testcopy::build(b.blueprint, &data, &o);
    let s = testcopy::encode(&copy);
    match &a.out {
        Some(out) => {
            std::fs::write(out, &s).with_context(|| format!("writing {}", out.display()))?;
            let stem = out.file_stem().map_or_else(|| "test".into(), |s| s.to_string_lossy().into_owned());
            let feeds = out.with_file_name(format!("{stem}_feeds.json"));
            std::fs::write(&feeds, serde_json::to_string_pretty(&report)? + "\n")
                .with_context(|| format!("writing {}", feeds.display()))?;
        }
        None => println!("{s}"),
    }
    for l in testcopy::report_lines(&report) {
        eprintln!("{l}");
    }
    Ok(())
}

fn cache_dir(c: &Option<PathBuf>) -> PathBuf {
    c.clone().unwrap_or_else(fetch::default_cache)
}

fn run_benchmark(a: &BenchmarkArgs) -> Result<()> {
    let data = BpData::load(a.data.data.as_deref())?;
    let text = std::fs::read_to_string(&a.designs).with_context(|| format!("reading {}", a.designs.display()))?;
    let designs: Vec<Design> = serde_json::from_str(&text).with_context(|| format!("{}", a.designs.display()))?;
    let mut verify = vec![];
    for v in &a.verify {
        let Some((label, dir)) = v.split_once('=') else { bail!("--verify {v:?}: LABEL=DIR") };
        verify.push((label.to_string(), PathBuf::from(dir)));
    }
    let fetcher = Fetcher::http(cache_dir(&a.cache));
    let record = |key: &str| fetcher.get(key).map(|(_, r)| r);
    // A job path in designs.json is relative to the repository: tried from here, then from the folders above the
    // designs file.
    let mut bases = vec![PathBuf::from(".")];
    let abs = std::fs::canonicalize(&a.designs).unwrap_or_else(|_| a.designs.clone());
    bases.extend(abs.ancestors().skip(1).map(Path::to_path_buf));
    let src = Sources { solves: a.solves.clone(), verify, bases, record: &record };
    let rows = benchmark::measure_all(&designs, &data, &src)?;
    let labels: Vec<String> = src.verify.iter().map(|(l, _)| l.clone()).collect();
    println!("{}", benchmark::tables(&rows, &labels));
    if let Some(j) = &a.json {
        std::fs::write(j, serde_json::to_string_pretty(&rows)? + "\n")
            .with_context(|| format!("writing {}", j.display()))?;
    }
    Ok(())
}

fn run_fetch(f: FetchCommand) -> Result<()> {
    match f {
        FetchCommand::Search { text, version, n, page, cache } => {
            let s = Search { version, n, page, ..Search::new(&text) };
            let v = Fetcher::http(cache_dir(&cache)).search(&s)?;
            for l in fetch::search_lines(&v) {
                println!("{l}");
            }
        }
        FetchCommand::Get { keys, cache } => {
            let fetcher = Fetcher::http(cache_dir(&cache));
            for k in keys.iter().map(|k| fetch::key_of(k)) {
                let (path, r) = fetcher.get(k)?;
                for l in fetch::get_lines(k, &path, &r) {
                    println!("{l}");
                }
            }
        }
    }
    Ok(())
}

fn run_export(a: &ExportArgs) -> Result<()> {
    use fo_check::export;
    let env = fo_check::inputs::GameEnv::from_env();
    let o = export::ExportOptions {
        mods: a.mods.clone(),
        no_space_age: a.no_space_age,
        timeout_s: a.timeout,
        keep: a.keep,
    };
    let data = export::export_data(&o, &env, &|l: &str| eprintln!("{l}"))?;
    export::write_data(&a.out, &data)?;
    println!("{}", export::summary(&a.out, &data));
    Ok(())
}
