// Calls of the Kotlin version's split (src/main/kotlin/blocks/Split.kt, Partition.kt, Rebalance.kt) for the Rust port's
// parity tests (crates/fo-core/tests/split_parity.rs), each with its arguments and result:
//  - split: splitPlan of a job's plan (its partition, blocks, links, floorplan geometry, warnings, rebalanced plan);
//  - rebalance: the rebalanced rates of the split's blocks (an LP: compared by objective);
//  - linksFor, linksForMoves, linksForInput, wholeMachines, linkMismatches, withLocalSinks, withBotLinks, blockPlan,
//    machineDepth on the split's own inputs.
// Plans come from the plan goldens (tests/golden/plans) where there is one, else are solved here.
// Run (tests/golden/make.sh) with -XX:+UnlockExperimentalVMOptions -XX:hashCode=2: every identity hash the same, so
// Kotlin's HashSet<Dir> iterates in insertion order (as the Rust port does) instead of an order that changes run to
// run. Args: output file, then name|job|plan golden (or "-") per case.
import blocks.*;
import config.*;
import data.*;
import geom.*;
import plan.*;
import kotlinx.serialization.json.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

public class SplitDump {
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

    static final Set<String> SKIP = Set.of("ProductionPlan", "RootData", "RunConfiguration", "Tuning", "RouteProblem", "PlaceModel", "File");

    /** As TrialDump: maps as {"$map": [[k, v], ...]}, collections as lists, objects as their fields, tiles as [x, y]. */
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

    static List<String> out = new ArrayList<>();
    static void call(String fn, String args, String result) {
        out.add("{\"fn\":" + q(fn) + ",\"args\":" + args + ",\"result\":" + result + "}");
    }
    static String planJson(ProductionPlan p) {
        return RunConfigurationKt.getStrictJson().encodeToString(ProductionPlan.Companion.serializer(), p);
    }
    static List<List<Integer>> sortedBlocks(List<List<Integer>> bs) { return bs; }

    public static void main(String[] args) throws Exception {
        for (int a = 1; a < args.length; a++) {
            String[] c = args[a].split("\\|");
            String name = c[0], job = c[1], golden = c[2];
            long t0 = System.currentTimeMillis();
            RunConfiguration config0 = RunConfiguration.Companion.parse(Files.readString(Path.of(job)));
            Tuning tuning = Tuning.Companion.defaults().withOverrides(config0.getTuning());
            String dataFile = config0.getData() == null ? "recipes.json" : config0.getData();
            RootData base = LoaderKt.loadRootData(dataFile);
            var pq = plan.QualityKt.withQualityProduction(base, config0);
            RunConfiguration config = pq.getSecond();
            RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(pq.getFirst(), config));
            ProductionPlan input;
            String planArg;
            if (golden.equals("-")) {
                input = PlanKt.buildPlan(data, config, tuning);
                planArg = planJson(input);
            } else {
                String text;
                try (var in = new GZIPInputStream(new FileInputStream(golden))) { text = new String(in.readAllBytes(), "UTF-8"); }
                JsonElement el = Json.Default.parseToJsonElement(text);
                JsonElement p = ((Map<String, JsonElement>) el).get("plan");
                input = RunConfigurationKt.getStrictJson().decodeFromJsonElement(ProductionPlan.Companion.serializer(), p);
                planArg = q(golden);
            }
            BlocksConfig cfg = config.getBlocks();
            double bt = GameConstants.INSTANCE.beltTier(config.getBeltTier(), config.getBeltStackSize()).getThroughput();
            Map<String, Integer> pure = cfg.getTemplates()
                ? Templates.INSTANCE.columnRecipes(input, config, cfg.getTemplateIngredients(), cfg.getTemplateMinMachines(), cfg.getMaxMachines() / 2, cfg.getTemplateColumns())
                : new LinkedHashMap<>();
            double maxU = tuning.getPlanner().getMaxUtilization();
            String common = "\"case\":" + q(name) + ",\"job\":" + q(job) + ",\"data\":" + q(dataFile);
            // The case: its job, data and plan, written once; the calls after it refer to it by name.
            call("case", "{" + common + ",\"plan\":" + planArg + ",\"pure\":" + json(pure) + ",\"beltThroughput\":" + d(bt)
                + ",\"seed\":" + config.getSearch().getSeed() + ",\"aspect\":" + d(config.getBox().getAspect()) + ",\"maxUtilization\":" + d(maxU) + "}", "null");
            String cs = "{\"case\":" + q(name);

            Split split = SplitKt.splitPlan(input, cfg, bt, config.getSearch().getSeed(), config.getBox().getAspect(), config.getReserved(), pure, maxU);
            call("split", cs + "}", "{\"split\":" + json(split) + ",\"plan\":" + planJson(split.getPlan()) + "}");

            // The split's blocks without the machines wholeMachines added (ids past the input plan's).
            int n0 = input.getMachines().size();
            List<List<Integer>> orig = new ArrayList<>();
            for (List<Integer> b : split.getBlocks()) { List<Integer> o = new ArrayList<>(); for (int m : b) if (m < n0) o.add(m); orig.add(o); }
            ProductionPlan rb = RebalanceKt.rebalance(input, orig, maxU);
            List<Double> crafts = new ArrayList<>();
            for (MachineInstance m : rb.getMachines()) crafts.add(m.getCrafts());
            call("rebalance", cs + ",\"blocks\":" + json(orig) + "}", json(crafts));

            BlockGeometry g = split.getGeometry();
            {
                List<String> w = new ArrayList<>(); List<SliverMove> prop = new ArrayList<>();
                List<Link> ls = SplitKt.linksFor(split.getPlan(), cfg, bt, split.getBlocks(), g, w, null, prop);
                call("linksFor", cs + ",\"on\":\"split\"}", "{\"links\":" + json(ls) + ",\"warnings\":" + json(w) + ",\"proposed\":" + json(prop) + "}");
                if (!prop.isEmpty()) {
                    List<String> w2 = new ArrayList<>();
                    List<Link> ls2 = SplitKt.linksFor(split.getPlan(), cfg, bt, split.getBlocks(), g, w2, prop, null);
                    call("linksForMoves", cs + ",\"on\":\"split\",\"moves\":" + json(prop) + "}", "{\"links\":" + json(ls2) + ",\"warnings\":" + json(w2) + "}");
                }
            }
            {
                // On the job's own plan (not rebalanced) and the split's first blocks: links, then whole machines.
                List<String> w = new ArrayList<>(); List<SliverMove> prop = new ArrayList<>();
                List<Link> ls = SplitKt.linksFor(input, cfg, bt, orig, g, w, null, prop);
                call("linksForInput", cs + ",\"blocks\":" + json(orig) + "}", "{\"links\":" + json(ls) + ",\"warnings\":" + json(w) + ",\"proposed\":" + json(prop) + "}");
                for (Double bot : new Double[]{null, 0.5}) {
                    List<String> w2 = new ArrayList<>();
                    kotlin.Pair<ProductionPlan, List<List<Integer>>> wm = SplitKt.wholeMachines(input, orig, ls, w2, bot);
                    call("wholeMachines", cs + ",\"blocks\":" + json(orig) + ",\"links\":" + json(ls) + ",\"botBelow\":" + (bot == null ? "null" : d(bot)) + "}",
                        "{\"plan\":" + planJson(wm.getFirst()) + ",\"blocks\":" + json(wm.getSecond()) + ",\"warnings\":" + json(w2) + "}");
                }
                call("linkMismatches", cs + ",\"blocks\":" + json(orig) + ",\"links\":" + json(split.getLinks()) + "}", json(SplitKt.linkMismatches(input, orig, split.getLinks())));
            }
            Set<String> targets = new LinkedHashSet<>();
            for (var t : config.getTargets()) targets.add(t.getName());
            boolean valves = power.HarnessKt.hasOverflowValve(data);
            List<String> voids = new ArrayList<>();
            for (Net net : split.getPlan().getNets()) if (net.getFluid() && valves && LoaderKt.fluidVoid(data, net.getItem()) != null && !voids.contains(net.getItem())) voids.add(net.getItem());
            Double sinkBelow = cfg.getLocalSinks() != null ? cfg.getLocalSinks() : Double.valueOf(0.3);
            Split s2 = SplitKt.withLocalSinks(split, sinkBelow, targets, f -> voids.contains(f));
            call("withLocalSinks", cs + ",\"below\":" + d(sinkBelow) + ",\"targets\":" + json(targets) + ",\"voids\":" + json(voids) + "}", json(s2.getLinks()));
            Double botBelow = cfg.getBotLinks() != null ? cfg.getBotLinks() : Double.valueOf(0.5);
            Split s3 = SplitKt.withBotLinks(s2, botBelow);
            call("withBotLinks", cs + ",\"links\":" + json(s2.getLinks()) + ",\"below\":" + d(botBelow) + "}", json(s3.getLinks()));
            int nb = s3.getBlocks().size();
            for (int b = 0; b < nb; b++) {
                if (b >= 4 && b != nb - 1) continue;
                for (boolean shared : new boolean[]{false, true}) {
                    BlockPlan bp = SplitKt.blockPlan(split.getPlan(), s3, b, tuning, shared);
                    call("blockPlan", cs + ",\"links\":" + json(s3.getLinks()) + ",\"b\":" + b + ",\"shared\":" + shared + "}",
                        "{\"plan\":" + planJson(bp.getPlan()) + ",\"globalIds\":" + json(bp.getGlobalIds()) + ",\"linkOfPort\":" + json(bp.getLinkOfPort())
                        + ",\"linksOfPort\":" + json(bp.getLinksOfPort()) + "}");
                }
            }
            call("machineDepth", cs + "}", json(SplitKt.machineDepth(input)));
            // Merging neighbours (blocks/Factory.kt: neighbourPairs, mergeBlocks, FpState.without) on the split as the
            // factory uses it (local sinks, robot links) and its preliminary floorplan's boxes; the first six pairs.
            {
                Class<?> fk = Class.forName("blocks.FactoryKt");
                Method np = fk.getDeclaredMethod("neighbourPairs", List.class, int.class);
                np.setAccessible(true);
                int gap = cfg.getCorridor() * 3;
                @SuppressWarnings("unchecked")
                List<kotlin.Pair<Integer, Integer>> pairs = (List<kotlin.Pair<Integer, Integer>>) np.invoke(null, g.getBoxes(), gap);
                call("neighbourPairs", cs + ",\"boxes\":" + json(g.getBoxes()) + ",\"gap\":" + gap + "}", json(pairs));
                int k = 0;
                for (var p : pairs) {
                    if (k++ >= 6) break;
                    int pa = p.getFirst(), pb = p.getSecond();
                    Split m = FactoryKt.mergeBlocks(s3, pa, pb);
                    BlockPlan bp = SplitKt.blockPlan(split.getPlan(), m, Math.min(pa, pb), tuning, cfg.getSharedOutputs());
                    call("mergeBlocks", cs + ",\"links\":" + json(s3.getLinks()) + ",\"a\":" + pa + ",\"b\":" + pb + "}",
                        "{\"blocks\":" + json(m.getBlocks()) + ",\"links\":" + json(m.getLinks()) + ",\"geometry\":" + json(m.getGeometry())
                        + ",\"plan\":" + planJson(bp.getPlan()) + ",\"globalIds\":" + json(bp.getGlobalIds()) + "}");
                }
                if (g.getState() != null) {
                    Method wo = fk.getDeclaredMethod("without", FpState.class, int.class);
                    wo.setAccessible(true);
                    for (int gone : new LinkedHashSet<>(List.of(0, nb / 2, nb - 1))) {
                        call("stateWithout", cs + ",\"state\":" + json(g.getState()) + ",\"gone\":" + gone + "}", json(wo.invoke(null, g.getState(), gone)));
                    }
                }
            }
            System.err.println(name + ": " + split.getBlocks().size() + " blocks, " + split.getLinks().size() + " links, "
                + (System.currentTimeMillis() - t0) / 1000.0 + " s");
        }
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(args[0])), "UTF-8")) {
            o.write("[\n" + String.join(",\n", out) + "\n]\n");
        }
        System.err.println(out.size() + " calls");
    }
}
