//! Port of tools/blueprints/analyze.py decode, read_input, walk and book_label, and of its --list and --pick (which
//! testcopy.py and benchmark.py share): a blueprint as the user gives it, and the blueprints in a book.
//!
//! A blueprint comes as a blueprint string ("0eNq..."), a file holding one (a run's best_output_string.txt), the
//! blueprint's JSON, or a factorio.school record (JSON with a "blueprintString" field, as fetch.rs caches them). A
//! book's blueprints are named by their index path ("3", "2/5": the `index` each child has in its book, else its
//! place) or by a piece of their label.

use anyhow::{anyhow, bail, Context, Result};
use fo_core::emit::encode::decode_to_json;
use indexmap::IndexMap;
use serde_json::Value;
use std::io::Read;

/// The text of a blueprint argument: stdin for "-", a file's contents when it names one, else the argument itself if
/// it looks like a blueprint (a blueprint string starts with its version "0", JSON with "{"). (analyze.py took any
/// other text as a blueprint string too, so a mistyped file name failed as "Incorrect padding".)
pub fn read_input(arg: &str) -> Result<String> {
    if arg == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).context("reading stdin")?;
        return Ok(s);
    }
    let p = std::path::Path::new(arg);
    if p.is_file() {
        return std::fs::read_to_string(p).with_context(|| format!("reading {arg}"));
    }
    let t = arg.trim_start();
    if t.starts_with('0') || t.starts_with('{') {
        return Ok(arg.to_string());
    }
    bail!("{arg}: no such file, and not a blueprint string or JSON")
}

/// A blueprint string, a blueprint's JSON or a factorio.school record -> the decoded JSON object.
pub fn decode(text: &str) -> Result<Value> {
    let text = text.trim();
    if text.starts_with('{') {
        let obj: Value = serde_json::from_str(text).context("not valid JSON")?;
        if let Some(s) = obj.get("blueprintString") {
            let s = s.as_str().ok_or_else(|| anyhow!("blueprintString is not a string"))?;
            return decode(s);
        }
        return Ok(obj);
    }
    let json = decode_to_json(text)?;
    serde_json::from_str(&json).context("the blueprint string holds no valid JSON")
}

/// One blueprint of a blueprint or a book: its index path and the blueprint (the object under "blueprint").
#[derive(Clone, Debug)]
pub struct Book<'a> {
    pub path: Vec<i64>,
    pub blueprint: &'a Value,
}

/// Every blueprint in a blueprint, a book or nested books, in the book's order. (Upgrade and deconstruction planners
/// are left out.)
pub fn walk(obj: &Value) -> Vec<Book<'_>> {
    let mut out = vec![];
    walk_into(obj, &mut vec![], &mut out);
    out
}

fn walk_into<'a>(obj: &'a Value, path: &mut Vec<i64>, out: &mut Vec<Book<'a>>) {
    if let Some(bp) = obj.get("blueprint") {
        out.push(Book { path: path.clone(), blueprint: bp });
    } else if let Some(book) = obj.get("blueprint_book") {
        let children = book.get("blueprints").and_then(|b| b.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
        for (i, child) in children.iter().enumerate() {
            let idx = child.get("index").and_then(|x| x.as_i64()).unwrap_or(i as i64);
            path.push(idx);
            walk_into(child, path, out);
            path.pop();
        }
    }
}

/// The label of a blueprint, book or planner ("" without one).
pub fn book_label(obj: &Value) -> String {
    for k in ["blueprint", "blueprint_book", "upgrade_planner", "deconstruction_planner"] {
        if let Some(o) = obj.get(k) {
            return o.get("label").and_then(|l| l.as_str()).unwrap_or("").to_string();
        }
    }
    String::new()
}

/// An index path as --list prints it and --pick takes it: "2/5", "-" for a lone blueprint.
pub fn path_str(path: &[i64]) -> String {
    if path.is_empty() {
        "-".into()
    } else {
        path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("/")
    }
}

fn label_of(bp: &Value) -> &str {
    bp.get("label").and_then(|l| l.as_str()).unwrap_or("")
}

/// The blueprint [want] names in [obj]: an index path ("2/5") or a case-insensitive piece of a label (the first
/// match). Without [want], the only blueprint there is; a book of several needs one.
pub fn pick<'a>(obj: &'a Value, want: Option<&str>) -> Result<Book<'a>> {
    let all = walk(obj);
    let Some(want) = want else {
        return match all.len() {
            0 => Err(anyhow!("no blueprint in it")),
            1 => Ok(all.into_iter().next().expect("one")),
            n => Err(anyhow!("a book of {n} blueprints: use --list, then --pick")),
        };
    };
    let parts: Vec<&str> = want.split('/').collect();
    let numeric = parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let found = if numeric {
        let path: Vec<i64> = parts.iter().map(|p| p.parse::<i64>()).collect::<std::result::Result<_, _>>()?;
        all.into_iter().find(|b| b.path == path)
    } else {
        let w = want.to_lowercase();
        all.into_iter().find(|b| label_of(b.blueprint).to_lowercase().contains(&w))
    };
    found.ok_or_else(|| anyhow!("nothing in the book matches {want:?}"))
}

/// The game version of a blueprint as "major.minor.patch" ("?" without one).
pub fn version_str(bp: &Value) -> String {
    let v = bp.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    if v == 0 {
        return "?".into();
    }
    format!("{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff)
}

/// --list: the book's label and count, then a line per blueprint: its path, game version, entities, label and the
/// four recipes most machines are set to.
pub fn list_lines(obj: &Value) -> Vec<String> {
    let all = walk(obj);
    let mut out = vec![format!("{}: {} blueprints", book_label(obj), all.len())];
    for b in &all {
        let ents = b.blueprint.get("entities").and_then(|e| e.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
        let mut recipes: IndexMap<&str, usize> = IndexMap::new();
        for e in ents {
            if let Some(r) = e.get("recipe").and_then(|r| r.as_str()).filter(|r| !r.is_empty()) {
                *recipes.entry(r).or_default() += 1;
            }
        }
        // Most common first; ties in the order first seen (Counter.most_common).
        let mut top: Vec<(&str, usize)> = recipes.into_iter().collect();
        top.sort_by_key(|t| std::cmp::Reverse(t.1));
        let top: Vec<String> = top.iter().take(4).map(|(r, c)| format!("{c} {r}")).collect();
        let v = b.blueprint.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
        let label: String = label_of(b.blueprint).chars().take(50).collect();
        out.push(format!(
            "  {:8} {}.{:<2} {:5} ents  {:50}  {}",
            path_str(&b.path),
            v >> 48,
            (v >> 32) & 0xffff,
            ents.len(),
            label,
            top.join(", ")
        ));
    }
    out
}
