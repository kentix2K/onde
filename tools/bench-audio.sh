#!/usr/bin/env bash
# Mesures du moteur audio en ligne de commande (onde-cli bench) : CPU / RAM en lecture,
# latence de seek, coupures sous charge, pause. Volume à 5 % pour ne pas déranger.
# Prérequis : `cargo build --release -p onde-cli`, `test-library/` et `test-sources/`
# (générés par `gen-test-library sources|build`, voir RESUME.md).
set -uo pipefail
cd "$(dirname "$0")/.."
CLI=target/release/onde-cli.exe
FLAC="test-library/Echo/1986 - Mirror Océan Mélodie"
REAL="test-sources/real000.m4a test-sources/real001.m4a test-sources/real002.m4a"
V="--volume 5"
f() { grep -E "CPU|RAM|coupures|seek|état" | grep -v "^♪"; }
echo "=== CPU / RAM en lecture (60 s : résolution de mesure 0,026 %)"
echo "--- AAC réel (eSound) 44,1 kHz";  $CLI bench --secs 60 $V $REAL | f
echo "--- FLAC long";                   $CLI bench --secs 60 $V test-sources/long.flac | f
echo "--- FLAC album (enchaînements gapless)"; $CLI bench --secs 60 $V "$FLAC" | f
echo "--- MP3 long";                    $CLI bench --secs 60 $V test-sources/long.mp3 | f
echo "--- Opus long";                   $CLI bench --secs 60 $V test-sources/long.opus | f
echo "--- Égaliseur « Rock » (AAC réel)"; $CLI bench --secs 60 $V --eq Rock $REAL | f
echo "--- En pause (doit être 0 %)";    $CLI bench --secs 30 --paused 1 $V test-sources/long.flac | f
echo "=== Seek (50 seeks)"
for x in long.flac long.mp3 long.opus; do echo "--- $x"; $CLI bench --secs 25 --seeks 50 $V "test-sources/$x" | f; done
echo "=== Coupures sous charge (16 threads, 60 s)"
$CLI bench --secs 60 --stress 16 $V "$FLAC" | f
