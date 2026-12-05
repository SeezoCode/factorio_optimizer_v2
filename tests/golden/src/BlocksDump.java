// Calls of the Kotlin version's block pieces (src/main/kotlin/blocks: Rotate, Compact, GlobalRoute, Floorplan) for the
// Rust port's parity tests (crates/fo-core/tests/blocks_parity.rs), each with its arguments and result:
//  - turnTile and turnLayout: layouts of trials (run here) turned 1 to 3 quarter turns;
//  - compactLayout: those layouts as they are, with empty rows and columns put in, and with lines doubled;
//  - globalRoute: random factories (blocked rectangles, links between ports or to edges);
//  - Floorplanner: random blocks (shapes, pins, padding, edges to touch) and nets: optimise from nothing and from a
//    state, pack with other padding, critical; softShapes.
// Random inputs come from java.util.Random(seed) and are written out with the results.
// Run: tests/golden/make.sh (TrialTrace on the class path for untimed routing). Args: output file.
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
import java.util.zip.GZIPOutputStream;

public class BlocksDump {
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
    static void call(String fn, String args, Object result) throws Exception {
        out.add("{\"fn\":" + q(fn) + ",\"args\":" + args + ",\"result\":" + json(result) + "}");
    }

    static Dir[] DIRS = Dir.values();

    static Set<Dir> dirs(Random r, double p) {
        Set<Dir> s = new LinkedHashSet<>();
        for (Dir d : DIRS) if (r.nextDouble() < p) s.add(d);
        return s;
    }

    public static void main(String[] args) throws Exception {
        TrialTrace.untimed = true;
        // 1. Trial layouts: turned, and compacted as they are, with lines put in and with lines doubled.
        String[][] cases = {
            {"src/test/resources/jobs/t1.json", "10", "1"}, {"src/test/resources/jobs/t2.json", "14", "1"},
            {"src/test/resources/jobs/acid.json", "24", "1"}, {"src/test/resources/jobs/pair.json", "24", "1"},
            {"src/test/resources/jobs/t3.json", "24", "1"}, {"tests/golden/jobs_validate/gleba.json", "24", "1"},
            {"tests/golden/jobs_plan/beacons.json", "24", "1"}, {"tests/golden/jobs_validate/t1_heat.json", "14", "1"},
        };
        Random rnd = new Random(20261205L);
        for (String[] c : cases) {
            RunConfiguration config0 = RunConfiguration.Companion.parse(Files.readString(Path.of(c[0])));
            Tuning tuning = Tuning.Companion.defaults().withOverrides(config0.getTuning());
            String dataFile = config0.getData() == null ? "recipes.json" : config0.getData();
            RootData base = LoaderKt.loadRootData(dataFile);
            var pq = QualityKt.withQualityProduction(base, config0);
            RunConfiguration config = pq.getSecond();
            RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(pq.getFirst(), config));
            ProductionPlan plan = PlanKt.buildPlan(data, config, tuning);
            int n = Integer.parseInt(c[1]);
            long seed = Long.parseLong(c[2]);
            boolean lattice = config.getPower().getMode().equals("lattice");
            boolean beaconLattice = config.getBeacons() != null && "lattice".equals(config.getBeacons().getMode());
            TrialResult r = TrialKt.runTrial(data, plan, config, tuning, n, n, seed, null, null, Long.MAX_VALUE, lattice, null, beaconLattice);
            System.err.println(c[0] + " " + n + ": " + r.getStage());
            if (r.getLayout() == null) continue;
            layouts.add(r.getLayout().getEntities());
            String data0 = "{\"data\":" + q(dataFile) + ",\"job\":" + q(c[0]) + "}";
            for (int t = 0; t < 4; t++) {
                List<Tile> tiles = new ArrayList<>();
                for (int i = 0; i < 6; i++) tiles.add(new Tile(rnd.nextInt(r.getW()), rnd.nextInt(r.getH())));
                List<Tile> turnedTiles = new ArrayList<>();
                for (Tile x : tiles) turnedTiles.add(RotateKt.turnTile(x, r.getW(), r.getH(), t));
                call("turnTile", "{\"tiles\":" + json(tiles) + ",\"w\":" + r.getW() + ",\"h\":" + r.getH() + ",\"r\":" + t + "}", turnedTiles);
                if (r.getSuccess()) call("turnLayout", "{\"game\":" + data0 + ",\"trial\":" + json(r) + ",\"r\":" + t + "}", RotateKt.turnLayout(r, t));
            }
            // Without poles (compaction runs before poles are placed again).
            List<PlacedEntity> es = new ArrayList<>();
            for (PlacedEntity e : r.getLayout().getEntities()) if (e.getKind() != Kind.POLE) es.add(e);
            List<GroundTile> ground = new ArrayList<>();
            for (int i = 0; i < 5; i++) ground.add(new GroundTile("refined-concrete", rnd.nextInt(r.getW()), rnd.nextInt(r.getH())));
            dumpCompact(data0, es, ground, r.getW(), r.getH());
            for (int v = 0; v < 6; v++) {
                boolean row = v % 2 == 0;
                int len = row ? r.getH() : r.getW();
                int at = rnd.nextInt(len);
                boolean dbl = v >= 2;
                List<PlacedEntity> moved = new ArrayList<>();
                for (PlacedEntity e : es) {
                    int pos = row ? e.getY() : e.getX();
                    int size = row ? e.getH() : e.getW();
                    // Shift what lies past the line; with dbl, a one-tile entity on the line is copied onto the new one.
                    if (pos > at) moved.add(row ? copyAt(e, e.getX(), e.getY() + 1) : copyAt(e, e.getX() + 1, e.getY()));
                    else {
                        moved.add(e);
                        if (dbl && pos == at && size == 1) moved.add(row ? copyAt(e, e.getX(), e.getY() + 1) : copyAt(e, e.getX() + 1, e.getY()));
                    }
                }
                dumpCompact(data0, moved, ground, row ? r.getW() : r.getW() + 1, row ? r.getH() + 1 : r.getH());
            }
        }
        // 2. Global routing on random factories.
        for (int t = 0; t < 40; t++) {
            int w = 8 + rnd.nextInt(60), h = 8 + rnd.nextInt(60);
            List<Rect> blocked = new ArrayList<>();
            int nb = rnd.nextInt(8);
            for (int i = 0; i < nb; i++) {
                int bw = 2 + rnd.nextInt(Math.max(1, w / 2)), bh = 2 + rnd.nextInt(Math.max(1, h / 2));
                blocked.add(new Rect(rnd.nextInt(w) - 2, rnd.nextInt(h) - 2, bw, bh));
            }
            List<CoarseLink> links = new ArrayList<>();
            int nl = 1 + rnd.nextInt(20);
            for (int i = 0; i < nl; i++) {
                Tile from = new Tile(rnd.nextInt(w), rnd.nextInt(h));
                Tile to = rnd.nextInt(3) == 0 ? null : new Tile(rnd.nextInt(w), rnd.nextInt(h));
                links.add(new CoarseLink(rnd.nextInt(3) == 0 ? 100 + i : i * 7, from, to, to == null ? dirs(rnd, 0.4) : Set.of()));
            }
            int cell = 2 + rnd.nextInt(5);
            int rounds = 1 + rnd.nextInt(30);
            call("globalRoute", "{\"w\":" + w + ",\"h\":" + h + ",\"blocked\":" + json(blocked) + ",\"links\":" + json(links)
                + ",\"cell\":" + cell + ",\"rounds\":" + rounds + "}", GlobalRouteKt.globalRoute(w, h, blocked, links, cell, rounds));
        }
        // 3. Floorplans of random blocks.
        for (int t = 0; t < 60; t++) {
            int k = 1 + rnd.nextInt(t < 10 ? 3 : 9);
            List<FpBlock> blocks = new ArrayList<>();
            for (int b = 0; b < k; b++) {
                int ns = 1 + rnd.nextInt(3);
                List<FpShape> shapes = new ArrayList<>();
                for (int s = 0; s < ns; s++) {
                    int sw = 3 + rnd.nextInt(30), sh = 3 + rnd.nextInt(30);
                    Map<Integer, Tile> pins = new LinkedHashMap<>();
                    int np = rnd.nextInt(5);
                    for (int p = 0; p < np; p++) pins.put(rnd.nextInt(8), new Tile(rnd.nextInt(sw), rnd.nextInt(sh)));
                    shapes.add(new FpShape(sw, sh, pins, rnd.nextInt(4)));
                }
                int[] pad = {rnd.nextInt(4), rnd.nextInt(4), rnd.nextInt(4), rnd.nextInt(4)};
                blocks.add(new FpBlock(shapes, pad, dirs(rnd, 0.15)));
            }
            List<FpNet> nets = new ArrayList<>();
            int nn = rnd.nextInt(2 * k + 2);
            for (int i = 0; i < nn; i++) {
                List<kotlin.Pair<Integer, Integer>> pins = new ArrayList<>();
                int np = rnd.nextInt(4);
                for (int p = 0; p < np; p++) pins.add(new kotlin.Pair<>(rnd.nextInt(k), rnd.nextInt(8)));
                nets.add(new FpNet(pins, rnd.nextInt(3) == 0 ? dirs(rnd, 0.4) : Set.of(), rnd.nextInt(3) == 0 ? 2.0 : 1.0));
            }
            FpParams params = new FpParams(0.5 + rnd.nextDouble() * 1.5, rnd.nextDouble(), rnd.nextDouble() * 3, rnd.nextLong() % 100000,
                1 + rnd.nextInt(5), 20 + rnd.nextInt(200));
            Floorplanner fp = new Floorplanner(blocks, nets, params);
            String in = "{\"blocks\":" + json(blocks) + ",\"nets\":" + json(nets) + ",\"params\":" + json(params);
            FpPlan p0 = fp.optimise(null);
            call("optimise", in + ",\"start\":null}", p0);
            // From a state of its own (shapes as the first plan chose), as a factory's second floorplan starts.
            FpState st = p0.getState();
            FpPlan p1 = fp.optimise(new FpState(st.getMinus().clone(), st.getPlus().clone(), st.getShape().clone()));
            call("optimise", in + ",\"start\":" + json(new FpState(st.getMinus().clone(), st.getPlus().clone(), st.getShape().clone())) + "}", p1);
            List<int[]> pads = new ArrayList<>();
            for (int b = 0; b < k; b++) pads.add(new int[]{rnd.nextInt(5), rnd.nextInt(5), rnd.nextInt(5), rnd.nextInt(5)});
            call("pack", in + ",\"state\":" + json(p1.getState()) + ",\"pads\":" + json(pads) + "}", fp.pack(p1.getState(), pads));
            call("critical", in + ",\"state\":" + json(p1.getState()) + ",\"pads\":" + json(pads) + "}", fp.critical(p1.getState(), pads));
        }
        for (int t = 0; t < 30; t++) {
            double area = 9 + rnd.nextDouble() * 3000;
            call("softShapes", "{\"area\":" + d(area) + "}", FloorplanKt.softShapes(area));
        }
        // 4. Corridor groups: links split by where their coarse routes run.
        Random r2 = new Random(20261206L);
        for (int t = 0; t < 40; t++) {
            List<Integer> ids = new ArrayList<>();
            for (int i = 0; i < 200; i++) ids.add(i * 3 + r2.nextInt(3));
            Collections.shuffle(ids, r2);
            ids = new ArrayList<>(ids.subList(0, 1 + r2.nextInt(t < 10 ? 6 : 80)));
            Map<Integer, List<Tile>> guides = new LinkedHashMap<>();
            for (int id : ids) {
                double u = r2.nextDouble();
                if (u < 0.1) continue;
                List<Tile> cs = new ArrayList<>();
                int nc = u < 0.15 ? 0 : 1 + r2.nextInt(12);
                // Few distinct values, so that ties in the sort happen.
                for (int i = 0; i < nc; i++) cs.add(new Tile(r2.nextInt(t % 2 == 0 ? 6 : 60), r2.nextInt(t % 3 == 0 ? 4 : 60)));
                guides.put(id, cs);
            }
            int k = 1 + r2.nextInt(7);
            call("splitByGuides", "{\"ids\":" + json(ids) + ",\"guides\":" + json(guides) + ",\"k\":" + k + "}",
                ParallelRouteKt.splitByGuides(ids, guides, k));
        }
        // 5. Clashes: the trials' layouts as they are, and with copies of some of their entities moved a tile and put
        // on other nets (or none), in a shuffled order.
        for (List<PlacedEntity> es : layouts) {
            for (int v = 0; v < 4; v++) {
                List<PlacedEntity> list = new ArrayList<>(es);
                if (v > 0) {
                    List<Integer> nets = new ArrayList<>();
                    for (PlacedEntity e : es) if (e.getNet() != null && !nets.contains(e.getNet())) nets.add(e.getNet());
                    for (PlacedEntity e : es) {
                        if (r2.nextDouble() > (v == 1 ? 0.05 : 0.2)) continue;
                        Integer net = nets.isEmpty() || r2.nextInt(5) == 0 ? null : nets.get(r2.nextInt(nets.size()));
                        if (v == 3 && r2.nextBoolean()) net = e.getNet();
                        list.add(copyWith(e, e.getX() + r2.nextInt(3) - 1, e.getY() + r2.nextInt(3) - 1, net));
                    }
                    if (v >= 2) Collections.shuffle(list, r2);
                }
                List<String> why = new ArrayList<>();
                kotlin.Pair<Set<Integer>, List<Tile>> c = ParallelRouteKt.clashes(list, why);
                out.add("{\"fn\":\"clashes\",\"args\":{\"entities\":" + json(list) + "},\"result\":{\"nets\":"
                    + json(new ArrayList<>(c.getFirst())) + ",\"tiles\":" + json(c.getSecond()) + ",\"why\":" + json(why) + "}}");
            }
        }
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(args[0])), "UTF-8")) {
            o.write("[\n" + String.join(",\n", out) + "\n]\n");
        }
        System.err.println(out.size() + " calls");
    }

    static List<List<PlacedEntity>> layouts = new ArrayList<>();

    static PlacedEntity copyWith(PlacedEntity e, int x, int y, Integer net) {
        // PlacedEntity.copy(x = x, y = y, net = net) through its copy$default (bits 2, 3 and 8).
        try {
            for (Method m : PlacedEntity.class.getDeclaredMethods()) {
                if (!m.getName().equals("copy$default")) continue;
                Object[] a = new Object[m.getParameterCount()];
                Class<?>[] ts = m.getParameterTypes();
                for (int i = 0; i < a.length; i++) a[i] = ts[i] == int.class ? 0 : ts[i] == boolean.class ? false : ts[i] == double.class ? 0.0 : null;
                a[0] = e; a[3] = x; a[4] = y; a[9] = net;
                a[a.length - 2] = ~((1 << 2) | (1 << 3) | (1 << 8));
                return (PlacedEntity) m.invoke(null, a);
            }
        } catch (Exception ex) { throw new RuntimeException(ex); }
        throw new IllegalStateException("no copy$default");
    }

    static PlacedEntity copyAt(PlacedEntity e, int x, int y) {
        // PlacedEntity.copy(x = x, y = y) through its copy$default (bit 2: x, bit 3: y).
        try {
            for (Method m : PlacedEntity.class.getDeclaredMethods()) {
                if (!m.getName().equals("copy$default")) continue;
                Object[] a = new Object[m.getParameterCount()];
                Class<?>[] ts = m.getParameterTypes();
                for (int i = 0; i < a.length; i++) a[i] = ts[i] == int.class ? 0 : ts[i] == boolean.class ? false : ts[i] == double.class ? 0.0 : null;
                a[0] = e; a[3] = x; a[4] = y;
                int mask = ~((1 << 2) | (1 << 3));
                a[a.length - 2] = mask;
                return (PlacedEntity) m.invoke(null, a);
            }
        } catch (Exception ex) { throw new RuntimeException(ex); }
        throw new IllegalStateException("no copy$default");
    }

    static void dumpCompact(String game, List<PlacedEntity> es, List<GroundTile> ground, int w, int h) throws Exception {
        Compaction c = CompactKt.compactLayout(es, ground, w, h);
        StringBuilder map = new StringBuilder("{\"xs\":[");
        for (int x = -2; x < w + 2; x++) map.append(x == -2 ? "" : ",").append(c.x(x));
        map.append("],\"ys\":[");
        for (int y = -2; y < h + 2; y++) map.append(y == -2 ? "" : ",").append(c.y(y));
        map.append("]}");
        out.add("{\"fn\":\"compactLayout\",\"args\":{\"game\":" + game + ",\"entities\":" + json(es) + ",\"tiles\":" + json(ground)
            + ",\"w\":" + w + ",\"h\":" + h + "},\"result\":{\"entities\":" + json(c.getEntities()) + ",\"tiles\":" + json(c.getTiles())
            + ",\"w\":" + c.getW() + ",\"h\":" + c.getH() + ",\"rows\":" + c.getRowsRemoved() + ",\"cols\":" + c.getColsRemoved()
            + ",\"map\":" + map + "}}");
    }
}
