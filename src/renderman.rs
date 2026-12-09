use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct RenderManInstall {
    pub rmantree: Option<PathBuf>,
    pub version: String,
    pub oiiotool: Option<PathBuf>,
    pub maketx: Option<PathBuf>,
    pub txmake: Option<PathBuf>,
    /// Map of config folder name (e.g. "ACES-1.2", "ACES-1.3") -> config.ocio path.
    pub ocio_configs: BTreeMap<String, PathBuf>,
    pub source: String,
}

impl RenderManInstall {
    pub fn ok(&self) -> bool {
        self.rmantree.is_some()
            && (self.oiiotool.is_some() || self.maketx.is_some() || self.txmake.is_some())
    }

    /// Returns RenderMan's default bundled OCIO config (ACES-1.2 -> ACES-1.3 -> first found).
    pub fn default_ocio_config(&self) -> Option<&Path> {
        for preferred in ["ACES-1.2", "ACES-1.3"] {
            if let Some(p) = self.ocio_configs.get(preferred) {
                return Some(p.as_path());
            }
        }
        self.ocio_configs.values().next().map(PathBuf::as_path)
    }
}

fn find_bin_in_root(root: &Path, name: &str) -> Option<PathBuf> {
    let bin = root.join("bin");
    #[cfg(windows)]
    let candidates = [format!("{name}.exe"), name.to_string()];
    #[cfg(not(windows))]
    let candidates = [name.to_string(), format!("{name}.exe")];

    for c in candidates {
        let p = bin.join(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn parse_version_from_path(path: &Path) -> (Vec<u32>, String) {
    let s = path.to_string_lossy();
    let lower = s.to_ascii_lowercase();
    let needle = "rendermanproserver-";
    if let Some(idx) = lower.find(needle) {
        let tail = &s[idx + needle.len()..];
        let ver_str: String = tail
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let parts: Vec<u32> = ver_str
            .split('.')
            .filter_map(|p| p.parse::<u32>().ok())
            .collect();
        if !parts.is_empty() {
            return (parts, ver_str);
        }
    }
    (Vec::new(), String::new())
}

pub fn inspect_rmantree(root: &Path, source: &str) -> RenderManInstall {
    let mut inst = RenderManInstall {
        source: source.to_string(),
        ..Default::default()
    };
    if !root.is_dir() {
        return inst;
    }

    inst.rmantree = Some(root.to_path_buf());
    inst.version = parse_version_from_path(root).1;
    inst.oiiotool = find_bin_in_root(root, "rmanoiiotool");
    inst.maketx = find_bin_in_root(root, "rmanmaketx");
    inst.txmake = find_bin_in_root(root, "txmake");

    let ocio_dir = root.join("lib").join("ocio");
    if let Ok(entries) = fs::read_dir(&ocio_dir) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if dir.is_dir() {
                let cfg = dir.join("config.ocio");
                if cfg.is_file()
                    && let Some(name) = dir.file_name().and_then(|n| n.to_str())
                {
                    inst.ocio_configs.insert(name.to_string(), cfg);
                }
            }
        }
    }

    inst
}

fn candidate_pixar_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    {
        for var in ["ProgramW6432", "ProgramFiles"] {
            if let Some(base) = env::var_os(var) {
                let p = PathBuf::from(base).join("Pixar");
                if !roots.contains(&p) {
                    roots.push(p);
                }
            }
        }
        let fallback = PathBuf::from(r"C:\Program Files\Pixar");
        if !roots.contains(&fallback) {
            roots.push(fallback);
        }
    }
    #[cfg(target_os = "macos")]
    {
        roots.push(PathBuf::from("/Applications/Pixar"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        roots.push(PathBuf::from("/opt/pixar"));
    }
    roots
}

/// Scans standard Pixar installation roots for `RenderManProServer-*`, sorted newest 27+/28+ first.
pub fn scan_standard_installs() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in candidate_pixar_roots() {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir()
                    && let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && name.to_ascii_lowercase().starts_with("rendermanproserver-")
                {
                    found.push(p);
                }
            }
        }
    }

    found.sort_by(|a, b| {
        let va = parse_version_from_path(a).0;
        let vb = parse_version_from_path(b).0;
        let a_modern = va.first().copied().unwrap_or(0) >= 27;
        let b_modern = vb.first().copied().unwrap_or(0) >= 27;
        b_modern.cmp(&a_modern).then_with(|| vb.cmp(&va))
    });
    found
}

/// Detect RenderMan installation: explicit RMANTREE (override or env) -> standard install scan.
pub fn detect_renderman(configured_rmantree: Option<&str>) -> RenderManInstall {
    if let Some(raw) = configured_rmantree.filter(|s| !s.trim().is_empty()) {
        let inst = inspect_rmantree(Path::new(raw.trim()), "RMANTREE / settings");
        if inst.ok() {
            return inst;
        }
    }

    if let Ok(env_root) = env::var("RMANTREE")
        && !env_root.trim().is_empty()
    {
        let inst = inspect_rmantree(Path::new(env_root.trim()), "$RMANTREE");
        if inst.ok() {
            return inst;
        }
    }

    for path in scan_standard_installs() {
        let inst = inspect_rmantree(&path, "install scan");
        if inst.ok() {
            return inst;
        }
    }

    RenderManInstall::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn inspects_mock_renderman_27_layout() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("RenderManProServer-27.3");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("lib/ocio/ACES-1.2")).unwrap();
        fs::create_dir_all(root.join("lib/ocio/ACES-1.3")).unwrap();
        fs::write(root.join("bin/rmanoiiotool"), "").unwrap();
        fs::write(root.join("bin/txmake"), "").unwrap();
        fs::write(root.join("lib/ocio/ACES-1.2/config.ocio"), "").unwrap();
        fs::write(root.join("lib/ocio/ACES-1.3/config.ocio"), "").unwrap();

        let inst = inspect_rmantree(&root, "test");
        assert!(inst.ok());
        assert_eq!(inst.version, "27.3");
        assert!(inst.oiiotool.is_some());
        assert!(inst.txmake.is_some());
        assert_eq!(inst.ocio_configs.len(), 2);
        assert!(
            inst.default_ocio_config()
                .unwrap()
                .ends_with("ACES-1.2/config.ocio")
        );
    }
}
