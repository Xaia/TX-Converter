use crate::classifier::{
    BitDepth, ClassifiedTexture, ColorSpace, SKIP_EXTENSIONS, apply_suffix_udim_safe,
    choose_bit_depth, ends_with_cs_suffix, strip_trailing_cs_suffix,
};
use crate::ocio::{OcioInfo, resolve_ocio_info};
use crate::renderman::{RenderManInstall, detect_renderman};
use crate::settings::{RenderManBackend, UserSettings};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TargetFormat {
    #[serde(rename = "arnold")]
    ArnoldTx,
    #[default]
    #[serde(rename = "renderman")]
    RenderManTex,
    #[serde(rename = "houdini")]
    HoudiniRat,
}

impl TargetFormat {
    pub const ALL: [Self; 3] = [Self::ArnoldTx, Self::RenderManTex, Self::HoudiniRat];

    pub fn label(&self) -> &'static str {
        match self {
            Self::ArnoldTx => "Arnold (.tx)",
            Self::RenderManTex => "RenderMan (.tex)",
            Self::HoudiniRat => "Karma / Houdini (.rat)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectionCheck {
    pub label: &'static str,
    pub env_var: String,
    pub connected: bool,
    pub detail: String,
}

/// Checks live connectivity to every renderer tool and OCIO configuration so the UI
/// can display clear green/red status indicators immediately on startup.
pub fn check_tool_connections(settings: &UserSettings) -> Vec<ConnectionCheck> {
    let rman = detect_renderman_for_settings(settings);
    let ocio = resolve_ocio_info(settings, &rman);

    let arnold_found = settings
        .resolve_env(&settings.env_var_names.arnold)
        .and_then(|v| find_executable(&v))
        .or_else(|| find_executable("maketx"));

    let rm_tool = resolve_renderman_tool(settings);

    let houdini_found = settings
        .resolve_env(&settings.env_var_names.imaketx)
        .and_then(|v| find_executable(&v))
        .or_else(|| {
            settings
                .resolve_env(&settings.env_var_names.hfs)
                .and_then(|hfs| find_in_root_bin(Path::new(&hfs), "imaketx"))
        })
        .or_else(|| find_executable("imaketx"));

    vec![
        ConnectionCheck {
            label: "Arnold",
            env_var: settings.env_var_names.arnold.clone(),
            connected: arnold_found.is_some(),
            detail: arnold_found
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| format!("maketx not found ({} not set)", settings.env_var_names.arnold)),
        },
        ConnectionCheck {
            label: "RenderMan",
            env_var: settings.env_var_names.renderman.clone(),
            connected: rm_tool.is_some(),
            detail: rm_tool
                .map(|r| format!("{} ({})", r.binary.display(), r.kind.label()))
                .unwrap_or_else(|| {
                    format!(
                        "No OIIO or txmake found ({} not set)",
                        settings.env_var_names.renderman
                    )
                }),
        },
        ConnectionCheck {
            label: "RMANTREE",
            env_var: settings.env_var_names.renderman.clone(),
            connected: rman.rmantree.is_some(),
            detail: rman
                .rmantree
                .as_ref()
                .map(|p| format!("{} ({})", p.display(), rman.source))
                .unwrap_or_else(|| format!("{} not set / not detected", settings.env_var_names.renderman)),
        },
        ConnectionCheck {
            label: "Houdini",
            env_var: settings.env_var_names.imaketx.clone(),
            connected: houdini_found.is_some(),
            detail: houdini_found
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| {
                    format!(
                        "imaketx not found ({} / {} not set)",
                        settings.env_var_names.imaketx, settings.env_var_names.hfs
                    )
                }),
        },
        ConnectionCheck {
            label: "OCIO",
            env_var: settings.env_var_names.ocio.clone(),
            connected: ocio.is_loaded(),
            detail: ocio
                .path
                .as_ref()
                .map(|p| {
                    format!(
                        "{} ({}, ACES {} -> {})",
                        p.display(),
                        ocio.source,
                        ocio.aces_version.as_str(),
                        ocio.target_canonical_name()
                    )
                })
                .unwrap_or_else(|| format!("{} not set (no OCIO config found)", settings.env_var_names.ocio)),
        },
    ]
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
    pub install: RenderManInstall,
}

#[derive(Debug, Clone)]
pub struct ConversionPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub input_arg_index: usize,
    pub output_arg_index: usize,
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

#[derive(Debug, Clone, Default)]
pub struct TextureInfo {
    pub resolution: Option<String>,
    pub channels: Option<usize>,
    pub datatype: Option<String>,
    pub format: Option<String>,
    pub mip_levels: Option<usize>,
    pub tile: Option<String>,
    pub wrapmodes: Option<String>,
}

impl TextureInfo {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(ref res) = self.resolution {
            parts.push(res.clone());
        }
        if let Some(ch) = self.channels {
            parts.push(format!("{ch}ch"));
        }
        if let Some(ref dt) = self.datatype {
            parts.push(dt.clone());
        }
        if let Some(mips) = self.mip_levels {
            parts.push(format!("{mips} mips"));
        }
        if let Some(ref tile) = self.tile {
            parts.push(format!("tile {tile}"));
        }
        if parts.is_empty() {
            "Verified".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

/// Cancellation handle that also terminates active child conversion processes immediately.
#[derive(Debug, Default)]
pub struct CancelToken {
    cancelled: AtomicBool,
    active_pids: Mutex<Vec<u32>>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Ok(pids) = self.active_pids.lock() {
            for &pid in pids.iter() {
                kill_pid(pid);
            }
        }
    }

    fn register_pid(&self, pid: u32) {
        if let Ok(mut pids) = self.active_pids.lock() {
            pids.push(pid);
        }
        if self.is_cancelled() {
            kill_pid(pid);
        }
    }

    fn unregister_pid(&self, pid: u32) {
        if let Ok(mut pids) = self.active_pids.lock()
            && let Some(pos) = pids.iter().position(|&p| p == pid)
        {
            pids.swap_remove(pos);
        }
    }
}

#[cfg(unix)]
fn kill_pid(pid: u32) {
    let _ = Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
fn kill_pid(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn quote_if_needed(s: &str) -> String {
    if s.contains(' ') || s.contains('\t') {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}

fn find_in_root_bin(root: &Path, name: &str) -> Option<PathBuf> {
    let bin_dir = root.join("bin");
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

pub fn detect_renderman_for_settings(settings: &UserSettings) -> RenderManInstall {
    let configured = settings.resolve_env(&settings.env_var_names.renderman);
    detect_renderman(configured.as_deref())
}

pub fn resolve_renderman_tool(settings: &UserSettings) -> Option<ResolvedRenderManTool> {
    let install = detect_renderman_for_settings(settings);
    let oiiotool_env = settings.resolve_env(&settings.env_var_names.oiiotool);
    let maketx_env = settings.resolve_env(&settings.env_var_names.arnold);

    let try_oiiotool = || -> Option<ResolvedRenderManTool> {
        if let Some(ref p) = install.oiiotool {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioTool,
                binary: p.clone(),
                install: install.clone(),
            });
        }
        if let Some(ref p) = oiiotool_env
            && let Some(found) = find_executable(p)
        {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioTool,
                binary: found,
                install: install.clone(),
            });
        }
        for name in ["rmanoiiotool", "oiiotool"] {
            if let Some(found) = find_executable(name) {
                return Some(ResolvedRenderManTool {
                    kind: ResolvedRenderManKind::OiioTool,
                    binary: found,
                    install: install.clone(),
                });
            }
        }
        None
    };

    let try_maketx = || -> Option<ResolvedRenderManTool> {
        if let Some(ref p) = install.maketx {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioMakeTx,
                binary: p.clone(),
                install: install.clone(),
            });
        }
        if let Some(ref p) = maketx_env
            && let Some(found) = find_executable(p)
        {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::OiioMakeTx,
                binary: found,
                install: install.clone(),
            });
        }
        for name in ["rmanmaketx", "maketx"] {
            if let Some(found) = find_executable(name) {
                return Some(ResolvedRenderManTool {
                    kind: ResolvedRenderManKind::OiioMakeTx,
                    binary: found,
                    install: install.clone(),
                });
            }
        }
        None
    };

    let try_txmake = || -> Option<ResolvedRenderManTool> {
        if let Some(ref p) = install.txmake {
            return Some(ResolvedRenderManTool {
                kind: ResolvedRenderManKind::LegacyTxMake,
                binary: p.clone(),
                install: install.clone(),
            });
        }
        find_executable("txmake").map(|p| ResolvedRenderManTool {
            kind: ResolvedRenderManKind::LegacyTxMake,
            binary: p,
            install: install.clone(),
        })
    };

    match settings.renderman.backend {
        RenderManBackend::Auto => try_oiiotool().or_else(try_maketx).or_else(try_txmake),
        RenderManBackend::OiioTool => try_oiiotool(),
        RenderManBackend::OiioMakeTx => try_maketx(),
        RenderManBackend::LegacyTxMake => try_txmake(),
    }
}

pub fn resolve_verify_oiiotool(settings: &UserSettings) -> Option<PathBuf> {
    let install = detect_renderman_for_settings(settings);
    if let Some(p) = install.oiiotool {
        return Some(p);
    }
    if let Some(env_val) = settings.resolve_env(&settings.env_var_names.oiiotool)
        && let Some(found) = find_executable(&env_val)
    {
        return Some(found);
    }
    find_executable("rmanoiiotool").or_else(|| find_executable("oiiotool"))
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
        && let Some(found) = find_in_root_bin(Path::new(&hfs), "imaketx")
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

fn format_oiiotool_compression(codec: &str, dwa_level: f32) -> String {
    if (codec == "dwaa" || codec == "dwab") && dwa_level > 0.0 {
        format!("{codec}:{dwa_level}")
    } else {
        codec.to_string()
    }
}

/// Computes the deterministic output file path for a texture (UDIM-safe + supports custom `output_dir`).
pub fn compute_output_path(
    tex: &ClassifiedTexture,
    options: &ConversionOptions,
    settings: &UserSettings,
) -> PathBuf {
    let out_folder = settings
        .custom_output_dir()
        .unwrap_or_else(|| tex.path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf());
    let raw_stem = tex
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("texture");

    let out_base = if options.rename_to_acescg {
        let stripped = strip_trailing_cs_suffix(raw_stem);
        apply_suffix_udim_safe(&stripped, "_acescg")
    } else if options.add_suffix_selected && !ends_with_cs_suffix(raw_stem) {
        apply_suffix_udim_safe(raw_stem, &format!("_{}", tex.color_space.as_str()))
    } else {
        raw_stem.to_string()
    };

    match options.target {
        TargetFormat::ArnoldTx => out_folder.join(format!("{out_base}.tx")),
        TargetFormat::HoudiniRat => out_folder.join(format!("{out_base}.rat")),
        TargetFormat::RenderManTex => {
            let is_bumprough = options.use_renderman_bumprough
                && (tex.special_maps.is_bump || tex.special_maps.is_normal);
            if is_bumprough {
                out_folder.join(format!("{out_base}.b2r"))
            } else if settings.renderman.keep_source_extension && !tex.extension.is_empty() {
                out_folder.join(format!("{out_base}.{}.tex", tex.extension))
            } else {
                out_folder.join(format!("{out_base}.tex"))
            }
        }
    }
}

fn default_renderman_filter(
    settings: &UserSettings,
    is_bumprough: bool,
    is_env: bool,
) -> String {
    let custom = settings.renderman.filter.trim();
    if !custom.is_empty() {
        return custom.to_string();
    }
    if is_bumprough {
        "box".to_string()
    } else if is_env {
        "gaussian".to_string()
    } else {
        "catmull-rom".to_string()
    }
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

    let output_file = compute_output_path(tex, options, settings);
    let bit_depth = choose_bit_depth(
        &tex.extension,
        tex.color_space,
        tex.special_maps,
        options.hdri_mode,
    );

    let rman_install = detect_renderman_for_settings(settings);
    let ocio_info = resolve_ocio_info(settings, &rman_install);
    let input_str = tex.path.to_string_lossy().to_string();
    let output_str = output_file.to_string_lossy().to_string();

    let mut env_overrides = Vec::new();
    if let Some(ref ocio_path) = ocio_info.path {
        env_overrides.push(("OCIO".to_string(), ocio_path.to_string_lossy().to_string()));
    }
    if let Some(ref rm_root) = rman_install.rmantree {
        env_overrides.push((
            "RMANTREE".to_string(),
            rm_root.to_string_lossy().to_string(),
        ));
    }

    match options.target {
        TargetFormat::HoudiniRat => {
            let program = resolve_houdini_imaketx(settings);
            let mut args = vec![
                "-v".to_string(),
                "--format".to_string(),
                "RAT".to_string(),
            ];

            if let Some((src, dst)) = ocio_info.houdini_conversion_pair(tex.color_space) {
                if ocio_info.is_loaded() {
                    args.extend([
                        "--colormanagement".to_string(),
                        "ocio".to_string(),
                        "--colorconvert".to_string(),
                        src,
                        dst,
                    ]);
                } else {
                    args.extend(["--colormanagement".to_string(), "builtin".to_string()]);
                }
            }

            let input_arg_index = args.len();
            args.push(input_str);
            let output_arg_index = args.len();
            args.push(output_str);

            Ok(ConversionPlan {
                program,
                args,
                input_arg_index,
                output_arg_index,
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
            let is_env = !is_bumprough
                && (options.env_latlong || tex.special_maps.is_hdri)
                && tex.color_space != ColorSpace::Raw;
            let comp = effective_renderman_compression(
                settings,
                options.use_compression,
                tex.special_maps.is_displacement,
            );

            match resolved.kind {
                ResolvedRenderManKind::OiioTool => Ok(build_renderman_oiiotool_plan(
                    resolved.binary,
                    &input_str,
                    &output_str,
                    output_file,
                    tex,
                    bit_depth,
                    comp,
                    is_bumprough,
                    is_env,
                    &ocio_info,
                    settings,
                    env_overrides,
                )),
                ResolvedRenderManKind::OiioMakeTx => Ok(build_renderman_maketx_plan(
                    resolved.binary,
                    &input_str,
                    &output_str,
                    output_file,
                    tex,
                    bit_depth,
                    comp,
                    is_bumprough,
                    is_env,
                    &ocio_info,
                    settings,
                    env_overrides,
                )),
                ResolvedRenderManKind::LegacyTxMake => Ok(build_renderman_txmake_plan(
                    resolved.binary,
                    &input_str,
                    &output_str,
                    output_file,
                    tex,
                    bit_depth,
                    comp,
                    is_bumprough,
                    is_env,
                    &ocio_info,
                    settings,
                    env_overrides,
                )),
            }
        }

        TargetFormat::ArnoldTx => {
            let program = resolve_arnold_maketx(settings);
            let mut args = vec!["-v".to_string(), "-o".to_string()];
            let output_arg_index = args.len();
            args.push(output_str);
            args.extend([
                "-u".to_string(),
                "--format".to_string(),
                "exr".to_string(),
                "-d".to_string(),
                bit_depth.oiio_str().to_string(),
            ]);

            if options.use_compression && !tex.special_maps.is_displacement {
                args.extend(["--compression".to_string(), "dwaa".to_string()]);
            }
            if (options.env_latlong || tex.special_maps.is_hdri)
                && tex.color_space != ColorSpace::Raw
            {
                args.push("--envlatl".to_string());
            }

            args.push("--oiio".to_string());

            if let Some(ref cfg) = ocio_info.path
                && let Some((src, dst)) = ocio_info.conversion_pair(tex.color_space)
            {
                args.extend([
                    "--colorconfig".to_string(),
                    cfg.to_string_lossy().to_string(),
                    "--colorconvert".to_string(),
                    src,
                    dst,
                ]);
            }

            let input_arg_index = args.len();
            args.push(input_str);

            Ok(ConversionPlan {
                program,
                args,
                input_arg_index,
                output_arg_index,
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
    is_bumprough: bool,
    is_env: bool,
    ocio_info: &OcioInfo,
    settings: &UserSettings,
    env_overrides: Vec<(String, String)>,
) -> ConversionPlan {
    let ocio_pair = if !is_bumprough {
        ocio_info.conversion_pair(tex.color_space)
    } else {
        None
    };

    let mut args = Vec::new();
    // Workaround verified on RenderMan 27.3 rmanoiiotool (OIIO 2.4.12):
    // force immediate in-memory read (`-i:now=1`) when no color conversion runs
    // to prevent an integer divide-by-zero crash (0xC0000094) on large HDR/env maps.
    if ocio_pair.is_none() {
        args.push("-i:now=1".to_string());
    }

    let input_arg_index = args.len();
    args.push(input_str.to_string());
    args.push("-v".to_string());

    let depth_str = if is_bumprough {
        "half"
    } else {
        bit_depth.oiio_str()
    };
    args.extend([
        "-d".to_string(),
        depth_str.to_string(),
        "--planarconfig".to_string(),
        "separate".to_string(),
    ]);

    if let Some((src, dst)) = ocio_pair {
        args.extend(["--colorconvert".to_string(), src, dst]);
    }

    if let Some(comp) = compression {
        args.extend([
            "--compression".to_string(),
            format_oiiotool_compression(&comp, settings.renderman.dwa_level),
        ]);
    }

    let wrap_s = settings.renderman.effective_wrap_s();
    let wrap_t = settings.renderman.effective_wrap_t();
    let filter = default_renderman_filter(settings, is_bumprough, is_env);

    let mut modifiers = Vec::new();
    let op_prefix = if is_bumprough {
        let is_normal = tex.special_maps.is_normal;
        let bump_fmt = if is_normal { "normal" } else { "height" };
        // OIIO normalizes the height slope kernel while legacy txmake did not -> 2x scale for height.
        let scale = settings.renderman.bump_scale * if is_normal { 1.0 } else { 2.0 };
        // OIIO's invert polarity is opposite to txmake -> XNOR with invert_u / invert_v.
        let inv_s = i32::from(settings.renderman.bump_invert == settings.renderman.bump_invert_u);
        let inv_t = i32::from(settings.renderman.bump_invert == settings.renderman.bump_invert_v);
        modifiers.push(format!("bumpformat={bump_fmt}"));
        modifiers.push(format!("bumpscale={scale}"));
        modifiers.push(format!("bumpinverts={inv_s}"));
        modifiers.push(format!("bumpinvertt={inv_t}"));
        modifiers.push("slopefilter=centraldiff".to_string());
        "-obump"
    } else if is_env {
        "-oenv"
    } else {
        "-otex"
    };

    modifiers.push("prman_options=1".to_string());
    if settings.renderman.optimize_channels {
        modifiers.push("opaque_detect=1".to_string());
        modifiers.push("constant_color_detect=1".to_string());
        modifiers.push("monochrome_detect=1".to_string());
    }
    modifiers.push("fileformatname=exr".to_string());
    modifiers.push(format!("swrap={wrap_s}"));
    modifiers.push(format!("twrap={wrap_t}"));
    modifiers.push(format!("filter={filter}"));
    if settings.renderman.resize {
        modifiers.push("resize=1".to_string());
    }

    args.push(format!("{op_prefix}:{}", modifiers.join(":")));
    let output_arg_index = args.len();
    args.push(output_str.to_string());

    ConversionPlan {
        program: binary,
        args,
        input_arg_index,
        output_arg_index,
        output_file,
        backend_label: "RenderMan OIIO (oiiotool)".to_string(),
        env_overrides,
    }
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
    is_bumprough: bool,
    is_env: bool,
    ocio_info: &OcioInfo,
    settings: &UserSettings,
    env_overrides: Vec<(String, String)>,
) -> ConversionPlan {
    let depth_str = if is_bumprough {
        "half"
    } else {
        bit_depth.oiio_str()
    };
    let wrap_s = settings.renderman.effective_wrap_s();
    let wrap_t = settings.renderman.effective_wrap_t();
    let filter = default_renderman_filter(settings, is_bumprough, is_env);

    let mut args = vec![
        "-v".to_string(),
        "-u".to_string(),
        "--prman".to_string(),
        "--separate".to_string(),
        "--format".to_string(),
        "exr".to_string(),
        "-d".to_string(),
        depth_str.to_string(),
    ];

    if settings.renderman.optimize_channels {
        args.extend([
            "--opaque-detect".to_string(),
            "--constant-color-detect".to_string(),
            "--monochrome-detect".to_string(),
        ]);
    }
    if let Some(comp) = compression {
        args.extend([
            "--compression".to_string(),
            format_oiiotool_compression(&comp, settings.renderman.dwa_level),
        ]);
    }
    if settings.renderman.resize {
        args.push("--resize".to_string());
    }
    args.extend([
        "--swrap".to_string(),
        wrap_s.to_string(),
        "--twrap".to_string(),
        wrap_t.to_string(),
        "--filter".to_string(),
        filter,
    ]);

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
        if is_env {
            args.push("--envlatl".to_string());
        }
        if let Some(ref cfg) = ocio_info.path
            && let Some((src, dst)) = ocio_info.conversion_pair(tex.color_space)
        {
            args.extend([
                "--colorconfig".to_string(),
                cfg.to_string_lossy().to_string(),
                "--colorconvert".to_string(),
                src,
                dst,
            ]);
        }
    }

    args.push("-o".to_string());
    let output_arg_index = args.len();
    args.push(output_str.to_string());
    let input_arg_index = args.len();
    args.push(input_str.to_string());

    ConversionPlan {
        program: binary,
        args,
        input_arg_index,
        output_arg_index,
        output_file,
        backend_label: "RenderMan OIIO (maketx)".to_string(),
        env_overrides,
    }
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
    is_bumprough: bool,
    is_env: bool,
    ocio_info: &OcioInfo,
    settings: &UserSettings,
    env_overrides: Vec<(String, String)>,
) -> ConversionPlan {
    let wrap_s = settings.renderman.effective_wrap_s();
    let wrap_t = settings.renderman.effective_wrap_t();
    let filter = default_renderman_filter(settings, is_bumprough, is_env);

    let mut args = vec!["-format".to_string(), "openexr".to_string()];

    if let Some(comp) = compression {
        let is_dwa = comp == "dwaa" || comp == "dwab";
        args.extend(["-compression".to_string(), comp]);
        if is_dwa && settings.renderman.dwa_level > 0.0 {
            args.extend([
                "-compressionlevel".to_string(),
                format!("{}", settings.renderman.dwa_level),
            ]);
        }
    }
    match bit_depth {
        BitDepth::Half => args.push("-half".to_string()),
        BitDepth::Float => args.push("-float".to_string()),
        BitDepth::Uint8 => args.push("-byte".to_string()),
        BitDepth::Uint16 => args.push("-short".to_string()),
    }

    args.extend([
        "-resize".to_string(),
        if settings.renderman.resize {
            "round-".to_string()
        } else {
            "none".to_string()
        },
        "-smode".to_string(),
        wrap_s.to_string(),
        "-tmode".to_string(),
        wrap_t.to_string(),
        "-filter".to_string(),
        filter,
        "-mipfilter".to_string(),
        "box".to_string(),
    ]);

    if is_env {
        args.push("-envlatl".to_string());
    }

    if !is_bumprough
        && let Some(ref cfg) = ocio_info.path
        && let Some((src, dst)) = ocio_info.conversion_pair(tex.color_space)
    {
        args.extend([
            "-ocioconfig".to_string(),
            cfg.to_string_lossy().to_string(),
            "-ocioconvert".to_string(),
            src,
            dst,
        ]);
    }

    if is_bumprough {
        args.extend([
            "-bumprough".to_string(),
            format!("{}", settings.renderman.bump_scale),
            i32::from(settings.renderman.bump_invert).to_string(),
            i32::from(tex.special_maps.is_normal).to_string(),
            i32::from(settings.renderman.bump_invert_u).to_string(),
            i32::from(settings.renderman.bump_invert_v).to_string(),
            i32::from(settings.renderman.bump_refit).to_string(),
        ]);
    }

    let input_arg_index = args.len();
    args.push(input_str.to_string());
    let output_arg_index = args.len();
    args.push(output_str.to_string());

    ConversionPlan {
        program: binary,
        args,
        input_arg_index,
        output_arg_index,
        output_file,
        backend_label: "RenderMan Legacy (txmake)".to_string(),
        env_overrides,
    }
}

fn scratch_work_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    #[cfg(unix)]
    let dir = {
        let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        base.join(format!("txc-{user}"))
    };
    #[cfg(not(unix))]
    let dir = base.join("txc");

    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create scratch folder: {e}"))?;
    Ok(dir)
}

fn unique_tag() -> String {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}_{seq}", ts & 0xFFFF_FFFF)
}

/// Generates a temporary copy of `config.ocio` whose `search_path` entries are absolute
/// (workaround for RenderMan 28 beta Linux `rmanoiiotool` resolving relative LUTs against
/// the `config.ocio` file path instead of its parent folder).
fn create_absolute_search_path_ocio(config_path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let _ = config_path;
        return None;
    }
    #[cfg(not(windows))]
    {
        let base = config_path.parent()?;
        let text = fs::read_to_string(config_path).ok()?;
        let mut out_lines = Vec::new();
        let mut patched = false;
        let lines: Vec<&str> = text.lines().collect();
        let mut i = 0;

        while i < lines.len() {
            let line = lines[i];
            if let Some(rest) = line.strip_prefix("search_path:") {
                let raw = rest.trim().trim_matches(['"', '\'']);
                let mut entries: Vec<String> = Vec::new();
                if raw.is_empty() {
                    // YAML list form on subsequent indented `- entry` lines
                    let mut j = i + 1;
                    while j < lines.len() {
                        let sub = lines[j].trim();
                        if let Some(item) = sub.strip_prefix('-') {
                            let val = item.trim().trim_matches(['"', '\'']);
                            if !val.is_empty() {
                                entries.push(val.to_string());
                            }
                            j += 1;
                        } else {
                            break;
                        }
                    }
                    i = j;
                } else {
                    for part in raw.split(':') {
                        let val = part.trim();
                        if !val.is_empty() {
                            entries.push(val.to_string());
                        }
                    }
                    i += 1;
                }

                if !entries.is_empty() {
                    let abs_entries: Vec<String> = entries
                        .into_iter()
                        .map(|e| {
                            if Path::new(&e).is_absolute() || e.contains('$') {
                                e
                            } else {
                                base.join(e).to_string_lossy().to_string()
                            }
                        })
                        .collect();
                    out_lines.push(format!("search_path: {}", abs_entries.join(":")));
                    patched = true;
                    continue;
                }
            }
            out_lines.push(line.to_string());
            i += 1;
        }

        if !patched {
            return None;
        }
        let scratch = scratch_work_dir().ok()?;
        let out_dir = scratch.join(format!("ocio_{}", unique_tag()));
        fs::create_dir_all(&out_dir).ok()?;
        let out_path = out_dir.join("config.ocio");
        fs::write(&out_path, out_lines.join("\n") + "\n").ok()?;
        Some(out_path)
    }
}

/// Inspects a written texture with `(rman)oiiotool --info -v` to verify readability and extract metadata.
pub fn inspect_texture(
    oiiotool: &Path,
    tex_path: &Path,
    env_overrides: &[(String, String)],
) -> Result<TextureInfo, String> {
    let mut cmd = Command::new(oiiotool);
    cmd.args(["--info", "-v"]).arg(tex_path);
    for (k, v) in env_overrides {
        cmd.env(k, v);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run oiiotool --info: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "Output could not be read back by OpenImageIO (exit {:?})",
            output.status.code()
        ));
    }

    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(parse_oiiotool_info(&text))
}

fn parse_oiiotool_info(text: &str) -> TextureInfo {
    let mut info = TextureInfo::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if info.resolution.is_none()
            && trimmed.contains(" channel")
            && let Some((_, rhs)) = trimmed.split_once(':')
        {
            // e.g. "64 x 64, 3 channel, half openexr"
            let parts: Vec<&str> = rhs.split(',').map(str::trim).collect();
            if parts.len() >= 3 {
                let res = parts[0].replace(' ', "");
                if res.contains('x') {
                    info.resolution = Some(res);
                }
                if let Some(ch_str) = parts[1].split_whitespace().next()
                    && let Ok(ch) = ch_str.parse::<usize>()
                {
                    info.channels = Some(ch);
                }
                let mut fmt_iter = parts[2].split_whitespace();
                if let Some(dt) = fmt_iter.next() {
                    info.datatype = Some(dt.to_string());
                }
                if let Some(fmt) = fmt_iter.next() {
                    info.format = Some(fmt.to_string());
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("MIP-map levels:") {
            let count = rest.split_whitespace().count();
            if count > 0 {
                info.mip_levels = Some(count);
            }
        } else if let Some(rest) = trimmed.strip_prefix("tile size:") {
            info.tile = Some(rest.trim().replace(' ', ""));
        } else if let Some(rest) = trimmed.strip_prefix("wrapmodes:") {
            info.wrapmodes = Some(rest.trim().trim_matches('"').to_string());
        }
    }
    info
}

fn run_process_cancellable(
    program: &Path,
    args: &[String],
    env_overrides: &[(String, String)],
    cancel: &CancelToken,
) -> Result<(Option<i32>, String, String), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env_overrides {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch '{}': {e}", program.display()))?;
    let pid = child.id();
    cancel.register_pid(pid);

    let mut stdout_handle = child.stdout.take();
    let mut stderr_handle = child.stderr.take();

    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut out) = stdout_handle {
            let _ = out.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut err) = stderr_handle {
            let _ = err.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let status = child.wait();
    cancel.unregister_pid(pid);

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();

    let status = status.map_err(|e| format!("Failed waiting for '{}': {e}", program.display()))?;
    Ok((status.code(), stdout, stderr))
}

fn atomic_move_into_place(tmp_src: &Path, final_dst: &Path) -> Result<(), String> {
    if let Some(parent) = final_dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create output directory {}: {e}", parent.display()))?;
    }
    if fs::rename(tmp_src, final_dst).is_ok() {
        return Ok(());
    }
    // Cross-filesystem fallback: stage beside destination, then atomic rename
    let stem = final_dst
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("out");
    let ext = final_dst
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("tex");
    let staging = final_dst.with_file_name(format!("{stem}.~txc_{}.{ext}", unique_tag()));
    let res = fs::copy(tmp_src, &staging)
        .and_then(|_| fs::rename(&staging, final_dst))
        .map_err(|e| {
            format!(
                "Could not move {} into {}: {e} (is it open in another app?)",
                tmp_src.display(),
                final_dst.display()
            )
        });
    let _ = fs::remove_file(&staging);
    res
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    ItemStarted {
        path: PathBuf,
    },
    ItemFinished {
        path: PathBuf,
        result: Result<(PathBuf, Option<String>), String>,
    },
    Log(String),
    Progress {
        done: usize,
        total: usize,
    },
    Finished {
        succeeded: usize,
        failed: usize,
        cancelled: bool,
    },
}

pub fn execute_single_texture<F>(
    tex: &ClassifiedTexture,
    options: &ConversionOptions,
    settings: &UserSettings,
    cancel: &CancelToken,
    mut emit_log: F,
) -> Result<(PathBuf, Option<String>), String>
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
    if plan.output_file == tex.path {
        return Err("Refusing to overwrite source image (output path equals input path).".into());
    }
    emit_log(format!("[{}] {}", plan.backend_label, plan.format_command()));

    let scratch = scratch_work_dir()?;
    let out_ext = plan
        .output_file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("tex");
    let tmp_out = scratch.join(format!("out_{}.{out_ext}", unique_tag()));

    // Stage overly long input paths into scratch (protects tools with 260-char path limits)
    let mut staged_input: Option<PathBuf> = None;
    let mut run_args = plan.args.clone();
    if tex.path.to_string_lossy().len() >= 200 {
        let short_in = scratch.join(format!("in_{}.{}", unique_tag(), tex.extension));
        if fs::hard_link(&tex.path, &short_in)
            .or_else(|_| fs::copy(&tex.path, &short_in).map(|_| ()))
            .is_ok()
        {
            run_args[plan.input_arg_index] = short_in.to_string_lossy().to_string();
            staged_input = Some(short_in);
        }
    }
    run_args[plan.output_arg_index] = tmp_out.to_string_lossy().to_string();

    let mut run_env = plan.env_overrides.clone();
    let mut patched_ocio_dir: Option<PathBuf> = None;

    let run_result = (|| -> Result<(PathBuf, Option<String>), String> {
        let (mut code, mut stdout, mut stderr) =
            run_process_cancellable(&plan.program, &run_args, &run_env, cancel)?;

        let combined = format!("{stdout}\n{stderr}");
        if code != Some(0)
            && !cancel.is_cancelled()
            && combined.contains("could not be located")
            && combined.contains("config.ocio/")
            && let Some(ocio_idx) = run_env.iter().position(|(k, _)| k == "OCIO")
            && let Some(fixed_cfg) =
                create_absolute_search_path_ocio(Path::new(&run_env[ocio_idx].1))
        {
            emit_log(format!(
                "Retrying with absolute OCIO search_path ({})...",
                fixed_cfg.display()
            ));
            patched_ocio_dir = fixed_cfg.parent().map(Path::to_path_buf);
            run_env[ocio_idx].1 = fixed_cfg.to_string_lossy().to_string();
            let (c2, o2, e2) =
                run_process_cancellable(&plan.program, &run_args, &run_env, cancel)?;
            code = c2;
            stdout = o2;
            stderr = e2;
        }

        let stdout_trimmed = stdout.trim();
        let stderr_trimmed = stderr.trim();
        if !stdout_trimmed.is_empty() {
            emit_log(format!("output: {stdout_trimmed}"));
        }
        if !stderr_trimmed.is_empty() {
            emit_log(format!("stderr: {stderr_trimmed}"));
        }

        if cancel.is_cancelled() {
            return Err("Cancelled".to_string());
        }
        if code != Some(0) {
            return Err(format!(
                "Conversion failed (exit {code:?}) for {}",
                tex.path.display()
            ));
        }
        let meta = fs::metadata(&tmp_out)
            .map_err(|_| "Converter exited 0 but wrote no output file.".to_string())?;
        if meta.len() == 0 {
            return Err("Converter wrote an empty 0-byte output file.".to_string());
        }

        let mut info_summary = None;
        if settings.verify_outputs
            && options.target != TargetFormat::HoudiniRat
            && let Some(verify_tool) = resolve_verify_oiiotool(settings)
        {
            let info = inspect_texture(&verify_tool, &tmp_out, &run_env)?;
            let summary = info.summary();
            emit_log(format!("Verified: {summary}"));
            info_summary = Some(summary);
        }

        atomic_move_into_place(&tmp_out, &plan.output_file)?;
        emit_log(format!(
            "Converted: {} -> {}",
            tex.path.display(),
            plan.output_file.display()
        ));
        Ok((plan.output_file.clone(), info_summary))
    })();

    // Always clean up scratch temp files
    let _ = fs::remove_file(&tmp_out);
    if let Some(s) = staged_input {
        let _ = fs::remove_file(s);
    }
    if let Some(d) = patched_ocio_dir {
        let _ = fs::remove_dir_all(d);
    }

    run_result
}

/// Runs texture conversions in parallel across `settings.batch_size` worker threads.
pub fn run_batch_conversion<F>(
    textures: Vec<ClassifiedTexture>,
    options: ConversionOptions,
    settings: UserSettings,
    cancel: Arc<CancelToken>,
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
            let cancel = Arc::clone(&cancel);
            let on_event = Arc::clone(&on_event);
            let options = Arc::clone(&options);
            let settings = Arc::clone(&settings);

            scope.spawn(move || {
                loop {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let next_item = {
                        let mut guard = queue.lock().unwrap();
                        guard.pop_front()
                    };
                    let Some(tex) = next_item else {
                        break;
                    };

                    on_event(WorkerEvent::ItemStarted {
                        path: tex.path.clone(),
                    });

                    let res = execute_single_texture(&tex, &options, &settings, &cancel, |msg| {
                        on_event(WorkerEvent::Log(msg));
                    });

                    match &res {
                        Ok(_) => {
                            succeeded.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(err) => {
                            if !cancel.is_cancelled() {
                                on_event(WorkerEvent::Log(format!("ERROR: {err}")));
                                failed.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }

                    on_event(WorkerEvent::ItemFinished {
                        path: tex.path.clone(),
                        result: res,
                    });

                    let completed = done.fetch_add(1, Ordering::Relaxed) + 1;
                    on_event(WorkerEvent::Progress {
                        done: completed,
                        total,
                    });
                }
            });
        }
    });

    on_event(WorkerEvent::Finished {
        succeeded: succeeded.load(Ordering::Relaxed),
        failed: failed.load(Ordering::Relaxed),
        cancelled: cancel.is_cancelled(),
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
            cs_reason: "test".to_string(),
            special_maps,
            extension: ext,
        }
    }

    #[test]
    fn builds_pixar_parity_oiiotool_standard_and_bump_plans() {
        let settings = UserSettings::default();
        let ocio = OcioInfo::default();
        let tex = sample_tex(
            "/assets/brick_albedo.png",
            ColorSpace::SrgbTexture,
            SpecialMaps::default(),
        );
        let plan = build_renderman_oiiotool_plan(
            PathBuf::from("rmanoiiotool"),
            "/assets/brick_albedo.png",
            "/assets/brick_albedo.png.tex",
            PathBuf::from("/assets/brick_albedo.png.tex"),
            &tex,
            BitDepth::Half,
            Some("zip".to_string()),
            false,
            false,
            &ocio,
            &settings,
            vec![],
        );

        assert_eq!(plan.args[0], "-i:now=1");
        assert!(plan.args.contains(&"--planarconfig".to_string()));
        assert!(plan.args.contains(&"separate".to_string()));
        let out_flag = plan.args.iter().find(|a| a.starts_with("-otex:")).unwrap();
        assert!(out_flag.contains("prman_options=1"));
        assert!(out_flag.contains("opaque_detect=1"));
        assert!(out_flag.contains("constant_color_detect=1"));
        assert!(out_flag.contains("monochrome_detect=1"));
        assert!(out_flag.contains("filter=catmull-rom"));
        assert!(out_flag.contains("swrap=periodic:twrap=periodic"));

        let height = sample_tex(
            "/assets/brick_bump.png",
            ColorSpace::Raw,
            SpecialMaps {
                is_bump: true,
                ..Default::default()
            },
        );
        let bump_plan = build_renderman_oiiotool_plan(
            PathBuf::from("rmanoiiotool"),
            "/assets/brick_bump.png",
            "/assets/brick_bump.b2r",
            PathBuf::from("/assets/brick_bump.b2r"),
            &height,
            BitDepth::Half,
            Some("zip".to_string()),
            true,
            false,
            &ocio,
            &settings,
            vec![],
        );
        let bump_flag = bump_plan
            .args
            .iter()
            .find(|a| a.starts_with("-obump:"))
            .unwrap();
        assert!(bump_flag.contains("bumpformat=height"));
        assert!(bump_flag.contains("bumpscale=4"));
        assert!(bump_flag.contains("bumpinverts=1:bumpinvertt=1"));
        assert!(bump_flag.contains("slopefilter=centraldiff"));
        assert!(bump_flag.contains("filter=box"));
    }

    #[test]
    fn builds_renderman_maketx_plan_with_prman_and_bumpslopes() {
        let settings = UserSettings::default();
        let ocio = OcioInfo::default();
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
            true,
            false,
            &ocio,
            &settings,
            vec![],
        );

        assert!(plan.args.contains(&"--prman".to_string()));
        assert!(plan.args.contains(&"--separate".to_string()));
        assert!(plan.args.contains(&"--bumpslopes".to_string()));
        assert!(plan.args.contains(&"--bumpformat".to_string()));
        assert!(plan.args.contains(&"height".to_string()));
    }

    #[test]
    fn builds_legacy_txmake_fallback_plan() {
        let settings = UserSettings::default();
        let ocio = OcioInfo::default();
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
            true,
            false,
            &ocio,
            &settings,
            vec![],
        );

        assert!(plan.args.contains(&"-format".to_string()));
        assert!(plan.args.contains(&"openexr".to_string()));
        assert!(plan.args.contains(&"-bumprough".to_string()));
        assert!(plan.args.contains(&"-mipfilter".to_string()));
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
    fn udim_output_path_preserves_tile_position() {
        let settings = UserSettings::default();
        let tex = sample_tex(
            "/assets/skin_srgb_texture.1001.tif",
            ColorSpace::SrgbTexture,
            SpecialMaps::default(),
        );
        let opts = ConversionOptions {
            target: TargetFormat::ArnoldTx,
            rename_to_acescg: true,
            ..Default::default()
        };
        let out = compute_output_path(&tex, &opts, &settings);
        assert_eq!(out, PathBuf::from("/assets/skin_acescg.1001.tx"));
    }

    #[test]
    fn live_oiio_conversion_and_verification_if_installed() {
        let Ok(oiiotool) = which::which("oiiotool") else {
            return;
        };
        let Ok(_maketx) = which::which("maketx") else {
            return;
        };

        let dir = tempdir().unwrap();
        let src_albedo = dir.path().join("rock_albedo.png");
        let src_normal = dir.path().join("rock_normal.png");

        let status = Command::new(&oiiotool)
            .args(["--pattern", "checker", "64x64", "3", "-d", "uint8", "-o"])
            .arg(&src_albedo)
            .status()
            .unwrap();
        assert!(status.success());
        fs::copy(&src_albedo, &src_normal).unwrap();

        let cancel = CancelToken::new();

        // 1) RenderMan via OIIO oiiotool + verification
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
            let (out, summary) =
                execute_single_texture(item, &opts, &settings, &cancel, |_| {}).unwrap();
            assert!(out.is_file());
            assert!(summary.is_some());
        }
        assert!(dir.path().join("rock_albedo.png.tex").is_file());
        assert!(dir.path().join("rock_normal.b2r").is_file());

        // 2) RenderMan via OIIO maketx (--prman + --bumpslopes)
        settings.renderman.backend = RenderManBackend::OiioMakeTx;
        let (out, _) =
            execute_single_texture(&classified[0], &opts, &settings, &cancel, |_| {}).unwrap();
        assert!(out.is_file());

        // 3) Arnold .tx via maketx
        let arnold_opts = ConversionOptions {
            target: TargetFormat::ArnoldTx,
            use_compression: true,
            ..Default::default()
        };
        let (tx_out, _) =
            execute_single_texture(&classified[0], &arnold_opts, &settings, &cancel, |_| {})
                .unwrap();
        assert!(tx_out.is_file());
        assert_eq!(tx_out.extension().and_then(|e| e.to_str()), Some("tx"));
    }
}
