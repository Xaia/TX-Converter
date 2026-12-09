<p align="center">
  <img src="assets/logo.png" width="128" height="128" alt="TX Converter Logo" />
</p>

# TX Converter (v2.0.0 — Rust + OpenImageIO)

Fast, multi-threaded VFX texture converter written in Rust (`egui`/`eframe` desktop GUI + headless CLI) for **Arnold (`.tx`)**, **RenderMan (`.tex` / `.b2r` via OpenImageIO with legacy `txmake` fallback)**, and **Houdini Karma (`.rat`)**.

## Features

- **Clean Desktop UI + Headless CLI**: Minimal single-window queue UI with drag-and-drop (images, folders, or scene files), per-row color space overrides, incremental **Convert Updated** vs **Convert All**, real-time progress with immediate **Cancel** (kills active worker processes), and a collapsible Log drawer. All advanced options live cleanly inside **Settings** (`txconverter_settings.json`).
- **RenderMan 27/28 OpenImageIO Parity (+ `txmake` Fallback)**:
  - **Zero-config RenderMan discovery**: Automatically scans `/opt/pixar/RenderManProServer-*` (Linux), `C:\Program Files\Pixar\...` (Windows), and `/Applications/Pixar/...` (macOS) when `$RMANTREE` is unset, preferring newest 27+/28+ installs and bundled ACES OCIO configs.
  - **Latest OIIO flags**: `--planarconfig separate`, `:prman_options=1`, `:opaque_detect=1:constant_color_detect=1:monochrome_detect=1`, independent `swrap`/`twrap`, RenderMan per-type mip filters (`catmull-rom` / `gaussian` / `box`), DWA compression level, and lossless `zip` protection for displacement maps.
  - **Accurate OIIO Bump Roughness (`.b2r`)**: Uses `-obump` with `:slopefilter=centraldiff`, 2× height slope scaling, and RenderMan-matched polarity (`bumpinverts`/`bumpinvertt`) — plus `--bumpslopes` for `maketx` and `-bumprough` for legacy `txmake`.
  - **Battle-tested workarounds**: `-i:now=1` when skipping `--colorconvert` (prevents OIIO 2.4.12 / R27.3 divide-by-zero crash on large HDR env maps) and automatic retry with absolute OCIO `search_path` for RenderMan 28 beta Linux LUT resolution.
  - **Atomic scratch-dir writes & verification**: Converts into a short per-user scratch folder (avoiding partial/corrupt textures and Windows 260-char path limits), verifies output readability/mipmaps via `oiiotool --info -v`, and atomically moves into place.
- **Real `config.ocio` Parser**: Reads `roles:`, `ColorSpace` names, `aliases`, `isdata: true`, and optional `rman_color_config_<NAME>.json` files — works across ACES 1.2, 1.3, 2.0, and custom studio OCIO configs.
- **Smart Classification & UDIM-Aware Naming**: Splits `camelCase`, ignores 4-digit UDIM tiles during classification, classifies by the final map-type token (`MetalDoor_BaseColor.1001.png` -> sRGB color), supports `.exr`, `.hdr`, `.png`, `.tif`, `.tga`, `.psd`, `.webp`, `.dpx`, etc., and inserts suffixes before UDIM tiles (`skin_acescg.1001.tex`).
- **Parse Scene (No DCC Needed)**: Scans `.ma`, `.usda`/text `.usd`, `.rib`, `.mtlx`, `.hip`/`.hipnc`/`.hiplc`, and `.katana` for texture paths, resolving `$HIP`/`$JOB`/`sourceimages` and expanding `<UDIM>` / `_MAPID_` / `<UVTILE>` tiles.
- **Built-in Self-Test (`--selftest`)**: End-to-end verification against your installed OIIO / RenderMan / Arnold tools.

<img width="1311" height="1481" alt="image" src="https://github.com/user-attachments/assets/e0c229c2-2b73-4da6-b0e9-84695d43526d" />

## Building

Requires the [Rust toolchain](https://rustup.rs/).

```bash
cargo build --release
```

Run tests:

```bash
cargo test
```

### Packaging for Linux & Windows

Build all available Linux packages into `dist/` (portable `.tar.gz`, `.rpm` for Rocky/RHEL/Fedora, `.deb` for Ubuntu/Debian, and `.AppImage` when `appimagetool` is present):

```bash
./scripts/build-linux-packages.sh
```

Or build individual formats:

```bash
./scripts/build-tarball.sh    # Universal glibc >= 2.34 tarball + install.sh
./scripts/build-rpm.sh        # Rocky Linux / RHEL / AlmaLinux / Fedora (.rpm)
./scripts/build-deb.sh        # Ubuntu / Debian / Pop!_OS (.deb)
./scripts/build-appimage.sh   # Universal AppImage (requires appimagetool)
# Arch Linux: cd packaging/arch && makepkg -si
```

On Windows (PowerShell + Rust MSVC toolchain):

```powershell
.\scripts\build-windows.ps1
```

## Usage

### Desktop GUI

```bash
tx-converter
```

### CLI Mode

```bash
# Check environment, detected RenderMan install, OCIO config, and tools
tx-converter --env-status

# Run workstation end-to-end self-test
tx-converter --selftest

# Dry-run preview for a folder or scene file
tx-converter -i /path/to/textures -t renderman --bumprough --dry-run
tx-converter --scene /path/to/lookdev.usda -t renderman --dry-run

# Incremental convert (skip already up-to-date outputs)
tx-converter -i /path/to/textures -t renderman --only-updated --bumprough -j 8

# Explicit RenderMan backend: auto | oiiotool | maketx | txmake
tx-converter -i /path/to/textures -t renderman --renderman-backend oiiotool

# Custom output directory
tx-converter -i /path/to/textures -t arnold -o /path/to/tx_cache
```
