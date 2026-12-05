// Dumps what the Kotlin version reads from game data files, for the Rust port's parity test
// (crates/fo-core/tests/data_parity.rs). Run: tests/golden/make.sh
import com.google.gson.*;
import data.*;
import java.io.*;
import java.util.*;
import java.util.zip.GZIPOutputStream;

public class DataDump {
    static JsonElement j(Object o) {
        if (o == null) return JsonNull.INSTANCE;
        if (o instanceof JsonElement e) return e;
        if (o instanceof Boolean b) return new JsonPrimitive(b);
        if (o instanceof Number n) return new JsonPrimitive(n.doubleValue());
        if (o instanceof String s) return new JsonPrimitive(s);
        if (o instanceof kotlin.Pair<?, ?> p) { JsonArray a = new JsonArray(); a.add(j(p.getFirst())); a.add(j(p.getSecond())); return a; }
        if (o instanceof Collection<?> c) { JsonArray a = new JsonArray(); for (Object x : c) a.add(j(x)); return a; }
        if (o instanceof Map<?, ?> m) { JsonObject r = new JsonObject(); for (var e : m.entrySet()) r.add(String.valueOf(e.getKey()), j(e.getValue())); return r; }
        if (o instanceof geom.Dir d) return new JsonPrimitive(d.name());
        if (o instanceof geom.Tile t) { JsonArray a = new JsonArray(); a.add(t.getX()); a.add(t.getY()); return a; }
        throw new IllegalArgumentException("no json for " + o.getClass());
    }
    static JsonObject obj(Object... kv) { JsonObject o = new JsonObject(); for (int i = 0; i < kv.length; i += 2) o.add((String) kv[i], j(kv[i + 1])); return o; }

    static JsonObject ingredient(Ingredient i) {
        return obj("type", i.getType(), "name", i.getName(), "amount", i.getAmount(), "fluidbox_index", i.getFluidboxIndex(),
            "temperature", i.getTemperature(), "minimum_temperature", i.getMinimumTemperature(), "maximum_temperature", i.getMaximumTemperature());
    }
    static JsonObject product(Product p) {
        if (p == null) return null;
        return obj("type", p.getType(), "name", p.getName(), "amount", p.getAmount(), "probability", p.getProbability(), "temperature", p.getTemperature(),
            "fluidbox_index", p.getFluidboxIndex(), "expected", p.getExpectedAmount(), "chance", p.getChance(), "mean", p.getMeanAmount());
    }

    public static void main(String[] args) throws Exception {
        String name = args[0], out = args[1];
        RootData d = LoaderKt.loadRootData(name);
        GameConstants g = GameConstants.INSTANCE;
        JsonObject root = new JsonObject();
        root.add("game_version", j(d.getGameVersion()));
        root.add("recipe_order", j(new ArrayList<>(d.getRecipes().keySet())));
        JsonObject recipes = new JsonObject();
        for (Recipe r : d.getRecipes().values()) {
            JsonArray ings = new JsonArray(); for (Ingredient i : r.getIngredients()) ings.add(ingredient(i));
            JsonArray prods = new JsonArray(); for (Product p : r.getProducts()) prods.add(product(p));
            AllowedEffects ae = r.getAllowedEffects();
            recipes.add(r.getName(), obj("name", r.getName(), "category", r.getCategory(), "all_categories", r.getAllCategories(),
                "ingredients", ings, "products", prods, "main_product", r.getMainProduct() == null ? null : product(r.getMainProduct()),
                "allowed_effects", ae == null ? null : obj("consumption", ae.getConsumption(), "speed", ae.getSpeed(), "productivity", ae.getProductivity(), "pollution", ae.getPollution(), "quality", ae.getQuality()),
                "maximum_productivity", r.getMaximumProductivity(), "energy", r.getEnergy(), "enabled", r.getEnabled(), "hidden", r.getHidden(),
                "productivity_bonus", r.getProductivityBonus(), "allowed_module_categories", r.getAllowedModuleCategories(), "translated_name", r.getTranslatedName()));
        }
        root.add("recipes", recipes);
        List<String> fluidNames = new ArrayList<>(d.getFluids().keySet()); Collections.sort(fluidNames);
        root.add("fluid_names_sorted", j(fluidNames));
        JsonObject fluids = new JsonObject();
        for (Fluid f : d.getFluids().values())
            fluids.add(f.getName(), obj("default_temperature", f.getDefaultTemperature(), "max_temperature", f.getMaxTemperature(), "translated_name", f.getTranslatedName(), "fuel_value", f.getFuelValue()));
        root.add("fluids", fluids);
        root.add("item_order", j(new ArrayList<>(d.getItems().keySet())));
        JsonObject items = new JsonObject();
        for (Item i : d.getItems().values()) {
            ModuleEffects me = i.getModuleEffects();
            items.add(i.getName(), obj("type", i.getType(), "stack_size", i.getStackSize(), "fuel_value", i.getFuelValue(), "all_fuel_categories", i.getAllFuelCategories(),
                "burnt_result", i.getBurntResult(), "category", i.getCategory(), "flags", i.getFlags(),
                "module_effects", me == null ? null : obj("consumption", me.getConsumption(), "speed", me.getSpeed(), "productivity", me.getProductivity(), "pollution", me.getPollution(), "quality", me.getQuality())));
        }
        root.add("items", items);
        root.add("entity_order", j(new ArrayList<>(d.getEntities().keySet())));
        JsonObject ents = new JsonObject();
        for (Entity e : d.getEntities().values()) {
            JsonObject o = obj("type", e.getType(), "width", e.getWidth(), "height", e.getHeight(), "module_inventory_size", e.getModuleInventorySize());
            if (e instanceof AssemblingMachineEntity a) { o.add("crafting_speed", j(a.getCraftingSpeed())); o.add("crafting_categories", j(a.getCraftingCategories())); o.add("energy_source", j(a.getEnergySource())); o.add("fixed_recipe", j(a.getFixedRecipe())); o.add("allowed_module_categories", j(a.getAllowedModuleCategories())); o.add("energy_consumption", j(a.getEnergyConsumption())); o.add("base_effect", j(a.getEffectReceiver() == null ? null : a.getEffectReceiver().getBaseEffect())); }
            if (e instanceof FurnaceEntity a) { o.add("crafting_speed", j(a.getCraftingSpeed())); o.add("crafting_categories", j(a.getCraftingCategories())); o.add("energy_source", j(a.getEnergySource())); o.add("allowed_module_categories", j(a.getAllowedModuleCategories())); o.add("energy_consumption", j(a.getEnergyConsumption())); o.add("base_effect", j(a.getEffectReceiver() == null ? null : a.getEffectReceiver().getBaseEffect())); }
            if (e instanceof RocketSiloEntity a) { o.add("crafting_speed", j(a.getCraftingSpeed())); o.add("crafting_categories", j(a.getCraftingCategories())); o.add("energy_source", j(a.getEnergySource())); o.add("fixed_recipe", j(a.getFixedRecipe())); o.add("rocket_parts_required", j(a.getRocketPartsRequired())); }
            if (e instanceof BeaconEntity a) { o.add("distribution_effectivity", j(a.getDistributionEffectivity())); o.add("supply_area_distance", j(a.getSupplyAreaDistance())); o.add("allowed_effects", j(a.getAllowedEffects())); }
            ents.add(e.getName(), o);
        }
        root.add("entities", ents);

        // The game tables (GameConstants after register).
        JsonObject t = new JsonObject();
        JsonObject tiers = new JsonObject();
        for (var bt : g.getBELT_TIERS().values()) tiers.add(bt.getKey(), obj("belt", bt.getBelt(), "underground", bt.getUnderground(), "splitter", bt.getSplitter(), "gap", bt.getMaxUndergroundGap(), "throughput", bt.getThroughput()));
        t.add("belt_tiers", tiers); t.add("belt_tier_order", j(new ArrayList<>(g.getBELT_TIERS().keySet())));
        JsonObject inss = new JsonObject();
        for (var i : g.getINSERTERS().values()) inss.add(i.getName(), obj("reach", i.getReach(), "filterable", i.getFilterable(), "base_rate", i.getBaseRate(), "bulk", i.getBulk(), "tier_cost", i.getTierCost(), "filter_slots", i.getFilterSlots()));
        t.add("inserters", inss); t.add("inserter_order", j(new ArrayList<>(g.getINSERTERS().keySet())));
        JsonObject poles = new JsonObject();
        for (var p : g.getPOLES().values()) poles.add(p.getName(), obj("size", p.getSize(), "supply_half", p.getSupplyHalf(), "wire_reach", p.getWireReach()));
        t.add("poles", poles);
        t.add("roboport", j(g.getROBOPORT()));
        JsonObject sizes = new JsonObject();
        for (var e : g.getMACHINE_SIZES().entrySet()) sizes.add(e.getKey(), j(e.getValue()));
        t.add("machine_sizes", sizes);
        t.add("supported_machines", j(g.getSUPPORTED_MACHINES()));
        t.add("made_temperatures", j(g.getMADE_TEMPERATURES()));
        JsonObject voids = new JsonObject();
        for (String f : fluidNames) { var v = g.fluidVoid(f); if (v != null) voids.add(f, j(v)); }
        t.add("fluid_voids", voids);
        JsonObject machines = new JsonObject();
        for (String m : g.getMACHINE_SIZES().keySet()) {
            JsonArray conns = new JsonArray();
            for (var c : g.baseFluidConnections(m)) conns.add(obj("flow", c.getFlow().name(), "index", c.getIndex(), "dx", c.getDx(), "dy", c.getDy(), "side", c.getSide()));
            var sz = g.getMACHINE_SIZES().get(m);
            machines.add(m, obj("takes_recipe", g.takesRecipe(m), "launches", g.launches(m), "connections", conns, "only_with_fluid", g.connectionsOnlyWithFluidRecipe(m),
                "fuel_input", g.fuelInputIndex(m), "result_tile", g.resultTile(m, sz.getFirst(), sz.getSecond(), 0, 0, 0, false), "result_tile_r1m", g.resultTile(m, sz.getFirst(), sz.getSecond(), 10, 20, 1, true)));
        }
        t.add("machines", machines);
        root.add("tables", t);

        // Which box each fluid of a recipe uses in each machine that makes it.
        JsonObject boxes = new JsonObject();
        int n = 0;
        for (Recipe r : d.getRecipes().values()) {
            boolean fluid = r.getIngredients().stream().anyMatch(Ingredient::isFluid) || r.getProducts().stream().anyMatch(p -> p.getType().equals("fluid"));
            if (!fluid) continue;
            JsonObject per = new JsonObject();
            for (Entity e : d.getEntities().values()) {
                List<String> cats = LoaderKt.craftingCategories(d, e.getName());
                if (cats.stream().noneMatch(c -> r.getAllCategories().contains(c))) continue;
                per.add(e.getName(), j(DataModelKt.fluidBoxes(d, r, e.getName())));
            }
            per.add("", j(DataModelKt.fluidBoxes(d, r, null)));
            boxes.add(r.getName(), per);
        }
        root.add("fluid_boxes", boxes);

        try (Writer w = new OutputStreamWriter(new GZIPOutputStream(new FileOutputStream(out)), "UTF-8")) {
            new GsonBuilder().serializeNulls().create().toJson(root, w);
        }
        System.out.println("wrote " + out + " (" + d.getRecipes().size() + " recipes)");
    }
}
