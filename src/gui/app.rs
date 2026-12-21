//! egui front end. All decisions live in `state`; this file only draws and wires threads.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Align, Layout, RichText};

use super::state::{
    import_jobs, resolved_output_dir, Form, Kind, Queue, Status, ToolCheck, AUDIO_FORMATS,
    VIDEO_QUALITIES,
};
use super::theme;
use crate::archive::Archive;
use crate::config::Config;
use crate::domain::quality::Mode;
use crate::engine::{Engine, Event, JobSpec};
use crate::extractor::ytdlp::YtDlp;
use crate::extractor::Extractor;
use crate::humanize;
use crate::update;

const ICON_PNG: &[u8] = include_bytes!("../../assets/logo.png");

pub fn run() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Nagare")
        .with_inner_size([980.0, 680.0])
        .with_min_inner_size([760.0, 480.0])
        .with_app_id("nagare");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Nagare",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(NagareApp::new()))
        }),
    )
}

enum Message {
    Info(String),
    Error(String),
}

/// Results from helper threads (dialogs, engine install).
enum Task {
    Folder(Option<PathBuf>),
    ImportFile(Option<PathBuf>),
    Installed(Result<(), String>),
}

/// One engine and the settings it was started with.
struct Running {
    generation: u32,
    engine: Engine,
    events: Receiver<Event>,
    mode: Mode,
    output_dir: PathBuf,
}

struct NagareApp {
    config: Config,
    form: Form,
    queue: Queue,
    tools: ToolCheck,
    archive: Arc<Archive>,
    engines: Vec<Running>,
    next_generation: u32,
    message: Option<Message>,
    tasks_tx: Sender<Task>,
    tasks_rx: Receiver<Task>,
    installing: bool,
}

impl NagareApp {
    fn new() -> Self {
        let (config, message) = match Config::load(None) {
            Ok(config) => (config, None),
            Err(e) => (
                Config::default(),
                Some(Message::Error(format!(
                    "{e:#}. Using default settings until the config file is fixed."
                ))),
            ),
        };
        let archive = config
            .archive_path()
            .and_then(|path| Archive::open(path).ok())
            .unwrap_or_else(Archive::disabled);
        let (tasks_tx, tasks_rx) = mpsc::channel();
        Self {
            form: Form::from_config(&config),
            tools: ToolCheck::detect(&config),
            config,
            queue: Queue::default(),
            archive: Arc::new(archive),
            engines: Vec::new(),
            next_generation: 1,
            message,
            tasks_tx,
            tasks_rx,
            installing: false,
        }
    }

    fn error(&mut self, text: impl Into<String>) {
        self.message = Some(Message::Error(text.into()));
    }

    fn info(&mut self, text: impl Into<String>) {
        self.message = Some(Message::Info(text.into()));
    }

    /// Engine for the current selection, started on first use or when the selection changed.
    fn engine_for(&mut self) -> Result<Engine, String> {
        let settings = self
            .form
            .settings(&self.config)
            .map_err(|e| e.to_string())?;
        if let Some(running) = self.engines.last() {
            if running.mode == settings.mode && running.output_dir == settings.output_dir {
                return Ok(running.engine.clone());
            }
        }
        let extractor: Arc<dyn Extractor> =
            Arc::new(YtDlp::from_config(&self.config).map_err(|e| e.to_string())?);
        std::fs::create_dir_all(&settings.output_dir).ok();
        let (mode, output_dir) = (settings.mode, settings.output_dir.clone());
        let workers = self.config.concurrency.clamp(1, 16);
        let (engine, events) =
            Engine::start(extractor, Arc::clone(&self.archive), settings, workers);
        let generation = self.next_generation;
        self.next_generation += 1;
        self.engines.push(Running {
            generation,
            engine: engine.clone(),
            events,
            mode,
            output_dir,
        });
        Ok(engine)
    }

    fn submit(&mut self, jobs: Vec<JobSpec>) {
        let count = jobs.len();
        match self.engine_for() {
            Ok(engine) => {
                for job in jobs {
                    engine.submit(job);
                }
                self.info(format!("Added {count} item(s) to the queue."));
            }
            Err(text) => self.error(text),
        }
    }

    fn add_from_form(&mut self) {
        match self.form.jobs() {
            Ok(jobs) => {
                self.submit(jobs);
                if matches!(self.message, Some(Message::Info(_))) {
                    self.form.urls.clear();
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    fn cancel_all(&mut self) {
        for running in self.engines.drain(..) {
            running.engine.cancel();
        }
        self.queue.cancel_all();
        self.info("Cancelled everything that was queued or running.");
    }

    fn open_folder(&mut self) {
        let dir = resolved_output_dir(&self.form);
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| open_in_file_manager(&dir)) {
            self.error(format!("Could not open {}: {e}", dir.display()));
        }
    }

    fn pick_folder(&self, ctx: &egui::Context) {
        let (tx, ctx) = (self.tasks_tx.clone(), ctx.clone());
        let start = resolved_output_dir(&self.form);
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title("Choose the download folder");
            if start.is_dir() {
                dialog = dialog.set_directory(start);
            }
            let _ = tx.send(Task::Folder(dialog.pick_folder()));
            ctx.request_repaint();
        });
    }

    fn pick_import(&self, ctx: &egui::Context) {
        let (tx, ctx) = (self.tasks_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let file = rfd::FileDialog::new()
                .set_title("Import a list (.m3u or .txt)")
                .add_filter("Lists", &["m3u", "m3u8", "txt"])
                .add_filter("All files", &["*"])
                .pick_file();
            let _ = tx.send(Task::ImportFile(file));
            ctx.request_repaint();
        });
    }

    fn install_ytdlp(&mut self, ctx: &egui::Context) {
        self.installing = true;
        self.info("Downloading yt-dlp...");
        let (tx, ctx, config) = (self.tasks_tx.clone(), ctx.clone(), self.config.clone());
        std::thread::spawn(move || {
            let result = update::update_engine(&config, true).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Task::Installed(result));
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        for running in &self.engines {
            while let Ok(event) = running.events.try_recv() {
                self.queue.apply(running.generation, event);
            }
        }
        // Retire engines that finished and were replaced by a newer one.
        let last = self.engines.len().saturating_sub(1);
        let mut index = 0;
        self.engines.retain(|running| {
            let keep = index == last || running.engine.pending() > 0;
            if !keep {
                running.engine.shutdown();
            }
            index += 1;
            keep
        });
        while let Ok(task) = self.tasks_rx.try_recv() {
            match task {
                Task::Folder(Some(path)) => self.form.output_dir = path.display().to_string(),
                Task::Folder(None) | Task::ImportFile(None) => {}
                Task::ImportFile(Some(file)) => match import_jobs(&file) {
                    Ok(jobs) => self.submit(jobs),
                    Err(e) => self.error(format!("{e:#}")),
                },
                Task::Installed(result) => {
                    self.installing = false;
                    self.tools = ToolCheck::detect(&self.config);
                    match result {
                        Ok(()) => self.info("yt-dlp is ready."),
                        Err(e) => self.error(format!("Could not install yt-dlp: {e}")),
                    }
                }
            }
        }
    }

    fn tools_banner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let issues = self.tools.issues();
        if issues.is_empty() {
            return;
        }
        egui::Frame::new()
            .fill(theme::highlight())
            .stroke(egui::Stroke::new(1.0_f32, theme::yellow()))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                for issue in &issues {
                    ui.label(RichText::new(&issue.title).strong().color(theme::yellow()));
                    ui.label(&issue.hint);
                }
                ui.horizontal(|ui| {
                    if !self.tools.ytdlp
                        && ui
                            .add_enabled(!self.installing, egui::Button::new("Install yt-dlp"))
                            .clicked()
                    {
                        self.install_ytdlp(ctx);
                    }
                    if ui.button("Check again").clicked() {
                        self.tools = ToolCheck::detect(&self.config);
                    }
                });
            });
        ui.add_space(4.0);
    }

    fn form_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        card(ui, |ui| {
            ui.label(RichText::new("Add downloads").strong().color(theme::blue()));
            ui.add(
                egui::TextEdit::multiline(&mut self.form.urls)
                    .hint_text("Paste YouTube links (video, playlist or channel), one per line")
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.form.kind, Kind::Video, "Video");
                ui.selectable_value(&mut self.form.kind, Kind::Audio, "Audio");
                ui.separator();
                match self.form.kind {
                    Kind::Video => {
                        ui.label("Quality");
                        egui::ComboBox::from_id_salt("quality")
                            .selected_text(self.form.quality.to_string())
                            .show_ui(ui, |ui| {
                                for q in VIDEO_QUALITIES {
                                    ui.selectable_value(&mut self.form.quality, q, q.to_string());
                                }
                            });
                    }
                    Kind::Audio => {
                        ui.label("Format");
                        egui::ComboBox::from_id_salt("audio_format")
                            .selected_text(self.form.audio_format.ext())
                            .show_ui(ui, |ui| {
                                for f in AUDIO_FORMATS {
                                    ui.selectable_value(&mut self.form.audio_format, f, f.ext());
                                }
                            });
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Save to");
                let browse = ui.button("Browse...").clicked();
                ui.add(
                    egui::TextEdit::singleline(&mut self.form.output_dir)
                        .desired_width(f32::INFINITY),
                );
                if browse {
                    self.pick_folder(ctx);
                }
            });
            ui.horizontal(|ui| {
                let blocked = self.tools.blocks_downloads();
                let add = ui.add_enabled(
                    !blocked,
                    egui::Button::new(RichText::new("Add to queue").strong().color(theme::bg()))
                        .fill(theme::blue()),
                );
                if add.clicked() {
                    self.add_from_form();
                }
                if ui
                    .add_enabled(!blocked, egui::Button::new("Import list..."))
                    .on_hover_text("Add every entry of an .m3u or .txt list")
                    .clicked()
                {
                    self.pick_import(ctx);
                }
                match &self.message {
                    Some(Message::Error(text)) => {
                        ui.colored_label(theme::red(), text);
                    }
                    Some(Message::Info(text)) => {
                        ui.colored_label(theme::green(), text);
                    }
                    None => {}
                }
            });
        });
    }

    fn queue_table(&self, ui: &mut egui::Ui) {
        if self.queue.rows().is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("The queue is empty").color(theme::muted()));
            });
            return;
        }
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("queue")
                .num_columns(5)
                .spacing([14.0, 10.0])
                .striped(true)
                .show(ui, |ui| {
                    for head in ["Status", "Name", "Progress", "Speed", "ETA"] {
                        ui.label(RichText::new(head).small().color(theme::muted()));
                    }
                    ui.end_row();
                    for row in self.queue.rows() {
                        ui.label(RichText::new(row.status.text()).color(status_color(&row.status)));
                        let name = ui.add(
                            egui::Label::new(&row.label)
                                .truncate()
                                .sense(egui::Sense::hover()),
                        );
                        if !row.detail.is_empty() {
                            name.on_hover_text(&row.detail);
                        }
                        ui.add(
                            egui::ProgressBar::new(row.fraction.unwrap_or(0.0) as f32)
                                .desired_width(160.0)
                                .fill(status_color(&row.status))
                                .show_percentage(),
                        );
                        ui.label(humanize::speed(row.speed));
                        ui.label(humanize::duration(row.eta));
                        ui.end_row();
                    }
                });
        });
    }
}

impl eframe::App for NagareApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        if self.queue.is_busy() || self.installing {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.queue.summary()).color(theme::muted()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Open folder").clicked() {
                        self.open_folder();
                    }
                    if ui.button("Clear finished").clicked() {
                        self.queue.clear_finished();
                    }
                    let cancel = egui::Button::new(RichText::new("Cancel all").color(theme::red()));
                    if ui.add_enabled(self.queue.is_busy(), cancel).clicked() {
                        self.cancel_all();
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading(RichText::new("Nagare").color(theme::blue()));
                ui.label(
                    RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .small()
                        .color(theme::muted()),
                );
            });
            self.tools_banner(ui, ctx);
            self.form_card(ui, ctx);
            ui.add_space(4.0);
            ui.label(RichText::new("Queue").strong().color(theme::blue()));
            self.queue_table(ui);
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for running in self.engines.drain(..) {
            running.engine.cancel();
        }
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::highlight())
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn status_color(status: &Status) -> egui::Color32 {
    match status {
        Status::Done => theme::green(),
        Status::Failed => theme::red(),
        Status::Downloading => theme::blue(),
        Status::Processing(_) => theme::purple(),
        Status::Retrying(_) => theme::yellow(),
        Status::Queued | Status::Skipped | Status::Cancelled => theme::muted(),
        _ => theme::fg(),
    }
}

fn open_in_file_manager(dir: &Path) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(dir).spawn()?;
    Ok(())
}
