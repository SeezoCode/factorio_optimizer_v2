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
# The verification kit, as data for the Rust version.
j tests/golden/src/VerifyKitDump.java crates/fo-core/resources/verify_kit.json
