// Dumps the Kotlin version's production plans, for the Rust port's planner parity test
// (crates/fo-core/tests/plan_parity.rs). Run: tests/golden/make.sh (one JVM per job: game data loads set
// process-wide tables).
// Args: output file, job file. The output: the job, the recipes quality production, raw by-products and launch
// products changed or added (with the job's mixed outputs and machines after quality production), and the plan as
// plan.json has it, or the error planning failed with; and the seconds planning took.
import config.*;
import data.*;
import plan.*;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

public class PlanDump {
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
    static String d(Double v) { return v == null ? "null" : (v.isNaN() || v.isInfinite() ? q(v.toString()) : v.toString()); }

    static String recipe(Recipe r) {
        StringBuilder b = new StringBuilder("{\"ingredients\": [");
        for (int i = 0; i < r.getIngredients().size(); i++) {
            Ingredient g = r.getIngredients().get(i);
            b.append(i == 0 ? "" : ", ").append("[").append(q(g.getName())).append(", ").append(q(g.getType())).append(", ").append(d(g.getAmount())).append("]");
        }
        b.append("], \"products\": [");
        for (int i = 0; i < r.getProducts().size(); i++) {
            Product p = r.getProducts().get(i);
            b.append(i == 0 ? "" : ", ").append("[").append(q(p.getName())).append(", ").append(q(p.getType())).append(", ").append(d(p.getAmount()))
                .append(", ").append(d(p.getProbability())).append(", ").append(d(p.getExtraCountFraction())).append(", ").append(d(p.getExpectedAmount())).append("]");
        }
        b.append("], \"main\": ").append(q(r.getMainProduct() == null ? null : r.getMainProduct().getName()));
        b.append(", \"hidden\": ").append(r.getHidden());
        return b.append("}").toString();
    }

    public static void main(String[] args) throws Exception {
        String out = args[0], file = args[1];
        StringBuilder sb = new StringBuilder("{\"file\": " + q(file));
        try {
            RunConfiguration config0 = RunConfiguration.Companion.parse(Files.readString(Path.of(file)));
            Tuning tuning = Tuning.Companion.defaults().withOverrides(config0.getTuning());
            String dataFile = config0.getData() == null ? "recipes.json" : config0.getData();
            sb.append(", \"data\": ").append(q(dataFile));
            RootData base = LoaderKt.loadRootData(dataFile);
            var p = QualityKt.withQualityProduction(base, config0);
            RunConfiguration config = p.getSecond();
            RootData data = LaunchesKt.withLaunchProducts(ByproductsKt.withRawByproducts(p.getFirst(), config));
            sb.append(", \"prepared\": {\"recipes\": {");
            boolean first = true;
            for (var e : data.getRecipes().entrySet()) {
                Recipe was = base.getRecipes().get(e.getKey());
                if (was != null && was.equals(e.getValue())) continue;
                sb.append(first ? "" : ",\n").append(q(e.getKey())).append(": ").append(recipe(e.getValue()));
                first = false;
            }
            sb.append("}, \"mixed_outputs\": [");
            for (int i = 0; i < config.getMixedOutputs().size(); i++) {
                MixedOutput m = config.getMixedOutputs().get(i);
                sb.append(i == 0 ? "" : ", ").append("{\"edge\": ").append(q(m.getEdge())).append(", \"items\": [");
                for (int k = 0; k < m.getItems().size(); k++) sb.append(k == 0 ? "" : ", ").append(q(m.getItems().get(k)));
                sb.append("]}");
            }
            sb.append("], \"machines\": ");
            if (config.getMachines() == null) sb.append("null");
            else {
                sb.append("[");
                for (int i = 0; i < config.getMachines().size(); i++) sb.append(i == 0 ? "" : ", ").append(q(config.getMachines().get(i)));
                sb.append("]");
            }
            sb.append(", \"effective_machines\": [");
            List<String> em = LpKt.effectiveMachines(config, data);
            for (int i = 0; i < em.size(); i++) sb.append(i == 0 ? "" : ", ").append(q(em.get(i)));
            sb.append("]}");
            long t0 = System.nanoTime();
            try {
                ProductionPlan plan = PlanKt.buildPlan(data, config, tuning);
                double secs = (System.nanoTime() - t0) / 1e9;
                sb.append(", \"seconds\": ").append(secs).append(",\n\"plan\": ").append(plan.toJson());
            } catch (Exception e) {
                sb.append(", \"error\": ").append(q(String.valueOf(e.getMessage())));
            }
        } catch (Exception e) {
            sb.append(", \"job_error\": ").append(q(String.valueOf(e.getMessage())));
        }
        sb.append("}\n");
        try (var o = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(out)), "UTF-8")) { o.write(sb.toString()); }
        System.err.println(file + " done");
    }
}
