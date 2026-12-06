//! Port of tools/factorio-verify/pipes.py: a pipe audit of an in-game check. Every machine fluid box (as the game
//! connects it: the report's "fluids" -> "conns") whose pipe holds another fluid, and input boxes the recipe uses that
//! no pipe reaches.
//!
//! A mismatch means the optimizer's idea of where a machine's connections are differs from the game's (Py science 1:
//! a soil extractor's second water connection under a sulfuric acid pipe). The pipes' fluids come from a report
//! written with --dump (dump_pipes); without it only the unreached inputs are found.

use super::{at, list, num, place, py_str, repr_opt, s, text, CheckOut};
use crate::py::repr_value;
use serde_json::Value;
use std::collections::HashMap;

pub fn pipes(out: &CheckOut) -> String {
    let mut pipe_at: HashMap<(u64, u64), &Value> = HashMap::new();
    for q in list(out.report.get("dump_pipes")) {
        pipe_at.insert(place(q), q);
    }
    let (mut wrong, mut unreached, mut n) = (vec![], vec![], 0);
    for m in out.machines() {
        let rec = py_str(m.get("recipe"));
        for b in list(m.get("fluids")) {
            let conns: Vec<&Value> = list(b.get("conns")).iter().filter(|c| c.get("x").is_some()).collect();
            let name = s(b.get("name"));
            if name.is_empty() || conns.is_empty() {
                continue;
            }
            n += 1;
            let linked: Vec<&&Value> =
                conns.iter().filter(|c| c.get("linked").is_some_and(crate::py::truthy)).collect();
            let io = s(b.get("io"));
            for c in &linked {
                if let Some(q) = pipe_at.get(&place(c)) {
                    let f = s(q.get("f"));
                    if !f.is_empty() && f != name {
                        wrong.push(format!("{rec} @{} {io} {name} joins a pipe of {f} at {}", at(m), at(c)));
                    }
                }
            }
            if linked.is_empty() && num(b.get("amount")) == 0.0 && io == "input" {
                let places: Vec<String> =
                    conns.iter().map(|c| format!("({}, {})", repr_value(&c["x"]), repr_opt(c.get("y")))).collect();
                unreached.push(format!("{rec} @{} input {name}: no pipe on any of [{}]", at(m), places.join(", ")));
            }
        }
    }
    let mut lines = vec![format!("{n} fluid boxes checked")];
    lines.push(format!("{} joined to a pipe of another fluid{}", wrong.len(), if wrong.is_empty() { "" } else { ":" }));
    lines.extend(wrong.iter().map(|w| format!("  {w}")));
    lines.push(format!("{} empty inputs with no pipe{}", unreached.len(), if unreached.is_empty() { "" } else { ":" }));
    lines.extend(unreached.iter().take(30).map(|u| format!("  {u}")));
    text(&lines)
}
