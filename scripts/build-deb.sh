#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n1)}"
BIN_PATH="${BIN_PATH:-$ROOT_DIR/target/release/tx-converter}"
DIST_DIR="${DIST_DIR:-$ROOT_DIR/dist}"
DEB_ARCH="${DEB_ARCH:-amd64}"

if [[ ! -x "$BIN_PATH" ]]; then
    echo "Release binary not found at $BIN_PATH — building with cargo..."
    cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

PKG_ROOT="$TMP_DIR/pkg"
mkdir -p \
    "$PKG_ROOT/DEBIAN" \
    "$PKG_ROOT/usr/bin" \
    "$PKG_ROOT/usr/share/tx-converter" \
    "$PKG_ROOT/usr/share/applications" \
    "$PKG_ROOT/usr/share/icons/hicolor/512x512/apps" \
    "$PKG_ROOT/usr/share/doc/tx-converter"

install -m755 "$BIN_PATH" "$PKG_ROOT/usr/bin/tx-converter"
install -m644 "$ROOT_DIR/txconverter_settings.json" "$PKG_ROOT/usr/share/tx-converter/txconverter_settings.json"
install -m644 "$ROOT_DIR/packaging/tx-converter.desktop" "$PKG_ROOT/usr/share/applications/tx-converter.desktop"
install -m644 "$ROOT_DIR/assets/logo.png" "$PKG_ROOT/usr/share/icons/hicolor/512x512/apps/tx-converter.png"
install -m644 "$ROOT_DIR/README.md" "$PKG_ROOT/usr/share/doc/tx-converter/README.md"

INSTALLED_KB="$(du -sk "$PKG_ROOT/usr" | awk '{print $1}')"

cat > "$PKG_ROOT/DEBIAN/control" <<EOF
Package: tx-converter
Version: ${VERSION}
Section: graphics
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libc6 (>= 2.34), libgcc-s1
Recommends: openimageio-tools, xdg-desktop-portal
Maintainer: Xaia <xaia@users.noreply.github.com>
Homepage: https://github.com/Xaia/TX-Converter
Description: Multi-threaded VFX texture converter for Arnold, RenderMan (OIIO), and Karma
 Fast Rust desktop and CLI converter for VFX textures supporting Arnold (.tx),
 RenderMan 27/28 OpenImageIO (.tex/.b2r with legacy txmake fallback), and
 Houdini Karma (.rat), with ACEScg/OCIO auto-detection and UDIM support.
EOF
chmod 644 "$PKG_ROOT/DEBIAN/control"

mkdir -p "$DIST_DIR"
OUT_DEB="$DIST_DIR/tx-converter_${VERSION}_${DEB_ARCH}.deb"

if command -v dpkg-deb >/dev/null 2>&1; then
    dpkg-deb --build --root-owner-group "$PKG_ROOT" "$OUT_DEB"
elif command -v ar >/dev/null 2>&1; then
    # Portable .deb assembly for non-Debian hosts (e.g. Rocky Linux / Fedora / Arch)
    echo "2.0" > "$TMP_DIR/debian-binary"
    tar --owner=0 --group=0 -C "$PKG_ROOT/DEBIAN" -czf "$TMP_DIR/control.tar.gz" .
    tar --owner=0 --group=0 -C "$PKG_ROOT" --exclude=./DEBIAN -czf "$TMP_DIR/data.tar.gz" ./usr
    rm -f "$OUT_DEB"
    (
        cd "$TMP_DIR"
        ar rcs "$OUT_DEB" debian-binary control.tar.gz data.tar.gz
    )
else
    echo "error: neither dpkg-deb nor ar is available to build .deb package." >&2
    exit 1
fi

echo "Built Debian/Ubuntu package: $OUT_DEB"
