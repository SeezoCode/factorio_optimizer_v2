//! Reading the files the tools read: a plan (plan.json, plan_rebalanced.json), and any JSON file, gzipped or not.
//! A planner golden (tests/golden/plans/*.json.gz) holds its plan under "plan"; it is read as that plan.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::Read;
use std::path::Path;

/// A JSON file as Python's json.load reads it (objects keep their key order); `.gz` files are unpacked first.
pub fn read_json(path: &str) -> Result<Value> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {path}"))?;
    let text = if Path::new(path).extension().is_some_and(|e| e == "gz") {
        let mut s = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut s).with_context(|| format!("unpacking {path}"))?;
        s
    } else {
        String::from_utf8(bytes).with_context(|| format!("{path} is not UTF-8"))?
    };
    serde_json::from_str(&text).with_context(|| format!("reading {path} as JSON"))
}

pub struct Machine {
    pub recipe: String,
    pub crafts: f64,
    pub max_crafts: f64,
}

pub struct Terminal {
    pub role: String,
    pub item: String,
    pub rate: f64,
    pub machine: Option<usize>,
    pub fluid: bool,
}

pub struct Port {
    pub item: String,
    pub priming: bool,
}

/// The parts of a plan the tools use.
pub struct Plan {
    pub machines: Vec<Machine>,
    pub terminals: Vec<Terminal>,
    /// "outputs": what leaves, per item, in the file's order.
    pub outputs: Vec<(String, f64)>,
    pub raw_rates: Vec<(String, f64)>,
    pub seeds: Vec<String>,
    pub ports: Vec<Port>,
    pub rings: Vec<String>,
}

pub fn num(v: &Value, what: &str) -> Result<f64> {
    v.as_f64().ok_or_else(|| anyhow!("{what}: not a number ({v})"))
}

fn str_of(v: &Value, what: &str) -> Result<String> {
    v.as_str().map(str::to_string).ok_or_else(|| anyhow!("{what}: not a string ({v})"))
}

/// The truth of a JSON value as the scripts took it: false, 0, "", [], {} and null are false.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn pairs(v: Option<&Value>, what: &str) -> Result<Vec<(String, f64)>> {
    match v {
        None => Ok(vec![]),
        Some(Value::Object(o)) => o.iter().map(|(k, v)| Ok((k.clone(), num(v, what)?))).collect(),
        Some(v) => bail!("{what}: not an object ({v})"),
    }
}

fn strings(v: Option<&Value>, what: &str) -> Result<Vec<String>> {
    match v {
        None => Ok(vec![]),
        Some(Value::Array(a)) => a.iter().map(|v| str_of(v, what)).collect(),
        Some(v) => bail!("{what}: not a list ({v})"),
    }
}

impl Plan {
    pub fn read(path: &str) -> Result<Plan> {
        let mut v = read_json(path)?;
        if v.get("machines").is_none() && v.get("plan").is_some_and(Value::is_object) {
            v = v["plan"].take();
        }
        Plan::from_value(&v).with_context(|| format!("reading the plan {path}"))
    }

    pub fn from_value(v: &Value) -> Result<Plan> {
        let ms = v.get("machines").and_then(Value::as_array).ok_or_else(|| anyhow!("no machines"))?;
        let machines = ms
            .iter()
            .map(|m| {
                Ok(Machine {
                    recipe: str_of(&m["recipe"], "machine recipe")?,
                    crafts: num(&m["crafts"], "machine crafts")?,
                    max_crafts: num(&m["maxCrafts"], "machine maxCrafts")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let ts = v.get("terminals").and_then(Value::as_array).ok_or_else(|| anyhow!("no terminals"))?;
        let terminals = ts
            .iter()
            .map(|t| {
                let machine = match t.get("machine") {
                    None | Some(Value::Null) => None,
                    Some(m) => {
                        let k = m.as_u64().ok_or_else(|| anyhow!("terminal machine: not an index ({m})"))? as usize;
                        if k >= machines.len() {
                            bail!("terminal machine {k}: the plan has {} machines", machines.len());
                        }
                        Some(k)
                    }
                };
                Ok(Terminal {
                    role: str_of(&t["role"], "terminal role")?,
                    item: str_of(&t["item"], "terminal item")?,
                    rate: num(&t["rate"], "terminal rate")?,
                    machine,
                    fluid: truthy(t.get("fluid")),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let terminals = unpack_sushi(v, ms, terminals)?;
        let ports = match v.get("ports") {
            None => vec![],
            Some(Value::Array(a)) => a
                .iter()
                .map(|q| Ok(Port { item: str_of(&q["item"], "port item")?, priming: truthy(q.get("priming")) }))
                .collect::<Result<Vec<_>>>()?,
            Some(p) => bail!("ports: not a list ({p})"),
        };
        Ok(Plan {
            machines,
            terminals,
            outputs: pairs(v.get("outputs"), "outputs")?,
            raw_rates: pairs(v.get("rawRates"), "rawRates")?,
            seeds: strings(v.get("seeds"), "seeds")?,
            ports,
            rings: strings(v.get("rings"), "rings")?,
        })
    }
}

/// A sushi loop's terminals (plan "sushi": item -> loop name; the terminals' item is the loop's name) as one terminal
/// per item of the machine's that goes round on it: the tools pool every item on its own, and a loop is ideal
/// transport for each of its items.
fn unpack_sushi(v: &Value, ms: &[Value], terminals: Vec<Terminal>) -> Result<Vec<Terminal>> {
    let loop_of: Vec<(String, String)> = pairs_str(v.get("sushi"))?;
    if loop_of.is_empty() {
        return Ok(terminals);
    }
    let mut out = Vec::with_capacity(terminals.len());
    for t in terminals {
        let Some(m) = t.machine.filter(|_| loop_of.iter().any(|(_, b)| *b == t.item)) else {
            out.push(t);
            continue;
        };
        let key = if t.role == "PRODUCER" { "products" } else { "demand" };
        for (item, rate) in pairs(ms[m].get(key), key)? {
            if loop_of.iter().any(|(i, b)| *i == item && *b == t.item) {
                out.push(Terminal { role: t.role.clone(), item, rate, machine: Some(m), fluid: false });
            }
        }
    }
    Ok(out)
}

fn pairs_str(v: Option<&Value>) -> Result<Vec<(String, String)>> {
    match v {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Object(o)) => o.iter().map(|(k, v)| Ok((k.clone(), str_of(v, "sushi")?))).collect(),
        Some(v) => bail!("sushi: not an object ({v})"),
    }
}
