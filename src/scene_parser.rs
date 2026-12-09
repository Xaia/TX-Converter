use crate::classifier::{VALID_EXTENSIONS, is_valid_image_extension};
use std::collections::{BTreeSet, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const BINARY_SCENE_EXTS: &[&str] = &["mb", "usdc", "abc", "usdz"];

const UDIM_TOKENS: &[&str] = &[
    "<UDIM>",
    "<udim>",
    "_MAPID_",
    "%(UDIM)d",
    "<UVTILE>",
    "$UDIM",
    "${UDIM}",
];

#[derive(Debug, Clone, Default)]
pub struct SceneParseResult {
    pub scene: PathBuf,
    pub found: Vec<PathBuf>,
    pub missing: Vec<String>,
    pub error: Option<String>,
}

/// Scans a text-based VFX scene file (`.ma`, `.rib`, `.usda`, text `.usd`, `.mtlx`,
/// `.hip`/`.hipnc`/`.hiplc`, `.katana`, `.json`) for image texture references,
/// resolving `$HIP`/`$JOB`/relative `sourceimages` and expanding UDIM tile tokens.
pub fn parse_scene(scene_path: &Path) -> SceneParseResult {
    let mut result = SceneParseResult {
        scene: scene_path.to_path_buf(),
        ..Default::default()
    };

    let ext = scene_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    if BINARY_SCENE_EXTS.contains(&ext.as_str()) {
        result.error = Some(format!(
            ".{ext} is a binary scene format and cannot be scanned without its host app. \
             Save as Maya ASCII (.ma) or USD ASCII (.usda), or choose the texture folder directly."
        ));
        return result;
    }

    let bytes = match fs::read(scene_path) {
        Ok(b) => b,
        Err(e) => {
            result.error = Some(format!("Could not read scene file: {e}"));
            return result;
        }
    };

    let is_hip = matches!(ext.as_str(), "hip" | "hipnc" | "hiplc");
    let prefix = &bytes[..bytes.len().min(4096)];
    if !is_hip && prefix.contains(&0u8) {
        result.error = Some("This scene file appears to be binary and cannot be scanned.".into());
        return result;
    }

    let text = String::from_utf8_lossy(&bytes);
    let scene_dir = scene_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let parent_dir = scene_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| scene_dir.clone());

    let mut scene_env = HashMap::new();
    scene_env.insert("HIP".to_string(), scene_dir.to_string_lossy().to_string());
    scene_env.insert("JOB".to_string(), parent_dir.to_string_lossy().to_string());

    let candidates = extract_candidate_paths(&text);
    let mut found_set = BTreeSet::new();
    let mut missing_set = BTreeSet::new();

    for raw in candidates {
        let probe = replace_udim_tokens(&raw, "1001");
        if !is_valid_image_extension(Path::new(&probe)) {
            continue;
        }
        let hits = resolve_candidate(&raw, &scene_dir, &scene_env);
        if hits.is_empty() {
            missing_set.insert(raw);
        } else {
            for h in hits {
                found_set.insert(h);
            }
        }
    }

    result.found = found_set.into_iter().collect();
    result.missing = missing_set.into_iter().collect();
    result
}

fn replace_udim_tokens(input: &str, replacement: &str) -> String {
    let mut out = input.to_string();
    for tok in UDIM_TOKENS {
        if out.contains(tok) {
            out = out.replace(tok, replacement);
        }
    }
    out
}

fn extract_candidate_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    // 1) Extract quoted or `@...@` delimited strings (USD asset paths, Maya .ma, RIB, MaterialX, JSON)
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' || b == b'@' {
            let delim = b;
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != delim && bytes[j] != b'\n' && bytes[j] != b'\r' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == delim && j > start {
                let slice = text[start..j].trim();
                if looks_like_image_path(slice) && seen.insert(slice.to_string()) {
                    out.push(slice.to_string());
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }

    // 2) Also scan whitespace-separated tokens for unquoted paths (e.g. Houdini hip / plain lists)
    for token in text.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | '@' | ';' | ',' | '(' | ')' | '[' | ']' | '=')
    }) {
        let trimmed = token.trim();
        if looks_like_image_path(trimmed) && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }

    out
}

fn looks_like_image_path(s: &str) -> bool {
    if s.len() < 4 || s.len() > 1024 {
        return false;
    }
    let Some(dot_pos) = s.rfind('.') else {
        return false;
    };
    let ext = &s[dot_pos + 1..];
    if ext.is_empty() || ext.len() > 5 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    VALID_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

fn expand_vars(raw: &str, scene_env: &HashMap<String, String>) -> String {
    let mut s = raw.replace("\\\\", "\\");
    for (k, v) in scene_env {
        s = s.replace(&format!("${{{k}}}"), v);
        s = s.replace(&format!("${k}"), v);
    }
    // Expand remaining `$VAR` / `${VAR}` from process environment
    if s.contains('$') {
        for (k, v) in env::vars() {
            if s.contains(&k) {
                s = s.replace(&format!("${{{k}}}"), &v);
                s = s.replace(&format!("${k}"), &v);
            }
        }
    }
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest).to_string_lossy().to_string();
    }
    s
}

fn resolve_candidate(
    raw: &str,
    scene_dir: &Path,
    scene_env: &HashMap<String, String>,
) -> Vec<PathBuf> {
    let expanded = expand_vars(raw, scene_env);
    let candidate = PathBuf::from(&expanded);

    let bases: Vec<PathBuf> = if candidate.is_absolute() {
        vec![PathBuf::new()]
    } else {
        vec![
            scene_dir.to_path_buf(),
            scene_dir.join(".."),
            scene_dir.join("..").join("sourceimages"),
            scene_dir.join("sourceimages"),
        ]
    };

    for base in bases {
        let full = if base.as_os_str().is_empty() {
            candidate.clone()
        } else {
            base.join(&candidate)
        };
        let tiles = expand_udim_path(&full);
        let existing: Vec<PathBuf> = tiles
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| fs::canonicalize(&p).unwrap_or(p))
            .collect();
        if !existing.is_empty() {
            return existing;
        }
    }

    Vec::new()
}

/// Expands a path containing a UDIM token (`<UDIM>`, `_MAPID_`, etc.) by scanning
/// its parent directory for matching 4-digit tile files (`1001..9999`).
pub fn expand_udim_path(path: &Path) -> Vec<PathBuf> {
    let raw = path.to_string_lossy();
    let Some(token) = UDIM_TOKENS.iter().find(|t| raw.contains(**t)) else {
        return vec![path.to_path_buf()];
    };

    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Some((prefix, suffix)) = file_name.split_once(token) else {
        return Vec::new();
    };

    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };

    let mut matches = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with(prefix) && name.ends_with(suffix) {
            let middle_len = name.len().saturating_sub(prefix.len() + suffix.len());
            if middle_len == 4 {
                let mid = &name[prefix.len()..name.len() - suffix.len()];
                if mid.as_bytes()[0] != b'0' && mid.bytes().all(|b| b.is_ascii_digit()) {
                    matches.push(p);
                }
            }
        }
    }
    matches.sort();
    matches
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_usda_scene_and_expands_udims() {
        let dir = tempdir().unwrap();
        let tex_dir = dir.path().join("sourceimages");
        fs::create_dir_all(&tex_dir).unwrap();
        fs::write(tex_dir.join("hero_albedo.1001.png"), b"png").unwrap();
        fs::write(tex_dir.join("hero_albedo.1002.png"), b"png").unwrap();
        fs::write(tex_dir.join("hero_roughness.exr"), b"exr").unwrap();

        let scene = dir.path().join("lookdev.usda");
        let content = r#"
#usda 1.0
def Shader "Tex1" {
    asset inputs:file = @sourceimages/hero_albedo.<UDIM>.png@
}
def Shader "Tex2" {
    asset inputs:file = @sourceimages/hero_roughness.exr@
}
def Shader "Missing" {
    asset inputs:file = @sourceimages/does_not_exist.png@
}
"#;
        fs::write(&scene, content).unwrap();

        let res = parse_scene(&scene);
        assert!(res.error.is_none());
        assert_eq!(res.found.len(), 3);
        assert_eq!(res.missing.len(), 1);
    }

    #[test]
    fn rejects_binary_scene_formats_cleanly() {
        let dir = tempdir().unwrap();
        let mb = dir.path().join("shot.mb");
        fs::write(&mb, b"\0binary").unwrap();
        let res = parse_scene(&mb);
        assert!(res.error.is_some());
    }
}
