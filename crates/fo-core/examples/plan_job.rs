//! Plans a job file and prints what came out (machines, their area cost, the time taken): a quick look at the
//! planner outside the tests. FO_MIP_DUMP=<file.mps> writes its fixed-charge integer program out.
//! Usage: cargo run --release -p fo-core --example plan_job -- <job.json>

use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::plan::{build_plan, prepare};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("a job file");
    let config0 = RunConfiguration::parse(&std::fs::read_to_string(&path)?)?;
    let base = load_root_data(config0.data.as_deref().unwrap_or("recipes.json"))?;
    let (data, config) = prepare(&base, &config0);
    let tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref())?;
    let t0 = Instant::now();
    let plan = fo_core::plan::sushi::for_job(build_plan(&data, &config, &tuning)?, &config);
    println!("{}: {} machines, {:.1}s", path, plan.machines.len(), t0.elapsed().as_secs_f64());
    for w in plan.warnings.iter().filter(|w| w.starts_with("planner")) {
        println!("  {w}");
    }
    Ok(())
}
