#!/usr/bin/env bash
# Génère les petits fichiers de test audio (commités) de crates/audio/tests/fixtures.
# ffmpeg sert uniquement d'outil de dev ; les tests eux-mêmes n'en ont pas besoin.
set -euo pipefail
cd "$(dirname "$0")/../crates/audio/tests/fixtures"
FF=${FFMPEG:-$(ls -d "$LOCALAPPDATA"/Microsoft/WinGet/Packages/Gyan.FFmpeg*/*/bin/ffmpeg.exe | head -1)}
q() { "$FF" -y -hide_banner -loglevel error "$@"; }
# Ton stéréo de 1 s : 440 Hz à gauche, 660 Hz à droite, 44,1 kHz.
SRC="aevalsrc=0.5*sin(440*2*PI*t)|0.5*sin(660*2*PI*t):s=44100:d=1"
q -f lavfi -i "$SRC" -c:a pcm_s16le tone.wav
q -i tone.wav -c:a flac tone.flac
q -i tone.wav -c:a libmp3lame -b:a 192k tone.mp3
q -i tone.wav -c:a libvorbis -q:a 5 tone.ogg
q -i tone.wav -c:a aac -b:a 192k tone.m4a
q -i tone.wav -c:a alac tone.alac.m4a
q -i tone.wav -c:a pcm_s16be tone.aiff
q -i tone.wav -ar 48000 -c:a libopus -b:a 128k tone.opus
# Référence : décodage de tone.opus par ffmpeg (libopus), en float 32 bits 48 kHz.
q -c:a libopus -i tone.opus -c:a pcm_f32le tone_opus_ref.wav
# Gapless : un signal continu de 2 s coupé à 0,7371 s (point non aligné sur une trame).
GSRC="aevalsrc=0.4*sin(2*PI*(220+110*t)*t)|0.4*sin(2*PI*(330+90*t)*t):s=44100:d=2"
q -f lavfi -i "$GSRC" -c:a pcm_s16le gapless_full.wav
q -i gapless_full.wav -t 0.7371 -c:a flac gapless_a.flac
q -ss 0.7371 -i gapless_full.wav -c:a flac gapless_b.flac
q -i gapless_full.wav -t 0.7371 -c:a libmp3lame -b:a 256k gapless_a.mp3
q -ss 0.7371 -i gapless_full.wav -c:a libmp3lame -b:a 256k gapless_b.mp3
ls -la
