#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n1)}"
BIN_PATH="${BIN_PATH:-$ROOT_DIR/target/release/tx-converter}"
DIST_DIR="${DIST_DIR:-$ROOT_DIR/dist}"
ARCH="${ARCH:-x86_64}"
DISTRO_TAG="${DISTRO_TAG:-linux}"

if [[ ! -x "$BIN_PATH" ]]; then
    echo "Release binary not found at $BIN_PATH — building with cargo..."
    cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"
fi

STAGE_NAME="tx-converter-v${VERSION}-${DISTRO_TAG}-${ARCH}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

STAGE_DIR="$TMP_DIR/$STAGE_NAME"
mkdir -p "$STAGE_DIR"

install -m755 "$BIN_PATH" "$STAGE_DIR/tx-converter"
install -m644 "$ROOT_DIR/txconverter_settings.json" "$STAGE_DIR/txconverter_settings.json"
install -m644 "$ROOT_DIR/assets/logo.png" "$STAGE_DIR/tx-converter.png"
install -m644 "$ROOT_DIR/packaging/tx-converter.desktop" "$STAGE_DIR/tx-converter.desktop"
install -m644 "$ROOT_DIR/README.md" "$STAGE_DIR/README.md"

cat > "$STAGE_DIR/install.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [[ "${1:-}" == "--system" ]]; then
    PREFIX="/usr/local"
    DESKTOP_DIR="/usr/local/share/applications"
    ICON_DIR="/usr/local/share/icons/hicolor/512x512/apps"
else
    PREFIX="${HOME}/.local"
    DESKTOP_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"
    ICON_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/icons/hicolor/512x512/apps"
fi

mkdir -p "$PREFIX/bin" "$DESKTOP_DIR" "$ICON_DIR"
install -m755 "$HERE/tx-converter" "$PREFIX/bin/tx-converter"
install -m644 "$HERE/tx-converter.png" "$ICON_DIR/tx-converter.png"
sed "s|^Exec=.*|Exec=${PREFIX}/bin/tx-converter|" "$HERE/tx-converter.desktop" > "$DESKTOP_DIR/tx-converter.desktop"
chmod 644 "$DESKTOP_DIR/tx-converter.desktop"

echo "Installed TX Converter to ${PREFIX}/bin/tx-converter"
echo "Desktop launcher written to ${DESKTOP_DIR}/tx-converter.desktop"
EOF
chmod 755 "$STAGE_DIR/install.sh"

mkdir -p "$DIST_DIR"
OUT_FILE="$DIST_DIR/${STAGE_NAME}.tar.gz"
tar -C "$TMP_DIR" -czf "$OUT_FILE" "$STAGE_NAME"

echo "Built portable tarball: $OUT_FILE"
