#!/usr/bin/env bash
# Construit onde.ipa (NON signé) pour iPhone. À lancer sur macOS (GitHub Actions ou un Mac) :
#   crates/app-mobile/ios/build-ipa.sh
# Sideloadly (sur le PC Windows) signe ensuite l'IPA avec l'Apple ID de l'utilisateur et
# l'installe sur l'iPhone.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
IOS="$ROOT/crates/app-mobile/ios"
OUT="$ROOT/target/ios"
APP="$OUT/Payload/onde.app"

# Version minimale d'iOS (doit correspondre à MinimumOSVersion dans Info.plist).
export IPHONEOS_DEPLOYMENT_TARGET=17.0

cd "$ROOT"
# Version affichée dans l'onglet Synchro : date + révision git.
export ONDE_BUILD="$(date -u +%Y-%m-%d\ %H:%M) $(git rev-parse --short HEAD)"
cargo build --release --locked --target aarch64-apple-ios -p onde-mobile

rm -rf "$OUT"
mkdir -p "$APP"
cp "target/aarch64-apple-ios/release/onde-mobile" "$APP/onde"
cp "$IOS/Info.plist" "$APP/Info.plist"
cp "$IOS/AppIcon60x60@2x.png" "$IOS/AppIcon60x60@3x.png" "$APP/"
printf 'APPL????' > "$APP/PkgInfo"
# Vérifie que le plist est valide (plutil est fourni par macOS).
plutil -lint "$APP/Info.plist"

(cd "$OUT" && zip -qry onde.ipa Payload)
ls -l "$OUT/onde.ipa"
du -sh "$APP/onde"
