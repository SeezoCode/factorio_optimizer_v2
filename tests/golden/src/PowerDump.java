// Calls of the Kotlin version's power functions (src/main/kotlin/power) for the Rust port's parity tests
// (crates/fo-core/tests/power_parity.rs), beyond what the trials themselves call: from every attempt of every trial in
// tests/golden/trials (TrialDump.java), the stage inputs with other poles, rings, heat ports, heat seeds, beacon needs,
// lanes and robot chests; from every finished trial layout its test copy, overflow valves, seed requests and farm
// modules; the cases of the Kotlin unit tests (TestCopyTest, PowerLargeTest, FloorplanTest's roboports,
// ExportedDataTest's local sink valves) with variations; and Pyanodon farms. Each case is written with its arguments,
// so the Rust test calls the same function on the same input and compares the result exactly.
// Run: tests/golden/make.sh (repository root, after the trials: it reads them), or
//   java -cp 'build/install/factorio_optimizer_v2/lib/*' tests/golden/src/PowerDump.java tests/golden/trials \
//     tests/golden/power.json.gz
// Output: {"groups": [{"name", "job" (the job's JSON text), "data", "plan", "lists" (entity lists, cases refer to them
// by index), "cases": [{"fn", "args", "result"}]}]}; values as TrialDump writes them.
import com.google.gson.*;
import config.*;
import data.*;
import geom.*;
import plan.*;
import power.*;
import validate.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

public class PowerDump {
    // ---- JSON out, as TrialDump writes it ----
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
    static final Set<String> SKIP = Set.of("ProductionPlan", "RootData", "RunConfiguration", "Tuning");

    static void json(StringBuilder b, Object o, int depth) throws Exception {
        if (o == null) { b.append("null"); return; }
        if (o instanceof String s) { b.append(q(s)); return; }
        if (o instanceof Boolean || o instanceof Integer || o instanceof Long) { b.append(o); return; }
        if (o instanceof Double x) { b.append(d(x)); return; }
        if (o instanceof Enum<?> e) { b.append(q(e.name())); return; }
        if (o instanceof Tile t) { b.append("[").append(t.getX()).append(",").append(t.getY()).append("]"); return; }
        if (depth > 40) throw new IllegalStateException("too deep at " + o.getClass());
        Class<?> c = o.getClass();
        if (SKIP.contains(c.getSimpleName())) { b.append("\"<").append(c.getSimpleName()).append(">\""); return; }
        if (o instanceof Map<?, ?> m) {
            b.append("{\"$map\":[");
            int i = 0;
            for (var e : m.entrySet()) {
                b.append(i++ == 0 ? "[" : ",[");
                json(b, e.getKey(), depth + 1);
                b.append(",");
                json(b, e.getValue(), depth + 1);
                b.append("]");
            }
            b.append("]}");
        } else if (o instanceof Iterable<?> it) {
            b.append("[");
            int i = 0;
            for (Object x : it) { if (i++ > 0) b.append(","); json(b, x, depth + 1); }
            b.append("]");
        } else {
            b.append("{\"$type\":").append(q(c.getSimpleName()));
            for (Class<?> k = c; k != null && k != Object.class; k = k.getSuperclass()) {
                for (Field f : k.getDeclaredFields()) {
                    if (Modifier.isStatic(f.getModifiers()) || f.isSynthetic()) continue;
                    f.setAccessible(true);
                    b.append(",").append(q(f.getName())).append(":");
                    json(b, f.get(o), depth + 1);
                }
            }
            b.append("}");
        }
    }
    static String json(Object o) {
        try { StringBuilder b = new StringBuilder(); json(b, o, 0); return b.toString(); }
        catch (Exception e) { throw new RuntimeException(e); }
    }

    // ---- JSON in (TrialDump's format) ----
    static String str(JsonObject o, String k) { JsonElement e = o.get(k); return e == null || e.isJsonNull() ? null : e.getAsString(); }
    static Integer intOrNull(JsonObject o, String k) { JsonElement e = o.get(k); return e == null || e.isJsonNull() ? null : e.getAsInt(); }
    static Double dblOrNull(JsonObject o, String k) { JsonElement e = o.get(k); return e == null || e.isJsonNull() ? null : e.getAsDouble(); }
    static List<String> strList(JsonElement e) {
        if (e == null || e.isJsonNull()) return null;
        List<String> out = new ArrayList<>();
        for (JsonElement x : e.getAsJsonArray()) out.add(x.getAsString());
        return out;
    }
    static CircuitCondition cond(JsonElement e) {
        if (e == null || e.isJsonNull()) return null;
        JsonObject o = e.getAsJsonObject();
        return new CircuitCondition(o.get("signal").getAsString(), o.get("comparator").getAsString(), o.get("constant").getAsInt(), o.get("fluid").getAsBoolean());
    }
    static Tile tile(JsonElement e) { JsonArray a = e.getAsJsonArray(); return new Tile(a.get(0).getAsInt(), a.get(1).getAsInt()); }
    static List<Tile> tiles(JsonElement e) {
        List<Tile> out = new ArrayList<>();
        for (JsonElement x : e.getAsJsonArray()) out.add(tile(x));
        return out;
    }
    static PlacedEntity ent(JsonElement e) {
        JsonObject o = e.getAsJsonObject();
        List<kotlin.Triple<String, Integer, Integer>> seeds = null;
        if (o.get("seeds") != null && !o.get("seeds").isJsonNull()) {
            seeds = new ArrayList<>();
            for (JsonElement s : o.get("seeds").getAsJsonArray()) {
                JsonObject t = s.getAsJsonObject();
                seeds.add(new kotlin.Triple<>(t.get("first").getAsString(), t.get("second").getAsInt(), t.get("third").getAsInt()));
            }
        }
        return new PlacedEntity(o.get("name").getAsString(), Kind.valueOf(o.get("kind").getAsString()), o.get("x").getAsInt(), o.get("y").getAsInt(),
            Dir.valueOf(o.get("dir").getAsString()), str(o, "recipe"), str(o, "item"), str(o, "fluid"), intOrNull(o, "net"),
            o.get("mirror").getAsBoolean(), o.get("drain").getAsBoolean(), o.get("w").getAsInt(), o.get("h").getAsInt(), cond(o.get("circuit")),
            strList(o.get("modules")), strList(o.get("blacklist")), strList(o.get("whitelist")), seeds, dblOrNull(o, "keepAtMost"),
            o.get("readBelt").getAsBoolean(), o.get("readContents").getAsBoolean(), intOrNull(o, "request"), intOrNull(o, "bar"), cond(o.get("logistic")));
    }
    static List<PlacedEntity> ents(JsonElement e) {
        List<PlacedEntity> out = new ArrayList<>();
        for (JsonElement x : e.getAsJsonArray()) out.add(ent(x));
        return out;
    }
    static SourceSpec source(JsonElement e) {
        JsonObject o = e.getAsJsonObject();
        return new SourceSpec(tile(o.get("tile")), o.get("item").getAsString(), o.get("rate").getAsDouble(), o.get("fluid").getAsBoolean(),
            o.get("lane").getAsInt(), o.get("port").getAsInt(), o.get("requester").getAsBoolean());
    }
    static OutputSpec output(JsonElement e) {
        JsonObject o = e.getAsJsonObject();
        return new OutputSpec(tile(o.get("tile")), o.get("item").getAsString(), o.get("rate").getAsDouble(), o.get("fluid").getAsBoolean(),
            o.get("port").getAsInt(), o.get("local").getAsBoolean(), o.get("sink").isJsonNull() ? null : tile(o.get("sink")), o.get("bot").getAsBoolean());
    }
    static List<SourceSpec> sources(JsonElement e) { List<SourceSpec> out = new ArrayList<>(); for (JsonElement x : e.getAsJsonArray()) out.add(source(x)); return out; }
    static List<OutputSpec> outputs(JsonElement e) { List<OutputSpec> out = new ArrayList<>(); for (JsonElement x : e.getAsJsonArray()) out.add(output(x)); return out; }
    static Layout layout(JsonObject o) {
        List<kotlin.Pair<Integer, Integer>> wires = new ArrayList<>();
        for (JsonElement p : o.get("wires").getAsJsonArray()) wires.add(new kotlin.Pair<>(p.getAsJsonObject().get("first").getAsInt(), p.getAsJsonObject().get("second").getAsInt()));
        List<kotlin.Triple<Integer, Integer, Integer>> cw = new ArrayList<>();
        for (JsonElement p : o.get("circuitWires").getAsJsonArray()) {
            JsonObject t = p.getAsJsonObject();
            cw.add(new kotlin.Triple<>(t.get("first").getAsInt(), t.get("second").getAsInt(), t.get("third").getAsInt()));
        }
        List<GroundTile> ground = new ArrayList<>();
        for (JsonElement p : o.get("tiles").getAsJsonArray()) {
            JsonObject t = p.getAsJsonObject();
            ground.add(new GroundTile(t.get("name").getAsString(), t.get("x").getAsInt(), t.get("y").getAsInt()));
        }
        return new Layout(o.get("w").getAsInt(), o.get("h").getAsInt(), ents(o.get("entities")), wires, o.get("label").getAsString(), ground, cw);
    }

    // ---- the group being written ----
    static StringBuilder lists, cases;
    static Map<String, Integer> listIds;
    static int nCases;

    static int list(List<PlacedEntity> es) {
        String j = json(es);
        Integer id = listIds.get(j);
        if (id != null) return id;
        id = listIds.size();
        listIds.put(j, id);
        lists.append(id == 0 ? "\n" : ",\n").append(j);
        return id;
    }
    /** A layout (argument or result): its entities by list. */
    static String layoutArg(Layout l) {
        return "{\"w\":" + l.getW() + ",\"h\":" + l.getH() + ",\"entities\":" + list(l.getEntities()) + ",\"wires\":" + json(l.getWires())
            + ",\"label\":" + q(l.getLabel()) + ",\"tiles\":" + json(l.getTiles()) + ",\"circuitWires\":" + json(l.getCircuitWires()) + "}";
    }
    static void emit(String fn, String args, Object result) { emitRaw(fn, args, json(result)); }
    /** A case whose result is JSON already (entity lists by index). */
    static void emitRaw(String fn, String args, String result) {
        cases.append(nCases++ == 0 ? "\n" : ",\n").append("{\"fn\":").append(q(fn)).append(",\"args\":").append(args).append(",\"result\":").append(result).append("}");
    }
    static void startGroup(StringBuilder out, boolean first, String name, String job, String data, String planJson) {
        if (!first) out.append(",\n");
        out.append("{\"name\":").append(q(name)).append(",\"job\":").append(q(job)).append(",\"data\":").append(q(data)).append(",\"plan\":").append(planJson == null ? "null" : planJson);
        lists = new StringBuilder(); cases = new StringBuilder(); listIds = new HashMap<>(); nCases = 0;
    }
    static void endGroup(StringBuilder out) {
        out.append(",\n\"lists\":[").append(lists).append("],\n\"cases\":[").append(cases).append("]}");
    }

    static final String[] POLES = {"small-electric-pole", "medium-electric-pole", "big-electric-pole", "substation"};

    static List<Tile> heatPorts(String edge, int w, int h) {
        List<String> sides = edge.equals("any") ? List.of("north", "east", "south", "west") : List.of(edge);
        List<Tile> out = new ArrayList<>();
        for (String s : sides) {
            switch (s) {
                case "north" -> { for (int x = 0; x < w; x++) out.add(new Tile(x, -1)); }
                case "south" -> { for (int x = 0; x < w; x++) out.add(new Tile(x, h)); }
                case "west" -> { for (int y = 0; y < h; y++) out.add(new Tile(-1, y)); }
                default -> { for (int y = 0; y < h; y++) out.add(new Tile(w, y)); }
            }
        }
        return out;
    }

    static void poles(List<PlacedEntity> es, int w, int h, boolean ring, List<Tile> extra, Set<Tile> minus, String pole) {
        List<Tile> cands = new ArrayList<>();
        for (Tile t : PowerKt.poleCandidates(w, h, ring, extra)) if (!minus.contains(t)) cands.add(t);
        emit("placePoles", "{\"entities\":" + list(es) + ",\"cands\":{\"w\":" + w + ",\"h\":" + h + ",\"ring\":" + ring + ",\"extra\":" + json(extra)
            + ",\"minus\":" + json(minus) + "},\"pole\":" + q(pole) + ",\"fixed\":[]}", PowerKt.placePoles(es, cands, pole, List.of()));
    }
    static void latticePoles(List<PlacedEntity> es, int w, int h, String pole) {
        List<Tile> fixed = PowerKt.poleLattice(w, h, pole);
        emit("poleLattice", "{\"w\":" + w + ",\"h\":" + h + ",\"pole\":" + q(pole) + "}", fixed);
        emit("placePoles", "{\"entities\":" + list(es) + ",\"cands\":null,\"pole\":" + q(pole) + ",\"fixed\":" + json(fixed) + "}",
            PowerKt.placePoles(es, List.of(), pole, fixed));
    }
    static void heat(List<PlacedEntity> es, int w, int h, List<Tile> ports, boolean poles, boolean ring, int maxPorts, Set<Tile> seeds) {
        emitRaw("placeHeatPipes", "{\"entities\":" + list(es) + ",\"w\":" + w + ",\"h\":" + h + ",\"ports\":" + json(ports) + ",\"poles\":" + poles
            + ",\"ring\":" + ring + ",\"maxPorts\":" + maxPorts + ",\"seeds\":" + json(seeds) + "}", heatResult(HeatKt.placeHeatPipes(es, w, h, ports, poles, ring, maxPorts, seeds)));
    }
    static String heatResult(HeatResult r) {
        return "{\"ok\":" + r.getOk() + ",\"entities\":" + list(r.getEntities()) + ",\"pipes\":" + json(r.getPipes()) + ",\"ports\":" + json(r.getPorts())
            + ",\"cold\":" + json(r.getCold()) + "}";
    }
    static void harness(List<SourceSpec> s, List<PlacedEntity> es, int w, int h, RunConfiguration config, List<OutputSpec> o) {
        emit("buildHarness", "{\"sources\":" + json(s) + ",\"entities\":" + list(es) + ",\"w\":" + w + ",\"h\":" + h + ",\"outputs\":" + json(o) + "}",
            HarnessKt.buildHarness(s, es, w, h, config, o));
    }
    static void testCopy(Layout l, List<SourceSpec> s, List<OutputSpec> o, RunConfiguration config) {
        TestCopy tc = HarnessKt.testCopy(l, s, o, config);
        emitRaw("testCopy", "{\"layout\":" + layoutArg(l) + ",\"sources\":" + json(s) + ",\"outputs\":" + json(o) + "}",
            "{\"layout\":" + layoutArg(tc.getLayout()) + ",\"warnings\":" + json(tc.getWarnings()) + "}");
    }
    static Layout valves(Layout l, List<OutputSpec> o, boolean byproducts, Set<String> targets) {
        Layout r = HarnessKt.withOverflowValves(l, o, byproducts, targets);
        emitRaw("withOverflowValves", "{\"layout\":" + layoutArg(l) + ",\"outputs\":" + json(o) + ",\"byproducts\":" + byproducts + ",\"targets\":" + json(targets) + "}", layoutArg(r));
        return r;
    }
    static void roboports(List<PlacedEntity> es, List<Tile> chests, int w, int h, Set<Tile> taken) {
        emit("placeRoboports", "{\"entities\":" + list(es) + ",\"chests\":" + json(chests) + ",\"w\":" + w + ",\"h\":" + h + ",\"taken\":" + json(taken) + "}",
            RoboportsKt.placeRoboports(es, chests, w, h, taken));
    }
    static void beacons(List<PlacedEntity> es, BeaconSpec spec, Map<Tile, Integer> needs, List<Tile> lattice, int w, int h, Set<Tile> keepFree) {
        emit("placeBeacons", "{\"entities\":" + list(es) + ",\"spec\":" + json(spec) + ",\"needs\":" + json(needs) + ",\"lattice\":" + json(lattice)
            + ",\"w\":" + w + ",\"h\":" + h + ",\"keepFree\":" + json(keepFree) + "}", BeaconsKt.placeBeacons(es, spec, needs, lattice, w, h, keepFree));
    }

    static <T> List<T> cat(List<? extends T> a, List<? extends T> b) { List<T> out = new ArrayList<>(a); out.addAll(b); return out; }

    /** Cases from one attempt of a trial: its stage inputs as the Kotlin trial had them, and variations. */
    static void attemptCases(RunConfiguration config, int w, int h, JsonObject ends, List<PlacedEntity> ctl, JsonObject harness,
                             List<PlacedEntity> beaconsE, List<PlacedEntity> drains, JsonObject heat0, List<PlacedEntity> polesE) {
        List<SourceSpec> srcs = sources(ends.get("sources"));
        List<OutputSpec> outs = outputs(ends.get("outputs"));
        List<PlacedEntity> hz = harness == null ? List.of() : ents(harness.get("entities"));
        List<PlacedEntity> built = cat(cat(cat(ctl, hz), beaconsE), drains);
        List<PlacedEntity> heated = heat0 == null ? built : cat(ents(heat0.get("entities")), ents(heat0.get("pipes")));
        List<PlacedEntity> all = cat(heated, polesE);
        Set<Tile> reserved = new LinkedHashSet<>();
        for (Rect r : RunConfigurationKt.reservedRects(config, w, h)) reserved.addAll(r.tiles());
        // Harness: as the trial (test mode or not), and with lanes and requesters.
        harness(srcs, ctl, w, h, config, outs);
        List<SourceSpec> laned = new ArrayList<>();
        for (int i = 0; i < srcs.size(); i++) {
            SourceSpec s = srcs.get(i);
            laned.add(new SourceSpec(s.getTile(), s.getItem(), i % 4 == 3 ? 0.0 : s.getRate(), s.getFluid(), (i % 3) - 1, s.getPort(), i % 5 == 4));
        }
        harness(laned, ctl, w, h, config, outs);
        // Poles: other poles, no ring, the lattice.
        Set<Tile> outside = new LinkedHashSet<>();
        if (harness != null) outside.addAll(tiles(harness.get("tiles")));
        outside.addAll(tiles(ends.get("outside")));
        List<Tile> extra = new ArrayList<>();
        for (Tile t : outside) for (int dy = -2; dy <= 2; dy++) for (int dx = -2; dx <= 2; dx++) extra.add(new Tile(t.getX() + dx, t.getY() + dy));
        for (String p : POLES) poles(heated, w, h, true, extra, reserved, p);
        poles(heated, w, h, false, List.of(), Set.of(), "medium-electric-pole");
        latticePoles(heated, w, h, "medium-electric-pole");
        latticePoles(heated, w, h, "substation");
        // Heat: one port, the west side without the ring, lattice rows with two ports, poles heated too.
        heat(built, w, h, heatPorts("any", w, h), false, true, 1, Set.of());
        heat(built, w, h, heatPorts("west", w, h), false, false, 4, Set.of());
        Set<Tile> rows = new LinkedHashSet<>();
        for (int y = 6; y < h - 1; y += 7) for (int x = 0; x < w; x++) rows.add(new Tile(x, y));
        heat(built, w, h, heatPorts("any", w, h), false, true, 2, rows);
        heat(all, w, h, heatPorts("any", w, h), true, true, 4, Set.of());
        heat(all, w, h, heatPorts("south", w, h), true, true, 1, rows);
        // Beacons: a beacon of two speed modules, machines needing 0, 1 or 2 of them, with and without lattice spots.
        BeaconSpec spec = new BeaconSpec("beacon", 3, 3, 1.5, 2, List.of("speed-module-3", "speed-module-3"));
        Map<Tile, Integer> needs = new LinkedHashMap<>();
        List<Rect> rects = new ArrayList<>();
        int i = 0;
        for (PlacedEntity e : ctl) if (e.getKind() == Kind.MACHINE) { needs.put(e.getTile(), (i++ % 3)); rects.add(e.getRect()); }
        List<Tile> spots = new ArrayList<>();
        for (int y = 1; y + 3 < h; y += 8) for (int x = 1; x + 3 < w; x += 4) spots.add(new Tile(x, y));
        List<PlacedEntity> forBeacons = cat(ctl, hz);
        beacons(forBeacons, spec, needs, List.of(), w, h, reserved);
        beacons(forBeacons, spec, needs, spots, w, h, reserved);
        emit("pickBeaconSpots", "{\"spec\":" + json(spec) + ",\"needs\":" + json(needs) + ",\"rects\":" + json(rects) + ",\"spots\":" + json(spots) + "}",
            BeaconsKt.pickBeaconSpots(spec, needs, rects, spots));
        // Roboports over the port tiles: in the box, and in a box with room around it.
        List<Tile> chests = new ArrayList<>();
        for (SourceSpec s : srcs) chests.add(s.getTile());
        for (OutputSpec o : outs) chests.add(o.getTile());
        roboports(all, chests, w, h, Set.of());
        roboports(all, chests, w + 40, h + 30, reserved);
    }

    /** Cases from a finished trial layout: its test copy, valves, seed requests and farm modules. */
    static void layoutCases(RunConfiguration config, RootData data, ProductionPlan plan, JsonObject result) {
        Layout l = layout(result.get("layout").getAsJsonObject());
        List<SourceSpec> srcs = sources(result.get("sources"));
        List<OutputSpec> outs = outputs(result.get("outputs"));
        testCopy(l, srcs, outs, config);
        Set<String> targets = new LinkedHashSet<>();
        for (ConfigTarget t : config.getTargets()) targets.add(t.getName());
        // Every other fluid output an overflow (0/s), the by-products too; then the test copy of that.
        List<OutputSpec> over = new ArrayList<>();
        int i = 0;
        for (OutputSpec o : outs) over.add(o.getFluid() && i++ % 2 == 0 ? new OutputSpec(o.getTile(), o.getItem(), 0.0, true, o.getPort(), o.getLocal(), o.getSink(), o.getBot()) : o);
        Layout v = valves(l, over, true, targets);
        testCopy(v, srcs, over, config);
        valves(l, outs, false, targets);
        // Seed requests of every machine's first and last solid ingredients, every other one a carrier.
        List<String> seeds = new ArrayList<>();
        for (PlacedEntity e : l.getEntities()) {
            if (e.getKind() != Kind.MACHINE || e.getRecipe() == null) continue;
            Recipe r = data.getRecipes().get(e.getRecipe());
            if (r == null) continue;
            for (Ingredient ing : r.getIngredients()) if (!seeds.contains(ing.getName())) seeds.add(ing.getName());
        }
        seeds.add("no-such-item");
        Set<String> carriers = new LinkedHashSet<>();
        for (int k = 0; k < seeds.size(); k += 2) carriers.add(seeds.get(k));
        emitRaw("withSeedRequests", "{\"layout\":" + layoutArg(l) + ",\"seeds\":" + json(seeds) + ",\"carriers\":" + json(carriers) + "}",
            layoutArg(HarnessKt.withSeedRequests(l, seeds, data, carriers)));
        emitRaw("withFarmModules", "{\"layout\":" + layoutArg(l) + "}", layoutArg(HarnessKt.withFarmModules(l, data, config)));
        emit("beaconNeeds", "{\"placed\":" + placedArg(result.get("placement")) + "}", BeaconsKt.beaconNeeds(plan, placed(result.get("placement"))));
    }

    static Map<Integer, Tile> placed(JsonElement p) {
        Map<Integer, Tile> out = new LinkedHashMap<>();
        if (p == null || p.isJsonNull()) return out;
        for (JsonElement m : p.getAsJsonObject().get("machines").getAsJsonArray()) {
            JsonObject o = m.getAsJsonObject();
            out.put(o.get("id").getAsInt(), new Tile(o.get("x").getAsInt(), o.get("y").getAsInt()));
        }
        return out;
    }
    static String placedArg(JsonElement p) { return json(placed(p)); }

    static void trialFile(StringBuilder out, boolean first, Path file) throws Exception {
        JsonObject g;
        try (var in = new InputStreamReader(new GZIPInputStream(new FileInputStream(file.toFile())), "UTF-8")) { g = JsonParser.parseReader(in).getAsJsonObject(); }
        String name = g.get("name").getAsString(), jobFile = g.get("file").getAsString(), dataFile = g.get("data").getAsString();
        String job = Files.readString(Path.of(jobFile));
        RunConfiguration config0 = RunConfiguration.Companion.parse(job);
        RootData base = LoaderKt.loadRootData(dataFile);
        var pq = QualityKt.withQualityProduction(base, config0);
        RunConfiguration config = pq.getSecond();
        RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(pq.getFirst(), config));
        String planJson = g.get("plan").toString();
        ProductionPlan plan = RunConfigurationKt.getStrictJson().decodeFromString(ProductionPlan.Companion.serializer(), planJson);
        startGroup(out, first, name, job, dataFile, planJson);
        BeaconSpec bspec = ModulesKt.beaconSpec(data, config);
        for (JsonElement te : g.get("trials").getAsJsonArray()) {
            JsonObject t = te.getAsJsonObject();
            int w = 0, h = 0;
            JsonObject ends = null, harness = null, heat0 = null;
            List<PlacedEntity> ctl = List.of(), beaconsE = List.of(), drains = List.of();
            JsonArray statics = null;
            for (JsonElement ev : t.get("events").getAsJsonArray()) {
                String stage = ev.getAsJsonArray().get(0).getAsString();
                JsonElement v = ev.getAsJsonArray().get(1);
                switch (stage) {
                    case "model" -> {
                        JsonArray m = v.getAsJsonArray();
                        w = m.get(0).getAsInt(); h = m.get(1).getAsInt(); statics = m.get(3).getAsJsonArray();
                        // The beacon lattice at other pitches and counts (empty without beaconed machines).
                        if (bspec != null) {
                            Set<Tile> blocked = new LinkedHashSet<>(tiles(statics));
                            for (int per : new int[] {2, 6}) for (Integer pitch : new Integer[] {null, 9}) {
                                emit("beaconLattice", "{\"w\":" + w + ",\"h\":" + h + ",\"spec\":" + json(bspec) + ",\"perMachine\":" + per + ",\"pitch\":" + pitch
                                    + ",\"blocked\":" + json(blocked) + "}", BeaconsKt.beaconLattice(w, h, bspec, plan, per, pitch, blocked));
                            }
                        }
                        // The heat lattice of this job with other heat settings (the job's text with its "heat" replaced).
                        for (String hc : new String[] {"{\"mode\":\"pipes\",\"lattice\":7}", "{\"mode\":\"off\",\"lattice\":5}", "{\"mode\":\"pipes\",\"lattice\":4}", "{\"mode\":\"pipes\"}"}) {
                            JsonObject jo = JsonParser.parseString(job).getAsJsonObject();
                            jo.add("heat", JsonParser.parseString(hc));
                            String text = jo.toString();
                            emit("heatLatticeTiles", "{\"job\":" + q(text) + ",\"w\":" + w + ",\"h\":" + h + "}", HeatKt.heatLatticeTiles(RunConfiguration.Companion.parse(text), w, h));
                        }
                    }
                    case "ringed" -> { ends = null; harness = null; heat0 = null; ctl = List.of(); beaconsE = List.of(); drains = List.of(); }
                    case "ends" -> ends = v.getAsJsonObject();
                    case "control" -> ctl = ents(v.getAsJsonArray().get(2).getAsJsonObject().get("entities"));
                    case "harness" -> harness = v.isJsonNull() ? null : v.getAsJsonObject();
                    case "beacons" -> beaconsE = v.isJsonNull() ? List.of() : ents(v.getAsJsonObject().get("beacons"));
                    case "drains" -> drains = v.isJsonNull() ? List.of() : ents(v.getAsJsonObject().get("drains"));
                    case "heat0" -> heat0 = v.isJsonNull() ? null : v.getAsJsonObject();
                    case "poles" -> attemptCases(config, w, h, ends, ctl, harness, beaconsE, drains, heat0, ents(v.getAsJsonArray().get(0)));
                    default -> {}
                }
            }
            JsonObject r = t.get("result").getAsJsonObject();
            if (!r.get("layout").isJsonNull()) layoutCases(config, data, plan, r);
        }
        endGroup(out);
        System.err.println(name + ": " + nCases + " cases, " + listIds.size() + " entity lists");
    }

    static PlacedEntity pe(String name, Kind kind, int x, int y, Dir d) {
        var s = PlacedEntity.Companion.defaultSize(name, kind, d);
        return new PlacedEntity(name, kind, x, y, d, null, null, null, null, false, false, s.getFirst(), s.getSecond(), null, null, null, null, null, null, false, false, null, null, null);
    }
    static PlacedEntity withFluid(PlacedEntity e, String fluid) {
        return new PlacedEntity(e.getName(), e.getKind(), e.getX(), e.getY(), e.getDir(), null, null, fluid, null, false, false, e.getW(), e.getH(), null, null, null, null, null, null, false, false, null, null, null);
    }
    static SourceSpec src(Tile t, String item, double rate, boolean fluid, int lane) { return new SourceSpec(t, item, rate, fluid, lane, -1, false); }
    static OutputSpec outp(Tile t, String item, double rate, boolean fluid, boolean local, Tile sink) { return new OutputSpec(t, item, rate, fluid, -1, local, sink, false); }
    static Layout lay(int w, int h, List<PlacedEntity> es) { return new Layout(w, h, es, List.of(), "factorio-optimizer layout", List.of(), List.of()); }

    /** The Kotlin unit tests' cases (TestCopyTest, PowerLargeTest, FloorplanTest, ExportedDataTest), with variations. */
    static void unitCases(StringBuilder out, String jobFile) throws Exception {
        String job = Files.readString(Path.of(jobFile));
        LoaderKt.loadRootData("recipes.json");
        RunConfiguration config = RunConfiguration.Companion.parse(job);
        startGroup(out, false, "unit", job, "recipes.json", null);
        String ptg = GameConstants.PIPE_TO_GROUND, pipe = GameConstants.PIPE;
        // TestCopyTest.
        PlacedEntity water = withFluid(pe(ptg, Kind.PIPE_UG, 8, 0, Dir.N), "water"), acid = withFluid(pe(ptg, Kind.PIPE_UG, 0, 8, Dir.S), "sulfuric-acid");
        testCopy(lay(9, 9, List.of(water, acid)), List.of(src(water.getTile(), "water", 100.0, true, -1)), List.of(outp(acid.getTile(), "sulfuric-acid", 50.0, true, false, null)), config);
        PlacedEntity waterW = withFluid(pe(ptg, Kind.PIPE_UG, 8, 0, Dir.W), "water");
        testCopy(lay(9, 9, List.of(waterW)), List.of(src(waterW.getTile(), "water", 100.0, true, -1)), List.of(), config);
        PlacedEntity oil = withFluid(pe(ptg, Kind.PIPE_UG, 8, 1, Dir.E), "crude-oil"), water2 = withFluid(pe(pipe, Kind.PIPE, 8, 0, Dir.N), "water");
        testCopy(lay(9, 9, List.of(oil, water2)), List.of(src(oil.getTile(), "crude-oil", 100.0, true, -1), src(water2.getTile(), "water", 100.0, true, -1)), List.of(), config);
        PlacedEntity belt = pe("fast-transport-belt", Kind.BELT, 3, 1, Dir.E), ins = pe("fast-inserter", Kind.INSERTER, 3, 2, Dir.N), chest = pe("steel-chest", Kind.CHEST, 3, 3, Dir.N);
        testCopy(lay(9, 9, List.of(belt, ins, chest)), List.of(), List.of(outp(belt.getTile(), "iron-plate", 0.05, false, true, null)), config);
        PlacedEntity corner = pe("fast-transport-belt", Kind.BELT, 8, 8, Dir.N);
        testCopy(lay(9, 9, List.of(corner)), List.of(src(corner.getTile(), "iron-plate", 10.0, false, -1)), List.of(), config);
        PlacedEntity lane = pe("fast-transport-belt", Kind.BELT, 0, 4, Dir.E), pole = pe("medium-electric-pole", Kind.POLE, 6, 6, Dir.N);
        testCopy(lay(9, 9, List.of(lane, pole)), List.of(src(lane.getTile(), "plastic-bar", 1.5, false, 0)), List.of(), config);
        testCopy(lay(9, 9, List.of(lane, pole)), List.of(src(lane.getTile(), "plastic-bar", 1.5, false, 0), src(lane.getTile(), "copper-cable", 9.0, false, 1)), List.of(), config);
        PlacedEntity oil2 = withFluid(pe(ptg, Kind.PIPE_UG, 0, 4, Dir.W), "crude-oil"), water3 = withFluid(pe(ptg, Kind.PIPE_UG, 0, 5, Dir.W), "water");
        testCopy(lay(9, 9, List.of(oil2, water3)), List.of(src(oil2.getTile(), "crude-oil", 100.0, true, -1), src(water3.getTile(), "water", 100.0, true, -1)), List.of(), config);
        // Every edge, item and fluid ports, inputs and outputs, overflows and primed loops, on a ring of belts and pipes.
        List<PlacedEntity> ring = new ArrayList<>();
        List<SourceSpec> rs = new ArrayList<>();
        List<OutputSpec> ro = new ArrayList<>();
        int n = 12;
        for (int k = 1; k < n - 1; k++) {
            Dir[] ds = {Dir.N, Dir.E, Dir.S, Dir.W};
            Tile[] at = {new Tile(k, 0), new Tile(n - 1, k), new Tile(k, n - 1), new Tile(0, k)};
            for (int s = 0; s < 4; s++) {
                Tile t = at[s];
                Dir od = ds[s];
                switch ((k + s) % 6) {
                    case 0 -> { ring.add(pe("fast-transport-belt", Kind.BELT, t.getX(), t.getY(), od.getOpposite())); rs.add(src(t, "iron-plate", 7.5, false, -1)); }
                    case 1 -> { ring.add(pe("fast-transport-belt", Kind.BELT, t.getX(), t.getY(), od)); ro.add(outp(t, "iron-gear-wheel", 2.0, false, false, null)); }
                    case 2 -> { ring.add(withFluid(pe(pipe, Kind.PIPE, t.getX(), t.getY(), Dir.N), "water")); rs.add(src(t, "water", k % 4 == 0 ? 0.0 : 60.0, true, -1)); }
                    case 3 -> { ring.add(withFluid(pe(ptg, Kind.PIPE_UG, t.getX(), t.getY(), od), "petroleum-gas")); ro.add(outp(t, "petroleum-gas", k % 3 == 0 ? 0.0 : 20.0, true, false, null)); }
                    case 4 -> { ring.add(pe("fast-underground-belt", Kind.UG_OUT, t.getX(), t.getY(), od.getOpposite())); rs.add(src(t, "copper-plate", 0.0, false, -1)); }
                    default -> { }
                }
            }
        }
        Layout rl = lay(n, n, ring);
        testCopy(rl, rs, ro, config);
        harness(rs, ring, n, n, config, ro);
        Layout rv = valves(rl, ro, true, Set.of("iron-gear-wheel"));
        testCopy(rv, rs, ro, config);
        // ExportedDataTest: a local sink's pipe becomes a valve; the test copy holds the port at most half full.
        for (Dir dd : new Dir[] {Dir.N, Dir.E, Dir.S, Dir.W}) {
            Tile t = new Tile(10, 10), a = new Tile(10 + dd.getDx(), 10 + dd.getDy());
            PlacedEntity port = withFluid(pe(pipe, Kind.PIPE, t.getX(), t.getY(), Dir.N), "petroleum-gas");
            PlacedEntity p2 = withFluid(pe(pipe, Kind.PIPE, a.getX(), a.getY(), Dir.N), "petroleum-gas");
            OutputSpec o = outp(t, "petroleum-gas", 0.0, true, true, a);
            Layout bp = valves(lay(30, 30, List.of(port, p2)), List.of(o), false, Set.of());
            testCopy(bp, List.of(), List.of(o), config);
        }
        // PowerLargeTest, smaller: the large path (over 150 000 candidates), a grid of machines; machines in two far
        // corners (bridges); with lattice poles fixed first.
        List<PlacedEntity> grid = new ArrayList<>();
        for (int y = 0; y < 30; y++) for (int x = 0; x < 30; x++) {
            grid.add(pe("assembling-machine-2", Kind.MACHINE, 4 + x * 13, 4 + y * 13, Dir.N));
            grid.add(pe("inserter", Kind.INSERTER, 7 + x * 13, 4 + y * 13, Dir.N));
        }
        poles(grid, 400, 400, false, List.of(), Set.of(), "medium-electric-pole");
        List<PlacedEntity> corners = new ArrayList<>();
        for (int y = 0; y < 4; y++) for (int x = 0; x < 4; x++) {
            corners.add(pe("assembling-machine-2", Kind.MACHINE, 5 + x * 6, 5 + y * 6, Dir.N));
            corners.add(pe("assembling-machine-2", Kind.MACHINE, 360 + x * 6, 370 + y * 6, Dir.N));
            corners.add(pe("inserter", Kind.INSERTER, 380 - x * 9, 20 + y * 7, Dir.E));
        }
        poles(corners, 400, 400, true, List.of(), Set.of(), "medium-electric-pole");
        poles(corners, 400, 400, true, List.of(), Set.of(), "small-electric-pole");
        poles(corners, 400, 400, true, List.of(), Set.of(), "substation");
        List<Tile> fixed = new ArrayList<>();
        for (Tile t : PowerKt.poleLattice(400, 400, "medium-electric-pole")) if (t.getX() < 60 && t.getY() < 60) fixed.add(t);
        List<Tile> cands = PowerKt.poleCandidates(400, 400, false, List.of());
        emit("placePoles", "{\"entities\":" + list(corners) + ",\"cands\":{\"w\":400,\"h\":400,\"ring\":false,\"extra\":[],\"minus\":[]},\"pole\":\"medium-electric-pole\",\"fixed\":" + json(fixed) + "}",
            PowerKt.placePoles(corners, cands, "medium-electric-pole", fixed));
        // The small path's bridges: two groups apart in a box with walls of machines between.
        List<PlacedEntity> apart = new ArrayList<>();
        apart.add(pe("assembling-machine-2", Kind.MACHINE, 1, 1, Dir.N));
        apart.add(pe("assembling-machine-2", Kind.MACHINE, 50, 30, Dir.N));
        apart.add(pe("inserter", Kind.INSERTER, 26, 15, Dir.N));
        for (int y = 0; y < 40; y += 3) apart.add(pe("assembling-machine-2", Kind.MACHINE, 20, y, Dir.N));
        for (String p : POLES) poles(apart, 60, 40, true, List.of(), Set.of(), p);
        // FloorplanTest: two chests 300 apart in an empty 400 x 60 box; more chests, walls and kept tiles.
        roboports(List.of(), List.of(new Tile(10, 30), new Tile(310, 30)), 400, 60, Set.of());
        roboports(List.of(), List.of(new Tile(10, 30), new Tile(12, 31), new Tile(200, 5), new Tile(310, 30), new Tile(390, 58)), 400, 60, Set.of());
        List<PlacedEntity> wall = new ArrayList<>();
        for (int y = 0; y < 60; y++) for (int x = 150; x < 154; x++) wall.add(pe("steel-chest", Kind.CHEST, x, y, Dir.N));
        roboports(wall, List.of(new Tile(10, 30), new Tile(310, 30)), 400, 60, Set.of());
        Set<Tile> kept = new LinkedHashSet<>();
        for (int y = 0; y < 60; y++) for (int x = 0; x < 30; x++) kept.add(new Tile(x, y));
        roboports(List.of(), List.of(new Tile(10, 30), new Tile(100, 10), new Tile(160, 50)), 200, 60, kept);
        roboports(List.of(), List.of(), 50, 50, Set.of());
        endGroup(out);
        System.err.println("unit: " + nCases + " cases, " + listIds.size() + " entity lists");
    }

    /** Pyanodon's farms (modules chosen per recipe, plan.farmModule) and seed requests, on a job as it is. */
    static void farmCases(StringBuilder out, String jobFile) throws Exception {
        String job = Files.readString(Path.of(jobFile));
        RootData data = LoaderKt.loadRootData("data/pyanodon.json");
        RunConfiguration config = RunConfiguration.Companion.parse(job);
        startGroup(out, false, "farms", job, "data/pyanodon.json", null);
        String[][] farms = {{"rc-mk01", "ulric-cub-1"}, {"rc-mk01", "ulric-cub-2-saddle"}, {"fish-farm-mk01-turd", "breed-fish-1"},
            {"guar-gum-plantation", "guar-1-aquaguar"}, {"fwf-mk01", "log1"}, {"kicalk-plantation-mk01", "kicalk-1"},
            {"moondrop-greenhouse-mk01", "moondrop-1"}, {"ralesia-plantation-mk01", "ralesia-1@rare"}, {"cadaveric-arum-mk01", "cadaveric-arum-1"},
            {"grods-swamp-mk01", "grod-1"}, {"wpu-mk01-turd", "log-wood"}, {"fwf-mk01", "no-such-recipe"}, {"assembling-machine-2", "iron-gear-wheel"}};
        List<PlacedEntity> es = new ArrayList<>();
        List<String> seeds = new ArrayList<>();
        int x = 0;
        for (String[] f : farms) {
            PlacedEntity e = pe(f[0], Kind.MACHINE, x, 0, Dir.N);
            es.add(new PlacedEntity(e.getName(), e.getKind(), e.getX(), e.getY(), e.getDir(), f[1], null, null, null, false, false, e.getW(), e.getH(),
                null, null, null, null, null, null, false, false, null, null, null));
            x += e.getW() + 1;
            Recipe r = data.getRecipes().get(f[1]);
            if (r != null) for (Ingredient ing : r.getIngredients()) if (!seeds.contains(ing.getName())) seeds.add(ing.getName());
        }
        es.add(pe("medium-electric-pole", Kind.POLE, 0, 30, Dir.N));
        Layout l = new Layout(x, 30, es, List.of(), "farms", List.of(), List.of());
        emitRaw("withFarmModules", "{\"layout\":" + layoutArg(l) + "}", layoutArg(HarnessKt.withFarmModules(l, data, config)));
        Set<String> carriers = new LinkedHashSet<>();
        for (int k = 1; k < seeds.size(); k += 2) carriers.add(seeds.get(k));
        emitRaw("withSeedRequests", "{\"layout\":" + layoutArg(l) + ",\"seeds\":" + json(seeds) + ",\"carriers\":" + json(carriers) + "}",
            layoutArg(HarnessKt.withSeedRequests(l, seeds, data, carriers)));
        endGroup(out);
        System.err.println("farms: " + nCases + " cases, " + listIds.size() + " entity lists");
    }

    public static void main(String[] args) throws Exception {
        List<Path> files = new ArrayList<>();
        try (var s = Files.list(Path.of(args[0]))) { s.filter(p -> p.toString().endsWith(".json.gz")).forEach(files::add); }
        Collections.sort(files);
        StringBuilder out = new StringBuilder("{\"groups\":[\n");
        boolean first = true;
        for (Path f : files) { trialFile(out, first, f); first = false; }
        unitCases(out, "src/test/resources/jobs/t1.json");
        farmCases(out, "jobs/py_red_auto.json");
        out.append("]}\n");
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(args[1])), "UTF-8")) { o.write(out.toString()); }
    }
}
