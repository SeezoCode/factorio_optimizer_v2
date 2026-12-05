// Dumps how the Kotlin version reads job files and tuning, for the Rust port's parity test
// (crates/fo-core/tests/config_parity.rs). Run: tests/golden/make.sh
// Args: output file, then job files. Each job: its JSON as the Kotlin version writes it back (every default filled
// in), or the error it was refused with; plus derived values (weave tier, reserved areas, module quality).
import config.*;
import kotlinx.serialization.json.*;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

public class ConfigDump {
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

    static String overrideCase(String json) {
        try {
            JsonObject o = (JsonObject) Json.Default.parseToJsonElement(json);
            return "{\"ok\": " + new Tuning().withOverrides(o).toJson() + "}";
        } catch (Exception e) {
            return "{\"error\": " + q(String.valueOf(e.getMessage())) + "}";
        }
    }

    public static void main(String[] args) throws Exception {
        String out = args[0];
        StringBuilder sb = new StringBuilder("{\n");
        sb.append("\"tuning_builtin\": ").append(new Tuning().toJson()).append(",\n");
        sb.append("\"tuning_defaults\": ").append(Tuning.Companion.defaults().toJson()).append(",\n");
        PlaceTuning pt = Tuning.Companion.defaults().getPlace();
        sb.append("\"q\": [");
        for (int k = 0; k <= 80; k++) sb.append(k == 0 ? "" : ", ").append(pt.q(k));
        sb.append("],\n");
        String[] overrides = {
            "{\"route\": {\"p_mult\": 1.3}}",
            "{\"place\": {\"q_table\": [[1, 1], [2, 3]], \"beta\": 7}}",
            "{\"route\": {\"pmult\": 1.3}}",
            "{\"route\": {\"p_mult\": \"x\"}}",
            "{\"search\": 3}",
            "{}",
        };
        sb.append("\"overrides\": [");
        for (int i = 0; i < overrides.length; i++) sb.append(i == 0 ? "" : ", ").append("[").append(q(overrides[i])).append(", ").append(overrideCase(overrides[i])).append("]");
        sb.append("],\n\"jobs\": [\n");
        for (int i = 1; i < args.length; i++) {
            String f = args[i];
            sb.append(i == 1 ? "" : ",\n").append("[").append(q(f)).append(", ");
            try {
                RunConfiguration c = RunConfiguration.Companion.parse(Files.readString(Path.of(f)));
                String json = RunConfigurationKt.getStrictJson().encodeToString(RunConfiguration.Companion.serializer(), c);
                var w = c.weave();
                StringBuilder rr = new StringBuilder("[");
                var rects = RunConfigurationKt.reservedRects(c, 40, 30);
                for (int k = 0; k < rects.size(); k++) { var r = rects.get(k); rr.append(k == 0 ? "" : ", ").append("[").append(r.getX()).append(", ").append(r.getY()).append(", ").append(r.getW()).append(", ").append(r.getH()).append("]"); }
                rr.append("]");
                sb.append("{\"ok\": ").append(json)
                    .append(", \"weave\": ").append(w == null ? "null" : "[" + q(w.getKey()) + ", " + w.getThroughput() + "]")
                    .append(", \"module_quality\": ").append(q(c.moduleQuality()))
                    .append(", \"reserved\": ").append(rr)
                    .append(", \"b14\": ").append(c.trick("B14"))
                    .append("}");
            } catch (Exception e) {
                sb.append("{\"error\": ").append(q(e.getClass().getSimpleName() + ": " + e.getMessage())).append("}");
            }
            sb.append("]");
        }
        sb.append("\n]\n}\n");
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(out)), "UTF-8")) { o.write(sb.toString()); }
    }
}
