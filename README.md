# TX Converter (v2.0.0 — Rust + OpenImageIO)

Fast, multi-threaded VFX texture converter written in Rust (`egui`/`eframe` desktop GUI + headless CLI) for **Arnold (`.tx`)**, **RenderMan (`.tex` / `.b2r` via OpenImageIO with legacy `txmake` fallback)**, and **Houdini Karma (`.rat`)**.

## Features

- **Native Rust Desktop UI + CLI Mode**: Single lightweight executable with drag-and-drop (files or folders), native folder picker, real-time progress bar, cancellation, and full CLI support for studio pipeline automation.
- **RenderMan OpenImageIO Backend (RenderMan 27+ ready)**:
  - `Auto` mode automatically resolves the latest OpenImageIO tools first (`$RMANTREE/bin/rmanoiiotool` -> `$RMANTREE/bin/rmanmaketx` -> `oiiotool` -> `maketx`) and seamlessly falls back to legacy `txmake` if OIIO is unavailable.
  - Supports RenderMan OIIO presets (`prman_options=1` / `--prman`), configurable compression (`zip` default, lossless fallback on displacement maps), wrap mode (`periodic` / `clamp` / `black` / `mirror`), power-of-2 resizing, custom mip filters, and lat-long environment maps (`-oenv` / `--envlatl`).
  - **RenderMan Bump Roughness (`.b2r`)**: Generates 6-channel bump-slope maps via OIIO `-obump` / `--bumpslopes` with automatic `normal` vs `height` detection (or `-bumprough` when using legacy `txmake`).
- **Arnold `.tx`**: Uses `maketx --oiio` with DWAA compression (automatically skipped on displacement maps) and OCIO color conversion.
- **Houdini Karma `.rat`**: Uses `imaketx --format RAT` with OCIO or builtin color management.
- **Smart Color Space & Map Detection**:
  - Automatic detection of `raw`, `lin_srgb`, `srgb_texture`, and `acescg` using built-in VFX naming rules plus user-configurable suffixes and custom substrings.
  - Automatic **ACES 1.3+ / 2.0** vs **ACES 1.0.3** detection from your `.ocio` config.
  - Optional source file suffix renaming (`Add missing color space suffix`) and output `_acescg` renaming.
  - HDRI 32-bit float mode for color textures and configurable TIF/TIFF sRGB vs linear handling.
  - Persistent settings compatible with existing `txconverter_settings.json` files.

## Building

Requires the [Rust toolchain](https://rustup.rs/).

```bash
cargo build --release
```

The compiled binary will be at `target/release/tx-converter` (or `target\release\tx-converter.exe` on Windows).

Run tests (includes live OpenImageIO conversion tests when `oiiotool`/`maketx` are on `PATH`):

```bash
cargo test
```

## Usage

### Desktop GUI

Launch with no arguments:

```bash
tx-converter
```

### CLI Mode

```bash
# Check detected environment variables, ACES version, and resolved tools
tx-converter --env-status

# Dry-run preview for a texture folder targeting RenderMan (OIIO)
tx-converter -i /path/to/textures -t renderman --bumprough --dry-run

# Convert to RenderMan .tex/.b2r using latest OIIO (with txmake fallback)
tx-converter -i /path/to/textures -t renderman --bumprough -j 8

# Explicitly choose RenderMan backend: auto | oiiotool | maketx | txmake
tx-converter -i /path/to/textures -t renderman --renderman-backend oiiotool

# Convert to Arnold .tx
tx-converter -i /path/to/textures -t arnold

# Convert to Houdini .rat
tx-converter -i /path/to/textures -t rat
```

## Environment Variables

All variable names and optional override paths can be customized in the **Settings** dialog:

| Role | Default Env Var | Description |
| :--- | :--- | :--- |
| RenderMan | `RMANTREE` | RenderMan installation root (looks in `bin/rmanoiiotool`, `bin/rmanmaketx`, `bin/txmake`) |
| OIIO Tool | `OIIOTOOL_PATH` | Optional explicit path to `oiiotool` / `rmanoiiotool` |
| Arnold / OIIO | `MAKETX_PATH` | Path to Arnold or OpenImageIO `maketx` |
| OCIO | `OCIO` | Path to `config.ocio` |
| Houdini `imaketx` | `IMAKETX_PATH` | Explicit path to Houdini `imaketx` |
| Houdini Root | `HFS` | Houdini installation root (looks in `bin/imaketx`) |
