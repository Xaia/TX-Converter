use crate::settings::UserSettings;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Standard VFX & OpenImageIO-supported source image extensions.
pub const VALID_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "tif", "tiff", "exr", "hdr", "bmp", "gif", "tga", "psd", "webp", "dpx",
    "sgi", "rgb", "iff", "cin", "ppm", "pgm", "pnm", "jp2", "j2k", "dds",
];
pub const SKIP_EXTENSIONS: &[&str] = &["tex", "tx", "txr", "ptx", "ptex", "b2r", "rat", "ies"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColorSpace {
    Acescg,
    Raw,
    SrgbTexture,
    LinSrgb,
}

impl ColorSpace {
    pub const ALL: [Self; 4] = [Self::SrgbTexture, Self::LinSrgb, Self::Raw, Self::Acescg];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Acescg => "acescg",
            Self::Raw => "raw",
            Self::SrgbTexture => "srgb_texture",
            Self::LinSrgb => "lin_srgb",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Acescg => "ACEScg",
            Self::Raw => "Raw / Data",
            Self::SrgbTexture => "sRGB Texture",
            Self::LinSrgb => "Linear sRGB",
        }
    }

    pub fn display_upper(&self) -> &'static str {
        match self {
            Self::Acescg => "ACESCG",
            Self::Raw => "RAW",
            Self::SrgbTexture => "SRGB_TEXTURE",
            Self::LinSrgb => "LIN_SRGB",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitDepth {
    Uint8,
    Uint16,
    Half,
    Float,
}

impl BitDepth {
    pub fn oiio_str(&self) -> &'static str {
        match self {
            Self::Uint8 => "uint8",
            Self::Uint16 => "uint16",
            Self::Half => "half",
            Self::Float => "float",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpecialMaps {
    pub is_displacement: bool,
    pub is_bump: bool,
    pub is_normal: bool,
    pub is_hdri: bool,
}

#[derive(Debug, Clone)]
pub struct ClassifiedTexture {
    pub path: PathBuf,
    pub color_space: ColorSpace,
    pub cs_reason: String,
    pub special_maps: SpecialMaps,
    pub extension: String,
}

/// Splits camelCase (`BaseColor` -> `base_color`), lowercases, and tokenizes by non-alphanumeric separators.
fn tokenize_stem(stem: &str) -> Vec<String> {
    let mut normalized = String::with_capacity(stem.len() + 8);
    let chars: Vec<char> = stem.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        if i > 0 {
            let prev = chars[i - 1];
            let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if ((prev.is_ascii_lowercase() || prev.is_ascii_digit()) && c.is_ascii_uppercase())
                || (prev.is_ascii_uppercase() && c.is_ascii_uppercase() && next_is_lower)
            {
                normalized.push('_');
            }
        }
        normalized.push(c.to_ascii_lowercase());
    }

    let mut raw_tokens: Vec<String> = normalized
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        // Ignore 4-digit UDIM tile numbers (1001..9999) when classifying map type
        .filter(|t| !(t.len() == 4 && t.chars().all(|ch| ch.is_ascii_digit())))
        .map(ToString::to_string)
        .collect();

    // Merge common two-word VFX map names (`base` + `color`, `ambient` + `occlusion`, etc.)
    let mut merged = Vec::with_capacity(raw_tokens.len());
    let mut i = 0;
    while i < raw_tokens.len() {
        if i + 1 < raw_tokens.len() {
            let pair = (raw_tokens[i].as_str(), raw_tokens[i + 1].as_str());
            match pair {
                ("base", "color") | ("base", "colour") => {
                    merged.push("basecolor".to_string());
                    i += 2;
                    continue;
                }
                ("ambient", "occlusion") => {
                    merged.push("ao".to_string());
                    i += 2;
                    continue;
                }
                ("sheen", "color") | ("sheen", "colour") => {
                    merged.push("sheen_color".to_string());
                    i += 2;
                    continue;
                }
                ("subsurface", "color") | ("subsurface", "colour") | ("sss", "color") => {
                    merged.push("sss_color".to_string());
                    i += 2;
                    continue;
                }
                ("world", "normal") => {
                    merged.push("world_normal".to_string());
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        merged.push(std::mem::take(&mut raw_tokens[i]));
        i += 1;
    }
    merged
}

const COLOR_TOKENS: &[&str] = &[
    "albedo",
    "basecolor",
    "basecolour",
    "basecol",
    "diffuse",
    "diff",
    "color",
    "colour",
    "col",
    "tint",
    "sheen_color",
    "sss_color",
    "emissive",
    "emit",
];

const DATA_TOKENS: &[&str] = &[
    "raw",
    "data",
    "depth",
    "disp",
    "displacement",
    "zdisp",
    "normal",
    "nrm",
    "norm",
    "nor",
    "n",
    "mask",
    "rough",
    "roughness",
    "roughnes",
    "r",
    "gloss",
    "glossiness",
    "metal",
    "metallic",
    "metalness",
    "metalnes",
    "spec",
    "specular",
    "specularity",
    "specs",
    "spcr",
    "refl",
    "reflection",
    "ao",
    "occlusion",
    "cavity",
    "curvature",
    "bump",
    "bmp",
    "height",
    "hight",
    "opacity",
    "alpha",
    "id",
    "matid",
    "translucency",
    "transmission",
    "thickness",
    "aniso",
    "anisotropy",
    "direction",
    "flow",
    "vector",
    "vd",
    "scalar",
    "weight",
    "presence",
    "cutout",
    "matte",
    "holdout",
    "ior",
    "coat",
    "sss",
    "scatter",
    "bw",
    "position",
    "world_normal",
    "emm",
    "emission",
];

const HDRI_TOKENS: &[&str] = &[
    "hdri",
    "hdr",
    "sky",
    "skydome",
    "env",
    "environment",
    "envmap",
    "dome",
    "panorama",
    "pano",
    "latlong",
    "equirect",
    "ibl",
];

/// Explicit OCIO/color-space hints written into the filename (checked on full stem).
fn explicit_colorspace_hint(base_lower: &str, tokens: &[String]) -> Option<ColorSpace> {
    if base_lower.contains("aces - acescg")
        || tokens.iter().any(|t| t == "acescg" || t == "ap1")
    {
        return Some(ColorSpace::Acescg);
    }
    if base_lower.contains("utility - raw")
        || tokens.iter().any(|t| t == "raw" || t == "ncf")
    {
        return Some(ColorSpace::Raw);
    }
    if base_lower.contains("utility - srgb - texture")
        || base_lower.contains("srgb - texture")
        || base_lower.contains("srgb_texture")
        || tokens
            .iter()
            .any(|t| t == "srgbtex" || t == "srgb_tx" || t == "srgbtx")
    {
        return Some(ColorSpace::SrgbTexture);
    }
    if base_lower.contains("utility - linear - srgb")
        || base_lower.contains("linear rec.709")
        || base_lower.contains("lin_srgb")
        || base_lower.contains("linear_srgb")
        || base_lower.contains("srgb_linear")
        || base_lower.contains("srgblin")
        || base_lower.contains("lin_rec709")
    {
        return Some(ColorSpace::LinSrgb);
    }
    None
}

pub fn detect_special_maps(base_name: &str, extension_no_dot: &str) -> SpecialMaps {
    let tokens = tokenize_stem(base_name);
    let is_displacement = tokens
        .iter()
        .any(|t| matches!(t.as_str(), "disp" | "displacement" | "zdisp"));
    let is_bump = tokens
        .iter()
        .any(|t| matches!(t.as_str(), "bump" | "bmp" | "height" | "hight"));
    let is_normal = tokens
        .iter()
        .any(|t| matches!(t.as_str(), "normal" | "nrm" | "norm" | "nor"));
    let is_hdri = extension_no_dot.eq_ignore_ascii_case("hdr")
        || tokens.iter().any(|t| HDRI_TOKENS.contains(&t.as_str()));

    SpecialMaps {
        is_displacement,
        is_bump,
        is_normal,
        is_hdri,
    }
}

pub fn choose_bit_depth(
    extension_no_dot: &str,
    color_space: ColorSpace,
    special_maps: SpecialMaps,
    hdri_mode: bool,
) -> BitDepth {
    if special_maps.is_displacement {
        return BitDepth::Float;
    }
    if (hdri_mode || special_maps.is_hdri) && color_space != ColorSpace::Raw {
        return BitDepth::Float;
    }
    match extension_no_dot {
        "jpg" | "jpeg" | "gif" | "bmp" | "webp" => BitDepth::Uint8,
        "png" | "tif" | "tiff" | "exr" | "tga" | "psd" => BitDepth::Half,
        "hdr" => BitDepth::Float,
        _ => BitDepth::Uint16,
    }
}

pub fn determine_color_space_with_reason(
    path: &Path,
    tif_srgb: bool,
    settings: &UserSettings,
) -> (ColorSpace, String) {
    let base_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let base_lower = base_name.to_ascii_lowercase();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let tokens = tokenize_stem(base_name);
    let is_float_ext = matches!(ext.as_str(), "exr" | "hdr" | "pfm");

    let matches_user = |primary: &str, customs: &[String]| -> Option<String> {
        let p = primary.trim().to_ascii_lowercase();
        if !p.is_empty() && base_lower.contains(&p) {
            return Some(format!("pattern '{p}'"));
        }
        for c in customs {
            let ct = c.trim().to_ascii_lowercase();
            if !ct.is_empty() && base_lower.contains(&ct) {
                return Some(format!("custom pattern '{ct}'"));
            }
        }
        None
    };

    // 1) User-configured suffix / custom patterns always win
    if let Some(why) = matches_user(&settings.patterns.acescg, &settings.custom_patterns.acescg) {
        return (ColorSpace::Acescg, why);
    }
    if let Some(why) = matches_user(&settings.patterns.raw, &settings.custom_patterns.raw) {
        return (ColorSpace::Raw, why);
    }
    if let Some(why) = matches_user(
        &settings.patterns.srgb_texture,
        &settings.custom_patterns.srgb_texture,
    ) {
        return (ColorSpace::SrgbTexture, why);
    }
    if let Some(why) = matches_user(
        &settings.patterns.lin_srgb,
        &settings.custom_patterns.lin_srgb,
    ) {
        return (ColorSpace::LinSrgb, why);
    }

    // 2) Explicit OCIO / color-space name hints in filename
    if let Some(cs) = explicit_colorspace_hint(&base_lower, &tokens) {
        return (cs, "color space named in filename".to_string());
    }

    // 3) Smart last-token map-type detection (handles camelCase + e.g. `MetalDoor_Albedo.png`)
    let mut last_match: Option<(ColorSpace, String)> = None;
    for tok in &tokens {
        let t = tok.as_str();
        if COLOR_TOKENS.contains(&t) {
            let cs = if is_float_ext || (matches!(ext.as_str(), "tif" | "tiff") && !tif_srgb) {
                ColorSpace::LinSrgb
            } else {
                ColorSpace::SrgbTexture
            };
            last_match = Some((cs, format!("color map ('{t}')")));
        } else if HDRI_TOKENS.contains(&t) {
            let cs = if is_float_ext {
                ColorSpace::LinSrgb
            } else {
                ColorSpace::SrgbTexture
            };
            last_match = Some((cs, format!("HDRI/env ('{t}')")));
        } else if DATA_TOKENS.contains(&t) {
            last_match = Some((ColorSpace::Raw, format!("data map ('{t}')")));
        }
    }
    if let Some(found) = last_match {
        return found;
    }

    // 4) Extension-based defaults
    if is_float_ext {
        return (ColorSpace::LinSrgb, format!(".{ext} linear default"));
    }
    if ext == "tif" || ext == "tiff" {
        return if tif_srgb {
            (ColorSpace::SrgbTexture, "TIF sRGB setting".to_string())
        } else {
            (ColorSpace::LinSrgb, "TIF linear setting".to_string())
        };
    }

    (ColorSpace::SrgbTexture, "default sRGB texture".to_string())
}

pub fn determine_color_space(path: &Path, tif_srgb: bool, settings: &UserSettings) -> ColorSpace {
    determine_color_space_with_reason(path, tif_srgb, settings).0
}

pub fn is_valid_texture_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str())
        && (name.contains(".~txc") || name.contains(".~rmtc"))
    {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext_lower = ext.to_ascii_lowercase();
    if SKIP_EXTENSIONS.contains(&ext_lower.as_str()) {
        return false;
    }
    VALID_EXTENSIONS.contains(&ext_lower.as_str())
}

pub fn is_valid_image_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext_lower = ext.to_ascii_lowercase();
    !SKIP_EXTENSIONS.contains(&ext_lower.as_str())
        && VALID_EXTENSIONS.contains(&ext_lower.as_str())
}

pub fn gather_textures(folder: &Path, recurse: bool) -> Vec<PathBuf> {
    if !folder.is_dir() {
        return Vec::new();
    }
    let max_depth = if recurse { usize::MAX } else { 1 };
    let mut results: Vec<PathBuf> = WalkDir::new(folder)
        .max_depth(max_depth)
        .into_iter()
        .filter_map(Result::ok)
        .map(|e| e.into_path())
        .filter(|p| is_valid_texture_file(p))
        .collect();
    results.sort();
    results
}

pub fn classify_textures(
    paths: &[PathBuf],
    tif_srgb: bool,
    settings: &UserSettings,
) -> Vec<ClassifiedTexture> {
    paths
        .iter()
        .filter_map(|p| {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if SKIP_EXTENSIONS.contains(&ext.as_str()) {
                return None;
            }
            let base = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            let (cs, cs_reason) = determine_color_space_with_reason(p, tif_srgb, settings);
            let special_maps = detect_special_maps(base, &ext);
            Some(ClassifiedTexture {
                path: p.clone(),
                color_space: cs,
                cs_reason,
                special_maps,
                extension: ext,
            })
        })
        .collect()
}

/// Group classified textures by ColorSpace -> `.EXT` -> file list for preview display.
pub fn format_grouped_preview(classified: &[ClassifiedTexture]) -> String {
    let mut groups: BTreeMap<ColorSpace, BTreeMap<String, Vec<&Path>>> = BTreeMap::new();
    for item in classified {
        groups
            .entry(item.color_space)
            .or_default()
            .entry(format!(".{}", item.extension.to_ascii_uppercase()))
            .or_default()
            .push(item.path.as_path());
    }

    let mut out = String::new();
    for (cs, by_ext) in &groups {
        out.push_str(&format!("{}\n", cs.display_upper()));
        for (ext, files) in by_ext {
            out.push_str(&format!("  {}:\n", ext));
            for f in files {
                let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                out.push_str(&format!("    - {}\n", name));
            }
            out.push('\n');
        }
    }
    out.push_str(&format!("Total Textures to Convert: {}", classified.len()));
    out
}

/// Splits a stem into `(prefix_without_udim, optional_udim_suffix)` so UDIM tiles
/// stay at the end: `"skin.1001"` -> `("skin", Some(".1001"))`, `"skin_1001"` -> `("skin", Some("_1001"))`.
pub fn split_trailing_udim(stem: &str) -> (&str, Option<&str>) {
    if stem.len() > 5 {
        let split_idx = stem.len() - 5;
        if stem.is_char_boundary(split_idx) {
            let tail = &stem[split_idx..];
            let sep = tail.as_bytes()[0];
            let digits = &tail[1..];
            if (sep == b'.' || sep == b'_')
                && digits.len() == 4
                && digits.as_bytes()[0] != b'0'
                && digits.bytes().all(|b| b.is_ascii_digit())
            {
                return (&stem[..split_idx], Some(tail));
            }
        }
    }
    (stem, None)
}

/// Insert a color-space suffix into a stem while keeping any trailing UDIM tile at the end.
pub fn apply_suffix_udim_safe(stem: &str, suffix: &str) -> String {
    if suffix.is_empty() {
        return stem.to_string();
    }
    let (head, udim) = split_trailing_udim(stem);
    match udim {
        Some(tile) => format!("{head}{suffix}{tile}"),
        None => format!("{stem}{suffix}"),
    }
}

/// Strip a trailing built-in color space suffix (case-insensitive) from a file stem,
/// preserving any trailing UDIM tile (`.1001` / `_1001`).
pub fn strip_trailing_cs_suffix(stem: &str) -> String {
    let (head, udim) = split_trailing_udim(stem);
    let lower = head.to_ascii_lowercase();
    let stripped = ["_srgb_texture", "_lin_srgb", "_acescg", "_raw"]
        .iter()
        .find_map(|suffix| {
            if lower.ends_with(suffix) {
                Some(&head[..head.len() - suffix.len()])
            } else {
                None
            }
        })
        .unwrap_or(head);

    match udim {
        Some(tile) => format!("{stripped}{tile}"),
        None => stripped.to_string(),
    }
}

pub fn has_any_cs_suffix(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    ["_raw", "_srgb_texture", "_lin_srgb", "_acescg"]
        .iter()
        .any(|suf| lower.contains(suf))
}

pub fn ends_with_cs_suffix(stem: &str) -> bool {
    let (head, _) = split_trailing_udim(stem);
    let lower = head.to_ascii_lowercase();
    ["_raw", "_srgb_texture", "_lin_srgb", "_acescg"]
        .iter()
        .any(|suf| lower.ends_with(suf))
}

#[derive(Debug, Default)]
pub struct RenameReport {
    pub renamed: Vec<(PathBuf, PathBuf)>,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub updated_paths: Vec<PathBuf>,
}

/// Adds missing `_<color_space>` suffix to source texture files on disk (UDIM-safe).
pub fn add_missing_suffixes(
    paths: &[PathBuf],
    tif_srgb: bool,
    settings: &UserSettings,
) -> RenameReport {
    let mut report = RenameReport::default();

    for path in paths {
        if !is_valid_texture_file(path) {
            report.skipped += 1;
            report.updated_paths.push(path.clone());
            continue;
        }

        let cs = determine_color_space(path, tif_srgb, settings);
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();

        if has_any_cs_suffix(stem) {
            report.skipped += 1;
            report.updated_paths.push(path.clone());
            continue;
        }

        let new_stem = apply_suffix_udim_safe(stem, &format!("_{}", cs.as_str()));
        let new_name = format!("{new_stem}.{ext}");
        let new_path = path.with_file_name(new_name);
        match fs::rename(path, &new_path) {
            Ok(()) => {
                report.renamed.push((path.clone(), new_path.clone()));
                report.updated_paths.push(new_path);
            }
            Err(e) => {
                report
                    .errors
                    .push(format!("Error renaming {}: {}", path.display(), e));
                report.updated_paths.push(path.clone());
            }
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_and_camelcase_vfx_textures() {
        let settings = UserSettings::default();
        assert_eq!(
            determine_color_space(Path::new("hero_albedo.png"), true, &settings),
            ColorSpace::SrgbTexture
        );
        assert_eq!(
            determine_color_space(Path::new("MetalDoor_BaseColor.1001.png"), true, &settings),
            ColorSpace::SrgbTexture
        );
        assert_eq!(
            determine_color_space(Path::new("BrickColor_Roughness.1001.png"), true, &settings),
            ColorSpace::Raw
        );
        assert_eq!(
            determine_color_space(Path::new("hero_N_1001.exr"), true, &settings),
            ColorSpace::Raw
        );
        assert_eq!(
            determine_color_space(Path::new("hero_basecolor.exr"), true, &settings),
            ColorSpace::LinSrgb
        );
        assert_eq!(
            determine_color_space(Path::new("studio_skydome.hdr"), true, &settings),
            ColorSpace::LinSrgb
        );
        assert_eq!(
            determine_color_space(Path::new("hero_diffuse_acescg.exr"), true, &settings),
            ColorSpace::Acescg
        );
        assert_eq!(
            determine_color_space(Path::new("hero_color.tif"), true, &settings),
            ColorSpace::SrgbTexture
        );
        assert_eq!(
            determine_color_space(Path::new("hero_color.tif"), false, &settings),
            ColorSpace::LinSrgb
        );
    }

    #[test]
    fn udim_safe_suffix_insertion_and_stripping() {
        assert_eq!(
            apply_suffix_udim_safe("skin.1001", "_acescg"),
            "skin_acescg.1001"
        );
        assert_eq!(
            strip_trailing_cs_suffix("skin_srgb_texture.1001"),
            "skin.1001"
        );
        assert_eq!(strip_trailing_cs_suffix("wood_SRGB_TEXTURE"), "wood");
        assert!(ends_with_cs_suffix("skin_raw.1001"));
    }

    #[test]
    fn custom_patterns_override_defaults() {
        let mut settings = UserSettings::default();
        settings.custom_patterns.raw.push("data_map".to_string());
        assert_eq!(
            determine_color_space(Path::new("brick_data_map.png"), true, &settings),
            ColorSpace::Raw
        );
    }

    #[test]
    fn detects_special_maps_and_bit_depths() {
        let disp = detect_special_maps("rock_disp_1001", "png");
        assert!(disp.is_displacement);
        assert_eq!(
            choose_bit_depth("png", ColorSpace::Raw, disp, false),
            BitDepth::Float
        );

        let nrm = detect_special_maps("rock_norm_1001", "png");
        assert!(nrm.is_normal);
        assert!(detect_special_maps("rock_normal_1001", "png").is_normal);
        assert!(!detect_special_maps("rock_norma", "png").is_normal);

        let none = SpecialMaps::default();
        assert_eq!(
            choose_bit_depth("jpg", ColorSpace::SrgbTexture, none, false),
            BitDepth::Uint8
        );
        assert_eq!(
            choose_bit_depth("exr", ColorSpace::LinSrgb, none, true),
            BitDepth::Float
        );
        assert_eq!(
            choose_bit_depth("exr", ColorSpace::Raw, none, true),
            BitDepth::Half
        );
    }
}
