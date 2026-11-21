#!/usr/bin/env bash
# Campagne de mesure de la phase 0 : chaque spike x {10k, 100k} lignes.
set -uo pipefail
cd "$(dirname "$0")/.."
B=target/spikes-bin
OUT=bench-results/phase0.jsonl
mkdir -p bench-results
: > "$OUT"
run() { "$B/onde-bench.exe" --out "$OUT" --runs 5 --idle-secs 10 --scroll-secs 5 "$@" || echo "ÉCHEC : $*"; }
for rows in 10000 100000; do
  run --exe $B/spike-slint-sw.exe       --label slint-software       --rows $rows
  run --exe $B/spike-slint-sw-small.exe --label slint-software-small --rows $rows
  run --exe $B/spike-slint-gl.exe       --label slint-femtovg        --rows $rows
  run --exe $B/spike-egui.exe           --label egui-glow            --rows $rows
  run --exe $B/spike-egui-small.exe     --label egui-glow-small      --rows $rows
  run --exe $B/spike-iced.exe           --label iced-wgpu            --rows $rows --env ICED_BACKEND=wgpu
  run --exe $B/spike-iced.exe           --label iced-tiny-skia       --rows $rows --env ICED_BACKEND=tiny-skia
done
