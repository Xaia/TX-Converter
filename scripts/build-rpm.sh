#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n1)}"
BIN_PATH="${BIN_PATH:-$ROOT_DIR/target/release/tx-converter}"
DIST_DIR="${DIST_DIR:-$ROOT_DIR/dist}"

if ! command -v rpmbuild >/dev/null 2>&1; then
    echo "error: rpmbuild not found (install rpm-build package)." >&2
    exit 1
fi

if [[ ! -x "$BIN_PATH" ]]; then
    echo "Release binary not found at $BIN_PATH — building with cargo..."
    cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"
fi

RPM_TOPDIR="$(mktemp -d)"
trap 'rm -rf "$RPM_TOPDIR"' EXIT
mkdir -p "$RPM_TOPDIR"/{BUILD,RPMS,SOURCES,SPECS,SRPMS,tmp}

# Rocky/RHEL shells may export a broken BASH_FUNC_which%% that breaks /bin/sh -e inside rpmbuild
env -u 'BASH_FUNC_which%%' rpmbuild -bb "$ROOT_DIR/packaging/tx-converter.spec" \
    --define "_topdir $RPM_TOPDIR" \
    --define "_tmppath $RPM_TOPDIR/tmp" \
    --define "_pkg_version $VERSION" \
    --define "_bin_path $BIN_PATH" \
    --define "_src_dir $ROOT_DIR"

mkdir -p "$DIST_DIR"
FOUND=0
while IFS= read -r -d '' rpm; do
    cp -f "$rpm" "$DIST_DIR/"
    echo "Built RPM: $DIST_DIR/$(basename "$rpm")"
    FOUND=1
done < <(find "$RPM_TOPDIR/RPMS" -type f -name '*.rpm' -print0)

if [[ "$FOUND" -eq 0 ]]; then
    echo "error: rpmbuild produced no .rpm files." >&2
    exit 1
fi
