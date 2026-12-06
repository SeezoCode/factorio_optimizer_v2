//! params.real_voids (control.lua real_void): a fluid output port of the test copy ends as it would in a game: a pipe
//! in the infinity pipe's place, behind it (straight out, or past up to six more pipes where the first tiles are
//! taken) Py's overflow valve, which lets through what lies above 80% full, and behind that the building that
//! destroys the fluid, a gas vent (1x1) for a fluid a venting recipe takes or a sinkhole (3x3) for one a runoff
//! recipe takes. Neither needs power, and both pick their recipe by what arrives: the simulator voids what reaches a
//! recipe-less sinkhole or vent (flow-sim load.rs).

use super::check::Builder;
use super::fluids;
use super::geom::snap;
use super::surface::InfinityPipe;
use anyhow::Result;

const NORTH: u8 = 0;
const EAST: u8 = 4;
const SOUTH: u8 = 8;
const WEST: u8 = 12;

/// The entity types a pipe joins when it stands beside one (real_void's FLUID_TYPES).
const FLUID_TYPES: [&str; 10] = [
    "pipe",
    "pipe-to-ground",
    "infinity-pipe",
    "storage-tank",
    "pump",
    "valve",
    "furnace",
    "assembling-machine",
    "boiler",
    "generator",
];

impl Builder<'_> {
    /// The building that destroys [fluid] (real_void's void_of): the check walks Py's venting recipes, then its
    /// runoff recipes, and a later one taking the fluid alone replaces an earlier, so a fluid with both ends in a
    /// sinkhole. None without Py's overflow valve.
    pub(super) fn void_for(&self, fluid: &str) -> Option<&'static str> {
        let has = |n: &str| self.protos.entities.contains_key(n);
        if !has("py-overflow-valve") {
            return None;
        }
        let mut found = None;
        for (cat, ent) in [("py-venting", "py-gas-vent"), ("py-runoff", "py-sinkhole")] {
            if !has(ent) {
                continue;
            }
            let takes = self.data.recipes.values().any(|r| {
                r.category == cat
                    && r.ingredients.len() == 1
                    && r.ingredients[0].type_ == "fluid"
                    && r.ingredients[0].name == fluid
            });
            if takes {
                found = Some(ent);
            }
        }
        found
    }

    /// The pipe a port is made of (the pipe beside it gives the kind: Py's pipes do not join the plain "pipe"; a
    /// pipe-to-ground beside it gives its plain pipe).
    pub(super) fn pipe_kind_near(&self, pos: (f64, f64)) -> String {
        let mut kind = "pipe".to_string();
        for x in self.s.within(pos, 1.2) {
            let e = &self.s.ents[x];
            if e.kind == "pipe" {
                kind = e.name.clone();
            } else if e.kind == "pipe-to-ground" && kind == "pipe" {
                let plain = e.name.replace("-to-ground", "");
                if self.protos.entities.contains_key(&plain) {
                    kind = plain;
                }
            }
        }
        kind
    }

    /// LuaSurface::can_place_entity for [name] at [pos] facing [dir]: nothing it collides with in the way.
    fn fits(&self, name: &str, pos: (f64, f64), dir: u8) -> bool {
        match self.protos.entities.get(name) {
            Some(p) => self.s.can_place(self.protos, p, snap(p, dir, pos), dir),
            None => false,
        }
    }

    /// The port at entity [i] (an infinity pipe with filter [f]) ended in a real void. Ok(true) where the check is
    /// done with the port: the void built, or (where the sinkhole could not be joined to the valve whichever way it
    /// faced) the infinity pipe put back as it was. Ok(false) where there is no void for its fluid or no room for
    /// one: the port then goes on as the other rules make it.
    pub(super) fn real_void(&mut self, i: usize, f: &InfinityPipe) -> Result<bool> {
        let Some(void) = self.void_for(&f.name) else { return Ok(false) };
        let pos = self.s.ents[i].pos;
        let kind = self.pipe_kind_near(pos);
        let size = self.protos.entity(void)?.tile_width as i64;
        let half = (size - 1) / 2;
        for k in 0..=6i64 {
            for (dx, dy, dir) in [(1.0, 0.0, WEST), (-1.0, 0.0, EAST), (0.0, 1.0, NORTH), (0.0, -1.0, SOUTH)] {
                let at = |n: f64| (pos.0 + dx * n, pos.1 + dy * n);
                let chain: Vec<(f64, f64)> = (1..=k).map(|n| at(n as f64)).collect();
                let vp = at((k + 1) as f64);
                let sp = at((k + 2 + half) as f64);
                let mut fits = self.fits("py-overflow-valve", vp, dir)
                    && self.fits(void, sp, NORTH)
                    && !self.on_drop_tile(vp.0, vp.1);
                for ox in -half..=half {
                    for oy in -half..=half {
                        if fits && self.on_drop_tile(sp.0 + ox as f64, sp.1 + oy as f64) {
                            fits = false;
                        }
                    }
                }
                for cp in &chain {
                    if fits && self.on_drop_tile(cp.0, cp.1) {
                        fits = false;
                    }
                }
                // (A pipe joins whatever holds fluid beside it: the added ones stand clear of everything but their
                // own line.)
                for cp in &chain {
                    if fits && !self.fits(&kind, *cp, NORTH) {
                        fits = false;
                    }
                    if fits {
                        for side in [(dy, dx), (-dy, -dx)] {
                            let q = (cp.0 + side.0, cp.1 + side.1);
                            if self.s.at(q).into_iter().any(|x| FLUID_TYPES.contains(&self.s.ents[x].kind.as_str())) {
                                fits = false;
                            }
                        }
                    }
                }
                if !fits {
                    continue;
                }
                self.s.destroy(i);
                let mut made = vec![self.create(&kind, pos, NORTH)?];
                for cp in &chain {
                    made.push(self.create(&kind, *cp, NORTH)?);
                }
                let valve = self.create("py-overflow-valve", vp, dir)?;
                made.push(valve);
                // (The sinkhole faces each way in turn until its fluid box joins the valve; each try is a new
                // entity, with a unit number of its own.)
                let mut sink = None;
                for sd in [NORTH, EAST, SOUTH, WEST] {
                    let s = self.create(void, sp, sd)?;
                    let links = fluids::links(&self.s, self.protos);
                    if links.get(&(s, 0)).is_some_and(|l| l.iter().any(|x| x.entity == valve)) {
                        sink = Some(s);
                        break;
                    }
                    self.s.destroy(s);
                }
                if sink.is_none() {
                    // (Could not be joined: back to a port of the test copy.)
                    for x in made {
                        self.s.destroy(x);
                    }
                    let back = self.create("infinity-pipe", pos, NORTH)?;
                    self.s.ents[back].infinity_pipe = Some(f.clone());
                    self.warnings.push(format!(
                        "params.real_voids: the {} port at {:?} could not be joined to its void and stays an infinity pipe",
                        f.name,
                        self.bp_pos(pos)
                    ));
                }
                return Ok(true);
            }
        }
        Ok(false)
    }
}
