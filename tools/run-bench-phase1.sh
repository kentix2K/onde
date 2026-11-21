#!/usr/bin/env bash
# Campagne de mesure de la phase 1 : moteur audio en CLI (CPU, RAM, seek, coupures sous charge).
set -uo pipefail
cd "$(dirname "$0")/.."
CLI=target/release/onde-cli.exe
L=test-library
FLAC="$L/Echo/1986 - Mirror Océan Mélodie"
MP3="$L/Ruisseau/1964 - Orbit Pulse"
OPUS="$L/Wild Horizon Ocean/2002 - Été"
REAL="test-sources/real000.m4a test-sources/real001.m4a test-sources/real002.m4a"
V="--volume 5"
echo "=== CPU / RAM en lecture (60 s, fenêtre de mesure : résolution 0,026 %)"
echo "--- AAC réel (eSound), 44,1 kHz -> rééchantillonné"; $CLI bench --secs 60 $V $REAL | grep -vE "^[▶♪]"
echo "--- FLAC (album 28 pistes, enchaînements gapless)";    $CLI bench --secs 60 $V "$FLAC" | grep -vE "^[▶♪]"
echo "--- MP3 (album 28 pistes)";                            $CLI bench --secs 60 $V "$MP3" | grep -vE "^[▶♪]"
echo "--- Opus 48 kHz (pas de rééchantillonnage)";           $CLI bench --secs 60 $V "$OPUS" | grep -vE "^[▶♪]"
echo "=== Latence de seek (50 seeks en 25 s)"
echo "--- AAC réel";  $CLI bench --secs 25 --seeks 50 $V $REAL | grep -E "seek|coupures"
echo "--- FLAC";      $CLI bench --secs 25 --seeks 50 $V test-sources/real003.m4a | grep -E "seek|coupures"
echo "=== Coupures sous charge CPU artificielle (16 threads = tous les cœurs logiques, 60 s)"
echo "--- AAC réel";  $CLI bench --secs 60 --stress 16 $V $REAL | grep -E "coupures|CPU"
echo "--- FLAC album"; $CLI bench --secs 60 --stress 16 $V "$FLAC" | grep -E "coupures|CPU"
