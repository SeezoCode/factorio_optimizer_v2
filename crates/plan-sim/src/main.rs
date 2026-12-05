//! The `plan-sim` command: one subcommand per tool of tools/plan-sim, each taking the script's arguments.

use plan_sim::{balance, lp_file, margin, sim, sim2, structure, waits};
use std::io::Write;

type Tool = fn(&[String], &mut dyn Write) -> anyhow::Result<()>;

const TOOLS: &[(&str, Tool, &str)] = &[
    ("sim", sim::run, sim::USAGE),
    ("sim2", sim2::run, sim2::USAGE),
    ("margin", margin::run, margin::USAGE),
    ("lp-solve", lp_file::run, lp_file::USAGE),
    ("structure", structure::run, structure::USAGE),
    ("balance", balance::run, balance::USAGE),
    ("waits", waits::run, waits::USAGE),
];

fn usage() -> String {
    let lines: Vec<String> = TOOLS.iter().map(|t| format!("  {}", t.2)).collect();
    format!("usage:\n{}", lines.join("\n"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(tool) = args.first().and_then(|a| TOOLS.iter().find(|t| t.0 == a)) else {
        eprintln!("{}", usage());
        std::process::exit(2);
    };
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let res = (tool.1)(&args[1..], &mut out);
    let flushed = out.flush();
    if let Err(e) = res {
        eprintln!("plan-sim {}: {e:#}", tool.0);
        std::process::exit(1);
    }
    if let Err(e) = flushed {
        eprintln!("plan-sim {}: {e}", tool.0);
        std::process::exit(1);
    }
}
