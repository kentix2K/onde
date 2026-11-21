#!/usr/bin/env bash
# Compile chaque spike en release (un renderer par binaire) et copie les .exe dans target/spikes-bin/.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$USERPROFILE/.cargo/bin:$PATH"
OUT=target/spikes-bin
mkdir -p "$OUT"
build() { # profil, paquet, features, nom final, [options cargo]
  local profile=$1 pkg=$2 feat=$3 name=$4 extra=${5:-} dir
  echo "== $name ($profile)"
  if [ -n "$feat" ]; then cargo build --profile "$profile" -p "$pkg" $extra --features "$feat"; else cargo build --profile "$profile" -p "$pkg" $extra; fi
  dir=target/$profile; [ "$profile" = dev ] && dir=target/debug
  cp "$dir/$pkg.exe" "$OUT/$name.exe"
}
build release spike-slint sw spike-slint-sw
build release-small spike-slint sw spike-slint-sw-small
build release spike-slint gl spike-slint-gl --no-default-features
build release spike-egui "" spike-egui
build release-small spike-egui "" spike-egui-small
build release spike-iced "" spike-iced
build release onde-bench "" onde-bench
ls -la "$OUT"
