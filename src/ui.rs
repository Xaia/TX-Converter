use crate::classifier::{
    ColorSpace, add_missing_suffixes, gather_textures, is_valid_texture_file,
};
use crate::cli::format_env_status;
use crate::converter::{
    CancelToken, ConversionOptions, TargetFormat, WorkerEvent, detect_renderman_for_settings,
    resolve_renderman_tool, run_batch_conversion,
};
use crate::ocio::resolve_ocio_info;
use crate::queue::{ItemState, QueueItem, record_success, refresh_queue};
use crate::scene_parser::parse_scene;
use crate::selftest::run_selftest;
use crate::settings::{RenderManBackend, UserSettings};
use eframe::egui::{self, Color32, CornerRadius, Frame, RichText, Stroke, Vec2};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

const ICON_ICO_BYTES: &[u8] = include_bytes!("../icon.ico");

const COLOR_BG: Color32 = Color32::from_rgb(0x23, 0x24, 0x28);
const COLOR_SURFACE: Color32 = Color32::from_rgb(0x1B, 0x1C, 0x20);
const COLOR_PANEL: Color32 = Color32::from_rgb(0x2B, 0x2D, 0x33);
const COLOR_INPUT: Color32 = Color32::from_rgb(0x34, 0x37, 0x3F);
const COLOR_PRIMARY: Color32 = Color32::from_rgb(0x21, 0x96, 0xF3);
const COLOR_SUCCESS: Color32 = Color32::from_rgb(0x4C, 0xAF, 0x50);
const COLOR_WARN: Color32 = Color32::from_rgb(0xFF, 0xB7, 0x4D);
const COLOR_DANGER: Color32 = Color32::from_rgb(0xEF, 0x53, 0x50);
const COLOR_TEXT: Color32 = Color32::from_rgb(0xF5, 0xF6, 0xF8);
const COLOR_MUTED: Color32 = Color32::from_rgb(0x9A, 0xA0, 0xAC);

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
}

impl TxConverterApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_dark_theme(&cc.egui_ctx);
        let settings = UserSettings::load();
        let mut app = Self {
            settings,
            folder_path: String::new(),
            include_subfolders: true,
            target: TargetFormat::RenderManTex,
            add_suffix: false,
            rename_to_acescg: false,
            use_renderman_bumprough: false,
            hdri_mode: false,
            env_latlong: false,
            queue: Vec::new(),
            show_log: false,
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
        };
        app.log("TX Converter v2.0.0 ready.");
        let env_str = format_env_status(&app.settings);
        app.log(env_str);
        app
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
            format!("Loaded {added} texture(s) ({} total in queue).", self.queue.len()),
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

    fn pick_and_parse_scene(&mut self) {
        if let Some(scene_path) = rfd::FileDialog::new()
            .set_title("Parse Scene for Textures")
            .add_filter(
                "VFX Scenes",
                &["ma", "usda", "usd", "rib", "mtlx", "hip", "hipnc", "hiplc", "katana", "json"],
            )
            .pick_file()
        {
            self.load_scene_file(&scene_path);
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
            "Parsed scene {}: {} texture(s) found, {} missing.",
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
                    "Scene loaded ({} total; {} missing refs — see Log).",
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
            self.status_banner = Some(("Queue is empty. Drop files or select a folder/scene.".into(), COLOR_WARN));
            return;
        }

        if self.add_suffix {
            let paths: Vec<PathBuf> = self.queue.iter().map(|i| i.path.clone()).collect();
            let report = add_missing_suffixes(&paths, self.settings.tif_srgb, &self.settings);
            if !report.renamed.is_empty() {
                self.log(format!("Added missing suffix to {} file(s).", report.renamed.len()));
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
            "Starting conversion of {total} texture(s) -> {} ({} worker threads)...",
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
                            format!("Cancelled ({succeeded} done, {failed} failed)."),
                            COLOR_WARN,
                        ));
                        self.log(format!("Cancelled ({succeeded} succeeded, {failed} failed)."));
                    } else if failed > 0 {
                        self.has_log_errors = true;
                        self.show_log = true;
                        self.status_banner = Some((
                            format!("Completed with {failed} error(s) ({succeeded} succeeded)."),
                            COLOR_DANGER,
                        ));
                        self.log(format!("Finished with errors: {succeeded} succeeded, {failed} failed."));
                    } else {
                        self.status_banner = Some((
                            format!("Completed: {succeeded} texture(s) converted."),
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

    fn render_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }

        let mut open = self.show_settings;
        let mut save_clicked = false;
        let mut cancel_clicked = false;
        let mut run_selftest_clicked = false;

        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(540.0)
            .default_height(560.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.settings_tab, SettingsTab::General, "General");
                    ui.selectable_value(
                        &mut self.settings_tab,
                        SettingsTab::RenderMan,
                        "RenderMan / OIIO",
                    );
                    ui.selectable_value(&mut self.settings_tab, SettingsTab::Patterns, "Patterns");
                    ui.selectable_value(
                        &mut self.settings_tab,
                        SettingsTab::Environment,
                        "Environment",
                    );
                });
                ui.separator();

                let Some(draft) = &mut self.settings_draft else {
                    return;
                };

                egui::ScrollArea::vertical()
                    .max_height(440.0)
                    .show(ui, |ui| match self.settings_tab {
                        SettingsTab::General => {
                            egui::Grid::new("general_settings_grid")
                                .num_columns(2)
                                .spacing([12.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label("Parallel workers:");
                                    ui.add(
                                        egui::DragValue::new(&mut draft.batch_size).range(1..=64),
                                    );
                                    ui.end_row();

                                    ui.label("Compression:");
                                    ui.checkbox(
                                        &mut draft.use_compression,
                                        "Enable compression (DWAA for Arnold, configured codec for RenderMan)",
                                    );
                                    ui.end_row();

                                    ui.label("TIF / TIFF color:");
                                    ui.checkbox(
                                        &mut draft.tif_srgb,
                                        "Treat TIF/TIFF color maps as sRGB (uncheck for linear)",
                                    );
                                    ui.end_row();

                                    ui.label("Output verification:");
                                    ui.checkbox(
                                        &mut draft.verify_outputs,
                                        "Verify written textures via oiiotool --info -v",
                                    );
                                    ui.end_row();

                                    ui.label("Output directory:");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.output_dir)
                                                .hint_text("Blank = next to source image")
                                                .desired_width(250.0),
                                        );
                                        if ui.button("Browse").clicked()
                                            && let Some(dir) = rfd::FileDialog::new()
                                                .set_title("Select Output Directory")
                                                .pick_folder()
                                        {
                                            draft.output_dir = dir.to_string_lossy().to_string();
                                        }
                                    });
                                    ui.end_row();

                                    ui.label("OCIO config override:");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(
                                                &mut draft.ocio_config_override,
                                            )
                                            .hint_text("Blank = Auto ($OCIO -> RenderMan ACES)")
                                            .desired_width(250.0),
                                        );
                                        if ui.button("Browse").clicked()
                                            && let Some(file) = rfd::FileDialog::new()
                                                .set_title("Select config.ocio")
                                                .add_filter("OCIO Config", &["ocio"])
                                                .pick_file()
                                        {
                                            draft.ocio_config_override =
                                                file.to_string_lossy().to_string();
                                        }
                                    });
                                    ui.end_row();
                                });
                        }

                        SettingsTab::RenderMan => {
                            egui::Grid::new("rm_settings_grid")
                                .num_columns(2)
                                .spacing([12.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label("Backend:");
                                    egui::ComboBox::from_id_salt("settings_rm_backend")
                                        .width(300.0)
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
                                    ui.end_row();

                                    ui.label("EXR compression:");
                                    egui::ComboBox::from_id_salt("settings_rm_comp")
                                        .selected_text(&draft.rm_compression)
                                        .show_ui(ui, |ui| {
                                            for c in [
                                                "zip", "zips", "piz", "pxr24", "rle", "dwaa",
                                                "dwab", "none",
                                            ] {
                                                ui.selectable_value(
                                                    &mut draft.rm_compression,
                                                    c.to_string(),
                                                    c,
                                                );
                                            }
                                        });
                                    ui.end_row();

                                    ui.label("DWA level:");
                                    ui.add(
                                        egui::DragValue::new(&mut draft.rm_dwa_level)
                                            .range(0.0..=500.0)
                                            .speed(1.0),
                                    );
                                    ui.end_row();

                                    ui.label("Wrap S / T:");
                                    ui.horizontal(|ui| {
                                        egui::ComboBox::from_id_salt("wrap_s_combo")
                                            .selected_text(&draft.rm_wrap_s)
                                            .show_ui(ui, |ui| {
                                                for w in ["periodic", "clamp", "black", "mirror"] {
                                                    ui.selectable_value(
                                                        &mut draft.rm_wrap_s,
                                                        w.to_string(),
                                                        w,
                                                    );
                                                }
                                            });
                                        egui::ComboBox::from_id_salt("wrap_t_combo")
                                            .selected_text(&draft.rm_wrap_t)
                                            .show_ui(ui, |ui| {
                                                for w in ["periodic", "clamp", "black", "mirror"] {
                                                    ui.selectable_value(
                                                        &mut draft.rm_wrap_t,
                                                        w.to_string(),
                                                        w,
                                                    );
                                                }
                                            });
                                    });
                                    ui.end_row();

                                    ui.label("Resize pow2:");
                                    ui.checkbox(&mut draft.rm_resize, "Resize to power-of-2");
                                    ui.end_row();

                                    ui.label("Channel optimize:");
                                    ui.checkbox(
                                        &mut draft.rm_optimize_channels,
                                        "opaque / constant-color / monochrome detect",
                                    );
                                    ui.end_row();

                                    ui.label("Output naming:");
                                    ui.checkbox(
                                        &mut draft.rm_keep_source_ext,
                                        "Keep source extension (e.g. foo.png.tex)",
                                    );
                                    ui.end_row();

                                    ui.label("Filter override:");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut draft.rm_filter)
                                            .hint_text("Blank = catmull-rom / gaussian / box"),
                                    );
                                    ui.end_row();
                                });

                            ui.add_space(8.0);
                            ui.separator();
                            ui.label(RichText::new("Bump Roughness (.b2r)").strong());
                            egui::Grid::new("rm_bump_grid")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("Scale factor:");
                                    ui.add(
                                        egui::DragValue::new(&mut draft.rm_bump_scale)
                                            .range(0.01..=50.0)
                                            .speed(0.1),
                                    );
                                    ui.end_row();
                                    ui.label("Polarity:");
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut draft.rm_bump_invert, "Invert");
                                        ui.checkbox(&mut draft.rm_bump_invert_u, "Invert U");
                                        ui.checkbox(&mut draft.rm_bump_invert_v, "Invert V");
                                        ui.checkbox(&mut draft.rm_bump_refit, "Refit (txmake)");
                                    });
                                    ui.end_row();
                                });
                        }

                        SettingsTab::Patterns => {
                            ui.label(RichText::new("Suffix Patterns").strong());
                            egui::Grid::new("suffix_grid")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("raw:");
                                    ui.text_edit_singleline(&mut draft.raw_pattern);
                                    ui.end_row();
                                    ui.label("lin_srgb:");
                                    ui.text_edit_singleline(&mut draft.lin_srgb_pattern);
                                    ui.end_row();
                                    ui.label("acescg:");
                                    ui.text_edit_singleline(&mut draft.acescg_pattern);
                                    ui.end_row();
                                    ui.label("srgb_texture:");
                                    ui.text_edit_singleline(&mut draft.srgb_texture_pattern);
                                    ui.end_row();
                                });

                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("Custom Name Substrings (comma-separated)").strong(),
                            );
                            egui::Grid::new("custom_grid")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("raw:");
                                    ui.text_edit_singleline(&mut draft.custom_raw);
                                    ui.end_row();
                                    ui.label("lin_srgb:");
                                    ui.text_edit_singleline(&mut draft.custom_lin_srgb);
                                    ui.end_row();
                                    ui.label("acescg:");
                                    ui.text_edit_singleline(&mut draft.custom_acescg);
                                    ui.end_row();
                                    ui.label("srgb_texture:");
                                    ui.text_edit_singleline(&mut draft.custom_srgb_texture);
                                    ui.end_row();
                                });
                        }

                        SettingsTab::Environment => {
                            ui.label(
                                RichText::new("Leave override blank to read from the system environment or auto-detect RenderMan.")
                                    .small()
                                    .color(COLOR_MUTED),
                            );
                            ui.add_space(6.0);
                            egui::Grid::new("env_grid")
                                .num_columns(3)
                                .spacing([8.0, 6.0])
                                .show(ui, |ui| {
                                    ui.strong("Role");
                                    ui.strong("Env Var");
                                    ui.strong("Override Path");
                                    ui.end_row();

                                    let rows = [
                                        ("IMAKETX", &mut draft.env_imaketx, &mut draft.override_imaketx),
                                        ("ARNOLD", &mut draft.env_arnold, &mut draft.override_arnold),
                                        ("OIIOTOOL", &mut draft.env_oiiotool, &mut draft.override_oiiotool),
                                        ("RENDERMAN", &mut draft.env_renderman, &mut draft.override_renderman),
                                        ("OCIO", &mut draft.env_ocio, &mut draft.override_ocio),
                                        ("HFS", &mut draft.env_hfs, &mut draft.override_hfs),
                                    ];
                                    for (role, name, ov) in rows {
                                        ui.label(role);
                                        ui.add(egui::TextEdit::singleline(name).desired_width(120.0));
                                        ui.add(egui::TextEdit::singleline(ov).desired_width(240.0));
                                        ui.end_row();
                                    }
                                });

                            ui.add_space(10.0);
                            let rman = detect_renderman_for_settings(&self.settings);
                            let ocio = resolve_ocio_info(&self.settings, &rman);
                            let rm_label = resolve_renderman_tool(&self.settings)
                                .map(|r| format!("{} ({})", r.kind.label(), r.binary.display()))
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
                                .fill(COLOR_SURFACE)
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(format!("RenderMan tool: {rm_label}")).small().color(COLOR_MUTED));
                                    ui.label(RichText::new(format!("Active OCIO:    {ocio_label}")).small().color(COLOR_MUTED));
                                });
                        }
                    });

                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if primary_button(ui, "Save", Vec2::new(80.0, 28.0)).clicked() {
                        save_clicked = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_clicked = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Run Self-Test").clicked() {
                            run_selftest_clicked = true;
                        }
                    });
                });
            });

        if save_clicked {
            if let Some(draft) = self.settings_draft.take() {
                draft.apply_to(&mut self.settings);
                match self.settings.save() {
                    Ok(()) => {
                        self.status_banner = Some(("Settings saved.".into(), COLOR_SUCCESS));
                        self.log("Settings saved.");
                    }
                    Err(e) => {
                        self.status_banner = Some((format!("Error saving settings: {e}"), COLOR_DANGER));
                        self.log(format!("Error saving settings: {e}"));
                    }
                }
                let env_str = format_env_status(&self.settings);
                self.log(env_str);
                self.refresh_items();
            }
            self.show_settings = false;
        } else if cancel_clicked || !open {
            self.show_settings = false;
            self.settings_draft = None;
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
        }
    }
}

impl eframe::App for TxConverterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        self.handle_dropped_files(ctx);

        let mut options_changed = false;

        // ── Minimal Top Bar ──
        egui::TopBottomPanel::top("top_bar")
            .frame(
                Frame::new()
                    .fill(COLOR_SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("TX CONVERTER")
                            .size(15.0)
                            .strong()
                            .color(COLOR_TEXT),
                    );
                    ui.add_space(12.0);

                    for fmt in [
                        TargetFormat::ArnoldTx,
                        TargetFormat::RenderManTex,
                        TargetFormat::HoudiniRat,
                    ] {
                        if ui
                            .selectable_value(&mut self.target, fmt, fmt.label())
                            .changed()
                        {
                            options_changed = true;
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Settings").clicked() {
                            self.settings_draft = Some(SettingsDraft::from_settings(&self.settings));
                            self.show_settings = true;
                        }
                        let log_label = if self.has_log_errors {
                            RichText::new("Log !").color(COLOR_DANGER).strong()
                        } else if self.show_log {
                            RichText::new("Hide Log").color(COLOR_PRIMARY)
                        } else {
                            RichText::new("Log")
                        };
                        if ui.button(log_label).clicked() {
                            self.show_log = !self.show_log;
                            if self.show_log {
                                self.has_log_errors = false;
                            }
                        }
                    });
                });
            });

        // ── Clean Bottom Action Bar ──
        egui::TopBottomPanel::bottom("bottom_bar")
            .frame(
                Frame::new()
                    .fill(COLOR_SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                let frac = if self.progress_total > 0 {
                    self.progress_done as f32 / self.progress_total as f32
                } else {
                    0.0
                };
                if self.is_running || self.progress_total > 0 {
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_height(6.0)
                            .animate(self.is_running),
                    );
                    ui.add_space(6.0);
                }

                ui.horizontal(|ui| {
                    if let Some((ref msg, color)) = self.status_banner {
                        ui.label(RichText::new(msg).small().color(color));
                    } else {
                        let pending = self
                            .queue
                            .iter()
                            .filter(|i| i.state.needs_conversion())
                            .count();
                        let up_to_date = self
                            .queue
                            .iter()
                            .filter(|i| matches!(i.state, ItemState::UpToDate | ItemState::Done))
                            .count();
                        ui.label(
                            RichText::new(format!(
                                "{} textures · {} pending · {} up to date",
                                self.queue.len(),
                                pending,
                                up_to_date
                            ))
                            .small()
                            .color(COLOR_MUTED),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.is_running {
                            let cancel_btn = egui::Button::new(
                                RichText::new("Cancel").color(Color32::WHITE).strong(),
                            )
                            .fill(COLOR_DANGER)
                            .corner_radius(CornerRadius::same(16))
                            .min_size(Vec2::new(96.0, 32.0));
                            if ui.add(cancel_btn).clicked()
                                && let Some(token) = &self.cancel_token
                            {
                                token.cancel();
                                self.status_banner =
                                    Some(("Cancelling active conversions...".into(), COLOR_WARN));
                                self.log("Cancellation requested — stopping active workers.");
                            }
                        } else {
                            let conv_updated = ui.add_enabled(
                                !self.queue.is_empty() || !self.folder_path.trim().is_empty(),
                                egui::Button::new(
                                    RichText::new("Convert Updated")
                                        .color(Color32::WHITE)
                                        .strong(),
                                )
                                .fill(COLOR_PRIMARY)
                                .corner_radius(CornerRadius::same(16))
                                .min_size(Vec2::new(132.0, 32.0)),
                            );
                            if conv_updated.clicked() {
                                self.start_conversion(ctx, true);
                            }

                            let conv_all = ui.add_enabled(
                                !self.queue.is_empty() || !self.folder_path.trim().is_empty(),
                                egui::Button::new(RichText::new("Convert All").color(COLOR_TEXT))
                                    .corner_radius(CornerRadius::same(16))
                                    .min_size(Vec2::new(96.0, 32.0)),
                            );
                            if conv_all.clicked() {
                                self.start_conversion(ctx, false);
                            }
                        }
                    });
                });
            });

        // ── Main Content Area ──
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(COLOR_BG)
                    .inner_margin(egui::Margin::symmetric(16, 12)),
            )
            .show(ctx, |ui| {
                // 1) Compact Source Row
                ui.horizontal(|ui| {
                    let edit = egui::TextEdit::singleline(&mut self.folder_path)
                        .hint_text("Drop textures, folder, or scene (.ma / .usda / .hip / .mtlx)...")
                        .desired_width((ui.available_width() - 210.0).max(160.0));
                    let resp = ui.add(edit);
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.scan_folder(true);
                    }
                    if ui.button("Folder").clicked() {
                        self.pick_folder();
                    }
                    if ui.button("Scene").clicked() {
                        self.pick_and_parse_scene();
                    }
                    if ui.button("Scan").clicked() {
                        self.scan_folder(true);
                    }
                });

                ui.add_space(6.0);

                // 2) Single Clean Everyday Toggle Row (deep settings stay in Config/Settings)
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.include_subfolders, "Subfolders");
                    if self.target == TargetFormat::RenderManTex
                        && ui
                            .checkbox(&mut self.use_renderman_bumprough, "Bump Rough (.b2r)")
                            .changed()
                    {
                        options_changed = true;
                    }
                    if ui.checkbox(&mut self.hdri_mode, "HDRI 32f").changed() {
                        options_changed = true;
                    }
                    if ui.checkbox(&mut self.env_latlong, "Env LatLong").changed() {
                        options_changed = true;
                    }
                    if ui.checkbox(&mut self.add_suffix, "Add Suffix").changed() {
                        options_changed = true;
                    }
                    if ui
                        .checkbox(&mut self.rename_to_acescg, "ACEScg Name")
                        .changed()
                    {
                        options_changed = true;
                    }
                });

                ui.add_space(8.0);

                // 3) Clean Queue List
                let log_height = if self.show_log { 170.0 } else { 0.0 };
                let queue_height = (ui.available_height() - log_height - 10.0).max(180.0);

                Frame::new()
                    .fill(COLOR_PANEL)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_height(queue_height);

                        if self.queue.is_empty() {
                            ui.centered_and_justified(|ui| {
                                ui.label(
                                    RichText::new(
                                        "Drop texture files, folders, or scene files here\nor pick a Folder / Scene above",
                                    )
                                    .color(COLOR_MUTED)
                                    .size(14.0),
                                );
                            });
                        } else {
                            // Queue header bar
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Texture Queue").strong().color(COLOR_TEXT));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Clear").clicked() && !self.is_running {
                                            self.queue.clear();
                                            self.status_banner = None;
                                        }
                                        if ui.small_button("Refresh").clicked() && !self.is_running {
                                            self.refresh_items();
                                        }
                                    },
                                );
                            });
                            ui.separator();

                            let mut cs_edited = false;
                            egui::ScrollArea::vertical()
                                .id_salt("queue_scroll")
                                .max_height((queue_height - 42.0).max(120.0))
                                .show(ui, |ui| {
                                    egui::Grid::new("queue_table")
                                        .num_columns(3)
                                        .striped(true)
                                        .spacing([12.0, 5.0])
                                        .min_col_width(80.0)
                                        .show(ui, |ui| {
                                            ui.label(RichText::new("File").small().color(COLOR_MUTED));
                                            ui.label(RichText::new("Color Space").small().color(COLOR_MUTED));
                                            ui.label(RichText::new("Status").small().color(COLOR_MUTED));
                                            ui.end_row();

                                            for (idx, item) in self.queue.iter_mut().enumerate() {
                                                let file_label = ui.label(item.file_name());
                                                file_label.on_hover_text(format!(
                                                    "Source: {}\nOutput: {}",
                                                    item.path.display(),
                                                    item.output_path.display()
                                                ));

                                                let cs_label = if item.cs_auto {
                                                    format!("{} · auto", item.color_space.short_label())
                                                } else {
                                                    item.color_space.short_label().to_string()
                                                };
                                                let prev_cs = item.color_space;
                                                let combo = egui::ComboBox::from_id_salt(("row_cs", idx))
                                                    .width(138.0)
                                                    .selected_text(cs_label)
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

                                                let status_color = match item.state {
                                                    ItemState::Pending => COLOR_MUTED,
                                                    ItemState::UpToDate | ItemState::Done => COLOR_SUCCESS,
                                                    ItemState::NeedsUpdate => COLOR_WARN,
                                                    ItemState::Converting => COLOR_PRIMARY,
                                                    ItemState::Failed | ItemState::Collision => COLOR_DANGER,
                                                };
                                                let status_resp = ui.label(
                                                    RichText::new(item.state.label())
                                                        .color(status_color)
                                                        .strong(),
                                                );
                                                if !item.detail.is_empty() {
                                                    status_resp.on_hover_text(&item.detail);
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });

                            if cs_edited {
                                options_changed = true;
                            }
                        }
                    });

                // 4) Collapsible Log Drawer (only visible when toggled or on error)
                if self.show_log {
                    ui.add_space(8.0);
                    Frame::new()
                        .fill(COLOR_SURFACE)
                        .stroke(Stroke::new(1.0_f32, Color32::from_gray(65)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Log").small().strong().color(COLOR_TEXT));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Clear").clicked() {
                                            self.log_text.clear();
                                        }
                                        if ui.small_button("Copy").clicked() {
                                            ui.ctx().copy_text(self.log_text.clone());
                                        }
                                        if ui.small_button("Env Status").clicked() {
                                            let env_str = format_env_status(&self.settings);
                                            self.log(env_str);
                                        }
                                    },
                                );
                            });
                            egui::ScrollArea::vertical()
                                .id_salt("log_scroll")
                                .max_height(125.0)
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut self.log_text)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(6)
                                            .interactive(false),
                                    );
                                });
                        });
                }
            });

        if options_changed && !self.is_running {
            self.refresh_items();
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
                0.0,
                Color32::from_rgba_unmultiplied(0x21, 0x96, 0xF3, 65),
            );
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                "Drop textures, folder, or scene file",
                egui::FontId::proportional(20.0),
                Color32::WHITE,
            );
        }

        self.render_settings_modal(ctx);
    }
}

fn primary_button(ui: &mut egui::Ui, label: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(COLOR_PRIMARY)
            .corner_radius(CornerRadius::same(16))
            .min_size(size),
    )
}

fn configure_dark_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = COLOR_BG;
    visuals.panel_fill = COLOR_BG;
    visuals.extreme_bg_color = COLOR_INPUT;
    visuals.selection.bg_fill = COLOR_PRIMARY;
    visuals.widgets.inactive.bg_fill = COLOR_INPUT;
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x45, 0x49, 0x54);
    ctx.set_visuals(visuals);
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

pub fn run_gui() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("TX Converter v2.0.0")
        .with_inner_size([680.0, 560.0])
        .with_min_inner_size([520.0, 420.0])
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
