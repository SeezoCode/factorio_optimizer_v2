// Calls of the Kotlin version's machine column templates (src/main/kotlin/blocks/Templates.kt) for the Rust port's
// parity test (crates/fo-core/tests/template_parity.rs): layouts, columnRecipes, columnCapacity and columnMachine, each
// with its arguments, its result and the lines it passed to its note callback.
//  - "tests": the cases of the Kotlin tests (TemplateTest.kt, FactoryTest.kt) on recipes.json as TestData loads it,
//    plans built with handTuning, plus variations that reach the other styles, branches and refusals;
//  - name|job|plan golden (or "-"): a factory job as runFactory runs it with templates on: columnRecipes of its plan,
//    the split, local sinks and robot links, each block's plan, and layouts of the blocks of one recipe (and of the
//    first two mixed ones) with the block's configuration (blockConfigOf at the split box's aspect).
// Records, in order:
//  - setup {id, data, job}: the game data (job: the job text the data was prepared for, as Main does; null: as loaded);
//  - config {id, setup, config}: a configuration as the Kotlin version writes it;
//  - plan {id, plan | golden}: a plan, inline or the "plan" of a plan golden (tests/golden/plans);
//  - layouts {name, config, aspect, plan, result, notes} (aspect, when not null, replaces config.box.aspect);
//  - columnRecipes {config, plan, args: [maxIngredients, minMachines, minCap, columns], result};
//  - columnCapacity {config, plan, recipe, take, margin, modules, result}: of the machines of the recipe (their first
//    [take] when not null);
//  - columnMachine {plan, result}: per machine of the plan.
// Run (tests/golden/make.sh) with -XX:+UnlockExperimentalVMOptions -XX:hashCode=2, as the other dumps.
import blocks.*;
import config.*;
import data.*;
import geom.*;
import plan.*;
import search.TrialResult;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

public class TemplateDump {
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

    /** As SplitDump: maps as {"$map": [[k, v], ...]}, collections as lists, objects as their fields, tiles as [x, y]. */
    static void json(StringBuilder b, Object o, int depth, boolean compact) throws Exception {
        if (o == null) { b.append("null"); return; }
        if (o instanceof String s) { b.append(q(s)); return; }
        if (o instanceof Boolean || o instanceof Integer || o instanceof Long || o instanceof Short || o instanceof Byte) { b.append(o); return; }
        if (o instanceof Double x) { b.append(d(x)); return; }
        if (o instanceof Float x) { b.append(d(x.doubleValue())); return; }
        if (o instanceof Character c) { b.append(q(c.toString())); return; }
        if (o instanceof Enum<?> e) { b.append(q(e.name())); return; }
        if (o instanceof Tile t) { b.append("[").append(t.getX()).append(",").append(t.getY()).append("]"); return; }
        if (depth > 30) throw new IllegalStateException("too deep at " + o.getClass());
        Class<?> c = o.getClass();
        if (o instanceof Map<?, ?> m) {
            b.append("{\"$map\":[");
            int i = 0;
            for (var e : m.entrySet()) {
                b.append(i++ == 0 ? "[" : ",[");
                json(b, e.getKey(), depth + 1, false);
                b.append(",");
                json(b, e.getValue(), depth + 1, false);
                b.append("]");
            }
            b.append("]}");
        } else if (o instanceof Iterable<?> it) {
            b.append("[");
            int i = 0;
            for (Object x : it) { if (i++ > 0) b.append(","); json(b, x, depth + 1, false); }
            b.append("]");
        } else {
            // (compact: an entity, its null and false fields left out; the reader takes them as such.)
            b.append("{");
            int i = 0;
            for (Class<?> k = c; k != null && k != Object.class; k = k.getSuperclass()) {
                for (Field f : k.getDeclaredFields()) {
                    if (Modifier.isStatic(f.getModifiers()) || f.isSynthetic()) continue;
                    f.setAccessible(true);
                    Object v = f.get(o);
                    if (compact && (v == null || Boolean.FALSE.equals(v))) continue;
                    b.append(i++ == 0 ? "" : ",").append(q(f.getName())).append(":");
                    json(b, v, depth + 1, false);
                }
            }
            b.append("}");
        }
    }
    static String json(Object o) throws Exception { StringBuilder b = new StringBuilder(); json(b, o, 0, false); return b.toString(); }

    static String planJson(ProductionPlan p) { return RunConfigurationKt.getStrictJson().encodeToString(ProductionPlan.Companion.serializer(), p); }
    static ProductionPlan planOf(String s) { return RunConfigurationKt.getStrictJson().decodeFromString(ProductionPlan.Companion.serializer(), s); }
    static String configJson(RunConfiguration c) { return RunConfigurationKt.getStrictJson().encodeToString(RunConfiguration.Companion.serializer(), c); }

    static Writer out;
    static int records = 0;
    static final Map<String, Integer> counts = new TreeMap<>();
    static final Map<String, Integer> noteCounts = new TreeMap<>();
    static void record(String fn, String body) throws IOException {
        out.write((records++ == 0 ? "" : ",\n") + "{\"fn\":" + q(fn) + (body.isEmpty() ? "" : "," + body) + "}");
        counts.merge(fn, 1, Integer::sum);
    }

    static int ids = 0;
    static String setup(String data, String job) throws IOException {
        String id = "s" + ids++;
        record("setup", "\"id\":" + q(id) + ",\"data\":" + q(data) + ",\"job\":" + (job == null ? "null" : q(job)));
        return id;
    }
    static String config(String setup, RunConfiguration c) throws IOException {
        String id = "c" + ids++;
        record("config", "\"id\":" + q(id) + ",\"setup\":" + q(setup) + ",\"config\":" + configJson(c));
        return id;
    }
    static String plan(ProductionPlan p) throws IOException {
        String id = "p" + ids++;
        record("plan", "\"id\":" + q(id) + ",\"plan\":" + planJson(p));
        return id;
    }
    static String planGolden(String golden) throws IOException {
        String id = "p" + ids++;
        record("plan", "\"id\":" + q(id) + ",\"golden\":" + q(golden));
        return id;
    }

    static String trial(TrialResult t) throws Exception {
        StringBuilder b = new StringBuilder("{\"success\":").append(t.getSuccess()).append(",\"w\":").append(t.getW()).append(",\"h\":").append(t.getH())
            .append(",\"seed\":").append(t.getSeed()).append(",\"score\":").append(d(t.getScore())).append(",\"stage\":").append(q(t.getStage()))
            .append(",\"notes\":").append(json(t.getNotes())).append(",\"sources\":").append(json(t.getSources())).append(",\"outputs\":").append(json(t.getOutputs()))
            .append(",\"placement\":").append(json(t.getPlacement())).append(",\"layoutW\":").append(t.getLayout().getW()).append(",\"layoutH\":").append(t.getLayout().getH())
            .append(",\"wires\":").append(json(t.getLayout().getWires())).append(",\"label\":").append(q(t.getLayout().getLabel()))
            .append(",\"tiles\":").append(t.getLayout().getTiles().size()).append(",\"circuitWires\":").append(t.getLayout().getCircuitWires().size())
            .append(",\"entities\":[");
        int i = 0;
        for (PlacedEntity e : t.getLayout().getEntities()) { b.append(i++ == 0 ? "\n" : ",\n"); json(b, e, 0, true); }
        return b.append("]}").toString();
    }

    /** One layouts call: its result and notes, recorded; the layouts. */
    static List<TrialResult> layouts(String name, String cid, RunConfiguration c, Double aspect, String pid, RootData data, ProductionPlan p) throws Exception {
        List<String> notes = new ArrayList<>();
        long t0 = System.currentTimeMillis();
        List<TrialResult> ts;
        String result;
        try {
            ts = Templates.INSTANCE.layouts(data, c, p, s -> { notes.add(s); return kotlin.Unit.INSTANCE; });
            StringBuilder b = new StringBuilder("[");
            for (int i = 0; i < ts.size(); i++) b.append(i == 0 ? "" : ",\n").append(trial(ts.get(i)));
            result = b.append("]").toString();
        } catch (Exception e) {
            ts = List.of();
            result = "{\"error\":" + q(e.toString()) + "}";
        }
        for (String n : notes) noteCounts.merge(n.replaceAll("[0-9.]+", "#").replaceAll("\\(.*", "("), 1, Integer::sum);
        for (TrialResult t : ts) for (String n : t.getNotes()) noteCounts.merge("result: " + n.replaceAll("template: ", "").replaceAll(" of [0-9]+ .*\\), headers", ", headers").replaceAll("headers [A-Z]+/[A-Z]+", "headers"), 1, Integer::sum);
        record("layouts", "\"name\":" + q(name) + ",\"config\":" + q(cid) + ",\"aspect\":" + (aspect == null ? "null" : d(aspect)) + ",\"plan\":" + q(pid)
            + ",\"notes\":" + json(notes) + ",\"result\":" + result);
        System.err.printf("  %s: %d layouts %s in %d ms %s%n", name, ts.size(), ts.stream().map(t -> t.getW() + "x" + t.getH()).toList(), System.currentTimeMillis() - t0, notes);
        return ts;
    }

    static Map<String, Integer> columnRecipes(String cid, RunConfiguration c, String pid, ProductionPlan p, int maxIngredients, int minMachines, int minCap, int columns) throws Exception {
        Map<String, Integer> r = Templates.INSTANCE.columnRecipes(p, c, maxIngredients, minMachines, minCap, columns);
        record("columnRecipes", "\"config\":" + q(cid) + ",\"plan\":" + q(pid) + ",\"args\":[" + maxIngredients + "," + minMachines + "," + minCap + "," + columns + "],\"result\":" + json(r));
        return r;
    }

    /** columnMachine of every machine of [p], and columnCapacity of its recipes whose machines all fit a column. */
    static void capacities(String cid, RunConfiguration c, String pid, ProductionPlan p, double[][] variants) throws Exception {
        StringBuilder b = new StringBuilder("[");
        for (MachineInstance m : p.getMachines()) b.append(b.length() == 1 ? "" : ",").append(Templates.INSTANCE.columnMachine(m));
        record("columnMachine", "\"plan\":" + q(pid) + ",\"result\":" + b + "]");
        counts.merge("columnMachine calls", p.getMachines().size(), Integer::sum);
        Map<String, List<MachineInstance>> byRecipe = new LinkedHashMap<>();
        for (MachineInstance m : p.getMachines()) byRecipe.computeIfAbsent(m.getRecipe(), k -> new ArrayList<>()).add(m);
        for (var e : byRecipe.entrySet()) {
            List<MachineInstance> ms = e.getValue();
            if (!ms.stream().allMatch(Templates.INSTANCE::columnMachine)) continue;
            for (double[] v : variants) {
                Integer take = v.length > 2 ? Integer.valueOf((int) v[2]) : null;
                List<MachineInstance> sub = take == null ? ms : ms.subList(0, Math.min(take, ms.size()));
                int cap = Templates.INSTANCE.columnCapacity(sub, c, v[0], (int) v[1]);
                record("columnCapacity", "\"config\":" + q(cid) + ",\"plan\":" + q(pid) + ",\"recipe\":" + q(e.getKey()) + ",\"take\":" + (take == null ? "null" : take)
                    + ",\"margin\":" + d(v[0]) + ",\"modules\":" + (int) v[1] + ",\"result\":" + cap);
            }
        }
    }

    // ---- The Kotlin tests' plans and their edits (TemplateTest.kt), on the plan's JSON.

    static JsonObject obj(ProductionPlan p) { return JsonParser.parseString(planJson(p)).getAsJsonObject(); }
    static boolean flag(JsonObject o, String k) { return o.has(k) && o.get(k).getAsBoolean(); }
    static Integer intOrNull(JsonObject o, String k) { return o.has(k) && !o.get(k).isJsonNull() ? o.get(k).getAsInt() : null; }
    static JsonObject portJson(int id, String item, String edge, boolean output) {
        JsonObject spec = new JsonObject(); spec.addProperty("name", item); spec.addProperty("edge", edge);
        JsonArray specs = new JsonArray(); specs.add(spec);
        JsonObject port = new JsonObject(); port.addProperty("id", id); port.addProperty("item", item); port.add("specs", specs); port.addProperty("output", output);
        return port;
    }
    static JsonObject terminalJson(int id, String role, String item, double rate, int port) {
        JsonObject t = new JsonObject(); t.addProperty("id", id); t.addProperty("role", role); t.addProperty("item", item); t.addProperty("rate", rate);
        t.addProperty("k", 1); t.addProperty("port", port);
        return t;
    }

    /** As TemplateTest.withSplitPort: one more port of [item] on [edge] taking [rate] of what its first port of that item carries. */
    static ProductionPlan withSplitPort(ProductionPlan base, String item, boolean output, String edge, double rate) {
        JsonObject p = obj(base);
        JsonArray ports = p.getAsJsonArray("ports"), terms = p.getAsJsonArray("terminals"), nets = p.getAsJsonArray("nets");
        int first = -1;
        for (JsonElement e : ports) { JsonObject o = e.getAsJsonObject(); if (o.get("item").getAsString().equals(item) && flag(o, "output") == output) { first = o.get("id").getAsInt(); break; } }
        int extra = ports.size(), tid = terms.size();
        for (JsonElement e : terms) { JsonObject o = e.getAsJsonObject(); Integer port = intOrNull(o, "port"); if (port != null && port == first) o.addProperty("rate", o.get("rate").getAsDouble() - rate); }
        ports.add(portJson(extra, item, edge, output));
        terms.add(terminalJson(tid, output ? "OUTPUT" : "SOURCE", item, rate, extra));
        for (JsonElement e : nets) { JsonObject o = e.getAsJsonObject(); if (o.get("item").getAsString().equals(item)) o.getAsJsonArray("terminals").add(tid); }
        return planOf(p.toString());
    }

    /** As TemplateTest's pass-through cases: [extra] more of [item] in at its first input port, leaving on [edge]. */
    static ProductionPlan withPass(ProductionPlan base, String item, String edge, double extra) {
        JsonObject p = obj(base);
        JsonArray ports = p.getAsJsonArray("ports"), terms = p.getAsJsonArray("terminals"), nets = p.getAsJsonArray("nets");
        int in = -1;
        for (JsonElement e : ports) { JsonObject o = e.getAsJsonObject(); if (!flag(o, "output") && o.get("item").getAsString().equals(item)) { in = o.get("id").getAsInt(); break; } }
        int pass = ports.size(), tid = terms.size();
        for (JsonElement e : terms) { JsonObject o = e.getAsJsonObject(); Integer port = intOrNull(o, "port"); if (port != null && port == in) o.addProperty("rate", o.get("rate").getAsDouble() + extra); }
        ports.add(portJson(pass, item, edge, true));
        terms.add(terminalJson(tid, "OUTPUT", item, extra, pass));
        for (JsonElement e : nets) {
            JsonObject o = e.getAsJsonObject();
            if (o.get("item").getAsString().equals(item)) { o.getAsJsonArray("terminals").add(tid); o.addProperty("flow", o.get("flow").getAsDouble() + extra); break; }
        }
        return planOf(p.toString());
    }

    /** The first ports of [a] and [b] paired (one belt, a lane each). */
    static ProductionPlan paired(ProductionPlan base, String a, String b) {
        JsonObject p = obj(base);
        JsonObject pa = null, pb = null;
        for (JsonElement e : p.getAsJsonArray("ports")) {
            JsonObject o = e.getAsJsonObject();
            if (pa == null && o.get("item").getAsString().equals(a)) pa = o;
            if (pb == null && o.get("item").getAsString().equals(b)) pb = o;
        }
        int ia = pa.get("id").getAsInt(), ib = pb.get("id").getAsInt();
        pa.addProperty("pairWith", ib); pb.addProperty("pairWith", ia);
        return planOf(p.toString());
    }

    /** One more port of [item] ([fluid]) with a terminal, its net left as it is (the template refuses it first). */
    static ProductionPlan withStrayPort(ProductionPlan base, String item, boolean output, boolean fluid, String edge) {
        JsonObject p = obj(base);
        JsonArray ports = p.getAsJsonArray("ports"), terms = p.getAsJsonArray("terminals");
        JsonObject port = portJson(ports.size(), item, edge, output);
        port.addProperty("fluid", fluid);
        terms.add(terminalJson(terms.size(), output ? "OUTPUT" : "SOURCE", item, 1.0, ports.size()));
        ports.add(port);
        return planOf(p.toString());
    }

    /** Every port of [item] marked [fluid]. */
    static ProductionPlan withFluidFlag(ProductionPlan base, String item, boolean fluid) {
        JsonObject p = obj(base);
        for (JsonElement e : p.getAsJsonArray("ports")) { JsonObject o = e.getAsJsonObject(); if (o.get("item").getAsString().equals(item)) o.addProperty("fluid", fluid); }
        return planOf(p.toString());
    }

    /** A sink terminal for the first machine's product. */
    static ProductionPlan withSink(ProductionPlan base) {
        JsonObject p = obj(base);
        JsonArray terms = p.getAsJsonArray("terminals");
        JsonObject m = p.getAsJsonArray("machines").get(0).getAsJsonObject();
        JsonObject t = new JsonObject(); t.addProperty("id", terms.size()); t.addProperty("role", "SINK"); t.addProperty("item", m.get("product").getAsString());
        t.addProperty("rate", 0.1); t.addProperty("k", 1);
        terms.add(t);
        return planOf(p.toString());
    }

    static String setupKt;
    static RootData kd;
    static Tuning hand;

    static RunConfiguration cfg(String json) { return RunConfiguration.Companion.parse(json); }
    static String targets(String item, double rate) { return "\"targets\":[{\"name\":" + q(item) + ",\"amount\":" + rate + "}]"; }
    /** TemplateTest.job: [item] at [rate] from [input], ports on the given edges; [extra] more fields. */
    static String job(String item, double rate, String input, String inEdge, String outEdge, String extra) {
        return "{" + targets(item, rate) + ",\"sources\":[{\"name\":" + q(input) + ",\"edge\":" + q(inEdge) + "}],\"outputs\":[{\"name\":" + q(item) + ",\"edge\":" + q(outEdge) + "}]"
            + (extra.isEmpty() ? "" : "," + extra) + "}";
    }
    /** TemplateTest.assembly: [item] in assembler 3s from raw [inputs] (item, edge). */
    static String assembly(String item, double rate, String[][] inputs, String outEdge, String extra) {
        StringBuilder raw = new StringBuilder(), src = new StringBuilder();
        for (String[] i : inputs) {
            raw.append(raw.length() == 0 ? "" : ",").append(q(i[0]));
            src.append(src.length() == 0 ? "" : ",").append("{\"name\":").append(q(i[0])).append(",\"edge\":").append(q(i[1])).append("}");
        }
        return "{" + targets(item, rate) + ",\"machines\":[\"assembling-machine-3\"],\"raw_resources\":[" + raw + "],\"sources\":[" + src + "],\"outputs\":[{\"name\":" + q(item)
            + ",\"edge\":" + q(outEdge) + "}]" + (extra.isEmpty() ? "" : "," + extra) + "}";
    }

    /** A test case: [json]'s plan (edited by [edit]), its layouts, and columnRecipes and capacities of the plan. */
    interface Edit { ProductionPlan apply(ProductionPlan p) throws Exception; }
    static void ktCase(String name, String json, Edit edit) throws Exception {
        RunConfiguration c;
        ProductionPlan p;
        try {
            c = cfg(json);
            LoaderKt.loadRootData("recipes.json");
            p = PlanKt.buildPlan(kd, c, hand);
            if (edit != null) p = edit.apply(p);
        } catch (Exception e) {
            System.err.println("  " + name + ": no case: " + e);
            return;
        }
        String cid = config(setupKt, c);
        String pid = plan(p);
        layouts(name, cid, c, null, pid, kd, p);
        columnRecipes(cid, c, pid, p, 4, 1, 1, 1);
        capacities(cid, c, pid, p, new double[][]{{0.95, 1}, {1.0, 2}, {0.95, 2, 5}});
    }

    static void tests() throws Exception {
        kd = LoaderKt.loadRootData("recipes.json");
        setupKt = setup("recipes.json", null);
        hand = new Tuning().withOverrides((kotlinx.serialization.json.JsonObject) kotlinx.serialization.json.Json.Default.parseToJsonElement(
            "{\"planner\": {\"max_utilization\": 1.0}, \"place\": {\"duos\": false}}"));
        String[][] edges = {{"west", "east"}, {"north", "north"}, {"south", "west"}, {"east", "east"}};
        for (String[] e : edges) ktCase("iron_" + e[0] + "_" + e[1], job("iron-plate", 12.5, "iron-ore", e[0], e[1], ""), null);
        ktCase("copper_pass", job("copper-plate", 10.0, "copper-ore", "north", "east", ""), p -> withPass(p, "copper-ore", "south", 6.0));
        String iron = job("iron-plate", 12.5, "iron-ore", "west", "north", "");
        ktCase("iron_two_out", iron, p -> withSplitPort(p, "iron-plate", true, "east", 5.0));
        ktCase("iron_two_in", iron, p -> withSplitPort(p, "iron-ore", false, "south", 6.0));
        ktCase("iron_two_in_two_out", iron, p -> withSplitPort(withSplitPort(p, "iron-ore", false, "south", 6.0), "iron-plate", true, "east", 5.0));
        ktCase("iron_three_out", job("iron-plate", 18.0, "iron-ore", "west", "east", ""),
            p -> withSplitPort(withSplitPort(p, "iron-plate", true, "north", 3.0), "iron-plate", true, "east", 2.5));
        ktCase("steel_three_in", job("steel-plate", 2.5, "iron-plate", "east", "west", ""), p -> {
            p = withSplitPort(withSplitPort(p, "iron-plate", false, "east", 4.0), "iron-plate", false, "east", 3.0);
            return withSplitPort(withSplitPort(p, "steel-plate", true, "south", 0.8), "steel-plate", true, "west", 0.5);
        });
        ktCase("iron_both_ends", iron, p -> withSplitPort(withSplitPort(p, "iron-plate", true, "south", 2.0), "iron-plate", true, "north", 1.0));
        ktCase("gears_slow", job("iron-gear-wheel", 5.0, "iron-plate", "west", "south", ""), null);
        ktCase("gears", job("iron-gear-wheel", 5.0, "iron-plate", "west", "south",
            "\"machine\":\"assembling-machine-1\",\"machines\":[\"assembling-machine-1\",\"electric-furnace\"],\"research\":{\"inserter_capacity\":7}"), null);
        String beacons = "\"research\":{\"inserter_capacity\":7},\"beacons\":{\"machine_modules\":[\"productivity-module-3\",\"productivity-module-3\"]}";
        for (String[] e : new String[][]{{"west", "east"}, {"north", "south"}})
            ktCase("iron_beacons_" + e[0] + "_" + e[1], job("iron-plate", 24.0, "iron-ore", e[0], e[1], beacons), null);
        String red = assembly("automation-science-pack", 2.0, new String[][]{{"copper-plate", "west"}, {"iron-gear-wheel", "north"}}, "east", "");
        ktCase("red_science", red, null);
        ktCase("red_science_four_in", red, p -> withSplitPort(withSplitPort(p, "copper-plate", false, "south", 0.8), "iron-gear-wheel", false, "west", 0.7));
        String redWest = assembly("automation-science-pack", 2.0, new String[][]{{"copper-plate", "west"}, {"iron-gear-wheel", "west"}}, "east", "");
        ktCase("red_science_pair", redWest, p -> paired(p, "copper-plate", "iron-gear-wheel"));
        ktCase("steel_big_port", job("steel-plate", 4.4, "iron-plate", "west", "east", ""), p -> withSplitPort(p, "iron-plate", false, "south", 2.0));
        String engine = assembly("engine-unit", 0.5, new String[][]{{"steel-plate", "west"}, {"iron-gear-wheel", "west"}, {"pipe", "north"}}, "east", "");
        ktCase("engines", engine, null);
        ktCase("engines_two_out", engine, p -> withSplitPort(p, "engine-unit", true, "south", 0.2));
        ktCase("robot_frames", assembly("flying-robot-frame", 0.5,
            new String[][]{{"electric-engine-unit", "west"}, {"battery", "west"}, {"steel-plate", "north"}, {"electronic-circuit", "east"}}, "south", ""), null);
        ktCase("red_science_wide", assembly("automation-science-pack", 8.0, new String[][]{{"copper-plate", "west"}, {"iron-gear-wheel", "west"}}, "east",
            "\"belt_tier\":\"basic\""), null);
        ktCase("stone_furnaces", "{" + targets("iron-plate", 6.0) + ",\"machines\":[\"stone-furnace\"],\"sources\":[{\"name\":\"iron-ore\",\"edge\":\"west\"},{\"name\":\"coal\",\"edge\":\"north\"}],"
            + "\"outputs\":[{\"name\":\"iron-plate\",\"edge\":\"east\"}]}", null);
        ktCase("em_plants", "{" + targets("advanced-circuit", 4.0) + ",\"machines\":[\"electromagnetic-plant\"],\"raw_resources\":[\"plastic-bar\",\"copper-cable\",\"electronic-circuit\"],"
            + "\"research\":{\"inserter_capacity\":7},\"sources\":[{\"name\":\"plastic-bar\",\"edge\":\"west\"},{\"name\":\"copper-cable\",\"edge\":\"west\"},{\"name\":\"electronic-circuit\",\"edge\":\"north\"}],"
            + "\"outputs\":[{\"name\":\"advanced-circuit\",\"edge\":\"east\"}]}", null);
        ktCase("red_science_pass", red, p -> withPass(p, "iron-gear-wheel", "south", 3.0));
        ktCase("iron_short_only", job("iron-plate", 12.5, "iron-ore", "west", "east", "\"inserters\":{\"allowed\":[\"inserter\",\"fast-inserter\"]}"), null);
        String foundry = "{" + targets("iron-plate", 20.0) + ",\"machines\":[\"foundry\"],\"raw_resources\":[\"molten-iron\"],\"research\":{\"inserter_capacity\":7},"
            + "\"inserters\":{\"allowed\":[\"inserter\",\"long-handed-inserter\",\"fast-inserter\",\"bulk-inserter\"]},"
            + "\"sources\":[{\"name\":\"molten-iron\",\"edge\":\"west\"}],\"outputs\":[{\"name\":\"iron-plate\",\"edge\":\"east\"}]}";
        ktCase("foundry_cast", foundry, null);
        String plastic = "{" + targets("plastic-bar", 6.0) + ",\"machines\":[\"chemical-plant\"],\"raw_resources\":[\"petroleum-gas\",\"coal\"],"
            + "\"sources\":[{\"name\":\"petroleum-gas\",\"edge\":\"north\"},{\"name\":\"coal\",\"edge\":\"west\"}],\"outputs\":[{\"name\":\"plastic-bar\",\"edge\":\"east\"}]}";
        ktCase("plastic", plastic, null);
        ktCase("mixed_t3", Files.readString(Path.of("src/test/resources/jobs/t3.json")), null);
        // FactoryTest: the recipes a split keeps apart.
        ktCase("circuits_gears", "{\"targets\":[{\"name\":\"electronic-circuit\",\"amount\":6.0},{\"name\":\"iron-gear-wheel\",\"amount\":2.0}],"
            + "\"sources\":[{\"name\":\"iron-ore\",\"edge\":\"west\"},{\"name\":\"copper-ore\",\"edge\":\"west\"}],\"blocks\":{\"max_machines\":20}}", null);
        ktCase("red_science_raw", "{" + targets("automation-science-pack", 1.5) + ",\"machines\":[\"assembling-machine-3\"],\"raw_resources\":[\"iron-plate\",\"copper-plate\"],"
            + "\"sources\":[{\"name\":\"iron-plate\",\"edge\":\"west\"},{\"name\":\"copper-plate\",\"edge\":\"west\"}],\"outputs\":[{\"name\":\"automation-science-pack\",\"edge\":\"east\"}],"
            + "\"blocks\":{\"max_machines\":6,\"size_by\":\"machines\"}}", null);

        // Variations: every refusal, and the styles and branches the tests above leave out.
        ktCase("v_no_ring", job("iron-plate", 12.5, "iron-ore", "west", "east", "\"ports_on_ring\":false"), null);
        ktCase("v_heat", job("iron-plate", 12.5, "iron-ore", "west", "east", "\"heat\":{\"mode\":\"pipes\"}"), null);
        ktCase("v_sink", iron, TemplateDump::withSink);
        ktCase("v_span_port", "{" + targets("iron-plate", 12.5) + ",\"sources\":[{\"name\":\"iron-ore\",\"edge\":\"west\",\"from\":2,\"to\":8}],\"outputs\":[{\"name\":\"iron-plate\",\"edge\":\"east\"}]}", null);
        ktCase("v_fluid_port", iron, p -> withStrayPort(p, "water", false, true, "north"));
        ktCase("v_no_fluid_port", plastic, p -> withFluidFlag(p, "petroleum-gas", false));
        ktCase("v_other_input", iron, p -> withStrayPort(p, "coal", false, false, "south"));
        ktCase("v_other_output", iron, p -> withStrayPort(p, "stone", true, false, "south"));
        ktCase("v_port_over_belt", job("iron-plate", 20.0, "iron-ore", "west", "east", "\"belt_tier\":\"basic\""), null);
        ktCase("v_pair_sides", red, p -> paired(p, "copper-plate", "iron-gear-wheel"));
        ktCase("v_pair_and_port", redWest, p -> withSplitPort(paired(p, "copper-plate", "iron-gear-wheel"), "copper-plate", false, "south", 0.5));
        ktCase("v_pair_pass", redWest, p -> withPass(paired(p, "copper-plate", "iron-gear-wheel"), "iron-gear-wheel", "south", 1.0));
        ktCase("v_engines_short", assembly("engine-unit", 0.5, new String[][]{{"steel-plate", "west"}, {"iron-gear-wheel", "west"}, {"pipe", "north"}}, "east",
            "\"inserters\":{\"allowed\":[\"inserter\",\"fast-inserter\"]}"), null);
        ktCase("v_long_only", job("iron-plate", 12.5, "iron-ore", "west", "east", "\"inserters\":{\"allowed\":[\"long-handed-inserter\"]}"), null);
        ktCase("v_steel_overflow", job("steel-plate", 6.5, "iron-plate", "west", "east", "\"belt_tier\":\"basic\""),
            p -> withSplitPort(withSplitPort(p, "iron-plate", false, "south", 11.0), "iron-plate", false, "north", 10.0));
        ktCase("v_steel_double", job("steel-plate", 4.4, "iron-plate", "west", "east", "\"belt_tier\":\"basic\""),
            p -> withSplitPort(p, "iron-plate", false, "south", 10.0));
        ktCase("v_steel_double_assign", job("steel-plate", 4.4, "iron-plate", "west", "east", "\"belt_tier\":\"basic\""),
            p -> withSplitPort(withSplitPort(p, "iron-plate", false, "west", 10.0), "steel-plate", true, "south", 1.5));
        ktCase("v_cable_lane", assembly("copper-cable", 14.0, new String[][]{{"copper-plate", "west"}}, "east", "\"belt_tier\":\"basic\",\"research\":{\"inserter_capacity\":7}"), null);
        ktCase("v_cable_double", assembly("copper-cable", 28.0, new String[][]{{"copper-plate", "west"}}, "east", "\"belt_tier\":\"basic\",\"research\":{\"inserter_capacity\":7}"), null);
        ktCase("v_electric_engines", assembly("electric-engine-unit", 1.0, new String[][]{{"engine-unit", "west"}, {"electronic-circuit", "west"}, {"lubricant", "north"}}, "east", ""), null);
        ktCase("v_processing_units", assembly("processing-unit", 1.0, new String[][]{{"electronic-circuit", "west"}, {"advanced-circuit", "west"}, {"sulfuric-acid", "north"}}, "south",
            "\"research\":{\"inserter_capacity\":7}"), null);
        ktCase("v_cast_copper", "{" + targets("copper-plate", 15.0) + ",\"machines\":[\"foundry\"],\"raw_resources\":[\"molten-copper\"],\"research\":{\"inserter_capacity\":7},"
            + "\"inserters\":{\"allowed\":[\"inserter\",\"long-handed-inserter\",\"fast-inserter\",\"bulk-inserter\"]},"
            + "\"sources\":[{\"name\":\"molten-copper\",\"edge\":\"south\"}],\"outputs\":[{\"name\":\"copper-plate\",\"edge\":\"north\"}]}", null);
        ktCase("v_red_beacons", assembly("automation-science-pack", 4.0, new String[][]{{"copper-plate", "west"}, {"iron-gear-wheel", "north"}}, "east",
            "\"research\":{\"inserter_capacity\":7},\"beacons\":{}"), null);
        ktCase("v_engines_beacons", assembly("engine-unit", 1.0, new String[][]{{"steel-plate", "west"}, {"iron-gear-wheel", "west"}, {"pipe", "north"}}, "east",
            "\"research\":{\"inserter_capacity\":7},\"beacons\":{\"machine_modules\":[\"productivity-module-3\",\"productivity-module-3\",\"productivity-module-3\",\"productivity-module-3\"]}"), null);
        ktCase("v_steel_furnaces_beacons", "{" + targets("iron-plate", 10.0) + ",\"machines\":[\"steel-furnace\"],\"research\":{\"inserter_capacity\":7},\"beacons\":{},"
            + "\"sources\":[{\"name\":\"iron-ore\",\"edge\":\"west\"},{\"name\":\"coal\",\"edge\":\"west\"}],\"outputs\":[{\"name\":\"iron-plate\",\"edge\":\"east\"}]}", null);
        String bioflux = assembly("bioflux", 2.0, new String[][]{{"yumako-mash", "west"}, {"jelly", "west"}, {"nutrients", "north"}}, "east", "\"machines\":[\"biochamber\"],\"research\":{\"inserter_capacity\":7}");
        ktCase("v_bioflux", bioflux, null);
        ktCase("v_bioflux_drain", bioflux.replace("\"machines\":[\"biochamber\"]", "\"machines\":[\"biochamber\"],\"spoilage\":{\"mode\":\"drain\"}"), null);
        // Double columns: the product overflows one column's lanes; the cable's copper from one port (branching), two
        // that each cover a column, or two that do not (one trunk belt).
        String cable = assembly("copper-cable", 20.0, new String[][]{{"copper-plate", "west"}}, "east", "\"belt_tier\":\"basic\",\"research\":{\"inserter_capacity\":7}");
        // (Two product ports: one would carry more than a belt.)
        ktCase("v_cable_branch", cable, p -> withSplitPort(p, "copper-cable", true, "north", 8.0));
        ktCase("v_cable_assign", cable, p -> withSplitPort(withSplitPort(p, "copper-cable", true, "south", 10.0), "copper-plate", false, "south", 5.0));
        ktCase("v_cable_trunk", cable, p -> withSplitPort(withSplitPort(p, "copper-cable", true, "east", 9.0), "copper-plate", false, "north", 4.0));
        ktCase("v_cable_trunk_out", cable, p -> withSplitPort(withSplitPort(p, "copper-plate", false, "west", 4.0), "copper-cable", true, "north", 8.0));
        ktCase("v_cable_double_pass", cable, p -> withPass(withSplitPort(p, "copper-cable", true, "north", 8.0), "copper-plate", "south", 2.0));
        ktCase("v_gears_small", job("iron-gear-wheel", 1.0, "iron-plate", "north", "north", "\"research\":{\"inserter_capacity\":7}"), null);
        ktCase("v_gears_turns", job("iron-gear-wheel", 3.0, "iron-plate", "east", "south", "\"research\":{\"inserter_capacity\":7}"),
            p -> withSplitPort(p, "iron-gear-wheel", true, "west", 1.0));
        ktCase("v_circuits", assembly("electronic-circuit", 6.0, new String[][]{{"iron-plate", "north"}, {"copper-cable", "south"}}, "east", "\"research\":{\"inserter_capacity\":7}"), null);
        ktCase("v_circuits_pass", assembly("electronic-circuit", 6.0, new String[][]{{"iron-plate", "west"}, {"copper-cable", "west"}}, "east",
            "\"machines\":[\"assembling-machine-1\"],\"research\":{\"inserter_capacity\":7}"),
            p -> withPass(withSplitPort(p, "electronic-circuit", true, "north", 2.0), "copper-cable", "south", 4.0));
        ktCase("v_express", job("iron-plate", 40.0, "iron-ore", "west", "east", "\"belt_tier\":\"express\",\"research\":{\"inserter_capacity\":7},\"machines\":[\"electric-furnace\"]"), null);
        ktCase("v_stack", job("iron-plate", 40.0, "iron-ore", "west", "east", "\"belt_tier\":\"turbo\",\"belt_stack_size\":4,\"research\":{\"inserter_capacity\":7}"), null);
    }

    static void factory(String name, String job, String golden) throws Exception {
        long t0 = System.currentTimeMillis();
        String text = Files.readString(Path.of(job));
        RunConfiguration config0 = RunConfiguration.Companion.parse(text);
        Tuning tuning = Tuning.Companion.defaults().withOverrides(config0.getTuning());
        String dataFile = config0.getData() == null ? "recipes.json" : config0.getData();
        RootData base = LoaderKt.loadRootData(dataFile);
        var pq = plan.QualityKt.withQualityProduction(base, config0);
        RunConfiguration config = pq.getSecond();
        RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(pq.getFirst(), config));
        String sid = setup(dataFile, text);
        ProductionPlan input;
        String pid;
        if (golden.equals("-")) {
            input = PlanKt.buildPlan(data, config, tuning);
            pid = plan(input);
        } else {
            String s;
            try (var in = new GZIPInputStream(new FileInputStream(golden))) { s = new String(in.readAllBytes(), "UTF-8"); }
            var el = (Map<String, kotlinx.serialization.json.JsonElement>) kotlinx.serialization.json.Json.Default.parseToJsonElement(s);
            input = RunConfigurationKt.getStrictJson().decodeFromJsonElement(ProductionPlan.Companion.serializer(), el.get("plan"));
            pid = planGolden(golden);
        }
        String cid = config(sid, config);
        BlocksConfig cfg = config.getBlocks();
        // As runFactory, with templates on whatever the job says.
        Map<String, Integer> pure = columnRecipes(cid, config, pid, input, cfg.getTemplateIngredients(), cfg.getTemplateMinMachines(), cfg.getMaxMachines() / 2, cfg.getTemplateColumns());
        columnRecipes(cid, config, pid, input, 4, 1, 1, 2);
        capacities(cid, config, pid, input, new double[][]{{0.95, 1}, {0.95, 2}});
        double bt = GameConstants.INSTANCE.beltTier(config.getBeltTier(), config.getBeltStackSize()).getThroughput();
        Split split = SplitKt.splitPlan(input, cfg, bt, config.getSearch().getSeed(), config.getBox().getAspect(), config.getReserved(), pure, tuning.getPlanner().getMaxUtilization());
        boolean valves = power.HarnessKt.hasOverflowValve(data);
        Set<String> targets = new LinkedHashSet<>();
        for (var t : config.getTargets()) targets.add(t.getName());
        split = SplitKt.withLocalSinks(split, cfg.getLocalSinks(), targets, f -> valves && LoaderKt.fluidVoid(data, f) != null);
        split = SplitKt.withBotLinks(split, cfg.getBotLinks());
        ProductionPlan plan = split.getPlan();
        String bcid = config(sid, FactoryKt.blockConfigOf(config, 1e7, 1.0));
        int mixed = 0;
        for (int b = 0; b < split.getBlocks().size(); b++) {
            BlockPlan bp = SplitKt.blockPlan(plan, split, b, tuning, cfg.getSharedOutputs());
            ProductionPlan p = bp.getPlan();
            Set<String> kinds = new HashSet<>();
            for (MachineInstance m : p.getMachines()) kinds.add(m.getRecipe() + "|" + m.getMachine());
            if (kinds.size() > 1 && mixed++ >= 2) continue;
            var box = split.getGeometry().getBoxes().get(b);
            double aspect = (double) box.getW() / box.getH();
            String bpid = plan(p);
            layouts(name + " block " + (b + 1), bcid, FactoryKt.blockConfigOf(config, 1e7, aspect), aspect, bpid, data, p);
        }
        System.err.printf("%s: %d blocks, %d ms%n", name, split.getBlocks().size(), System.currentTimeMillis() - t0);
    }

    public static void main(String[] args) throws Exception {
        out = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(args[0])), "UTF-8");
        out.write("[\n");
        for (int a = 1; a < args.length; a++) {
            if (args[a].equals("tests")) { tests(); continue; }
            String[] c = args[a].split("\\|");
            factory(c[0], c[1], c[2]);
        }
        out.write("\n]\n");
        out.close();
        System.err.println("records: " + counts);
        noteCounts.forEach((k, v) -> System.err.println("  " + v + " x " + k));
    }
}
