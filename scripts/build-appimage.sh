#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n1)}"
BIN_PATH="${BIN_PATH:-$ROOT_DIR/target/release/tx-converter}"
DIST_DIR="${DIST_DIR:-$ROOT_DIR/dist}"
ARCH="${ARCH:-x86_64}"

if [[ ! -x "$BIN_PATH" ]]; then
    echo "Release binary not found at $BIN_PATH — building with cargo..."
    cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"
fi

APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [[ -z "$APPIMAGETOOL" ]]; then
    echo "error: appimagetool not found in PATH." >&2
    echo "Download it from https://github.com/AppImage/appimagetool/releases and set APPIMAGETOOL=/path/to/appimagetool" >&2
    exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

APPDIR="$TMP_DIR/TX_Converter.AppDir"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/share/tx-converter" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/512x512/apps"

install -m755 "$BIN_PATH" "$APPDIR/usr/bin/tx-converter"
install -m644 "$ROOT_DIR/txconverter_settings.json" "$APPDIR/usr/share/tx-converter/txconverter_settings.json"
install -m644 "$ROOT_DIR/assets/logo.png" "$APPDIR/tx-converter.png"
install -m644 "$ROOT_DIR/assets/logo.png" "$APPDIR/usr/share/icons/hicolor/512x512/apps/tx-converter.png"
ln -sf tx-converter.png "$APPDIR/.DirIcon"

sed 's|^Exec=.*|Exec=tx-converter|' "$ROOT_DIR/packaging/tx-converter.desktop" > "$APPDIR/tx-converter.desktop"
cp "$APPDIR/tx-converter.desktop" "$APPDIR/usr/share/applications/tx-converter.desktop"

cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/tx-converter" "$@"
EOF
chmod 755 "$APPDIR/AppRun"

mkdir -p "$DIST_DIR"
OUT_APPIMAGE="$DIST_DIR/TX_Converter-v${VERSION}-${ARCH}.AppImage"
ARCH="$ARCH" "$APPIMAGETOOL" --no-appstream "$APPDIR" "$OUT_APPIMAGE"
chmod 755 "$OUT_APPIMAGE"

echo "Built AppImage: $OUT_APPIMAGE"
