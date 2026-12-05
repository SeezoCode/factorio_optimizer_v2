#!/usr/bin/env bash
# Regenerates the golden files from the Kotlin version (build/install, ./gradlew installDist; JDK 25).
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
# The verification kit, as data for the Rust version.
j tests/golden/src/VerifyKitDump.java crates/fo-core/resources/verify_kit.json
