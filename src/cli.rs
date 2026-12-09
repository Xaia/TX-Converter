use crate::classifier::{
    add_missing_suffixes, classify_textures, format_grouped_preview, gather_textures,
    is_valid_texture_file,
};
use crate::converter::{
    CancelToken, ConversionOptions, TargetFormat, WorkerEvent, build_conversion_plan,
    run_batch_conversion,
};
use crate::queue::{ItemState, QueueItem, refresh_queue};
use crate::scene_parser::parse_scene;
use crate::selftest::run_selftest;
use crate::settings::{RenderManBackend, UserSettings};
use clap::{Parser, ValueEnum};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTarget {
    Arnold,
    Renderman,
    Rat,
}

impl From<CliTarget> for TargetFormat {
    fn from(value: CliTarget) -> Self {
        match value {
            CliTarget::Arnold => TargetFormat::ArnoldTx,
            CliTarget::Renderman => TargetFormat::RenderManTex,
            CliTarget::Rat => TargetFormat::HoudiniRat,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliRenderManBackend {
    Auto,
    Oiiotool,
    Maketx,
    Txmake,
}

impl From<CliRenderManBackend> for RenderManBackend {
    fn from(value: CliRenderManBackend) -> Self {
        match value {
            CliRenderManBackend::Auto => RenderManBackend::Auto,
            CliRenderManBackend::Oiiotool => RenderManBackend::OiioTool,
            CliRenderManBackend::Maketx => RenderManBackend::OiioMakeTx,
            CliRenderManBackend::Txmake => RenderManBackend::LegacyTxMake,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "tx-converter",
    version,
    about = "VFX Texture Converter for Arnold (.tx), RenderMan (.tex/.b2r via OpenImageIO + txmake fallback), and Houdini (.rat). Run with no arguments to launch the desktop GUI."
)]
pub struct CliArgs {
    /// Input texture file(s) and/or folder(s) to convert (enables CLI mode).
    #[arg(short, long, num_args = 1..)]
    pub input: Vec<PathBuf>,

    /// Parse texture references from scene file(s) (.ma, .usda, .rib, .mtlx, .hip, .katana).
    #[arg(long, num_args = 1..)]
    pub scene: Vec<PathBuf>,

    /// Target texture format (defaults to `default_renderer` from settings).
    #[arg(short, long, value_enum)]
    pub target: Option<CliTarget>,

    /// RenderMan backend override (auto prefers latest OIIO, falling back to legacy txmake).
    #[arg(long, value_enum)]
    pub renderman_backend: Option<CliRenderManBackend>,

    /// Optional output directory (default: next to each source texture).
    #[arg(short, long)]
    pub output_dir: Option<PathBuf>,

    /// Only convert textures that are missing or older than their source.
    #[arg(long)]
    pub only_updated: bool,

    /// Do not recurse into subfolders when scanning directories.
    #[arg(long)]
    pub no_recursive: bool,

    /// Disable compression.
    #[arg(long)]
    pub no_compression: bool,

    /// Add missing color space suffix to original source textures before converting.
    #[arg(long)]
    pub add_suffix: bool,

    /// Strip trailing color space suffix and output with `_acescg`.
    #[arg(long)]
    pub rename_acescg: bool,

    /// Generate RenderMan bump-roughness (.b2r) textures for bump and normal maps.
    #[arg(long)]
    pub bumprough: bool,

    /// HDRI mode: use 32-bit float for non-raw color textures.
    #[arg(long)]
    pub hdri: bool,

    /// Output lat-long environment map (--envlatl / -oenv / -envlatl).
    #[arg(long)]
    pub env_latlong: bool,

    /// Treat .tif/.tiff files as linear (lin_srgb) instead of sRGB.
    #[arg(long)]
    pub tif_linear: bool,

    /// Number of parallel conversion workers (overrides settings batch_size).
    #[arg(short, long)]
    pub jobs: Option<usize>,

    /// Preview detected color spaces and generated commands without running them.
    #[arg(long)]
    pub dry_run: bool,

    /// Print resolved environment variables, OCIO config, and tool paths, then exit.
    #[arg(long)]
    pub env_status: bool,

    /// Run headless end-to-end self-test using installed OIIO / RenderMan / Arnold tools.
    #[arg(long)]
    pub selftest: bool,
}

impl CliArgs {
    pub fn should_run_cli(&self) -> bool {
        !self.input.is_empty()
            || !self.scene.is_empty()
            || self.env_status
            || self.dry_run
            || self.selftest
    }
}

pub fn format_env_status(settings: &UserSettings) -> String {
    let mut lines = Vec::new();
    lines.push("— Environment & Connections —".to_string());
    for check in crate::converter::check_tool_connections(settings) {
        let mark = if check.connected { "[OK]" } else { "[--]" };
        lines.push(format!(
            "  {mark} {:10} -> {}",
            check.label.to_ascii_uppercase(),
            check.detail
        ));
    }
    lines.push(format!(
        "  [--] {:10} -> {}",
        "DEFAULT",
        settings.default_renderer.label()
    ));
    lines.push(format!(
        "  [--] {:10} -> {}",
        "SETTINGS",
        UserSettings::settings_path().display()
    ));
    lines.join("\n")
}

pub fn run_cli(args: CliArgs) -> i32 {
    let mut settings = UserSettings::load();
    if let Some(backend) = args.renderman_backend {
        settings.renderman.backend = backend.into();
    }
    if let Some(jobs) = args.jobs {
        settings.batch_size = jobs.clamp(1, 64);
    }
    if let Some(out_dir) = args.output_dir {
        settings.output_dir = out_dir.to_string_lossy().to_string();
    }
    if args.no_compression {
        settings.use_compression = false;
    }
    if args.tif_linear {
        settings.tif_srgb = false;
    }

    if args.selftest {
        let report = run_selftest(&settings);
        for line in &report.lines {
            println!("{line}");
        }
        println!(
            "Self-test complete: {} passed, {} failed.",
            report.passed, report.failed
        );
        return if report.ok() { 0 } else { 1 };
    }

    if args.env_status {
        println!("{}", format_env_status(&settings));
        if args.input.is_empty() && args.scene.is_empty() {
            return 0;
        }
    }

    if args.input.is_empty() && args.scene.is_empty() {
        eprintln!(
            "No input files, folders, or scenes specified. Use --input / --scene or run without flags for GUI."
        );
        return 2;
    }

    let recurse = !args.no_recursive;
    let mut gathered = Vec::new();
    for path in &args.input {
        if path.is_dir() {
            gathered.extend(gather_textures(path, recurse));
        } else if is_valid_texture_file(path) {
            gathered.push(path.clone());
        } else {
            eprintln!("Skipping invalid or missing path: {}", path.display());
        }
    }
    for scene in &args.scene {
        let parsed = parse_scene(scene);
        if let Some(err) = parsed.error {
            eprintln!("Scene parse error ({}): {err}", scene.display());
            continue;
        }
        println!(
            "Parsed scene {}: {} found, {} missing.",
            scene.display(),
            parsed.found.len(),
            parsed.missing.len()
        );
        gathered.extend(parsed.found);
    }

    gathered.sort();
    gathered.dedup();

    if gathered.is_empty() {
        eprintln!("No valid texture files found.");
        return 1;
    }

    if args.add_suffix && !args.dry_run {
        let report = add_missing_suffixes(&gathered, settings.tif_srgb, &settings);
        println!(
            "Renamed {} file(s), skipped {}.",
            report.renamed.len(),
            report.skipped
        );
        for (old, new) in &report.renamed {
            println!("  {} -> {}", old.display(), new.display());
        }
        for err in &report.errors {
            eprintln!("  {err}");
        }
        gathered = report.updated_paths;
    }

    let options = ConversionOptions {
        target: args
            .target
            .map(TargetFormat::from)
            .unwrap_or(settings.default_renderer),
        use_compression: settings.use_compression,
        add_suffix_selected: args.add_suffix,
        rename_to_acescg: args.rename_acescg,
        use_renderman_bumprough: args.bumprough,
        hdri_mode: args.hdri,
        env_latlong: args.env_latlong,
    };

    let classified = if args.only_updated {
        let mut q_items: Vec<QueueItem> = gathered
            .iter()
            .filter_map(|p| QueueItem::from_path(p.clone(), &settings))
            .collect();
        refresh_queue(&mut q_items, &options, &settings);
        let selected: Vec<_> = q_items
            .into_iter()
            .filter(|i| i.state != ItemState::Collision && i.state.needs_conversion())
            .map(|i| i.to_classified())
            .collect();
        if selected.is_empty() {
            println!("All textures are already up to date.");
            return 0;
        }
        selected
    } else {
        classify_textures(&gathered, settings.tif_srgb, &settings)
    };

    if args.dry_run {
        println!("{}", format_grouped_preview(&classified));
        println!("\n=== Dry-Run Commands ({}) ===", options.target.label());
        let mut errors = 0;
        for tex in &classified {
            match build_conversion_plan(tex, &options, &settings) {
                Ok(plan) => {
                    println!("[{}] {}", plan.backend_label, plan.format_command());
                }
                Err(e) => {
                    eprintln!("ERROR ({}): {e}", tex.path.display());
                    errors += 1;
                }
            }
        }
        return if errors == 0 { 0 } else { 1 };
    }

    println!(
        "Converting {} texture(s) -> {} using {} worker(s)...",
        classified.len(),
        options.target.label(),
        settings.batch_size
    );

    let cancel = Arc::new(CancelToken::new());
    let failed_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let failed_clone = Arc::clone(&failed_count);

    run_batch_conversion(classified, options, settings, cancel, move |event| match event {
        WorkerEvent::Log(msg) => println!("{msg}"),
        WorkerEvent::Progress { done, total } => {
            println!("[{done}/{total}] completed");
        }
        WorkerEvent::Finished {
            succeeded,
            failed,
            cancelled,
        } => {
            failed_clone.store(failed, std::sync::atomic::Ordering::Relaxed);
            println!("Done! Succeeded: {succeeded}, Failed: {failed}, Cancelled: {cancelled}");
        }
        WorkerEvent::ItemStarted { .. } | WorkerEvent::ItemFinished { .. } => {}
    });

    if failed_count.load(std::sync::atomic::Ordering::Relaxed) > 0 {
        1
    } else {
        0
    }
}
