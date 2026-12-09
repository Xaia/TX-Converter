use crate::classifier::{
    ClassifiedTexture, ColorSpace, SpecialMaps, detect_special_maps,
    determine_color_space_with_reason, is_valid_texture_file,
};
use crate::converter::{ConversionOptions, compute_output_path};
use crate::settings::UserSettings;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Pending,
    UpToDate,
    NeedsUpdate,
    Converting,
    Done,
    Failed,
    Collision,
}

impl ItemState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::UpToDate => "Up to date",
            Self::NeedsUpdate => "Needs update",
            Self::Converting => "Converting...",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Collision => "Collision",
        }
    }

    pub fn needs_conversion(&self) -> bool {
        matches!(self, Self::Pending | Self::NeedsUpdate | Self::Failed)
    }
}

#[derive(Debug, Clone)]
pub struct ConversionRecord {
    pub output_path: PathBuf,
    pub source_mtime: Option<SystemTime>,
    pub source_size: u64,
    pub fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct QueueItem {
    pub path: PathBuf,
    pub extension: String,
    pub color_space: ColorSpace,
    pub cs_auto: bool,
    pub cs_reason: String,
    pub special_maps: SpecialMaps,
    pub output_path: PathBuf,
    pub state: ItemState,
    pub detail: String,
    pub record: Option<ConversionRecord>,
}

impl QueueItem {
    pub fn from_path(path: PathBuf, settings: &UserSettings) -> Option<Self> {
        if !is_valid_texture_file(&path) {
            return None;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let (color_space, cs_reason) =
            determine_color_space_with_reason(&path, settings.tif_srgb, settings);
        let special_maps = detect_special_maps(stem, &ext);
        Some(Self {
            path,
            extension: ext,
            color_space,
            cs_auto: true,
            cs_reason,
            special_maps,
            output_path: PathBuf::new(),
            state: ItemState::Pending,
            detail: String::new(),
            record: None,
        })
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<unknown>")
            .to_string()
    }

    pub fn to_classified(&self) -> ClassifiedTexture {
        ClassifiedTexture {
            path: self.path.clone(),
            color_space: self.color_space,
            cs_reason: self.cs_reason.clone(),
            special_maps: self.special_maps,
            extension: self.extension.clone(),
        }
    }
}

fn item_fingerprint(item: &QueueItem, options: &ConversionOptions, settings: &UserSettings) -> String {
    format!(
        "{};t={:?};cs={};add={};acg={};br={};hdri={};env={}",
        settings.conversion_fingerprint(),
        options.target,
        item.color_space.as_str(),
        options.add_suffix_selected,
        options.rename_to_acescg,
        options.use_renderman_bumprough,
        options.hdri_mode,
        options.env_latlong,
    )
}

fn file_mtime_size(path: &Path) -> Option<(Option<SystemTime>, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// Recomputes output paths, up-to-date/outdated status, and flags output path collisions.
pub fn refresh_queue(
    items: &mut [QueueItem],
    options: &ConversionOptions,
    settings: &UserSettings,
) {
    for item in items.iter_mut() {
        if item.cs_auto {
            let (cs, reason) =
                determine_color_space_with_reason(&item.path, settings.tif_srgb, settings);
            item.color_space = cs;
            item.cs_reason = reason;
        }
        let classified = item.to_classified();
        item.output_path = compute_output_path(&classified, options, settings);

        if item.state == ItemState::Converting {
            continue;
        }

        let Some((src_mtime, src_size)) = file_mtime_size(&item.path) else {
            item.state = ItemState::Failed;
            item.detail = "Source image not found".to_string();
            continue;
        };

        let out_meta = file_mtime_size(&item.output_path);
        let fp = item_fingerprint(item, options, settings);

        if item.state == ItemState::Failed && out_meta.is_none() {
            continue;
        }

        let Some((out_mtime, _)) = out_meta else {
            item.state = ItemState::Pending;
            item.detail = "Not converted yet".to_string();
            continue;
        };

        if let Some(rec) = &item.record {
            if rec.output_path == item.output_path {
                if rec.source_mtime != src_mtime || rec.source_size != src_size {
                    item.state = ItemState::NeedsUpdate;
                    item.detail = "Source image changed".to_string();
                } else if rec.fingerprint != fp {
                    item.state = ItemState::NeedsUpdate;
                    item.detail = "Settings changed".to_string();
                } else {
                    item.state = ItemState::UpToDate;
                    item.detail = "Up to date".to_string();
                }
            } else {
                item.state = ItemState::NeedsUpdate;
                item.detail = "Output settings changed".to_string();
            }
        } else if let (Some(sm), Some(om)) = (src_mtime, out_mtime) {
            if om < sm {
                item.state = ItemState::NeedsUpdate;
                item.detail = "Source is newer than existing texture".to_string();
            } else {
                item.state = ItemState::UpToDate;
                item.detail = "Existing output is newer than source".to_string();
            }
        } else {
            item.state = ItemState::UpToDate;
            item.detail = "Output exists".to_string();
        }
    }

    // Detect output filename collisions (two sources mapping to the same destination)
    let mut owners: HashMap<PathBuf, String> = HashMap::new();
    for item in items.iter_mut() {
        let key = item.output_path.clone();
        if let Some(owner_name) = owners.get(&key) {
            item.state = ItemState::Collision;
            item.detail = format!(
                "Output collides with '{}' ({}). Use 'Next to source' or keep source extension.",
                owner_name,
                item.output_path.display()
            );
        } else {
            owners.insert(key, item.file_name());
        }
    }
}

pub fn record_success(
    item: &mut QueueItem,
    output_path: PathBuf,
    info_summary: Option<String>,
    options: &ConversionOptions,
    settings: &UserSettings,
) {
    let (src_mtime, src_size) = file_mtime_size(&item.path).unwrap_or((None, 0));
    item.output_path = output_path.clone();
    item.record = Some(ConversionRecord {
        output_path,
        source_mtime: src_mtime,
        source_size: src_size,
        fingerprint: item_fingerprint(item, options, settings),
    });
    item.state = ItemState::Done;
    item.detail = info_summary.unwrap_or_else(|| "Converted".to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::TargetFormat;
    use tempfile::tempdir;

    #[test]
    fn flags_output_collisions_when_custom_output_dir_merges_names() {
        let dir = tempdir().unwrap();
        let sub_a = dir.path().join("a");
        let sub_b = dir.path().join("b");
        let out_dir = dir.path().join("out");
        fs::create_dir_all(&sub_a).unwrap();
        fs::create_dir_all(&sub_b).unwrap();
        let f1 = sub_a.join("brick_albedo.png");
        let f2 = sub_b.join("brick_albedo.png");
        fs::write(&f1, b"1").unwrap();
        fs::write(&f2, b"2").unwrap();

        let settings = UserSettings {
            output_dir: out_dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        let options = ConversionOptions {
            target: TargetFormat::ArnoldTx,
            ..Default::default()
        };

        let mut items = vec![
            QueueItem::from_path(f1, &settings).unwrap(),
            QueueItem::from_path(f2, &settings).unwrap(),
        ];
        refresh_queue(&mut items, &options, &settings);

        assert_eq!(items[0].state, ItemState::Pending);
        assert_eq!(items[1].state, ItemState::Collision);
    }
}
