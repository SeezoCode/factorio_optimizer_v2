#!/bin/bash
# bench.sh [hours] [parallel]: the model's speed on this machine. Builds flow-sim (release), unpacks the logistic
# model (logi_cx: logistic L1c with the catalyst-exit fix), then runs `parallel` copies of it for `hours` game hours
# (seeds 1..parallel, relief_keep on, with the flow-combinator mod's programs from mods/flow-combinator/programs) and
# prints each run's game-seconds per wall-second and the total throughput. Its files go to out/ here (not tracked).
# One seed gives one run on any machine of the same architecture (fixed hashes); across x86 and arm64 the floating
# point may differ.
set -e
cd "$(dirname "$0")"
ROOT=../../..
H=${1:-2}; P=${2:-1}
cargo build --release -q -p flow-sim -j 2
B=out; mkdir -p $B
[ -f $B/logi_cx.json ] || gunzip -c models/logi_cx.json.gz > $B/logi_cx.json
rm -rf $B/prog; cp -r $ROOT/mods/flow-combinator/programs $B/prog
sed -i.bak 's/p.relief_keep == true/p.relief_keep ~= false/' $B/prog/flow.lua
start=$(date +%s)
for s in $(seq 1 $P); do
  ( $ROOT/target/release/flow-sim $B/logi_cx.json --hours $H --quiet --seed $s --programs $B/prog > $B/run_$s.txt 2>&1 ) &
done
wait
end=$(date +%s)
for s in $(seq 1 $P); do grep -E "pack crafts|real time" $B/run_$s.txt | tr '\n' ' '; echo; done
speed=$(awk -v p="$P" -v h="$H" -v w=$((end - start)) 'BEGIN { if (w < 1) w = 1; printf "%.1f", p * h * 3600 / w }')
echo "total: $P runs x $H game h in $((end - start)) s wall: ${speed}x real time together"
