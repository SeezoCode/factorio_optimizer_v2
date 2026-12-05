// Stitching of the Kotlin version (src/main/kotlin/blocks/Factory.kt: floorplanInput, Stitching, stitchRoute, grow,
// tighten, finishFactory, assembleFactory) for the Rust port's parity tests (crates/fo-core/tests/stitch_parity.rs).
// Per case (a small factory of blocks, tests/golden/jobs_stitch):
//  - the split as runFactory makes it, saved and loaded again in the resume format (blocks/Resume.kt), with its local
//    sinks and robot links; the block plans;
//  - each block's layouts: a whole search on one thread (the extra rounds end it), at the split's box aspect and, with
//    variants 2, at 1.6 times it too; saved and loaded again (what a resumed run stitches);
//  - the floorplan input (blocks with their shapes and pads, nets);
//  - the floorplan tries of assembleFactory one after another on one thread, each a Stitching: start (route, widen,
//    tighten), then for the first try squeeze (until a pass gains nothing) and two reshuffles; every stitch routed
//    (StitchTrace: arrangement, the stitched factory or the trouble) and every line said, in order;
//  - finishFactory of the smallest stitched factories;
//  - with "assemble": the whole assembleFactory (one thread, no deadline reached: compaction ends by its stalls).
// The router's endgame is untimed (TrialTrace.untimed), so everything repeats. Run (tests/golden/make.sh) with
// -XX:+UnlockExperimentalVMOptions -XX:hashCode=2 (as SplitDump: Kotlin's HashSet<Dir> in insertion order).
// Args: output file, then cases <name>|<job file>|<variants>|<assemble or ->.
import blocks.*;
import config.*;
import data.*;
import geom.*;
import plan.*;
import search.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

public class StitchDump {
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

    static final Set<String> SKIP = Set.of("ProductionPlan", "RootData", "RunConfiguration", "Tuning", "RouteProblem", "PlaceModel", "File", "TrialResult");

    /** As SplitDump: maps as {"$map": [[k, v], ...]}, collections as lists, objects as their fields, tiles as [x, y]. */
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

    static Object call(Object target, String name, Object... args) throws Exception {
        Class<?> c = target instanceof Class<?> k ? k : target.getClass();
        for (Method m : c.getDeclaredMethods()) {
            if (m.getName().equals(name) && m.getParameterCount() == args.length) {
                m.setAccessible(true);
                return m.invoke(target instanceof Class<?> ? null : target, args);
            }
        }
        throw new NoSuchMethodException(name + "/" + args.length + " on " + c);
    }

    static String stitched(Stitched s) throws Exception {
        if (s == null) return "null";
        return "{\"w\":" + s.getW() + ",\"h\":" + s.getH() + ",\"entities\":" + json(s.getEntities()) + ",\"machines\":" + json(s.getMachines())
            + ",\"sources\":" + json(s.getSources()) + ",\"outputs\":" + json(s.getOutputs()) + ",\"blockRects\":" + json(s.getBlockRects())
            + ",\"reservedRects\":" + json(s.getReservedRects()) + ",\"rot\":" + json(s.getRot()) + ",\"tileNotes\":" + json(s.getTileNotes()) + "}";
    }

    static String arrangement(Arrangement a) throws Exception {
        return "{\"boxes\":" + json(a.getBoxes()) + ",\"reserved\":" + json(a.getReserved()) + ",\"w\":" + a.getW() + ",\"h\":" + a.getH()
            + ",\"shape\":" + json(a.getShape()) + ",\"rot\":" + json(a.getRot()) + "}";
    }

    static String state(FpState s) throws Exception {
        return s == null ? "null" : "{\"plus\":" + json(s.getPlus()) + ",\"minus\":" + json(s.getMinus()) + ",\"shape\":" + json(s.getShape()) + "}";
    }

    /** A Stitching as it stands: its floorplan, pads and how many stitches routed. */
    static String standing(Object st) throws Exception {
        FpPlan fp = (FpPlan) call(st, "getFp");
        List<?> ok = (List<?>) call(st, "getOk");
        return "{\"fp\":{\"state\":" + state(fp.getState()) + ",\"w\":" + fp.getW() + ",\"h\":" + fp.getH() + ",\"boxes\":" + json(fp.getBoxes())
            + ",\"cost\":" + d(fp.getCost()) + ",\"violations\":" + fp.getViolations() + "},\"pads\":" + json(call(st, "getPads")) + ",\"ok\":" + ok.size() + "}";
    }

    static String factory(Factory f) throws Exception {
        Layout l = f.getLayout();
        return "{\"w\":" + l.getW() + ",\"h\":" + l.getH() + ",\"label\":" + q(l.getLabel()) + ",\"entities\":" + json(l.getEntities())
            + ",\"wires\":" + json(l.getWires()) + ",\"circuitWires\":" + json(l.getCircuitWires()) + ",\"tiles\":" + json(l.getTiles())
            + ",\"errors\":" + json(f.getErrors()) + ",\"score\":" + d(f.getScore()) + ",\"sources\":" + json(f.getSources())
            + ",\"outputs\":" + json(f.getOutputs()) + ",\"notes\":" + json(f.getNotes()) + ",\"blockRects\":" + json(f.getBlockRects())
            + ",\"blockRot\":" + json(f.getBlockRot()) + ",\"heatPorts\":" + json(f.getHeatPorts()) + "}";
    }

    static List<String> events = new ArrayList<>();

    public static void main(String[] args) throws Exception {
        TrialTrace.untimed = true;
        StitchTrace.sink = (Arrangement a, StitchAttempt r) -> {
            try {
                events.add("{\"attempt\":{\"arr\":" + arrangement(a) + ",\"stitched\":" + stitched(r.getStitched()) + ",\"trouble\":" + json(r.getTrouble())
                    + ",\"why\":" + q(r.getWhy()) + ",\"edges\":" + json(r.getEdges()) + ",\"badPairs\":" + json(r.getBadPairs()) + "}}");
            } catch (Exception e) { throw new RuntimeException(e); }
            return kotlin.Unit.INSTANCE;
        };
        kotlin.jvm.functions.Function1<String, kotlin.Unit> say = (String line) -> { events.add("{\"say\":" + q(line) + "}"); return kotlin.Unit.INSTANCE; };
        Class<?> fk = Class.forName("blocks.FactoryKt");
        Class<?> fic = Class.forName("blocks.FloorplanInput");
        Class<?> stc = Class.forName("blocks.Stitching");
        Method fpIn = fk.getDeclaredMethod("floorplanInput", ProductionPlan.class, Split.class, List.class, BlocksConfig.class, RunConfiguration.class, boolean.class, List.class);
        fpIn.setAccessible(true);
        Constructor<?> ctor = stc.getDeclaredConstructor(RunConfiguration.class, Tuning.class, ProductionPlan.class, Split.class, List.class, fic,
            FpParams.class, kotlin.jvm.functions.Function1.class, String.class, File.class, int.class);
        ctor.setAccessible(true);

        StringBuilder sb = new StringBuilder("[");
        for (int a = 1; a < args.length; a++) {
            String[] p = args[a].split("\\|");
            String name = p[0], file = p[1];
            int nVariants = Integer.parseInt(p[2]);
            boolean whole = p[3].equals("assemble");
            long t0 = System.currentTimeMillis();
            String jobText = Files.readString(Path.of(file));
            RunConfiguration config0 = RunConfiguration.Companion.parse(jobText);
            Tuning tuning = Tuning.Companion.defaults().withOverrides(config0.getTuning());
            String dataFile = config0.getData() == null ? "recipes.json" : config0.getData();
            RootData base = LoaderKt.loadRootData(dataFile);
            var pq = plan.QualityKt.withQualityProduction(base, config0);
            RunConfiguration config = pq.getSecond();
            RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(pq.getFirst(), config));
            ProductionPlan input = PlanKt.buildPlan(data, config, tuning);
            BlocksConfig cfg = config.getBlocks();
            double bt = GameConstants.INSTANCE.beltTier(config.getBeltTier(), config.getBeltStackSize()).getThroughput();
            double maxU = tuning.getPlanner().getMaxUtilization();

            // The split as runFactory makes it (no templates in these jobs), saved and loaded back.
            File out = Files.createTempDirectory("stitchdump").toFile();
            Split split0 = SplitKt.splitPlan(input, cfg, bt, config.getSearch().getSeed(), config.getBox().getAspect(), config.getReserved(), new LinkedHashMap<>(), maxU);
            ResumeKt.saveSplit(out, config, split0);
            String splitText = Files.readString(new File(out, "resume/split.json").toPath());
            Split split = ResumeKt.loadSplit(out);
            boolean valves = power.HarnessKt.hasOverflowValve(data);
            Set<String> targets = new LinkedHashSet<>();
            for (var t : config.getTargets()) targets.add(t.getName());
            split = SplitKt.withLocalSinks(split, cfg.getLocalSinks(), targets, f -> valves && LoaderKt.fluidVoid(data, f) != null);
            split = SplitKt.withBotLinks(split, cfg.getBotLinks());
            ProductionPlan plan = split.getPlan();
            List<BlockPlan> bps = new ArrayList<>();
            for (int b = 0; b < split.getBlocks().size(); b++) bps.add(SplitKt.blockPlan(plan, split, b, tuning, cfg.getSharedOutputs()));

            // Each block searched (one thread, ended by its extra rounds), saved and loaded back.
            List<String> blockTexts = new ArrayList<>();
            List<List<TrialResult>> variants = new ArrayList<>();
            for (int b = 0; b < bps.size(); b++) {
                Rect box = split.getGeometry().getBoxes().get(b);
                List<TrialResult> found = new ArrayList<>();
                for (int v = 0; v < nVariants; v++) {
                    double aspect = (double) box.getW() / box.getH() * (v == 0 ? 1.0 : 1.6);
                    File dir = new File(out, "block_" + (b + 1) + "_" + v);
                    Search s = new Search(data, FactoryKt.blockConfigOf(config, 1e7, aspect), tuning, bps.get(b).getPlan(), dir, () -> System.currentTimeMillis(), null,
                        (TrialResult r) -> kotlin.Unit.INSTANCE, null, (String line) -> kotlin.Unit.INSTANCE, false);
                    SearchResult r = s.run();
                    if (r.getBest() == null) throw new IllegalStateException(name + ": block " + (b + 1) + " found no layout");
                    String why = ResumeKt.unstitchable(bps.get(b), r.getBest());
                    if (why != null) throw new IllegalStateException(name + ": block " + (b + 1) + ": " + why);
                    found.add(r.getBest());
                }
                ResumeKt.saveBlock(out, b, found);
                blockTexts.add(Files.readString(new File(out, "resume/block_" + (b + 1) + ".json").toPath()));
                variants.add(ResumeKt.loadBlock(out, b));
            }
            StringBuilder bpj = new StringBuilder("[");
            for (int b = 0; b < bps.size(); b++) {
                BlockPlan bp = bps.get(b);
                bpj.append(b == 0 ? "" : ",").append("{\"plan\":").append(RunConfigurationKt.getStrictJson().encodeToString(ProductionPlan.Companion.serializer(), bp.getPlan()))
                    .append(",\"globalIds\":").append(json(bp.getGlobalIds())).append(",\"linkOfPort\":").append(json(bp.getLinkOfPort()))
                    .append(",\"linksOfPort\":").append(json(bp.getLinksOfPort())).append("}");
            }
            bpj.append("]");

            Object fin = fpIn.invoke(null, plan, split, variants, cfg, config, false, bps);
            String inputJson = "{\"blocks\":" + json(call(fin, "getBlocks")) + ",\"nets\":" + json(call(fin, "getNets")) + "}";

            // The floorplan tries of assembleFactory, one after another.
            StringBuilder tries = new StringBuilder("[");
            List<Stitched> stitchedAll = new ArrayList<>();
            int nTries = Math.max(1, cfg.getFloorplanTries());
            for (int t = 0; t < nTries; t++) {
                events.clear();
                FpParams params = new FpParams(config.getBox().getAspect(), cfg.getAspectWeight(), cfg.getWireWeight(), config.getSearch().getSeed() + 1009L * t, 4, 3000);
                FpState g = split.getGeometry().getState();
                int k = ((List<?>) call(fin, "getBlocks")).size();
                FpState st = t == 0 && g != null && g.getPlus().length == k ? new FpState(g.getPlus().clone(), g.getMinus().clone(), new int[k]) : null;
                String label = nTries > 1 ? "factory (floorplan " + (t + 1) + "/" + nTries + ")" : "factory";
                Object s = ctor.newInstance(config, tuning, plan, split, bps, fin, params, say, label, null, 1);
                StringBuilder steps = new StringBuilder("[");
                call(s, "start", st);
                steps.append("{\"step\":\"start\",\"from\":").append(state(st)).append(",\"events\":").append(events).append(",\"after\":").append(standing(s)).append("}");
                events.clear();
                if (t == 0 && !((List<?>) call(s, "getOk")).isEmpty()) {
                    int n = (Integer) call(s, "squeeze", Long.MAX_VALUE, (kotlin.jvm.functions.Function0<kotlin.Unit>) () -> kotlin.Unit.INSTANCE);
                    steps.append(",{\"step\":\"squeeze\",\"result\":").append(n).append(",\"events\":").append(events).append(",\"after\":").append(standing(s)).append("}");
                    events.clear();
                    long seed = config.getSearch().getSeed() + 7919;
                    double wire = cfg.getWireWeight();
                    for (int i = 0; i < 2; i++) {
                        boolean kept = (Boolean) call(s, "reshuffle", seed, wire);
                        steps.append(",{\"step\":\"reshuffle\",\"seed\":").append(seed).append(",\"wire\":").append(d(wire)).append(",\"result\":").append(kept)
                            .append(",\"events\":").append(events).append(",\"after\":").append(standing(s)).append("}");
                        events.clear();
                        seed++;
                        if (!kept) wire = Math.max(cfg.getWireWeight() * 0.05, wire * 0.6);
                    }
                }
                steps.append("]");
                for (Object pr : (List<?>) call(s, "getOk")) stitchedAll.add((Stitched) ((kotlin.Pair<?, ?>) pr).getFirst());
                tries.append(t == 0 ? "" : ",").append("{\"try\":").append(t).append(",\"seed\":").append(params.getSeed()).append(",\"steps\":").append(steps).append("}");
            }
            tries.append("]");

            // finishFactory of the smallest stitched factories (and the last one).
            List<Stitched> order = new ArrayList<>(stitchedAll);
            order.sort(Comparator.comparingInt(x -> x.getW() * x.getH()));
            List<Stitched> pick = new ArrayList<>(order.subList(0, Math.min(2, order.size())));
            if (!stitchedAll.isEmpty() && !pick.contains(stitchedAll.get(stitchedAll.size() - 1))) pick.add(stitchedAll.get(stitchedAll.size() - 1));
            StringBuilder fins = new StringBuilder("[");
            for (Stitched x : pick) {
                Factory f = FactoryKt.finishFactory(data, config, plan, x);
                fins.append(fins.length() == 1 ? "" : ",").append("{\"stitched\":").append(stitchedAll.indexOf(x)).append(",\"factory\":").append(factory(f)).append("}");
            }
            fins.append("]");

            String assembled = "null";
            if (whole) {
                events.clear();
                List<String> better = new ArrayList<>();
                FpState g = split.getGeometry().getState();
                kotlin.Pair<Factory, FpState> r = FactoryKt.assembleFactory(data, config, tuning, plan, split, bps, variants, g, say, "factory",
                    Long.MAX_VALUE / 2, (kotlin.Pair<Factory, FpState> fs) -> { better.add(fs.getFirst().getLayout().getW() + "x" + fs.getFirst().getLayout().getH()); return kotlin.Unit.INSTANCE; },
                    null, null);
                assembled = "{\"events\":" + events + ",\"factory\":" + (r == null ? "null" : factory(r.getFirst())) + ",\"state\":" + (r == null ? "null" : state(r.getSecond())) + "}";
                events.clear();
            }

            double secs = (System.currentTimeMillis() - t0) / 1000.0;
            System.err.println(name + ": " + bps.size() + " blocks, " + stitchedAll.size() + " stitched, " + String.format("%.1f", secs) + "s");
            sb.append(a == 1 ? "\n" : ",\n").append("{\"name\":").append(q(name)).append(",\"file\":").append(q(file)).append(",\"job\":").append(q(jobText))
                .append(",\"data\":").append(q(dataFile)).append(",\"variants\":").append(nVariants).append(",\"seconds\":").append(secs)
                .append(",\n\"input\":").append(RunConfigurationKt.getStrictJson().encodeToString(ProductionPlan.Companion.serializer(), input))
                .append(",\n\"split\":").append(q(splitText)).append(",\n\"blocks\":").append(json(blockTexts))
                .append(",\n\"bps\":").append(bpj).append(",\n\"floorplanInput\":").append(inputJson)
                .append(",\n\"tries\":").append(tries).append(",\n\"finished\":").append(fins).append(",\n\"assembled\":").append(assembled).append("}");
        }
        sb.append("]\n");
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(args[0])), "UTF-8")) { o.write(sb.toString()); }
    }
}
