use crate::settings::UserSettings;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const VALID_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "tif", "tiff", "exr", "bmp", "gif"];
pub const SKIP_EXTENSIONS: &[&str] = &["tex", "tx", "b2r", "rat"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColorSpace {
    Acescg,
    Raw,
    SrgbTexture,
    LinSrgb,
}

impl ColorSpace {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Acescg => "acescg",
            Self::Raw => "raw",
            Self::SrgbTexture => "srgb_texture",
            Self::LinSrgb => "lin_srgb",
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
}

#[derive(Debug, Clone)]
pub struct ClassifiedTexture {
    pub path: PathBuf,
    pub color_space: ColorSpace,
    pub special_maps: SpecialMaps,
    pub extension: String,
}

/// Checks if `haystack` (lowercase) contains `token` NOT immediately followed by an ASCII letter.
fn contains_token_not_followed_by_alpha(haystack: &str, token: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(token) {
        let abs_pos = start + pos;
        let next_idx = abs_pos + token.len();
        if next_idx >= bytes.len() || !bytes[next_idx].is_ascii_alphabetic() {
            return true;
        }
        start = abs_pos + 1;
    }
    false
}

/// Matches the original Python `RAW_DATA_PATTERN` regex semantics accurately without backtracking.
fn matches_raw_data_pattern(base_lower: &str) -> bool {
    const LITERAL_SUBSTRINGS: &[&str] = &[
        "_depth",
        "_disp",
        "_displacement",
        "_zdisp",
        "_normal",
        "_nrm",
        "_norm",
        "_mask",
        "_rough",
        "_metal",
        "_gloss",
        "_spec",
        "_ao",
        "_cavity",
        "_bump",
        "_height",
        "_opacity",
        "_roughness",
        "_roughnes",
        "_specularity",
        "_specs",
        "_metalness",
        "_metalnes",
        "spcr",
        "bmp",
        "bump",
        "hight",
        "disp",
        "rough",
        "emm",
        "emission",
        "spec",
        "norm",
        "normal",
    ];

    if LITERAL_SUBSTRINGS.iter().any(|s| base_lower.contains(s)) {
        return true;
    }

    contains_token_not_followed_by_alpha(base_lower, "_n")
        || contains_token_not_followed_by_alpha(base_lower, "_r")
}

pub fn detect_special_maps(base_name: &str) -> SpecialMaps {
    let lower = base_name.to_ascii_lowercase();
    let is_displacement =
        lower.contains("_disp") || lower.contains("_displacement") || lower.contains("_zdisp");
    let is_bump = lower.contains("_bump") || lower.contains("_height");
    let is_normal = lower.contains("_normal")
        || lower.contains("_nrm")
        || contains_token_not_followed_by_alpha(&lower, "_norm");
    SpecialMaps {
        is_displacement,
        is_bump,
        is_normal,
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
    if hdri_mode && color_space != ColorSpace::Raw {
        return BitDepth::Float;
    }
    match extension_no_dot {
        "jpg" | "jpeg" | "gif" | "bmp" => BitDepth::Uint8,
        "png" | "tif" | "tiff" | "exr" => BitDepth::Half,
        _ => BitDepth::Uint16,
    }
}

pub fn determine_color_space(
    path: &Path,
    tif_srgb: bool,
    settings: &UserSettings,
) -> ColorSpace {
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

    let matches_any = |primary: &str, customs: &[String]| -> bool {
        let p = primary.trim().to_ascii_lowercase();
        if !p.is_empty() && base_lower.contains(&p) {
            return true;
        }
        customs
            .iter()
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty())
            .any(|c| base_lower.contains(&c))
    };

    // 1) acescg
    if matches_any(&settings.patterns.acescg, &settings.custom_patterns.acescg) {
        return ColorSpace::Acescg;
    }
    // 2) raw
    if matches_any(&settings.patterns.raw, &settings.custom_patterns.raw) {
        return ColorSpace::Raw;
    }
    // 3) srgb_texture
    if matches_any(
        &settings.patterns.srgb_texture,
        &settings.custom_patterns.srgb_texture,
    ) {
        return ColorSpace::SrgbTexture;
    }
    // 4) lin_srgb
    if matches_any(
        &settings.patterns.lin_srgb,
        &settings.custom_patterns.lin_srgb,
    ) {
        return ColorSpace::LinSrgb;
    }
    // 5) built-in RAW_DATA_PATTERN
    if matches_raw_data_pattern(&base_lower) {
        return ColorSpace::Raw;
    }
    // 6) .exr => lin_srgb
    if ext == "exr" {
        return ColorSpace::LinSrgb;
    }
    // 7) .tif / .tiff => based on tif_srgb toggle
    if ext == "tif" || ext == "tiff" {
        return if tif_srgb {
            ColorSpace::SrgbTexture
        } else {
            ColorSpace::LinSrgb
        };
    }
    // 8) fallback => srgb_texture
    ColorSpace::SrgbTexture
}

pub fn is_valid_texture_file(path: &Path) -> bool {
    if !path.is_file() {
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
            let cs = determine_color_space(p, tif_srgb, settings);
            let special_maps = detect_special_maps(base);
            Some(ClassifiedTexture {
                path: p.clone(),
                color_space: cs,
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
                let name = f
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                out.push_str(&format!("    - {}\n", name));
            }
            out.push('\n');
        }
    }
    out.push_str(&format!("Total Textures to Convert: {}", classified.len()));
    out
}

/// Strip a trailing built-in color space suffix (case-insensitive) from a file stem.
pub fn strip_trailing_cs_suffix(stem: &str) -> &str {
    let lower = stem.to_ascii_lowercase();
    for suffix in ["_srgb_texture", "_lin_srgb", "_acescg", "_raw"] {
        if lower.ends_with(suffix) {
            return &stem[..stem.len() - suffix.len()];
        }
    }
    stem
}

pub fn has_any_cs_suffix(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    ["_raw", "_srgb_texture", "_lin_srgb", "_acescg"]
        .iter()
        .any(|suf| lower.contains(suf))
}

pub fn ends_with_cs_suffix(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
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

/// Adds missing `_<color_space>` suffix to source texture files on disk.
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

        let new_name = format!("{}_{}.{}", stem, cs.as_str(), ext);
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
    fn classifies_common_vfx_textures() {
        let settings = UserSettings::default();
        assert_eq!(
            determine_color_space(Path::new("hero_albedo.png"), true, &settings),
            ColorSpace::SrgbTexture
        );
        assert_eq!(
            determine_color_space(Path::new("hero_roughness.exr"), true, &settings),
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
        let disp = detect_special_maps("rock_disp_1001");
        assert!(disp.is_displacement);
        assert_eq!(
            choose_bit_depth("png", ColorSpace::Raw, disp, false),
            BitDepth::Float
        );

        let nrm = detect_special_maps("rock_norm_1001");
        assert!(nrm.is_normal);
        assert!(detect_special_maps("rock_normal_1001").is_normal);
        assert!(!detect_special_maps("rock_norma").is_normal);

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

    #[test]
    fn strips_trailing_suffix_case_insensitive() {
        assert_eq!(strip_trailing_cs_suffix("wood_SRGB_TEXTURE"), "wood");
        assert_eq!(strip_trailing_cs_suffix("metal_Raw"), "metal");
        assert_eq!(strip_trailing_cs_suffix("plain_albedo"), "plain_albedo");
    }
}
