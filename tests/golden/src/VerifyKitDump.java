// Writes the in-game verification kit (src/main/kotlin/emit/VerifyKit.kt) as data for the Rust version:
// crates/fo-core/resources/verify_kit.json, each case's id, title, what to check, and its blueprint (JSON).
// Run: tests/golden/make.sh (base game data, as `--verify-kit` ran).
import emit.*;
import geom.Layout;
import java.io.*;
import java.lang.reflect.Field;
import java.nio.file.*;
import java.util.*;

public class VerifyKitDump {
    static String q(String s) {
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
    static String bp(Layout l, String label, BuildQuality q) throws Exception {
        Field f = Layout.class.getDeclaredField("label");
        f.setAccessible(true);
        if (label != null) f.set(l, label);
        return BlueprintKt.toJson(BlueprintKt.toBlueprint(l, q));
    }
    public static void main(String[] args) throws Exception {
        data.LoaderKt.loadRootData("recipes.json");
        VerifyKit k = VerifyKit.INSTANCE;
        List<VerifyKit.Case> all = new ArrayList<>(k.getCases());
        all.addAll(k.getSpaceAgeCases());
        StringBuilder sb = new StringBuilder("{\n\"cases\": [\n");
        for (int i = 0; i < all.size(); i++) {
            var c = all.get(i);
            sb.append(i == 0 ? "" : ",\n").append("{\"id\": ").append(q(c.getId())).append(", \"title\": ").append(q(c.getTitle()))
                .append(", \"check\": ").append(q(c.getCheck())).append(", \"space_age\": ").append(i >= k.getCases().size())
                .append(",\n \"blueprint\": ").append(bp(c.getLayout(), c.getTitle(), c.getQuality())).append("}");
        }
        sb.append("\n],\n\"t1_hand\": ").append(bp(k.getT1Hand(), null, new BuildQuality("normal", "normal", "normal", "pipe", "pipe-to-ground"))).append("\n}\n");
        Files.writeString(Path.of(args[0]), sb.toString());
        System.err.println(all.size() + " cases");
    }
}
