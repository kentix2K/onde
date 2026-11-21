#!/usr/bin/env bash
# Phase 1, troisième tour (fuite mémoire corrigée) : répétabilité CPU/RAM + pause.
set -uo pipefail
cd "$(dirname "$0")/.."
CLI=target/release/onde-cli.exe
FLAC="test-library/Echo/1986 - Mirror Océan Mélodie"
REAL="test-sources/real000.m4a test-sources/real001.m4a test-sources/real002.m4a"
V="--volume 5"
f() { grep -E "CPU|RAM|coupures|état|périph" | grep -v "^♪"; }
for i in 1 2 3; do echo "--- AAC réel, essai $i"; $CLI bench --secs 60 $V $REAL | f; done
for i in 1 2; do echo "--- FLAC long, essai $i"; $CLI bench --secs 60 $V test-sources/long.flac | f; done
echo "--- FLAC album (28 pistes)"; $CLI bench --secs 60 $V "$FLAC" | f
echo "--- Opus long";              $CLI bench --secs 60 $V test-sources/long.opus | f
echo "--- MP3 long";               $CLI bench --secs 60 $V test-sources/long.mp3 | f
echo "--- EN PAUSE (30 s)";        $CLI bench --secs 30 --paused 1 $V test-sources/long.flac | f
