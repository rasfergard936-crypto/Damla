#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXT_DIR="$REPO_ROOT/extension"
OUT_PATH="${1:-$REPO_ROOT/dist/damla-extension.zip}"

if [[ ! -f "$EXT_DIR/manifest.json" ]]; then
  echo "Hata: $EXT_DIR/manifest.json bulunamadı." >&2
  exit 1
fi

mkdir -p "$(dirname "$OUT_PATH")"
OUT_ABS="$(cd "$(dirname "$OUT_PATH")" && pwd)/$(basename "$OUT_PATH")"
rm -f "$OUT_ABS"

(
  cd "$EXT_DIR"
  zip -r -X -q "$OUT_ABS" . \
    -x ".*" \
    -x "*/.*" \
    -x "*.DS_Store" \
    -x "*__MACOSX*" \
    -x "*.tmp" \
    -x "*.bak"
)

python3 - "$OUT_ABS" <<'PY'
import sys
import zipfile

zip_path = sys.argv[1]
required = {
    "manifest.json",
    "background.js",
    "page-hook.js",
    "content-bridge.js",
    "popup.html",
    "popup.css",
    "popup.js",
    "lib/media-filter.js",
    "icons/icon-16.png",
    "icons/icon-32.png",
    "icons/icon-48.png",
    "icons/icon-128.png",
}

with zipfile.ZipFile(zip_path, "r") as zf:
    names = set(zf.namelist())

missing = sorted(required - names)
if missing:
    print(f"Hata: zip kökünde eksik dosyalar: {missing}", file=sys.stderr)
    sys.exit(1)

bad_root = [n for n in names if n.startswith("extension/")]
if bad_root:
    print(f"Hata: dosyalar extension/ alt klasöründe olmamalı: {bad_root[:3]}", file=sys.stderr)
    sys.exit(1)

print(f"OK: {zip_path} ({len(names)} dosya, manifest.json doğrudan kökte)")
PY
