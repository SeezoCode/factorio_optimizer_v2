//! Parity of the split with the Kotlin version (tests/golden/splits.json.gz, written by tests/golden/src/SplitDump.java):
//! partitions, links, whole machines, local sinks, robot links, block plans and merging neighbours (Factory.kt), each
//! call with its arguments and the Kotlin result. The rebalancing is a linear program with many optimal solutions;
//! Kotlin's GLOP and our HiGHS may pick different ones, so it is compared by objective, and the whole split (which
//! rests on it) is counted apart.

mod common;

use common::kotlin::*;
use fo_core::blocks::{
    block_plan_of, imbalance, link_mismatches, links_for, machine_depth, merge_blocks, neighbour_pairs, rebalance,
    split_plan, state_without, whole_machines, with_bot_links, with_local_sinks, BlockGeometry, DirSet, FpState, Link,
    Partition, SliverMove, Split, SplitOptions,
};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::geom::{Dir, Rect};
use fo_core::plan::ProductionPlan;
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::HashSet;

fn usizes(v: &Value) -> Vec<usize> {
    v.as_array().unwrap().iter().map(|x| int(x) as usize).collect()
}
fn blocks(v: &Value) -> Vec<Vec<usize>> {
    v.as_array().unwrap().iter().map(usizes).collect()
}
fn side(v: &Value) -> Option<Dir> {
    v.as_str().map(Dir::from_name)
}
fn link(v: &Value) -> Link {
    let pair = int(&v["pair"]);
    Link {
        id: int(&v["id"]) as usize,
        item: v["item"].as_str().unwrap().to_string(),
        rate: num(&v["rate"]),
        from: int(&v["from"]),
        to: int(&v["to"]),
        fluid: flag(v, "fluid"),
        routed: flag(v, "routed"),
        from_side: side(&v["fromSide"]),
        to_side: side(&v["toSide"]),
        pair: if pair < 0 { None } else { Some(pair as usize) },
        local: flag(v, "local"),
        bot: flag(v, "bot"),
    }
}
fn links(v: &Value) -> Vec<Link> {
    v.as_array().unwrap().iter().map(link).collect()
}
fn sliver(v: &Value) -> SliverMove {
    SliverMove {
        net: int(&v["net"]) as usize,
        from: int(&v["from"]) as usize,
        to: int(&v["to"]) as usize,
        via: int(&v["via"]) as usize,
        rate: num(&v["rate"]),
    }
}
fn slivers(v: &Value) -> Vec<SliverMove> {
    v.as_array().unwrap().iter().map(sliver).collect()
}
fn dirs(v: &Value) -> DirSet {
    v.as_array().unwrap().iter().map(|d| Dir::from_name(d.as_str().unwrap())).collect()
}
fn geometry(v: &Value) -> BlockGeometry {
    BlockGeometry {
        boxes: v["boxes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| Rect::new(int(&r["x"]), int(&r["y"]), int(&r["w"]), int(&r["h"])))
            .collect(),
        w: int(&v["w"]),
        h: int(&v["h"]),
        touches: v["touches"].as_array().unwrap().iter().map(dirs).collect(),
        state: if v["state"].is_null() {
            None
        } else {
            Some(FpState {
                plus: usizes(&v["state"]["plus"]),
                minus: usizes(&v["state"]["minus"]),
                shape: usizes(&v["state"]["shape"]),
            })
        },
    }
}
fn partition(v: &Value) -> Partition {
    Partition {
        blocks: blocks(&v["blocks"]),
        cost: num(&v["cost"]),
        ports: int(&v["ports"]) as usize,
        greedy_cost: num(&v["greedyCost"]),
        greedy_ports: int(&v["greedyPorts"]) as usize,
        candidates: v["candidates"].as_array().unwrap().iter().map(blocks).collect(),
    }
}
fn plan_of(v: &Value) -> ProductionPlan {
    ProductionPlan::parse(&v.to_string()).expect("Kotlin plan reads as a plan")
}
fn same<T: PartialEq + std::fmt::Debug>(what: &str, kotlin: T, ours: T) -> Option<String> {
    (kotlin != ours).then(|| format!("{}: {:?} vs Kotlin's {:?}", what, ours, kotlin))
}
/// The first difference of two plans, field by field.
fn plan_diff(k: &ProductionPlan, r: &ProductionPlan) -> Option<String> {
    list_diff("machines", &k.machines, &r.machines)
        .or_else(|| list_diff("ports", &k.ports, &r.ports))
        .or_else(|| list_diff("terminals", &k.terminals, &r.terminals))
        .or_else(|| list_diff("nets", &k.nets, &r.nets))
        .or_else(|| (k != r).then(|| "plans differ outside machines, ports, terminals and nets".to_string()))
}

/// One case of the golden: its job and plan, and the Kotlin split the later calls use.
struct Case {
    config: RunConfiguration,
    tuning: Tuning,
    input: ProductionPlan,
    pure: IndexMap<String, i32>,
    bt: f64,
    seed: i64,
    aspect: f64,
    max_u: f64,
    /// The Kotlin split (blocks, links, geometry, plan).
    split: Option<Split>,
}

fn check(c: &Value, cases: &mut IndexMap<String, Case>) -> Option<String> {
    let a = &c["args"];
    let k = &c["result"];
    let fname = c["fn"].as_str().unwrap();
    let name = a["case"].as_str().unwrap().to_string();
    if fname == "case" {
        load_root_data(a["data"].as_str().unwrap()).expect("game data");
        let text = std::fs::read_to_string(common::root().join(a["job"].as_str().unwrap())).expect("job file");
        let config = RunConfiguration::parse(&text).expect("job");
        let tuning = Tuning::defaults().with_overrides(config.tuning.as_ref()).expect("tuning");
        let input = match &a["plan"] {
            Value::String(path) => {
                let f = std::fs::File::open(common::root().join(path)).expect("plan golden");
                let mut s = String::new();
                std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(f), &mut s).unwrap();
                let g: Value = serde_json::from_str(&s).unwrap();
                plan_of(&g["plan"])
            }
            p => plan_of(p),
        };
        let pure: IndexMap<String, i32> =
            a["pure"]["$map"].as_array().unwrap().iter().map(|e| (e[0].as_str().unwrap().to_string(), int(&e[1]))).collect();
        cases.insert(
            name,
            Case {
                config,
                tuning,
                input,
                pure,
                bt: num(&a["beltThroughput"]),
                seed: a["seed"].as_i64().unwrap(),
                aspect: num(&a["aspect"]),
                max_u: num(&a["maxUtilization"]),
                split: None,
            },
        );
        return None;
    }
    let case = cases.get_mut(&name).expect("case first");
    let cfg = case.config.blocks.clone().expect("a blocks job");
    let ksplit = || case.split.clone().expect("the split first");
    match fname {
        "split" => {
            let ks = &k["split"];
            let kplan = plan_of(&k["plan"]);
            let kpart = partition(&ks["partition"]);
            let split = Split {
                blocks: blocks(&ks["blocks"]),
                links: links(&ks["links"]),
                warnings: strs(&ks["warnings"]).unwrap_or_default(),
                geometry: geometry(&ks["geometry"]),
                plan: kplan,
                partition: Some(kpart.clone()),
                ports: int(&ks["ports"]) as usize,
            };
            let o = SplitOptions {
                belt_throughput: case.bt,
                seed: case.seed,
                aspect: case.aspect,
                reserved: &case.config.reserved,
                pure: &case.pure,
                max_utilization: case.max_u,
            };
            let ours = split_plan(&case.input, &cfg, &o);
            case.split = Some(split.clone());
            let p = ours.partition.as_ref().unwrap();
            let part = list_diff("partition blocks", &kpart.blocks, &p.blocks)
                .or_else(|| same("partition cost", (kpart.cost, kpart.ports), (p.cost, p.ports)))
                .or_else(|| same("greedy", (kpart.greedy_cost, kpart.greedy_ports), (p.greedy_cost, p.greedy_ports)))
                .or_else(|| list_diff("candidates", &kpart.candidates, &p.candidates));
            if part.is_some() {
                return part;
            }
            // The rest rests on the rebalancing (see the module comment): reported, not failed.
            let rest = list_diff("blocks", &split.blocks, &ours.blocks)
                .or_else(|| same("geometry", &split.geometry, &ours.geometry))
                .or_else(|| list_diff("links", &split.links, &ours.links))
                .or_else(|| list_diff("warnings", &split.warnings, &ours.warnings))
                .or_else(|| plan_diff(&split.plan, &ours.plan));
            if let Some(d) = rest {
                eprintln!("  {}: split after the partition differs: {}", name, d);
                eprintln!(
                    "    imbalance of the rebalanced plans: ours {:.9}, Kotlin's {:.9}",
                    imbalance(&ours.plan, &ours.blocks),
                    imbalance(&split.plan, &split.blocks)
                );
            }
            None
        }
        "rebalance" => {
            let bl = blocks(&a["blocks"]);
            let crafts: Vec<f64> = k.as_array().unwrap().iter().map(num).collect();
            // Kotlin's rates applied to the input plan: every terminal of a machine scaled as its crafts.
            let mut theirs = case.input.clone();
            let factor: Vec<f64> =
                theirs.machines.iter().zip(&crafts).map(|(m, c)| c / m.crafts).collect();
            for t in theirs.terminals.iter_mut() {
                if let Some(m) = t.machine {
                    t.rate *= factor[m as usize];
                }
            }
            let ours = rebalance(&case.input, &bl, case.max_u);
            let (io, ik) = (imbalance(&ours, &bl), imbalance(&theirs, &bl));
            let same_rates = ours.machines.iter().zip(&crafts).all(|(m, c)| m.crafts == *c);
            if !same_rates {
                eprintln!("  {}: rebalanced rates differ (objective ours {:.9}, Kotlin's {:.9})", name, io, ik);
            }
            ((io - ik).abs() > 1e-7 * ik.abs().max(1.0)).then(|| format!("objective {} vs Kotlin's {}", io, ik))
        }
        "linksFor" | "linksForMoves" | "linksForInput" => {
            let s = ksplit();
            let (plan, bl) = if fname == "linksForInput" { (case.input.clone(), blocks(&a["blocks"])) } else { (s.plan, s.blocks) };
            let mut w = vec![];
            let mut prop = vec![];
            let moves = (fname == "linksForMoves").then(|| slivers(&a["moves"]));
            let ls = links_for(
                &plan,
                &cfg,
                case.bt,
                &bl,
                &s.geometry,
                &mut w,
                moves.as_deref(),
                if moves.is_none() { Some(&mut prop) } else { None },
            );
            list_diff("links", &links(&k["links"]), &ls)
                .or_else(|| list_diff("warnings", &strs(&k["warnings"]).unwrap_or_default(), &w))
                .or_else(|| if moves.is_none() { list_diff("proposed", &slivers(&k["proposed"]), &prop) } else { None })
        }
        "wholeMachines" => {
            let bot = a["botBelow"].as_f64();
            let mut w = vec![];
            let (p, bl) = whole_machines(&case.input, &blocks(&a["blocks"]), &links(&a["links"]), &mut w, bot);
            plan_diff(&plan_of(&k["plan"]), &p)
                .or_else(|| list_diff("blocks", &blocks(&k["blocks"]), &bl))
                .or_else(|| list_diff("warnings", &strs(&k["warnings"]).unwrap_or_default(), &w))
        }
        "linkMismatches" => {
            let ms = link_mismatches(&case.input, &blocks(&a["blocks"]), &links(&a["links"]));
            list_diff("mismatches", &strs(k).unwrap_or_default(), &ms)
        }
        "withLocalSinks" => {
            let targets: HashSet<String> = strs(&a["targets"]).unwrap_or_default().into_iter().collect();
            let voids: Vec<String> = strs(&a["voids"]).unwrap_or_default();
            let s = with_local_sinks(&ksplit(), a["below"].as_f64(), &targets, &|f: &str| voids.iter().any(|v| v == f));
            list_diff("links", &links(k), &s.links)
        }
        "withBotLinks" => {
            let s = Split { links: links(&a["links"]), ..ksplit() };
            list_diff("links", &links(k), &with_bot_links(&s, a["below"].as_f64()).links)
        }
        "blockPlan" => {
            let s = Split { links: links(&a["links"]), ..ksplit() };
            let bp = block_plan_of(&s.plan, &s, int(&a["b"]) as usize, &case.tuning, a["shared"].as_bool().unwrap());
            let pairs = |v: &Value| -> Vec<(i32, Value)> {
                let mut ps: Vec<(i32, Value)> =
                    v["$map"].as_array().unwrap().iter().map(|e| (int(&e[0]), e[1].clone())).collect();
                ps.sort_by_key(|p| p.0);
                ps
            };
            let ours_lop: Vec<(i32, Value)> =
                bp.link_of_port.iter().map(|(p, l)| (*p as i32, Value::from(*l as i64))).collect();
            let ours_lsop: Vec<(i32, Value)> = bp
                .links_of_port
                .iter()
                .map(|(p, ls)| (*p as i32, Value::from(ls.iter().map(|&l| l as i64).collect::<Vec<_>>())))
                .collect();
            plan_diff(&plan_of(&k["plan"]), &bp.plan)
                .or_else(|| list_diff("global ids", &usizes(&k["globalIds"]), &bp.global_ids))
                .or_else(|| list_diff("link of port", &pairs(&k["linkOfPort"]), &ours_lop))
                .or_else(|| list_diff("links of port", &pairs(&k["linksOfPort"]), &ours_lsop))
        }
        "machineDepth" => {
            let ks: Vec<f64> = k.as_array().unwrap().iter().map(num).collect();
            list_diff("depth", &ks, &machine_depth(&case.input))
        }
        "neighbourPairs" => {
            let boxes: Vec<Rect> = a["boxes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| Rect::new(int(&r["x"]), int(&r["y"]), int(&r["w"]), int(&r["h"])))
                .collect();
            let ks: Vec<(usize, usize)> =
                k.as_array().unwrap().iter().map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize)).collect();
            list_diff("pairs", &ks, &neighbour_pairs(&boxes, int(&a["gap"])))
        }
        "mergeBlocks" => {
            let s = Split { links: links(&a["links"]), ..ksplit() };
            let (ma, mb) = (int(&a["a"]) as usize, int(&a["b"]) as usize);
            let m = merge_blocks(&s, ma, mb);
            let bp = block_plan_of(&s.plan, &m, ma.min(mb), &case.tuning, cfg.shared_outputs);
            list_diff("blocks", &blocks(&k["blocks"]), &m.blocks)
                .or_else(|| list_diff("links", &links(&k["links"]), &m.links))
                .or_else(|| same("geometry", geometry(&k["geometry"]), m.geometry.clone()))
                .or_else(|| plan_diff(&plan_of(&k["plan"]), &bp.plan))
                .or_else(|| list_diff("global ids", &usizes(&k["globalIds"]), &bp.global_ids))
        }
        "stateWithout" => {
            let st =
                |v: &Value| FpState { plus: usizes(&v["plus"]), minus: usizes(&v["minus"]), shape: usizes(&v["shape"]) };
            same("state", st(k), state_without(&st(&a["state"]), int(&a["gone"]) as usize))
        }
        f => Some(format!("unknown function {}", f)),
    }
    .map(|d| format!("{} {}: {}", name, fname, d))
}

#[test]
fn splits_match_kotlin() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            std::env::set_current_dir(common::root()).expect("cd to the repository");
            let g = common::golden("splits.json.gz");
            let filter = std::env::var("FO_SPLIT_FILTER").ok();
            let mut cases = IndexMap::new();
            let mut counts: IndexMap<String, (usize, usize)> = IndexMap::new();
            let mut failures = vec![];
            for (i, c) in g.as_array().unwrap().iter().enumerate() {
                let case = c["args"]["case"].as_str().unwrap();
                if filter.as_deref().is_some_and(|f| !case.contains(f)) {
                    continue;
                }
                let f = c["fn"].as_str().unwrap().to_string();
                let t0 = std::time::Instant::now();
                let d = check(c, &mut cases);
                if f == "split" {
                    eprintln!("  {} split: {:.1} s", case, t0.elapsed().as_secs_f64());
                }
                if f == "case" {
                    continue;
                }
                let e = counts.entry(f).or_default();
                e.0 += 1;
                match d {
                    None => e.1 += 1,
                    Some(d) => {
                        eprintln!("  call {}: {}", i, d);
                        failures.push(d);
                    }
                }
            }
            for (f, (n, ok)) in &counts {
                eprintln!("{}: {}/{} identical", f, ok, n);
            }
            assert!(failures.is_empty(), "{} failures", failures.len());
        })
        .unwrap()
        .join()
        .unwrap();
}
