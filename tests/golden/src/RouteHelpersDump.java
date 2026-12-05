// Calls of the Kotlin version's route helpers (src/main/kotlin/route: RingPorts.kt, PortEnds.kt, SurplusControl.kt,
// LoopGates.kt, OverflowLast.kt, Spoilage.kt's placeDrains) for the Rust port's parity tests
// (crates/fo-core/tests/route_helpers_parity.rs), beyond what the trials themselves call (that test checks those
// against tests/golden/trials too): from every attempt of every trial in tests/golden/trials (TrialDump.java), its
// stage inputs with other belts, boxes, port ends (chests, providers, requesters, voids), chest names and inserters,
// cracking controls and groups, net items and wires, blocked tiles and spoilage settings; from every finished trial
// layout its ways out, gates again and overflow exits; Pyanodon blocks saved by factory runs (solves/*/resume, with
// the block plans their splits give) for all of it at the size of a real block; and the cases of the Kotlin unit
// tests (PortEndsTest, OverflowLastTest, ValidatorTest's loop gates) with variations. Each case is written with its
// arguments, so the Rust test calls the same function on the same input and compares the result exactly.
// Run: tests/golden/make.sh (repository root, after the trials: it reads them), or
//   java -cp 'build/install/factorio_optimizer_v2/lib/*' tests/golden/src/RouteHelpersDump.java tests/golden/trials \
//     tests/golden/route_helpers.json.gz [solves directory, default solves]
// Output: {"groups": [{"name", "data", "job" (the job's JSON text), "prepare" (whether the job and data go through
// search's preparation, as the trials had them), "plan" (plan.json format, or null), "jobs" (job texts cases refer to
// by index; 0 is the group's job), "lists" (entity lists, cases refer to them by index), "cases": [{"fn", "args",
// "result"}]}]}. Entities as ValidateDump writes them (name, kind, place, direction and size always, the rest when
// set); an entity list in a case is a list index, or {"base": index, "set": [[i, entity], ...], "add": [entity, ...]}
// (that list with some entities replaced and some added). A plan argument is null (the group's), {"ends": [[port,
// end], ...]} (the group's with those ports' ends changed) or {"full": plan}. Functions passed in are written as the
// values they give (maps; "plan" / "plan_all" for a net's item from the plan, mixed belts' names left out or not).
import com.google.gson.*;
import config.*;
import data.*;
import geom.*;
import place.*;
import plan.*;
import route.*;
import search.*;
import validate.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

public class RouteHelpersDump {
    // ---- JSON out ----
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
    static final Set<String> SKIP = Set.of("ProductionPlan", "RootData", "RunConfiguration", "Tuning");

    /** Any value as TrialDump writes it (maps as {"$map": [[k, v], ...]}, objects as their fields, tiles as [x, y]). */
    static void json(StringBuilder b, Object o, int depth) throws Exception {
        if (o == null) { b.append("null"); return; }
        if (o instanceof String s) { b.append(q(s)); return; }
        if (o instanceof Boolean || o instanceof Integer || o instanceof Long) { b.append(o); return; }
        if (o instanceof Double x) { b.append(d(x)); return; }
        if (o instanceof Enum<?> e) { b.append(q(e.name())); return; }
        if (o instanceof Tile t) { b.append("[").append(t.getX()).append(",").append(t.getY()).append("]"); return; }
        if (o instanceof PlacedEntity e) { b.append(ent(e)); return; }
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
    static String strs(Collection<String> l) {
        if (l == null) return "null";
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (String s : l) b.append(i++ == 0 ? "" : ",").append(q(s));
        return b.append("]").toString();
    }
    static String tile(Tile t) { return t == null ? "null" : "[" + t.getX() + "," + t.getY() + "]"; }
    static String tilesJson(Collection<Tile> ts) {
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (Tile t : ts) b.append(i++ == 0 ? "" : ",").append(tile(t));
        return b.append("]").toString();
    }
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
    static String wires(List<kotlin.Triple<Integer, Integer, Integer>> ws) {
        StringBuilder b = new StringBuilder("[");
        for (int i = 0; i < ws.size(); i++) { var w = ws.get(i); b.append(i == 0 ? "" : ",").append("[").append(w.getFirst()).append(",").append(w.getSecond()).append(",").append(w.getThird()).append("]"); }
        return b.append("]").toString();
    }

    /** An entity as ValidateDump writes it: name, kind, place, direction and size always; the rest when set. */
    static String ent(PlacedEntity e) {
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
    static String entsJson(List<PlacedEntity> es) {
        StringBuilder b = new StringBuilder("[");
        for (int i = 0; i < es.size(); i++) b.append(i == 0 ? "" : ",").append(ent(es.get(i)));
        return b.append("]").toString();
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
    static CircuitCondition condIn(JsonElement e) {
        if (e == null || e.isJsonNull()) return null;
        JsonObject o = e.getAsJsonObject();
        return new CircuitCondition(o.get("signal").getAsString(), o.get("comparator").getAsString(), o.get("constant").getAsInt(), o.get("fluid").getAsBoolean());
    }
    static Tile tileIn(JsonElement e) { JsonArray a = e.getAsJsonArray(); return new Tile(a.get(0).getAsInt(), a.get(1).getAsInt()); }
    static List<Tile> tilesIn(JsonElement e) {
        List<Tile> out = new ArrayList<>();
        for (JsonElement x : e.getAsJsonArray()) out.add(tileIn(x));
        return out;
    }
    static PlacedEntity entIn(JsonElement e) {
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
            o.get("mirror").getAsBoolean(), o.get("drain").getAsBoolean(), o.get("w").getAsInt(), o.get("h").getAsInt(), condIn(o.get("circuit")),
            strList(o.get("modules")), strList(o.get("blacklist")), strList(o.get("whitelist")), seeds, dblOrNull(o, "keepAtMost"),
            o.get("readBelt").getAsBoolean(), o.get("readContents").getAsBoolean(), intOrNull(o, "request"), intOrNull(o, "bar"), condIn(o.get("logistic")));
    }
    static List<PlacedEntity> entsIn(JsonElement e) {
        List<PlacedEntity> out = new ArrayList<>();
        for (JsonElement x : e.getAsJsonArray()) out.add(entIn(x));
        return out;
    }
    static SourceSpec sourceIn(JsonElement e) {
        JsonObject o = e.getAsJsonObject();
        return new SourceSpec(tileIn(o.get("tile")), o.get("item").getAsString(), o.get("rate").getAsDouble(), o.get("fluid").getAsBoolean(),
            o.get("lane").getAsInt(), o.get("port").getAsInt(), o.get("requester").getAsBoolean());
    }
    static OutputSpec outputIn(JsonElement e) {
        JsonObject o = e.getAsJsonObject();
        return new OutputSpec(tileIn(o.get("tile")), o.get("item").getAsString(), o.get("rate").getAsDouble(), o.get("fluid").getAsBoolean(),
            o.get("port").getAsInt(), o.get("local").getAsBoolean(), o.get("sink").isJsonNull() ? null : tileIn(o.get("sink")), o.get("bot").getAsBoolean());
    }
    static List<SourceSpec> sourcesIn(JsonElement e) { List<SourceSpec> out = new ArrayList<>(); for (JsonElement x : e.getAsJsonArray()) out.add(sourceIn(x)); return out; }
    static List<OutputSpec> outputsIn(JsonElement e) { List<OutputSpec> out = new ArrayList<>(); for (JsonElement x : e.getAsJsonArray()) out.add(outputIn(x)); return out; }
    static List<kotlin.Triple<Integer, Integer, Integer>> wiresIn(JsonElement e) {
        List<kotlin.Triple<Integer, Integer, Integer>> out = new ArrayList<>();
        for (JsonElement p : e.getAsJsonArray()) {
            JsonObject t = p.getAsJsonObject();
            out.add(new kotlin.Triple<>(t.get("first").getAsInt(), t.get("second").getAsInt(), t.get("third").getAsInt()));
        }
        return out;
    }

    // ---- the group being written ----
    static StringBuilder lists, cases;
    static Map<String, Integer> listIds;
    static List<List<PlacedEntity>> listById;
    static List<String> jobs;
    static Map<String, Integer> jobIds;
    static int nCases;
    static Map<String, Integer> fnCounts;
    /** The group's game data, job and plan (its JSON, for plans with other port ends). */
    static RootData gData;
    static RunConfiguration gConfig;
    static ProductionPlan gPlan;
    static String gPlanJson;
    static boolean gPrepare;
    static RootData gBase;

    static int list(List<PlacedEntity> es) {
        String j = entsJson(es);
        Integer id = listIds.get(j);
        if (id != null) return id;
        id = listIds.size();
        listIds.put(j, id);
        listById.add(new ArrayList<>(es));
        lists.append(id == 0 ? "\n" : ",\n").append(j);
        return id;
    }
    /** [es] by reference: a list of the group, or [base]'s list with some entities replaced and some added. */
    static String ref(List<PlacedEntity> es, int base) {
        List<PlacedEntity> b = listById.get(base);
        if (es.equals(b)) return Integer.toString(base);
        if (es.size() >= b.size()) {
            List<Integer> changed = new ArrayList<>();
            for (int i = 0; i < b.size(); i++) if (!es.get(i).equals(b.get(i))) changed.add(i);
            if (changed.size() * 4 <= b.size() + 8) {
                StringBuilder s = new StringBuilder("{\"base\":").append(base).append(",\"set\":[");
                for (int k = 0; k < changed.size(); k++) s.append(k == 0 ? "" : ",").append("[").append(changed.get(k)).append(",").append(ent(es.get(changed.get(k)))).append("]");
                s.append("],\"add\":").append(entsJson(es.subList(b.size(), es.size()))).append("}");
                return s.toString();
            }
        }
        return Integer.toString(list(es));
    }
    static int job(String text) {
        Integer id = jobIds.get(text);
        if (id != null) return id;
        id = jobs.size();
        jobs.add(text);
        jobIds.put(text, id);
        return id;
    }
    /** The configuration of job [k] as the group prepares it. */
    static Map<Integer, RunConfiguration> configs = new HashMap<>();
    static RunConfiguration config(int k) {
        return configs.computeIfAbsent(k, kk -> {
            RunConfiguration c = RunConfiguration.Companion.parse(jobs.get(kk));
            return gPrepare ? QualityKt.withQualityProduction(gBase, c).getSecond() : c;
        });
    }
    static void emitRaw(String fn, String args, String result) {
        cases.append(nCases++ == 0 ? "\n" : ",\n").append("{\"fn\":").append(q(fn)).append(",\"args\":").append(args).append(",\"result\":").append(result).append("}");
        fnCounts.merge(fn, 1, Integer::sum);
    }
    static void startGroup(StringBuilder out, boolean first, String name, String job, String dataFile, boolean prepare, RootData base, RootData data,
                           RunConfiguration config, ProductionPlan plan, String planJson) {
        if (!first) out.append(",\n");
        out.append("{\"name\":").append(q(name)).append(",\"data\":").append(q(dataFile)).append(",\"job\":").append(q(job)).append(",\"prepare\":").append(prepare)
            .append(",\"plan\":").append(planJson == null ? "null" : planJson);
        lists = new StringBuilder(); cases = new StringBuilder(); listIds = new HashMap<>(); listById = new ArrayList<>(); nCases = 0;
        jobs = new ArrayList<>(); jobIds = new HashMap<>(); configs = new HashMap<>(); fnCounts = new TreeMap<>();
        gBase = base; gData = data; gConfig = config; gPlan = plan; gPlanJson = planJson; gPrepare = prepare;
        job(job);
        configs.put(0, config);
    }
    static void endGroup(StringBuilder out, String name) {
        StringBuilder js = new StringBuilder("[");
        for (int i = 0; i < jobs.size(); i++) js.append(i == 0 ? "" : ",").append(q(jobs.get(i)));
        out.append(",\n\"jobs\":").append(js).append("]");
        out.append(",\n\"lists\":[").append(lists).append("],\n\"cases\":[").append(cases).append("]}");
        System.err.println(name + ": " + nCases + " cases, " + listIds.size() + " entity lists " + fnCounts);
    }

    // ---- plans: the group's, with other port ends, or one of its own ----
    record Pl(ProductionPlan plan, String arg) {}
    static Pl groupPlan() { return new Pl(gPlan, "null"); }
    static ProductionPlan decodePlan(String text) {
        return RunConfigurationKt.getStrictJson().decodeFromString(ProductionPlan.Companion.serializer(), text);
    }
    /** The group's plan with the ends of some ports changed. */
    static Pl withEnds(Map<Integer, String> ends) {
        JsonObject p = JsonParser.parseString(gPlanJson).getAsJsonObject();
        JsonArray ports = p.getAsJsonArray("ports");
        StringBuilder a = new StringBuilder("{\"ends\":[");
        int i = 0;
        for (var e : ends.entrySet()) {
            ports.get(e.getKey()).getAsJsonObject().addProperty("end", e.getValue());
            a.append(i++ == 0 ? "" : ",").append("[").append(e.getKey()).append(",").append(q(e.getValue())).append("]");
        }
        return new Pl(decodePlan(p.toString()), a.append("]}").toString());
    }
    static Pl fullPlan(String text) { return new Pl(decodePlan(text), "{\"full\":" + text + "}"); }

    /**
     * Port ends for the ports of [srcs] and [outs] that go to the edge in [plan]: [mode] 1 every output a chest or a
     * provider by turns (a fluid a void), every item input a requester; 2 the first item output a chest, the rest as
     * they are; 3 every output a provider, a fluid a chest (which the Kotlin version builds as for an item).
     */
    static Map<Integer, String> endsFor(List<SourceSpec> srcs, List<OutputSpec> outs, ProductionPlan plan, int mode) {
        Map<Integer, String> ends = new LinkedHashMap<>();
        int n = plan.getPorts().size();
        int k = 0;
        for (OutputSpec o : outs) {
            int p = o.getPort();
            if (p < 0 || p >= n || !plan.getPorts().get(p).getEnd().equals("edge")) continue;
            String end = switch (mode) {
                case 1 -> o.getFluid() ? "void" : (k++ % 2 == 0 ? "chest" : "provider");
                case 2 -> !o.getFluid() && k++ == 0 ? "chest" : null;
                default -> o.getFluid() ? "chest" : "provider";
            };
            if (end != null) ends.putIfAbsent(p, end);
        }
        if (mode != 2) for (SourceSpec s : srcs) {
            int p = s.getPort();
            if (p < 0 || p >= n || s.getFluid() || !plan.getPorts().get(p).getEnd().equals("edge")) continue;
            ends.putIfAbsent(p, "requester");
        }
        return ends;
    }

    // ---- the functions, each call written as a case ----
    static String srcsJson(List<SourceSpec> s) { return json(s); }
    static String outsJson(List<OutputSpec> o) { return json(o); }

    static RingedPorts ring(List<PlacedEntity> es, List<SourceSpec> s, List<OutputSpec> o, int w, int h, String belt) {
        int id = list(es);
        RingedPorts r = RingPortsKt.ringPorts(es, s, o, w, h, belt);
        emitRaw("ringPorts", "{\"entities\":" + id + ",\"sources\":" + srcsJson(s) + ",\"outputs\":" + outsJson(o) + ",\"w\":" + w + ",\"h\":" + h + ",\"belt\":" + q(belt) + "}",
            "{\"entities\":" + ref(r.getEntities(), id) + ",\"sources\":" + srcsJson(r.getSources()) + ",\"outputs\":" + outsJson(r.getOutputs()) + "}");
        return r;
    }
    static PortEnds ends(List<PlacedEntity> es, List<SourceSpec> s, List<OutputSpec> o, Pl p, int job, int w, int h) {
        int id = list(es);
        PortEnds r = PortEndsKt.withPortEnds(es, s, o, p.plan(), config(job), w, h);
        emitRaw("withPortEnds", "{\"entities\":" + id + ",\"sources\":" + srcsJson(s) + ",\"outputs\":" + outsJson(o) + ",\"plan\":" + p.arg() + ",\"job\":" + job
                + ",\"w\":" + w + ",\"h\":" + h + "}",
            "{\"entities\":" + ref(r.getEntities(), id) + ",\"sources\":" + srcsJson(r.getSources()) + ",\"outputs\":" + outsJson(r.getOutputs())
                + ",\"outside\":" + tilesJson(r.getOutside()) + ",\"missing\":" + strs(r.getMissing()) + "}");
        return r;
    }
    static void walled(List<PlacedEntity> es, List<SourceSpec> s, List<OutputSpec> o, Pl p, int w, int h) {
        int id = list(es);
        String r = PortEndsKt.walledPort(es, s, o, p.plan(), w, h);
        emitRaw("walledPort", "{\"entities\":" + id + ",\"sources\":" + srcsJson(s) + ",\"outputs\":" + outsJson(o) + ",\"plan\":" + p.arg() + ",\"w\":" + w + ",\"h\":" + h + "}", q(r));
    }
    /** exitRoom with [es] as what stands where (the last entity on a tile, as walledPort and withPortEnds look). */
    static void room(List<PlacedEntity> es, List<SourceSpec> s, List<OutputSpec> o, Pl p, int w, int h) {
        int id = list(es);
        Map<Tile, PlacedEntity> occ = new HashMap<>();
        for (PlacedEntity e : es) for (Tile t : e.getRect().tiles()) occ.put(t, e);
        Map<Tile, ExitTile> r = PortEndsKt.exitRoom(s, o, p.plan(), w, h, occ::get);
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (var e : r.entrySet()) b.append(i++ == 0 ? "" : ",").append("[").append(tile(e.getKey())).append(",").append(q(e.getValue().getItem())).append(",").append(e.getValue().getLine()).append("]");
        emitRaw("exitRoom", "{\"entities\":" + id + ",\"sources\":" + srcsJson(s) + ",\"outputs\":" + outsJson(o) + ",\"plan\":" + p.arg() + ",\"w\":" + w + ",\"h\":" + h + "}", b.append("]").toString());
    }
    static void outward(int w, int h) {
        List<Tile> ts = new ArrayList<>();
        for (int y = -2; y <= h + 1; y++) for (int x = -2; x <= w + 1; x++) if (x < 2 || x >= w - 2 || y < 2 || y >= h - 2 || (x + 2 * y) % 7 == 0) ts.add(new Tile(x, y));
        List<Dir> r = new ArrayList<>();
        for (Tile t : ts) r.add(PortEndsKt.outwardOf(t, w, h));
        emitRaw("outwardOf", "{\"tiles\":" + tilesJson(ts) + ",\"w\":" + w + ",\"h\":" + h + "}", json(r));
    }
    static void voidAt(String name, String recipe, Tile pipe, Dir toward) {
        PlacedEntity r = PortEndsKt.fluidVoidAt(name, recipe, pipe, toward);
        emitRaw("fluidVoidAt", "{\"name\":" + q(name) + ",\"recipe\":" + q(recipe) + ",\"pipe\":" + tile(pipe) + ",\"toward\":" + q(toward.name()) + "}", r == null ? "null" : ent(r));
    }
    static String rects(List<Rect> rs) {
        StringBuilder b = new StringBuilder("[");
        for (int i = 0; i < rs.size(); i++) { Rect r = rs.get(i); b.append(i == 0 ? "" : ",").append("[").append(r.getX()).append(",").append(r.getY()).append(",").append(r.getW()).append(",").append(r.getH()).append("]"); }
        return b.append("]").toString();
    }
    static SurplusControl surplus(List<PlacedEntity> es, Pl p, int job, int w, int h, List<Rect> groups) {
        int id = list(es);
        SurplusControl r = SurplusControlKt.addSurplusControl(es, p.plan(), config(job), w, h, groups);
        emitRaw("addSurplusControl", "{\"entities\":" + id + ",\"plan\":" + p.arg() + ",\"job\":" + job + ",\"w\":" + w + ",\"h\":" + h + ",\"groups\":" + rects(groups) + "}",
            "{\"entities\":" + ref(r.getEntities(), id) + ",\"circuitWires\":" + wires(r.getCircuitWires()) + ",\"notes\":" + strs(r.getNotes()) + "}");
        return r;
    }
    /** A net's item: "plan" as the trials and the factory have it (mixed belts' names left out), "plan_all" not. */
    static String itemOf(ProductionPlan plan, int n, boolean all) {
        if (n < 0 || n >= plan.getNets().size()) return null;
        String item = plan.getNets().get(n).getItem();
        if (item == null || (!all && plan.getMixed().containsValue(item))) return null;
        return item;
    }
    static LoopGates gates(List<PlacedEntity> es, List<kotlin.Triple<Integer, Integer, Integer>> ws, Pl p, String items) {
        int id = list(es);
        LoopGates r = LoopGatesKt.addLoopGates(es, ws, n -> switch (items) {
            case "plan" -> itemOf(p.plan(), n, false);
            case "plan_all" -> itemOf(p.plan(), n, true);
            default -> items;
        });
        String itemsArg = items.equals("plan") || items.equals("plan_all") ? q(items) : "{\"const\":" + q(items) + "}";
        emitRaw("addLoopGates", "{\"entities\":" + id + ",\"wires\":" + wires(ws) + ",\"plan\":" + p.arg() + ",\"items\":" + itemsArg + "}",
            "{\"entities\":" + ref(r.getEntities(), id) + ",\"circuitWires\":" + wires(r.getCircuitWires()) + ",\"notes\":" + strs(r.getNotes()) + "}");
        return r;
    }

    static String machineSpec(MachineSpec m) {
        return "{\"product\":" + q(m.getProduct()) + ",\"ingredients\":" + strs(m.getIngredients()) + ",\"output_rate\":" + d(m.getOutputRate())
            + ",\"sink_rate\":" + d(m.getSinkRate()) + ",\"demand\":" + dmap(m.getDemand()) + ",\"needs_fluid\":" + q(m.getNeedsFluid())
            + ",\"fluid_in\":" + imap(m.getFluidIn()) + ",\"fluid_out\":" + imap(m.getFluidOut()) + ",\"products\":" + dmap(m.getProducts())
            + ",\"sinks\":" + dmap(m.getSinks()) + ",\"beacon_need\":" + m.getBeaconNeed() + ",\"full_rates\":" + dmap(m.getFullRates())
            + ",\"fluid_demand\":" + dmap(m.getFluidDemand()) + ",\"filter_aliases\":" + smap(m.getFilterAliases()) + "}";
    }
    /** A spec as ValidateDump writes it (without the inserter rates: the Rust test takes them from the job). */
    static String spec(ValidationSpec s) {
        StringBuilder b = new StringBuilder("{\"machines\":[");
        int i = 0;
        for (var e : s.getMachines().entrySet()) b.append(i++ == 0 ? "" : ",").append("[").append(tile(e.getKey())).append(",").append(machineSpec(e.getValue())).append("]");
        b.append("],\"sources\":").append(srcsJson(s.getSources())).append(",\"outputs\":").append(outsJson(s.getOutputs()));
        List<Tile> outside = new ArrayList<>(s.getOutsideAllowed());
        outside.sort(Comparator.comparingInt(Tile::getX).thenComparingInt(Tile::getY));
        b.append(",\"pole_ring\":").append(s.getPoleRing()).append(",\"outside_allowed\":").append(tilesJson(outside))
            .append(",\"require_power\":").append(s.getRequirePower()).append(",\"fluid_mode\":").append(q(s.getFluidMode()))
            .append(",\"check_rates\":").append(s.getCheckRates()).append(",\"split_tolerance\":").append(d(s.getSplitTolerance()))
            .append(",\"belt_stack\":").append(s.getBeltStack()).append(",\"spoilage\":").append(s.getSpoilage());
        BeaconSpec bc = s.getBeacon();
        b.append(",\"beacon\":").append(bc == null ? "null" : "{\"name\":" + q(bc.getName()) + ",\"size\":" + bc.getSize() + ",\"supply\":" + bc.getSupply()
            + ",\"effectivity\":" + d(bc.getEffectivity()) + ",\"slots\":" + bc.getSlots() + ",\"modules\":" + strs(bc.getModules()) + "}");
        if (s.getHeat() != null) throw new IllegalStateException("heat in a drain spec");
        return b.append("}").toString();
    }
    static void drains(List<PlacedEntity> es, int job, int w, int h, Set<Tile> blocked, ValidationSpec spec) {
        int id = list(es);
        DrainResult r = SpoilageKt.placeDrains(es, config(job), w, h, blocked, spec);
        List<Tile> bl = new ArrayList<>(blocked);
        bl.sort(Comparator.comparingInt(Tile::getX).thenComparingInt(Tile::getY));
        emitRaw("placeDrains", "{\"entities\":" + id + ",\"job\":" + job + ",\"w\":" + w + ",\"h\":" + h + ",\"blocked\":" + tilesJson(bl) + ",\"spec\":" + spec(spec) + "}",
            "{\"ok\":" + r.getOk() + ",\"drains\":" + entsJson(r.getDrains()) + ",\"stuck\":" + tilesJson(r.getStuck()) + "}");
    }

    // Functions of an item or a recipe, written as the maps they give for the items and recipes the case has.
    static String intMap(Map<String, Integer> m) {
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (var e : m.entrySet()) b.append(i++ == 0 ? "" : ",").append("[").append(q(e.getKey())).append(",").append(e.getValue()).append("]");
        return b.append("]").toString();
    }
    static String listMap(Map<String, List<String>> m) {
        StringBuilder b = new StringBuilder("[");
        int i = 0;
        for (var e : m.entrySet()) b.append(i++ == 0 ? "" : ",").append("[").append(q(e.getKey())).append(",").append(strs(e.getValue())).append("]");
        return b.append("]").toString();
    }
    /** Levels of every item the outputs have: so many stacks, as the factory counts them (100 for an unknown one). */
    static Map<String, Integer> levels(List<OutputSpec> outs, int stacks) {
        Map<String, Integer> m = new LinkedHashMap<>();
        for (OutputSpec o : outs) {
            String base = o.getItem().contains("@") ? o.getItem().substring(0, o.getItem().indexOf('@')) : o.getItem();
            Item it = gData.getItems().get(base);
            int stack = it == null ? 50 : it.getStackSize();
            m.putIfAbsent(o.getItem(), Math.min(stacks * stack, 2 * stack - (stack + 1) / 2));
        }
        return m;
    }
    static String recipeBase(String r) {
        int k = r.indexOf('#'); if (k >= 0) r = r.substring(0, k);
        k = r.indexOf('@'); if (k >= 0) r = r.substring(0, k);
        return r;
    }
    /** Item products of every machine's recipe, as the factory finds them in the game data. */
    static Map<String, List<String>> products(List<PlacedEntity> es) {
        Map<String, List<String>> m = new LinkedHashMap<>();
        for (PlacedEntity e : es) {
            if (e.getRecipe() == null || m.containsKey(e.getRecipe())) continue;
            Recipe r = gData.getRecipes().get(recipeBase(e.getRecipe()));
            List<String> ps = new ArrayList<>();
            if (r != null) for (var p : r.getProducts()) if (!"fluid".equals(p.getType())) ps.add(p.getName());
            m.put(e.getRecipe(), ps);
        }
        return m;
    }
    /** A craft's worth of each item of [outs] for every machine's recipe that takes it, as the factory finds it. */
    static Map<String, Integer> amounts(List<PlacedEntity> es, List<OutputSpec> outs) {
        Map<String, Integer> m = new LinkedHashMap<>();
        for (PlacedEntity e : es) {
            if (e.getRecipe() == null) continue;
            Recipe r = gData.getRecipes().get(recipeBase(e.getRecipe()));
            if (r == null) continue;
            for (OutputSpec o : outs) {
                String base = o.getItem().contains("@") ? o.getItem().substring(0, o.getItem().indexOf('@')) : o.getItem();
                for (Ingredient ing : r.getIngredients()) {
                    if (ing.isFluid() || !ing.getName().equals(base)) continue;
                    m.putIfAbsent(e.getRecipe() + "|" + o.getItem(), Math.max(1, (int) Math.ceil(((Number) ing.getAmount()).doubleValue())));
                    break;
                }
            }
        }
        return m;
    }
    static OverflowLast overflowLast(List<PlacedEntity> es, int base, List<OutputSpec> outs, Set<String> stocked, Map<String, Integer> level) {
        String eref = ref(es, base);
        OverflowLast r = OverflowLastKt.addOverflowLast(es, outs, stocked, i -> level.getOrDefault(i, 100));
        emitRaw("addOverflowLast", "{\"entities\":" + eref + ",\"outputs\":" + outsJson(outs) + ",\"stocked\":" + strs(stocked) + ",\"level\":" + intMap(level) + "}",
            "{\"entities\":" + ref(r.getEntities(), base) + ",\"gated\":" + r.getGated() + ",\"notes\":" + strs(r.getNotes()) + "}");
        return r;
    }
    static OverflowLast providerLevel(List<PlacedEntity> es, int base, List<OutputSpec> outs, Map<String, Integer> level, Map<String, List<String>> products) {
        String eref = ref(es, base);
        OverflowLast r = OverflowLastKt.addProviderLevel(es, outs, i -> level.getOrDefault(i, 100), rc -> products.getOrDefault(rc, List.of()));
        emitRaw("addProviderLevel", "{\"entities\":" + eref + ",\"outputs\":" + outsJson(outs) + ",\"level\":" + intMap(level) + ",\"products\":" + listMap(products) + "}",
            "{\"entities\":" + ref(r.getEntities(), base) + ",\"gated\":" + r.getGated() + ",\"notes\":" + strs(r.getNotes()) + "}");
        return r;
    }
    static List<PlacedEntity> bars(List<PlacedEntity> es, int base, List<OutputSpec> outs, int slots) {
        String eref = ref(es, base);
        List<PlacedEntity> r = OverflowLastKt.withProviderBars(es, outs, slots);
        emitRaw("withProviderBars", "{\"entities\":" + eref + ",\"outputs\":" + outsJson(outs) + ",\"slots\":" + slots + "}", ref(r, base));
        return r;
    }
    static OverflowWired afterUser(List<PlacedEntity> es, int base, List<kotlin.Triple<Integer, Integer, Integer>> ws, List<OutputSpec> outs, Set<String> stocked,
                                   Map<String, Integer> amount) {
        String eref = ref(es, base);
        OverflowWired r = OverflowLastKt.addOverflowAfterUser(es, ws, outs, stocked, (rc, it) -> amount.get(rc + "|" + it));
        StringBuilder am = new StringBuilder("[");
        int i = 0;
        for (var e : amount.entrySet()) {
            String[] k = e.getKey().split("\\|", 2);
            am.append(i++ == 0 ? "" : ",").append("[").append(q(k[0])).append(",").append(q(k[1])).append(",").append(e.getValue()).append("]");
        }
        emitRaw("addOverflowAfterUser", "{\"entities\":" + eref + ",\"wires\":" + wires(ws) + ",\"outputs\":" + outsJson(outs) + ",\"stocked\":" + strs(stocked)
                + ",\"amount\":" + am.append("]") + "}",
            "{\"entities\":" + ref(r.getEntities(), base) + ",\"circuitWires\":" + wires(r.getCircuitWires()) + ",\"gated\":" + r.getGated() + ",\"notes\":" + strs(r.getNotes()) + "}");
        return r;
    }

    static <T> List<T> cat(List<? extends T> a, List<? extends T> b) { List<T> out = new ArrayList<>(a); out.addAll(b); return out; }
    static OutputSpec outCopy(OutputSpec o, boolean local, boolean bot) {
        return new OutputSpec(o.getTile(), o.getItem(), o.getRate(), o.getFluid(), o.getPort(), local, o.getSink(), bot);
    }

    /**
     * The overflow exits of a layout's local outputs: every item output a local sink ([allLocal]: whether those not
     * local already become so) and the stock rule, the wired rule, provider levels on every other one made a robot
     * link's, and the provider chests' bars, as the factory runs them (blocks.overflow_after_stacks,
     * provider_until_stacks).
     */
    static void overflowCases(List<PlacedEntity> es, List<OutputSpec> outs0, boolean allLocal) {
        int base = list(es);
        List<OutputSpec> outs = new ArrayList<>();
        for (OutputSpec o : outs0) outs.add(allLocal && !o.getFluid() ? outCopy(o, true, o.getBot()) : o);
        Set<String> stocked = new LinkedHashSet<>();
        for (OutputSpec o : outs) if (o.getLocal()) stocked.add(o.getItem());
        Map<String, Integer> level = levels(outs, 2);
        Map<String, List<String>> prods = products(es);
        Map<String, Integer> amount = amounts(es, outs);
        overflowLast(es, base, outs, stocked, level);
        afterUser(es, base, List.of(), outs, Set.of(), amount);
        // Every other local item output a provider's: the provider level and bars, then the two overflow rules on that.
        List<OutputSpec> botted = new ArrayList<>();
        int k = 0;
        for (OutputSpec o : outs) botted.add(o.getLocal() && !o.getFluid() && k++ % 2 == 1 ? outCopy(o, true, true) : o);
        Set<String> bots = new LinkedHashSet<>();
        for (OutputSpec o : botted) if (o.getBot()) bots.add(o.getItem());
        List<PlacedEntity> barred = bars(es, base, botted, 2);
        OverflowLast prov = providerLevel(barred, base, botted, level, prods);
        OverflowLast last = overflowLast(prov.getEntities(), base, botted, bots, level);
        afterUser(last.getEntities(), base, List.of(), botted, bots, amount);
    }

    /** Pipes of each fluid a machine of the plan takes, crackers of that fluid: recipe -> its first fluid ingredient. */
    static Map<String, String> crackers(ProductionPlan plan) {
        Map<String, String> m = new LinkedHashMap<>();
        for (MachineInstance mi : plan.getMachines()) {
            Recipe r = gData.getRecipes().get(recipeBase(mi.getRecipe()));
            if (r == null || m.containsKey(mi.getRecipe())) continue;
            for (Ingredient ing : r.getIngredients()) if (ing.isFluid()) { m.put(mi.getRecipe(), ing.getName()); break; }
        }
        return m;
    }
    static String jobWith(String job, String key, String value) {
        JsonObject jo = JsonParser.parseString(job).getAsJsonObject();
        jo.add(key, JsonParser.parseString(value));
        return jo.toString();
    }
    static String jobWithFluids(String job, Map<String, String> control, double level) {
        JsonObject jo = JsonParser.parseString(job).getAsJsonObject();
        JsonObject f = jo.has("fluids") ? jo.getAsJsonObject("fluids") : new JsonObject();
        JsonObject c = new JsonObject();
        for (var e : control.entrySet()) c.addProperty(e.getKey(), e.getValue());
        f.add("surplus_only", c);
        f.addProperty("surplus_level", level);
        jo.add("fluids", f);
        return jo.toString();
    }
    /** Cracking control with every machine of the plan taking a fluid a cracker of it, over the box, its quarters and its middle. */
    static void surplusCases(List<PlacedEntity> es, Pl p, String job, int w, int h) {
        Map<String, String> ctl = crackers(p.plan());
        if (ctl.isEmpty()) return;
        int j1 = job(jobWithFluids(job, ctl, 0.3));
        surplus(es, p, j1, w, h, List.of(new Rect(0, 0, w, h)));
        surplus(es, p, j1, w, h, List.of(new Rect(0, 0, w / 2, h / 2), new Rect(w / 2, 0, w - w / 2, h / 2), new Rect(0, h / 2, w / 2, h - h / 2),
            new Rect(w / 2, h / 2, w - w / 2, h - h / 2)));
        // Every other one, at another level, in the box's middle.
        Map<String, String> half = new LinkedHashMap<>();
        int k = 0;
        for (var e : ctl.entrySet()) if (k++ % 2 == 0) half.put(e.getKey(), e.getValue());
        int j2 = job(jobWithFluids(job, half, 0.9));
        surplus(es, p, j2, w, h, List.of(new Rect(3, 3, Math.max(1, w - 6), Math.max(1, h - 6))));
    }

    /** Port ends in other ways on one set of ports, then their ways out, and the overflow rules on what they built. */
    static void endsCases(List<PlacedEntity> es, List<SourceSpec> srcs, List<OutputSpec> outs, String job, int w, int h, int jobBlocks) {
        Pl p1 = withEnds(endsFor(srcs, outs, gPlan, 1));
        PortEnds e1 = ends(es, srcs, outs, p1, 0, w, h);
        walled(e1.getEntities(), e1.getSources(), e1.getOutputs(), p1, w, h);
        room(e1.getEntities(), e1.getSources(), e1.getOutputs(), p1, w, h);
        // (The ends on the way out of ports a plan with no ends sends on to the corridors.)
        walled(e1.getEntities(), e1.getSources(), e1.getOutputs(), groupPlan(), w, h);
        room(e1.getEntities(), e1.getSources(), e1.getOutputs(), groupPlan(), w, h);
        ends(es, srcs, outs, p1, jobBlocks, w, h);
        Pl p2 = withEnds(endsFor(srcs, outs, gPlan, 2));
        PortEnds e2 = ends(es, srcs, outs, p2, 0, w, h);
        walled(e2.getEntities(), e2.getSources(), e2.getOutputs(), p2, w, h);
        Pl p3 = withEnds(endsFor(srcs, outs, gPlan, 3));
        PortEnds e3 = ends(es, srcs, outs, p3, jobBlocks, w, h);
        room(e3.getEntities(), e3.getSources(), e3.getOutputs(), p3, w, h);
        // What the ends built, through the factory's overflow rules.
        overflowCases(e1.getEntities(), e1.getOutputs(), false);
        overflowCases(e3.getEntities(), e3.getOutputs(), false);
    }

    // ---- trials ----
    static ValidationSpec drainSpec(RunConfiguration config, Placement placement, List<SourceSpec> srcs, List<OutputSpec> outs) {
        return TrialKt.validationSpec(gData, gPlan, config, placement, config.getTestMode() ? List.of() : srcs, false, Set.of(), outs);
    }
    static Placement placementIn(JsonElement p) {
        JsonObject o = p.getAsJsonObject();
        List<PlacedMachine> ms = new ArrayList<>();
        for (JsonElement m : o.get("machines").getAsJsonArray()) {
            JsonObject x = m.getAsJsonObject();
            ms.add(new PlacedMachine(x.get("id").getAsInt(), x.get("x").getAsInt(), x.get("y").getAsInt(), Dir.valueOf(x.get("rot").getAsString()), x.get("mirror").getAsBoolean()));
        }
        return new Placement(o.get("w").getAsInt(), o.get("h").getAsInt(), ms);
    }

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
        ProductionPlan plan = decodePlan(planJson);
        startGroup(out, first, name, job, dataFile, true, base, data, config, plan, planJson);
        String tierBelt = GameConstants.INSTANCE.beltTier(config.getBeltTier(), config.getBeltStackSize()).getBelt();
        int jobBlocks = job(jobWith(jobWith(job, "blocks", "{\"max_machines\":20,\"local_sink_chest\":\"wooden-chest\",\"bot_provider_chest\":\"storage-chest\","
            + "\"bot_provider_slots\":3,\"bot_requester_chest\":\"buffer-chest\"}"), "inserters", "{\"allowed\":[\"bulk-inserter\",\"long-handed-inserter\"]}"));
        boolean gleba = config.getSpoilage().getMode().equals("drain");
        boolean spoils = gleba || name.equals("biochamber");
        String drainJob = gleba ? job : jobWith(job, "spoilage", "{\"mode\":\"drain\"}");
        int jDrain = job(drainJob);
        int jDrain2 = job(jobWith(jobWith(drainJob, "spoilage", "{\"mode\":\"drain\",\"chest\":\"wooden-chest\"}"), "inserters", "{\"allowed\":[\"inserter\",\"long-handed-inserter\"]}"));
        int jDrain3 = job(jobWith(drainJob, "inserters", "{\"allowed\":[\"inserter\",\"bulk-inserter\",\"fast-inserter\"]}"));
        Set<String> sizes = new HashSet<>();
        for (JsonElement te : g.get("trials").getAsJsonArray()) {
            JsonObject t = te.getAsJsonObject();
            int w = 0, h = 0;
            List<Tile> statics = List.of();
            JsonObject lastOk = null, lastAny = null, ringed = null, endsV = null, harness = null, beaconsV = null;
            JsonArray control = null;
            boolean ringedAny = false;
            JsonObject res = t.get("result").getAsJsonObject();
            Placement placement = res.get("placement").isJsonNull() ? null : placementIn(res.get("placement"));
            for (JsonElement ev : t.get("events").getAsJsonArray()) {
                String stage = ev.getAsJsonArray().get(0).getAsString();
                JsonElement v = ev.getAsJsonArray().get(1);
                switch (stage) {
                    case "model" -> {
                        JsonArray m = v.getAsJsonArray();
                        w = m.get(0).getAsInt(); h = m.get(1).getAsInt(); statics = tilesIn(m.get(3));
                        if (sizes.add(w + "x" + h)) outward(w, h);
                    }
                    case "route" -> {
                        JsonObject r = v.getAsJsonArray().get(1).getAsJsonObject();
                        lastAny = r;
                        if (r.get("success").getAsBoolean()) lastOk = r;
                    }
                    case "ringed" -> { ringed = v.getAsJsonArray().get(1).getAsJsonObject(); ringedAny = true; harness = null; beaconsV = null; }
                    case "ends" -> endsV = v.getAsJsonObject();
                    case "control" -> {
                        control = v.getAsJsonArray();
                        // The route result the trial ringed: other belts and boxes.
                        List<PlacedEntity> re = entsIn(lastOk.get("entities"));
                        List<SourceSpec> rs = sourcesIn(lastOk.get("sources"));
                        List<OutputSpec> ro = outputsIn(lastOk.get("outputs"));
                        ring(re, rs, ro, w, h, "transport-belt");
                        ring(re, rs, ro, w + 2, h + 1, tierBelt);
                        walled(re, rs, ro, groupPlan(), w, h);
                        // The ringed ports: other ends, chests and inserters; their ways out.
                        List<PlacedEntity> ge = entsIn(ringed.get("entities"));
                        List<SourceSpec> gs = sourcesIn(ringed.get("sources"));
                        List<OutputSpec> go = outputsIn(ringed.get("outputs"));
                        room(ge, gs, go, groupPlan(), w, h);
                        endsCases(ge, gs, go, job, w, h, jobBlocks);
                        // Cracking control on the ends' entities with every fluid machine a cracker.
                        List<PlacedEntity> ee = entsIn(endsV.get("entities"));
                        surplusCases(ee, groupPlan(), job, w, h);
                        // Gates on the trial's controlled entities without their wires, and again on the gated ones.
                        JsonObject ctl1 = control.get(1).getAsJsonObject(), ctl = control.get(2).getAsJsonObject();
                        gates(entsIn(ctl1.get("entities")), List.of(), groupPlan(), "plan_all");
                        gates(entsIn(ctl.get("entities")), wiresIn(ctl.get("circuitWires")), groupPlan(), "plan");
                    }
                    case "harness" -> harness = v.isJsonNull() ? null : v.getAsJsonObject();
                    case "beacons" -> beaconsV = v.isJsonNull() ? null : v.getAsJsonObject();
                    case "drains" -> {
                        if (!spoils || placement == null) break;
                        // Drains: as the trial, other blocked tiles, chests and inserters (for jobs without drains, with them).
                        List<PlacedEntity> es = entsIn(control.get(2).getAsJsonObject().get("entities"));
                        if (harness != null) es.addAll(entsIn(harness.get("entities")));
                        if (beaconsV != null) es.addAll(entsIn(beaconsV.get("beacons")));
                        List<SourceSpec> srcs = sourcesIn(endsV.get("sources"));
                        List<OutputSpec> outs = outputsIn(endsV.get("outputs"));
                        Set<Tile> blocked = new LinkedHashSet<>(statics);
                        for (Rect r : RunConfigurationKt.reservedRects(config, w, h)) blocked.addAll(r.tiles());
                        if (harness != null) blocked.addAll(tilesIn(harness.get("tiles")));
                        blocked.addAll(tilesIn(endsV.get("outside")));
                        for (int k : new int[] {jDrain, jDrain2, jDrain3}) {
                            ValidationSpec spec = drainSpec(config(k), placement, srcs, outs);
                            drains(es, k, w, h, blocked, spec);
                            if (k != jDrain) continue;
                            drains(es, k, w, h, Set.of(), spec);
                            Set<Tile> dense = new LinkedHashSet<>(blocked);
                            for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) if ((x * 7 + y * 3) % 5 == 0) dense.add(new Tile(x, y));
                            drains(es, k, w, h, dense, spec);
                            drains(es, k, w + 3, h + 3, blocked, spec);
                        }
                    }
                    default -> {}
                }
            }
            // A trial that never got its ports ringed (its routing failed): its closest routing.
            if (!ringedAny && lastAny != null) {
                List<PlacedEntity> re = entsIn(lastAny.get("entities"));
                List<SourceSpec> rs = sourcesIn(lastAny.get("sources"));
                List<OutputSpec> ro = outputsIn(lastAny.get("outputs"));
                RingedPorts rp = ring(re, rs, ro, w, h, tierBelt);
                room(rp.getEntities(), rp.getSources(), rp.getOutputs(), groupPlan(), w, h);
                endsCases(rp.getEntities(), rp.getSources(), rp.getOutputs(), job, w, h, jobBlocks);
            }
            // The finished layout: its ways out, gates again, overflow exits.
            if (!res.get("layout").isJsonNull()) {
                JsonObject l = res.get("layout").getAsJsonObject();
                List<PlacedEntity> le = entsIn(l.get("entities"));
                List<SourceSpec> ls = sourcesIn(res.get("sources"));
                List<OutputSpec> lo = outputsIn(res.get("outputs"));
                walled(le, ls, lo, groupPlan(), w, h);
                room(le, ls, lo, groupPlan(), w, h);
                gates(le, wiresIn(l.get("circuitWires")), groupPlan(), "plan");
                overflowCases(le, lo, true);
            }
        }
        endGroup(out, name);
    }

    // ---- Pyanodon blocks saved by factory runs ----
    static boolean voidsDone = false;
    static void pyBlocks(StringBuilder out, String solve, int[] which) throws Exception {
        File dir = new File(solve);
        String job = Files.readString(new File(dir, "resume/job.json").toPath());
        RunConfiguration config = RunConfiguration.Companion.parse(job);
        String dataFile = config.getData() == null ? "recipes.json" : config.getData();
        RootData data = LoaderKt.loadRootData(dataFile);
        Tuning tuning = Tuning.Companion.defaults().withOverrides(config.getTuning());
        var cfg = config.getBlocks();
        blocks.Split split = blocks.ResumeKt.loadSplit(dir);
        Set<String> targets = new LinkedHashSet<>();
        for (ConfigTarget t : config.getTargets()) targets.add(t.getName());
        boolean valves = power.HarnessKt.hasOverflowValve(data);
        split = blocks.SplitKt.withLocalSinks(split, cfg.getLocalSinks(), targets, f -> valves && GameConstants.INSTANCE.fluidVoid(f) != null);
        split = blocks.SplitKt.withBotLinks(split, cfg.getBotLinks());
        String tierBelt = GameConstants.INSTANCE.beltTier(config.getBeltTier(), config.getBeltStackSize()).getBelt();
        for (int b : which) {
            ProductionPlan plan = blocks.SplitKt.blockPlan(split.getPlan(), split, b, tuning, cfg.getSharedOutputs()).getPlan();
            TrialResult r = blocks.ResumeKt.loadBlock(dir, b).get(0);
            String name = "py " + dir.getName() + " block " + (b + 1);
            startGroup(out, false, name, job, dataFile, false, data, data, config, plan, plan.toJson());
            int w = r.getW(), h = r.getH();
            List<PlacedEntity> es = r.getLayout().getEntities();
            List<SourceSpec> srcs = r.getSources();
            List<OutputSpec> outs = r.getOutputs();
            walled(es, srcs, outs, groupPlan(), w, h);
            room(es, srcs, outs, groupPlan(), w, h);
            outward(w, h);
            ring(es, srcs, outs, w, h, tierBelt);
            // Its ends built again on top of the ones it has (ports no longer local), then other ends.
            List<OutputSpec> bare = new ArrayList<>();
            for (OutputSpec o : outs) bare.add(new OutputSpec(o.getTile(), o.getItem(), o.getRate(), o.getFluid(), o.getPort(), false, null, false));
            PortEnds again = ends(es, srcs, bare, groupPlan(), 0, w, h);
            walled(again.getEntities(), again.getSources(), again.getOutputs(), groupPlan(), w, h);
            int jobBlocks = job(jobWith(job, "inserters", "{\"allowed\":[\"bulk-inserter\",\"long-handed-inserter\"]}"));
            endsCases(es, srcs, outs, job, w, h, jobBlocks);
            surplusCases(es, groupPlan(), job, w, h);
            surplus(es, groupPlan(), 0, w, h, List.of(new Rect(0, 0, w, h)));
            gates(es, List.of(), groupPlan(), "plan");
            gates(es, List.of(), groupPlan(), "plan_all");
            overflowCases(es, outs, false);
            overflowCases(es, outs, true);
            if (!voidsDone) {
                // Every building that destroys a fluid, turned every way (once: the solves share their game data).
                voidsDone = true;
                Set<String> seen = new LinkedHashSet<>();
                List<String> fluids = new ArrayList<>(data.getFluids().keySet());
                Collections.sort(fluids);
                for (String f : fluids) {
                    var v = GameConstants.INSTANCE.fluidVoid(f);
                    if (v == null || !seen.add(v.getFirst() + "|" + v.getSecond())) continue;
                    for (Dir d : Dir.getEntries()) voidAt(v.getFirst(), v.getSecond(), new Tile(10, 10), d);
                }
                for (Dir d : Dir.getEntries()) voidAt("assembling-machine-1", "iron-gear-wheel", new Tile(3, 4), d);
            }
            endGroup(out, name);
        }
    }

    // ---- the Kotlin unit tests' cases ----
    static PlacedEntity pe(String name, Kind kind, int x, int y, Dir d) {
        var s = PlacedEntity.Companion.defaultSize(name, kind, d);
        return new PlacedEntity(name, kind, x, y, d, null, null, null, null, false, false, s.getFirst(), s.getSecond(), null, null, null, null, null, null, false, false, null, null, null);
    }
    /** [e] with fields changed (a Kotlin copy). */
    static PlacedEntity with(PlacedEntity e, Object... kv) {
        Map<String, Object> m = new HashMap<>();
        for (int i = 0; i < kv.length; i += 2) m.put((String) kv[i], kv[i + 1]);
        java.util.function.BiFunction<String, Object, Object> g = (k, v) -> m.containsKey(k) ? m.get(k) : v;
        return new PlacedEntity((String) g.apply("name", e.getName()), (Kind) g.apply("kind", e.getKind()), (Integer) g.apply("x", e.getX()), (Integer) g.apply("y", e.getY()),
            (Dir) g.apply("dir", e.getDir()), (String) g.apply("recipe", e.getRecipe()), (String) g.apply("item", e.getItem()), (String) g.apply("fluid", e.getFluid()),
            (Integer) g.apply("net", e.getNet()), e.getMirror(), e.getDrain(), (Integer) g.apply("w", e.getW()), (Integer) g.apply("h", e.getH()),
            (CircuitCondition) g.apply("circuit", e.getCircuit()), e.getModules(), e.getBlacklist(), e.getWhitelist(), e.getSeeds(), e.getKeepAtMost(),
            (Boolean) g.apply("readBelt", e.getReadBelt()), e.getReadContents(), e.getRequest(), (Integer) g.apply("bar", e.getBar()),
            (CircuitCondition) g.apply("logistic", e.getLogistic()));
    }
    static OutputSpec outp(Tile t, String item, double rate, boolean fluid, int port, boolean local, boolean bot) { return new OutputSpec(t, item, rate, fluid, port, local, null, bot); }
    static String plan(String ports) {
        return "{\"machines\":[],\"ports\":" + ports + ",\"terminals\":[],\"nets\":[],\"rawRates\":{},\"fluidRates\":{},\"recipeRates\":{},\"beltTier\":\"transport-belt\",\"warnings\":[]}";
    }
    static <T> List<T> plus(List<T> a, T... more) { List<T> out = new ArrayList<>(a); out.addAll(Arrays.asList(more)); return out; }
    static <T> List<T> minus(List<T> a, T x) { List<T> out = new ArrayList<>(a); out.remove(x); return out; }

    static void unitCases(StringBuilder out, String jobFile) throws Exception {
        String job = Files.readString(Path.of(jobFile));
        RootData data = LoaderKt.loadRootData("recipes.json");
        RunConfiguration config = RunConfiguration.Companion.parse(job);
        startGroup(out, false, "unit", job, "recipes.json", false, data, data, config, null, null);
        Kind B = Kind.BELT, I = Kind.INSERTER, C = Kind.CHEST, M = Kind.MACHINE;
        // PortEndsTest: a 6 x 6 block, gears east to the corridors at (5,2), plates into a chest from (6,3) heading north.
        Pl p = fullPlan(plan("[{\"id\":0,\"item\":\"iron-gear-wheel\",\"specs\":[{\"name\":\"iron-gear-wheel\",\"edge\":\"east\"}],\"output\":true,\"single\":true},"
            + "{\"id\":1,\"item\":\"iron-plate\",\"specs\":[],\"output\":true,\"end\":\"chest\"}]"));
        List<PlacedEntity> belts = List.of(pe("transport-belt", B, 5, 2, Dir.E), pe("transport-belt", B, 6, 3, Dir.N));
        List<OutputSpec> outs = List.of(outp(new Tile(5, 2), "iron-gear-wheel", 1.0, false, 0, false, false), outp(new Tile(6, 3), "iron-plate", 0.1, false, 1, false, false));
        PortEnds e = ends(belts, List.of(), outs, p, 0, 6, 6);
        walled(e.getEntities(), List.of(), e.getOutputs(), p, 6, 6);
        room(e.getEntities(), List.of(), e.getOutputs(), p, 6, 6);
        List<PlacedEntity> walledIn = plus(belts, pe("fast-inserter", I, 6, 2, Dir.S), pe("steel-chest", C, 6, 1, Dir.N));
        List<OutputSpec> localPlates = List.of(outs.get(0), outp(new Tile(6, 3), "iron-plate", 0.1, false, 1, true, false));
        walled(walledIn, List.of(), localPlates, p, 6, 6);
        room(walledIn, List.of(), localPlates, p, 6, 6);
        // (The gears' port as a chest too; a source of plates a requester; no room at all.)
        Pl both = fullPlan(plan("[{\"id\":0,\"item\":\"iron-gear-wheel\",\"specs\":[{\"name\":\"iron-gear-wheel\",\"edge\":\"east\"}],\"output\":true,\"end\":\"provider\"},"
            + "{\"id\":1,\"item\":\"iron-plate\",\"specs\":[],\"output\":true,\"end\":\"chest\"},{\"id\":2,\"item\":\"copper-plate\",\"specs\":[],\"end\":\"requester\"}]"));
        List<SourceSpec> cu = List.of(new SourceSpec(new Tile(0, 3), "copper-plate", 0.4, false, -1, 2, false), new SourceSpec(new Tile(0, 0), "copper-plate", 0.01, false, -1, 2, false));
        List<PlacedEntity> withCu = plus(belts, pe("transport-belt", B, 0, 3, Dir.E));
        ends(withCu, cu, outs, both, 0, 6, 6);
        List<PlacedEntity> crowded = new ArrayList<>(withCu);
        for (int y = -3; y <= 9; y++) for (int x = 7; x <= 9; x++) crowded.add(pe("steel-chest", C, x, y, Dir.N));
        ends(crowded, cu, outs, both, 0, 6, 6);
        // Beside a pipe's way out only what a pipe joins walls it in.
        Pl water = fullPlan(plan("[{\"id\":0,\"item\":\"water\",\"specs\":[{\"name\":\"water\",\"edge\":\"east\"}],\"fluid\":true,\"output\":true,\"single\":true}]"));
        PlacedEntity pipe = with(pe("pipe", Kind.PIPE, 5, 2, Dir.N), "fluid", "water");
        List<OutputSpec> wout = List.of(outp(new Tile(5, 2), "water", 10.0, true, 0, false, false));
        walled(List.of(pipe, pe("fast-inserter", I, 8, 1, Dir.N), pe("steel-chest", C, 8, 0, Dir.N)), List.of(), wout, water, 6, 6);
        walled(List.of(pipe, with(pe("py-overflow-valve", Kind.VALVE, 8, 1, Dir.W), "fluid", "steam")), List.of(), wout, water, 6, 6);
        walled(List.of(pipe, pe("steel-chest", C, 9, 2, Dir.N)), List.of(), wout, water, 6, 6);
        room(List.of(pipe), List.of(), wout, water, 6, 6);
        // (A void end for water: nothing destroys it in the base game.)
        Pl voidPlan = fullPlan(plan("[{\"id\":0,\"item\":\"water\",\"specs\":[{\"name\":\"water\",\"edge\":\"east\"}],\"fluid\":true,\"output\":true,\"end\":\"void\"}]"));
        ends(List.of(pipe), List.of(), wout, voidPlan, 0, 6, 6);

        // ValidatorTest: a centrifuge on kovarex at (2,2), its own return loop, a supply from (6,1).
        PlacedEntity cent = with(pe("centrifuge", M, 2, 2, Dir.N), "recipe", "kovarex-enrichment-process");
        java.util.function.BiFunction<Integer, Integer, PlacedEntity> belt = (x, y) -> with(pe("fast-transport-belt", B, x, y, Dir.E), "net", 1);
        List<PlacedEntity> loop = List.of(with(pe("fast-inserter", I, 2, 5, Dir.N), "item", "uranium-235", "net", 1), belt.apply(2, 6), belt.apply(3, 6),
            with(pe("fast-inserter", I, 3, 5, Dir.S), "net", 1));
        List<PlacedEntity> supply = List.of(with(pe("fast-transport-belt", B, 6, 1, Dir.S), "net", 1), with(pe("fast-transport-belt", B, 6, 2, Dir.S), "net", 1),
            with(pe("fast-transport-belt", B, 6, 3, Dir.S), "net", 1), with(pe("fast-inserter", I, 5, 3, Dir.E), "net", 1));
        Pl none = new Pl(null, "null");
        List<PlacedEntity> ungated = cat(cat(List.of(cent), loop), supply);
        LoopGates g = gates(ungated, List.of(), none, "uranium-235");
        gates(g.getEntities(), g.getCircuitWires(), none, "uranium-235");
        gates(cat(cat(List.of(cent), loop), List.of(belt.apply(1, 6), with(pe("fast-inserter", I, 1, 7, Dir.N), "net", 1), pe("steel-chest", C, 1, 8, Dir.N))), List.of(), none, "uranium-235");
        gates(cat(List.of(cent), loop), List.of(), none, "uranium-235");
        // (The supply far off: out of wire reach of the loop; two supplies; a machine whose loop item is unknown.)
        List<PlacedEntity> far = new ArrayList<>(cat(List.of(cent), loop));
        for (int y = 1; y <= 30; y++) far.add(with(pe("fast-transport-belt", B, 30, y, Dir.S), "net", 1));
        far.add(with(pe("fast-transport-belt", B, 30, 31, Dir.W), "net", 1));
        for (int x = 29; x >= 6; x--) far.add(with(pe("fast-transport-belt", B, x, 31, Dir.W), "net", 1));
        far.add(with(pe("fast-transport-belt", B, 5, 31, Dir.N), "net", 1));
        for (int y = 30; y >= 4; y--) far.add(with(pe("fast-transport-belt", B, 5, y, Dir.N), "net", 1));
        gates(far, List.of(), none, "uranium-235");
        List<PlacedEntity> two = new ArrayList<>(ungated);
        two.add(with(pe("fast-transport-belt", B, 0, 1, Dir.S), "net", 1)); two.add(with(pe("fast-transport-belt", B, 0, 2, Dir.S), "net", 1));
        two.add(with(pe("fast-inserter", I, 1, 2, Dir.E), "net", 1));
        gates(two, List.of(), none, "uranium-235");
        gates(ungated, List.of(), none, "iron-plate");

        // OverflowLastTest: a machine at (0,0)..(2,2); east an inserter onto belts to an overflow chest's port at (4,1);
        // west one onto a belt to a provider chest's port at (-2,0).
        PlacedEntity machine = with(pe("assembling-machine-2", M, 0, 0, Dir.N), "recipe", "iron-gear-wheel");
        PlacedEntity toOverflow = pe("inserter", I, 3, 0, Dir.W), toProvider = pe("inserter", I, -1, 0, Dir.E);
        List<PlacedEntity> base = List.of(machine, toOverflow, toProvider, pe("transport-belt", B, 4, 0, Dir.S), pe("transport-belt", B, 4, 1, Dir.S),
            pe("inserter", I, 4, 2, Dir.N), pe("steel-chest", C, 4, 3, Dir.N), pe("transport-belt", B, -2, 0, Dir.N), pe("inserter", I, -2, -1, Dir.S),
            pe("passive-provider-chest", C, -2, -2, Dir.N));
        List<OutputSpec> ov = List.of(outp(new Tile(4, 1), "iron-gear-wheel", 0.001, false, -1, true, false), outp(new Tile(-2, 0), "iron-gear-wheel", 0.1, false, -1, true, true));
        Map<String, Integer> l200 = Map.of("iron-gear-wheel", 200, "stone", 200);
        int b0 = list(base);
        Set<String> gearsSet = Set.of("iron-gear-wheel");
        overflowLast(base, b0, ov, gearsSet, l200);
        overflowLast(plus(base, pe("inserter", I, 5, 0, Dir.W)), b0, ov, gearsSet, l200);
        overflowLast(minus(base, toProvider), b0, ov, gearsSet, l200);
        overflowLast(base, b0, ov, Set.of(), l200);
        List<PlacedEntity> stoneOnly = new ArrayList<>();
        for (PlacedEntity x : base) stoneOnly.add(x.equals(toOverflow) ? with(x, "item", "stone") : x.equals(toProvider) ? with(x, "item", "iron-gear-wheel") : x);
        overflowLast(stoneOnly, b0, List.of(outp(new Tile(4, 1), "stone", 0.001, false, -1, true, false), ov.get(1)), new LinkedHashSet<>(List.of("stone", "iron-gear-wheel")), l200);
        List<PlacedEntity> gearsOnly = new ArrayList<>();
        for (PlacedEntity x : base) gearsOnly.add(x.equals(toProvider) ? with(x, "item", "iron-stick") : x);
        overflowLast(gearsOnly, b0, ov, gearsSet, l200);
        // (An underground on the way: the base game's express one, 10 tiles under.)
        List<PlacedEntity> under = List.of(machine, toOverflow, toProvider, pe("express-transport-belt", B, 4, 0, Dir.S), pe("express-underground-belt", Kind.UG_IN, 4, 1, Dir.S),
            pe("express-underground-belt", Kind.UG_OUT, 4, 11, Dir.S), pe("express-transport-belt", B, 4, 12, Dir.S), pe("inserter", I, 4, 13, Dir.N), pe("steel-chest", C, 4, 14, Dir.N),
            pe("transport-belt", B, -2, 0, Dir.N), pe("inserter", I, -2, -1, Dir.S), pe("passive-provider-chest", C, -2, -2, Dir.N));
        List<OutputSpec> uo = List.of(outp(new Tile(4, 12), "iron-gear-wheel", 0.001, false, -1, true, false), ov.get(1));
        int bu = list(under);
        overflowLast(under, bu, uo, gearsSet, l200);
        Map<String, List<String>> gears = Map.of("iron-gear-wheel", List.of("iron-gear-wheel"), "transport-belt", List.of("transport-belt"));
        providerLevel(under, bu, uo, l200, gears);
        PlacedEntity toUser = pe("inserter", I, 0, 3, Dir.N);
        PlacedEntity user = with(pe("assembling-machine-2", M, 0, 4, Dir.N), "recipe", "transport-belt");
        OverflowLast pr = providerLevel(plus(base, toUser, user), b0, ov, l200, gears);
        overflowLast(pr.getEntities(), b0, ov, gearsSet, l200);
        providerLevel(base, b0, ov, l200, gears);
        providerLevel(plus(base, toUser, user), b0, ov, l200, Map.of("iron-gear-wheel", List.of("iron-gear-wheel", "iron-stick")));
        providerLevel(plus(base, with(toUser, "item", "iron-stick"), user), b0, ov, l200, gears);
        List<PlacedEntity> handed = plus(minus(base, toProvider), toUser, user);
        List<OutputSpec> sinkOnly = List.of(ov.get(0));
        Map<String, Integer> perCraft = Map.of("transport-belt|iron-gear-wheel", 1);
        afterUser(handed, b0, List.of(), sinkOnly, Set.of(), perCraft);
        afterUser(handed, b0, List.of(), sinkOnly, gearsSet, perCraft);
        afterUser(handed, b0, List.of(), sinkOnly, Set.of(), Map.of());
        afterUser(minus(handed, toUser), b0, List.of(), sinkOnly, Set.of(), perCraft);
        List<PlacedEntity> set = new ArrayList<>();
        for (PlacedEntity x : handed) set.add(x.equals(toOverflow) ? with(x, "logistic", new CircuitCondition("iron-gear-wheel", ">", 200, false)) : x);
        afterUser(set, b0, List.of(), sinkOnly, Set.of(), perCraft);
        List<PlacedEntity> busy = new ArrayList<>();
        for (PlacedEntity x : handed) busy.add(x.equals(user) ? with(x, "circuit", new CircuitCondition("signal-A", ">", 0, false)) : x);
        afterUser(busy, b0, List.of(), sinkOnly, Set.of(), perCraft);
        // (Two users with a craft's worth each; a wire already on the user.)
        List<PlacedEntity> twoUsers = plus(handed, pe("inserter", I, 1, 3, Dir.N));
        afterUser(twoUsers, b0, List.of(), sinkOnly, Set.of(), perCraft);
        afterUser(handed, b0, List.of(new kotlin.Triple<>(handed.indexOf(user), handed.indexOf(toUser), GameConstants.WIRE_RED)), sinkOnly, Set.of(), perCraft);
        // A maker twelve tiles wide: out of reach, then wired through two inserters between.
        PlacedEntity big = with(machine, "w", 12, "h", 12);
        PlacedEntity east = pe("inserter", I, 12, 0, Dir.W), south = pe("inserter", I, 0, 12, Dir.N);
        List<PlacedEntity> wide = List.of(big, east, south, with(user, "y", 13), pe("transport-belt", B, 13, 0, Dir.S), pe("transport-belt", B, 13, 1, Dir.S),
            pe("inserter", I, 13, 2, Dir.N), pe("steel-chest", C, 13, 3, Dir.N));
        List<OutputSpec> sink = List.of(outp(new Tile(13, 1), "iron-gear-wheel", 0.001, false, -1, true, false));
        int bw = list(wide);
        afterUser(wide, bw, List.of(), sink, Set.of(), perCraft);
        afterUser(plus(wide, pe("inserter", I, 12, 7, Dir.E), pe("inserter", I, 7, 12, Dir.S)), bw, List.of(), sink, Set.of(), perCraft);
        // Provider bars: a chest without a limit gets one, a limit already there is kept.
        bars(base, b0, ov, 2);
        List<PlacedEntity> had = new ArrayList<>();
        for (PlacedEntity x : base) had.add(x.getName().equals("passive-provider-chest") ? with(x, "bar", 5) : x);
        bars(had, b0, ov, 2);
        bars(base, b0, List.of(ov.get(0)), 3);
        // fluidVoidAt in the base game: nothing there destroys a fluid; machines with fluid boxes, and with none.
        for (Dir d : Dir.getEntries()) {
            voidAt("chemical-plant", "sulfuric-acid", new Tile(10, 10), d);
            voidAt("storage-tank", "x", new Tile(10, 10), d);
            voidAt("assembling-machine-1", "iron-gear-wheel", new Tile(10, 10), d);
            voidAt("no-such-building", "x", new Tile(10, 10), d);
        }
        // Drains on a source belt (0,2) -> (5,2) ending nowhere: two bacteria on its lanes (two spoil results: a
        // blacklist), or yumako alone (a filter); room beside its end, only after a belt on, none, a box too small.
        int jd = job(jobWith(job, "spoilage", "{\"mode\":\"drain\"}"));
        int jd2 = job(jobWith(jobWith(job, "spoilage", "{\"mode\":\"drain\",\"chest\":\"wooden-chest\"}"), "inserters", "{\"allowed\":[\"bulk-inserter\",\"fast-inserter\"]}"));
        gPlan = decodePlan(plan("[]"));
        List<PlacedEntity> line = new ArrayList<>();
        for (int x = 0; x <= 5; x++) line.add(pe("transport-belt", B, x, 2, Dir.E));
        List<SourceSpec> bacteria = List.of(new SourceSpec(new Tile(0, 2), "iron-bacteria", 1.0, false, 0, -1, false),
            new SourceSpec(new Tile(0, 2), "copper-bacteria", 1.0, false, 1, -1, false));
        List<SourceSpec> yumako = List.of(new SourceSpec(new Tile(0, 2), "yumako", 1.0, false, -1, -1, false));
        for (List<SourceSpec> srcs : List.of(bacteria, yumako)) for (int k : new int[] {jd, jd2}) {
            ValidationSpec spec = TrialKt.validationSpec(gData, gPlan, config(k), new Placement(10, 10, List.of()), srcs, false, Set.of(), List.of());
            drains(line, k, 10, 10, Set.of(), spec);
            drains(line, k, 10, 10, Set.of(new Tile(5, 1), new Tile(5, 3), new Tile(7, 2)), spec);
            drains(line, k, 10, 10, Set.of(new Tile(5, 1), new Tile(5, 3), new Tile(7, 2), new Tile(6, 1), new Tile(6, 3), new Tile(8, 2)), spec);
            drains(line, k, 7, 4, Set.of(), spec);
        }
        gPlan = null;
        endGroup(out, "unit");
    }

    public static void main(String[] args) throws Exception {
        List<Path> files = new ArrayList<>();
        try (var s = Files.list(Path.of(args[0]))) { s.filter(p -> p.toString().endsWith(".json.gz")).forEach(files::add); }
        Collections.sort(files);
        StringBuilder out = new StringBuilder("{\"groups\":[\n");
        boolean first = true;
        for (Path f : files) { trialFile(out, first, f); first = false; }
        unitCases(out, "src/test/resources/jobs/t1.json");
        // Pyanodon blocks (factory runs' saved layouts, when solves/ has them): local sinks and voids, belt readers and
        // catalysts' gates, a cracker.
        String solves = args.length > 2 ? args[2] : "solves";
        if (new File(solves, "py-science-pack-4_s4/resume").isDirectory()) pyBlocks(out, solves + "/py-science-pack-4_s4", new int[] {20, 24, 37, 15});
        if (new File(solves, "logi_L1/resume").isDirectory()) pyBlocks(out, solves + "/logi_L1", new int[] {7, 11});
        if (new File(solves, "chem_L1/resume").isDirectory()) pyBlocks(out, solves + "/chem_L1", new int[] {2});
        out.append("]}\n");
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(args[1])), "UTF-8")) { o.write(out.toString()); }
    }
}
