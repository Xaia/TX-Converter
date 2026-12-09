#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${DIST_DIR:-$ROOT_DIR/dist}"
CARGO_BIN="${CARGO_BIN:-$(command -v cargo || echo "${HOME}/.cargo/bin/cargo")}"
OFFLINE_FLAG="${OFFLINE_FLAG:-}"

mkdir -p "$DIST_DIR"

echo "==> Building release binary..."
if [[ -n "$OFFLINE_FLAG" ]]; then
    "$CARGO_BIN" build --release --offline --manifest-path "$ROOT_DIR/Cargo.toml"
else
    "$CARGO_BIN" build --release --manifest-path "$ROOT_DIR/Cargo.toml"
fi

echo "==> Packaging portable Linux tarball (.tar.gz)..."
DIST_DIR="$DIST_DIR" bash "$ROOT_DIR/scripts/build-tarball.sh"

if command -v rpmbuild >/dev/null 2>&1; then
    echo "==> Packaging RPM (.rpm)..."
    DIST_DIR="$DIST_DIR" bash "$ROOT_DIR/scripts/build-rpm.sh"
else
    echo "--> Skipping RPM (rpmbuild not installed)"
fi

if command -v dpkg-deb >/dev/null 2>&1 || command -v ar >/dev/null 2>&1; then
    echo "==> Packaging Debian/Ubuntu package (.deb)..."
    DIST_DIR="$DIST_DIR" bash "$ROOT_DIR/scripts/build-deb.sh"
else
    echo "--> Skipping DEB (neither dpkg-deb nor ar installed)"
fi

if command -v appimagetool >/dev/null 2>&1 || [[ -n "${APPIMAGETOOL:-}" ]]; then
    echo "==> Packaging AppImage (.AppImage)..."
    DIST_DIR="$DIST_DIR" bash "$ROOT_DIR/scripts/build-appimage.sh"
else
    echo "--> Skipping AppImage (appimagetool not found; set APPIMAGETOOL=/path/to/appimagetool to enable)"
fi

echo "==> Writing SHA256SUMS.txt..."
(
    cd "$DIST_DIR"
    rm -f SHA256SUMS.txt
    sha256sum ./* > SHA256SUMS.txt
)

echo ""
echo "Build artifacts in $DIST_DIR:"
ls -lh "$DIST_DIR"
