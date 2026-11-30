#!/bin/bash
# unpack.sh: the factory models in bench/models (gzipped exports) to solves/<run>/flow_sim_model.json at the repo root,
# where sweep.py looks for them (on a machine without the check's exports, such as a helper Mac).
cd "$(dirname "$0")/../../.."
for f in tools/flow-sim/bench/models/*.json.gz; do
  r=$(basename "$f" .json.gz); mkdir -p "solves/$r"
  [ -f "solves/$r/flow_sim_model.json" ] && [ "solves/$r/flow_sim_model.json" -nt "$f" ] || gunzip -c "$f" > "solves/$r/flow_sim_model.json"
  echo "solves/$r/flow_sim_model.json"
done
