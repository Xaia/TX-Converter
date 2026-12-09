use crate::classifier::{
    BitDepth, ClassifiedTexture, ColorSpace, SKIP_EXTENSIONS, choose_bit_depth,
    ends_with_cs_suffix, strip_trailing_cs_suffix,
};
use crate::ocio::{detect_aces_version, houdini_ocio_conversion_pair, ocio_conversion_pair};
use crate::settings::{RenderManBackend, UserSettings};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetFormat {
    #[default]
    ArnoldTx,
    RenderManTex,
    HoudiniRat,
}

impl TargetFormat {
    pub fn label(&self) -> &'static str {
        match self {
            Self::ArnoldTx => "Arnold (.tx)",
            Self::RenderManTex => "RenderMan (.tex / OIIO)",
            Self::HoudiniRat => "Houdini (.rat)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConversionOptions {
    pub target: TargetFormat,
    pub use_compression: bool,
    pub add_suffix_selected: bool,
    pub rename_to_acescg: bool,
    pub use_renderman_bumprough: bool,
    pub hdri_mode: bool,
    pub env_latlong: bool,
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            target: TargetFormat::ArnoldTx,
            use_compression: true,
            add_suffix_selected: false,
            rename_to_acescg: false,
            use_renderman_bumprough: false,
            hdri_mode: false,
            env_latlong: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedRenderManKind {
    OiioTool,
    OiioMakeTx,
    LegacyTxMake,
}

impl ResolvedRenderManKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::OiioTool => "OIIO oiiotool",
            Self::OiioMakeTx => "OIIO maketx",
            Self::LegacyTxMake => "Legacy txmake",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedRenderManTool {
    pub kind: ResolvedRenderManKind,
    pub binary: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ConversionPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub output_file: PathBuf,
    pub backend_label: String,
    pub env_overrides: Vec<(String, String)>,
}

impl ConversionPlan {
    pub fn format_command(&self) -> String {
        let mut parts = Vec::with_capacity(self.args.len() + 1);
        parts.push(quote_if_needed(&self.program.to_string_lossy()));
        for arg in &self.args {
            parts.push(quote_if_needed(arg));
        }
        parts.join(" ")
    }
}

fn quote_if_needed(s: &str) -> String {
    if s.contains(' ') || s.contains('\t') {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}

fn find_in_root_bin(root: &str, name: &str) -> Option<PathBuf> {
    let bin_dir = Path::new(root).join("bin");
    #[cfg(windows)]
    let candidates = [format!("{name}.exe"), name.to_string()];
    #[cfg(not(windows))]
    let candidates = [name.to_string(), format!("{name}.exe")];

    for c in candidates {
        let p = bin_dir.join(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn find_executable(candidate: &str) -> Option<PathBuf> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    #[cfg(windows)]
    {
        let exe_path = PathBuf::from(format!("{trimmed}.exe"));
        if exe_path.is_file() {
            return Some(exe_path);
        }
    }
    which::which(trimmed).ok()
}

pub fn resolve_renderman_tool(settings: &UserSettings) -> Option<ResolvedRenderManTool> {
    let rmantree = settings.resolve_env(&settings.env_var_names.renderman);
    let oiiotool_env = settings.resolve_env(&settings.env_var_names.oiiotool);
    let maketx_env = settings.resolve_env(&settings.env_var_names.arnold);

    let try_oiiotool = || -> Option<ResolvedRenderManTool> {
        if let Some(ref root) = rmantree
            && let Some(p) = find_in_root_bin(root, "rmanoiiotool")
        {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioTool,
                binary: p,
            });
        }
        if let Some(ref p) = oiiotool_env
            && let Some(found) = find_executable(p)
        {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioTool,
                binary: found,
            });
        }
        for name in ["rmanoiiotool", "oiiotool"] {
            if let Some(found) = find_executable(name) {
                return Some(ResolvedRenderManTool {
                    kind: ResolvedRenderManKind::OiioTool,
                    binary: found,
                });
            }
        }
        None
    };

    let try_maketx = || -> Option<ResolvedRenderManTool> {
        if let Some(ref root) = rmantree
            && let Some(p) = find_in_root_bin(root, "rmanmaketx")
        {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioMakeTx,
                binary: p,
            });
        }
        if let Some(ref p) = maketx_env
            && let Some(found) = find_executable(p)
        {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioMakeTx,
                binary: found,
            });
        }
        for name in ["rmanmaketx", "maketx"] {
            if let Some(found) = find_executable(name) {
                return Some(ResolvedRenderManTool {
                    kind: ResolvedRenderManKind::OiioMakeTx,
                    binary: found,
                });
            }
        }
        None
    };

    let try_txmake = || -> Option<ResolvedRenderManTool> {
        if let Some(ref root) = rmantree
            && let Some(p) = find_in_root_bin(root, "txmake")
        {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::LegacyTxMake,
                binary: p,
            });
        }
        find_executable("txmake").map(|p| ResolvedRenderManTool {
            kind: ResolvedRenderManKind::LegacyTxMake,
            binary: p,
        })
    };

    match settings.renderman.backend {
        RenderManBackend::Auto => try_oiiotool().or_else(try_maketx).or_else(try_txmake),
        RenderManBackend::OiioTool => try_oiiotool(),
        RenderManBackend::OiioMakeTx => try_maketx(),
        RenderManBackend::LegacyTxMake => try_txmake(),
    }
}

pub fn resolve_arnold_maketx(settings: &UserSettings) -> PathBuf {
    if let Some(val) = settings.resolve_env(&settings.env_var_names.arnold) {
        if let Some(found) = find_executable(&val) {
            return found;
        }
        return PathBuf::from(val);
    }
    find_executable("maketx").unwrap_or_else(|| PathBuf::from("maketx"))
}

pub fn resolve_houdini_imaketx(settings: &UserSettings) -> PathBuf {
    if let Some(val) = settings.resolve_env(&settings.env_var_names.imaketx) {
        if let Some(found) = find_executable(&val) {
            return found;
        }
        return PathBuf::from(val);
    }
    if let Some(hfs) = settings.resolve_env(&settings.env_var_names.hfs)
        && let Some(found) = find_in_root_bin(&hfs, "imaketx")
    {
        return found;
    }
    find_executable("imaketx").unwrap_or_else(|| PathBuf::from("imaketx"))
}

fn effective_renderman_compression(
    settings: &UserSettings,
    use_compression: bool,
    is_displacement: bool,
) -> Option<String> {
    if !use_compression {
        return None;
    }
    let codec = settings.renderman.compression.trim().to_ascii_lowercase();
    if codec.is_empty() || codec == "none" {
        return None;
    }
    // Protect displacement maps from lossy codecs such as DWAA/DWAB.
    if is_displacement && (codec.starts_with("dwaa") || codec.starts_with("dwab")) {
        return Some("zip".to_string());
    }
    Some(codec)
}

pub fn build_conversion_plan(
    tex: &ClassifiedTexture,
    options: &ConversionOptions,
    settings: &UserSettings,
) -> Result<ConversionPlan, String> {
    if SKIP_EXTENSIONS.contains(&tex.extension.as_str()) {
        return Err(format!(
            "Skipping already-processed file: {}",
            tex.path.display()
        ));
    }

    let out_folder = tex.path.parent().unwrap_or_else(|| Path::new("."));
    let raw_stem = tex
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("Invalid UTF-8 filename: {}", tex.path.display()))?;

    let (base_name, suffix) = if options.rename_to_acescg {
        (strip_trailing_cs_suffix(raw_stem).to_string(), "_acescg".to_string())
    } else if options.add_suffix_selected && !ends_with_cs_suffix(raw_stem) {
        (raw_stem.to_string(), format!("_{}", tex.color_space.as_str()))
    } else {
        (raw_stem.to_string(), String::new())
    };

    let out_base = format!("{base_name}{suffix}");
    let bit_depth = choose_bit_depth(
        &tex.extension,
        tex.color_space,
        tex.special_maps,
        options.hdri_mode,
    );

    let color_config = settings.resolve_env(&settings.env_var_names.ocio);
    let aces_version = detect_aces_version(color_config.as_deref());
    let input_str = tex.path.to_string_lossy().to_string();

    let mut env_overrides = Vec::new();
    if let Some(ref ocio_val) = color_config {
        env_overrides.push(("OCIO".to_string(), ocio_val.clone()));
    }

    match options.target {
        TargetFormat::HoudiniRat => {
            let program = resolve_houdini_imaketx(settings);
            let output_file = out_folder.join(format!("{out_base}.rat"));
            let mut args = vec![
                "-v".to_string(),
                "--format".to_string(),
                "RAT".to_string(),
            ];

            if let Some((src, dst)) = houdini_ocio_conversion_pair(tex.color_space, aces_version) {
                if color_config.is_some() {
                    args.extend([
                        "--colormanagement".to_string(),
                        "ocio".to_string(),
                        "--colorconvert".to_string(),
                        src.to_string(),
                        dst.to_string(),
                    ]);
                } else {
                    args.extend(["--colormanagement".to_string(), "builtin".to_string()]);
                }
            }

            args.push(input_str);
            args.push(output_file.to_string_lossy().to_string());

            Ok(ConversionPlan {
                program,
                args,
                output_file,
                backend_label: "Houdini imaketx (.rat)".to_string(),
                env_overrides,
            })
        }

        TargetFormat::RenderManTex => {
            let resolved = resolve_renderman_tool(settings).ok_or_else(|| {
                format!(
                    "No RenderMan texture tool found for backend '{}'. \
                     Configure RMANTREE, OIIOTOOL_PATH, or MAKETX_PATH (or install OpenImageIO / RenderMan).",
                    settings.renderman.backend.label()
                )
            })?;

            let is_bumprough = options.use_renderman_bumprough
                && (tex.special_maps.is_bump || tex.special_maps.is_normal);
            let output_file = if is_bumprough {
                out_folder.join(format!("{out_base}.b2r"))
            } else {
                out_folder.join(format!("{out_base}.{}.tex", tex.extension))
            };
            let output_str = output_file.to_string_lossy().to_string();
            let comp = effective_renderman_compression(
                settings,
                options.use_compression,
                tex.special_maps.is_displacement,
            );
            let wrap = if settings.renderman.wrap_mode.trim().is_empty() {
                "periodic"
            } else {
                settings.renderman.wrap_mode.trim()
            };

            match resolved.kind {
                ResolvedRenderManKind::OiioTool => {
                    build_renderman_oiiotool_plan(
                        resolved.binary,
                        &input_str,
                        &output_str,
                        output_file,
                        tex,
                        bit_depth,
                        comp,
                        wrap,
                        is_bumprough,
                        options.env_latlong,
                        color_config.as_deref(),
                        aces_version,
                        settings,
                        env_overrides,
                    )
                }
                ResolvedRenderManKind::OiioMakeTx => {
                    build_renderman_maketx_plan(
                        resolved.binary,
                        &input_str,
                        &output_str,
                        output_file,
                        tex,
                        bit_depth,
                        comp,
                        wrap,
                        is_bumprough,
                        options.env_latlong,
                        color_config.as_deref(),
                        aces_version,
                        settings,
                        env_overrides,
                    )
                }
                ResolvedRenderManKind::LegacyTxMake => {
                    build_renderman_txmake_plan(
                        resolved.binary,
                        &input_str,
                        &output_str,
                        output_file,
                        tex,
                        bit_depth,
                        comp,
                        wrap,
                        is_bumprough,
                        options.env_latlong,
                        color_config.as_deref(),
                        aces_version,
                        env_overrides,
                    )
                }
            }
        }

        TargetFormat::ArnoldTx => {
            let program = resolve_arnold_maketx(settings);
            let output_file = out_folder.join(format!("{out_base}.tx"));
            let mut args = vec![
                "-v".to_string(),
                "-o".to_string(),
                output_file.to_string_lossy().to_string(),
                "-u".to_string(),
                "--format".to_string(),
                "exr".to_string(),
                "-d".to_string(),
                bit_depth.oiio_str().to_string(),
            ];

            if options.use_compression && !tex.special_maps.is_displacement {
                args.extend(["--compression".to_string(), "dwaa".to_string()]);
            }
            if options.env_latlong && tex.color_space != ColorSpace::Raw {
                args.push("--envlatl".to_string());
            }

            args.push("--oiio".to_string());

            if let Some(ref cfg) = color_config
                && let Some((src, dst)) = ocio_conversion_pair(tex.color_space, aces_version)
            {
                args.extend([
                    "--colorconfig".to_string(),
                    cfg.clone(),
                    "--colorconvert".to_string(),
                    src.to_string(),
                    dst.to_string(),
                ]);
            }

            args.push(input_str);

            Ok(ConversionPlan {
                program,
                args,
                output_file,
                backend_label: "Arnold maketx (.tx)".to_string(),
                env_overrides,
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_renderman_oiiotool_plan(
    binary: PathBuf,
    input_str: &str,
    output_str: &str,
    output_file: PathBuf,
    tex: &ClassifiedTexture,
    bit_depth: BitDepth,
    compression: Option<String>,
    wrap: &str,
    is_bumprough: bool,
    env_latlong: bool,
    color_config: Option<&str>,
    aces_version: crate::ocio::AcesVersion,
    settings: &UserSettings,
    env_overrides: Vec<(String, String)>,
) -> Result<ConversionPlan, String> {
    let mut args = vec!["-v".to_string()];

    let ocio_pair = if !is_bumprough {
        color_config.and_then(|cfg| {
            ocio_conversion_pair(tex.color_space, aces_version).map(|pair| (cfg, pair))
        })
    } else {
        None
    };

    if let Some((cfg, _)) = ocio_pair {
        args.extend(["--colorconfig".to_string(), cfg.to_string()]);
    }

    args.push(input_str.to_string());

    if let Some((_, (src, dst))) = ocio_pair {
        args.extend([
            "--colorconvert".to_string(),
            src.to_string(),
            dst.to_string(),
        ]);
    }

    let depth_str = if is_bumprough {
        "half"
    } else {
        bit_depth.oiio_str()
    };
    args.extend(["-d".to_string(), depth_str.to_string()]);

    if let Some(comp) = compression {
        args.extend(["--compression".to_string(), comp]);
    }

    let mut modifiers = vec![
        "fileformatname=exr".to_string(),
        "prman_options=1".to_string(),
        format!("wrap={wrap}"),
    ];
    if settings.renderman.resize {
        modifiers.push("resize=1".to_string());
    }
    let filter = settings.renderman.filter.trim();
    if !filter.is_empty() {
        modifiers.push(format!("filter={filter}"));
    }

    let out_op = if is_bumprough {
        let bump_fmt = if tex.special_maps.is_normal {
            "normal"
        } else {
            "height"
        };
        modifiers.push(format!("bumpformat={bump_fmt}"));
        format!("-obump:{}", modifiers.join(":"))
    } else if env_latlong && tex.color_space != ColorSpace::Raw {
        format!("-oenv:{}", modifiers.join(":"))
    } else {
        format!("-otex:{}", modifiers.join(":"))
    };

    args.push(out_op);
    args.push(output_str.to_string());

    Ok(ConversionPlan {
        program: binary,
        args,
        output_file,
        backend_label: "RenderMan OIIO (oiiotool)".to_string(),
        env_overrides,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_renderman_maketx_plan(
    binary: PathBuf,
    input_str: &str,
    output_str: &str,
    output_file: PathBuf,
    tex: &ClassifiedTexture,
    bit_depth: BitDepth,
    compression: Option<String>,
    wrap: &str,
    is_bumprough: bool,
    env_latlong: bool,
    color_config: Option<&str>,
    aces_version: crate::ocio::AcesVersion,
    settings: &UserSettings,
    env_overrides: Vec<(String, String)>,
) -> Result<ConversionPlan, String> {
    let depth_str = if is_bumprough {
        "half"
    } else {
        bit_depth.oiio_str()
    };

    let mut args = vec![
        "-v".to_string(),
        "-u".to_string(),
        "--prman".to_string(),
        "--format".to_string(),
        "exr".to_string(),
        "-d".to_string(),
        depth_str.to_string(),
    ];

    if let Some(comp) = compression {
        args.extend(["--compression".to_string(), comp]);
    }
    if settings.renderman.resize {
        args.push("--resize".to_string());
    }
    args.extend(["--wrap".to_string(), wrap.to_string()]);

    let filter = settings.renderman.filter.trim();
    if !filter.is_empty() {
        args.extend(["--filter".to_string(), filter.to_string()]);
    }

    if is_bumprough {
        let bump_fmt = if tex.special_maps.is_normal {
            "normal"
        } else {
            "height"
        };
        args.extend([
            "--bumpslopes".to_string(),
            "--bumpformat".to_string(),
            bump_fmt.to_string(),
        ]);
    } else {
        if env_latlong && tex.color_space != ColorSpace::Raw {
            args.push("--envlatl".to_string());
        }
        if let Some(cfg) = color_config
            && let Some((src, dst)) = ocio_conversion_pair(tex.color_space, aces_version)
        {
            args.extend([
                "--colorconfig".to_string(),
                cfg.to_string(),
                "--colorconvert".to_string(),
                src.to_string(),
                dst.to_string(),
            ]);
        }
    }

    args.extend(["-o".to_string(), output_str.to_string(), input_str.to_string()]);

    Ok(ConversionPlan {
        program: binary,
        args,
        output_file,
        backend_label: "RenderMan OIIO (maketx)".to_string(),
        env_overrides,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_renderman_txmake_plan(
    binary: PathBuf,
    input_str: &str,
    output_str: &str,
    output_file: PathBuf,
    tex: &ClassifiedTexture,
    bit_depth: BitDepth,
    compression: Option<String>,
    wrap: &str,
    is_bumprough: bool,
    env_latlong: bool,
    color_config: Option<&str>,
    aces_version: crate::ocio::AcesVersion,
    env_overrides: Vec<(String, String)>,
) -> Result<ConversionPlan, String> {
    let mut args = vec!["-format".to_string(), "openexr".to_string()];

    if let Some(comp) = compression {
        args.extend(["-compression".to_string(), comp]);
    }
    match bit_depth {
        BitDepth::Half => args.push("-half".to_string()),
        BitDepth::Float => args.push("-float".to_string()),
        BitDepth::Uint8 | BitDepth::Uint16 => {}
    }

    args.extend([
        "-resize".to_string(),
        "round-".to_string(),
        "-mode".to_string(),
        wrap.to_string(),
    ]);

    if env_latlong && !is_bumprough && tex.color_space != ColorSpace::Raw {
        args.push("-envlatl".to_string());
    }

    if !is_bumprough
        && color_config.is_some()
        && let Some((src, dst)) = ocio_conversion_pair(tex.color_space, aces_version)
    {
        args.extend([
            "-ocioconvert".to_string(),
            src.to_string(),
            dst.to_string(),
        ]);
    }

    if is_bumprough {
        let is_normal_flag = if tex.special_maps.is_normal { "1" } else { "0" };
        args.extend([
            "-bumprough".to_string(),
            "2".to_string(),
            "0".to_string(),
            is_normal_flag.to_string(),
            "0".to_string(),
            "0".to_string(),
            "1".to_string(),
        ]);
    }

    args.push(input_str.to_string());
    args.push(output_str.to_string());

    Ok(ConversionPlan {
        program: binary,
        args,
        output_file,
        backend_label: "RenderMan Legacy (txmake)".to_string(),
        env_overrides,
    })
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Log(String),
    Progress { done: usize, total: usize },
    Finished { succeeded: usize, failed: usize, cancelled: bool },
}

pub fn execute_single_texture<F>(
    tex: &ClassifiedTexture,
    options: &ConversionOptions,
    settings: &UserSettings,
    mut emit_log: F,
) -> Result<PathBuf, String>
where
    F: FnMut(String),
{
    let name = tex
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("<unknown>");
    emit_log(format!(
        "Starting conversion for {name} [{}]...",
        tex.color_space.as_str()
    ));

    let plan = build_conversion_plan(tex, options, settings)?;
    emit_log(format!("[{}] {}", plan.backend_label, plan.format_command()));

    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args);
    for (k, v) in &plan.env_overrides {
        cmd.env(k, v);
    }

    let output = cmd.output().map_err(|e| {
        format!(
            "Failed to launch '{}' for {}: {}",
            plan.program.display(),
            tex.path.display(),
            e
        )
    })?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if !stdout.is_empty() {
        emit_log(format!("output: {stdout}"));
    }
    if !stderr.is_empty() {
        emit_log(format!("stderr: {stderr}"));
    }

    if !output.status.success() {
        return Err(format!(
            "Conversion failed (exit {:?}) for {}",
            output.status.code(),
            tex.path.display()
        ));
    }

    emit_log(format!(
        "Converted: {} -> {}",
        tex.path.display(),
        plan.output_file.display()
    ));
    Ok(plan.output_file)
}

/// Runs texture conversions in parallel across `settings.batch_size` worker threads.
pub fn run_batch_conversion<F>(
    textures: Vec<ClassifiedTexture>,
    options: ConversionOptions,
    settings: UserSettings,
    cancel_flag: Arc<AtomicBool>,
    on_event: F,
) where
    F: Fn(WorkerEvent) + Send + Sync + 'static,
{
    let total = textures.len();
    let workers = settings.batch_size.clamp(1, 64).min(total.max(1));
    let queue = Arc::new(Mutex::new(VecDeque::from(textures)));
    let done = Arc::new(AtomicUsize::new(0));
    let succeeded = Arc::new(AtomicUsize::new(0));
    let failed = Arc::new(AtomicUsize::new(0));
    let on_event = Arc::new(on_event);
    let options = Arc::new(options);
    let settings = Arc::new(settings);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let done = Arc::clone(&done);
            let succeeded = Arc::clone(&succeeded);
            let failed = Arc::clone(&failed);
            let cancel_flag = Arc::clone(&cancel_flag);
            let on_event = Arc::clone(&on_event);
            let options = Arc::clone(&options);
            let settings = Arc::clone(&settings);

            scope.spawn(move || {
                loop {
                    if cancel_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let next_item = {
                        let mut guard = queue.lock().unwrap();
                        guard.pop_front()
                    };
                    let Some(tex) = next_item else {
                        break;
                    };

                    match execute_single_texture(&tex, &options, &settings, |msg| {
                        on_event(WorkerEvent::Log(msg));
                    }) {
                        Ok(_) => {
                            succeeded.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(err) => {
                            on_event(WorkerEvent::Log(format!("ERROR: {err}")));
                            failed.fetch_add(1, Ordering::Relaxed);
                        }
                    }

                    let completed = done.fetch_add(1, Ordering::Relaxed) + 1;
                    on_event(WorkerEvent::Progress {
                        done: completed,
                        total,
                    });
                }
            });
        }
    });

    let was_cancelled = cancel_flag.load(Ordering::Relaxed);
    on_event(WorkerEvent::Finished {
        succeeded: succeeded.load(Ordering::Relaxed),
        failed: failed.load(Ordering::Relaxed),
        cancelled: was_cancelled,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classifier::SpecialMaps;
    use tempfile::tempdir;

    fn sample_tex(path: &str, cs: ColorSpace, special_maps: SpecialMaps) -> ClassifiedTexture {
        let p = PathBuf::from(path);
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        ClassifiedTexture {
            path: p,
            color_space: cs,
            special_maps,
            extension: ext,
        }
    }

    #[test]
    fn builds_renderman_oiiotool_standard_and_bump_plans() {
        let mut settings = UserSettings::default();
        settings.renderman.backend = RenderManBackend::OiioTool;
        let tex = sample_tex("/assets/brick_albedo.png", ColorSpace::SrgbTexture, SpecialMaps::default());
        let plan = build_renderman_oiiotool_plan(
            PathBuf::from("rmanoiiotool"),
            "/assets/brick_albedo.png",
            "/assets/brick_albedo.png.tex",
            PathBuf::from("/assets/brick_albedo.png.tex"),
            &tex,
            BitDepth::Half,
            Some("zip".to_string()),
            "periodic",
            false,
            false,
            None,
            crate::ocio::AcesVersion::V1_3,
            &settings,
            vec![],
        )
        .unwrap();

        assert!(plan.args.contains(&"-otex:fileformatname=exr:prman_options=1:wrap=periodic:resize=1".to_string()));
        assert!(plan.args.contains(&"zip".to_string()));

        let nrm = sample_tex(
            "/assets/brick_normal.png",
            ColorSpace::Raw,
            SpecialMaps {
                is_normal: true,
                ..Default::default()
            },
        );
        let bump_plan = build_renderman_oiiotool_plan(
            PathBuf::from("rmanoiiotool"),
            "/assets/brick_normal.png",
            "/assets/brick_normal.b2r",
            PathBuf::from("/assets/brick_normal.b2r"),
            &nrm,
            BitDepth::Half,
            Some("zip".to_string()),
            "periodic",
            true,
            false,
            None,
            crate::ocio::AcesVersion::V1_3,
            &settings,
            vec![],
        )
        .unwrap();
        assert!(bump_plan
            .args
            .contains(&"-obump:fileformatname=exr:prman_options=1:wrap=periodic:resize=1:bumpformat=normal".to_string()));
    }

    #[test]
    fn builds_renderman_maketx_plan_with_prman_and_bumpslopes() {
        let settings = UserSettings::default();
        let tex = sample_tex(
            "/assets/stone_bump.png",
            ColorSpace::Raw,
            SpecialMaps {
                is_bump: true,
                ..Default::default()
            },
        );
        let plan = build_renderman_maketx_plan(
            PathBuf::from("rmanmaketx"),
            "/assets/stone_bump.png",
            "/assets/stone_bump.b2r",
            PathBuf::from("/assets/stone_bump.b2r"),
            &tex,
            BitDepth::Half,
            Some("zip".to_string()),
            "periodic",
            true,
            false,
            None,
            crate::ocio::AcesVersion::V1_3,
            &settings,
            vec![],
        )
        .unwrap();

        assert!(plan.args.contains(&"--prman".to_string()));
        assert!(plan.args.contains(&"--bumpslopes".to_string()));
        assert!(plan.args.contains(&"--bumpformat".to_string()));
        assert!(plan.args.contains(&"height".to_string()));
    }

    #[test]
    fn builds_legacy_txmake_fallback_plan() {
        let tex = sample_tex(
            "/assets/stone_normal.png",
            ColorSpace::Raw,
            SpecialMaps {
                is_normal: true,
                ..Default::default()
            },
        );
        let plan = build_renderman_txmake_plan(
            PathBuf::from("txmake"),
            "/assets/stone_normal.png",
            "/assets/stone_normal.b2r",
            PathBuf::from("/assets/stone_normal.b2r"),
            &tex,
            BitDepth::Half,
            Some("zip".to_string()),
            "periodic",
            true,
            false,
            None,
            crate::ocio::AcesVersion::Unknown,
            vec![],
        )
        .unwrap();

        assert!(plan.args.contains(&"-format".to_string()));
        assert!(plan.args.contains(&"openexr".to_string()));
        assert!(plan.args.contains(&"-bumprough".to_string()));
    }

    #[test]
    fn displacement_overrides_lossy_dwaa_to_zip_for_renderman() {
        let mut settings = UserSettings::default();
        settings.renderman.compression = "dwaa".to_string();
        assert_eq!(
            effective_renderman_compression(&settings, true, true),
            Some("zip".to_string())
        );
        assert_eq!(
            effective_renderman_compression(&settings, true, false),
            Some("dwaa".to_string())
        );
    }

    #[test]
    fn live_oiio_conversion_if_installed() {
        let Ok(oiiotool) = which::which("oiiotool") else {
            return;
        };
        let Ok(_maketx) = which::which("maketx") else {
            return;
        };

        let dir = tempdir().unwrap();
        let src_albedo = dir.path().join("rock_albedo.png");
        let src_normal = dir.path().join("rock_normal.png");

        // Generate two small synthetic test PNGs via oiiotool
        let status = Command::new(&oiiotool)
            .args(["--pattern", "checker", "64x64", "3", "-d", "uint8", "-o"])
            .arg(&src_albedo)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::copy(&src_albedo, &src_normal).unwrap();

        // 1) Test RenderMan via OIIO oiiotool
        let mut settings = UserSettings::default();
        settings.renderman.backend = RenderManBackend::OiioTool;
        let opts = ConversionOptions {
            target: TargetFormat::RenderManTex,
            use_compression: true,
            use_renderman_bumprough: true,
            ..Default::default()
        };

        let classified = crate::classifier::classify_textures(
            &[src_albedo.clone(), src_normal.clone()],
            true,
            &settings,
        );
        for item in &classified {
            let out = execute_single_texture(item, &opts, &settings, |_| {}).unwrap();
            assert!(out.is_file(), "Expected output file to exist: {}", out.display());
        }
        assert!(dir.path().join("rock_albedo.png.tex").is_file());
        assert!(dir.path().join("rock_normal.b2r").is_file());

        // 2) Test RenderMan via OIIO maketx (--prman + --bumpslopes)
        settings.renderman.backend = RenderManBackend::OiioMakeTx;
        let out = execute_single_texture(&classified[0], &opts, &settings, |_| {}).unwrap();
        assert!(out.is_file());

        // 3) Test Arnold .tx via maketx
        let arnold_opts = ConversionOptions {
            target: TargetFormat::ArnoldTx,
            use_compression: true,
            ..Default::default()
        };
        let tx_out = execute_single_texture(&classified[0], &arnold_opts, &settings, |_| {}).unwrap();
        assert!(tx_out.is_file());
        assert_eq!(tx_out.extension().and_then(|e| e.to_str()), Some("tx"));
    }
}
