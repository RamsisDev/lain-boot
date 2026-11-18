#!/usr/bin/env bash
# Download the (untrusted) inputs for make_assets.py into raw/. Run from anywhere:
#   bash tools/fetch_raw.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PY="$ROOT/.venv/Scripts/python"
[ -x "$PY" ] || PY="$ROOT/.venv/bin/python"
mkdir -p "$ROOT/raw/clip" "$ROOT/raw/img"
FF="$("$PY" -I -c 'import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())')"

"$PY" -I -m yt_dlp --no-playlist --download-sections "*0-3" --ffmpeg-location "$FF" \
  -f "bv*[height<=1080]/b" --force-overwrites -o "$ROOT/raw/clip/intro.%(ext)s" \
  "https://www.youtube.com/watch?v=X1TSOvYHMrU"

curl -fsSL -A "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36" \
  -o "$ROOT/raw/img/bg.jpg" "https://i.pinimg.com/736x/a3/b0/3f/a3b03fdb57d5138c146d38190d8a7e54.jpg"

[ -d "$ROOT/raw/LainGrubTheme" ] || git clone --depth 1 https://github.com/uiriansan/LainGrubTheme "$ROOT/raw/LainGrubTheme"
