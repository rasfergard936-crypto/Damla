#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$REPO_ROOT/crates/damla-app"
STAGED_BIN_DIR="$APP_DIR/bin"
TARGET_TRIPLE="${TARGET_TRIPLE:-x86_64-unknown-linux-gnu}"
STAGED_BRIDGE="$STAGED_BIN_DIR/damla-bridge-$TARGET_TRIPLE"

cleanup() {
  rm -rf "$STAGED_BIN_DIR"
}
trap cleanup EXIT

echo "[1/4] Frontend derleniyor..."
(
  cd "$REPO_ROOT/ui"
  npx tsc --noEmit
  npm run build
)

echo "[2/4] damla-bridge (release) derleniyor..."
cargo build --manifest-path "$REPO_ROOT/Cargo.toml" --release -p damla-bridge

mkdir -p "$STAGED_BIN_DIR"
cp "$REPO_ROOT/target/release/damla-bridge" "$STAGED_BRIDGE"
chmod 0755 "$STAGED_BRIDGE"

echo "[3/4] Linux .AppImage ve .deb paketleri üretiliyor (NO_STRIP=true)..."
TAURI_CONFIG_ARGS=(--config tauri.release.conf.json)
RAW_VERSION="${APP_VERSION:-}"
RAW_VERSION="${RAW_VERSION#v}"
if [[ "$RAW_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$ ]]; then
  echo "  Sürüm etiketi uygulanıyor: $RAW_VERSION"
  TAURI_CONFIG_ARGS+=(--config "{\"version\":\"$RAW_VERSION\"}")
fi
(
  cd "$APP_DIR"
  NO_STRIP=true APPIMAGE_EXTRACT_AND_RUN=1 "$REPO_ROOT/ui/node_modules/.bin/tauri" build \
    "${TAURI_CONFIG_ARGS[@]}" \
    --bundles appimage,deb
)

echo "[4/4] Paket içeriği ve 4 harici araç yasağı doğrulanıyor..."
BUNDLE_DIR="$REPO_ROOT/target/release/bundle"
DEB_FILE="$(find "$BUNDLE_DIR/deb" -maxdepth 1 -name '*.deb' | head -n 1 || true)"
APPIMAGE_FILE="$(find "$BUNDLE_DIR/appimage" -maxdepth 1 -name '*.AppImage' | head -n 1 || true)"

if [[ -z "$DEB_FILE" || ! -f "$DEB_FILE" ]]; then
  echo "Hata: .deb paketi üretilemedi ($BUNDLE_DIR/deb)" >&2
  exit 1
fi
if [[ -z "$APPIMAGE_FILE" || ! -f "$APPIMAGE_FILE" ]]; then
  echo "Hata: .AppImage paketi üretilemedi ($BUNDLE_DIR/appimage)" >&2
  exit 1
fi

DEB_CONTENTS="$(dpkg-deb -c "$DEB_FILE")"
if ! grep -q '/damla-bridge$' <<<"$DEB_CONTENTS"; then
  echo "Hata: .deb paketi içinde damla-bridge bulunamadı." >&2
  exit 1
fi

FORBIDDEN_REGEX='/(yt-dlp|yt-dlp_linux|deno|N_m3u8DL-RE|ffmpeg|ffprobe)$'
if grep -E "$FORBIDDEN_REGEX" <<<"$DEB_CONTENTS"; then
  echo "Hata: .deb paketine yasaklı harici araç gömülmüş!" >&2
  exit 1
fi

TMP_EXTRACT="$(mktemp -d)"
trap 'rm -rf "$STAGED_BIN_DIR" "$TMP_EXTRACT"' EXIT
(
  cd "$TMP_EXTRACT"
  chmod +x "$APPIMAGE_FILE"
  APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGE_FILE" --appimage-extract >/dev/null
)

APPIMAGE_FILES="$(find "$TMP_EXTRACT/squashfs-root" -type f)"
if ! grep -q '/usr/bin/damla-bridge$' <<<"$APPIMAGE_FILES"; then
  echo "Hata: .AppImage içinde usr/bin/damla-bridge bulunamadı." >&2
  exit 1
fi
if grep -E "$FORBIDDEN_REGEX" <<<"$APPIMAGE_FILES"; then
  echo "Hata: .AppImage içine yasaklı harici araç gömülmüş!" >&2
  exit 1
fi

echo "OK: Linux paketleme doğrulandı:"
echo "  DEB:      $DEB_FILE"
echo "  AppImage: $APPIMAGE_FILE"
