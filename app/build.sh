#!/usr/bin/env bash
# Build lainboot.efi and refresh the installable layout in ../dist/EFI/lain/.
# Assets: the real ../assets/* if present (intro.bin or bg.qoi exists),
# otherwise the generated placeholders (app/placeholder-assets/).
set -euo pipefail

APP="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$APP/.." && pwd)"
DIST="$ROOT/dist/EFI/lain"

cd "$APP"
cargo build --release --target x86_64-unknown-uefi
EFI="$APP/target/x86_64-unknown-uefi/release/lainboot.efi"

if [ -f "$ROOT/assets/intro.bin" ] || [ -f "$ROOT/assets/bg.qoi" ]; then
    SRC="$ROOT/assets"
else
    if [ ! -f "$APP/placeholder-assets/bg.qoi" ]; then
        "$ROOT/.venv/Scripts/python" -I "$APP/tools/placeholder_assets.py"
    fi
    SRC="$APP/placeholder-assets"
fi

rm -rf "$DIST"
mkdir -p "$DIST/assets"
cp "$EFI" "$DIST/lainboot.efi"
# Only the files the app reads (skip anything else that may live in assets/).
for f in "$SRC"/intro.bin "$SRC"/*.qoi "$SRC"/layout.txt; do
    [ -f "$f" ] && cp "$f" "$DIST/assets/"
done

echo "lainboot.efi: $(stat -c %s "$DIST/lainboot.efi") bytes"
echo "assets from:  $SRC"
ls -la "$DIST" "$DIST/assets"
