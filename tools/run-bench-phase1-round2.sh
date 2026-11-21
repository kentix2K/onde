#!/usr/bin/env bash
# Phase 1, second tour : FLAC (corrigé), MP3 long vs album court, seek FLAC/MP3, charge.
set -uo pipefail
cd "$(dirname "$0")/.."
CLI=target/release/onde-cli.exe
L=test-library
FLAC="$L/Echo/1986 - Mirror Océan Mélodie"
MP3="$L/Ruisseau/1964 - Orbit Pulse"
V="--volume 5"
f() { grep -E "CPU|RAM|coupures|seek|état"; }
echo "--- MP3 long (1 fichier de 2 min)";        $CLI bench --secs 60 $V test-sources/long.mp3 | f
echo "--- MP3 album (28 pistes de 4 s)";         $CLI bench --secs 60 $V "$MP3" | f
echo "--- FLAC long (1 fichier de 2 min)";       $CLI bench --secs 60 $V test-sources/long.flac | f
echo "--- FLAC album (28 pistes de 4 s)";        $CLI bench --secs 60 $V "$FLAC" | f
echo "--- seek FLAC long (50 seeks)";            $CLI bench --secs 25 --seeks 50 $V test-sources/long.flac | f
echo "--- seek MP3 long (50 seeks)";             $CLI bench --secs 25 --seeks 50 $V test-sources/long.mp3 | f
echo "--- seek Opus long (50 seeks)";            $CLI bench --secs 25 --seeks 50 $V test-sources/long.opus | f
echo "--- charge 16 threads, FLAC album";        $CLI bench --secs 60 --stress 16 $V "$FLAC" | f
