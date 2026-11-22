#!/usr/bin/env bash
# Mesures de l'appli de bureau (onde-bench) : démarrage, RAM et CPU au repos, défilement.
# Utilise les données isolées `target/bench-data` (index de la bibliothèque de test + roots.txt
# vers `test-library`) : les vraies données de l'utilisateur ne sont pas touchées.
# Prérequis : `cargo build --release -p onde -p onde-bench`.
set -uo pipefail
cd "$(dirname "$0")/.."
B=target/release/onde-bench.exe
for size in 1280x800 1920x1040; do
  "$B" --exe target/release/onde.exe --label "app-$size" --runs 8 --idle-secs 10 --scroll-secs 5 \
    --env 'ONDE_DATA_DIR=target\bench-data' --env ONDE_BENCH=1 --env "ONDE_WINDOW_SIZE=$size" \
    --out bench-results/results.jsonl
done
