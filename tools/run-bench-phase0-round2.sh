#!/usr/bin/env bash
# Phase 0, second tour : anomalie CPU au repos, grande fenêtre, répétabilité à 100k.
set -uo pipefail
cd "$(dirname "$0")/.."
B=target/spikes-bin
OUT=bench-results/phase0-round2.jsonl
mkdir -p bench-results
: > "$OUT"
run() { "$B/onde-bench.exe" --out "$OUT" "$@" || echo "ÉCHEC : $*"; }
echo "--- (a) CPU au repos Slint logiciel, 3 répétitions de 20 s"
for i in 1 2 3; do run --exe $B/spike-slint-sw.exe --label slint-software-idle$i --rows 10000 --runs 1 --idle-secs 20 --scroll-secs 3; done
echo "--- (b) fenêtre 1920x1040"
for rows in 10000 100000; do
  run --exe $B/spike-slint-sw.exe --label slint-software-1920 --rows $rows --runs 3 --env ONDE_SPIKE_SIZE=1920x1040
  run --exe $B/spike-slint-gl.exe --label slint-femtovg-1920  --rows $rows --runs 3 --env ONDE_SPIKE_SIZE=1920x1040
  run --exe $B/spike-egui.exe     --label egui-glow-1920      --rows $rows --runs 3 --env ONDE_SPIKE_SIZE=1920x1040
done
echo "--- (c) répétabilité Slint logiciel 100k, 1280x800"
for i in 1 2; do run --exe $B/spike-slint-sw.exe --label slint-software-rep$i --rows 100000 --runs 3; done
