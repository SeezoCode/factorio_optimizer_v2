//! `flow-sim upgrade`: what an old export lacks, filled in as every run reads it ([crate::upgrade]; ports of
//! fix_probs.py, add_fuel_cats.py and add_util.py, which rewrote the files in place).
//!
//! ```text
//! flow-sim upgrade <model.json[.gz]>... [-v] [-o OUT] [--data FILE]
//! ```
//!
//! Says per model what reading it fills in (with -v each product's chance, `recipe->product:old->new`, and each item
//! given its fuel categories); with -o (one model) writes the upgraded model there (gzipped when OUT ends in .gz), as
//! json.dump wrote it, keys in sorted order. The runs need no upgraded file: they upgrade as they read.

use crate::upgrade::Data;
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "flow-sim upgrade <model.json[.gz]>... [-v] [-o OUT] [--data FILE]";

#[derive(Clone, Debug)]
pub struct UpgradeArgs {
    pub models: Vec<PathBuf>,
    pub verbose: bool,
    pub out: Option<PathBuf>,
    pub data: Data,
}

pub fn parse(args: &[String]) -> Result<UpgradeArgs> {
    let mut a = super::Args::new(args, USAGE);
    let out = a.value("-o")?.map(PathBuf::from);
    let verbose = a.flag("-v");
    let data = match a.value("--data")? {
        Some(f) => Data::File(f.into()),
        None => Data::Auto,
    };
    let models: Vec<PathBuf> = a.positionals(1, usize::MAX)?.into_iter().map(PathBuf::from).collect();
    if out.is_some() && models.len() > 1 {
        bail!("-o takes one model\nusage: {USAGE}");
    }
    Ok(UpgradeArgs { models, verbose, out, data })
}

/// The upgraded model [v] written to [path] (gzipped for .gz), as Python's json.dump writes it.
pub fn write_model(v: &serde_json::Value, path: &Path) -> Result<()> {
    let s = fo_check::py::dumps(v);
    let gz = path.extension().is_some_and(|e| e == "gz");
    let f = std::fs::File::create(path).with_context(|| path.display().to_string())?;
    if gz {
        let mut e = flate2::write::GzEncoder::new(f, flate2::Compression::best());
        e.write_all(s.as_bytes())?;
        e.finish()?;
    } else {
        let mut f = std::io::BufWriter::new(f);
        f.write_all(s.as_bytes())?;
        f.flush()?;
    }
    Ok(())
}

pub fn upgrade(a: &UpgradeArgs, say: &mut dyn FnMut(&str)) -> Result<()> {
    for p in &a.models {
        let (m, done) = crate::upgrade::read_model(p, &a.data)?;
        say(&format!("{}: {}", p.display(), done.note().unwrap_or_else(|| "nothing to upgrade".into())));
        if a.verbose {
            for c in &done.chances {
                say(&format!("    {c}"));
            }
            for n in &done.fuel_categories {
                say(&format!("    fuel categories: {n}"));
            }
        }
        if let Some(o) = &a.out {
            write_model(&m, o)?;
            say(&format!("written {}", o.display()));
        }
    }
    Ok(())
}
