//! The emit phase: the run's outputs in emit/, from the best result (the stitched factory, or a single box's search):
//! the blueprint strings, the test copy, ports.json, blocks.json, the factory's notes and its layout view. The levels
//! (L0..L5) and the test copy for the in-game check are made here too once that part is in (docs/RUST_PORT.md).

use super::{Ctx, Outcome};
use crate::rundir::Phase;
use anyhow::{bail, Result};
use serde_json::Value;

const FILES: [&str; 8] = [
    "best_output_string.txt",
    "best_blueprint.json",
    "test_output_string.txt",
    "test_feeds.txt",
    "ports.json",
    "blocks.json",
    "factory_notes.txt",
    "layout.json",
];

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let src_phase = if ctx.run.blocks_run()? { Phase::Stitch } else { Phase::Search };
    let src = ctx.run.dir(src_phase).join("result");
    if !src.join("best_output_string.txt").is_file() {
        bail!("no result to emit: the {src_phase} phase has no valid layout yet");
    }
    let out = ctx.run.dir(Phase::Emit);
    std::fs::create_dir_all(&out)?;
    let mut copied = 0;
    for f in FILES {
        let from = src.join(f);
        let to = out.join(f);
        if from.is_file() {
            std::fs::copy(&from, &to)?;
            copied += 1;
        } else if to.exists() {
            std::fs::remove_file(&to)?;
        }
    }
    let view: Value = serde_json::from_str(&std::fs::read_to_string(out.join("layout.json"))?)?;
    let feeds = std::fs::read_to_string(out.join("test_feeds.txt")).unwrap_or_default();
    ctx.say(&format!("emitted {copied} files from {src_phase}/result to emit/"));
    if !feeds.trim().is_empty() && feeds.trim() != "every port fed" {
        ctx.say(&format!("test copy: {}", feeds.trim().replace('\n', "; ")));
    }
    Ok(Outcome::done(format!(
        "{} x {} from {src_phase}{}",
        view["w"],
        view["h"],
        if view["errors"].as_array().is_some_and(|e| !e.is_empty()) { " (not valid)" } else { "" }
    )))
}
