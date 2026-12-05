// Dumps layouts, what the Kotlin version's validator expects of them and the errors it finds, for the Rust port's
// validator parity test (crates/fo-core/tests/validate_parity.rs). Run: tests/golden/make.sh (one JVM per game data:
// loading it sets process-wide tables).
// Args: output directory, then cases, each one of:
//   trial|<name>|<job file>|<sizes, comma-separated>|<seeds, comma-separated>
//     a trial of the job (place, route, power, as the search runs it) at each size and seed; every one with a layout
//     is kept, with the validation spec the trial's results give (the search's own, but outside tiles: every tile of
//     an entity outside the box);
//   bp|<name>|<data file>|<blueprint file>|<mutations>[|<fluid mode>]
//     a blueprint (a whole factory, or a hand-made one in blueprint JSON) with no machine specs: item, belt, fluid and power checks from recipes alone (no
//     rates: the Kotlin version fails on a machine whose recipe the data does not know, which a spec always has).
// Each kept layout is then broken on purpose: <mutations> (40 for trials) seeded edits of entities (delete, turn,
// move, rename, refilter, other recipe, wires) and of the spec (demand, ports), each validated again. One file per
// case: <output directory>/<name>.json.gz.
import config.*;
import emit.*;
import data.*;
import geom.*;
import plan.*;
import place.Placement;
import search.*;
import validate.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

public class ValidateDump {
    static String q(String s) {
        if (s == null) return "null";
        StringBuilder b = new StringBuilder("\"");
        for (char c : s.toCharArray()) {
            switch (c) {
                case '"' -> b.append("\\\"");
                case '\\' -> b.append("\\\\");
                case '\n' -> b.append("\\n");
                case '\t' -> b.append("\\t");
                default -> { if (c < 0x20) b.append(String.format("\\u%04x", (int) c)); else b.append(c); }
            }
        }
        return b.append('"').toString();
    }
    static String d(double v) { return Double.isNaN(v) || Double.isInfinite(v) ? q(Double.toString(v)) : Double.toString(v); }
    static String strs(Collection<String> l) {
        if (l == null) return "null";
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (String s : l) b.append(i++ == 0 ? "" : ",").append(q(s));
        return b.append("]").toString();
    }
    static String tile(Tile t) { return t == null ? "null" : "[" + t.getX() + "," + t.getY() + "]"; }
    static String dmap(Map<String, Double> m) {
        if (m == null) return "null";
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (var e : m.entrySet()) b.append(i++ == 0 ? "" : ",").append("[").append(q(e.getKey())).append(",").append(d(e.getValue())).append("]");
        return b.append("]").toString();
    }
    static String imap(Map<String, Integer> m) {
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (var e : m.entrySet()) b.append(i++ == 0 ? "" : ",").append("[").append(q(e.getKey())).append(",").append(e.getValue()).append("]");
        return b.append("]").toString();
    }
    static String smap(Map<String, String> m) {
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (var e : m.entrySet()) b.append(i++ == 0 ? "" : ",").append("[").append(q(e.getKey())).append(",").append(q(e.getValue())).append("]");
        return b.append("]").toString();
    }
    static String cond(CircuitCondition c) {
        if (c == null) return "null";
        return "{\"signal\":" + q(c.getSignal()) + ",\"comparator\":" + q(c.getComparator()) + ",\"constant\":" + c.getConstant() + ",\"fluid\":" + c.getFluid() + "}";
    }

    /** An entity: name, kind, place, direction and size always; the rest when set. */
    static String entity(PlacedEntity e) {
        StringBuilder b = new StringBuilder("{\"n\":").append(q(e.getName())).append(",\"k\":").append(q(e.getKind().name()))
            .append(",\"x\":").append(e.getX()).append(",\"y\":").append(e.getY()).append(",\"d\":").append(q(e.getDir().name()))
            .append(",\"w\":").append(e.getW()).append(",\"h\":").append(e.getH());
        if (e.getRecipe() != null) b.append(",\"recipe\":").append(q(e.getRecipe()));
        if (e.getItem() != null) b.append(",\"item\":").append(q(e.getItem()));
        if (e.getFluid() != null) b.append(",\"fluid\":").append(q(e.getFluid()));
        if (e.getNet() != null) b.append(",\"net\":").append(e.getNet());
        if (e.getMirror()) b.append(",\"mirror\":true");
        if (e.getDrain()) b.append(",\"drain\":true");
        if (e.getCircuit() != null) b.append(",\"circuit\":").append(cond(e.getCircuit()));
        if (e.getModules() != null) b.append(",\"modules\":").append(strs(e.getModules()));
        if (e.getBlacklist() != null) b.append(",\"blacklist\":").append(strs(e.getBlacklist()));
        if (e.getWhitelist() != null) b.append(",\"whitelist\":").append(strs(e.getWhitelist()));
        if (e.getSeeds() != null) {
            b.append(",\"seeds\":[");
            for (int k = 0; k < e.getSeeds().size(); k++) {
                var t = e.getSeeds().get(k);
                b.append(k == 0 ? "" : ",").append("[").append(q(t.getFirst())).append(",").append(t.getSecond()).append(",").append(t.getThird()).append("]");
            }
            b.append("]");
        }
        if (e.getKeepAtMost() != null) b.append(",\"keep_at_most\":").append(d(e.getKeepAtMost()));
        if (e.getReadBelt()) b.append(",\"read_belt\":true");
        if (e.getReadContents()) b.append(",\"read_contents\":true");
        if (e.getRequest() != null) b.append(",\"request\":").append(e.getRequest());
        if (e.getBar() != null) b.append(",\"bar\":").append(e.getBar());
        if (e.getLogistic() != null) b.append(",\"logistic\":").append(cond(e.getLogistic()));
        return b.append("}").toString();
    }

    static String layout(Layout l) {
        StringBuilder b = new StringBuilder("{\"w\":" + l.getW() + ",\"h\":" + l.getH() + ",\"entities\":[");
        var es = l.getEntities();
        for (int i = 0; i < es.size(); i++) b.append(i == 0 ? "" : ",\n").append(entity(es.get(i)));
        b.append("],\"wires\":[");
        for (int i = 0; i < l.getWires().size(); i++) { var w = l.getWires().get(i); b.append(i == 0 ? "" : ",").append("[").append(w.getFirst()).append(",").append(w.getSecond()).append("]"); }
        b.append("],\"circuit_wires\":[");
        for (int i = 0; i < l.getCircuitWires().size(); i++) { var w = l.getCircuitWires().get(i); b.append(i == 0 ? "" : ",").append("[").append(w.getFirst()).append(",").append(w.getSecond()).append(",").append(w.getThird()).append("]"); }
        return b.append("]}").toString();
    }

    static String machineSpec(MachineSpec m) {
        return "{\"product\":" + q(m.getProduct()) + ",\"ingredients\":" + strs(m.getIngredients()) + ",\"output_rate\":" + d(m.getOutputRate())
            + ",\"sink_rate\":" + d(m.getSinkRate()) + ",\"demand\":" + dmap(m.getDemand()) + ",\"needs_fluid\":" + q(m.getNeedsFluid())
            + ",\"fluid_in\":" + imap(m.getFluidIn()) + ",\"fluid_out\":" + imap(m.getFluidOut()) + ",\"products\":" + dmap(m.getProducts())
            + ",\"sinks\":" + dmap(m.getSinks()) + ",\"beacon_need\":" + m.getBeaconNeed() + ",\"full_rates\":" + dmap(m.getFullRates())
            + ",\"fluid_demand\":" + dmap(m.getFluidDemand()) + ",\"filter_aliases\":" + smap(m.getFilterAliases()) + "}";
    }

    static String spec(ValidationSpec s, Collection<String> inserterNames) {
        StringBuilder b = new StringBuilder("{\"machines\":[");
        int i = 0;
        for (var e : s.getMachines().entrySet()) b.append(i++ == 0 ? "" : ",\n").append("[").append(tile(e.getKey())).append(",").append(machineSpec(e.getValue())).append("]");
        b.append("],\"sources\":[");
        i = 0;
        for (SourceSpec x : s.getSources()) b.append(i++ == 0 ? "" : ",").append("{\"tile\":").append(tile(x.getTile())).append(",\"item\":").append(q(x.getItem()))
            .append(",\"rate\":").append(d(x.getRate())).append(",\"fluid\":").append(x.getFluid()).append(",\"lane\":").append(x.getLane())
            .append(",\"port\":").append(x.getPort()).append(",\"requester\":").append(x.getRequester()).append("}");
        b.append("],\"outputs\":[");
        i = 0;
        for (OutputSpec x : s.getOutputs()) b.append(i++ == 0 ? "" : ",").append("{\"tile\":").append(tile(x.getTile())).append(",\"item\":").append(q(x.getItem()))
            .append(",\"rate\":").append(d(x.getRate())).append(",\"fluid\":").append(x.getFluid()).append(",\"port\":").append(x.getPort())
            .append(",\"local\":").append(x.getLocal()).append(",\"sink\":").append(tile(x.getSink())).append(",\"bot\":").append(x.getBot()).append("}");
        b.append("],\"pole_ring\":").append(s.getPoleRing()).append(",\"outside_allowed\":[");
        List<Tile> outside = new ArrayList<>(s.getOutsideAllowed());
        outside.sort(Comparator.comparingInt(Tile::getX).thenComparingInt(Tile::getY));
        for (i = 0; i < outside.size(); i++) b.append(i == 0 ? "" : ",").append(tile(outside.get(i)));
        b.append("],\"require_power\":").append(s.getRequirePower()).append(",\"fluid_mode\":").append(q(s.getFluidMode()))
            .append(",\"check_rates\":").append(s.getCheckRates()).append(",\"split_tolerance\":").append(d(s.getSplitTolerance()))
            .append(",\"belt_stack\":").append(s.getBeltStack()).append(",\"spoilage\":").append(s.getSpoilage());
        BeaconSpec bc = s.getBeacon();
        b.append(",\"beacon\":").append(bc == null ? "null" : "{\"name\":" + q(bc.getName()) + ",\"size\":" + bc.getSize() + ",\"supply\":" + bc.getSupply()
            + ",\"effectivity\":" + d(bc.getEffectivity()) + ",\"slots\":" + bc.getSlots() + ",\"modules\":" + strs(bc.getModules()) + "}");
        HeatSpec h = s.getHeat();
        if (h == null) b.append(",\"heat\":null");
        else {
            List<Tile> ports = new ArrayList<>(h.getPorts());
            ports.sort(Comparator.comparingInt(Tile::getX).thenComparingInt(Tile::getY));
            b.append(",\"heat\":{\"poles\":").append(h.getPoles()).append(",\"ports\":[");
            for (i = 0; i < ports.size(); i++) b.append(i == 0 ? "" : ",").append(tile(ports.get(i)));
            b.append("]}");
        }
        // The inserter rates the spec's function gives, to check the Rust version's against.
        b.append(",\"inserter_rates\":[");
        i = 0;
        for (String n : inserterNames) {
            for (boolean fb : new boolean[] {false, true}) for (boolean tb : new boolean[] {false, true}) {
                double r = s.getInserterRate().invoke(n, fb, tb);
                b.append(i++ == 0 ? "" : ",").append("[").append(q(n)).append(",").append(fb).append(",").append(tb).append(",").append(d(r)).append("]");
            }
        }
        return b.append("]}").toString();
    }

    static String errors(List<ValidationError> es) {
        StringBuilder b = new StringBuilder("[");
        for (int i = 0; i < es.size(); i++) {
            ValidationError e = es.get(i);
            b.append(i == 0 ? "" : ",\n").append("[").append(q(e.getType().name())).append(",").append(e.getTile().getX()).append(",").append(e.getTile().getY())
                .append(",").append(q(e.getMessage())).append("]");
        }
        return b.append("]").toString();
    }

    // ---- copies of Kotlin data classes with fields changed ----
    static Object copyWith(Object o, Map<String, Object> changes) throws Exception {
        Class<?> c = o.getClass();
        int n = 0;
        while (true) {
            try { c.getMethod("component" + (n + 1)); n++; } catch (NoSuchMethodException e) { break; }
        }
        Method copy = null;
        for (Method m : c.getMethods()) if (m.getName().equals("copy") && m.getParameterCount() == n) copy = m;
        Object[] args = new Object[n];
        for (int i = 0; i < n; i++) args[i] = c.getMethod("component" + (i + 1)).invoke(o);
        Object r = copy.invoke(o, args);
        for (var e : changes.entrySet()) {
            Field f = c.getDeclaredField(e.getKey());
            f.setAccessible(true);
            f.set(r, e.getValue());
        }
        return r;
    }

    // ---- deliberate breakage ----
    static final List<String> BELTS = List.of("transport-belt", "fast-transport-belt", "express-transport-belt");
    static final List<String> UGS = List.of("underground-belt", "fast-underground-belt", "express-underground-belt");
    static final List<String> SPLITTERS = List.of("splitter", "fast-splitter", "express-splitter");
    static final List<String> INSERTERS = List.of("inserter", "fast-inserter", "long-handed-inserter", "bulk-inserter", "stack-inserter");
    static final List<String> POLES = List.of("small-electric-pole", "medium-electric-pole");

    static class State {
        ArrayList<PlacedEntity> ents;
        ArrayList<kotlin.Pair<Integer, Integer>> wires;
        ArrayList<kotlin.Triple<Integer, Integer, Integer>> cwires;
        LinkedHashMap<Tile, MachineSpec> machines;
        ArrayList<SourceSpec> sources;
        ArrayList<OutputSpec> outputs;
        int w, h;
        State(Layout l, ValidationSpec s) {
            ents = new ArrayList<>(l.getEntities());
            wires = new ArrayList<>(l.getWires());
            cwires = new ArrayList<>(l.getCircuitWires());
            machines = new LinkedHashMap<>(s.getMachines());
            sources = new ArrayList<>(s.getSources());
            outputs = new ArrayList<>(s.getOutputs());
            w = l.getW(); h = l.getH();
        }
        Layout layout(Layout l) {
            return new Layout(w, h, ents, wires, l.getLabel(), l.getTiles(), cwires);
        }
        ValidationSpec spec(ValidationSpec s) throws Exception {
            return (ValidationSpec) copyWith(s, Map.of("machines", machines, "sources", sources, "outputs", outputs));
        }
    }

    static <T> T pick(Random r, List<T> l) { return l.get(r.nextInt(l.size())); }

    /** One edit of [st], applied; its description for the Rust version, or null when it could not be made. */
    static String edit(State st, Random r, List<String> items, List<String> recipes) throws Exception {
        int roll = r.nextInt(100);
        if (roll < 6 && !st.wires.isEmpty()) {
            int k = r.nextInt(st.wires.size());
            st.wires.remove(k);
            return "{\"op\":\"unwire\",\"k\":" + k + "}";
        }
        if (roll < 9 && !st.cwires.isEmpty()) {
            int k = r.nextInt(st.cwires.size());
            st.cwires.remove(k);
            return "{\"op\":\"uncircuit\",\"k\":" + k + "}";
        }
        if (roll < 14 && !st.machines.isEmpty()) {
            List<Tile> ts = new ArrayList<>(st.machines.keySet());
            Tile t = pick(r, ts);
            double f = pick(r, List.of(0.5, 1.5, 3.0));
            MachineSpec m = st.machines.get(t);
            LinkedHashMap<String, Double> dem = new LinkedHashMap<>();
            for (var e : m.getDemand().entrySet()) dem.put(e.getKey(), e.getValue() * f);
            st.machines.put(t, (MachineSpec) copyWith(m, Map.of("demand", dem)));
            return "{\"op\":\"demand\",\"tile\":" + tile(t) + ",\"factor\":" + d(f) + "}";
        }
        if (roll < 18 && !st.sources.isEmpty()) {
            int k = r.nextInt(st.sources.size());
            if (r.nextBoolean()) { st.sources.remove(k); return "{\"op\":\"drop_source\",\"k\":" + k + "}"; }
            double f = pick(r, List.of(0.5, 2.0, 4.0));
            SourceSpec s = st.sources.get(k);
            st.sources.set(k, (SourceSpec) copyWith(s, Map.of("rate", s.getRate() * f)));
            return "{\"op\":\"source_rate\",\"k\":" + k + ",\"factor\":" + d(f) + "}";
        }
        if (roll < 21 && !st.outputs.isEmpty()) {
            int k = r.nextInt(st.outputs.size());
            if (r.nextBoolean()) { st.outputs.remove(k); return "{\"op\":\"drop_output\",\"k\":" + k + "}"; }
            double f = pick(r, List.of(0.5, 2.0));
            OutputSpec o = st.outputs.get(k);
            st.outputs.set(k, (OutputSpec) copyWith(o, Map.of("rate", o.getRate() * f)));
            return "{\"op\":\"output_rate\",\"k\":" + k + ",\"factor\":" + d(f) + "}";
        }
        if (st.ents.isEmpty()) return null;
        int i = r.nextInt(st.ents.size());
        PlacedEntity e = st.ents.get(i);
        int what = r.nextInt(100);
        if (what < 22) {
            st.ents.remove(i);
            ArrayList<kotlin.Pair<Integer, Integer>> ws = new ArrayList<>();
            for (var w : st.wires) if (w.getFirst() != i && w.getSecond() != i) ws.add(new kotlin.Pair<>(w.getFirst() > i ? w.getFirst() - 1 : w.getFirst(), w.getSecond() > i ? w.getSecond() - 1 : w.getSecond()));
            st.wires = ws;
            ArrayList<kotlin.Triple<Integer, Integer, Integer>> cs = new ArrayList<>();
            for (var w : st.cwires) if (w.getFirst() != i && w.getSecond() != i) cs.add(new kotlin.Triple<>(w.getFirst() > i ? w.getFirst() - 1 : w.getFirst(), w.getSecond() > i ? w.getSecond() - 1 : w.getSecond(), w.getThird()));
            st.cwires = cs;
            return "{\"op\":\"delete\",\"i\":" + i + "}";
        }
        Map<String, Object> ch = new LinkedHashMap<>();
        if (what < 45) {
            // Turn it (a splitter or loader turns its footprint too; a machine only when square).
            if (e.getKind() == Kind.MACHINE && e.getW() != e.getH()) return null;
            Dir dir = pick(r, Arrays.stream(Dir.values()).filter(x -> x != e.getDir()).toList());
            ch.put("dir", dir);
            if ((e.getKind() == Kind.SPLITTER || e.getKind() == Kind.LOADER_IN || e.getKind() == Kind.LOADER_OUT) && dir.getAxis() != e.getDir().getAxis()) {
                ch.put("w", e.getH()); ch.put("h", e.getW());
            }
        } else if (what < 60) {
            int dx = r.nextInt(3) - 1, dy = r.nextInt(3) - 1;
            if (dx == 0 && dy == 0) dx = 1;
            ch.put("x", e.getX() + dx); ch.put("y", e.getY() + dy);
        } else if (what < 75) {
            List<String> names = switch (e.getKind()) {
                case BELT -> BELTS; case UG_IN, UG_OUT -> UGS; case SPLITTER -> SPLITTERS; case INSERTER -> INSERTERS; case POLE -> POLES;
                default -> null;
            };
            if (names == null) return null;
            String n = pick(r, names);
            if (n.equals(e.getName())) return null;
            ch.put("name", n);
        } else if (what < 90) {
            if (e.getKind() == Kind.MACHINE) {
                if (recipes.isEmpty()) return null;
                ch.put("recipe", pick(r, recipes));
            } else if (e.getKind() == Kind.INSERTER || e.getKind() == Kind.CHEST || e.getKind() == Kind.INFINITY_CHEST) {
                ch.put("item", r.nextInt(4) == 0 || items.isEmpty() ? null : pick(r, items));
                if (e.getWhitelist() != null || e.getBlacklist() != null) { ch.put("whitelist", null); ch.put("blacklist", null); }
            } else return null;
        } else {
            if (e.getKind() != Kind.INSERTER && e.getKind() != Kind.MACHINE) return null;
            if (e.getCircuit() == null) return null;
            ch.put("circuit", null);
        }
        st.ents.set(i, (PlacedEntity) copyWith(e, ch));
        StringBuilder b = new StringBuilder("{\"op\":\"set\",\"i\":" + i + ",\"fields\":{");
        int k = 0;
        for (var c : ch.entrySet()) {
            Object v = c.getValue();
            String js = v == null ? "null" : v instanceof Integer ? v.toString() : v instanceof Dir dd ? q(dd.name()) : q(v.toString());
            b.append(k++ == 0 ? "" : ",").append(q(c.getKey())).append(":").append(js);
        }
        return b.append("}}").toString();
    }

    static String mutations(Layout l, ValidationSpec s, int count, long seed) throws Exception {
        Random r = new Random(seed);
        TreeSet<String> items = new TreeSet<>(), recipes = new TreeSet<>();
        for (PlacedEntity e : l.getEntities()) {
            if (e.getItem() != null) items.add(e.getItem());
            if (e.getRecipe() != null) recipes.add(e.getRecipe());
        }
        for (SourceSpec x : s.getSources()) if (!x.getFluid()) items.add(x.getItem());
        List<String> itemList = new ArrayList<>(items), recipeList = new ArrayList<>(recipes);
        StringBuilder b = new StringBuilder("[");
        for (int m = 0; m < count; m++) {
            State st = new State(l, s);
            List<String> ops = new ArrayList<>();
            int n = 1 + r.nextInt(3);
            for (int k = 0; k < n * 3 && ops.size() < n; k++) {
                String op = edit(st, r, itemList, recipeList);
                if (op != null) ops.add(op);
            }
            List<ValidationError> es = ValidatorKt.validate(st.layout(l), st.spec(s));
            b.append(m == 0 ? "" : ",\n").append("{\"ops\":[").append(String.join(",", ops)).append("],\"errors\":").append(errors(es)).append("}");
        }
        return b.append("]").toString();
    }

    static Set<String> inserterNames(Layout l) {
        TreeSet<String> out = new TreeSet<>(INSERTERS);
        for (PlacedEntity e : l.getEntities()) if (e.getKind() == Kind.INSERTER) out.add(e.getName());
        return out;
    }

    /** A kept layout: [withLayout] false for a blueprint's (the Rust version reads the blueprint file itself). */
    static String entry(String kind, Layout l, ValidationSpec s, int mutations, long seed, String extra, boolean withLayout) throws Exception {
        long t0 = System.nanoTime();
        List<ValidationError> es = ValidatorKt.validate(l, s);
        double secs = (System.nanoTime() - t0) / 1e9;
        return "{\"kind\":" + q(kind) + extra + ",\"seconds\":" + secs + ",\n\"layout\":" + (withLayout ? layout(l) : "null") + ",\n\"spec\":" + spec(s, inserterNames(l))
            + ",\n\"errors\":" + errors(es) + ",\n\"mutations\":" + mutations(l, s, mutations, seed) + "}";
    }

    static void write(String dir, String name, String body) throws Exception {
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(dir + "/" + name + ".json.gz")), "UTF-8")) { o.write(body); }
    }

    public static void main(String[] args) throws Exception {
        String dir = args[0];
        Files.createDirectories(Path.of(dir));
        for (int a = 1; a < args.length; a++) {
            String[] p = args[a].split("\\|");
            String name = p[1];
            StringBuilder sb = new StringBuilder("{\"name\":" + q(name) + ",\"kind\":" + q(p[0]));
            if (p[0].equals("trial")) {
                String file = p[2];
                RunConfiguration config0 = RunConfiguration.Companion.parse(Files.readString(Path.of(file)));
                Tuning tuning = Tuning.Companion.defaults().withOverrides(config0.getTuning());
                String dataFile = config0.getData() == null ? "recipes.json" : config0.getData();
                RootData base = LoaderKt.loadRootData(dataFile);
                var pq = QualityKt.withQualityProduction(base, config0);
                RunConfiguration config = pq.getSecond();
                RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(pq.getFirst(), config));
                ProductionPlan plan = PlanKt.buildPlan(data, config, tuning);
                sb.append(",\"file\":").append(q(file)).append(",\"data\":").append(q(dataFile)).append(",\"trials\":[");
                int kept = 0;
                for (String size : p[3].split(",")) for (String seedS : p[4].split(",")) {
                    int n = Integer.parseInt(size);
                    long seed = Long.parseLong(seedS);
                    boolean lattice = config.getPower().getMode().equals("lattice");
                    boolean beaconLattice = config.getBeacons() != null && "lattice".equals(config.getBeacons().getMode());
                    TrialResult r = TrialKt.runTrial(data, plan, config, tuning, n, n, seed, null, null, Long.MAX_VALUE, lattice, null, beaconLattice);
                    System.err.println(name + " " + n + " seed " + seed + ": " + r.getStage() + " " + r.getErrors().size() + " errors");
                    if (r.getLayout() == null || r.getPlacement() == null) continue;
                    Layout l = r.getLayout();
                    Set<Tile> outside = new LinkedHashSet<>();
                    for (PlacedEntity e : l.getEntities()) for (Tile t : e.getRect().tiles()) if (t.getX() < 0 || t.getY() < 0 || t.getX() >= n || t.getY() >= n) outside.add(t);
                    for (SourceSpec x : r.getSources()) outside.add(x.getTile());
                    outside.addAll(r.getHeatPorts());
                    List<SourceSpec> sources = config.getTestMode() ? List.of() : r.getSources();
                    ValidationSpec s = TrialKt.validationSpec(data, plan, config, r.getPlacement(), sources, !config.getPower().getMode().equals("none"), outside, r.getOutputs());
                    if (!config.getHeat().getMode().equals("off")) s = (ValidationSpec) copyWith(s, Map.of("heat", new HeatSpec(new LinkedHashSet<>(r.getHeatPorts()), config.getHeat().getPoles())));
                    sb.append(kept++ == 0 ? "" : ",\n").append(entry("trial", l, s, 40, seed * 7919 + n, ",\"size\":" + n + ",\"seed\":" + seed + ",\"stage\":" + q(r.getStage()), true));
                }
                sb.append("]}\n");
            } else {
                String dataFile = p[2], file = p[3];
                int count = Integer.parseInt(p[4]);
                RootData data = LoaderKt.loadRootData(dataFile);
                String text = Files.readString(Path.of(file)).trim();
                Blueprint bp = file.endsWith(".json")
                    ? BlueprintKt.getBlueprintJson().decodeFromString(BlueprintRoot.Companion.serializer(), text).getBlueprint()
                    : BlueprintKt.decodeBlueprint(text);
                Layout l0 = BlueprintKt.toLayout(bp, 1, 1);
                int w = 1, h = 1;
                for (PlacedEntity e : l0.getEntities()) { w = Math.max(w, e.getX() + e.getW()); h = Math.max(h, e.getY() + e.getH()); }
                Layout l = new Layout(w, h, l0.getEntities(), l0.getWires(), l0.getLabel(), l0.getTiles(), l0.getCircuitWires());
                Set<Tile> outside = new LinkedHashSet<>();
                for (PlacedEntity e : l.getEntities()) for (Tile t : e.getRect().tiles()) if (t.getX() < 0 || t.getY() < 0 || t.getX() >= w || t.getY() >= h) outside.add(t);
                ValidationSpec s0 = new ValidationSpec();
                String fluidMode = p.length > 5 ? p[5] : s0.getFluidMode();
                ValidationSpec s = (ValidationSpec) copyWith(s0, Map.of("outsideAllowed", outside, "recipeInfo", ValidatorKt.recipeInfoFrom(data), "checkRates", false,
                    "fluidMode", fluidMode));
                sb.append(",\"file\":").append(q(file)).append(",\"data\":").append(q(dataFile)).append(",\"trials\":[")
                    .append(entry("bp", l, s, count, file.hashCode(), ",\"w\":" + w + ",\"h\":" + h, false)).append("]}\n");
                System.err.println(name + ": " + l.getEntities().size() + " entities");
            }
            write(dir, name, sb.toString());
        }
    }
}
