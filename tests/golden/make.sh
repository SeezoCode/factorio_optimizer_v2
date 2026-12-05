#!/usr/bin/env bash
# Regenerates the golden files from the Kotlin version (build/install and build/libs: ./gradlew installDist jar; JDK 25).
# Only while the Kotlin code is in the repository (the kotlin-legacy branch keeps it afterwards).
set -e
cd "$(dirname "$0")/../.."
j() { java --enable-native-access=ALL-UNNAMED -cp 'build/install/factorio_optimizer_v2/lib/*' "$@"; }
for f in recipes.json data/krastorio2.json data/pyanodon.json; do
    n=$(basename "$f" .json)
    j tests/golden/src/DataDump.java "$f" "tests/golden/data_$n.json.gz"
done
# Job files: every job in the repository (in this order: the game tables a job's data loads stay for the next), then
# the hand-made edge cases.
jobs() {
    ls src/main/resources/config.json src/main/resources/example_config.json src/test/resources/jobs/*.json \
        jobs/*.json jobs/py_sciences/*.json solves/jobs/*.json docs/community_benchmark/jobs/*.json 2>/dev/null
    ls tests/golden/jobs_invalid/*.json
}
j tests/golden/src/ConfigDump.java tests/golden/config.json.gz $(jobs)
# Blueprints: a hand-made one with every feature (base game), and factories from solves/ (Pyanodon).
P=data/pyanodon.json
cases="features|recipes.json|tests/golden/blueprints/features.json"
for d in auto_L0 mil_L5 py1_L5 py3_L5; do cases="$cases $d|$P|solves/$d/best_output_string.txt $d-test|$P|solves/$d/test_output_string.txt"; done
for d in logi_x2 py2_L2g chem_L1; do cases="$cases $d|$P|solves/$d/best_output_string.txt"; done
j tests/golden/src/BlueprintDump.java tests/golden/blueprints.json.gz $cases
# Plans: every job in the repository and the planner's own cases, one JVM each (three at a time; Pyanodon's take up to
# a quarter of an hour each). PLANS=<pattern> limits them to job files matching it.
mkdir -p tests/golden/plans
{ jobs | grep -v jobs_invalid; ls tests/golden/jobs_plan/*.json; } | grep -E "${PLANS:-.}" |
    xargs -P 3 -I{} sh -c 'f="{}"; n=$(echo "${f%.json}" | sed "s|/|__|g"); \
        java --enable-native-access=ALL-UNNAMED -cp "build/install/factorio_optimizer_v2/lib/*" tests/golden/src/PlanDump.java "tests/golden/plans/$n.json.gz" "$f" >/dev/null'
# Validator: layouts trials of jobs make (base game, Krastorio) and Pyanodon factories from solves/, each broken on
# purpose by seeded edits (one JVM per game data).
v() { j tests/golden/src/ValidateDump.java tests/golden/validate "$@"; }
J=src/test/resources/jobs; V=tests/golden/jobs_validate; JP=tests/golden/jobs_plan; C=docs/community_benchmark/jobs
v "trial|t1|$J/t1.json|8,10|1,2" "trial|t2|$J/t2.json|12,14|1,2" "trial|t3|$J/t3.json|24|1,2" "trial|t4|$J/t4.json|24|1,2" \
  "trial|acid|$J/acid.json|16,24|1" "trial|cross|$J/cross.json|20,28|1" "trial|fork|$J/fork.json|16,24|1" "trial|pair|$J/pair.json|16,24|1" \
  "trial|t1_heat|$V/t1_heat.json|12,14|1,2" "trial|t2_heat_lattice|$V/t2_heat_lattice.json|22|1,2" "trial|t3_test|$V/t3_test.json|24|1" \
  "trial|t4_infinity|$V/t4_infinity.json|24|1,2" "trial|gleba|$V/gleba.json|20,24|1,2" "trial|stacking|$V/stacking.json|18|1,2" \
  "trial|plastic_out|$V/plastic_out.json|24,30|1" "trial|beacons|$JP/beacons.json|24,28|1" "trial|quality_recycle|$JP/quality_recycle.json|16,36|1" \
  "trial|biochamber|$JP/biochamber.json|16|1" "trial|platform|$JP/platform.json|24|1" "trial|uranium|$JP/uranium.json|24|1" \
  "trial|kovarex|$JP/kovarex.json|24|1" "trial|chest_sinks|$JP/chest_sinks.json|20,24|1" "trial|plastic_sinks|$JP/plastic.json|24,30|1" \
  "trial|stone_furnace|$JP/stone_furnace.json|16|1" "trial|foundry_research|$JP/foundry_research.json|20|1" "trial|di_duos|$JP/di_duos.json|20|1" \
  "trial|acid_made|$JP/acid_made.json|24|1" "trial|scrap_mixed|$JP/scrap_mixed.json|20|1" \
  "trial|red_1_am1|$C/red_1_am1.json|20,24|1" "trial|green_1_am1|$C/green_1_am1.json|24,28|1" "trial|circuit_6_am2_fast|$C/circuit_6_am2_fast.json|24|1" \
  "trial|rg_1p5_am2|$C/rg_1p5_am2.json|28,32|1" "trial|t4_manual|$V/t4_manual.json|24|1"
v "bp|edges|recipes.json|tests/golden/blueprints/validator_edges.json|80" \
  "bp|edges_manual|recipes.json|tests/golden/blueprints/validator_edges.json|80|manual"
v "trial|krastorio_red_green|jobs/krastorio_red_green.json|30,36|1"
v "bp|py_auto_L0|$P|solves/auto_L0/best_output_string.txt|20" "bp|py_auto_L0_test|$P|solves/auto_L0/test_output_string.txt|20" \
  "bp|py_py1_L5|$P|solves/py1_L5/best_output_string.txt|12" "bp|py_chem_L1|$P|solves/chem_L1/best_output_string.txt|12" \
  "bp|py_logi_x2|$P|solves/logi_x2/best_output_string.txt|12" "bp|py_py3_L5_test|$P|solves/py3_L5/test_output_string.txt|8"
# Trials: every stage of the trials the validator's cases ran, and variants for the placer's other paths (column starts,
# clusters and cells, snap moves, the path belt cost), traced through search/TrialTrace.kt: the trace hook is in the jar
# (./gradlew jar), which goes first on the class path. The router's endgame runs untimed so that runs repeat exactly.
t() { java --enable-native-access=ALL-UNNAMED -cp "build/libs/factorio_optimizer_v2-2.0.jar:build/install/factorio_optimizer_v2/lib/*" \
    tests/golden/src/TrialDump.java tests/golden/trials "$@"; }
T=tests/golden/jobs_trials
t "t1|$J/t1.json|8,10|1,2" "t2|$J/t2.json|12,14|1,2" "t3|$J/t3.json|24|1,2" "t4|$J/t4.json|24|1,2" \
  "acid|$J/acid.json|16,24|1" "cross|$J/cross.json|20,28|1" "fork|$J/fork.json|16,24|1" "pair|$J/pair.json|16,24|1" \
  "t1_heat|$V/t1_heat.json|12,14|1,2" "t2_heat_lattice|$V/t2_heat_lattice.json|22|1,2" "t3_test|$V/t3_test.json|24|1" \
  "t4_infinity|$V/t4_infinity.json|24|1,2" "gleba|$V/gleba.json|20,24|1,2" "stacking|$V/stacking.json|18|1,2" \
  "plastic_out|$V/plastic_out.json|24,30|1" "beacons|$JP/beacons.json|24,28|1" "quality_recycle|$JP/quality_recycle.json|16,36|1" \
  "biochamber|$JP/biochamber.json|16|1" "platform|$JP/platform.json|24|1" "uranium|$JP/uranium.json|24|1" \
  "kovarex|$JP/kovarex.json|24|1" "chest_sinks|$JP/chest_sinks.json|20,24|1" "plastic_sinks|$JP/plastic.json|24,30|1" \
  "stone_furnace|$JP/stone_furnace.json|16|1" "foundry_research|$JP/foundry_research.json|20|1" "di_duos|$JP/di_duos.json|20|1" \
  "acid_made|$JP/acid_made.json|24|1" "scrap_mixed|$JP/scrap_mixed.json|20|1" \
  "red_1_am1|$C/red_1_am1.json|20,24|1" "green_1_am1|$C/green_1_am1.json|24,28|1" "circuit_6_am2_fast|$C/circuit_6_am2_fast.json|24|1" \
  "rg_1p5_am2|$C/rg_1p5_am2.json|28,32|1" "t4_manual|$V/t4_manual.json|24|1" \
  "t3_columns|$T/t3_columns.json|24|1,2" "t4_columns_only|$T/t4_columns_only.json|24|1" "t4_mixed_across|$T/t4_mixed_across.json|24|1,2" \
  "t3_path|$T/t3_path.json|24|1" "circuit_clusters|$T/circuit_clusters.json|24|1" "green_clusters|$T/green_clusters.json|24|1" \
  "red_snap|$T/red_snap.json|20|1" "chem_cells|$T/chem_cells.json|40|1"
t "krastorio_red_green|jobs/krastorio_red_green.json|30,36|1"
# Power: more calls of every power/ function than the trials make (their stage inputs varied, test copies, valves,
# seeds, farm modules, the Kotlin tests' cases), each with its arguments. After the trials: it reads them.
j tests/golden/src/PowerDump.java tests/golden/trials tests/golden/power.json.gz
# Route helpers: more calls of ringPorts, port ends, cracking control, loop gates, overflow exits and drains than the
# trials make (their stage inputs varied, finished layouts, the Kotlin tests' cases) and Pyanodon blocks factory runs
# saved in solves/*/resume, each with its arguments. After the trials: it reads them.
j tests/golden/src/RouteHelpersDump.java tests/golden/trials tests/golden/route_helpers.json.gz
# The verification kit, as data for the Rust version.
j tests/golden/src/VerifyKitDump.java crates/fo-core/resources/verify_kit.json
# Searches: whole box-size searches of small jobs, one thread, a budget no search reaches (the extra rounds end them),
# the endgame untimed: they repeat exactly. Job files in tests/golden/jobs_search (fork's port moved to row 2: with row
# 12 the Kotlin search died in PlaceModel.computeNet once the box was shorter).
S=tests/golden/jobs_search
java --enable-native-access=ALL-UNNAMED -cp "build/libs/factorio_optimizer_v2-2.0.jar:build/install/factorio_optimizer_v2/lib/*" \
    tests/golden/src/SearchDump.java tests/golden/searches.json.gz "t1|$S/t1.json" "t1_wide|$S/t1_wide.json" "t2|$S/t2.json" \
    "t2_stop|$S/t2_stop.json" "fork|$S/fork.json" "pair|$S/pair.json" "acid|$S/acid.json"
# Block pieces: turned layouts, compaction, global routing, floorplans (trial layouts run here, random inputs written out).
java --enable-native-access=ALL-UNNAMED -cp "build/libs/factorio_optimizer_v2-2.0.jar:build/install/factorio_optimizer_v2/lib/*" \
    tests/golden/src/BlocksDump.java tests/golden/blocks.json.gz
# Splits: the partition, links, whole machines, local sinks, bot links and block plans of 11 jobs, each function also
# on the Kotlin split as input. -XX:hashCode=2 makes every identity hash 1, so Kotlin's HashSet<Dir> (identity hashes)
# iterates in insertion order and the dump repeats. The solves/jobs files are local (untracked); the golden holds each
# job and plan it ran on.
java -XX:+UnlockExperimentalVMOptions -XX:hashCode=2 --enable-native-access=ALL-UNNAMED \
    -cp "build/libs/factorio_optimizer_v2-2.0.jar:build/install/factorio_optimizer_v2/lib/*" \
    tests/golden/src/SplitDump.java tests/golden/splits.json.gz \
    "blocks_ok|tests/golden/jobs_invalid/blocks_ok.json|-" \
    "rocket_silo|jobs/rocket_silo.json|tests/golden/plans/jobs__rocket_silo.json.gz" \
    "py_science_1|jobs/py_science_1.json|tests/golden/plans/jobs__py_science_1.json.gz" \
    "py1_m2|solves/jobs/py-science-pack-1_m2.json|tests/golden/plans/solves__jobs__py-science-pack-1_m2.json.gz" \
    "py_red_factory|jobs/py_red_factory.json|tests/golden/plans/jobs__py_red_factory.json.gz" \
    "krastorio_singularity|jobs/krastorio_singularity.json|tests/golden/plans/jobs__krastorio_singularity.json.gz" \
    "logistic_m2|solves/jobs/logistic-science-pack_m2.json|tests/golden/plans/solves__jobs__logistic-science-pack_m2.json.gz" \
    "py2_m2|solves/jobs/py-science-pack-2_m2.json|tests/golden/plans/solves__jobs__py-science-pack-2_m2.json.gz" \
    "chemical_m2|solves/jobs/chemical-science-pack_m2.json|tests/golden/plans/solves__jobs__chemical-science-pack_m2.json.gz" \
    "production_s3_c40|solves/jobs/production-science-pack_s3_c40.json|tests/golden/plans/solves__jobs__production-science-pack_s3_c40.json.gz" \
    "py4_s3|solves/jobs/py-science-pack-4_s3.json|tests/golden/plans/solves__jobs__py-science-pack-4_s3.json.gz"
# Stitching (blocks/Factory.kt): small factories of blocks, each block searched on one thread, then every floorplan
# try's stitches, squeeze and reshuffles, finished factories and (cases marked assemble) the whole assembleFactory.
# Needs the hook blocks/StitchTrace.kt. Args: name|job|layouts per block|assemble or -.
java --enable-native-access=ALL-UNNAMED -XX:+UnlockExperimentalVMOptions -XX:hashCode=2 \
    -cp "build/libs/factorio_optimizer_v2-2.0.jar:build/install/factorio_optimizer_v2/lib/*" \
    tests/golden/src/StitchDump.java tests/golden/stitch.json.gz \
    "t3|tests/golden/jobs_stitch/t3.json|2|assemble" \
    "t3_test|tests/golden/jobs_stitch/t3_test.json|1|-" \
    "t3_lanes|tests/golden/jobs_stitch/t3_lanes.json|1|-" \
    "t3_bots|tests/golden/jobs_stitch/t3_bots.json|1|-" \
    "t4_edges|tests/golden/jobs_stitch/t4_edges.json|1|-" \
    "acid_east|tests/golden/jobs_stitch/acid_east.json|1|assemble" \
    "plastic|tests/golden/jobs_stitch/plastic.json|2|-" \
    "plastic_global|tests/golden/jobs_stitch/plastic_global.json|1|-" \
    "shared_outputs|tests/golden/jobs_stitch/shared_outputs.json|1|-"
# Machine column templates (blocks/Templates.kt): the Kotlin tests' cases and variations that reach every style and
# refusal ("tests"), then factory jobs split as runFactory splits them with templates on (whatever the job says): each
# block of one recipe, and the first two mixed ones, at its box's aspect. Args: tests, or name|job|plan golden or -.
t=(tests)
for n in chem_margin chem_margin3 chem_margin5 krastorio_singularity py_red_factory py_science_1 py_stress rocket_silo; do
    t+=("$n|jobs/$n.json|tests/golden/plans/jobs__$n.json.gz")
done
for f in tests/golden/jobs_stitch/*.json; do t+=("stitch_$(basename "$f" .json)|$f|-"); done
# (solves/ is not in git: the golden holds each job's text. Space and utility science are left out: their splits
# take the Kotlin version over twenty minutes each.)
for f in solves/jobs/*.json; do
    [ -f "$f" ] || continue
    n=$(basename "$f" .json)
    case "$n" in space-science-pack_* | utility-science-pack_*) continue ;; esac
    t+=("$n|$f|tests/golden/plans/solves__jobs__$n.json.gz")
done
java --enable-native-access=ALL-UNNAMED -XX:+UnlockExperimentalVMOptions -XX:hashCode=2 \
    -cp "build/libs/factorio_optimizer_v2-2.0.jar:build/install/factorio_optimizer_v2/lib/*" \
    tests/golden/src/TemplateDump.java tests/golden/templates.json.gz "${t[@]}"
