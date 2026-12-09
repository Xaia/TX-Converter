use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Which RenderMan texture conversion backend to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RenderManBackend {
    /// Prefer latest OpenImageIO (`rmanoiiotool` -> `rmanmaketx` -> `oiiotool` -> `maketx`),
    /// falling back to legacy `txmake` if no OIIO tool is available.
    #[default]
    Auto,
    /// OpenImageIO `rmanoiiotool` / `oiiotool` (`-otex` / `-obump` / `-oenv` with `prman_options=1`).
    OiioTool,
    /// OpenImageIO `rmanmaketx` / `maketx` (`--prman`, `--bumpslopes`, `--envlatl`).
    OiioMakeTx,
    /// Legacy Pixar `txmake` (RenderMan <= 26 compatibility).
    LegacyTxMake,
}

impl RenderManBackend {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Auto => "Auto (Latest OIIO -> txmake fallback)",
            Self::OiioTool => "OIIO oiiotool (rmanoiiotool / oiiotool)",
            Self::OiioMakeTx => "OIIO maketx (rmanmaketx / maketx)",
            Self::LegacyTxMake => "Legacy txmake",
        }
    }

    pub const ALL: [Self; 4] = [
        Self::Auto,
        Self::OiioTool,
        Self::OiioMakeTx,
        Self::LegacyTxMake,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuffixPatterns {
    #[serde(default = "default_raw_suffix")]
    pub raw: String,
    #[serde(default = "default_lin_srgb_suffix")]
    pub lin_srgb: String,
    #[serde(default = "default_acescg_suffix")]
    pub acescg: String,
    #[serde(default = "default_srgb_texture_suffix")]
    pub srgb_texture: String,
}

impl Default for SuffixPatterns {
    fn default() -> Self {
        Self {
            raw: default_raw_suffix(),
            lin_srgb: default_lin_srgb_suffix(),
            acescg: default_acescg_suffix(),
            srgb_texture: default_srgb_texture_suffix(),
        }
    }
}

fn default_raw_suffix() -> String {
    "_raw".to_string()
}
fn default_lin_srgb_suffix() -> String {
    "_lin_srgb".to_string()
}
fn default_acescg_suffix() -> String {
    "_acescg".to_string()
}
fn default_srgb_texture_suffix() -> String {
    "_srgb_texture".to_string()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomPatterns {
    #[serde(default)]
    pub raw: Vec<String>,
    #[serde(default)]
    pub lin_srgb: Vec<String>,
    #[serde(default)]
    pub acescg: Vec<String>,
    #[serde(default)]
    pub srgb_texture: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVarNames {
    #[serde(default = "default_imaketx_var")]
    pub imaketx: String,
    #[serde(default = "default_arnold_var")]
    pub arnold: String,
    #[serde(default = "default_renderman_var")]
    pub renderman: String,
    #[serde(default = "default_oiiotool_var")]
    pub oiiotool: String,
    #[serde(default = "default_ocio_var")]
    pub ocio: String,
    #[serde(default = "default_hfs_var")]
    pub hfs: String,
}

impl Default for EnvVarNames {
    fn default() -> Self {
        Self {
            imaketx: default_imaketx_var(),
            arnold: default_arnold_var(),
            renderman: default_renderman_var(),
            oiiotool: default_oiiotool_var(),
            ocio: default_ocio_var(),
            hfs: default_hfs_var(),
        }
    }
}

fn default_imaketx_var() -> String {
    "IMAKETX_PATH".to_string()
}
fn default_arnold_var() -> String {
    "MAKETX_PATH".to_string()
}
fn default_renderman_var() -> String {
    "RMANTREE".to_string()
}
fn default_oiiotool_var() -> String {
    "OIIOTOOL_PATH".to_string()
}
fn default_ocio_var() -> String {
    "OCIO".to_string()
}
fn default_hfs_var() -> String {
    "HFS".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderManOptions {
    #[serde(default)]
    pub backend: RenderManBackend,
    /// Compression codec when "Use Compression" is enabled (default: "zip").
    #[serde(default = "default_rm_compression")]
    pub compression: String,
    /// Wrap mode (default: "periodic").
    #[serde(default = "default_rm_wrap")]
    pub wrap_mode: String,
    /// Resize textures to power-of-two (default: true).
    #[serde(default = "default_true")]
    pub resize: bool,
    /// Filter for mipmapping/resizing (optional; empty = OIIO default).
    #[serde(default)]
    pub filter: String,
}

impl Default for RenderManOptions {
    fn default() -> Self {
        Self {
            backend: RenderManBackend::Auto,
            compression: default_rm_compression(),
            wrap_mode: default_rm_wrap(),
            resize: true,
            filter: String::new(),
        }
    }
}

fn default_rm_compression() -> String {
    "zip".to_string()
}
fn default_rm_wrap() -> String {
    "periodic".to_string()
}
fn default_true() -> bool {
    true
}
fn default_batch_size() -> usize {
    6
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSettings {
    #[serde(default = "default_batch_size")]
    pub batch_size: usize,
    #[serde(default)]
    pub patterns: SuffixPatterns,
    #[serde(default)]
    pub custom_patterns: CustomPatterns,
    #[serde(default)]
    pub env_var_names: EnvVarNames,
    #[serde(default)]
    pub env_var_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub renderman: RenderManOptions,
}

impl Default for UserSettings {
    fn default() -> Self {
        let mut overrides = BTreeMap::new();
        for key in [
            "IMAKETX_PATH",
            "MAKETX_PATH",
            "OIIOTOOL_PATH",
            "RMANTREE",
            "OCIO",
            "HFS",
        ] {
            overrides.insert(key.to_string(), String::new());
        }
        Self {
            batch_size: default_batch_size(),
            patterns: SuffixPatterns::default(),
            custom_patterns: CustomPatterns::default(),
            env_var_names: EnvVarNames::default(),
            env_var_overrides: overrides,
            renderman: RenderManOptions::default(),
        }
    }
}

impl UserSettings {
    /// Returns the persistent settings JSON path, preserving backwards compatibility
    /// with the original Python app:
    /// - Windows: `%APPDATA%\TxConverter\txconverter_settings.json`
    /// - Linux/macOS: `~/TxConverter/txconverter_settings.json`
    pub fn settings_path() -> PathBuf {
        let base = env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("TxConverter").join("txconverter_settings.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::settings_path())
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str::<UserSettings>(&raw)
                .map(|mut s| {
                    s.batch_size = s.batch_size.clamp(1, 64);
                    s
                })
                .unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::settings_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create settings directory: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize settings: {e}"))?;
        fs::write(path, json).map_err(|e| format!("Failed to write settings file: {e}"))
    }

    /// Resolve an environment variable value, preferring non-empty `env_var_overrides`
    /// before reading from the process environment.
    pub fn resolve_env(&self, var_name: &str) -> Option<String> {
        if var_name.trim().is_empty() {
            return None;
        }
        if let Some(ov) = self.env_var_overrides.get(var_name) {
            let trimmed = ov.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        env::var(var_name)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    pub fn env_status_rows(&self) -> Vec<EnvStatusRow> {
        let names = &self.env_var_names;
        let roles = [
            ("IMAKETX", names.imaketx.as_str()),
            ("ARNOLD", names.arnold.as_str()),
            ("OIIOTOOL", names.oiiotool.as_str()),
            ("RENDERMAN", names.renderman.as_str()),
            ("OCIO", names.ocio.as_str()),
            ("HFS", names.hfs.as_str()),
        ];

        roles
            .into_iter()
            .map(|(role, var_name)| {
                let value = self.resolve_env(var_name);
                EnvStatusRow {
                    role: role.to_string(),
                    var_name: var_name.to_string(),
                    value,
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct EnvStatusRow {
    pub role: String,
    pub var_name: String,
    pub value: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn loads_legacy_v1_settings_json() {
        let legacy = r#"{
            "batch_size": 8,
            "patterns": {
                "raw": "_raw",
                "lin_srgb": "_lin_srgb",
                "acescg": "_acescg",
                "srgb_texture": "_srgb_texture"
            },
            "custom_patterns": {
                "raw": ["_heightmap"],
                "acescg": [],
                "lin_srgb": [],
                "srgb_texture": []
            }
        }"#;
        let dir = tempdir().unwrap();
        let path = dir.path().join("txconverter_settings.json");
        fs::write(&path, legacy).unwrap();

        let loaded = UserSettings::load_from(&path);
        assert_eq!(loaded.batch_size, 8);
        assert_eq!(loaded.custom_patterns.raw, vec!["_heightmap"]);
        assert_eq!(loaded.env_var_names.renderman, "RMANTREE");
        assert_eq!(loaded.renderman.backend, RenderManBackend::Auto);
        assert_eq!(loaded.renderman.compression, "zip");
    }

    #[test]
    fn roundtrips_settings() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = UserSettings {
            batch_size: 12,
            ..Default::default()
        };
        settings.renderman.backend = RenderManBackend::OiioMakeTx;
        settings.save_to(&path).unwrap();

        let loaded = UserSettings::load_from(&path);
        assert_eq!(loaded, settings);
    }
}
