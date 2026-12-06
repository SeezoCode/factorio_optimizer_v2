//! The model's state: signals, circuit networks, machines, inserters, belts, fluids, containers, combinators.
//! Built by `load.rs` from the check's export; advanced by `sim.rs`.

/// Maps with a fixed hash (SipHash with zero keys, not the per-process random one): one seed gives one run, so
/// sweeps compare rule variants on the same luck. (Before 2026-11-30 runs of one seed differed between processes.)
pub type DetHasher = std::hash::BuildHasherDefault<std::collections::hash_map::DefaultHasher>;
pub type HashMap<K, V> = std::collections::HashMap<K, V, DetHasher>;
pub type HashSet<K> = std::collections::HashSet<K, DetHasher>;

/// A signal or an item/fluid name, interned: "item/iron-plate", "fluid/water", "virtual/signal-A".
pub type Sig = u32;

#[derive(Default)]
pub struct Signals {
    pub ids: HashMap<String, Sig>,
    pub names: Vec<String>,
}

impl Signals {
    pub fn id(&mut self, key: &str) -> Sig {
        if let Some(&i) = self.ids.get(key) {
            return i;
        }
        let i = self.names.len() as Sig;
        self.names.push(key.to_string());
        self.ids.insert(key.to_string(), i);
        i
    }
    pub fn item(&mut self, name: &str) -> Sig {
        self.id(&format!("item/{}", name))
    }
    pub fn fluid(&mut self, name: &str) -> Sig {
        self.id(&format!("fluid/{}", name))
    }
    pub fn name(&self, s: Sig) -> &str {
        &self.names[s as usize]
    }
    /// The bare item or fluid name of a key ("item/iron-plate" -> "iron-plate").
    pub fn bare(&self, s: Sig) -> &str {
        let n = self.name(s);
        n.split_once('/').map(|x| x.1).unwrap_or(n)
    }
}

/// An inventory: item -> count.
pub type Inv = HashMap<Sig, i64>;

pub fn inv_get(inv: &Inv, s: Sig) -> i64 {
    *inv.get(&s).unwrap_or(&0)
}
pub fn inv_add(inv: &mut Inv, s: Sig, n: i64) {
    let v = inv.entry(s).or_insert(0);
    *v += n;
    if *v == 0 {
        inv.remove(&s);
    }
}

/// A circuit network: what its members put on it this step (held signals) and the pulses of this step (summed
/// over its ticks: a recipe-finished pulse per craft, an inserter's hand per pickup).
#[derive(Default, Clone)]
pub struct Net {
    pub held: HashMap<Sig, i64>,
    pub pulse: HashMap<Sig, i64>,
}

impl Net {
    pub fn get(&self, s: Sig) -> i64 {
        *self.held.get(&s).unwrap_or(&0)
    }
}

/// The networks an entity's connectors are on (indices into World::nets).
#[derive(Default, Clone, Copy, Debug)]
pub struct Conn {
    pub red: Option<usize>,
    pub green: Option<usize>,
    pub in_red: Option<usize>,
    pub in_green: Option<usize>,
    pub out_red: Option<usize>,
    pub out_green: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl Cmp {
    pub fn parse(s: &str) -> Cmp {
        match s {
            "<" => Cmp::Lt,
            "≤" | "<=" => Cmp::Le,
            ">" => Cmp::Gt,
            "≥" | ">=" => Cmp::Ge,
            "=" | "==" => Cmp::Eq,
            "≠" | "!=" => Cmp::Ne,
            _ => Cmp::Lt,
        }
    }
    pub fn eval(self, a: i64, b: i64) -> bool {
        match self {
            Cmp::Lt => a < b,
            Cmp::Le => a <= b,
            Cmp::Gt => a > b,
            Cmp::Ge => a >= b,
            Cmp::Eq => a == b,
            Cmp::Ne => a != b,
        }
    }
}

/// Special virtual signals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SigRef {
    One(Sig),
    Anything,
    Everything,
    Each,
}

/// An enable condition (machines, inserters, belts): first <cmp> (second or constant), on the sum of the entity's
/// networks.
#[derive(Clone, Debug)]
pub struct Cond {
    pub first: Option<SigRef>,
    pub second: Option<SigRef>,
    pub constant: i64,
    pub cmp: Cmp,
}

impl Cond {
    /// Whether the condition holds on the signals of networks `a` and `b` (either may be absent).
    pub fn holds(&self, nets: &[Net], a: Option<usize>, b: Option<usize>) -> bool {
        let get = |s: Sig| -> i64 { a.map(|i| nets[i].get(s)).unwrap_or(0) + b.map(|i| nets[i].get(s)).unwrap_or(0) };
        let rhs = match self.second {
            Some(SigRef::One(s)) => get(s),
            _ => self.constant,
        };
        match self.first {
            None => false,
            Some(SigRef::One(s)) => self.cmp.eval(get(s), rhs),
            Some(SigRef::Anything) => {
                let mut any = false;
                for n in [a, b].iter().flatten() {
                    for &v in nets[*n].held.values() {
                        if v != 0 && self.cmp.eval(v, rhs) {
                            any = true;
                        }
                    }
                }
                any
            }
            Some(SigRef::Everything) => {
                for n in [a, b].iter().flatten() {
                    for &v in nets[*n].held.values() {
                        if v != 0 && !self.cmp.eval(v, rhs) {
                            return false;
                        }
                    }
                }
                true
            }
            Some(SigRef::Each) => false,
        }
    }
}

/// What a machine is doing this step, for the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Working,
    NoIngredients,
    NoFluid,
    NoFuel,
    FullOutput,
    Disabled,
    NoRecipe,
    FullBurnt,
}

pub const STATUSES: [Status; 8] = [
    Status::Working,
    Status::NoIngredients,
    Status::NoFluid,
    Status::NoFuel,
    Status::FullOutput,
    Status::Disabled,
    Status::NoRecipe,
    Status::FullBurnt,
];

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Working => "working",
            Status::NoIngredients => "item_ingredient_shortage",
            Status::NoFluid => "fluid_ingredient_shortage",
            Status::NoFuel => "no_fuel",
            Status::FullOutput => "full_output",
            Status::Disabled => "disabled_by_control_behavior",
            Status::NoRecipe => "no_recipe",
            Status::FullBurnt => "full_burnt_result_output",
        }
    }
    pub fn index(self) -> usize {
        STATUSES.iter().position(|&s| s == self).unwrap()
    }
}

#[derive(Clone, Debug)]
pub struct Ingredient {
    pub sig: Sig,
    pub fluid: bool,
    pub amount: f64,
    pub min_temp: Option<f64>,
    pub max_temp: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Product {
    pub sig: Sig,
    pub fluid: bool,
    pub amount: f64,
    pub amount_min: f64,
    pub amount_max: f64,
    pub probability: f64,
    pub extra_fraction: f64,
    pub temperature: Option<f64>,
    pub ignored_by_productivity: f64,
}

impl Product {
    /// The mean amount a craft gives.
    pub fn mean(&self) -> f64 {
        let base = if self.amount > 0.0 { self.amount } else { (self.amount_min + self.amount_max) / 2.0 };
        (base + self.extra_fraction) * self.probability
    }
}

#[derive(Clone, Debug)]
pub struct Recipe {
    pub name: String,
    pub energy: f64,
    pub ingredients: Vec<Ingredient>,
    pub products: Vec<Product>,
}

#[derive(Clone, Debug)]
pub enum FLink {
    Segment(usize),
    /// Another entity's box (machine index, box index): a direct connection, no pipe between.
    Box(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoxKind {
    Input,
    Output,
    InputOutput,
    None,
}

/// A machine's fluid box: a tank of its own, filled from (or emptied into) the pipe segments it connects to.
#[derive(Clone, Debug)]
pub struct FBox {
    pub kind: BoxKind,
    pub cap: f64,
    pub filter: Option<Sig>,
    pub fluid: Option<Sig>,
    pub amount: f64,
    pub temp: f64,
    pub links: Vec<FLink>,
    /// The segment this box is part of (2.1: a box with a pass-through, input-output, connection shares its
    /// segment evenly with the pipes; a box with one-way connections is a tank of its own that fills first).
    pub member: Option<usize>,
    /// Its amount at the last share-out (what the machine took or put since goes to the segment).
    pub synced: f64,
}

#[derive(Clone, Debug)]
pub struct Burner {
    pub fuel: Inv,
    pub burnt: Inv,
    pub remaining: f64, // J of the item burning now
    pub burning: Option<Sig>,
    pub effectivity: f64,
    pub usage: f64, // J a tick at full work
    pub slots: usize,
    /// The fuel categories it burns (empty: any)
    pub cats: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Machine {
    pub id: u64,
    pub name: String,
    pub recipe: Option<usize>,
    pub speed: f64,
    pub prod: f64,
    pub input: Inv,
    pub output: Inv,
    pub boxes: Vec<FBox>,
    pub burner: Option<Burner>,
    pub progress: f64,
    pub crafting: bool,
    /// What the craft in hand took (for "read contents, include the craft in hand").
    pub in_craft: Vec<(Sig, i64)>,
    pub bonus: f64,
    pub finished: u64,
    /// The tick of its last finished craft (0: none yet).
    pub last_craft: u64,
    pub pulses: i64,
    pub enable: Option<Cond>,
    pub disabled_by_script: bool,
    /// Off by its enable condition now.
    pub disabled_cb: bool,
    pub conn: Conn,
    pub read_contents: bool,
    pub include_in_crafting: bool,
    pub working_sig: Option<Sig>,
    pub finished_sig: Option<Sig>,
    pub status: Status,
    pub status_ticks: [f64; 8],
    pub is_furnace: bool,
    pub bbox: [f64; 4],
    pub pos: (f64, f64),
    /// Crafts and status ticks while measuring.
    pub measured_crafts: u64,
    pub plan_crafts: Option<f64>,
    pub target: bool,
    /// It puts its products on a tile of its own (Py's wood processing units, extractors): a relief limit of 1.
    pub place_result: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    None,
    Machine(usize),
    Belt(usize),
    Container(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InsPhase {
    /// At the pickup side, ready to take.
    Ready,
    /// Swinging to the drop side (ticks left).
    ToDrop(f64),
    /// At the drop side, waiting to drop.
    Drop,
    /// Swinging back (ticks left).
    Back(f64),
}

#[derive(Clone, Debug)]
pub struct Inserter {
    pub id: u64,
    pub pickup: Target,
    pub drop: Target,
    pub stack: i64,
    /// Ticks for a half turn (pickup to drop).
    pub half: f64,
    pub filters: Vec<Sig>,
    pub use_filters: bool,
    pub blacklist: bool,
    pub enable: Option<Cond>,
    pub disabled_by_script: bool,
    pub disabled_cb: bool,
    /// Filters set by its circuit (a relief exit's: what the deciders send).
    pub set_filters: bool,
    pub conn: Conn,
    pub read_hand: bool,
    pub hand_pulse: bool,
    pub hand: Option<(Sig, i64)>,
    pub phase: InsPhase,
    pub pos: (f64, f64),
    pub drop_pos: (f64, f64),
    pub pickup_pos: (f64, f64),
    /// The lane of the drop belt it drops onto (0 or 1).
    pub drop_lane: usize,
    pub picked: i64,
    pub pulse_now: Option<(Sig, i64)>,
    /// A bulk inserter lets items onto a belt one at a time, one each 0.217 tiles the belt moves (sandbox: 14.4/s onto
    /// an express belt, 11.3 fast, 6.9 yellow; a fast inserter's 3 go at once). Its credit.
    pub bulk: bool,
    pub drop_credit: f64,
    /// Ticks spent: waiting to pick (nothing it may take), swinging, waiting to drop (the target took nothing),
    /// switched off (for --diagnose: an inserter swinging all the time beside a starved machine is too slow).
    pub t_ready: f64,
    pub t_swing: f64,
    pub t_drop: f64,
    pub t_off: f64,
}

#[derive(Clone, Debug)]
pub struct Container {
    pub id: u64,
    pub name: String,
    pub inv: Inv,
    pub slots: usize,
    pub infinite: bool,
    pub conn: Conn,
    pub pos: (f64, f64),
}

#[derive(Clone, Debug)]
pub enum CombKind {
    Constant(Vec<(Sig, i64)>),
    Decider {
        conds: Vec<DCond>,
        outputs: Vec<DOut>,
    },
    Arithmetic,
    /// A flow combinator: its program runs in Lua (cells.rs); its output is set from there.
    Flow,
    /// A flow combinator's hidden output (its signals are the cell's; not counted on its own).
    FlowOutput,
}

#[derive(Clone, Debug)]
pub struct DCond {
    pub first: Option<SigRef>,
    pub second: Option<SigRef>,
    pub constant: i64,
    pub cmp: Cmp,
    pub and: bool,
    pub first_red: bool,
    pub first_green: bool,
    pub second_red: bool,
    pub second_green: bool,
}

#[derive(Clone, Debug)]
pub struct DOut {
    pub sig: Option<SigRef>,
    pub copy: bool,
    pub constant: i64,
    pub red: bool,
    pub green: bool,
}

#[derive(Clone, Debug)]
pub struct Combinator {
    pub id: u64,
    pub kind: CombKind,
    pub conn: Conn,
    /// What it puts on its output networks now (red, green).
    pub out_red: HashMap<Sig, i64>,
    pub out_green: HashMap<Sig, i64>,
    pub pos: (f64, f64),
}

/// A pipe segment (2.1: the pipes joined; a machine's box is a tank of its own beside it).
#[derive(Clone, Debug, Default)]
pub struct Segment {
    pub id: i64,
    pub fluid: Option<Sig>,
    pub amount: f64,
    pub cap: f64,
    pub temp: f64,
    /// An infinity pipe on it (the test copy's fluid input port): keeps it at this fill.
    pub source: Option<(Sig, f64, f64)>, // fluid, fill fraction, temperature
    /// An infinity pipe at "at-most": keeps it at most this full (a port that got no real void).
    pub at_most: Option<f64>,
}

/// An overflow valve: passes from its input segment to its output when the input is fuller than the threshold.
#[derive(Clone, Debug)]
pub struct Valve {
    pub from: FLink,
    pub to: FLink,
    pub threshold: f64,
}
