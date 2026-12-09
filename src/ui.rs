use crate::classifier::{
    ColorSpace, add_missing_suffixes, gather_textures, is_valid_texture_file,
};
use crate::cli::format_env_status;
use crate::converter::{
    CancelToken, ConnectionCheck, ConversionOptions, TargetFormat, WorkerEvent,
    check_tool_connections, detect_renderman_for_settings, resolve_renderman_tool,
    run_batch_conversion,
};
use crate::ocio::resolve_ocio_info;
use crate::queue::{ItemState, QueueItem, record_success, refresh_queue};
use crate::scene_parser::parse_scene;
use crate::selftest::run_selftest;
use crate::settings::{RenderManBackend, UserSettings};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Pos2, Rect, ResizeDirection, RichText, Sense, Stroke, StrokeKind, TextStyle,
    Vec2, ViewportCommand,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

const ICON_ICO_BYTES: &[u8] = include_bytes!("../icon.ico");

// Desaturated, modern architectural dark-graphite palette
const COLOR_BG: Color32 = Color32::from_rgb(0x14, 0x16, 0x19);
const COLOR_SURFACE: Color32 = Color32::from_rgb(0x19, 0x1C, 0x21);
const COLOR_CARD: Color32 = Color32::from_rgb(0x1E, 0x22, 0x28);
const COLOR_INPUT: Color32 = Color32::from_rgb(0x12, 0x14, 0x18);
const COLOR_ELEVATED: Color32 = Color32::from_rgb(0x25, 0x2A, 0x32);
const COLOR_ELEVATED_HOVER: Color32 = Color32::from_rgb(0x2F, 0x35, 0x40);
const COLOR_BORDER: Color32 = Color32::from_rgb(0x2E, 0x34, 0x3E);
const COLOR_BORDER_STRONG: Color32 = Color32::from_rgb(0x3E, 0x46, 0x54);
const COLOR_HAIRLINE: Color32 = Color32::from_rgb(0x22, 0x26, 0x2E);
const COLOR_PRIMARY: Color32 = Color32::from_rgb(0x4C, 0x74, 0xAD);
const COLOR_PRIMARY_HOVER: Color32 = Color32::from_rgb(0x5C, 0x85, 0xBF);
const COLOR_SUCCESS: Color32 = Color32::from_rgb(0x5D, 0xA6, 0x79);
const COLOR_SUCCESS_SOFT: Color32 = Color32::from_rgb(0x1B, 0x29, 0x22);
const COLOR_WARN: Color32 = Color32::from_rgb(0xC6, 0x99, 0x52);
const COLOR_DANGER: Color32 = Color32::from_rgb(0xC2, 0x61, 0x66);
const COLOR_DANGER_SOFT: Color32 = Color32::from_rgb(0x2A, 0x1D, 0x20);
const COLOR_TEXT: Color32 = Color32::from_rgb(0xE4, 0xE7, 0xEC);
const COLOR_LABEL: Color32 = Color32::from_rgb(0xB3, 0xB9, 0xC4);
const COLOR_MUTED: Color32 = Color32::from_rgb(0x83, 0x8B, 0x98);
const COLOR_DIM: Color32 = Color32::from_rgb(0x5F, 0x67, 0x74);

const SCENE_EXTS: &[&str] = &[
    "ma", "mb", "rib", "usda", "usd", "usdc", "mtlx", "hip", "hipnc", "hiplc", "katana",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    RenderMan,
    Patterns,
    Environment,
}

struct SettingsDraft {
    default_renderer: TargetFormat,
    batch_size: usize,
    use_compression: bool,
    tif_srgb: bool,
    output_dir: String,
    verify_outputs: bool,
    ocio_config_override: String,
    raw_pattern: String,
    lin_srgb_pattern: String,
    acescg_pattern: String,
    srgb_texture_pattern: String,
    custom_raw: String,
    custom_lin_srgb: String,
    custom_acescg: String,
    custom_srgb_texture: String,
    env_imaketx: String,
    env_arnold: String,
    env_oiiotool: String,
    env_renderman: String,
    env_ocio: String,
    env_hfs: String,
    override_imaketx: String,
    override_arnold: String,
    override_oiiotool: String,
    override_renderman: String,
    override_ocio: String,
    override_hfs: String,
    rm_backend: RenderManBackend,
    rm_compression: String,
    rm_dwa_level: f32,
    rm_wrap_s: String,
    rm_wrap_t: String,
    rm_resize: bool,
    rm_filter: String,
    rm_optimize_channels: bool,
    rm_keep_source_ext: bool,
    rm_bump_scale: f32,
    rm_bump_invert: bool,
    rm_bump_invert_u: bool,
    rm_bump_invert_v: bool,
    rm_bump_refit: bool,
}

impl SettingsDraft {
    fn from_settings(s: &UserSettings) -> Self {
        let ov = |var_name: &str| {
            s.env_var_overrides
                .get(var_name)
                .cloned()
                .unwrap_or_default()
        };
        Self {
            default_renderer: s.default_renderer,
            batch_size: s.batch_size,
            use_compression: s.use_compression,
            tif_srgb: s.tif_srgb,
            output_dir: s.output_dir.clone(),
            verify_outputs: s.verify_outputs,
            ocio_config_override: s.ocio_config_override.clone(),
            raw_pattern: s.patterns.raw.clone(),
            lin_srgb_pattern: s.patterns.lin_srgb.clone(),
            acescg_pattern: s.patterns.acescg.clone(),
            srgb_texture_pattern: s.patterns.srgb_texture.clone(),
            custom_raw: s.custom_patterns.raw.join(", "),
            custom_lin_srgb: s.custom_patterns.lin_srgb.join(", "),
            custom_acescg: s.custom_patterns.acescg.join(", "),
            custom_srgb_texture: s.custom_patterns.srgb_texture.join(", "),
            env_imaketx: s.env_var_names.imaketx.clone(),
            env_arnold: s.env_var_names.arnold.clone(),
            env_oiiotool: s.env_var_names.oiiotool.clone(),
            env_renderman: s.env_var_names.renderman.clone(),
            env_ocio: s.env_var_names.ocio.clone(),
            env_hfs: s.env_var_names.hfs.clone(),
            override_imaketx: ov(&s.env_var_names.imaketx),
            override_arnold: ov(&s.env_var_names.arnold),
            override_oiiotool: ov(&s.env_var_names.oiiotool),
            override_renderman: ov(&s.env_var_names.renderman),
            override_ocio: ov(&s.env_var_names.ocio),
            override_hfs: ov(&s.env_var_names.hfs),
            rm_backend: s.renderman.backend,
            rm_compression: s.renderman.compression.clone(),
            rm_dwa_level: s.renderman.dwa_level,
            rm_wrap_s: s.renderman.effective_wrap_s().to_string(),
            rm_wrap_t: s.renderman.effective_wrap_t().to_string(),
            rm_resize: s.renderman.resize,
            rm_filter: s.renderman.filter.clone(),
            rm_optimize_channels: s.renderman.optimize_channels,
            rm_keep_source_ext: s.renderman.keep_source_extension,
            rm_bump_scale: s.renderman.bump_scale,
            rm_bump_invert: s.renderman.bump_invert,
            rm_bump_invert_u: s.renderman.bump_invert_u,
            rm_bump_invert_v: s.renderman.bump_invert_v,
            rm_bump_refit: s.renderman.bump_refit,
        }
    }

    fn apply_to(&self, s: &mut UserSettings) {
        let split_csv = |raw: &str| -> Vec<String> {
            raw.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        };

        s.default_renderer = self.default_renderer;
        s.batch_size = self.batch_size.clamp(1, 64);
        s.use_compression = self.use_compression;
        s.tif_srgb = self.tif_srgb;
        s.output_dir = self.output_dir.trim().to_string();
        s.verify_outputs = self.verify_outputs;
        s.ocio_config_override = self.ocio_config_override.trim().to_string();

        s.patterns.raw = self.raw_pattern.clone();
        s.patterns.lin_srgb = self.lin_srgb_pattern.clone();
        s.patterns.acescg = self.acescg_pattern.clone();
        s.patterns.srgb_texture = self.srgb_texture_pattern.clone();

        s.custom_patterns.raw = split_csv(&self.custom_raw);
        s.custom_patterns.lin_srgb = split_csv(&self.custom_lin_srgb);
        s.custom_patterns.acescg = split_csv(&self.custom_acescg);
        s.custom_patterns.srgb_texture = split_csv(&self.custom_srgb_texture);

        let set_env = |target: &mut String,
                       name: &str,
                       ov_val: &str,
                       map: &mut std::collections::BTreeMap<String, String>| {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                *target = trimmed.to_string();
                map.insert(trimmed.to_string(), ov_val.trim().to_string());
            }
        };

        set_env(
            &mut s.env_var_names.imaketx,
            &self.env_imaketx,
            &self.override_imaketx,
            &mut s.env_var_overrides,
        );
        set_env(
            &mut s.env_var_names.arnold,
            &self.env_arnold,
            &self.override_arnold,
            &mut s.env_var_overrides,
        );
        set_env(
            &mut s.env_var_names.oiiotool,
            &self.env_oiiotool,
            &self.override_oiiotool,
            &mut s.env_var_overrides,
        );
        set_env(
            &mut s.env_var_names.renderman,
            &self.env_renderman,
            &self.override_renderman,
            &mut s.env_var_overrides,
        );
        set_env(
            &mut s.env_var_names.ocio,
            &self.env_ocio,
            &self.override_ocio,
            &mut s.env_var_overrides,
        );
        set_env(
            &mut s.env_var_names.hfs,
            &self.env_hfs,
            &self.override_hfs,
            &mut s.env_var_overrides,
        );

        s.renderman.backend = self.rm_backend;
        s.renderman.compression = self.rm_compression.trim().to_string();
        s.renderman.dwa_level = self.rm_dwa_level.clamp(0.0, 1000.0);
        s.renderman.wrap_s = self.rm_wrap_s.trim().to_string();
        s.renderman.wrap_t = self.rm_wrap_t.trim().to_string();
        s.renderman.wrap_mode = s.renderman.wrap_s.clone();
        s.renderman.resize = self.rm_resize;
        s.renderman.filter = self.rm_filter.trim().to_string();
        s.renderman.optimize_channels = self.rm_optimize_channels;
        s.renderman.keep_source_extension = self.rm_keep_source_ext;
        s.renderman.bump_scale = self.rm_bump_scale.clamp(0.01, 100.0);
        s.renderman.bump_invert = self.rm_bump_invert;
        s.renderman.bump_invert_u = self.rm_bump_invert_u;
        s.renderman.bump_invert_v = self.rm_bump_invert_v;
        s.renderman.bump_refit = self.rm_bump_refit;
    }
}

pub struct TxConverterApp {
    settings: UserSettings,
    folder_path: String,
    include_subfolders: bool,

    target: TargetFormat,
    add_suffix: bool,
    rename_to_acescg: bool,
    use_renderman_bumprough: bool,
    hdri_mode: bool,
    env_latlong: bool,

    queue: Vec<QueueItem>,
    connections: Vec<ConnectionCheck>,

    show_log: bool,
    has_log_errors: bool,
    log_text: String,
    status_banner: Option<(String, Color32)>,

    progress_done: usize,
    progress_total: usize,

    is_running: bool,
    cancel_token: Option<Arc<CancelToken>>,
    worker_rx: Option<Receiver<WorkerEvent>>,
    active_options: Option<ConversionOptions>,

    show_settings: bool,
    settings_tab: SettingsTab,
    settings_draft: Option<SettingsDraft>,

    logo_texture: Option<egui::TextureHandle>,
}

impl TxConverterApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_fonts(&cc.egui_ctx);
        configure_modern_theme(&cc.egui_ctx);
        let logo_texture = load_logo_texture(&cc.egui_ctx);
        let settings = UserSettings::load();
        let default_target = settings.default_renderer;
        let connections = check_tool_connections(&settings);
        let mut app = Self {
            settings,
            folder_path: String::new(),
            include_subfolders: true,
            target: default_target,
            add_suffix: false,
            rename_to_acescg: false,
            use_renderman_bumprough: false,
            hdri_mode: false,
            env_latlong: false,
            queue: Vec::new(),
            connections,
            show_log: true,
            has_log_errors: false,
            log_text: String::new(),
            status_banner: None,
            progress_done: 0,
            progress_total: 0,
            is_running: false,
            cancel_token: None,
            worker_rx: None,
            active_options: None,
            show_settings: false,
            settings_tab: SettingsTab::General,
            settings_draft: None,
            logo_texture,
        };
        app.log("TX Converter v2.0.0 ready.");
        let env_str = format_env_status(&app.settings);
        app.log(env_str);
        app
    }

    fn refresh_connections(&mut self) {
        self.connections = check_tool_connections(&self.settings);
    }

    fn current_options(&self) -> ConversionOptions {
        ConversionOptions {
            target: self.target,
            use_compression: self.settings.use_compression,
            add_suffix_selected: self.add_suffix,
            rename_to_acescg: self.rename_to_acescg,
            use_renderman_bumprough: self.use_renderman_bumprough,
            hdri_mode: self.hdri_mode,
            env_latlong: self.env_latlong,
        }
    }

    fn log(&mut self, msg: impl AsRef<str>) {
        if !self.log_text.is_empty() {
            self.log_text.push('\n');
        }
        self.log_text.push_str(msg.as_ref());
    }

    fn refresh_items(&mut self) {
        let opts = self.current_options();
        refresh_queue(&mut self.queue, &opts, &self.settings);
    }

    fn add_paths_to_queue(&mut self, paths: Vec<PathBuf>, replace: bool) {
        if replace {
            self.queue.clear();
        }
        let mut existing: HashSet<PathBuf> = self.queue.iter().map(|i| i.path.clone()).collect();
        let mut added = 0;
        for p in paths {
            if existing.insert(p.clone())
                && let Some(item) = QueueItem::from_path(p, &self.settings)
            {
                self.queue.push(item);
                added += 1;
            }
        }
        self.queue.sort_by(|a, b| a.path.cmp(&b.path));
        self.refresh_items();
        self.status_banner = Some((
            format!("Loaded {added} texture(s) · {} total", self.queue.len()),
            COLOR_PRIMARY,
        ));
        self.log(format!("Queued {added} texture(s) ({} total).", self.queue.len()));
    }

    fn scan_folder(&mut self, replace: bool) {
        let trimmed = self.folder_path.trim().to_string();
        if trimmed.is_empty() {
            self.status_banner = Some(("Select a folder or drop files first.".into(), COLOR_WARN));
            return;
        }
        let folder = PathBuf::from(&trimmed);
        if !folder.is_dir() {
            self.status_banner = Some((format!("Folder not found: {trimmed}"), COLOR_DANGER));
            return;
        }
        let files = gather_textures(&folder, self.include_subfolders);
        if files.is_empty() {
            self.status_banner = Some(("No supported image files found in folder.".into(), COLOR_WARN));
            return;
        }
        self.add_paths_to_queue(files, replace);
    }

    fn pick_folder(&mut self) {
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("Select Texture Folder")
            .pick_folder()
        {
            self.folder_path = folder.to_string_lossy().to_string();
            self.scan_folder(true);
        }
    }

    fn load_scene_file(&mut self, scene_path: &Path) {
        let res = parse_scene(scene_path);
        if let Some(err) = res.error {
            self.status_banner = Some((err.clone(), COLOR_DANGER));
            self.log(format!("Scene parse error ({}): {err}", scene_path.display()));
            self.has_log_errors = true;
            return;
        }
        self.log(format!(
            "Parsed scene {}: {} found, {} missing.",
            scene_path.display(),
            res.found.len(),
            res.missing.len()
        ));
        for miss in &res.missing {
            self.log(format!("  [missing] {miss}"));
        }
        if res.found.is_empty() {
            self.status_banner = Some((
                format!("No existing textures found in {}.", scene_path.display()),
                COLOR_WARN,
            ));
            return;
        }
        self.add_paths_to_queue(res.found, false);
        if !res.missing.is_empty() {
            self.status_banner = Some((
                format!(
                    "Scene loaded ({} total · {} missing refs)",
                    self.queue.len(),
                    res.missing.len()
                ),
                COLOR_WARN,
            ));
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }

        let mut images = Vec::new();
        let mut scenes = Vec::new();
        let mut single_folder = None;

        for item in &dropped {
            if let Some(path) = &item.path {
                if path.is_dir() {
                    if dropped.len() == 1 {
                        single_folder = Some(path.clone());
                    } else {
                        images.extend(gather_textures(path, self.include_subfolders));
                    }
                } else if let Some(ext) = path.extension().and_then(|e| e.to_str())
                    && SCENE_EXTS.contains(&ext.to_ascii_lowercase().as_str())
                {
                    scenes.push(path.clone());
                } else if is_valid_texture_file(path) {
                    images.push(path.clone());
                }
            }
        }

        if let Some(folder) = single_folder {
            self.folder_path = folder.to_string_lossy().to_string();
            self.scan_folder(true);
            return;
        }
        for s in scenes {
            self.load_scene_file(&s);
        }
        if !images.is_empty() {
            self.add_paths_to_queue(images, false);
        }
    }

    fn start_conversion(&mut self, ctx: &egui::Context, only_updated: bool) {
        if self.is_running {
            return;
        }

        if self.queue.is_empty() && !self.folder_path.trim().is_empty() {
            self.scan_folder(true);
        }

        if self.queue.is_empty() {
            self.status_banner = Some((
                "Queue is empty. Drop files or select a folder/scene.".into(),
                COLOR_WARN,
            ));
            return;
        }

        if self.add_suffix {
            let paths: Vec<PathBuf> = self.queue.iter().map(|i| i.path.clone()).collect();
            let report = add_missing_suffixes(&paths, self.settings.tif_srgb, &self.settings);
            if !report.renamed.is_empty() {
                self.log(format!(
                    "Added missing suffix to {} file(s).",
                    report.renamed.len()
                ));
                for (old, new) in &report.renamed {
                    self.log(format!("  {} -> {}", old.display(), new.display()));
                }
            }
            for err in &report.errors {
                self.log(format!("  {err}"));
            }
            for (item, new_path) in self.queue.iter_mut().zip(report.updated_paths) {
                item.path = new_path;
            }
        }

        self.refresh_items();

        let to_run: Vec<_> = self
            .queue
            .iter()
            .filter(|item| {
                item.state != ItemState::Collision
                    && (!only_updated || item.state.needs_conversion())
            })
            .map(QueueItem::to_classified)
            .collect();

        if to_run.is_empty() {
            self.status_banner = Some(("Everything is already up to date.".into(), COLOR_SUCCESS));
            return;
        }

        let total = to_run.len();
        let options = self.current_options();
        self.progress_done = 0;
        self.progress_total = total;
        self.is_running = true;
        self.has_log_errors = false;
        self.active_options = Some(options.clone());
        self.status_banner = Some((
            format!("Converting {total} texture(s) -> {}...", options.target.label()),
            COLOR_PRIMARY,
        ));

        self.log(format!(
            "Starting conversion of {total} texture(s) -> {} ({} workers)...",
            options.target.label(),
            self.settings.batch_size
        ));

        let settings = self.settings.clone();
        let cancel_token = Arc::new(CancelToken::new());
        let worker_cancel = Arc::clone(&cancel_token);
        let (tx, rx) = mpsc::channel();
        let repaint_ctx = ctx.clone();

        self.cancel_token = Some(cancel_token);
        self.worker_rx = Some(rx);

        std::thread::spawn(move || {
            run_batch_conversion(to_run, options, settings, worker_cancel, move |ev| {
                let _ = tx.send(ev);
                repaint_ctx.request_repaint();
            });
        });
    }

    fn poll_worker(&mut self) {
        let mut events = Vec::new();
        if let Some(rx) = &self.worker_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }

        let mut finished = false;
        for ev in events {
            match ev {
                WorkerEvent::ItemStarted { path } => {
                    if let Some(item) = self.queue.iter_mut().find(|i| i.path == path) {
                        item.state = ItemState::Converting;
                        item.detail = "Converting...".to_string();
                    }
                }
                WorkerEvent::ItemFinished { path, result } => {
                    if let Some(item) = self.queue.iter_mut().find(|i| i.path == path) {
                        match result {
                            Ok((out_path, summary)) => {
                                if let Some(opts) = &self.active_options {
                                    record_success(item, out_path, summary, opts, &self.settings);
                                } else {
                                    item.state = ItemState::Done;
                                }
                            }
                            Err(err) => {
                                item.state = ItemState::Failed;
                                item.detail = err;
                            }
                        }
                    }
                }
                WorkerEvent::Log(msg) => self.log(msg),
                WorkerEvent::Progress { done, total } => {
                    self.progress_done = done;
                    self.progress_total = total;
                }
                WorkerEvent::Finished {
                    succeeded,
                    failed,
                    cancelled,
                } => {
                    finished = true;
                    if cancelled {
                        self.status_banner = Some((
                            format!("Cancelled · {succeeded} done, {failed} failed"),
                            COLOR_WARN,
                        ));
                        self.log(format!("Cancelled ({succeeded} succeeded, {failed} failed)."));
                    } else if failed > 0 {
                        self.has_log_errors = true;
                        self.show_log = true;
                        self.status_banner = Some((
                            format!("Completed with {failed} error(s) · {succeeded} succeeded"),
                            COLOR_DANGER,
                        ));
                        self.log(format!(
                            "Finished with errors: {succeeded} succeeded, {failed} failed."
                        ));
                    } else {
                        self.status_banner = Some((
                            format!("Completed · {succeeded} texture(s) converted"),
                            COLOR_SUCCESS,
                        ));
                        self.log(format!("Completed: {succeeded} texture(s) converted."));
                    }
                }
            }
        }

        if finished {
            self.is_running = false;
            self.worker_rx = None;
            self.cancel_token = None;
            self.active_options = None;
        }
    }

    fn open_settings(&mut self, tab: SettingsTab) {
        self.settings_draft = Some(SettingsDraft::from_settings(&self.settings));
        self.settings_tab = tab;
        self.show_settings = true;
    }

    fn render_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }

        let screen = ctx.screen_rect();

        // Dimmed backdrop strictly BEHIND the Settings modal (Order::Middle)
        // and consuming pointer events so background controls cannot be clicked through it.
        egui::Area::new(egui::Id::new("settings_backdrop_area"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .interactable(true)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(0x08, 0x0A, 0x0E, 175),
                );
            });

        let modal_w = (screen.width() - 36.0).clamp(480.0, 580.0);
        let modal_h = (screen.height() - 56.0).clamp(460.0, 580.0);

        let mut save_clicked = false;
        let mut cancel_clicked = false;
        let mut run_selftest_clicked = false;

        // Settings dialog strictly IN FRONT of backdrop (Order::Foreground) so it is never dimmed
        // and renders immediately on the first click without an extra window sizing frame.
        egui::Area::new(egui::Id::new("settings_modal_area"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .interactable(true)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(COLOR_SURFACE)
                    .stroke(Stroke::new(1.0_f32, COLOR_BORDER_STRONG))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::same(20))
                    .show(ui, |ui| {
                        let inner_w = modal_w - 40.0;
                        let inner_h = modal_h - 40.0;
                        ui.set_min_size(Vec2::new(inner_w, inner_h));
                        ui.set_max_size(Vec2::new(inner_w, inner_h));

                        // Clean unified custom header
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Settings")
                                    .size(16.0)
                                    .strong()
                                    .color(COLOR_TEXT),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if window_control_btn(ui, "×", true).clicked() {
                                    cancel_clicked = true;
                                }
                            });
                        });

                        ui.add_space(12.0);

                        // Crisp pill tab bar
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for (tab, label) in [
                                (SettingsTab::General, "General"),
                                (SettingsTab::RenderMan, "RenderMan / OIIO"),
                                (SettingsTab::Patterns, "Patterns"),
                                (SettingsTab::Environment, "Environment"),
                            ] {
                                let active = self.settings_tab == tab;
                                let btn = egui::Button::new(
                                    RichText::new(label)
                                        .size(12.5)
                                        .color(if active { Color32::WHITE } else { COLOR_MUTED }),
                                )
                                .fill(if active {
                                    COLOR_PRIMARY
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if active {
                                        COLOR_PRIMARY
                                    } else {
                                        Color32::TRANSPARENT
                                    },
                                ))
                                .corner_radius(CornerRadius::same(4))
                                .min_size(Vec2::new(0.0, 28.0));
                                if ui.add(btn).clicked() {
                                    self.settings_tab = tab;
                                }
                            }
                        });

                        ui.add_space(10.0);
                        draw_hairline(ui, COLOR_HAIRLINE);
                        ui.add_space(14.0);

                        let Some(draft) = &mut self.settings_draft else {
                            return;
                        };

                        let scroll_h = (inner_h - 144.0).max(240.0);
                        let label_col_w = 136.0;
                        let field_w = (inner_w - label_col_w - 22.0).max(260.0);
                        let browse_field_w = (field_w - 78.0).max(180.0);

                        egui::ScrollArea::vertical()
                            .id_salt("settings_body_scroll")
                            .max_height(scroll_h)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(10.0, 11.0);
                                match self.settings_tab {
                                    SettingsTab::General => {
                                        setting_row(ui, label_col_w, "Default renderer", |ui| {
                                            egui::ComboBox::from_id_salt("default_renderer_combo")
                                                .width(240.0)
                                                .selected_text(draft.default_renderer.label())
                                                .show_ui(ui, |ui| {
                                                    for fmt in TargetFormat::ALL {
                                                        ui.selectable_value(
                                                            &mut draft.default_renderer,
                                                            fmt,
                                                            fmt.label(),
                                                        );
                                                    }
                                                });
                                        });

                                        setting_row(ui, label_col_w, "Parallel workers", |ui| {
                                            ui.add_sized(
                                                [64.0, 26.0],
                                                egui::DragValue::new(&mut draft.batch_size)
                                                    .range(1..=64),
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Compression", |ui| {
                                            modern_checkbox(
                                                ui,
                                                &mut draft.use_compression,
                                                "Enable compression (DWAA Arnold / RenderMan)",
                                            );
                                        });

                                        setting_row(ui, label_col_w, "TIF / TIFF color", |ui| {
                                            modern_checkbox(
                                                ui,
                                                &mut draft.tif_srgb,
                                                "Treat TIF/TIFF color maps as sRGB",
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Verification", |ui| {
                                            modern_checkbox(
                                                ui,
                                                &mut draft.verify_outputs,
                                                "Verify written textures via oiiotool --info -v",
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Output directory", |ui| {
                                            ui.add_sized(
                                                [browse_field_w, 28.0],
                                                egui::TextEdit::singleline(&mut draft.output_dir)
                                                    .hint_text("Blank = next to source image")
                                                    .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                            if slate_button(ui, "Browse", Vec2::new(68.0, 28.0))
                                                .clicked()
                                                && let Some(dir) = rfd::FileDialog::new()
                                                    .set_title("Select Output Directory")
                                                    .pick_folder()
                                            {
                                                draft.output_dir =
                                                    dir.to_string_lossy().to_string();
                                            }
                                        });

                                        setting_row(ui, label_col_w, "OCIO config", |ui| {
                                            ui.add_sized(
                                                [browse_field_w, 28.0],
                                                egui::TextEdit::singleline(
                                                    &mut draft.ocio_config_override,
                                                )
                                                .hint_text("Blank = Auto ($OCIO / RenderMan)")
                                                .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                            if slate_button(ui, "Browse", Vec2::new(68.0, 28.0))
                                                .clicked()
                                                && let Some(file) = rfd::FileDialog::new()
                                                    .set_title("Select config.ocio")
                                                    .add_filter("OCIO Config", &["ocio"])
                                                    .pick_file()
                                            {
                                                draft.ocio_config_override =
                                                    file.to_string_lossy().to_string();
                                            }
                                        });
                                    }

                                    SettingsTab::RenderMan => {
                                        setting_row(ui, label_col_w, "Backend", |ui| {
                                            egui::ComboBox::from_id_salt("settings_rm_backend")
                                                .width(310.0)
                                                .selected_text(draft.rm_backend.label())
                                                .show_ui(ui, |ui| {
                                                    for b in RenderManBackend::ALL {
                                                        ui.selectable_value(
                                                            &mut draft.rm_backend,
                                                            b,
                                                            b.label(),
                                                        );
                                                    }
                                                });
                                        });

                                        setting_row(ui, label_col_w, "EXR compression", |ui| {
                                            egui::ComboBox::from_id_salt("settings_rm_comp")
                                                .width(120.0)
                                                .selected_text(&draft.rm_compression)
                                                .show_ui(ui, |ui| {
                                                    for c in [
                                                        "zip", "zips", "piz", "pxr24", "rle",
                                                        "dwaa", "dwab", "none",
                                                    ] {
                                                        ui.selectable_value(
                                                            &mut draft.rm_compression,
                                                            c.to_string(),
                                                            c,
                                                        );
                                                    }
                                                });
                                        });

                                        setting_row(ui, label_col_w, "DWAA level", |ui| {
                                            ui.add_sized(
                                                [68.0, 26.0],
                                                egui::DragValue::new(&mut draft.rm_dwa_level)
                                                    .range(0.0..=500.0)
                                                    .speed(1.0),
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Wrap S / T", |ui| {
                                            egui::ComboBox::from_id_salt("wrap_s_combo")
                                                .width(110.0)
                                                .selected_text(&draft.rm_wrap_s)
                                                .show_ui(ui, |ui| {
                                                    for w in
                                                        ["periodic", "clamp", "black", "mirror"]
                                                    {
                                                        ui.selectable_value(
                                                            &mut draft.rm_wrap_s,
                                                            w.to_string(),
                                                            w,
                                                        );
                                                    }
                                                });
                                            egui::ComboBox::from_id_salt("wrap_t_combo")
                                                .width(110.0)
                                                .selected_text(&draft.rm_wrap_t)
                                                .show_ui(ui, |ui| {
                                                    for w in
                                                        ["periodic", "clamp", "black", "mirror"]
                                                    {
                                                        ui.selectable_value(
                                                            &mut draft.rm_wrap_t,
                                                            w.to_string(),
                                                            w,
                                                        );
                                                    }
                                                });
                                        });

                                        setting_row(ui, label_col_w, "Resize pow2", |ui| {
                                            modern_checkbox(
                                                ui,
                                                &mut draft.rm_resize,
                                                "Resize to power-of-2",
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Channel optimize", |ui| {
                                            modern_checkbox(
                                                ui,
                                                &mut draft.rm_optimize_channels,
                                                "opaque / constant-color / monochrome detect",
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Output naming", |ui| {
                                            modern_checkbox(
                                                ui,
                                                &mut draft.rm_keep_source_ext,
                                                "Keep source extension (e.g. foo.png.tex)",
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Filter override", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(&mut draft.rm_filter)
                                                    .hint_text(
                                                        "Blank = catmull-rom / gaussian / box",
                                                    )
                                                    .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });

                                        ui.add_space(6.0);
                                        draw_hairline(ui, COLOR_HAIRLINE);
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("BUMP ROUGHNESS (.B2R)")
                                                .size(10.5)
                                                .strong()
                                                .color(COLOR_DIM),
                                        );

                                        setting_row(ui, label_col_w, "Scale factor", |ui| {
                                            ui.add_sized(
                                                [68.0, 26.0],
                                                egui::DragValue::new(&mut draft.rm_bump_scale)
                                                    .range(0.01..=50.0)
                                                    .speed(0.1),
                                            );
                                        });

                                        setting_row(ui, label_col_w, "Polarity", |ui| {
                                            ui.spacing_mut().item_spacing.x = 12.0;
                                            modern_checkbox(ui, &mut draft.rm_bump_invert, "Invert");
                                            modern_checkbox(
                                                ui,
                                                &mut draft.rm_bump_invert_u,
                                                "Invert U",
                                            );
                                            modern_checkbox(
                                                ui,
                                                &mut draft.rm_bump_invert_v,
                                                "Invert V",
                                            );
                                            modern_checkbox(
                                                ui,
                                                &mut draft.rm_bump_refit,
                                                "Refit (txmake)",
                                            );
                                        });
                                    }

                                    SettingsTab::Patterns => {
                                        ui.label(
                                            RichText::new("SUFFIX PATTERNS")
                                                .size(10.5)
                                                .strong()
                                                .color(COLOR_DIM),
                                        );
                                        setting_row(ui, label_col_w, "raw", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(&mut draft.raw_pattern)
                                                    .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });
                                        setting_row(ui, label_col_w, "lin_srgb", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(
                                                    &mut draft.lin_srgb_pattern,
                                                )
                                                .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });
                                        setting_row(ui, label_col_w, "acescg", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(
                                                    &mut draft.acescg_pattern,
                                                )
                                                .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });
                                        setting_row(ui, label_col_w, "srgb_texture", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(
                                                    &mut draft.srgb_texture_pattern,
                                                )
                                                .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });

                                        ui.add_space(6.0);
                                        draw_hairline(ui, COLOR_HAIRLINE);
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("CUSTOM NAME SUBSTRINGS (COMMA-SEPARATED)")
                                                .size(10.5)
                                                .strong()
                                                .color(COLOR_DIM),
                                        );
                                        setting_row(ui, label_col_w, "raw", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(&mut draft.custom_raw)
                                                    .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });
                                        setting_row(ui, label_col_w, "lin_srgb", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(
                                                    &mut draft.custom_lin_srgb,
                                                )
                                                .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });
                                        setting_row(ui, label_col_w, "acescg", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(
                                                    &mut draft.custom_acescg,
                                                )
                                                .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });
                                        setting_row(ui, label_col_w, "srgb_texture", |ui| {
                                            ui.add_sized(
                                                [field_w, 28.0],
                                                egui::TextEdit::singleline(
                                                    &mut draft.custom_srgb_texture,
                                                )
                                                .margin(egui::Margin::symmetric(8, 5)),
                                            );
                                        });
                                        ui.add_space(4.0);
                                    }

                                    SettingsTab::Environment => {
                                        let role_w = 96.0;
                                        let var_w = 136.0;
                                        let ov_w = (inner_w - role_w - var_w - 36.0).max(190.0);

                                        ui.label(
                                            RichText::new(
                                                "Leave override blank to read from system environment or auto-detect RenderMan.",
                                            )
                                            .size(11.5)
                                            .color(COLOR_MUTED),
                                        );

                                        ui.horizontal(|ui| {
                                            left_label(ui, role_w, "ROLE", COLOR_DIM, 10.0);
                                            left_label(ui, var_w, "ENV VAR", COLOR_DIM, 10.0);
                                            left_label(ui, ov_w, "OVERRIDE PATH", COLOR_DIM, 10.0);
                                        });

                                        let rows = [
                                            (
                                                "IMAKETX",
                                                &mut draft.env_imaketx,
                                                &mut draft.override_imaketx,
                                            ),
                                            (
                                                "ARNOLD",
                                                &mut draft.env_arnold,
                                                &mut draft.override_arnold,
                                            ),
                                            (
                                                "OIIOTOOL",
                                                &mut draft.env_oiiotool,
                                                &mut draft.override_oiiotool,
                                            ),
                                            (
                                                "RENDERMAN",
                                                &mut draft.env_renderman,
                                                &mut draft.override_renderman,
                                            ),
                                            (
                                                "OCIO",
                                                &mut draft.env_ocio,
                                                &mut draft.override_ocio,
                                            ),
                                            ("HFS", &mut draft.env_hfs, &mut draft.override_hfs),
                                        ];
                                        for (role, name, ov) in rows {
                                            ui.horizontal(|ui| {
                                                left_label(ui, role_w, role, COLOR_LABEL, 12.0);
                                                ui.add_sized(
                                                    [var_w, 28.0],
                                                    egui::TextEdit::singleline(name)
                                                        .margin(egui::Margin::symmetric(8, 5)),
                                                );
                                                ui.add_sized(
                                                    [ov_w, 28.0],
                                                    egui::TextEdit::singleline(ov)
                                                        .margin(egui::Margin::symmetric(8, 5)),
                                                );
                                            });
                                        }

                                        ui.add_space(4.0);
                                        let rman = detect_renderman_for_settings(&self.settings);
                                        let ocio = resolve_ocio_info(&self.settings, &rman);
                                        let rm_label = resolve_renderman_tool(&self.settings)
                                            .map(|r| {
                                                format!("{} ({})", r.kind.label(), r.binary.display())
                                            })
                                            .unwrap_or_else(|| "<Not found>".to_string());
                                        let ocio_label = ocio
                                            .path
                                            .as_ref()
                                            .map(|p| {
                                                format!(
                                                    "{} ({} -> {})",
                                                    p.display(),
                                                    ocio.source,
                                                    ocio.target_canonical_name()
                                                )
                                            })
                                            .unwrap_or_else(|| "<Not set>".to_string());

                                        Frame::new()
                                            .fill(COLOR_BG)
                                            .stroke(Stroke::new(1.0_f32, COLOR_HAIRLINE))
                                            .corner_radius(CornerRadius::same(4))
                                            .inner_margin(egui::Margin::same(10))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "RenderMan: {rm_label}"
                                                    ))
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(COLOR_MUTED),
                                                );
                                                ui.label(
                                                    RichText::new(format!(
                                                        "OCIO:      {ocio_label}"
                                                    ))
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(COLOR_MUTED),
                                                );
                                            });
                                    }
                                }
                            });

                        // Footer pinned cleanly at bottom
                        ui.add_space(12.0);
                        draw_hairline(ui, COLOR_HAIRLINE);
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, "Save", Vec2::new(92.0, 32.0)).clicked() {
                                save_clicked = true;
                            }
                            if slate_button(ui, "Cancel", Vec2::new(82.0, 32.0)).clicked() {
                                cancel_clicked = true;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.add_space(4.0);
                                if slate_button(ui, "Run Self-Test", Vec2::new(116.0, 32.0))
                                    .clicked()
                                {
                                    run_selftest_clicked = true;
                                }
                            });
                        });
                    });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel_clicked = true;
        }

        if save_clicked {
            if let Some(draft) = self.settings_draft.take() {
                draft.apply_to(&mut self.settings);
                match self.settings.save() {
                    Ok(()) => {
                        self.status_banner = Some(("Settings saved.".into(), COLOR_SUCCESS));
                        self.log("Settings saved.");
                    }
                    Err(e) => {
                        self.status_banner =
                            Some((format!("Error saving settings: {e}"), COLOR_DANGER));
                        self.log(format!("Error saving settings: {e}"));
                    }
                }
                self.refresh_connections();
                let env_str = format_env_status(&self.settings);
                self.log(env_str);
                self.refresh_items();
            }
            self.show_settings = false;
            ctx.request_repaint();
        } else if cancel_clicked {
            self.show_settings = false;
            self.settings_draft = None;
            ctx.request_repaint();
        }

        if run_selftest_clicked {
            let report = run_selftest(&self.settings);
            self.log("── Self-Test Results ──");
            for line in &report.lines {
                self.log(line);
            }
            self.show_log = true;
            if report.ok() {
                self.status_banner = Some((
                    format!("Self-test passed ({} checks).", report.passed),
                    COLOR_SUCCESS,
                ));
            } else {
                self.has_log_errors = true;
                self.status_banner = Some((
                    format!(
                        "Self-test failed ({} passed, {} failed).",
                        report.passed, report.failed
                    ),
                    COLOR_DANGER,
                ));
            }
            ctx.request_repaint();
        }
    }
}

impl eframe::App for TxConverterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        self.handle_dropped_files(ctx);

        let mut options_changed = false;
        let mut open_env_settings = false;

        // Outer borderless window shell (opaque viewport avoids Linux X11/Wayland
        // transparent-surface double-click / frame-presentation glitches).
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let outer_rect = ui.max_rect();

                let painter = ui.painter();
                painter.rect(
                    outer_rect,
                    CornerRadius::ZERO,
                    COLOR_BG,
                    Stroke::new(1.0_f32, COLOR_BORDER),
                    StrokeKind::Inside,
                );

                if !self.show_settings {
                    handle_frameless_resize(ctx, outer_rect);
                }

                let content_rect = outer_rect.shrink(1.0);
                ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);

                    // ── 1) Custom Frameless Title Bar ──
                    // Keep the drag zone strictly on the left/empty title area so it NEVER
                    // overlaps or steals clicks from Log / Settings / Minimize / Close!
                    let title_rect = Rect::from_min_size(
                        content_rect.min,
                        Vec2::new(content_rect.width(), 48.0),
                    );
                    let buttons_reserve_w = 240.0;
                    let drag_zone = Rect::from_min_max(
                        Pos2::new(title_rect.left() + 6.0, title_rect.top() + 6.0),
                        Pos2::new(
                            (title_rect.right() - buttons_reserve_w).max(title_rect.left() + 80.0),
                            title_rect.bottom(),
                        ),
                    );
                    if !self.show_settings
                        && ctx.input(|i| {
                            i.pointer.primary_pressed()
                                && i.pointer.interact_pos().is_some_and(|p| drag_zone.contains(p))
                        })
                    {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }

                    ui.scope_builder(
                        egui::UiBuilder::new().max_rect(title_rect.shrink2(Vec2::new(20.0, 0.0))),
                        |ui| {
                            ui.centered_and_justified(|ui| {
                                ui.horizontal(|ui| {
                                    if let Some(ref tex) = self.logo_texture {
                                        ui.add(
                                            egui::Image::new(tex)
                                                .fit_to_exact_size(Vec2::splat(24.0))
                                                .corner_radius(CornerRadius::same(4)),
                                        );
                                    }
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new("TX CONVERTER")
                                            .size(14.5)
                                            .strong()
                                            .color(COLOR_TEXT),
                                    );
                                    ui.label(RichText::new("v2.0.0").size(11.5).color(COLOR_DIM));

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if window_control_btn(ui, "×", true).clicked() {
                                                ctx.send_viewport_cmd(ViewportCommand::Close);
                                            }
                                            if window_control_btn(ui, "−", false).clicked() {
                                                ctx.send_viewport_cmd(ViewportCommand::Minimized(
                                                    true,
                                                ));
                                            }

                                            let (sep_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(10.0, 16.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().line_segment(
                                                [
                                                    Pos2::new(sep_rect.center().x, sep_rect.top()),
                                                    Pos2::new(
                                                        sep_rect.center().x,
                                                        sep_rect.bottom(),
                                                    ),
                                                ],
                                                Stroke::new(1.0_f32, COLOR_BORDER),
                                            );

                                            if header_action_btn(ui, "Settings", false).clicked() {
                                                self.open_settings(SettingsTab::General);
                                            }
                                            let log_label = if self.has_log_errors {
                                                "Log !"
                                            } else if self.show_log {
                                                "Log"
                                            } else {
                                                "Show Log"
                                            };
                                            if header_action_btn(ui, log_label, self.has_log_errors)
                                                .clicked()
                                            {
                                                self.show_log = !self.show_log;
                                                if self.show_log {
                                                    self.has_log_errors = false;
                                                }
                                            }
                                        },
                                    );
                                });
                            });
                        },
                    );

                    ui.advance_cursor_after_rect(title_rect);
                    draw_hairline(ui, COLOR_HAIRLINE);

                    // ── 2) Full-Width 3-Tab Renderer Strip ──
                    let body_w = (content_rect.width() - 40.0).max(260.0);
                    let card_inner_w = (body_w - 24.0).max(200.0);
                    Frame::new()
                        .fill(Color32::TRANSPARENT)
                        .inner_margin(egui::Margin::symmetric(20, 0))
                        .show(ui, |ui| {
                            ui.set_min_width(body_w);
                            ui.set_max_width(body_w);
                            let tab_width = body_w / 3.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for fmt in TargetFormat::ALL {
                                    let selected = self.target == fmt;
                                    if renderer_tab(ui, fmt.label(), selected, tab_width).clicked()
                                        && !selected
                                    {
                                        self.target = fmt;
                                        options_changed = true;
                                    }
                                }
                            });
                        });
                    draw_hairline(ui, COLOR_HAIRLINE);

                    // ── 3) Bottom Pinned Action Bar + Strictly Bounded Middle Body ──
                    let body_top = ui.cursor().top();
                    let has_progress = self.is_running || self.progress_total > 0;
                    let has_banner = self.status_banner.is_some();
                    let bottom_h = 66.0
                        + if has_progress { 14.0 } else { 0.0 }
                        + if has_banner { 22.0 } else { 0.0 };

                    let bottom_rect = Rect::from_min_max(
                        Pos2::new(
                            content_rect.left(),
                            (content_rect.bottom() - bottom_h).max(body_top + 120.0),
                        ),
                        content_rect.max,
                    );
                    let middle_rect = Rect::from_min_max(
                        Pos2::new(content_rect.left(), body_top),
                        Pos2::new(content_rect.right(), bottom_rect.top()),
                    );
                    let body_rect = Rect::from_min_max(
                        Pos2::new(middle_rect.left() + 20.0, middle_rect.top() + 14.0),
                        Pos2::new(middle_rect.right() - 20.0, middle_rect.bottom() - 6.0),
                    );

                    // Middle Body (strictly fixed width; ONLY Textures and Log scroll internally)
                    ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
                        ui.set_min_width(body_w);
                        ui.set_max_width(body_w);

                        // Source path + Choose Folder
                        ui.horizontal(|ui| {
                            ui.set_min_width(body_w);
                            ui.set_max_width(body_w);
                            let btn_w = 116.0;
                            let input_w = (body_w - btn_w - 8.0).max(160.0);
                            let resp = ui.add_sized(
                                [input_w, 34.0],
                                egui::TextEdit::singleline(&mut self.folder_path)
                                    .hint_text("/path/to/textures/folder/ or drop files here...")
                                    .margin(egui::Margin::symmetric(10, 8)),
                            );
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                self.scan_folder(true);
                            }
                            if slate_button(ui, "Choose Folder", Vec2::new(btn_w, 34.0)).clicked() {
                                self.pick_folder();
                            }
                        });

                        ui.add_space(10.0);

                        // Subfolders + Load Textures
                        ui.horizontal(|ui| {
                            ui.set_min_width(body_w);
                            ui.set_max_width(body_w);
                            modern_checkbox(
                                ui,
                                &mut self.include_subfolders,
                                "Include Subfolders",
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if slate_button(ui, "Load Textures", Vec2::new(116.0, 30.0))
                                        .clicked()
                                    {
                                        self.scan_folder(true);
                                    }
                                },
                            );
                        });

                        ui.add_space(12.0);

                        // Everyday Options Strip (strictly bounded to body_w so switching
                        // renderers NEVER expands the layout or tables below)
                        ui.label(
                            RichText::new("OPTIONS")
                                .size(10.5)
                                .strong()
                                .color(COLOR_DIM),
                        );
                        ui.add_space(6.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(body_w, 0.0),
                            egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                            |ui| {
                                ui.set_max_width(body_w);
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                if self.target == TargetFormat::RenderManTex
                                    && toggle_chip(
                                        ui,
                                        &mut self.use_renderman_bumprough,
                                        "Bump Rough",
                                    )
                                {
                                    options_changed = true;
                                }
                                if toggle_chip(ui, &mut self.hdri_mode, "HDRI 32f") {
                                    options_changed = true;
                                }
                                if toggle_chip(ui, &mut self.env_latlong, "Env LatLong") {
                                    options_changed = true;
                                }
                                if toggle_chip(ui, &mut self.add_suffix, "Add Suffix") {
                                    options_changed = true;
                                }
                                if toggle_chip_with_tooltip(
                                    ui,
                                    &mut self.rename_to_acescg,
                                    "Rename to _acescg",
                                    "Replace the color space suffix on converted output filenames with _acescg",
                                ) {
                                    options_changed = true;
                                }
                            },
                        );

                        ui.add_space(12.0);

                        // Allocate exact remaining height cleanly between Main Card and Log Card
                        let avail_for_cards = ui.available_height().max(120.0);
                        let (main_section_h, log_section_h) = if self.show_log {
                            let log_h = (avail_for_cards * 0.36).clamp(112.0, 168.0);
                            let main_h = (avail_for_cards - log_h - 10.0).max(96.0);
                            (main_h, log_h)
                        } else {
                            (avail_for_cards, 0.0)
                        };

                        // ── Startup Connections OR Textures List ──
                        let main_card_inner_h = (main_section_h - 38.0).max(60.0);
                        if self.queue.is_empty() {
                            let connected = self.connections.iter().filter(|c| c.connected).count();
                            let total = self.connections.len();

                            ui.horizontal(|ui| {
                                ui.set_min_width(body_w);
                                ui.set_max_width(body_w);
                                ui.label(
                                    RichText::new("CONNECTIONS")
                                        .size(10.5)
                                        .strong()
                                        .color(COLOR_DIM),
                                );
                                let count_color = if connected == total {
                                    COLOR_SUCCESS
                                } else if connected > 0 {
                                    COLOR_WARN
                                } else {
                                    COLOR_DANGER
                                };
                                ui.label(
                                    RichText::new(format!("{connected}/{total} ready"))
                                        .size(11.0)
                                        .color(count_color),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(4.0);
                                        if subtle_mini_btn(ui, "Re-check").clicked() {
                                            self.refresh_connections();
                                            let env_str = format_env_status(&self.settings);
                                            self.log(env_str);
                                        }
                                    },
                                );
                            });
                            ui.add_space(6.0);

                            Frame::new()
                                .fill(COLOR_SURFACE)
                                .stroke(Stroke::new(1.0_f32, COLOR_HAIRLINE))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(egui::Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.set_min_width(card_inner_w);
                                    ui.set_max_width(card_inner_w);
                                    ui.set_min_height(main_card_inner_h);
                                    ui.set_max_height(main_card_inner_h);

                                    egui::ScrollArea::vertical()
                                        .id_salt("connections_scroll")
                                        .auto_shrink([false, false])
                                        .max_height(main_card_inner_h)
                                        .show(ui, |ui| {
                                            ui.set_min_width(card_inner_w);
                                            ui.set_max_width(card_inner_w);
                                            let conn_len = self.connections.len();
                                            for (i, check) in self.connections.iter().enumerate() {
                                                if connection_status_row(ui, check, card_inner_w)
                                                    .clicked()
                                                {
                                                    open_env_settings = true;
                                                }
                                                if i + 1 < conn_len {
                                                    draw_hairline_width(
                                                        ui,
                                                        card_inner_w,
                                                        COLOR_HAIRLINE,
                                                    );
                                                }
                                            }

                                            ui.add_space(10.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(
                                                        "Drop textures, a folder, or a scene file anywhere to start",
                                                    )
                                                    .size(11.5)
                                                    .color(COLOR_DIM),
                                                );
                                            });
                                        });
                                });
                        } else {
                            ui.horizontal(|ui| {
                                ui.set_min_width(body_w);
                                ui.set_max_width(body_w);
                                ui.label(
                                    RichText::new(format!("TEXTURES ({})", self.queue.len()))
                                        .size(10.5)
                                        .strong()
                                        .color(COLOR_DIM),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if !self.is_running {
                                            if subtle_mini_btn(ui, "Clear").clicked() {
                                                self.queue.clear();
                                                self.status_banner = None;
                                                self.progress_done = 0;
                                                self.progress_total = 0;
                                            }
                                            if subtle_mini_btn(ui, "Refresh").clicked() {
                                                self.refresh_items();
                                            }
                                        }
                                    },
                                );
                            });
                            ui.add_space(6.0);

                            Frame::new()
                                .fill(COLOR_SURFACE)
                                .stroke(Stroke::new(1.0_f32, COLOR_HAIRLINE))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(egui::Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.set_min_width(card_inner_w);
                                    ui.set_max_width(card_inner_w);
                                    ui.set_min_height(main_card_inner_h);
                                    ui.set_max_height(main_card_inner_h);

                                    let mut cs_edited = false;
                                    let row_w = (card_inner_w - 12.0).max(200.0);
                                    egui::ScrollArea::vertical()
                                        .id_salt("textures_scroll")
                                        .auto_shrink([false, false])
                                        .max_height(main_card_inner_h)
                                        .show(ui, |ui| {
                                            ui.set_min_width(row_w);
                                            ui.set_max_width(row_w);
                                            let len = self.queue.len();
                                            for (idx, item) in self.queue.iter_mut().enumerate() {
                                                ui.horizontal(|ui| {
                                                    ui.set_min_width(row_w);
                                                    ui.set_max_width(row_w);
                                                    ui.set_min_height(30.0);
                                                    let combo_w = 152.0;
                                                    let status_w = 96.0;
                                                    let name_w =
                                                        (row_w - combo_w - status_w - 20.0)
                                                            .max(120.0);
                                                    let name_resp = ui
                                                        .allocate_ui_with_layout(
                                                            Vec2::new(name_w, 24.0),
                                                            egui::Layout::left_to_right(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.set_min_width(name_w);
                                                                ui.set_max_width(name_w);
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(
                                                                            item.file_name(),
                                                                        )
                                                                        .color(COLOR_TEXT)
                                                                        .size(12.5),
                                                                    )
                                                                    .truncate(),
                                                                )
                                                            },
                                                        )
                                                        .inner;
                                                    name_resp.on_hover_text(format!(
                                                        "Source: {}\nOutput: {}",
                                                        item.path.display(),
                                                        item.output_path.display()
                                                    ));

                                                    let cs_label = if item.cs_auto {
                                                        format!(
                                                            "{} · auto",
                                                            item.color_space.short_label()
                                                        )
                                                    } else {
                                                        item.color_space.short_label().to_string()
                                                    };
                                                    let prev_cs = item.color_space;
                                                    let combo = egui::ComboBox::from_id_salt((
                                                        "row_cs", idx,
                                                    ))
                                                    .width(combo_w)
                                                    .selected_text(
                                                        RichText::new(cs_label)
                                                            .size(12.0)
                                                            .color(COLOR_LABEL),
                                                    )
                                                    .show_ui(ui, |ui| {
                                                        for cs in ColorSpace::ALL {
                                                            ui.selectable_value(
                                                                &mut item.color_space,
                                                                cs,
                                                                cs.short_label(),
                                                            );
                                                        }
                                                    });
                                                    combo.response.on_hover_text(&item.cs_reason);
                                                    if item.color_space != prev_cs {
                                                        item.cs_auto = false;
                                                        item.cs_reason = "manually set".to_string();
                                                        cs_edited = true;
                                                    }

                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            let status_color = match item.state {
                                                                ItemState::Pending => COLOR_MUTED,
                                                                ItemState::UpToDate
                                                                | ItemState::Done => COLOR_SUCCESS,
                                                                ItemState::NeedsUpdate => {
                                                                    COLOR_WARN
                                                                }
                                                                ItemState::Converting => {
                                                                    COLOR_PRIMARY
                                                                }
                                                                ItemState::Failed
                                                                | ItemState::Collision => {
                                                                    COLOR_DANGER
                                                                }
                                                            };
                                                            let status_resp = ui.label(
                                                                RichText::new(item.state.label())
                                                                    .size(12.0)
                                                                    .color(status_color),
                                                            );
                                                            if !item.detail.is_empty() {
                                                                status_resp
                                                                    .on_hover_text(&item.detail);
                                                            }
                                                        },
                                                    );
                                                });

                                                if idx + 1 < len {
                                                    draw_hairline_width(ui, row_w, COLOR_HAIRLINE);
                                                }
                                            }
                                        });

                                    if cs_edited {
                                        options_changed = true;
                                    }
                                });
                        }

                        // ── Clean Scrollable Log Card ──
                        if self.show_log {
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.set_min_width(body_w);
                                ui.set_max_width(body_w);
                                ui.label(
                                    RichText::new("LOG")
                                        .size(10.5)
                                        .strong()
                                        .color(COLOR_DIM),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if subtle_mini_btn(ui, "Clear").clicked() {
                                            self.log_text.clear();
                                        }
                                        if subtle_mini_btn(ui, "Copy").clicked() {
                                            ui.ctx().copy_text(self.log_text.clone());
                                        }
                                    },
                                );
                            });
                            ui.add_space(5.0);

                            let log_inner_h = (log_section_h - 38.0).max(58.0);
                            Frame::new()
                                .fill(COLOR_SURFACE)
                                .stroke(Stroke::new(1.0_f32, COLOR_HAIRLINE))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(egui::Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.set_min_width(card_inner_w);
                                    ui.set_max_width(card_inner_w);
                                    ui.set_min_height(log_inner_h);
                                    ui.set_max_height(log_inner_h);
                                    egui::ScrollArea::vertical()
                                        .id_salt("env_log_scroll")
                                        .auto_shrink([false, false])
                                        .max_height(log_inner_h)
                                        .stick_to_bottom(true)
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::TextEdit::multiline(&mut self.log_text)
                                                    .font(TextStyle::Monospace)
                                                    .text_color(COLOR_LABEL)
                                                    .frame(false)
                                                    .desired_width(card_inner_w - 8.0)
                                                    .desired_rows(3)
                                                    .interactive(false),
                                            );
                                        });
                                });
                        }
                    });

                    // ── 4) Pinned Bottom CTA Bar (always visible, never clipped!) ──
                    ui.scope_builder(egui::UiBuilder::new().max_rect(bottom_rect), |ui| {
                        Frame::new()
                            .fill(COLOR_BG)
                            .inner_margin(egui::Margin::symmetric(20, 10))
                            .show(ui, |ui| {
                                ui.set_min_width(body_w);
                                ui.set_max_width(body_w);
                                if has_progress {
                                    let frac = if self.progress_total > 0 {
                                        self.progress_done as f32 / self.progress_total as f32
                                    } else {
                                        0.0
                                    };
                                    ui.add(
                                        egui::ProgressBar::new(frac)
                                            .desired_width(body_w)
                                            .desired_height(4.0)
                                            .animate(self.is_running),
                                    );
                                    ui.add_space(6.0);
                                }

                                if let Some((ref msg, color)) = self.status_banner {
                                    ui.label(RichText::new(msg).size(11.5).color(color));
                                    ui.add_space(6.0);
                                }

                                ui.horizontal(|ui| {
                                    ui.set_min_width(body_w);
                                    ui.set_max_width(body_w);
                                    if self.is_running {
                                        let cancel_btn = egui::Button::new(
                                            RichText::new("Cancel Active Conversion")
                                                .size(13.5)
                                                .color(Color32::WHITE)
                                                .strong(),
                                        )
                                        .fill(COLOR_DANGER)
                                        .corner_radius(CornerRadius::same(4))
                                        .min_size(Vec2::new(body_w, 38.0));
                                        if ui.add(cancel_btn).clicked()
                                            && let Some(token) = &self.cancel_token
                                        {
                                            token.cancel();
                                            self.status_banner = Some((
                                                "Cancelling active conversions...".into(),
                                                COLOR_WARN,
                                            ));
                                            self.log(
                                                "Cancellation requested — stopping active workers.",
                                            );
                                        }
                                    } else {
                                        let has_work = !self.queue.is_empty()
                                            || !self.folder_path.trim().is_empty();
                                        let secondary_w = 104.0;
                                        let primary_w = (body_w - secondary_w - 8.0).max(160.0);

                                        let conv_updated = ui.add_enabled(
                                            has_work,
                                            egui::Button::new(
                                                RichText::new("▶  Process Textures")
                                                    .size(13.5)
                                                    .color(Color32::WHITE)
                                                    .strong(),
                                            )
                                            .fill(COLOR_PRIMARY)
                                            .corner_radius(CornerRadius::same(4))
                                            .min_size(Vec2::new(primary_w, 38.0)),
                                        );
                                        if conv_updated
                                            .on_hover_text("Convert pending and outdated textures")
                                            .clicked()
                                        {
                                            self.start_conversion(ctx, true);
                                        }

                                        let conv_all = ui.add_enabled(
                                            has_work,
                                            egui::Button::new(
                                                RichText::new("Force All")
                                                    .size(12.5)
                                                    .color(COLOR_TEXT),
                                            )
                                            .fill(COLOR_ELEVATED)
                                            .stroke(Stroke::new(1.0_f32, COLOR_BORDER))
                                            .corner_radius(CornerRadius::same(4))
                                            .min_size(Vec2::new(secondary_w, 38.0)),
                                        );
                                        if conv_all
                                            .on_hover_text("Re-convert every texture in the queue")
                                            .clicked()
                                        {
                                            self.start_conversion(ctx, false);
                                        }
                                    }
                                });
                            });
                    });
                });
            });

        if open_env_settings {
            self.open_settings(SettingsTab::Environment);
            ctx.request_repaint();
        }

        if options_changed && !self.is_running {
            self.refresh_items();
            ctx.request_repaint();
        }

        // Drag-and-drop hover overlay
        if !ctx.input(|i| i.raw.hovered_files.is_empty()) {
            let screen = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop_overlay"),
            ));
            painter.rect_filled(
                screen,
                CornerRadius::same(6),
                Color32::from_rgba_unmultiplied(0x4C, 0x74, 0xAD, 42),
            );
            painter.rect_stroke(
                screen.shrink(6.0),
                CornerRadius::same(4),
                Stroke::new(1.5_f32, COLOR_PRIMARY),
                StrokeKind::Inside,
            );
            painter.text(
                screen.center(),
                Align2::CENTER_CENTER,
                "Drop textures, folder, or scene file",
                FontId::proportional(19.0),
                Color32::WHITE,
            );
        }

        self.render_settings_modal(ctx);

        // Ensure any state change triggered on mouse-release renders immediately on the first click.
        if ctx.input(|i| i.pointer.any_released()) {
            ctx.request_repaint();
        }
    }
}

/// Pixel-exact fixed-width left-aligned label so Settings columns always line up vertically.
fn left_label(ui: &mut egui::Ui, width: f32, text: &str, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
    ui.painter().text(
        Pos2::new(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(size),
        color,
    );
}

/// Aligned two-column row for Settings panels.
fn setting_row(
    ui: &mut egui::Ui,
    label_w: f32,
    label: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        left_label(ui, label_w, label, COLOR_LABEL, 12.5);
        add_contents(ui);
    });
}

/// Crisp, rounded-square modern checkbox (never collapses into an ugly dark circle).
fn modern_checkbox(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> bool {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, COLOR_TEXT);
    let box_sz = 16.0;
    let gap = 8.0;
    let total_w = box_sz + gap + galley.size().x;
    let total_h = galley.size().y.max(box_sz) + 2.0;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::click());
    let clicked = resp.clicked();
    if clicked {
        *checked = !*checked;
    }

    let p = ui.painter();
    let cb_rect = Rect::from_center_size(
        Pos2::new(rect.left() + box_sz * 0.5, rect.center().y),
        Vec2::splat(box_sz),
    );

    let (fill, stroke) = if *checked {
        (
            if resp.hovered() {
                COLOR_PRIMARY_HOVER
            } else {
                COLOR_PRIMARY
            },
            Stroke::new(1.0_f32, COLOR_PRIMARY_HOVER),
        )
    } else {
        (
            if resp.hovered() {
                COLOR_ELEVATED
            } else {
                COLOR_INPUT
            },
            Stroke::new(
                1.2_f32,
                if resp.hovered() {
                    COLOR_PRIMARY
                } else {
                    COLOR_BORDER_STRONG
                },
            ),
        )
    };

    p.rect(cb_rect, CornerRadius::same(2), fill, stroke, StrokeKind::Inside);

    if *checked {
        let s = Stroke::new(1.9_f32, Color32::WHITE);
        let p1 = Pos2::new(cb_rect.left() + 3.6, cb_rect.center().y + 0.5);
        let p2 = Pos2::new(cb_rect.left() + 6.7, cb_rect.bottom() - 3.6);
        let p3 = Pos2::new(cb_rect.right() - 3.2, cb_rect.top() + 3.6);
        p.line_segment([p1, p2], s);
        p.line_segment([p2, p3], s);
    }

    p.galley(
        Pos2::new(cb_rect.right() + gap, rect.center().y - galley.size().y * 0.5),
        galley,
        COLOR_TEXT,
    );

    clicked
}

fn handle_frameless_resize(ctx: &egui::Context, rect: Rect) {
    let margin = 6.0;
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };

    let left = pos.x <= rect.left() + margin;
    let right = pos.x >= rect.right() - margin;
    let top = pos.y <= rect.top() + margin;
    let bottom = pos.y >= rect.bottom() - margin;

    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };

    if let Some((resize_dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
        }
    }
}

fn draw_hairline(ui: &mut egui::Ui, color: Color32) {
    draw_hairline_width(ui, ui.available_width(), color);
}

fn draw_hairline_width(ui: &mut egui::Ui, width: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(1.0), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, color);
}

fn window_control_btn(ui: &mut egui::Ui, symbol: &str, is_close: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 26.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        let fill = if is_close {
            COLOR_DANGER
        } else {
            COLOR_ELEVATED
        };
        p.rect_filled(rect, CornerRadius::same(3), fill);
    }
    let fg = if resp.hovered() && is_close {
        Color32::WHITE
    } else if resp.hovered() {
        COLOR_TEXT
    } else {
        COLOR_MUTED
    };
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        symbol,
        FontId::proportional(15.0),
        fg,
    );
    resp
}

fn header_action_btn(ui: &mut egui::Ui, label: &str, alert: bool) -> egui::Response {
    let color = if alert { COLOR_DANGER } else { COLOR_LABEL };
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(color))
            .fill(COLOR_SURFACE)
            .stroke(Stroke::new(1.0_f32, COLOR_BORDER))
            .corner_radius(CornerRadius::same(4))
            .min_size(Vec2::new(56.0, 26.0)),
    )
}

fn renderer_tab(ui: &mut egui::Ui, label: &str, selected: bool, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::click());
    let p = ui.painter();

    if selected {
        let fill_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 3.0, rect.top() + 5.0),
            Pos2::new(rect.right() - 3.0, rect.bottom() - 2.0),
        );
        p.rect_filled(fill_rect, CornerRadius::same(4), COLOR_ELEVATED);
        let underline = Rect::from_min_max(
            Pos2::new(rect.left() + 8.0, rect.bottom() - 2.0),
            Pos2::new(rect.right() - 8.0, rect.bottom()),
        );
        p.rect_filled(underline, CornerRadius::same(1), COLOR_PRIMARY);
    } else if resp.hovered() {
        let fill_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 3.0, rect.top() + 5.0),
            Pos2::new(rect.right() - 3.0, rect.bottom() - 2.0),
        );
        p.rect_filled(fill_rect, CornerRadius::same(4), COLOR_SURFACE);
    }

    let text_color = if selected {
        COLOR_TEXT
    } else if resp.hovered() {
        COLOR_LABEL
    } else {
        COLOR_MUTED
    };

    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        text_color,
    );

    resp
}

fn toggle_chip(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> bool {
    toggle_chip_with_tooltip(ui, checked, label, "")
}

fn toggle_chip_with_tooltip(
    ui: &mut egui::Ui,
    checked: &mut bool,
    label: &str,
    tooltip: &str,
) -> bool {
    let font = FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, COLOR_TEXT);
    let pad_x = 8.0;
    let box_sz = 14.0;
    let gap = 6.0;
    let total_w = pad_x * 2.0 + box_sz + gap + galley.size().x;
    let total_h = 28.0;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::click());
    let clicked = resp.clicked();
    if clicked {
        *checked = !*checked;
    }

    let p = ui.painter();
    let chip_fill = if *checked {
        COLOR_ELEVATED
    } else if resp.hovered() {
        COLOR_CARD
    } else {
        COLOR_SURFACE
    };
    let chip_border = if *checked {
        Stroke::new(1.0_f32, Color32::from_rgb(0x46, 0x5D, 0x7D))
    } else if resp.hovered() {
        Stroke::new(1.0_f32, COLOR_BORDER_STRONG)
    } else {
        Stroke::new(1.0_f32, COLOR_BORDER)
    };
    p.rect(
        rect,
        CornerRadius::same(4),
        chip_fill,
        chip_border,
        StrokeKind::Inside,
    );

    let cb_rect = Rect::from_center_size(
        Pos2::new(rect.left() + pad_x + box_sz * 0.5, rect.center().y),
        Vec2::splat(box_sz),
    );
    let (cb_fill, cb_stroke) = if *checked {
        (
            if resp.hovered() {
                COLOR_PRIMARY_HOVER
            } else {
                COLOR_PRIMARY
            },
            Stroke::new(1.0_f32, COLOR_PRIMARY_HOVER),
        )
    } else {
        (
            COLOR_INPUT,
            Stroke::new(
                1.1_f32,
                if resp.hovered() {
                    COLOR_PRIMARY
                } else {
                    COLOR_BORDER_STRONG
                },
            ),
        )
    };
    p.rect(
        cb_rect,
        CornerRadius::same(2),
        cb_fill,
        cb_stroke,
        StrokeKind::Inside,
    );
    if *checked {
        let s = Stroke::new(1.8_f32, Color32::WHITE);
        let p1 = Pos2::new(cb_rect.left() + 3.2, cb_rect.center().y + 0.4);
        let p2 = Pos2::new(cb_rect.left() + 6.0, cb_rect.bottom() - 3.2);
        let p3 = Pos2::new(cb_rect.right() - 2.8, cb_rect.top() + 3.2);
        p.line_segment([p1, p2], s);
        p.line_segment([p2, p3], s);
    }

    p.galley(
        Pos2::new(cb_rect.right() + gap, rect.center().y - galley.size().y * 0.5),
        galley,
        COLOR_TEXT,
    );

    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip);
    }
    clicked
}

fn connection_status_row(
    ui: &mut egui::Ui,
    check: &ConnectionCheck,
    row_w: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 32.0), Sense::click());
    let p = ui.painter();

    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(3), COLOR_CARD);
    }

    let (accent, badge_bg) = if check.connected {
        (COLOR_SUCCESS, COLOR_SUCCESS_SOFT)
    } else {
        (COLOR_DANGER, COLOR_DANGER_SOFT)
    };

    let cb_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0, rect.center().y),
        Vec2::splat(15.0),
    );
    p.rect(
        cb_rect,
        CornerRadius::same(2),
        if check.connected { accent } else { badge_bg },
        Stroke::new(1.1_f32, accent),
        StrokeKind::Inside,
    );

    if check.connected {
        let s = Stroke::new(1.9_f32, Color32::from_rgb(0x09, 0x10, 0x14));
        let p1 = Pos2::new(cb_rect.left() + 3.4, cb_rect.center().y + 0.4);
        let p2 = Pos2::new(cb_rect.left() + 6.5, cb_rect.bottom() - 3.6);
        let p3 = Pos2::new(cb_rect.right() - 3.2, cb_rect.top() + 3.6);
        p.line_segment([p1, p2], s);
        p.line_segment([p2, p3], s);
    } else {
        let s = Stroke::new(1.7_f32, accent);
        let pad = 4.2;
        p.line_segment(
            [
                Pos2::new(cb_rect.left() + pad, cb_rect.top() + pad),
                Pos2::new(cb_rect.right() - pad, cb_rect.bottom() - pad),
            ],
            s,
        );
        p.line_segment(
            [
                Pos2::new(cb_rect.right() - pad, cb_rect.top() + pad),
                Pos2::new(cb_rect.left() + pad, cb_rect.bottom() - pad),
            ],
            s,
        );
    }

    p.text(
        Pos2::new(cb_rect.right() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        check.label,
        FontId::proportional(12.5),
        COLOR_TEXT,
    );

    let status_txt = if check.connected { "Connected" } else { "Not found" };
    let status_galley = p.layout_no_wrap(status_txt.to_string(), FontId::proportional(11.5), accent);
    let status_x = rect.right() - status_galley.size().x - 8.0;
    p.galley(
        Pos2::new(status_x, rect.center().y - status_galley.size().y * 0.5),
        status_galley,
        accent,
    );

    let detail_left = cb_rect.right() + 96.0;
    let detail_max_w = (status_x - detail_left - 12.0).max(40.0);
    let detail_rect = Rect::from_min_max(
        Pos2::new(detail_left, rect.top()),
        Pos2::new(detail_left + detail_max_w, rect.bottom()),
    );
    let detail_galley = p.layout_no_wrap(check.detail.clone(), FontId::monospace(11.0), COLOR_MUTED);
    p.with_clip_rect(detail_rect).galley(
        Pos2::new(detail_left, rect.center().y - detail_galley.size().y * 0.5),
        detail_galley,
        COLOR_MUTED,
    );

    resp.on_hover_text(format!(
        "{} ({})\n{}\nClick to configure in Settings -> Environment",
        check.label, check.env_var, check.detail
    ))
}

fn slate_button(ui: &mut egui::Ui, label: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(COLOR_TEXT))
            .fill(COLOR_ELEVATED)
            .stroke(Stroke::new(1.0_f32, COLOR_BORDER_STRONG))
            .corner_radius(CornerRadius::same(4))
            .min_size(size),
    )
}

fn primary_button(ui: &mut egui::Ui, label: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(Color32::WHITE).strong())
            .fill(COLOR_PRIMARY)
            .stroke(Stroke::new(1.0_f32, COLOR_PRIMARY_HOVER))
            .corner_radius(CornerRadius::same(4))
            .min_size(size),
    )
}

fn subtle_mini_btn(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(11.5).color(COLOR_MUTED))
            .fill(Color32::TRANSPARENT)
            .frame(false),
    )
}

/// Loads crisp system sans-serif & monospace fonts when present, keeping egui's
/// default fonts in the fallback chain for complete symbol coverage.
fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let sans_candidates = [
        "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/cantarell/Cantarell-Regular.otf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
        "/System/Library/Fonts/SFNS.ttf",
    ];
    for path in sans_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("ui_sans".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "ui_sans".to_owned());
            break;
        }
    }

    let mono_candidates = [
        "/usr/share/fonts/adobe-source-code-pro/SourceCodePro-Regular.otf",
        "/usr/share/fonts/google-noto/NotoSansMono-Regular.ttf",
        r"C:\Windows\Fonts\consola.ttf",
        "/System/Library/Fonts/Menlo.ttc",
    ];
    for path in mono_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("ui_mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "ui_mono".to_owned());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

fn configure_modern_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();

    style.text_styles.insert(TextStyle::Heading, FontId::proportional(15.5));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(12.5));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(12.5));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(11.5));

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(11.0, 6.0);
    style.spacing.interact_size = Vec2::new(40.0, 26.0);
    style.spacing.combo_height = 240.0;

    let mut v = egui::Visuals::dark();
    v.window_fill = COLOR_SURFACE;
    v.panel_fill = COLOR_BG;
    v.extreme_bg_color = COLOR_INPUT;
    v.faint_bg_color = COLOR_CARD;
    v.window_stroke = Stroke::new(1.0_f32, COLOR_BORDER);
    v.window_corner_radius = CornerRadius::same(5);

    // High-contrast selection: crisp pure white text on muted steel blue
    v.selection.bg_fill = COLOR_PRIMARY;
    v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);

    // Harmonious desaturated graphite widget states
    v.widgets.noninteractive.bg_fill = COLOR_SURFACE;
    v.widgets.noninteractive.weak_bg_fill = COLOR_SURFACE;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, COLOR_BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, COLOR_TEXT);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(4);

    v.widgets.inactive.bg_fill = COLOR_INPUT;
    v.widgets.inactive.weak_bg_fill = COLOR_ELEVATED;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, COLOR_BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, COLOR_TEXT);
    v.widgets.inactive.corner_radius = CornerRadius::same(4);

    v.widgets.hovered.bg_fill = COLOR_ELEVATED_HOVER;
    v.widgets.hovered.weak_bg_fill = COLOR_ELEVATED_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, COLOR_PRIMARY);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.hovered.corner_radius = CornerRadius::same(4);

    v.widgets.active.bg_fill = COLOR_PRIMARY;
    v.widgets.active.weak_bg_fill = COLOR_PRIMARY;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, COLOR_PRIMARY_HOVER);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.active.corner_radius = CornerRadius::same(4);

    v.widgets.open.bg_fill = COLOR_ELEVATED;
    v.widgets.open.weak_bg_fill = COLOR_ELEVATED;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, COLOR_PRIMARY);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.open.corner_radius = CornerRadius::same(4);

    style.visuals = v;
    ctx.set_style(style);
}

fn load_app_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory_with_format(ICON_ICO_BYTES, image::ImageFormat::Ico).ok()?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}

fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let icon = load_app_icon()?;
    let color_image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    Some(ctx.load_texture("tx_brand_logo", color_image, egui::TextureOptions::LINEAR))
}

pub fn run_gui() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("TX Converter v2.0.0")
        .with_decorations(false)
        .with_inner_size([660.0, 740.0])
        .with_min_inner_size([540.0, 580.0])
        .with_drag_and_drop(true);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "TX Converter v2.0.0",
        options,
        Box::new(|cc| Ok(Box::new(TxConverterApp::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_decodes_cleanly() {
        let icon = load_app_icon().expect("icon.ico must decode");
        assert!(icon.width >= 64 && icon.height >= 64);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    }
}
