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
