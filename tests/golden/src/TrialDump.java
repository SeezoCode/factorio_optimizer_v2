// Dumps every stage of the Kotlin version's trials (search/Trial.kt runTrial) for the Rust port's parity tests
// (crates/fo-core/tests/trial_parity.rs): the placement where annealing starts and after each anneal, every routing
// run, ports, port ends, controls, harness, beacons, drains, heat, poles, the layout and its errors, and the trial's
// result. Run: tests/golden/make.sh (needs the trace hook search/TrialTrace.kt: build/libs first on the class path).
// Args: output directory, then cases <name>|<job file>|<sizes, comma-separated>|<seeds, comma-separated>. One file per
// case: <output directory>/<name>.json.gz, with the plan (plan.json format) the trials ran on.
// The router's endgame runs untimed (TrialTrace.untimed): its rounds alone bound it, so runs repeat exactly.
import config.*;
import data.*;
import geom.*;
import plan.*;
import search.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

public class TrialDump {
    static String q(String s) {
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

    /** Types never written out (inputs the test has already, or too big). */
    static final Set<String> SKIP = Set.of("ProductionPlan", "RootData", "RunConfiguration", "Tuning", "RouteProblem", "PlaceModel", "File");

    /**
     * Any value as JSON: maps as {"$map": [[key, value], ...]} and collections as lists, both in iteration order;
     * objects as their fields (with "$type"); Kotlin functions as "<fn>"; tiles as [x, y].
     */
    static void json(StringBuilder b, Object o, IdentityHashMap<Object, Boolean> open, int depth) throws Exception {
        if (o == null) { b.append("null"); return; }
        if (o instanceof String s) { b.append(q(s)); return; }
        if (o instanceof Boolean || o instanceof Integer || o instanceof Long || o instanceof Short || o instanceof Byte) { b.append(o); return; }
        if (o instanceof Double x) { b.append(d(x)); return; }
        if (o instanceof Float x) { b.append(d(x.doubleValue())); return; }
        if (o instanceof Character c) { b.append(q(c.toString())); return; }
        if (o instanceof Enum<?> e) { b.append(q(e.name())); return; }
        if (o instanceof Tile t) { b.append("[").append(t.getX()).append(",").append(t.getY()).append("]"); return; }
        if (o instanceof kotlin.Function<?>) { b.append("\"<fn>\""); return; }
        if (depth > 40) throw new IllegalStateException("too deep at " + o.getClass());
        if (open.containsKey(o)) throw new IllegalStateException("cycle at " + o.getClass());
        Class<?> c = o.getClass();
        if (SKIP.contains(c.getSimpleName())) { b.append("\"<").append(c.getSimpleName()).append(">\""); return; }
        open.put(o, true);
        if (o instanceof Map<?, ?> m) {
            b.append("{\"$map\":[");
            int i = 0;
            for (var e : m.entrySet()) {
                b.append(i++ == 0 ? "[" : ",[");
                json(b, e.getKey(), open, depth + 1);
                b.append(",");
                json(b, e.getValue(), open, depth + 1);
                b.append("]");
            }
            b.append("]}");
        } else if (o instanceof Iterable<?> it) {
            b.append("[");
            int i = 0;
            for (Object x : it) { if (i++ > 0) b.append(","); json(b, x, open, depth + 1); }
            b.append("]");
        } else if (c.isArray()) {
            b.append("[");
            int n = Array.getLength(o);
            for (int i = 0; i < n; i++) { if (i > 0) b.append(","); json(b, Array.get(o, i), open, depth + 1); }
            b.append("]");
        } else {
            b.append("{\"$type\":").append(q(c.getSimpleName()));
            for (Class<?> k = c; k != null && k != Object.class; k = k.getSuperclass()) {
                for (Field f : k.getDeclaredFields()) {
                    if (Modifier.isStatic(f.getModifiers()) || f.isSynthetic()) continue;
                    // Wall-clock times differ from run to run.
                    if (f.getName().equals("millis")) continue;
                    f.setAccessible(true);
                    b.append(",").append(q(f.getName())).append(":");
                    json(b, f.get(o), open, depth + 1);
                }
            }
            b.append("}");
        }
        open.remove(o);
    }

    static String json(Object o) throws Exception {
        StringBuilder b = new StringBuilder();
        json(b, o, new IdentityHashMap<>(), 0);
        return b.toString();
    }

    public static void main(String[] args) throws Exception {
        String dir = args[0];
        Files.createDirectories(Path.of(dir));
        TrialTrace.untimed = true;
        for (int a = 1; a < args.length; a++) {
            String[] p = args[a].split("\\|");
            String name = p[0], file = p[1];
            RunConfiguration config0 = RunConfiguration.Companion.parse(Files.readString(Path.of(file)));
            Tuning tuning = Tuning.Companion.defaults().withOverrides(config0.getTuning());
            String dataFile = config0.getData() == null ? "recipes.json" : config0.getData();
            RootData base = LoaderKt.loadRootData(dataFile);
            var pq = QualityKt.withQualityProduction(base, config0);
            RunConfiguration config = pq.getSecond();
            RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(pq.getFirst(), config));
            ProductionPlan plan = PlanKt.buildPlan(data, config, tuning);
            StringBuilder sb = new StringBuilder("{\"name\":" + q(name) + ",\"file\":" + q(file) + ",\"data\":" + q(dataFile)
                + ",\n\"plan\":" + plan.toJson() + ",\n\"trials\":[");
            int k = 0;
            for (String size : p[2].split(",")) for (String seedS : p[3].split(",")) {
                int n = Integer.parseInt(size);
                long seed = Long.parseLong(seedS);
                List<String> events = new ArrayList<>();
                TrialTrace.sink = (stage, value) -> {
                    try { events.add("[" + q(stage) + "," + json(value) + "]"); }
                    catch (Exception e) { throw new RuntimeException(stage + ": " + e, e); }
                    return kotlin.Unit.INSTANCE;
                };
                boolean lattice = config.getPower().getMode().equals("lattice");
                boolean beaconLattice = config.getBeacons() != null && "lattice".equals(config.getBeacons().getMode());
                long t0 = System.nanoTime();
                TrialResult r = TrialKt.runTrial(data, plan, config, tuning, n, n, seed, null, null, Long.MAX_VALUE, lattice, null, beaconLattice);
                double secs = (System.nanoTime() - t0) / 1e9;
                TrialTrace.sink = null;
                System.err.println(name + " " + n + " seed " + seed + ": " + r.getStage() + ", " + events.size() + " events, " + String.format("%.1f", secs) + "s");
                StringBuilder res = new StringBuilder("{\"success\":" + r.getSuccess() + ",\"stage\":" + q(r.getStage()) + ",\"score\":" + d(r.getScore())
                    + ",\"anneal_t0\":" + d(r.getAnnealT0()) + ",\"layout\":" + json(r.getLayout()) + ",\"placement\":" + json(r.getPlacement())
                    + ",\"errors\":" + json(r.getErrors()) + ",\"notes\":" + json(r.getNotes()) + ",\"sources\":" + json(r.getSources())
                    + ",\"outputs\":" + json(r.getOutputs()) + ",\"summary\":" + json(r.getSummary()) + ",\"heat_ports\":" + json(r.getHeatPorts()) + "}");
                sb.append(k++ == 0 ? "" : ",\n").append("{\"size\":").append(n).append(",\"seed\":").append(seed).append(",\"seconds\":").append(secs)
                    .append(",\n\"events\":[\n").append(String.join(",\n", events)).append("],\n\"result\":").append(res).append("}");
            }
            sb.append("]}\n");
            try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(dir + "/" + name + ".json.gz")), "UTF-8")) { o.write(sb.toString()); }
        }
    }
}
