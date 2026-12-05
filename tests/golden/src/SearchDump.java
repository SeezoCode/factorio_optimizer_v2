// Dumps whole searches of the Kotlin version (search/Search.kt) for the Rust port's parity tests
// (crates/fo-core/tests/search_parity.rs): one thread, a time budget no search reaches (the extra rounds end it) and
// the router's endgame untimed (TrialTrace.untimed), so a search repeats exactly. Written: its progress lines (the
// times taken out), attempts.tsv (without its two time columns), the improvements and the best layout's summary.
// Run: tests/golden/make.sh (needs the trace hook search/TrialTrace.kt: build/libs first on the class path).
// Args: output file, then cases <name>|<job file>. The plan each search ran on goes in too (plan.json format).
import config.*;
import data.*;
import plan.*;
import search.*;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

public class SearchDump {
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
    static String strs(List<String> xs) {
        StringBuilder b = new StringBuilder("[");
        for (int i = 0; i < xs.size(); i++) b.append(i == 0 ? "\n" : ",\n").append(q(xs.get(i)));
        return b.append("]").toString();
    }

    public static void main(String[] args) throws Exception {
        TrialTrace.untimed = true;
        StringBuilder sb = new StringBuilder("[");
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
            File out = Files.createTempDirectory("searchdump").toFile();
            List<String> lines = new ArrayList<>();
            long t0 = System.nanoTime();
            Search s = new Search(data, config, tuning, plan, out, () -> System.currentTimeMillis(), null,
                (TrialResult r) -> kotlin.Unit.INSTANCE, null,
                (String line) -> { lines.add(line.replaceFirst("^\\[\\s*[0-9.]+s\\] ", "")); return kotlin.Unit.INSTANCE; }, false);
            SearchResult r = s.run();
            double secs = (System.nanoTime() - t0) / 1e9;
            List<String> attempts = new ArrayList<>();
            for (String row : Files.readAllLines(new File(out, "attempts.tsv").toPath())) {
                String[] c = row.split("\t", -1);
                List<String> keep = new ArrayList<>();
                for (int i = 0; i < c.length; i++) if (i != 0 && i != 5) keep.add(c[i]);
                attempts.add(String.join("\t", keep));
            }
            StringBuilder imps = new StringBuilder("[");
            for (int i = 0; i < r.getImprovements().size(); i++) {
                Improvement m = r.getImprovements().get(i);
                imps.append(i == 0 ? "" : ",").append("{\"w\":").append(m.getW()).append(",\"h\":").append(m.getH())
                    .append(",\"score\":").append(d(m.getScore())).append(",\"belts\":").append(m.getBelts())
                    .append(",\"undergrounds\":").append(m.getUndergrounds()).append(",\"inserters\":").append(m.getInserters())
                    .append(",\"seed\":").append(m.getSeed()).append("}");
            }
            imps.append("]");
            TrialResult b = r.getBest();
            String best = b == null ? "null" : "{\"w\":" + b.getW() + ",\"h\":" + b.getH() + ",\"seed\":" + b.getSeed()
                + ",\"score\":" + d(b.getScore()) + ",\"entities\":" + b.getLayout().getEntities().size() + "}";
            System.err.println(name + ": " + r.getTrials() + " trials, best " + (b == null ? "none" : b.getW() + "x" + b.getH()) + ", " + String.format("%.1f", secs) + "s");
            sb.append(a == 1 ? "\n" : ",\n").append("{\"name\":").append(q(name)).append(",\"file\":").append(q(file))
                .append(",\"data\":").append(q(dataFile)).append(",\"seconds\":").append(secs)
                .append(",\n\"plan\":").append(plan.toJson())
                .append(",\n\"trials\":").append(r.getTrials()).append(",\"improvements\":").append(imps).append(",\"best\":").append(best)
                .append(",\n\"log\":").append(strs(lines)).append(",\n\"attempts\":").append(strs(attempts)).append("}");
        }
        sb.append("]\n");
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(args[0])), "UTF-8")) { o.write(sb.toString()); }
    }
}
