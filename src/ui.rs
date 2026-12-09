use crate::classifier::{
    add_missing_suffixes, classify_textures, format_grouped_preview, gather_textures,
    is_valid_texture_file,
};
use crate::converter::{
    ConversionOptions, TargetFormat, WorkerEvent, resolve_arnold_maketx, resolve_houdini_imaketx,
    resolve_renderman_tool, run_batch_conversion,
};
use crate::ocio::detect_aces_version;
use crate::settings::{RenderManBackend, UserSettings};
use eframe::egui::{self, Color32, CornerRadius, Frame, RichText, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

const ICON_ICO_BYTES: &[u8] = include_bytes!("../icon.ico");

const COLOR_BG: Color32 = Color32::from_rgb(0x2D, 0x2D, 0x2D);
const COLOR_SURFACE: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
const COLOR_PANEL: Color32 = Color32::from_rgb(0x36, 0x36, 0x36);
const COLOR_INPUT: Color32 = Color32::from_rgb(0x40, 0x40, 0x40);
const COLOR_PRIMARY: Color32 = Color32::from_rgb(0x21, 0x96, 0xF3);
const COLOR_SUCCESS_BG: Color32 = Color32::from_rgb(0x24, 0x4A, 0x27);
const COLOR_SUCCESS_BORDER: Color32 = Color32::from_rgb(0x38, 0x8E, 0x3C);
const COLOR_DANGER: Color32 = Color32::from_rgb(0xE5, 0x39, 0x35);
const COLOR_TEXT: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
const COLOR_MUTED: Color32 = Color32::from_rgb(0xB0, 0xB0, 0xB0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogTheme {
    Normal,
    Completed,
    Warning,
}

struct SettingsDraft {
    batch_size: usize,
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
    rm_wrap_mode: String,
    rm_resize: bool,
    rm_filter: String,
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
            rm_wrap_mode: s.renderman.wrap_mode.clone(),
            rm_resize: s.renderman.resize,
            rm_filter: s.renderman.filter.clone(),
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
        s.patterns.raw = self.raw_pattern.clone();
        s.patterns.lin_srgb = self.lin_srgb_pattern.clone();
        s.patterns.acescg = self.acescg_pattern.clone();
        s.patterns.srgb_texture = self.srgb_texture_pattern.clone();

        s.custom_patterns.raw = split_csv(&self.custom_raw);
        s.custom_patterns.lin_srgb = split_csv(&self.custom_lin_srgb);
        s.custom_patterns.acescg = split_csv(&self.custom_acescg);
        s.custom_patterns.srgb_texture = split_csv(&self.custom_srgb_texture);

        let set_env = |target: &mut String, name: &str, ov_val: &str, map: &mut std::collections::BTreeMap<String, String>| {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                *target = trimmed.to_string();
                map.insert(trimmed.to_string(), ov_val.trim().to_string());
            }
        };

        set_env(&mut s.env_var_names.imaketx, &self.env_imaketx, &self.override_imaketx, &mut s.env_var_overrides);
        set_env(&mut s.env_var_names.arnold, &self.env_arnold, &self.override_arnold, &mut s.env_var_overrides);
        set_env(&mut s.env_var_names.oiiotool, &self.env_oiiotool, &self.override_oiiotool, &mut s.env_var_overrides);
        set_env(&mut s.env_var_names.renderman, &self.env_renderman, &self.override_renderman, &mut s.env_var_overrides);
        set_env(&mut s.env_var_names.ocio, &self.env_ocio, &self.override_ocio, &mut s.env_var_overrides);
        set_env(&mut s.env_var_names.hfs, &self.env_hfs, &self.override_hfs, &mut s.env_var_overrides);

        s.renderman.backend = self.rm_backend;
        s.renderman.compression = self.rm_compression.trim().to_string();
        s.renderman.wrap_mode = self.rm_wrap_mode.trim().to_string();
        s.renderman.resize = self.rm_resize;
        s.renderman.filter = self.rm_filter.trim().to_string();
    }
}

pub struct TxConverterApp {
    settings: UserSettings,
    folder_path: String,
    dropped_files: Vec<PathBuf>,
    include_subfolders: bool,
    target: TargetFormat,
    use_compression: bool,
    add_suffix: bool,
    rename_to_acescg: bool,
    use_renderman_bumprough: bool,
    hdri_mode: bool,
    env_latlong: bool,
    tif_srgb: bool,

    log_text: String,
    log_theme: LogTheme,
    progress_done: usize,
    progress_total: usize,

    is_running: bool,
    cancel_flag: Option<Arc<AtomicBool>>,
    worker_rx: Option<Receiver<WorkerEvent>>,

    show_settings: bool,
    settings_draft: Option<SettingsDraft>,
}

impl TxConverterApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_dark_theme(&cc.egui_ctx);
        let settings = UserSettings::load();
        let mut app = Self {
            settings,
            folder_path: String::new(),
            dropped_files: Vec::new(),
            include_subfolders: true,
            target: TargetFormat::ArnoldTx,
            use_compression: true,
            add_suffix: false,
            rename_to_acescg: false,
            use_renderman_bumprough: false,
            hdri_mode: false,
            env_latlong: false,
            tif_srgb: true,
            log_text: String::new(),
            log_theme: LogTheme::Normal,
            progress_done: 0,
            progress_total: 0,
            is_running: false,
            cancel_flag: None,
            worker_rx: None,
            show_settings: false,
            settings_draft: None,
        };
        app.log("TX Converter v2.0.0 (Rust + OpenImageIO) initialized.");
        app.log_env_status();
        app
    }

    fn log(&mut self, msg: impl AsRef<str>) {
        if !self.log_text.is_empty() {
            self.log_text.push('\n');
        }
        self.log_text.push_str(msg.as_ref());
    }

    fn log_env_status(&mut self) {
        self.log("── Environment & Tool Status ──");
        for row in self.settings.env_status_rows() {
            let icon = if row.value.is_some() { "[OK]" } else { "[--]" };
            let val = row.value.as_deref().unwrap_or("<NOT SET>");
            self.log(format!("  {icon} {:10} -> {} = {}", row.role, row.var_name, val));
        }

        let ocio_cfg = self.settings.resolve_env(&self.settings.env_var_names.ocio);
        let aces = detect_aces_version(ocio_cfg.as_deref());
        self.log(format!("  ACES config:    {}", aces.as_str()));
        self.log(format!(
            "  Arnold tool:    {}",
            resolve_arnold_maketx(&self.settings).display()
        ));
        match resolve_renderman_tool(&self.settings) {
            Some(rm) => self.log(format!(
                "  RenderMan tool: {} [{}]",
                rm.binary.display(),
                rm.kind.label()
            )),
            None => self.log("  RenderMan tool: <NOT FOUND> (install OIIO or set RMANTREE)"),
        }
        self.log(format!(
            "  Houdini tool:   {}",
            resolve_houdini_imaketx(&self.settings).display()
        ));
        self.log("───────────────────────────────");
    }

    fn choose_folder(&mut self) {
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("Select Texture Folder")
            .pick_folder()
        {
            self.folder_path = folder.to_string_lossy().to_string();
            self.dropped_files.clear();
        }
    }

    fn load_textures_preview(&mut self) {
        self.dropped_files.clear();
        self.log_theme = LogTheme::Normal;
        self.log_text.clear();

        let trimmed = self.folder_path.trim().to_string();
        if trimmed.is_empty() {
            self.log_theme = LogTheme::Warning;
            self.log("Warning: No folder selected.");
            return;
        }

        let path = PathBuf::from(&trimmed);
        if !path.is_dir() {
            self.log_theme = LogTheme::Warning;
            self.log(format!("Warning: Folder does not exist: {trimmed}"));
            return;
        }

        let files = gather_textures(&path, self.include_subfolders);
        if files.is_empty() {
            self.log_theme = LogTheme::Warning;
            self.log("Warning: No valid texture files found in the selected folder.");
            return;
        }

        let classified = classify_textures(&files, self.tif_srgb, &self.settings);
        let preview = format_grouped_preview(&classified);
        self.log(preview);
        self.log(format!("Loaded {} texture(s).", classified.len()));
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }

        let mut collected_files = Vec::new();
        let mut single_folder: Option<PathBuf> = None;

        for item in &dropped {
            if let Some(path) = &item.path {
                if path.is_dir() {
                    if dropped.len() == 1 {
                        single_folder = Some(path.clone());
                    } else {
                        collected_files.extend(gather_textures(path, self.include_subfolders));
                    }
                } else if is_valid_texture_file(path) {
                    collected_files.push(path.clone());
                }
            }
        }

        if let Some(folder) = single_folder {
            self.folder_path = folder.to_string_lossy().to_string();
            self.load_textures_preview();
            return;
        }

        if !collected_files.is_empty() {
            self.dropped_files = collected_files;
            self.log_theme = LogTheme::Normal;
            self.log_text.clear();
            let count = self.dropped_files.len();
            self.log(format!("Dropped {count} texture file(s):"));
            let paths_snapshot = self.dropped_files.clone();
            for p in paths_snapshot {
                self.log(format!("  {}", p.display()));
            }
            self.log("Click 'Process Textures' to convert only the dropped files.");
        }
    }

    fn start_processing(&mut self, ctx: &egui::Context) {
        if self.is_running {
            return;
        }

        self.log_theme = LogTheme::Normal;
        let mut files = if !self.dropped_files.is_empty() {
            self.log("Processing dropped file(s) only...");
            if self.add_suffix {
                self.log("Adding missing color space suffixes to dropped file(s)...");
                let report =
                    add_missing_suffixes(&self.dropped_files, self.tif_srgb, &self.settings);
                self.log(format!(
                    "Renamed {} dropped file(s), skipped {}.",
                    report.renamed.len(),
                    report.skipped
                ));
                for (old, new) in &report.renamed {
                    self.log(format!("  {} -> {}", old.display(), new.display()));
                }
                for err in &report.errors {
                    self.log(format!("  {err}"));
                }
                self.dropped_files = report.updated_paths;
            }
            self.dropped_files.clone()
        } else {
            let trimmed = self.folder_path.trim().to_string();
            if trimmed.is_empty() {
                self.log_theme = LogTheme::Warning;
                self.log("Warning: No folder path found.");
                return;
            }
            let folder = PathBuf::from(&trimmed);
            if !folder.is_dir() {
                self.log_theme = LogTheme::Warning;
                self.log(format!("Warning: Folder does not exist: {trimmed}"));
                return;
            }
            let mut gathered = gather_textures(&folder, self.include_subfolders);
            if self.add_suffix {
                self.log("Adding missing color space suffixes...");
                let report = add_missing_suffixes(&gathered, self.tif_srgb, &self.settings);
                self.log(format!(
                    "Renamed {} file(s), skipped {}.",
                    report.renamed.len(),
                    report.skipped
                ));
                for (old, new) in &report.renamed {
                    self.log(format!("  {} -> {}", old.display(), new.display()));
                }
                for err in &report.errors {
                    self.log(format!("  {err}"));
                }
                gathered = report.updated_paths;
            }
            gathered
        };

        files.retain(|p| is_valid_texture_file(p));
        let classified = classify_textures(&files, self.tif_srgb, &self.settings);
        if classified.is_empty() {
            self.log_theme = LogTheme::Warning;
            self.log("Warning: No valid textures found for processing.");
            return;
        }

        let total = classified.len();
        self.progress_done = 0;
        self.progress_total = total;
        self.is_running = true;

        self.log(format!(
            "Starting conversion of {total} texture(s) -> {} ({} worker threads)...",
            self.target.label(),
            self.settings.batch_size
        ));

        let options = ConversionOptions {
            target: self.target,
            use_compression: self.use_compression,
            add_suffix_selected: self.add_suffix,
            rename_to_acescg: self.rename_to_acescg,
            use_renderman_bumprough: self.use_renderman_bumprough,
            hdri_mode: self.hdri_mode,
            env_latlong: self.env_latlong,
        };
        let settings = self.settings.clone();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel_flag);
        let (tx, rx) = mpsc::channel();
        let repaint_ctx = ctx.clone();

        self.cancel_flag = Some(cancel_flag);
        self.worker_rx = Some(rx);

        std::thread::spawn(move || {
            run_batch_conversion(classified, options, settings, worker_cancel, move |ev| {
                let _ = tx.send(ev);
                repaint_ctx.request_repaint();
            });
        });
    }

    fn poll_worker(&mut self) {
        let mut finished = false;
        let mut events = Vec::new();
        if let Some(rx) = &self.worker_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }

        for ev in events {
            match ev {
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
                        self.log_theme = LogTheme::Warning;
                        self.log(format!(
                            "Conversion cancelled. Succeeded: {succeeded}, Failed: {failed}."
                        ));
                    } else if failed > 0 {
                        self.log_theme = LogTheme::Warning;
                        self.log(format!(
                            "Conversion finished with errors. Succeeded: {succeeded}, Failed: {failed}."
                        ));
                    } else {
                        self.log_theme = LogTheme::Completed;
                        self.log(format!(
                            "Conversion process completed ({succeeded} succeeded)."
                        ));
                    }
                }
            }
        }

        if finished {
            self.is_running = false;
            self.worker_rx = None;
            self.cancel_flag = None;
        }
    }

    fn render_settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut open = self.show_settings;
        let mut save_requested = false;
        let mut cancel_requested = false;

        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(480.0)
            .default_height(640.0)
            .show(ctx, |ui| {
                let Some(draft) = &mut self.settings_draft else {
                    return;
                };

                egui::ScrollArea::vertical()
                    .max_height(560.0)
                    .show(ui, |ui| {
                        ui.heading("Performance");
                        ui.horizontal(|ui| {
                            ui.label("Images Converted At Once:");
                            ui.add(egui::DragValue::new(&mut draft.batch_size).range(1..=64));
                        });

                        ui.add_space(10.0);
                        ui.separator();
                        ui.heading("RenderMan OpenImageIO Backend");
                        egui::ComboBox::from_label("Backend")
                            .width(290.0)
                            .selected_text(draft.rm_backend.label())
                            .show_ui(ui, |ui| {
                                for b in RenderManBackend::ALL {
                                    ui.selectable_value(&mut draft.rm_backend, b, b.label());
                                }
                            });

                        egui::Grid::new("rm_opts_grid")
                            .num_columns(2)
                            .spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Compression codec:");
                                ui.text_edit_singleline(&mut draft.rm_compression);
                                ui.end_row();

                                ui.label("Wrap mode:");
                                egui::ComboBox::from_id_salt("rm_wrap_combo")
                                    .selected_text(&draft.rm_wrap_mode)
                                    .show_ui(ui, |ui| {
                                        for w in ["periodic", "clamp", "black", "mirror"] {
                                            ui.selectable_value(
                                                &mut draft.rm_wrap_mode,
                                                w.to_string(),
                                                w,
                                            );
                                        }
                                    });
                                ui.end_row();

                                ui.label("Resize to power-of-2:");
                                ui.checkbox(&mut draft.rm_resize, "Enabled (--resize / resize=1)");
                                ui.end_row();

                                ui.label("Filter (optional):");
                                ui.add(
                                    egui::TextEdit::singleline(&mut draft.rm_filter)
                                        .hint_text("e.g. box, lanczos3, blackman-harris"),
                                );
                                ui.end_row();
                            });

                        ui.add_space(10.0);
                        ui.separator();
                        ui.heading("Single-String Suffix Patterns");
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
                        ui.separator();
                        ui.heading("Custom Name Substrings (comma-separated)");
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

                        ui.add_space(10.0);
                        ui.separator();
                        ui.heading("Environment Variables & Optional Overrides");
                        ui.label(
                            RichText::new("Leave override blank to read from the system environment.")
                                .small()
                                .color(COLOR_MUTED),
                        );
                        egui::Grid::new("env_grid")
                            .num_columns(3)
                            .spacing([8.0, 6.0])
                            .show(ui, |ui| {
                                ui.strong("Role");
                                ui.strong("Env Var Name");
                                ui.strong("Override Path (Optional)");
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
                                    ui.add(egui::TextEdit::singleline(ov).desired_width(190.0));
                                    ui.end_row();
                                }
                            });
                    });

                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        save_requested = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_requested = true;
                    }
                });
            });

        if save_requested {
            if let Some(draft) = self.settings_draft.take() {
                draft.apply_to(&mut self.settings);
                match self.settings.save() {
                    Ok(()) => self.log("Settings saved."),
                    Err(e) => self.log(format!("Error saving settings: {e}")),
                }
                self.log_env_status();
            }
            self.show_settings = false;
        } else if cancel_requested || !open {
            self.show_settings = false;
            self.settings_draft = None;
        }
    }
}

impl eframe::App for TxConverterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        self.handle_dropped_files(ctx);

        // Top Header Bar
        egui::TopBottomPanel::top("header_bar")
            .frame(
                Frame::new()
                    .fill(COLOR_SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("TX CONVERTER")
                            .size(16.0)
                            .strong()
                            .color(COLOR_TEXT),
                    );
                    ui.label(
                        RichText::new("v2.0.0  Rust + OIIO")
                            .size(12.0)
                            .color(COLOR_PRIMARY),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Settings").clicked() {
                            self.settings_draft = Some(SettingsDraft::from_settings(&self.settings));
                            self.show_settings = true;
                        }
                        if ui.button("Env Status").clicked() {
                            self.log_env_status();
                        }
                    });
                });
            });

        // Main Body
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(COLOR_BG)
                    .inner_margin(egui::Margin::symmetric(18, 14)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    // ── Source Folder / Drag-and-Drop Card ──
                    Frame::new()
                        .fill(COLOR_PANEL)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(14))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Select folder or drag & drop textures:")
                                    .strong()
                                    .color(COLOR_TEXT),
                            );
                            ui.add_space(6.0);

                            ui.horizontal(|ui| {
                                let edit = egui::TextEdit::singleline(&mut self.folder_path)
                                    .hint_text("Folder path...")
                                    .desired_width((ui.available_width() - 120.0).max(160.0));
                                ui.add(edit);

                                if primary_button(ui, "Choose Folder", Vec2::new(110.0, 28.0))
                                    .clicked()
                                {
                                    self.choose_folder();
                                }
                            });

                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.include_subfolders, "Include Subfolders");

                                if !self.dropped_files.is_empty() {
                                    ui.add_space(12.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "{} dropped file(s) active",
                                            self.dropped_files.len()
                                        ))
                                        .color(COLOR_PRIMARY),
                                    );
                                    if ui.small_button("Clear Dropped").clicked() {
                                        self.dropped_files.clear();
                                        self.log("Cleared dropped files; using folder selection.");
                                    }
                                }
                            });

                            ui.add_space(6.0);
                            if primary_button(
                                ui,
                                "Load Textures",
                                Vec2::new(ui.available_width(), 32.0),
                            )
                            .clicked()
                            {
                                self.load_textures_preview();
                            }
                        });

                    ui.add_space(12.0);

                    // ── Target Format & Options Card ──
                    Frame::new()
                        .fill(COLOR_PANEL)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(14))
                        .show(ui, |ui| {
                            ui.label(RichText::new("Target Renderer:").strong().color(COLOR_TEXT));
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                for fmt in [
                                    TargetFormat::ArnoldTx,
                                    TargetFormat::RenderManTex,
                                    TargetFormat::HoudiniRat,
                                ] {
                                    ui.selectable_value(&mut self.target, fmt, fmt.label());
                                }
                            });

                            if self.target == TargetFormat::RenderManTex {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("RenderMan Backend:").color(COLOR_MUTED));
                                    let prev = self.settings.renderman.backend;
                                    egui::ComboBox::from_id_salt("inline_rm_backend")
                                        .width(260.0)
                                        .selected_text(self.settings.renderman.backend.label())
                                        .show_ui(ui, |ui| {
                                            for b in RenderManBackend::ALL {
                                                ui.selectable_value(
                                                    &mut self.settings.renderman.backend,
                                                    b,
                                                    b.label(),
                                                );
                                            }
                                        });
                                    if self.settings.renderman.backend != prev {
                                        let _ = self.settings.save();
                                    }
                                });

                                let resolved_txt = match resolve_renderman_tool(&self.settings) {
                                    Some(rm) => format!(
                                        "Resolved: {} ({})",
                                        rm.kind.label(),
                                        rm.binary.display()
                                    ),
                                    None => {
                                        "Resolved: <Not Found — set RMANTREE or install OIIO>"
                                            .to_string()
                                    }
                                };
                                ui.label(RichText::new(resolved_txt).small().color(COLOR_MUTED));
                            }

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(4.0);

                            ui.checkbox(
                                &mut self.use_compression,
                                match self.target {
                                    TargetFormat::ArnoldTx => "Use Compression (DWAA, skipped on disp)",
                                    TargetFormat::RenderManTex => {
                                        "Use Compression (OIIO ZIP default; lossless on disp)"
                                    }
                                    TargetFormat::HoudiniRat => "Use Compression",
                                },
                            );
                            ui.checkbox(&mut self.add_suffix, "Add missing color space suffix");
                            ui.checkbox(&mut self.rename_to_acescg, "Rename to ACEScg Color Space");

                            ui.add_enabled(
                                self.target == TargetFormat::RenderManTex,
                                egui::Checkbox::new(
                                    &mut self.use_renderman_bumprough,
                                    "Use RenderMan Bump Rough (.b2r via OIIO bumpslopes / txmake)",
                                ),
                            );

                            ui.checkbox(
                                &mut self.hdri_mode,
                                "HDRI (use 32-bit float for color textures)",
                            );
                            ui.checkbox(
                                &mut self.env_latlong,
                                "Lat-Long Environment Map (--envlatl / -oenv)",
                            );

                            ui.add_space(6.0);
                            ui.label(RichText::new("TIF Color Space:").strong().color(COLOR_TEXT));
                            ui.checkbox(
                                &mut self.tif_srgb,
                                "Treat TIF/TIFF color as sRGB (uncheck for linear)",
                            );
                        });

                    ui.add_space(12.0);

                    // ── Log & Preview Panel ──
                    let (log_fill, log_stroke) = match self.log_theme {
                        LogTheme::Normal => (COLOR_INPUT, Stroke::new(1.0_f32, Color32::from_gray(80))),
                        LogTheme::Completed => (COLOR_SUCCESS_BG, Stroke::new(1.5_f32, COLOR_SUCCESS_BORDER)),
                        LogTheme::Warning => (Color32::from_rgb(0x4A, 0x35, 0x20), Stroke::new(1.5_f32, Color32::from_rgb(0xFF, 0xA7, 0x26))),
                    };

                    Frame::new()
                        .fill(log_fill)
                        .stroke(log_stroke)
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Output / Preview").strong().color(COLOR_TEXT));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Clear").clicked() {
                                            self.log_text.clear();
                                            self.log_theme = LogTheme::Normal;
                                        }
                                        if ui.small_button("Copy").clicked() {
                                            ui.ctx().copy_text(self.log_text.clone());
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);

                            egui::ScrollArea::vertical()
                                .id_salt("log_scroll")
                                .max_height(240.0)
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut self.log_text)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(12)
                                            .interactive(false),
                                    );
                                });
                        });

                    ui.add_space(10.0);

                    // ── Progress Bar ──
                    let frac = if self.progress_total > 0 {
                        self.progress_done as f32 / self.progress_total as f32
                    } else {
                        0.0
                    };
                    let progress_text = if self.progress_total > 0 {
                        format!("{} / {}", self.progress_done, self.progress_total)
                    } else {
                        "Idle".to_string()
                    };
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .text(progress_text)
                            .animate(self.is_running),
                    );

                    ui.add_space(10.0);

                    // ── Process / Cancel Buttons ──
                    ui.horizontal(|ui| {
                        let btn_width = if self.is_running {
                            ui.available_width() - 108.0
                        } else {
                            ui.available_width()
                        };
                        let process_btn = ui.add_enabled(
                            !self.is_running,
                            egui::Button::new(
                                RichText::new(if self.is_running {
                                    "Processing..."
                                } else {
                                    "Process Textures"
                                })
                                .color(Color32::WHITE)
                                .strong(),
                            )
                            .fill(COLOR_PRIMARY)
                            .corner_radius(CornerRadius::same(18))
                            .min_size(Vec2::new(btn_width.max(120.0), 36.0)),
                        );
                        if process_btn.clicked() {
                            self.start_processing(ctx);
                        }

                        if self.is_running {
                            let cancel_btn = egui::Button::new(
                                RichText::new("Cancel").color(Color32::WHITE).strong(),
                            )
                            .fill(COLOR_DANGER)
                            .corner_radius(CornerRadius::same(18))
                            .min_size(Vec2::new(100.0, 36.0));
                            if ui.add(cancel_btn).clicked()
                                && let Some(flag) = &self.cancel_flag
                            {
                                flag.store(true, Ordering::Relaxed);
                                self.log("Cancellation requested; waiting for active workers...");
                            }
                        }
                    });
                });
            });

        // Visual drag-and-drop hover overlay
        if !ctx.input(|i| i.raw.hovered_files.is_empty()) {
            let screen = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop_overlay"),
            ));
            painter.rect_filled(
                screen,
                0.0,
                Color32::from_rgba_unmultiplied(0x21, 0x96, 0xF3, 70),
            );
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                "Drop texture files or folder here",
                egui::FontId::proportional(22.0),
                Color32::WHITE,
            );
        }

        self.render_settings_window(ctx);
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
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x4E, 0x4E, 0x4E);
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
        .with_inner_size([620.0, 820.0])
        .with_min_inner_size([460.0, 640.0])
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
