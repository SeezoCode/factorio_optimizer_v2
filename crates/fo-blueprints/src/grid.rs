//! Port of tools/blueprints/analyze.py Ent, modules_of, kind_of and belt_components: a blueprint's entities on the tile
//! grid, the modules in them, and which belts form one line.
//!
//! Directions are N E S W (0..3) whatever the blueprint's version: 2.0 blueprints count 16 directions (east is 4),
//! 1.1 blueprints 8 (east is 2).

use crate::gamedata::{BpData, Kind};
use serde_json::Value;
use std::collections::HashMap;

/// Unit steps N E S W (y grows southwards).
pub const DIRS: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

pub fn opposite(d: usize) -> usize {
    (d + 2) % 4
}

/// The direction to the left of [d] (facing along it).
pub fn left(d: usize) -> usize {
    (d + 3) % 4
}

/// (x, y) of a vector given facing north, turned to face [d] (clockwise).
pub fn turn((x, y): (i32, i32), d: usize) -> (i32, i32) {
    match d % 4 {
        0 => (x, y),
        1 => (-y, x),
        2 => (-x, -y),
        _ => (y, -x),
    }
}

/// The divisor that turns a blueprint's direction numbers into N E S W: 4 for 2.0 and later (16 directions), 2
/// before (8).
pub fn dir_div(bp: &Value) -> i64 {
    let major = bp.get("version").and_then(|v| v.as_i64()).unwrap_or(0) >> 48;
    if major >= 2 {
        4
    } else {
        2
    }
}

/// A blueprint entity on the tile grid.
#[derive(Clone, Debug)]
pub struct Ent {
    /// Its place in the blueprint's entity list.
    pub i: usize,
    pub name: String,
    pub kind: Kind,
    /// Top-left tile and size, turned as it faces.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// N E S W (0..3).
    pub dir: usize,
    /// An underground belt's or loader's "type": "input" or "output".
    pub io: Option<String>,
    /// The recipe set (for a furnace: the one it was told to make, see [Grid::new]).
    pub recipe: Option<String>,
    /// The entity's own quality.
    pub quality: String,
    /// Modules in its own slots, with their quality.
    pub modules: Vec<(String, String)>,
}

impl Ent {
    pub fn tiles(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        (0..self.w).flat_map(move |a| (0..self.h).map(move |b| (self.x + a, self.y + b)))
    }

    pub fn is_ug_in(&self) -> bool {
        self.kind == Kind::Underground && self.io.as_deref() == Some("input")
    }

    pub fn is_ug_out(&self) -> bool {
        self.kind == Kind::Underground && self.io.as_deref() == Some("output")
    }

    /// Does this belt-line entity take items pushed into it travelling in direction [d]? A belt or underground
    /// entrance from anywhere but its front, an underground exit from its sides only (its back is underground, its
    /// front faces away), a splitter or lane splitter only from behind, a loader that takes from belts only from
    /// behind. (The validator's rule, fo-core validate::belt_accepts; analyze.py let a belt side-load a splitter.)
    pub fn accepts(&self, d: usize) -> bool {
        match self.kind {
            Kind::Belt | Kind::LinkedBelt => d != opposite(self.dir),
            Kind::Underground if self.is_ug_in() => d != opposite(self.dir),
            Kind::Underground => d % 2 != self.dir % 2,
            Kind::Splitter | Kind::LaneSplitter => d == self.dir,
            Kind::Loader => self.io.as_deref() == Some("input") && d == self.dir,
            _ => false,
        }
    }
}

fn str_of(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The modules in an entity's own slots, with their quality, in the 2.0 format (`items: [{id: {name, quality},
/// items: {in_inventory: [{inventory, stack, count}]}}]`, a slot each, `count` when more) and the 1.1 one (`items:
/// {"speed-module-3": 2}`). Other items (a machine's seeds, fuel) are left out.
pub fn modules_of(raw: &Value, data: &BpData) -> Vec<(String, String)> {
    let mut out = vec![];
    match raw.get("items") {
        Some(Value::Object(m)) => {
            for (n, c) in m {
                let c = c.as_f64().unwrap_or(0.0).max(0.0) as usize;
                out.extend(std::iter::repeat_n((n.clone(), "normal".to_string()), c));
            }
        }
        Some(Value::Array(list)) => {
            for it in list {
                let id = it.get("id");
                let Some(name) = str_of(id.and_then(|i| i.get("name"))) else { continue };
                let quality = str_of(id.and_then(|i| i.get("quality"))).unwrap_or_else(|| "normal".into());
                let slots = it.get("items").and_then(|i| i.get("in_inventory")).and_then(|s| s.as_array());
                let n: f64 = slots
                    .map_or(0.0, |s| s.iter().map(|x| x.get("count").and_then(|c| c.as_f64()).unwrap_or(1.0)).sum());
                let n = if n > 0.0 { n as usize } else { 1 };
                out.extend(std::iter::repeat_n((name, quality), n));
            }
        }
        _ => {}
    }
    out.retain(|(n, _)| data.is_module(n));
    out
}

/// A blueprint's entities and which one covers each tile.
pub struct Grid {
    pub ents: Vec<Ent>,
    pub at: HashMap<(i32, i32), usize>,
}

impl Grid {
    /// The entities of blueprint [bp] (the object under "blueprint"). A furnace takes no recipe in a blueprint: its
    /// recipe is the one the optimizer's blueprints record in its tags (`tags.recipe`), else [furnace_recipe].
    pub fn new(bp: &Value, data: &BpData, furnace_recipe: Option<&str>) -> Grid {
        let div = dir_div(bp);
        let list = bp.get("entities").and_then(|e| e.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
        let mut ents = Vec::with_capacity(list.len());
        let mut at = HashMap::new();
        for (i, raw) in list.iter().enumerate() {
            let name = str_of(raw.get("name")).unwrap_or_default();
            let kind = data.kind(&name);
            let dir =
                (raw.get("direction").and_then(|d| d.as_i64()).unwrap_or(0).div_euclid(div)).rem_euclid(4) as usize;
            let (mut w, mut h) = data.size(&name);
            if dir % 2 == 1 {
                std::mem::swap(&mut w, &mut h);
            }
            let pos = raw.get("position");
            let cx = pos.and_then(|p| p.get("x")).and_then(|x| x.as_f64()).unwrap_or(0.0);
            let cy = pos.and_then(|p| p.get("y")).and_then(|y| y.as_f64()).unwrap_or(0.0);
            let x = (cx - w as f64 / 2.0 + 1e-6).floor() as i32;
            let y = (cy - h as f64 / 2.0 + 1e-6).floor() as i32;
            let mut recipe = str_of(raw.get("recipe"));
            if recipe.is_none() && kind == Kind::Furnace {
                recipe = str_of(raw.get("tags").and_then(|t| t.get("recipe"))).or(furnace_recipe.map(str::to_string));
            }
            let e = Ent {
                i,
                kind,
                x,
                y,
                w,
                h,
                dir,
                io: str_of(raw.get("type")),
                recipe,
                quality: str_of(raw.get("quality")).unwrap_or_else(|| "normal".into()),
                modules: modules_of(raw, data),
                name,
            };
            for t in e.tiles() {
                at.insert(t, i);
            }
            ents.push(e);
        }
        Grid { ents, at }
    }

    /// The entity covering tile [t].
    pub fn at(&self, t: (i32, i32)) -> Option<&Ent> {
        self.at.get(&t).map(|&i| &self.ents[i])
    }

    /// The exit an underground entrance [e] feeds: the first exit of its name facing its way within its reach.
    pub fn exit_of(&self, e: &Ent, data: &BpData) -> Option<usize> {
        let (dx, dy) = DIRS[e.dir];
        (1..=data.underground_reach(&e.name)).find_map(|k| {
            let o = self.at((e.x + dx * k, e.y + dy * k))?;
            (o.name == e.name && o.is_ug_out() && o.dir == e.dir).then_some(o.i)
        })
    }

    /// Belt lines: belt-line entity -> the line it is part of (an entity of it). Belts join where one feeds the next,
    /// side-loading included, and an underground entrance joins the exit it feeds.
    pub fn belt_lines(&self, data: &BpData) -> HashMap<usize, usize> {
        let belts: Vec<&Ent> = self.ents.iter().filter(|e| e.kind.is_belt()).collect();
        let mut parent: HashMap<usize, usize> = belts.iter().map(|e| (e.i, e.i)).collect();
        fn find(parent: &mut HashMap<usize, usize>, mut a: usize) -> usize {
            while parent[&a] != a {
                let up = parent[&parent[&a]];
                parent.insert(a, up);
                a = up;
            }
            a
        }
        let union = |parent: &mut HashMap<usize, usize>, a: usize, b: usize| {
            let (ra, rb) = (find(parent, a), find(parent, b));
            parent.insert(ra, rb);
        };
        for e in &belts {
            if e.is_ug_in() {
                if let Some(o) = self.exit_of(e, data) {
                    union(&mut parent, e.i, o);
                }
                continue;
            }
            let (dx, dy) = DIRS[e.dir];
            for (tx, ty) in e.tiles() {
                let Some(o) = self.at((tx + dx, ty + dy)) else { continue };
                if o.i == e.i || !o.kind.is_belt() || !o.accepts(e.dir) {
                    continue;
                }
                union(&mut parent, e.i, o.i);
            }
        }
        let keys: Vec<usize> = parent.keys().copied().collect();
        keys.into_iter().map(|i| (i, find(&mut parent, i))).collect()
    }
}
