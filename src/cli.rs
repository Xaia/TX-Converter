use crate::classifier::{
    add_missing_suffixes, classify_textures, format_grouped_preview, gather_textures,
    is_valid_texture_file,
};
use crate::converter::{
    ConversionOptions, TargetFormat, WorkerEvent, build_conversion_plan, resolve_arnold_maketx,
    resolve_houdini_imaketx, resolve_renderman_tool, run_batch_conversion,
};
use crate::ocio::detect_aces_version;
use crate::settings::{RenderManBackend, UserSettings};
use clap::{Parser, ValueEnum};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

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

    /// Target texture format.
    #[arg(short, long, value_enum, default_value_t = CliTarget::Arnold)]
    pub target: CliTarget,

    /// RenderMan backend override (auto prefers latest OIIO, falling back to legacy txmake).
    #[arg(long, value_enum)]
    pub renderman_backend: Option<CliRenderManBackend>,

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

    /// Print resolved environment variables and tool paths, then exit.
    #[arg(long)]
    pub env_status: bool,
}

impl CliArgs {
    pub fn should_run_cli(&self) -> bool {
        !self.input.is_empty() || self.env_status || self.dry_run
    }
}

pub fn print_env_status(settings: &UserSettings) {
    println!("=== TX Converter Environment & Tool Status ===");
    for row in settings.env_status_rows() {
        let icon = if row.value.is_some() { "[OK]" } else { "[--]" };
        let val = row.value.as_deref().unwrap_or("<NOT SET>");
        println!("  {icon} {:10} -> {} = {}", row.role, row.var_name, val);
    }

    let ocio_cfg = settings.resolve_env(&settings.env_var_names.ocio);
    let aces = detect_aces_version(ocio_cfg.as_deref());
    println!("  ACES version detected: {}", aces.as_str());
    println!(
        "  Arnold maketx:         {}",
        resolve_arnold_maketx(settings).display()
    );
    match resolve_renderman_tool(settings) {
        Some(rm) => println!(
            "  RenderMan tool:        {} ({})",
            rm.binary.display(),
            rm.kind.label()
        ),
        None => println!("  RenderMan tool:        <NOT FOUND>"),
    }
    println!(
        "  Houdini imaketx:       {}",
        resolve_houdini_imaketx(settings).display()
    );
    println!("  Settings path:         {}", UserSettings::settings_path().display());
}

pub fn run_cli(args: CliArgs) -> i32 {
    let mut settings = UserSettings::load();
    if let Some(backend) = args.renderman_backend {
        settings.renderman.backend = backend.into();
    }
    if let Some(jobs) = args.jobs {
        settings.batch_size = jobs.clamp(1, 64);
    }

    if args.env_status {
        print_env_status(&settings);
        if args.input.is_empty() {
            return 0;
        }
    }

    if args.input.is_empty() {
        eprintln!("No input files or folders specified. Use --input <PATH> or run without flags for GUI.");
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

    if gathered.is_empty() {
        eprintln!("No valid texture files found.");
        return 1;
    }

    let tif_srgb = !args.tif_linear;
    if args.add_suffix && !args.dry_run {
        let report = add_missing_suffixes(&gathered, tif_srgb, &settings);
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

    let classified = classify_textures(&gathered, tif_srgb, &settings);
    let options = ConversionOptions {
        target: args.target.into(),
        use_compression: !args.no_compression,
        add_suffix_selected: args.add_suffix,
        rename_to_acescg: args.rename_acescg,
        use_renderman_bumprough: args.bumprough,
        hdri_mode: args.hdri,
        env_latlong: args.env_latlong,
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

    let cancel = Arc::new(AtomicBool::new(false));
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
            println!(
                "Done! Succeeded: {succeeded}, Failed: {failed}, Cancelled: {cancelled}"
            );
        }
    });

    if failed_count.load(std::sync::atomic::Ordering::Relaxed) > 0 {
        1
    } else {
        0
    }
}
