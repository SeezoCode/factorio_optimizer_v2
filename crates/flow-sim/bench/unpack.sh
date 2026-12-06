#!/bin/bash
# unpack.sh: the factory models in models/ here (gzipped exports) to solves/<run>/flow_sim_model.json at the
# repository root, on a machine without the check's exports (such as a helper Mac). `flow-sim sweep` (and compare,
# series, ...) take a run by its name (solves/<run>) or by its folder, not a model file, so the models go into run
# folders first: then `flow-sim sweep --models logi_cx:12,chem_cx2:12 ...` runs them.
cd "$(dirname "$0")/../../.."
for f in crates/flow-sim/bench/models/*.json.gz; do
  r=$(basename "$f" .json.gz); mkdir -p "solves/$r"
  [ -f "solves/$r/flow_sim_model.json" ] && [ "solves/$r/flow_sim_model.json" -nt "$f" ] || gunzip -c "$f" > "solves/$r/flow_sim_model.json"
  echo "solves/$r/flow_sim_model.json"
done
