// Dumps how the Kotlin version reads and writes blueprints, for the Rust port's parity test
// (crates/fo-core/tests/blueprint_parity.rs). Run: tests/golden/make.sh
// Args: output file, then cases "name|data file|blueprint file" (a blueprint string, or blueprint JSON when the file
// ends in .json). Each case: the layout read from it, and the blueprint (JSON) written back from that layout. The
// hand-made "features" case also gets seeds and a keep-at-most pipe (which no blueprint reads back) and a build
// quality before it is written back.
import data.LoaderKt;
import emit.*;
import geom.*;
import java.io.*;
import java.lang.reflect.Field;
import java.nio.file.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

public class BlueprintDump {
    static String q(String s) {
        if (s == null) return "null";
        StringBuilder b = new StringBuilder("\"");
        for (char c : s.toCharArray()) {
            switch (c) {
                case '"' -> b.append("\\\"");
                case '\\' -> b.append("\\\\");
                case '\n' -> b.append("\\n");
                default -> { if (c < 0x20) b.append(String.format("\\u%04x", (int) c)); else b.append(c); }
            }
        }
        return b.append('"').toString();
    }
    static String list(List<String> l) {
        if (l == null) return "null";
        StringBuilder b = new StringBuilder("[");
        for (int i = 0; i < l.size(); i++) b.append(i == 0 ? "" : ",").append(q(l.get(i)));
        return b.append("]").toString();
    }
    static String cond(CircuitCondition c) {
        if (c == null) return "null";
        return "{\"signal\":" + q(c.getSignal()) + ",\"comparator\":" + q(c.getComparator()) + ",\"constant\":" + c.getConstant() + ",\"fluid\":" + c.getFluid() + "}";
    }
    static String layout(Layout l) {
        StringBuilder b = new StringBuilder("{\"w\":" + l.getW() + ",\"h\":" + l.getH() + ",\"label\":" + q(l.getLabel()) + ",\"entities\":[");
        var es = l.getEntities();
        for (int i = 0; i < es.size(); i++) {
            PlacedEntity e = es.get(i);
            StringBuilder seeds = new StringBuilder();
            if (e.getSeeds() == null) seeds.append("null");
            else {
                seeds.append("[");
                for (int k = 0; k < e.getSeeds().size(); k++) {
                    var t = e.getSeeds().get(k);
                    seeds.append(k == 0 ? "" : ",").append("[").append(q(t.getFirst())).append(",").append(t.getSecond()).append(",").append(t.getThird()).append("]");
                }
                seeds.append("]");
            }
            b.append(i == 0 ? "" : ",\n").append("{\"name\":").append(q(e.getName())).append(",\"kind\":").append(q(e.getKind().name()))
                .append(",\"x\":").append(e.getX()).append(",\"y\":").append(e.getY()).append(",\"dir\":").append(q(e.getDir().name()))
                .append(",\"recipe\":").append(q(e.getRecipe())).append(",\"item\":").append(q(e.getItem())).append(",\"fluid\":").append(q(e.getFluid()))
                .append(",\"net\":").append(e.getNet()).append(",\"mirror\":").append(e.getMirror()).append(",\"drain\":").append(e.getDrain())
                .append(",\"w\":").append(e.getW()).append(",\"h\":").append(e.getH()).append(",\"circuit\":").append(cond(e.getCircuit()))
                .append(",\"modules\":").append(list(e.getModules())).append(",\"blacklist\":").append(list(e.getBlacklist()))
                .append(",\"whitelist\":").append(list(e.getWhitelist())).append(",\"seeds\":").append(seeds)
                .append(",\"keep_at_most\":").append(e.getKeepAtMost()).append(",\"read_belt\":").append(e.getReadBelt())
                .append(",\"read_contents\":").append(e.getReadContents()).append(",\"request\":").append(e.getRequest())
                .append(",\"bar\":").append(e.getBar()).append(",\"logistic\":").append(cond(e.getLogistic())).append("}");
        }
        b.append("],\"wires\":[");
        for (int i = 0; i < l.getWires().size(); i++) { var w = l.getWires().get(i); b.append(i == 0 ? "" : ",").append("[").append(w.getFirst()).append(",").append(w.getSecond()).append("]"); }
        b.append("],\"tiles\":[");
        for (int i = 0; i < l.getTiles().size(); i++) { var t = l.getTiles().get(i); b.append(i == 0 ? "" : ",").append("[").append(q(t.getName())).append(",").append(t.getX()).append(",").append(t.getY()).append("]"); }
        b.append("],\"circuit_wires\":[");
        for (int i = 0; i < l.getCircuitWires().size(); i++) { var w = l.getCircuitWires().get(i); b.append(i == 0 ? "" : ",").append("[").append(w.getFirst()).append(",").append(w.getSecond()).append(",").append(w.getThird()).append("]"); }
        return b.append("]}").toString();
    }
    static void set(Object o, String field, Object v) throws Exception {
        Field f = o.getClass().getDeclaredField(field);
        f.setAccessible(true);
        f.set(o, v);
    }

    public static void main(String[] args) throws Exception {
        String out = args[0];
        StringBuilder sb = new StringBuilder("{\"cases\": [\n");
        for (int i = 1; i < args.length; i++) {
            String[] p = args[i].split("\\|");
            String name = p[0], data = p[1], file = p[2];
            LoaderKt.loadRootData(data);
            String text = Files.readString(Path.of(file));
            Blueprint bp = file.endsWith(".json")
                ? BlueprintKt.getBlueprintJson().decodeFromString(BlueprintRoot.Companion.serializer(), text).getBlueprint()
                : BlueprintKt.decodeBlueprint(text);
            Layout l = BlueprintKt.toLayout(bp, 50, 40);
            BuildQuality bq = new BuildQuality("normal", "normal", "normal", "pipe", "pipe-to-ground");
            if (name.equals("features")) {
                set(l.getEntities().get(0), "seeds", List.of(new kotlin.Triple<>("iron-plate", 0, 10), new kotlin.Triple<>("copper-plate", 1, 5)));
                set(l.getEntities().get(19), "keepAtMost", 0.5);
                bq = new BuildQuality("rare", "epic", "legendary", "ht-pipes", "ht-pipes-to-ground");
            }
            String bpJson = BlueprintKt.toJson(BlueprintKt.toBlueprint(l, bq));
            // The string the Kotlin version writes, read back: the codec's own round trip.
            String again = BlueprintKt.toJson(BlueprintKt.decodeBlueprint(EncodeKt.compressAndEncode(bpJson)));
            if (!again.equals(bpJson)) throw new IllegalStateException("round trip differs for " + name);
            sb.append(i == 1 ? "" : ",\n").append("{\"name\":").append(q(name)).append(",\"data\":").append(q(data)).append(",\"file\":").append(q(file))
                .append(",\"layout\":").append(layout(l)).append(",\n\"blueprint\":").append(bpJson).append("}");
            System.err.println(name + ": " + l.getEntities().size() + " entities");
        }
        sb.append("\n]}\n");
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(out)), "UTF-8")) { o.write(sb.toString()); }
    }
}
