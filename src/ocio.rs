use crate::classifier::ColorSpace;
use crate::renderman::RenderManInstall;
use crate::settings::UserSettings;
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcesVersion {
    V2_0,
    V1_3,
    V1_0_3,
    #[default]
    Unknown,
}

impl AcesVersion {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::V2_0 => "2.0",
            Self::V1_3 => "1.3+",
            Self::V1_0_3 => "1.0.3",
            Self::Unknown => "unknown",
        }
    }
}

/// Parsed OCIO configuration metadata (roles, colorspaces, aliases, data spaces,
/// plus optional RenderMan `rman_color_config_<NAME>.json` overrides).
#[derive(Debug, Clone, Default)]
pub struct OcioInfo {
    pub path: Option<PathBuf>,
    pub name: String,
    pub source: String,
    pub aces_version: AcesVersion,
    pub roles: BTreeMap<String, String>,
    pub colorspaces: BTreeMap<String, String>, // name or alias -> canonical name
    pub data_spaces: HashSet<String>,
    pub rman_aliases: BTreeMap<String, String>,
}

const SRGB_TEXTURE_CANDIDATES: &[&str] = &[
    "srgb_texture",
    "sRGB - Texture",
    "Utility - sRGB - Texture",
    "srgb_tx",
    "sRGB Encoded Rec.709 (sRGB)",
    "sRGB",
    "srgb",
];

const LIN_SRGB_CANDIDATES: &[&str] = &[
    "srgb_linear",
    "Linear Rec.709 (sRGB)",
    "lin_rec709_srgb",
    "Utility - Linear - sRGB",
    "lin_srgb",
    "lin_rec709",
    "linear",
];

const DATA_CANDIDATES: &[&str] = &["data", "Raw", "raw", "Utility - Raw"];

impl OcioInfo {
    pub fn is_loaded(&self) -> bool {
        self.path.is_some()
    }

    pub fn resolve_canonical(&self, name: &str) -> Option<&str> {
        if let Some(role_target) = self.roles.get(name) {
            return self
                .colorspaces
                .get(role_target)
                .map(String::as_str)
                .or(Some(role_target.as_str()));
        }
        self.colorspaces.get(name).map(String::as_str)
    }

    /// Target rendering role (`rendering` if defined, else `scene_linear`, else fallback ACEScg).
    pub fn target_role_or_space(&self) -> String {
        if self.roles.contains_key("rendering") {
            return "rendering".to_string();
        }
        if self.roles.contains_key("scene_linear") {
            return "scene_linear".to_string();
        }
        for cand in ["ACEScg", "ACES - ACEScg"] {
            if self.colorspaces.contains_key(cand) {
                return cand.to_string();
            }
        }
        match self.aces_version {
            AcesVersion::V1_3 | AcesVersion::V2_0 => "ACEScg".to_string(),
            AcesVersion::V1_0_3 | AcesVersion::Unknown => "ACES - ACEScg".to_string(),
        }
    }

    pub fn target_canonical_name(&self) -> String {
        let role = self.target_role_or_space();
        self.resolve_canonical(&role)
            .map(ToString::to_string)
            .unwrap_or(role)
    }

    /// Find the verified OCIO source name present in this config for a logical `ColorSpace`.
    pub fn resolve_source_name(&self, cs: ColorSpace) -> Option<String> {
        let candidates: &[&str] = match cs {
            ColorSpace::SrgbTexture => SRGB_TEXTURE_CANDIDATES,
            ColorSpace::LinSrgb => LIN_SRGB_CANDIDATES,
            ColorSpace::Raw => DATA_CANDIDATES,
            ColorSpace::Acescg => return Some(self.target_role_or_space()),
        };

        for cand in candidates {
            if self.resolve_canonical(cand).is_some() {
                return Some((*cand).to_string());
            }
        }
        None
    }

    /// Returns `(source, target)` conversion pair for Arnold / RenderMan OIIO / txmake,
    /// using verified names from the parsed `config.ocio` when available, or ACES version fallback.
    pub fn conversion_pair(&self, cs: ColorSpace) -> Option<(String, String)> {
        if matches!(cs, ColorSpace::Raw | ColorSpace::Acescg) {
            return None;
        }
        if !self.is_loaded() {
            return None;
        }

        if let Some(src) = self.resolve_source_name(cs) {
            let target = self.target_role_or_space();
            let src_canon = self.resolve_canonical(&src).unwrap_or(&src);
            let dst_canon = self.resolve_canonical(&target).unwrap_or(&target);
            if src_canon == dst_canon || self.data_spaces.contains(src_canon) {
                return None;
            }
            return Some((src, target));
        }

        // Fallback if config couldn't be parsed structurally
        ocio_conversion_pair(cs, self.aces_version)
            .map(|(s, d)| (s.to_string(), d.to_string()))
    }

    /// Returns `(source, target)` conversion pair for Houdini `imaketx`.
    pub fn houdini_conversion_pair(&self, cs: ColorSpace) -> Option<(String, String)> {
        if matches!(cs, ColorSpace::Raw | ColorSpace::Acescg) {
            return None;
        }
        if self.is_loaded()
            && let Some(src) = self.resolve_source_name(cs)
        {
            return Some((src, self.target_canonical_name()));
        }
        houdini_ocio_conversion_pair(cs, self.aces_version)
            .map(|(s, d)| (s.to_string(), d.to_string()))
    }
}

/// Choose OCIO config using RenderMan's precedence:
/// 1) Explicit `ocio_config_override` in Settings
/// 2) `$OCIO` (or configured env var / override)
/// 3) Bundled RenderMan `$RMANTREE/lib/ocio/ACES-1.2` or `ACES-1.3`
pub fn resolve_ocio_info(settings: &UserSettings, rman: &RenderManInstall) -> OcioInfo {
    let chosen: Option<(PathBuf, &str)> = if !settings.ocio_config_override.trim().is_empty() {
        Some((
            PathBuf::from(settings.ocio_config_override.trim()),
            "settings",
        ))
    } else if let Some(env_val) = settings.resolve_env(&settings.env_var_names.ocio) {
        Some((PathBuf::from(env_val), "$OCIO"))
    } else {
        rman.default_ocio_config()
            .map(|p| (p.to_path_buf(), "RenderMan bundled default"))
    };

    let Some((path, source)) = chosen else {
        return OcioInfo::default();
    };

    load_ocio_config(&path, rman.rmantree.as_deref(), source)
}

pub fn load_ocio_config(path: &Path, rmantree: Option<&Path>, source: &str) -> OcioInfo {
    let mut info = OcioInfo {
        path: if path.is_file() {
            Some(path.to_path_buf())
        } else {
            None
        },
        name: path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string(),
        source: source.to_string(),
        aces_version: detect_aces_version(path.to_str()),
        ..Default::default()
    };

    if !path.is_file() {
        return info;
    }

    if let Ok(text) = fs::read_to_string(path) {
        parse_ocio_text(&text, &mut info);
    }

    load_rman_color_json(rmantree, &mut info);
    info
}

fn unquote(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    trimmed.to_string()
}

fn parse_ocio_text(text: &str, info: &mut OcioInfo) {
    let mut in_roles = false;
    let mut in_colorspace_block = false;
    let mut current_name: Option<String> = None;

    for raw_line in text.lines() {
        let line_no_comment = raw_line.split('#').next().unwrap_or("");
        let trimmed = line_no_comment.trim();
        let is_top_level =
            !raw_line.starts_with(' ') && !raw_line.starts_with('\t') && !trimmed.is_empty();

        if is_top_level {
            in_roles = trimmed == "roles:";
            in_colorspace_block = false;
            current_name = None;
            continue;
        }

        if in_roles && !trimmed.is_empty() {
            if let Some((k, v)) = trimmed.split_once(':') {
                let role = k.trim();
                let target = unquote(v);
                if !role.is_empty() && !target.is_empty() {
                    info.roles.insert(role.to_string(), target);
                }
            }
            continue;
        }

        if trimmed.starts_with("- !<ColorSpace>") || trimmed.starts_with("- !<NamedTransform>") {
            in_colorspace_block = true;
            current_name = None;
            continue;
        }

        if in_colorspace_block {
            if let Some(rest) = trimmed.strip_prefix("name:") {
                let name = unquote(rest);
                if !name.is_empty() {
                    info.colorspaces.insert(name.clone(), name.clone());
                    current_name = Some(name);
                }
            } else if let Some(rest) = trimmed.strip_prefix("aliases:") {
                if let Some(ref canon) = current_name {
                    let inner = rest.trim().trim_start_matches('[').trim_end_matches(']');
                    for alias in inner.split(',') {
                        let a = unquote(alias);
                        if !a.is_empty() {
                            info.colorspaces.insert(a, canon.clone());
                        }
                    }
                }
            } else if let Some(rest) = trimmed.strip_prefix("isdata:")
                && rest.trim().eq_ignore_ascii_case("true")
                && let Some(ref canon) = current_name
            {
                info.data_spaces.insert(canon.clone());
            }
        }
    }
}

fn load_rman_color_json(rmantree: Option<&Path>, info: &mut OcioInfo) {
    if info.name.is_empty() {
        return;
    }
    let mut dirs = Vec::new();
    if let Some(root) = rmantree {
        dirs.push(root.join("etc"));
    }
    if let Ok(extra) = env::var("RMAN_COLOR_CONFIG_DIR") {
        for d in env::split_paths(&extra) {
            if !d.as_os_str().is_empty() {
                dirs.push(d);
            }
        }
    }

    let filename = format!("rman_color_config_{}.json", info.name);
    for dir in dirs {
        let p = dir.join(&filename);
        if let Ok(raw) = fs::read_to_string(&p)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(obj) = val.get("ocio_aliases").and_then(|v| v.as_object())
        {
            info.rman_aliases.clear();
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    info.rman_aliases.insert(k.clone(), s.to_string());
                }
            }
        }
    }
}

/// Reads up to the first 500 lines of an `.ocio` configuration file and detects
/// ACES 2.0 vs ACES 1.3+ vs legacy ACES 1.0.3 naming.
pub fn detect_aces_version(config_path: Option<&str>) -> AcesVersion {
    let Some(path_str) = config_path.filter(|s| !s.trim().is_empty()) else {
        return AcesVersion::Unknown;
    };
    let path = Path::new(path_str);
    let Ok(text) = fs::read_to_string(path) else {
        return AcesVersion::Unknown;
    };

    const V20_MARKERS: &[&str] = &["aces 2.0", "ocio_profile_version: 2.4"];
    const V13_MARKERS: &[&str] = &[
        "ocio_profile_version: 2.2",
        "ocio_profile_version: 2.3",
        "aces 1.3",
        "aces 1.1",
        "aces 1.0 - sdr video",
    ];
    const V10_MARKERS: &[&str] = &[
        "an aces config generated from python",
        "aces - aces2065-1",
        "output - rec.709",
    ];

    for line in text.lines().take(500) {
        let check = line.trim().to_ascii_lowercase();
        if V20_MARKERS.iter().any(|m| check.contains(m)) {
            return AcesVersion::V2_0;
        }
        if V13_MARKERS.iter().any(|m| check.contains(m)) {
            return AcesVersion::V1_3;
        }
        if V10_MARKERS.iter().any(|m| check.contains(m)) {
            return AcesVersion::V1_0_3;
        }
    }

    AcesVersion::Unknown
}

/// Fallback static mapping when no parsed `config.ocio` roles/colorspaces were available.
pub fn ocio_conversion_pair(
    color_space: ColorSpace,
    aces_version: AcesVersion,
) -> Option<(&'static str, &'static str)> {
    match color_space {
        ColorSpace::LinSrgb => match aces_version {
            AcesVersion::V1_3 | AcesVersion::V2_0 => Some(("Linear Rec.709 (sRGB)", "ACEScg")),
            AcesVersion::V1_0_3 | AcesVersion::Unknown => Some(("lin_srgb", "ACES - ACEScg")),
        },
        ColorSpace::SrgbTexture => match aces_version {
            AcesVersion::V1_3 | AcesVersion::V2_0 => Some(("sRGB - Texture", "ACEScg")),
            AcesVersion::V1_0_3 | AcesVersion::Unknown => Some(("srgb_texture", "ACES - ACEScg")),
        },
        ColorSpace::Raw | ColorSpace::Acescg => None,
    }
}

/// Fallback Houdini `imaketx` color space pair.
pub fn houdini_ocio_conversion_pair(
    color_space: ColorSpace,
    aces_version: AcesVersion,
) -> Option<(&'static str, &'static str)> {
    match color_space {
        ColorSpace::LinSrgb => {
            let src = if matches!(aces_version, AcesVersion::V1_3 | AcesVersion::V2_0) {
                "Linear Rec.709 (sRGB)"
            } else {
                "lin_srgb"
            };
            Some((src, "ACEScg"))
        }
        ColorSpace::SrgbTexture => {
            let src = if matches!(aces_version, AcesVersion::V1_3 | AcesVersion::V2_0) {
                "sRGB - Texture"
            } else {
                "srgb_texture"
            };
            Some((src, "ACEScg"))
        }
        ColorSpace::Raw | ColorSpace::Acescg => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_roles_aliases_and_data_spaces_from_ocio() {
        let dir = tempdir().unwrap();
        let cfg_dir = dir.path().join("ACES-1.3");
        fs::create_dir_all(&cfg_dir).unwrap();
        let cfg_path = cfg_dir.join("config.ocio");
        let sample = r#"
ocio_profile_version: 2.2
name: ACES 1.3 Studio

roles:
  rendering: ACEScg
  data: Raw
  srgb_linear: Linear Rec.709 (sRGB)

colorspaces:
  - !<ColorSpace>
    name: ACEScg
    aliases: [acescg, lin_ap1]
    isdata: false
  - !<ColorSpace>
    name: sRGB - Texture
    aliases: [srgb_texture, srgb_tx]
    isdata: false
  - !<ColorSpace>
    name: Linear Rec.709 (sRGB)
    aliases: [lin_rec709_srgb]
    isdata: false
  - !<ColorSpace>
    name: Raw
    aliases: [raw]
    isdata: true
"#;
        fs::write(&cfg_path, sample).unwrap();

        let info = load_ocio_config(&cfg_path, None, "test");
        assert_eq!(info.aces_version, AcesVersion::V1_3);
        assert_eq!(info.target_role_or_space(), "rendering");
        assert_eq!(info.target_canonical_name(), "ACEScg");
        assert_eq!(
            info.conversion_pair(ColorSpace::SrgbTexture),
            Some(("srgb_texture".to_string(), "rendering".to_string()))
        );
        assert_eq!(
            info.conversion_pair(ColorSpace::LinSrgb),
            Some(("srgb_linear".to_string(), "rendering".to_string()))
        );
        assert_eq!(info.conversion_pair(ColorSpace::Raw), None);
        assert_eq!(info.conversion_pair(ColorSpace::Acescg), None);
    }

    #[test]
    fn resolves_plain_aces_20_without_renderman_aliases() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.ocio");
        let sample = r#"
ocio_profile_version: 2.4
name: ACES 2.0 CG

roles:
  scene_linear: ACEScg

colorspaces:
  - !<ColorSpace>
    name: ACEScg
  - !<ColorSpace>
    name: sRGB Encoded Rec.709 (sRGB)
  - !<ColorSpace>
    name: Linear Rec.709 (sRGB)
  - !<ColorSpace>
    name: Raw
    isdata: true
"#;
        fs::write(&cfg_path, sample).unwrap();

        let info = load_ocio_config(&cfg_path, None, "test");
        assert_eq!(info.aces_version, AcesVersion::V2_0);
        assert_eq!(
            info.conversion_pair(ColorSpace::SrgbTexture),
            Some((
                "sRGB Encoded Rec.709 (sRGB)".to_string(),
                "scene_linear".to_string()
            ))
        );
        assert_eq!(
            info.conversion_pair(ColorSpace::LinSrgb),
            Some((
                "Linear Rec.709 (sRGB)".to_string(),
                "scene_linear".to_string()
            ))
        );
    }
}
