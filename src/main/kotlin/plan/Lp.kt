package plan

import com.google.ortools.Loader
import com.google.ortools.linearsolver.MPSolver
import config.PlannerTuning
import config.RunConfiguration
import data.FurnaceEntity
import data.GameConstants
import data.RocketSiloEntity
import data.AssemblingMachineEntity
import data.Recipe
import data.RootData
import data.fluidBoxes
import data.craftingCategories
import data.craftingSpeed
import data.gameName
import config.AUTO_MACHINES

/** Resources the base game mines or pumps; they may always be supplied through a port. */
val BASE_RAW = setOf("iron-ore", "copper-ore", "stone", "coal", "wood", "crude-oil", "water", "uranium-ore", "raw-fish")

/** Categories no base crafting machine should take even if listed (placeholders; recycling unless the job asks). */
private val EXCLUDED_CATEGORIES = setOf("parameters")
internal val RECYCLING_CATEGORIES = setOf("recycling", "recycling-or-hand-crafting")

/** A recycling recipe that turns an item into a quarter of itself (the way recyclers destroy items). */
fun selfRecycling(r: Recipe): Boolean =
    r.inAny(RECYCLING_CATEGORIES) && r.ingredients.size == 1 && r.products.size == 1 && r.products[0].name == r.ingredients[0].name

/** Whether the job's [config.RecyclingConfig] allows recycling recipe [r] (true for any other recipe). */
fun recyclingAllowed(r: Recipe, config: RunConfiguration): Boolean {
    if (!r.inAny(RECYCLING_CATEGORIES)) return true
    // Quality production climbs by recycling what is not wanted.
    if (config.qualityProduction?.recycle == true && !selfRecycling(r)) return true
    val rc = config.recycling
    return when (rc.mode) {
        "off" -> false
        "void" -> selfRecycling(r) && r.ingredients[0].name in rc.voidItems
        else -> if (selfRecycling(r)) r.ingredients[0].name in rc.voidItems else true
    }
}
/** Categories whose recipes only destroy an item (Py's burner: any item into a fifth of an ash). */
internal val ITEM_VOID_CATEGORIES = setOf("py-incineration")

/** A recipe that only destroys one item, in the game's void building for items. */
fun itemVoid(r: Recipe): Boolean = r.inAny(ITEM_VOID_CATEGORIES) && r.ingredients.size == 1 && !r.ingredients[0].isFluid

/** Whether the job burns the surplus of the item [r] destroys ([config.SinkConfig.burn]); false for any other recipe. */
fun burnAllowed(r: Recipe, config: RunConfiguration): Boolean =
    itemVoid(r) && config.sinks.burn.let { b -> "*" in b || gameName(r.ingredients[0].name) in b }

// Emptying barrels gains nothing, except for a fluid nothing else makes (Py's milk: see solveRates); filling them
// only when a recipe takes a filled barrel (Py does), which the program sees itself.
private val EXCLUDED_SUBGROUPS = setOf("empty-barrel")

/** Crafts/s every recipe a plan uses runs at least (see solveRates). */
const val MIN_CRAFTS = 1e-4

/** A recipe the planner may use, with the machine that will craft it. */
data class RecipeChoice(val recipe: Recipe, val machine: String, val speed: Double) {
    /** Seconds of one machine per craft. */
    val machineTime get() = recipe.energy / speed
}

data class LpResult(
    /** Crafts per second per recipe used. */
    val crafts: Map<RecipeChoice, Double>,
    /** Items/s (fluids: units/s) supplied through ports. */
    val supply: Map<String, Double>,
    /** Items/s leaving the block beyond what stays inside: targets plus surplus by-products. */
    val output: Map<String, Double>,
    val targets: Map<String, Double>,
    val fluids: Set<String>,
    /** With planner.margin: items that only go round (carriers), balanced exactly and never to overflow. */
    val rings: Set<String> = emptySet(),
)

/** The machines a job may use, in preference order (first machine able to craft a category wins). */
fun effectiveMachines(config: RunConfiguration, data: RootData? = null): List<String> =
    (config.machines ?: (listOf(config.machine) + listOf("electric-furnace", "chemical-plant", "oil-refinery", "centrifuge")))
        .flatMap { m -> if (m == AUTO_MACHINES) (data?.let { autoMachines(it, config, config.machines!!.filter { x -> x != m }) } ?: emptyList()) else listOf(m) }
        .let { if ((config.recycling.mode != "off" || config.qualityProduction?.recycle == true) && "recycler" !in it) it + "recycler" else it }
        .distinct()

/**
 * "auto" in a job's machines: per recipe category that [listed] machines do not craft, the game data's best machine
 * for it ([RunConfiguration.machineTier]: fastest or slowest), electric machines and farms (with their modules)
 * before burners, never a hidden one, one with a fixed recipe, or one matching the job's skip list.
 */
fun autoMachines(data: RootData, config: RunConfiguration, listed: List<String>): List<String> {
    val covered = listed.flatMap { data.craftingCategories(it) }.toSet()
    // 0: electric (and farms), 1: burns a fuel fluid, 2: burns fuel items.
    data class Cand(val name: String, val cats: List<String>, val burner: Int, val speed: Double)
    val cands = data.entities.values.mapNotNull { e ->
        val (cats, source, hidden, fixed) = when (e) {
            is AssemblingMachineEntity -> listOf(e.craftingCategories, e.energySource, e.hidden, e.fixedRecipe)
            is FurnaceEntity -> listOf(e.craftingCategories, e.energySource, e.hidden, null)
            // Rocket silos (for launch products, see withLaunchProducts); not Py's mega farm, a silo of one part.
            is RocketSiloEntity -> if (e.rocketPartsRequired > 1) listOf(e.craftingCategories, e.energySource, e.hidden, e.fixedRecipe) else return@mapNotNull null
            else -> return@mapNotNull null
        }
        @Suppress("UNCHECKED_CAST") cats as List<String>
        if (hidden == true || config.skipRecipes.any { it in e.name }) return@mapNotNull null
        if (source != "electric" && source != "burner" && !(source == "fluid" && fluidFuel(data, e.name, config) != null)) return@mapNotNull null
        val base = data.craftingSpeed(e.name, config.quality)
        val speed = if (needsModules(data, e.name)) {
            val m = farmModule(data, e.name) ?: return@mapNotNull null
            base * e.moduleInventorySize * (data.items[m]?.moduleEffects?.speed ?: 0.0)
        } else base
        // A machine with a fixed recipe (Py's clay pit) makes only that one: after the others of its category.
        Cand(e.name, cats.filter { it != "parameters" }, when (source) { "burner" -> 2; "fluid" -> 1; else -> 0 } + (if (fixed != null) 10 else 0), speed)
    }
    val out = LinkedHashSet<String>()
    cands.flatMap { it.cats }.distinct().filter { it !in covered }.sorted().forEach { cat ->
        val ranked = cands.filter { cat in it.cats }.sortedWith(compareBy<Cand>({ it.burner }, { if (config.machineTier == "slowest") it.speed else -it.speed }, { it.name }))
        ranked.firstOrNull()?.let { out += it.name }
        // Fixed-recipe machines each make their own recipe, so every one of them is a choice.
        ranked.filter { it.burner >= 10 }.groupBy { fixedRecipeOf(data, it.name) }.values.forEach { out += it.first().name }
    }
    return out.toList()
}

/**
 * Whether [machine] has a fluid box for each of [r]'s fluids: the game will not set a recipe with more fluids than
 * boxes (Py's fish farm has two output boxes; its doused fish-egg recipe makes three fluids, and the router never
 * found a pipe for the third). Machines whose boxes were not exported pass.
 */
fun fluidsFit(data: RootData, r: Recipe, machine: String): Boolean {
    val boxes = (data.entities[machine] as? data.CraftingEntity)?.fluidBoxes ?: return true
    val ins = boxes.count { it.productionType == "input" || it.productionType == "input-output" }
    val outs = boxes.count { it.productionType == "output" || it.productionType == "input-output" }
    val (fi, fo) = data.fluidBoxes(r, machine)
    return (fi.values.maxOrNull() ?: 0) <= ins && (fo.values.maxOrNull() ?: 0) <= outs
}

/** The one recipe a machine is built to make, if any (Py's clay pit, the rocket silo). */
fun fixedRecipeOf(data: RootData, machine: String): String? = when (val e = data.entities[machine]) {
    is AssemblingMachineEntity -> e.fixedRecipe
    is RocketSiloEntity -> e.fixedRecipe
    else -> null
}

/** Raw resources when the job lists none: the game data's mined and pumped resources (exporter data), else the base game's. */
fun defaultRaw(data: RootData): Set<String> =
    data.resources?.values?.flatMap { r -> r.products.orEmpty().map { it.name } }?.toSet()?.plus(BASE_RAW) ?: BASE_RAW

/**
 * The fuel a burner machine burns: the job's [RunConfiguration.fuel] when the machine takes its category (coal for
 * furnaces), else the item named after one of the machine's fuel categories (nutrients for a biochamber), else
 * any item of such a category. Null for electric machines.
 */
/**
 * The fuel fluid a machine burning one takes (Py's glassworks): the job's [RunConfiguration.fluidFuel], else the
 * raw fluid that holds the most energy, else any fuel fluid. Null for other machines, or when none burns.
 */
fun fluidFuel(data: RootData, machine: String, config: RunConfiguration): String? {
    val fe = when (val e = data.entities[machine]) {
        is AssemblingMachineEntity -> e.fluidEnergy.takeIf { e.energySource == "fluid" }
        is FurnaceEntity -> e.fluidEnergy.takeIf { e.energySource == "fluid" }
        else -> null
    } ?: return null
    if (fe.burnsFluid == false) return null
    fe.fluidBox.filter?.let { return it }
    config.fluidFuel?.let { return it }
    val raw = config.rawResources?.toSet() ?: defaultRaw(data)
    val fuels = data.fluids.values.filter { it.fuelValue > 0 }
    return (fuels.filter { it.name in raw }.ifEmpty { fuels }).maxWithOrNull(compareBy({ it.fuelValue }, { it.name }))?.name
}

fun fuelItem(data: RootData, machine: String, config: RunConfiguration): String? {
    fluidFuel(data, machine, config)?.let { return it }
    val e = data.entities[machine]
    val burner = (e as? FurnaceEntity)?.energySource == "burner" || (e as? AssemblingMachineEntity)?.energySource == "burner"
    if (!burner) return null
    val cats = (e as? FurnaceEntity)?.fuelCategories ?: (e as? AssemblingMachineEntity)?.fuelCategories ?: listOf("chemical")
    if (data.items[config.fuel]?.allFuelCategories?.any { it in cats } == true) return config.fuel
    cats.forEach { c -> if (data.items[c]?.allFuelCategories?.contains(c) == true) return c }
    return data.items.values.filter { it.allFuelCategories.any { c -> c in cats } && it.fuelValue > 0 }.minByOrNull { it.name }?.name
        ?: error("no fuel for '$machine' (fuel categories $cats)")
}

/** Fuel per craft for burner machines (items of [fuelItem]); 0 for electric machines. */
fun fuelPerCraft(data: RootData, choice: RecipeChoice, fuelItem: String?): Double {
    if (fuelItem == null) return 0.0
    val e = data.entities[choice.machine]
    val watts = (e as? FurnaceEntity)?.energyConsumption ?: (e as AssemblingMachineEntity).energyConsumption
    // A fuel fluid burns at the machine's effectivity.
    data.fluids[fuelItem]?.let { f ->
        val eff = ((e as? AssemblingMachineEntity)?.fluidEnergy ?: (e as? FurnaceEntity)?.fluidEnergy)?.effectivity ?: 1.0
        val value = f.fuelValue.toDouble().takeIf { it > 0 } ?: error("'$fuelItem' is not a fuel")
        return watts * choice.machineTime / (value * eff)
    }
    val fuelValue = data.items[fuelItem]?.fuelValue?.takeIf { it > 0 } ?: error("'$fuelItem' is not a fuel")
    return watts * choice.machineTime / fuelValue
}

/**
 * Productivity of a recipe in its machine: the machine's own bonus (+50% in a foundry, electromagnetic plant or
 * biochamber) plus research bonuses from the job, capped at the recipe's maximum; none if the recipe allows none.
 */
fun productivity(data: RootData, c: RecipeChoice, config: RunConfiguration): Double {
    if (!c.recipe.allowedEffects.productivity) return 0.0
    val e = data.entities[c.machine]
    val base = (e as? AssemblingMachineEntity)?.effectReceiver?.baseEffect?.get("productivity")
        ?: (e as? FurnaceEntity)?.effectReceiver?.baseEffect?.get("productivity") ?: 0.0
    val researched = config.research.productivity[emit.splitQuality(c.recipe.name).first] ?: 0.0
    return minOf(base + researched + moduleProductivity(data, config, c.recipe, c.machine),
        c.recipe.maximumProductivity.toDouble())
}

/** What burning [fuel] of [fuelItem] per craft leaves behind (Py's ash), or null: the fuel's burnt result, one per fuel item. */
fun burntPerCraft(data: RootData, fuelItem: String?, fuel: Double): Pair<String, Double>? =
    if (fuel <= 0 || fuelItem == null) null else data.items[fuelItem]?.burntResult?.let { it to fuel }

/**
 * Products per craft with productivity. The bonus applies to the part of a product above the same item's
 * ingredient amount, so catalysts (Kovarex, asteroid chunks) gain nothing from it. [P] VERIFY
 */
fun productsPerCraft(data: RootData, c: RecipeChoice, config: RunConfiguration): Map<String, Double> {
    val p = productivity(data, c, config)
    val ingredients = c.recipe.ingredients.groupBy { it.name }.mapValues { (_, l) -> l.sumOf { it.amount } }
    return c.recipe.products.groupBy { it.name }.mapValues { (name, ps) ->
        val amount = ps.sumOf { it.expectedAmount }
        amount + p * maxOf(0.0, amount - (ingredients[name] ?: 0.0))
    }
}

/**
 * Stage 1 rates as a linear program: crafts/s per recipe, supply per input, output per item, minimising
 * machine area plus small costs for inputs and larger ones for surplus by-products. Handles recipes with
 * several products (oil processing, cracking, Kovarex) and several recipes per item.
 */
fun solveRates(data: RootData, config: RunConfiguration, tun: PlannerTuning, warn: (String) -> Unit): LpResult {
    val machines = effectiveMachines(config, data)
    val sourced = config.sources.map { it.name }.toSet()
    val overrides = config.recipeOverrides
    val categoryFilter = config.recipeCategories?.toSet()

    // Fluids only a barrel holds: Py's milk and arqad jelly come from emptying barrels the animals fill.
    val onlyBarrelled = data.recipes.values.filter { it.subgroup in EXCLUDED_SUBGROUPS }.flatMap { r -> r.products.filter { it.type == "fluid" }.map { it.name } }
        .filter { f -> data.recipes.values.none { r -> r.subgroup !in EXCLUDED_SUBGROUPS && r.products.any { it.name == f } } }.toSet()
    val choices = data.recipes.values.mapNotNull { r ->
        val barrelOnly = r.subgroup in EXCLUDED_SUBGROUPS && r.products.any { it.name in onlyBarrelled }
        if (r.inAny(EXCLUDED_CATEGORIES) || (r.subgroup in EXCLUDED_SUBGROUPS && !barrelOnly) || r.name in config.forbiddenRecipes) return@mapNotNull null
        // Hidden recipes (recycling excepted) and the job's skip list (Py's upgrade and voiding recipes),
        // unless a recipe override names it.
        // (sinks.burn: the void recipes of the items it names, hidden and on Py's skip list as they are.)
        val named = r.name in config.recipeOverrides.values || burnAllowed(r, config)
        if (!named && r.hidden == true && !r.inAny(RECYCLING_CATEGORIES)) return@mapNotNull null
        if (!named && config.skipRecipes.any { it in r.name }) return@mapNotNull null
        if (!recyclingAllowed(r, config)) return@mapNotNull null
        if (categoryFilter != null && !r.inAny(categoryFilter)) return@mapNotNull null
        if (r.products.isEmpty()) return@mapNotNull null
        // Items the job supplies are not made inside the block.
        val main = r.mainProduct?.name
        if (main != null && main in sourced) return@mapNotNull null
        // recipe_overrides: only the chosen recipe may make that item.
        if (overrides.any { (item, chosen) -> chosen != r.name && r.products.any { it.name == item } }) return@mapNotNull null
        // A farm with no module it can take does not work. A furnace-type machine picks its recipe from what comes in:
        // a recipe it shares its ingredients with another of the machine's is not one it can be told to make (Py's
        // compost plant took sporopollenin for biomass, not the planned fungal substrate).
        val m = machines.firstOrNull { r.inAny(data.craftingCategories(it)) && (!needsModules(data, it) || farmModule(data, it, r) != null) &&
            fixedRecipeOf(data, it).let { f -> f == null || f == gameName(r.name) } &&
            (GameConstants.takesRecipe(it) || !furnaceAmbiguous(data, r, it)) && fluidsFit(data, r, it) } ?: return@mapNotNull null
        // Modules and the planned beacons make the machine faster (see Modules.kt).
        RecipeChoice(r, m, moduleSpeed(data, config, r, m, plannedBeacons(data, config, r, m)))
    }

    val fluids = HashSet<String>()
    data.recipes.values.forEach { r ->
        r.ingredients.filter { it.isFluid }.forEach { fluids += it.name }
        r.products.filter { it.type == "fluid" }.forEach { fluids += it.name }
    }
    val targets = config.targets.groupBy { it.name }.mapValues { (_, t) -> t.sumOf { it.amount } }

    // Net amount per craft for every item a recipe touches (catalysts cancel).
    val net = choices.associateWith { c ->
        val m = HashMap<String, Double>()
        productsPerCraft(data, c, config).forEach { (item, amount) -> m.merge(item, amount, Double::plus) }
        c.recipe.ingredients.forEach { m.merge(it.name, -it.amount, Double::plus) }
        val fuelItem = fuelItem(data, c.machine, config)
        val fuel = fuelPerCraft(data, c, fuelItem)
        if (fuel > 0) m.merge(fuelItem!!, -fuel, Double::plus)
        burntPerCraft(data, fuelItem, fuel)?.let { (b, n) -> m.merge(b, n, Double::plus) }
        m
    }
    val items = (net.values.flatMap { it.keys } + targets.keys + sourced).toSortedSet()

    Loader.loadNativeLibraries()
    val solver = MPSolver.createSolver("GLOP") ?: error("GLOP solver unavailable")
    val inf = MPSolver.infinity()
    val x = choices.associateWith { solver.makeNumVar(0.0, inf, "x_${it.recipe.name}") }
    val raw = config.rawResources?.toSet() ?: defaultRaw(data)
    // A target the block can make is made, not passed through from a raw input (sulfuric acid on Vulcanus).
    val makeable = choices.flatMap { c -> c.recipe.products.map { it.name } }.toSet()
    val supplyAllowed = items.filter { it in sourced || (it in raw && !(it in targets && it in makeable)) }.toSet()
    val s = supplyAllowed.associateWith { solver.makeNumVar(0.0, inf, "s_$it") }
    // Items the job voids by recycling may not leave the block (unless they are targets): their surplus is destroyed.
    // (And the items sinks.burn names, where a void recipe for them was among the choices.)
    val burned = choices.filter { burnAllowed(it.recipe, config) }.map { it.recipe.ingredients[0].name }.toSet()
    val voided = (if (config.recycling.mode == "off") emptySet() else config.recycling.voidItems.toSet()) + burned
    val out = items.associateWith { solver.makeNumVar(0.0, if (it in voided && it !in targets) 0.0 else inf, "o_$it") }
    items.forEach { item ->
        val t = targets[item] ?: 0.0
        val row = solver.makeConstraint(t, t, "bal_$item")
        choices.forEach { c -> net.getValue(c)[item]?.let { row.setCoefficient(x.getValue(c), it) } }
        s[item]?.let { row.setCoefficient(it, 1.0) }
        row.setCoefficient(out.getValue(item), -1.0)
    }
    val obj = solver.objective()
    choices.forEach { c ->
        val e = data.entities.getValue(c.machine)
        obj.setCoefficient(x.getValue(c), c.machineTime * e.width * e.height / 9.0)
    }
    s.forEach { (item, v) -> obj.setCoefficient(v, if (item in fluids) tun.supplyCostFluid else tun.supplyCostItem) }
    // Items the job lets leave on a mixed belt (quality production's other qualities among them) leave almost free:
    // otherwise the planner would rather turn them into something else that leaves in smaller numbers.
    val mayLeave = config.mixedOutputs.flatMap { it.items }.toSet()
    out.forEach { (item, v) ->
        if (item !in targets) obj.setCoefficient(v, (if (item in fluids) tun.surplusCostFluid else tun.surplusCostItem) * (if (item in mayLeave) 0.01 else 1.0))
    }
    obj.setMinimization()
    // FO_LP_DUMP=<file>: write the first LP (MPS) before solving it, to try solver settings on it outside.
    System.getenv("FO_LP_DUMP")?.let { java.io.File(it).writeText(solver.exportModelAsMpsFormat(false, false)) }
    // GLOP's primal simplex can cycle on this program: Py science 2 without olechemicals-from-skin ran an hour in this
    // solve, while the same program written out and read back solves in 0.6 s. Two minutes, then the dual simplex (the
    // rounds below keep their own limits; the parameters go back to the defaults, so other plans stay as they were).
    solver.setTimeLimit(120_000)
    var status = solver.solve()
    if (status != MPSolver.ResultStatus.OPTIMAL && status != MPSolver.ResultStatus.FEASIBLE) {
        warn("planner: the simplex gave up on the program ($status); solving it again with the dual simplex")
        solver.reset()
        solver.setSolverSpecificParametersAsString("use_dual_simplex: true")
        status = solver.solve()
        solver.setSolverSpecificParametersAsString("use_dual_simplex: false")
    }
    if (status != MPSolver.ResultStatus.OPTIMAL && status != MPSolver.ResultStatus.FEASIBLE) {
        val missing = targets.keys.filter { t -> choices.none { c -> c.recipe.products.any { it.name == t } } && t !in supplyAllowed }
        // What the targets need that nothing can make from what may enter: walk down from each target through
        // recipes whose ingredients cannot all be made, to items no usable recipe makes at all.
        val reach = supplyAllowed.toMutableSet()
        var grew = true
        while (grew) {
            grew = false
            choices.forEach { c -> if (c.recipe.ingredients.all { it.name in reach }) c.recipe.products.forEach { p -> if (reach.add(p.name)) grew = true } }
        }
        val leaves = sortedSetOf<String>(); val seen = HashSet<String>()
        fun down(item: String, depth: Int) {
            if (item in reach || !seen.add(item) || depth > 40 || leaves.size >= 12) return
            val makers = choices.filter { c -> c.recipe.products.any { it.name == item } }
            if (makers.isEmpty()) { leaves += item; return }
            makers.minByOrNull { c -> c.recipe.ingredients.count { it.name !in reach } }!!.recipe.ingredients.filter { it.name !in reach }.forEach { down(it.name, depth + 1) }
        }
        targets.keys.forEach { down(it, 0) }
        error("No production plan: LP status $status" + (if (missing.isNotEmpty()) "; nothing can make $missing" else "") +
            (if (leaves.isNotEmpty()) "; it needs, and nothing it may use makes: $leaves (add them to raw_resources or sources, or allow a machine that makes them)" else ""))
    }
    val eps = 1e-9
    // Machines are whole: a recipe run at 1% of a machine costs a machine, not 1% of one. With many recipes to choose
    // from (Pyanodon's 10,000) the program above would rather run hundreds of recipes at slivers of a machine, each to
    // use up some by-product. So, for big recipe sets, it is solved again a few times with each recipe it used costed
    // per craft at its whole machines (ceil(m) / m times as much at m machines' worth); the solution whose whole
    // machines, inputs and leftovers cost least is kept.
    fun area(c: RecipeChoice) = data.entities.getValue(c.machine).let { c.machineTime * it.width * it.height / 9.0 }
    fun snapshot() = Triple(x.mapValues { it.value.solutionValue() }, s.mapValues { it.value.solutionValue() }, out.mapValues { it.value.solutionValue() })
    fun trueCost(sol: Triple<Map<RecipeChoice, Double>, Map<String, Double>, Map<String, Double>>): Double =
        sol.first.entries.sumOf { (c, v) -> if (v <= eps) 0.0 else kotlin.math.ceil(v * c.machineTime - 1e-6) / c.machineTime * area(c) } +
            sol.second.entries.sumOf { (i, v) -> v * (if (i in fluids) tun.supplyCostFluid else tun.supplyCostItem) } +
            sol.third.entries.sumOf { (i, v) -> if (i in targets) 0.0 else v * (if (i in fluids) tun.surplusCostFluid else tun.surplusCostItem) * (if (i in mayLeave) 0.01 else 1.0) }
    var best = snapshot()
    if (choices.size > 1000) {
        var bestCost = trueCost(best)
        var cur = best
        val touched = best.first.filterValues { it > eps }.keys.toMutableSet()
        val snapshotUsed = touched.size
        // Each round at most 2 minutes (a re-weighted program can stall the simplex); one that runs out ends the rounds.
        // (20 s was enough on an idle machine but not beside two game instances: the rounds then stopped at a load-
        // dependent point and the plan changed from run to run.)
        solver.setTimeLimit(120_000)
        var stalled = false
        repeat(6) {
            if (stalled) return@repeat
            choices.forEach { c ->
                val v = cur.first[c] ?: 0.0
                val m = v * c.machineTime
                // At most 1,000 times a machine's area (a sliver of 1e-6 of a machine would weigh a million times and
                // leave the simplex with numbers it cannot handle).
                obj.setCoefficient(x.getValue(c), if (v > eps) area(c) * kotlin.math.ceil(m - 1e-6).coerceAtLeast(1.0) / m.coerceAtLeast(1e-3) else area(c))
            }
            // From scratch: GLOP restarting from the last round's basis stalls or gives up on the numbers ("abnormal")
            // on Py red science, where a fresh solve takes under a second.
            solver.reset()
            val st = solver.solve()
            if (st != MPSolver.ResultStatus.OPTIMAL) { stalled = true; return@repeat }
            val next = snapshot()
            val used = next.first.filterValues { it > eps }.keys
            touched += used
            if (used == cur.first.filterValues { it > eps }.keys) { cur = next; return@repeat }
            cur = next
            val cost = trueCost(next)
            if (cost < bestCost) { best = next; bestCost = cost }
        }
        // Then a fixed charge per recipe: among the recipes those rounds touched, an integer program where a recipe
        // used at all costs at least one machine. Kept if its whole machines, inputs and leftovers cost less.
        // Only worth it when the rounds found other recipes to use: otherwise every recipe used is needed.
        val firstUsed = snapshotUsed
        val fc = if (touched.size == firstUsed) null
            else fixedCharge(touched.toList(), net, items, targets, supplyAllowed, fluids, mayLeave, voided, tun, ::area, best.first)
        val before = bestCost
        fc?.let {
            val full = Triple(choices.associateWith { c -> fc.first[c] ?: 0.0 }, fc.second, fc.third)
            val cost = trueCost(full)
            if (cost < bestCost) { best = full; bestCost = cost }
        }
        if (touched.size > firstUsed) warn("planner: ${touched.size} recipes tried; whole-machine cost ${"%.1f".format(before)} -> ${"%.1f".format(bestCost)}" +
            (if (fc == null) " (integer program: no solution in time)" else "") + ", ${best.first.count { it.value > eps }} recipes used")
    }
    // The chosen recipes, solved again exactly. The integer program (SCIP) accepts balances off by up to about 1e-6/s,
    // which at Py's rates makes items from nothing (Py science 2: biofilm for nickel at 1.2e-7 crafts/s, its fibres
    // from no recipe at all), and the rounds' solution can carry slivers. Here the plain program balances every item
    // exactly with the chosen recipes, others allowed at 100 times their machine cost where the chosen cannot; and
    // every recipe used runs at least [MIN_CRAFTS] (a craft every 2.8 hours), so no flow is one the split, router and
    // validator take for rounding (soft: a loop that cannot be raised stays below, at a high cost).
    if (choices.size > 1000 || best.first.values.any { it > eps && it < MIN_CRAFTS }) {
        val chosen = best.first.filterValues { it > 0.0 }.keys
        choices.forEach { c ->
            obj.setCoefficient(x.getValue(c), area(c) * (if (c in chosen) 1.0 else 100.0) + (if (c in chosen) 0.0 else 1.0))
            x.getValue(c).setBounds(0.0, inf)
        }
        val slack = HashMap<RecipeChoice, com.google.ortools.linearsolver.MPVariable>()
        fun floorFor(cs: Collection<RecipeChoice>) = cs.filter { it !in slack }.forEach { c ->
            slack[c] = solver.makeNumVar(0.0, MIN_CRAFTS, "under_${c.recipe.name}").also { v ->
                solver.makeConstraint(MIN_CRAFTS, inf, "floor_${c.recipe.name}").apply { setCoefficient(x.getValue(c), 1.0); setCoefficient(v, 1.0) }
                obj.setCoefficient(v, 1e6)
            }
        }
        floorFor(chosen.filter { (best.first[it] ?: 0.0) > eps })
        solver.setTimeLimit(60_000)
        var st = MPSolver.ResultStatus.NOT_SOLVED
        // A recipe the exact balance brings in at a sliver is left out and the balance solved again (flooring it instead
        // snowballed: each floor needs more inputs, which bring more slivers; Py science 1 went from 63 recipes to 819).
        // One that cannot be left out (the balance fails without it) stays, as thin as it is. Never a change to the
        // program after its last solve: the values read then are stale (Py science 1 came out with no machines at all).
        val forbidden = HashSet<RecipeChoice>()
        var round = 0
        while (true) {
            solver.reset()
            st = solver.solve()
            if (st != MPSolver.ResultStatus.OPTIMAL) {
                if (forbidden.isEmpty()) break
                // Leaving the last ones out broke the balance: let them back in and settle for the slivers.
                forbidden.forEach { x.getValue(it).setBounds(0.0, inf) }
                forbidden.clear()
                solver.reset()
                st = solver.solve()
                break
            }
            val thinNew = choices.filter { c -> c !in chosen && x.getValue(c).solutionValue().let { it > eps && it < MIN_CRAFTS } }
            if (thinNew.isEmpty() || round++ == 3) break
            thinNew.forEach { x.getValue(it).setBounds(0.0, 0.0); forbidden += it }
        }
        if (st == MPSolver.ResultStatus.OPTIMAL) {
            val before = best.first.count { it.value > eps }
            best = snapshot()
            val added = best.first.filter { it.value > eps && it.key !in chosen }.keys
            val under = slack.filterValues { it.solutionValue() > 1e-9 }.keys
            if (added.isNotEmpty()) warn("planner: balancing exactly took ${added.size} more recipes: ${added.take(6).joinToString { it.recipe.name }}")
            if (under.isNotEmpty()) warn("planner: ${under.size} recipes stay below $MIN_CRAFTS crafts/s: ${under.take(6).joinToString { it.recipe.name }}")
            if (before != best.first.count { it.value > eps }) warn("planner: $before recipes -> ${best.first.count { it.value > eps }} balanced exactly")
        } else warn("planner: solving the chosen recipes exactly failed ($st); the plan may be off by rounding")
    }
    val crafts = best.first.filterValues { it > eps }
    val supply = best.second.filterValues { it > eps }
    // What leaves the block: each target plus any surplus.
    val output = best.third.mapValues { it.value + (targets[it.key] ?: 0.0) }.filterValues { it > eps }
    if (tun.margin > 0) marginRates(crafts, net, targets, supplyAllowed, fluids, tun, ::area, warn)?.let { return it }
    output.filter { (k, v) -> k !in targets && v > 1e-6 }.forEach { (k, v) -> warn("by-product $k leaves the block at ${"%.3f".format(v)}/s") }
    return LpResult(crafts, supply, output, targets, fluids)
}

/**
 * planner.margin: the rates of the recipes in [crafts] raised (never lowered) until every item they make and use is
 * in surplus with makers slow and users fast by the margin, at the least machines and raw input. An item that cannot
 * be (it only goes round: a barrel, a cage, a heat brick) is found by solving for the least shortfall until nothing
 * else falls short, and is balanced exactly instead. Null (with a warning) when the program fails.
 */
private fun marginRates(
    crafts: Map<RecipeChoice, Double>, net: Map<RecipeChoice, Map<String, Double>>, targets: Map<String, Double>, supplyAllowed: Set<String>,
    fluids: Set<String>, tun: PlannerTuning, area: (RecipeChoice) -> Double, warn: (String) -> Unit,
): LpResult? {
    val d = tun.margin
    val used = crafts.keys.toList()
    val made = used.flatMap { c -> net.getValue(c).filterValues { it > 0 }.keys }.toSet()
    val taken = used.flatMap { c -> net.getValue(c).filterValues { it < 0 }.keys }.toSet()
    // What may come in from outside is as good as raw: no surplus asked of it.
    val rows = (((made intersect taken) + targets.keys.filter { it in made }) - supplyAllowed).sorted()
    val flow = rows.associateWith { i -> used.sumOf { c -> (-(net.getValue(c)[i] ?: 0.0)).coerceAtLeast(0.0) * crafts.getValue(c) } + (targets[i] ?: 0.0) }
    val rings = HashSet<String>()
    val inf = MPSolver.infinity()
    // Variables are rates against the exact plan's and rows are divided by the item's flow: Py's rates span six
    // orders of magnitude and the plain program came back "abnormal".
    fun solve(stage: Int): Pair<Map<RecipeChoice, Double>, Map<String, Double>>? {
        val solver = MPSolver.createSolver("GLOP") ?: return null
        val u = used.associateWith { solver.makeNumVar(1.0, inf, "u_${it.recipe.name}") }
        val obj = solver.objective()
        val slack = HashMap<String, com.google.ortools.linearsolver.MPVariable>()
        rows.forEach { i ->
            val f = flow.getValue(i).coerceAtLeast(1e-12)
            val ring = i in rings
            val t = (targets[i] ?: 0.0) / f
            val row = solver.makeConstraint(t, if (ring) t else inf, "m_$i")
            used.forEach { c ->
                val n = net.getValue(c)[i] ?: return@forEach
                row.setCoefficient(u.getValue(c), n * crafts.getValue(c) / f * (if (ring) 1.0 else if (n > 0) 1 - d else 1 + d))
            }
            if (stage == 1 && !ring) slack[i] = solver.makeNumVar(0.0, inf, "short_$i").also { row.setCoefficient(it, 1.0); obj.setCoefficient(it, 1.0) }
        }
        if (stage == 2) used.forEach { c ->
            val rawUse = net.getValue(c).entries.sumOf { (i, n) -> if (n < 0 && i in supplyAllowed) -n * (if (i in fluids) tun.supplyCostFluid else tun.supplyCostItem) else 0.0 }
            obj.setCoefficient(u.getValue(c), crafts.getValue(c) * (area(c) + rawUse))
        }
        obj.setMinimization()
        solver.setTimeLimit(60_000)
        if (solver.solve() != MPSolver.ResultStatus.OPTIMAL) return null
        return u.mapValues { it.value.solutionValue() * crafts.getValue(it.key) } to slack.mapValues { it.value.solutionValue() }
    }
    for (round in 0 until 12) {
        val short = (solve(1) ?: run { warn("planner: rates with a margin: the program failed; the plan stays balanced exactly"); return null })
            .second.filterValues { it > 1e-6 }.keys
        if (short.isEmpty()) break
        rings += short
    }
    val x = solve(2)?.first ?: run { warn("planner: rates with a margin: the program failed; the plan stays balanced exactly"); return null }
    val balance = HashMap<String, Double>()
    used.forEach { c -> net.getValue(c).forEach { (i, n) -> balance.merge(i, n * x.getValue(c), Double::plus) } }
    val supply = balance.filter { (i, v) -> i in supplyAllowed && v < -1e-9 }.mapValues { -it.value }
    val output = (balance.filter { (i, v) -> v > 1e-9 && (i !in rings || i in targets) }).toSortedMap()
    val before = crafts.entries.sumOf { (c, v) -> v * area(c) }
    val after = x.entries.sumOf { (c, v) -> v * area(c) }
    warn("planner: rates with a margin of ${"%.1f".format(d * 100)}%: machine time ${"%.2f".format(after / before)} times the exact plan's; " +
        "${rings.size} carriers balanced exactly" + (if (rings.isEmpty()) "" else ": ${rings.sorted().take(8).joinToString()}"))
    return LpResult(x, supply, output, targets, fluids, rings)
}


/**
 * The planner's balance as a mixed-integer program over [cands] only: each recipe's crafts x, and y = 1 if it is used
 * at all, x <= big * y, at a cost of one machine's area for y. Solved by SCIP for at most a minute; the best solution
 * found by then, or null.
 */
private fun fixedCharge(
    cands: List<RecipeChoice>, net: Map<RecipeChoice, Map<String, Double>>, items: Set<String>, targets: Map<String, Double>,
    supplyAllowed: Set<String>, fluids: Set<String>, mayLeave: Set<String>, voided: Set<String>, tun: PlannerTuning,
    area: (RecipeChoice) -> Double, start: Map<RecipeChoice, Double>,
): Triple<Map<RecipeChoice, Double>, Map<String, Double>, Map<String, Double>>? {
    val solver = MPSolver.createSolver("SCIP") ?: return null
    val inf = MPSolver.infinity()
    val x = cands.associateWith { solver.makeNumVar(0.0, inf, "x_${it.recipe.name}") }
    val y = cands.associateWith { solver.makeIntVar(0.0, 1.0, "y_${it.recipe.name}") }
    cands.forEach { c ->
        // At most 500 machines of a recipe.
        val row = solver.makeConstraint(-inf, 0.0, "use_${c.recipe.name}")
        row.setCoefficient(x.getValue(c), 1.0); row.setCoefficient(y.getValue(c), -500.0 / c.machineTime)
    }
    val used = cands.flatMap { net.getValue(it).keys }.toSet() + targets.keys
    val its = items.filter { it in used }
    val s = supplyAllowed.filter { it in used }.associateWith { solver.makeNumVar(0.0, inf, "s_$it") }
    val out = its.associateWith { solver.makeNumVar(0.0, if (it in voided && it !in targets) 0.0 else inf, "o_$it") }
    its.forEach { item ->
        val t = targets[item] ?: 0.0
        val row = solver.makeConstraint(t, t, "bal_$item")
        cands.forEach { c -> net.getValue(c)[item]?.let { row.setCoefficient(x.getValue(c), it) } }
        s[item]?.let { row.setCoefficient(it, 1.0) }
        row.setCoefficient(out.getValue(item), -1.0)
    }
    val obj = solver.objective()
    cands.forEach { c -> obj.setCoefficient(x.getValue(c), area(c)); obj.setCoefficient(y.getValue(c), area(c) / c.machineTime) }
    s.forEach { (item, v) -> obj.setCoefficient(v, if (item in fluids) tun.supplyCostFluid else tun.supplyCostItem) }
    out.forEach { (item, v) -> if (item !in targets) obj.setCoefficient(v, (if (item in fluids) tun.surplusCostFluid else tun.surplusCostItem) * (if (item in mayLeave) 0.01 else 1.0)) }
    obj.setMinimization()
    // The best solution so far as a start, so the solver has one to improve on.
    val hintVars = cands.flatMap { listOf(x.getValue(it), y.getValue(it)) }.toTypedArray()
    val hintVals = cands.flatMap { val v = start[it] ?: 0.0; listOf(v, if (v > 1e-9) 1.0 else 0.0) }.toDoubleArray()
    solver.setHint(hintVars, hintVals)
    // A node limit, not a clock: the same plan whatever else the machine is doing (under a time limit Py science 1 came
    // out at 58 machines on an idle machine and 262 beside two game instances, and --resume refused the changed plan).
    // The clock stays only as a safety net.
    solver.setSolverSpecificParametersAsString("limits/nodes = ${tun.fixedChargeNodes}\nrandomization/randomseedshift = 0\n")
    solver.setTimeLimit(600_000)
    val st = solver.solve()
    if (st != MPSolver.ResultStatus.OPTIMAL && st != MPSolver.ResultStatus.FEASIBLE) return null
    return Triple(x.mapValues { it.value.solutionValue() }, s.mapValues { it.value.solutionValue() }, out.mapValues { it.value.solutionValue() })
}


/** Whether another recipe [machine] (a furnace: it picks its recipe from its input) can make takes the same items as [r]. */
private fun furnaceAmbiguous(data: RootData, r: Recipe, machine: String): Boolean {
    val cats = data.craftingCategories(machine)
    // Fluids count: Py's barrel machine fills a barrel with whatever fluid it is given.
    fun takes(x: Recipe) = x.ingredients.map { gameName(it.name) }.toSet()
    val mine = takes(r)
    if (r.ingredients.none { !it.isFluid }) return false
    return data.recipes.values.any { o -> o.name != r.name && gameName(o.name) != gameName(r.name) && o.hidden != true && o.inAny(cats) && takes(o) == mine }
}
