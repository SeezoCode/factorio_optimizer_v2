//! Port of finishFactory and factoryManifest (src/main/kotlin/blocks/Factory.kt): a stitched factory made whole (the
//! test harness on its ports, cracking control and loop gates over all of it, robot networks, heat, poles, block
//! borders) and validated against the full plan; where its inputs and outputs are.

use crate::blocks::compact::compact_layout;
use crate::blocks::stitch::Stitched;
use crate::config::RunConfiguration;
use crate::data::game_constants::game;
use crate::data::RootData;
use crate::geom::{border_tiles, Kind, Layout, PlacedEntity, Rect, Tile};
use crate::place::{PlacedMachine, Placement};
use crate::plan::ProductionPlan;
use crate::power::{build_harness, place_heat_pipes, place_poles, place_roboports, pole_candidates, HeatResult};
use crate::route::{
    add_loop_gates, add_overflow_after_user, add_overflow_last, add_provider_level, add_surplus_control,
    add_sushi_gates, with_provider_bars, SurplusControl,
};
use crate::search::{heat_port_tiles, score, validation_spec, TrialResult};
use crate::validate::{validate, ErrorType, HeatSpec, OutputSpec, SourceSpec, ValidationError};
use indexmap::IndexSet;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

/// A stitched factory: the combined layout, what validation found, and where its inputs and outputs are.
#[derive(Clone, Debug)]
pub struct Factory {
    pub layout: Layout,
    pub errors: Vec<ValidationError>,
    pub score: f64,
    pub sources: Vec<SourceSpec>,
    pub outputs: Vec<OutputSpec>,
    pub notes: Vec<String>,
    /// Where each block's box ended up, its layout as placed there (turned) and its turn.
    pub block_rects: Vec<Rect>,
    pub block_layouts: Vec<Arc<TrialResult>>,
    pub block_rot: Vec<i32>,
    /// Aquilo: the heat pipe tiles where heat must be brought in.
    pub heat_ports: Vec<Tile>,
}

impl Factory {
    pub fn success(&self) -> bool {
        self.errors.is_empty()
    }
}

/// What [finish_factory] says along the way (the Kotlin version printed it).
pub type Say<'a> = &'a (dyn Fn(&str) + Sync);

/// Test harness on the factory's ports, compaction, poles over everything, block borders, and validation. Rows and
/// columns that only straight belts and pipes cross go first (blocks.compact); if that breaks anything (it should
/// not), the factory as stitched.
pub fn finish_factory(data: &RootData, config: &RunConfiguration, plan: &ProductionPlan, s: &Stitched, say: Say) -> Factory {
    if config.blocks.as_ref().is_none_or(|b| b.compact) {
        let c = compact_layout(&s.entities, &[], s.w, s.h);
        if c.rows_removed + c.cols_removed > 0 {
            let rect = |r: &Rect| Rect::new(c.x(r.x), c.y(r.y), c.x(r.x2() + 1) - c.x(r.x), c.y(r.y2() + 1) - c.y(r.y));
            let notes = vec![format!(
                "compacted: {} rows and {} columns removed from {} x {}",
                c.rows_removed, c.cols_removed, s.w, s.h
            )];
            let machines: Vec<PlacedMachine> =
                s.machines.iter().map(|m| PlacedMachine { x: c.x(m.x), y: c.y(m.y), ..*m }).collect();
            let sources: Vec<SourceSpec> = s.sources.iter().map(|x| SourceSpec { tile: c.tile(x.tile), ..x.clone() }).collect();
            let outputs: Vec<OutputSpec> = s.outputs.iter().map(|x| OutputSpec { tile: c.tile(x.tile), ..x.clone() }).collect();
            let rects: Vec<Rect> = s.block_rects.iter().map(rect).collect();
            let reserved: Vec<Rect> = s.reserved_rects.iter().map(rect).collect();
            let f = finish(data, config, plan, s, Parts {
                entities: &c.entities,
                machines: &machines,
                sources: &sources,
                outputs: &outputs,
                w: c.w,
                h: c.h,
                rects: &rects,
                reserved: &reserved,
                notes,
            });
            if f.success() {
                return f;
            }
            let first: Vec<String> = f.errors.iter().take(3).map(|e| e.to_string()).collect();
            say(&format!("compaction broke the factory ([{}]); keeping it as stitched", first.join(", ")));
        }
    }
    finish(data, config, plan, s, Parts {
        entities: &s.entities,
        machines: &s.machines,
        sources: &s.sources,
        outputs: &s.outputs,
        w: s.w,
        h: s.h,
        rects: &s.block_rects,
        reserved: &s.reserved_rects,
        notes: vec![],
    })
}

/// A factory as stitched or compacted.
struct Parts<'a> {
    entities: &'a [PlacedEntity],
    machines: &'a [PlacedMachine],
    sources: &'a [SourceSpec],
    outputs: &'a [OutputSpec],
    w: i32,
    h: i32,
    rects: &'a [Rect],
    reserved: &'a [Rect],
    notes: Vec<String>,
}

fn finish(data: &RootData, config: &RunConfiguration, plan: &ProductionPlan, s: &Stitched, p: Parts) -> Factory {
    let Parts { entities: ents, machines: mach, sources: srcs, outputs: outs, w, h, rects, reserved, mut notes } = p;
    let g = game();
    // Crackers work only on what other machines leave of their oil: a tank per block and red wires.
    let ctl0 = add_surplus_control(ents, plan, config, w, h, rects);
    // A catalyst's machine takes from its own return loop first (loop gates): the blocks' wires are not stitched over,
    // so the gates are found and wired again on the whole factory.
    let mixed: HashSet<&String> = plan.mixed.values().chain(plan.sushi.values()).collect();
    let loops = add_loop_gates(&ctl0.entities, &ctl0.circuit_wires, |n: i32| {
        usize::try_from(n).ok().and_then(|i| plan.nets.get(i)).map(|x| x.item.clone()).filter(|i| !mixed.contains(i))
    });
    // So are the makers onto a sushi loop (sushi gates).
    let gates = add_sushi_gates(&loops.entities, &loops.circuit_wires, plan);
    let mut ctl_notes = ctl0.notes.clone();
    ctl_notes.extend(loops.notes.iter().cloned());
    ctl_notes.extend(gates.notes.iter().cloned());
    let ctl = SurplusControl { entities: gates.entities, circuit_wires: gates.circuit_wires, notes: ctl_notes };
    notes.extend(ctl.notes.iter().cloned());
    let harness = if config.test_mode { Some(build_harness(srcs, &ctl.entities, w, h, config, outs)) } else { None };
    let mut all: Vec<PlacedEntity> = ctl.entities.clone();
    if let Some(hn) = &harness {
        all.extend(hn.entities.iter().cloned());
    }
    let mut circuit_wires = ctl.circuit_wires.clone();
    if let Some(hn) = &harness {
        notes.extend(hn.warnings.iter().cloned());
    }
    // Robot links (blocks.bot_links): roboports over their chests, one network (before the poles, which power them).
    if let Some(cfg) = config.blocks.as_ref().filter(|b| b.bot_links.is_some()) {
        let chests: Vec<Tile> = all
            .iter()
            .filter(|e| e.kind == Kind::Chest && (e.name == cfg.bot_provider_chest || e.name == cfg.bot_requester_chest))
            .map(|e| e.tile())
            .collect();
        // (Layouts saved before a provider chest's slot limit was saved with them.)
        if let Some(slots) = cfg.bot_provider_slots {
            all = with_provider_bars(&all, outs, slots);
        }
        // A level of so many stacks, kept half a stack under what one provider chest may hold: a network with one
        // provider of an item never holds more than that chest, and a level at its limit would never be passed.
        let level_of = |stacks: i32| {
            move |item: &str| {
                let base = item.split('@').next().unwrap_or(item);
                let stack = data.items.get(base).map(|i| i.stack_size).unwrap_or(50);
                let cap = cfg.bot_provider_slots.map(|slots| slots * stack - (stack + 1) / 2).unwrap_or(i32::MAX);
                (stacks * stack).min(cap)
            }
        };
        // Overflow exits wait for the stock (blocks.overflow_after_stacks).
        if let Some(stacks) = cfg.overflow_after_stacks {
            let stocked: IndexSet<String> = outs.iter().filter(|o| o.bot).map(|o| o.item.clone()).collect();
            let gated = add_overflow_last(&all, outs, &stocked, level_of(stacks));
            all = gated.entities;
            notes.extend(gated.notes);
            // An item no provider chest holds goes from its maker straight into the machine beside it: its overflow
            // exit waits for that machine instead (a wire to it).
            let amount = |recipe: &str, item: &str| -> Option<i32> {
                let r = recipe.split('#').next().unwrap_or(recipe);
                let r = r.split('@').next().unwrap_or(r);
                let base = item.split('@').next().unwrap_or(item);
                data.recipes
                    .get(r)?
                    .ingredients
                    .iter()
                    .find(|i| !i.is_fluid() && i.name == base)
                    .map(|i| (i.amount.ceil() as i32).max(1))
            };
            let wired = add_overflow_after_user(&all, &circuit_wires, outs, &stocked, amount);
            all = wired.entities;
            circuit_wires = wired.circuit_wires;
            notes.extend(wired.notes);
        }
        // Provider exits stop at the stock, where the maker has a user of its own (blocks.provider_until_stacks).
        if let Some(stacks) = cfg.provider_until_stacks {
            let products = |recipe: &str| -> Vec<String> {
                let r = recipe.split('#').next().unwrap_or(recipe);
                let r = r.split('@').next().unwrap_or(r);
                data.recipes
                    .get(r)
                    .map(|r| r.products.iter().filter(|p| p.type_ != "fluid").map(|p| p.name.clone()).collect())
                    .unwrap_or_default()
            };
            let gated = add_provider_level(&all, outs, level_of(stacks), products);
            all = gated.entities;
            notes.extend(gated.notes);
        }
        // Roboports over the chests and over every inserter with such a condition: outside the network's logistic area
        // a logistic condition never holds and the inserter stands for good (Py logistic science, the first factory
        // stitched with these rules: 17 of 224, one of them the limestone maker's only way to its provider chest, and
        // ten recipes behind it at a twentieth of their plan).
        let gated_tiles: Vec<Tile> =
            all.iter().filter(|e| e.kind == Kind::Inserter && e.logistic.is_some()).map(|e| e.tile()).collect();
        let mut at: Vec<Tile> = chests.clone();
        at.extend(gated_tiles.iter().copied());
        let taken: IndexSet<Tile> = rects.iter().flat_map(|r| r.tiles()).chain(reserved.iter().flat_map(|r| r.tiles())).collect();
        let robo = place_roboports(&all, &at, w, h, &taken);
        let reach = g.roboport.logistic_radius as f64;
        let half = g.roboport.size as f64 / 2.0;
        let covered = |t: Tile| {
            robo.roboports
                .iter()
                .any(|r| (t.x as f64 + 0.5 - (r.x as f64 + half)).abs() <= reach && (t.y as f64 + 0.5 - (r.y as f64 + half)).abs() <= reach)
        };
        let stranded: HashSet<Tile> = gated_tiles.iter().copied().filter(|t| !covered(*t)).collect();
        if !stranded.is_empty() {
            for e in all.iter_mut() {
                if e.kind == Kind::Inserter && e.logistic.is_some() && stranded.contains(&e.tile()) {
                    e.logistic = None;
                }
            }
            notes.push(format!("{} inserter(s) out of every roboport's reach keep no logistic condition", stranded.len()));
        }
        let n_robo = robo.roboports.len();
        all.extend(robo.roboports);
        notes.extend(robo.notes);
        if n_robo > 0 {
            notes.push(format!(
                "{} roboports over {} robot chests: put logistic robots in (the blueprint cannot carry them)",
                n_robo,
                chests.len()
            ));
        }
    }
    // Aquilo: one heat network over the whole factory, joining every block's own pipes and heating the corridors (before
    // the poles, unless heat.poles: then after them, so they are heated too).
    let heat_of = |es: &[PlacedEntity], notes: &mut Vec<String>| {
        let r = place_heat_pipes(
            es,
            w,
            h,
            &heat_port_tiles(&config.heat.edge, w, h),
            config.heat.poles,
            true,
            config.heat.ports,
            &IndexSet::new(),
        );
        if !r.ok {
            notes.push(format!("heat: {} entities stay cold", r.cold.len()));
        }
        notes.push(format!("heat ports at {}", kt_tiles(&r.ports)));
        r
    };
    let mut heat: Option<HeatResult> = None;
    if config.heat.mode != "off" && !config.heat.poles {
        let r = heat_of(&all, &mut notes);
        all = r.entities.iter().chain(r.pipes.iter()).cloned().collect();
        heat = Some(r);
    }
    let mut poles: Vec<PlacedEntity> = vec![];
    let mut wires: Vec<(usize, usize)> = vec![];
    let keep_free: HashSet<Tile> = reserved.iter().flat_map(|r| r.tiles()).collect();
    if config.power.mode != "none" {
        let mut extra: Vec<Tile> = vec![];
        if let Some(hn) = &harness {
            for t in hn.tiles.iter() {
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        extra.push(Tile::new(t.x + dx, t.y + dy));
                    }
                }
            }
        }
        let cands: Vec<Tile> =
            pole_candidates(w, h, config.power.allow_outside_ring, &extra).into_iter().filter(|t| !keep_free.contains(t)).collect();
        let ps = place_poles(&all, &cands, &config.power.pole, &[]);
        if !ps.ok {
            notes.push(format!("power: {} entities not covered", ps.uncovered.len()));
        }
        poles = ps.poles;
        wires = ps.wires;
    }
    if config.heat.mode != "off" && config.heat.poles {
        // Heat pipes go after the poles here; crossings keep every index, so the pole wires hold.
        let with_poles: Vec<PlacedEntity> = all.iter().chain(poles.iter()).cloned().collect();
        let r = heat_of(&with_poles, &mut notes);
        let n = all.len();
        all = r.entities[..n].to_vec();
        poles = r.entities[n..].iter().chain(r.pipes.iter()).cloned().collect();
        heat = Some(r);
    }
    let offset = all.len();
    // Block borders as floor tiles, so each block shows in the game.
    let marks = if config.marker_tile == "none" {
        vec![]
    } else {
        rects.iter().chain(reserved.iter()).flat_map(|r| border_tiles(r, &config.marker_tile)).collect()
    };
    let mut layout = Layout::new(w, h, all.iter().chain(poles.iter()).cloned().collect());
    layout.wires = wires.iter().map(|&(a, b)| (a + offset, b + offset)).collect();
    layout.label = format!("factorio-optimizer factory {}x{}", w, h);
    layout.tiles = marks;
    layout.circuit_wires = circuit_wires;
    let in_box = |t: &Tile| t.x >= 0 && t.x < w && t.y >= 0 && t.y < h;
    let mut outside: HashSet<Tile> = HashSet::new();
    if let Some(hn) = &harness {
        outside.extend(hn.tiles.iter().copied());
    }
    outside.extend(poles.iter().flat_map(|p| p.rect().tiles()).filter(|t| !in_box(t)));
    // Ring ports (in test mode the harness feeds them instead of listing them).
    outside.extend(srcs.iter().map(|s| s.tile));
    if let Some(r) = &heat {
        outside.extend(r.ports.iter().copied());
        outside.extend(r.entities.iter().chain(r.pipes.iter()).filter(|e| e.kind == Kind::HeatPipe).map(|e| e.tile()).filter(|t| !in_box(t)));
    }
    let placement = Placement { w, h, machines: mach.to_vec() };
    let spec_sources: &[SourceSpec] = if config.test_mode { &[] } else { srcs };
    let mut spec = validation_spec(data, plan, config, &placement, spec_sources, config.power.mode != "none", &outside, outs);
    spec.heat = heat.as_ref().map(|r| HeatSpec { ports: r.ports.iter().copied().collect(), poles: config.heat.poles });
    let found = validate(&layout, &spec);
    // Blocks' pole networks not wired to each other (blocks.wire_blocks off): a note, not a fault. The in-game check
    // powers each network on its own; in a real game, run a line of poles between them.
    let unwire = config.blocks.as_ref().is_some_and(|b| !b.wire_blocks);
    let in_block = |t: Tile| rects.iter().any(|r| t.x >= r.x && t.x < r.x + r.w && t.y >= r.y && t.y < r.y + r.h);
    // A machine of a block putting one item onto several belts, one of them to another block: each block passed this
    // check on its own (its ports taking what the plan sends), but here the other block's machines draw at full speed
    // (a rounded-up Py machine at a few percent of its speed, up to twenty times its share) and leave the block's own
    // belt short. That lasts only until their belts back up, so it is a note here (Py science 2: three such splits in
    // every stitch kept the factory out).
    let mut unwired = 0;
    let mut split_notes: Vec<String> = vec![];
    let mut errors: Vec<ValidationError> = vec![];
    for e in found {
        if unwire && e.type_ == ErrorType::PolesDisconnected {
            unwired += 1;
        } else if e.type_ == ErrorType::SplitOutput && in_block(e.tile) {
            split_notes.push(format!("until belts back up: {} (at {})", e.message, e.tile));
        } else {
            errors.push(e);
        }
    }
    if unwired > 0 {
        notes.push(format!("{} poles are not wired to the rest: the blocks' power networks need wiring together by hand", unwired));
    }
    notes.extend(split_notes);
    let score = score(&layout, config);
    Factory {
        layout,
        errors,
        score,
        sources: srcs.to_vec(),
        outputs: outs.to_vec(),
        notes,
        block_rects: rects.to_vec(),
        block_layouts: s.layouts.clone(),
        block_rot: s.rot.clone(),
        heat_ports: heat.map(|r| r.ports).unwrap_or_default(),
    }
}

/// Kotlin's `List<Tile>.toString()`.
fn kt_tiles(ts: &[Tile]) -> String {
    format!("[{}]", ts.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", "))
}

/// Where the factory's inputs and outputs are (box-relative tiles, edge, item, rate, lane for shared belts), robot
/// chests and heat ports: ports.json.
pub fn factory_manifest(f: &Factory) -> Value {
    let (w, h) = (f.layout.w, f.layout.h);
    let edge = |x: i32, y: i32| {
        if y <= 0 {
            "north"
        } else if y >= h - 1 {
            "south"
        } else if x <= 0 {
            "west"
        } else if x >= w - 1 {
            "east"
        } else {
            "inside"
        }
    };
    // (Requester-fed ports, blocks.bot_links, are fed by robots, not from outside: they are listed under "bots".)
    let inputs: Vec<Value> = f
        .sources
        .iter()
        .filter(|s| !s.requester)
        .map(|s| {
            let mut o = json!({"item": s.item, "rate": s.rate, "fluid": s.fluid, "x": s.tile.x, "y": s.tile.y, "edge": edge(s.tile.x, s.tile.y)});
            if s.lane >= 0 {
                o["lane"] = json!(if s.lane == 0 { "left" } else { "right" });
            }
            o
        })
        .collect();
    let outputs: Vec<Value> = f
        .outputs
        .iter()
        .filter(|o| !o.bot)
        .map(|o| {
            // A local sink: the port's last belt inside the factory, emptied into a chest beside it.
            let mut v = json!({"item": o.item, "rate": o.rate, "fluid": o.fluid, "x": o.tile.x, "y": o.tile.y,
                "edge": if o.local { "inside" } else { edge(o.tile.x, o.tile.y) }});
            if o.local {
                v["local"] = json!(true);
            }
            v
        })
        .collect();
    let mut out = json!({"box": {"w": w, "h": h}, "inputs": inputs, "outputs": outputs});
    // Robot links (blocks.bot_links): each provider chest with the item robots take from it, each requester chest with
    // the item it asks for (the in-game check joins their belts as one, for flow control).
    let ents = &f.layout.entities;
    let chest_at: HashSet<Tile> = ents.iter().filter(|e| e.kind == Kind::Chest).map(|e| e.tile()).collect();
    let providers: Vec<Value> = f
        .outputs
        .iter()
        .filter(|o| o.bot)
        .filter_map(|o| {
            ents.iter()
                .find(|e| e.kind == Kind::Inserter && e.pickup_tile() == o.tile && chest_at.contains(&e.drop_tile()))
                .map(|e| {
                    let t = e.drop_tile();
                    json!({"item": o.item, "x": t.x, "y": t.y})
                })
        })
        .collect();
    let requesters: Vec<Value> = ents
        .iter()
        .filter(|e| e.kind == Kind::Chest && e.request.is_some() && e.item.is_some())
        .map(|e| json!({"item": e.item, "x": e.x, "y": e.y}))
        .collect();
    if !providers.is_empty() || !requesters.is_empty() {
        out["bots"] = json!({"providers": providers, "requesters": requesters});
    }
    // Aquilo: where heat must be brought in (heat pipe tiles on the ring).
    if !f.heat_ports.is_empty() {
        out["heat_ports"] =
            Value::Array(f.heat_ports.iter().map(|p| json!({"x": p.x, "y": p.y, "edge": edge(p.x, p.y)})).collect());
    }
    out
}
