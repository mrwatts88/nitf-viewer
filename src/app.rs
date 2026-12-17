use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};

use crate::nitf::fields::{format_latlon, group_thousands, human_bytes, lookup, preview_bytes, CLAS};
use crate::nitf::image::{self, Raster};
use crate::nitf::model::Field;
use crate::nitf::{Group, NitfFile, SegKind, Segment};
use crate::render::{self, BandStats, DisplaySettings, Stretch};

const MAX_PREVIEW_SIDE: usize = 8192;
const MAX_PREVIEW_SAMPLES: usize = 48 * 1024 * 1024;
const ACCENT: Color32 = Color32::from_rgb(0x4c, 0x9a, 0xff);

type DecodeResult = Result<(Raster, Vec<BandStats>), String>;

struct Pending {
    seg: usize,
    rx: Receiver<DecodeResult>,
}

#[derive(Clone, Copy)]
enum ZoomCmd {
    In,
    Out,
    Fit,
    Actual,
}

struct Tile {
    tex: TextureHandle,
    /// Position and size in raster pixels.
    rect: Rect,
}

struct ImageView {
    seg: usize,
    raster: Raster,
    stats: Vec<BandStats>,
    display: DisplaySettings,
    tiles: Vec<Tile>,
    rendered: Option<DisplaySettings>,
    /// Screen points per raster pixel.
    zoom: f32,
    /// Raster coordinate at the centre of the canvas.
    center: Vec2,
    needs_fit: bool,
}

#[derive(Default)]
struct Hover {
    text: String,
}

pub struct App {
    file: Option<NitfFile>,
    error: Option<String>,
    selected: usize,
    filter: String,
    hide_empty: bool,
    view: Option<ImageView>,
    view_error: Option<(usize, String)>,
    pending: Option<Pending>,
    hover: Hover,
    show_warnings: bool,
    show_help: bool,
    focus_filter: bool,
    zoom_cmd: Option<ZoomCmd>,
    /// A short message for the status bar (e.g. "Saved …"), with when it was posted.
    notice: Option<(String, std::time::Instant)>,
    /// Development aid: capture the window to a PNG after the UI settles, then exit.
    /// Set NITF_VIEWER_SCREENSHOT=out.png (and optionally NITF_VIEWER_SEGMENT=n).
    screenshot: Option<(PathBuf, u32)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, path: Option<PathBuf>) -> Self {
        setup_style(&cc.egui_ctx);
        let mut app = Self {
            file: None,
            error: None,
            selected: 0,
            filter: String::new(),
            hide_empty: true,
            view: None,
            view_error: None,
            pending: None,
            hover: Hover::default(),
            show_warnings: false,
            show_help: false,
            focus_filter: false,
            zoom_cmd: None,
            notice: None,
            screenshot: std::env::var_os("NITF_VIEWER_SCREENSHOT").map(|p| (PathBuf::from(p), 0)),
        };
        if let Some(p) = path {
            app.open(p);
        }
        if let Some(n) = std::env::var("NITF_VIEWER_SEGMENT").ok().and_then(|v| v.parse().ok()) {
            if app.file.as_ref().is_some_and(|f| n < f.segments.len()) {
                app.selected = n;
            }
        }
        if let Ok(q) = std::env::var("NITF_VIEWER_FILTER") {
            app.filter = q;
        }
        app.show_help = std::env::var_os("NITF_VIEWER_HELP").is_some();
        app
    }

    fn open(&mut self, path: PathBuf) {
        self.view = None;
        self.view_error = None;
        self.pending = None;
        self.filter.clear();
        match NitfFile::open(&path) {
            Ok(f) => {
                // Land on the first image, since that's what people open the file to see.
                self.selected = f.images().next().map(|(i, _)| i).unwrap_or(0);
                self.file = Some(f);
                self.error = None;
            }
            Err(e) => {
                self.file = None;
                self.error = Some(format!("{}\n\n{e}", path.display()));
            }
        }
    }

    fn open_dialog(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Open NITF file")
            .add_filter("NITF / NSIF", &["ntf", "nitf", "nsf", "nsif", "NTF", "NITF", "r0", "r1", "r2", "r3", "r4", "r5"])
            .add_filter("All files", &["*"])
            .pick_file()
        {
            self.open(p);
        }
    }

    /// Make sure the selected image segment is decoded (or decoding).
    fn ensure_view(&mut self, ctx: &egui::Context) {
        let Some(file) = &self.file else { return };
        let seg = &file.segments[self.selected];
        if seg.kind != SegKind::Image {
            return;
        }
        if self.view.as_ref().is_some_and(|v| v.seg == self.selected)
            || self.pending.as_ref().is_some_and(|p| p.seg == self.selected)
            || self.view_error.as_ref().is_some_and(|(s, _)| *s == self.selected)
        {
            return;
        }
        let info = seg.image.clone().expect("image segment has image info");
        let data = Arc::clone(&file.data);
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = image::decode(&info, &data, MAX_PREVIEW_SIDE, MAX_PREVIEW_SAMPLES).map(|r| {
                let s = render::band_stats(&r);
                (r, s)
            });
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.pending = Some(Pending { seg: self.selected, rx });
    }

    fn poll_pending(&mut self) {
        let Some(p) = &self.pending else { return };
        let res = match p.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("The decoder stopped unexpectedly while reading this image. The file may be malformed.".into())
            }
        };
        let seg = p.seg;
        self.pending = None;
        let Some(file) = &self.file else { return };
        match res {
            Ok((raster, stats)) => {
                let info = file.segments[seg].image.as_ref().unwrap();
                let display = DisplaySettings::defaults_for(info, &raster);
                self.view = Some(ImageView {
                    seg,
                    raster,
                    stats,
                    display,
                    tiles: Vec::new(),
                    rendered: None,
                    zoom: 1.0,
                    center: Vec2::ZERO,
                    needs_fit: true,
                });
            }
            Err(e) => self.view_error = Some((seg, e)),
        }
    }
}

fn setup_style(ctx: &egui::Context) {
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        s.visuals.selection.bg_fill = ACCENT.gamma_multiply(0.55);
        s.visuals.hyperlink_color = ACCENT;
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_pending();
        self.handle_input(&ctx);
        self.ensure_view(&ctx);

        self.top_bar(ui);
        if self.file.is_some() {
            self.classification_banner(ui);
        }
        self.status_bar(ui);

        if self.file.is_some() {
            egui::Panel::left("contents")
                .resizable(true)
                .default_size(250.0)
                .min_size(180.0)
                .show(ui, |ui| self.contents_panel(ui));
            egui::Panel::right("inspector")
                .resizable(true)
                .default_size(420.0)
                .min_size(300.0)
                .show(ui, |ui| self.inspector_panel(ui));
        }

        egui::CentralPanel::default()
            .frame(Frame::central_panel(&ctx.global_style()).inner_margin(Margin::ZERO))
            .show(ui, |ui| self.central(ui));

        self.warnings_window(&ctx);
        self.help_window(&ctx);
        drop_overlay(&ctx);
        self.maybe_screenshot(&ctx);
    }
}

impl App {
    fn maybe_screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, frames)) = &mut self.screenshot else { return };
        if self.pending.is_some() {
            ctx.request_repaint();
            return;
        }
        *frames += 1;
        if *frames == 20 {
            let path = path.clone();
            ctx.request_screenshot(move |img| {
                let file = std::fs::File::create(&path).expect("create screenshot file");
                let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width() as u32, img.height() as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let mut w = enc.write_header().expect("png header");
                w.write_image_data(img.as_raw()).expect("png data");
                drop(w);
                std::process::exit(0);
            });
        }
        ctx.request_repaint();
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).next());
        if let Some(p) = dropped {
            self.open(p);
        }
        let open = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O));
        if open {
            self.open_dialog();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.focus_filter = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F1)) {
            self.show_help = !self.show_help;
        }
        // Single-key shortcuts only apply when no text field is being edited.
        if !ctx.egui_wants_keyboard_input() {
            let (help, esc, fit, actual, zin, zout) = ctx.input(|i| {
                let plain = !i.modifiers.command && !i.modifiers.alt;
                (
                    plain && i.key_pressed(egui::Key::Questionmark),
                    i.key_pressed(egui::Key::Escape),
                    plain && i.key_pressed(egui::Key::F),
                    plain && i.key_pressed(egui::Key::Num1),
                    plain && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                    plain && i.key_pressed(egui::Key::Minus),
                )
            });
            if help {
                self.show_help = !self.show_help;
            }
            if esc {
                self.show_help = false;
            }
            self.zoom_cmd = if fit {
                Some(ZoomCmd::Fit)
            } else if actual {
                Some(ZoomCmd::Actual)
            } else if zin {
                Some(ZoomCmd::In)
            } else if zout {
                Some(ZoomCmd::Out)
            } else {
                self.zoom_cmd
            };
        }
        // Keyboard navigation between segments when no text field has focus.
        if self.file.is_some() && !ctx.egui_wants_keyboard_input() {
            let n = self.file.as_ref().unwrap().segments.len();
            let (up, down) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
            if up && self.selected > 0 {
                self.selected -= 1;
            }
            if down && self.selected + 1 < n {
                self.selected += 1;
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("◈").size(20.0).color(ACCENT));
                ui.label(RichText::new("NITF Viewer").strong().size(15.0));
                ui.add_space(12.0);
                if ui.button("📂  Open…").on_hover_text("Open a NITF file (⌘O / Ctrl+O)").clicked() {
                    self.open_dialog();
                }
                if let Some(f) = &self.file {
                    ui.add_space(8.0);
                    let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.label(RichText::new(name).strong()).on_hover_text(f.path.display().to_string());
                    chip(ui, &f.version_label, ACCENT);
                    ui.label(RichText::new(human_bytes(f.file_len()).split(" (").next().unwrap_or("").to_string()).weak());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    egui::global_theme_preference_buttons(ui);
                    ui.add_space(6.0);
                    if ui
                        .selectable_label(self.show_help, RichText::new(" ? ").strong())
                        .on_hover_text("Keyboard & mouse shortcuts (F1 or ?)")
                        .clicked()
                    {
                        self.show_help = !self.show_help;
                    }
                });
            });
            ui.add_space(4.0);
        });
    }

    fn classification_banner(&self, ui: &mut egui::Ui) {
        let Some(f) = &self.file else { return };
        let code = f.classification.trim();
        if code.is_empty() {
            return;
        }
        let (text, color) = match code {
            "U" => ("UNCLASSIFIED", Color32::from_rgb(0x00, 0x7a, 0x33)),
            "R" => ("RESTRICTED", Color32::from_rgb(0x8a, 0x6d, 0x00)),
            "C" => ("CONFIDENTIAL", Color32::from_rgb(0x00, 0x33, 0xa0)),
            "S" => ("SECRET", Color32::from_rgb(0xc8, 0x10, 0x2e)),
            "T" => ("TOP SECRET", Color32::from_rgb(0xff, 0x8c, 0x00)),
            _ => ("CLASSIFICATION UNKNOWN", Color32::DARK_GRAY),
        };
        egui::Panel::top("banner")
            .frame(Frame::NONE.fill(color).inner_margin(Margin::symmetric(8, 2)))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(text).color(Color32::WHITE).strong().size(11.0))
                        .on_hover_text(format!("File security classification: {}", lookup(CLAS, code).unwrap_or(code)));
                });
            });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(22.0);
                if self.pending.is_some() {
                    ui.spinner();
                    ui.label("Decoding image…");
                } else if let Some((msg, _)) = self.notice.as_ref().filter(|(_, t)| t.elapsed().as_secs_f32() < 5.0) {
                    ui.label(RichText::new(format!("✔ {msg}")).color(Color32::from_rgb(0x60, 0xd0, 0x70)));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                } else if !self.hover.text.is_empty() {
                    ui.label(RichText::new(&self.hover.text).monospace());
                } else if let Some(f) = &self.file {
                    let counts = segment_counts(f);
                    ui.label(RichText::new(counts).weak());
                } else {
                    ui.label(RichText::new("Open a file or drop one onto the window").weak());
                }
                if let Some(f) = &self.file {
                    if !f.warnings.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let t = format!("⚠ {} warning{}", f.warnings.len(), if f.warnings.len() == 1 { "" } else { "s" });
                            if ui.button(RichText::new(t).color(Color32::from_rgb(0xe0, 0xa0, 0x30))).clicked() {
                                self.show_warnings = !self.show_warnings;
                            }
                        });
                    }
                }
            });
        });
        self.hover.text.clear();
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        let cmd = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        egui::Window::new("Keyboard & mouse")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .anchor(egui::Align2::RIGHT_TOP, vec2(-16.0, 56.0))
            .show(ctx, |ui| {
                let sections: [(&str, Vec<(String, &str)>); 4] = [
                    ("FILE", vec![
                        (format!("{cmd}O"), "Open a file"),
                        ("Drag & drop".into(), "Open a file dropped on the window"),
                        ("↑  ↓".into(), "Previous / next segment"),
                    ]),
                    ("IMAGE", vec![
                        ("Drag".into(), "Pan"),
                        ("Scroll / pinch".into(), "Zoom at the pointer"),
                        ("Double-click  or  F".into(), "Fit to window"),
                        ("1".into(), "Actual size (1 image px : 1 screen px)"),
                        ("+  −".into(), "Zoom in / out"),
                        ("Hover".into(), "Pixel values and lat/lon in the status bar"),
                    ]),
                    ("METADATA", vec![
                        (format!("{cmd}F"), "Filter fields by name, tag or value"),
                        ("Click a value".into(), "Copy it"),
                        ("Right-click".into(), "Copy value, raw value or tag"),
                        ("Hover a value".into(), "Byte offset and raw text"),
                    ]),
                    ("HELP", vec![("?  or  F1".into(), "Show / hide this panel"), ("Esc".into(), "Close it")]),
                ];
                egui::Grid::new("shortcuts").num_columns(2).spacing(vec2(18.0, 6.0)).min_col_width(130.0).show(ui, |ui| {
                    for (i, (title, rows)) in sections.iter().enumerate() {
                        let heading = RichText::new(*title).small().strong().weak();
                        if i > 0 {
                            // Extra space above every heading after the first.
                            ui.vertical(|ui| {
                                ui.add_space(8.0);
                                ui.label(heading);
                            });
                        } else {
                            ui.label(heading);
                        }
                        ui.end_row();
                        for (k, v) in rows {
                            ui.label(RichText::new(k).strong());
                            ui.label(*v);
                            ui.end_row();
                        }
                    }
                });
                ui.add_space(6.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("NITF Viewer {}", env!("CARGO_PKG_VERSION"))).weak());
                    ui.hyperlink_to("Project page", env!("CARGO_PKG_REPOSITORY"));
                });
            });
        self.show_help = open;
    }

    fn warnings_window(&mut self, ctx: &egui::Context) {
        let Some(f) = &self.file else { return };
        let mut open = self.show_warnings;
        egui::Window::new("Parsing warnings").open(&mut open).default_width(480.0).show(ctx, |ui| {
            for w in &f.warnings {
                ui.label(format!("• {w}"));
            }
        });
        self.show_warnings = open;
    }

    fn contents_panel(&mut self, ui: &mut egui::Ui) {
        let Some(f) = &self.file else { return };
        ui.add_space(8.0);
        ui.label(RichText::new("CONTENTS").small().strong().weak());
        ui.add_space(4.0);
        let mut clicked = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let mut last_kind = None;
            for (i, s) in f.segments.iter().enumerate() {
                if last_kind != Some(s.kind) && s.kind != SegKind::FileHeader {
                    ui.add_space(6.0);
                    ui.label(RichText::new(section_name(s.kind)).small().weak());
                }
                last_kind = Some(s.kind);
                if segment_row(ui, s, i == self.selected).clicked() {
                    clicked = Some(i);
                }
            }
        });
        if let Some(i) = clicked {
            self.selected = i;
        }
    }

    fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        let Some(f) = &self.file else { return };
        let seg = &f.segments[self.selected];
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(seg_icon(seg.kind)).size(18.0));
            ui.vertical(|ui| {
                ui.label(RichText::new(seg.label()).strong().size(15.0));
                if !seg.title.is_empty() {
                    ui.label(RichText::new(&seg.title).weak());
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Copy all").on_hover_text("Copy this segment's metadata as text").clicked() {
                    ui.ctx().copy_text(group_to_text(&seg.header));
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("🔍 Filter fields by name, tag or value  (⌘F)")
                    .desired_width(ui.available_width() - 110.0),
            );
            if self.focus_filter {
                resp.request_focus();
                self.focus_filter = false;
            }
            ui.checkbox(&mut self.hide_empty, "Hide empty");
        });
        ui.add_space(2.0);
        ui.label(
            RichText::new(format!(
                "Subheader at byte {} · {} · data {}",
                group_thousands(seg.header_offset as i64),
                short_bytes(seg.header_len),
                short_bytes(seg.data_len)
            ))
            .small()
            .weak(),
        );
        ui.separator();

        let filter = self.filter.trim().to_lowercase();
        let hide_empty = self.hide_empty;
        let view = self.view.as_mut().filter(|v| v.seg == self.selected);
        let mut save_png = false;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if let (Some(v), Some(info)) = (view, seg.image.as_ref()) {
                if filter.is_empty() {
                    save_png = display_section(ui, v, info);
                    stats_section(ui, v, info);
                }
            }
            let ctx = FieldCtx { filter: &filter, hide_empty };
            let mut shown = 0;
            if seg.header.fields.iter().any(|f| ctx.visible(f)) {
                shown += fields_ui(ui, &seg.header.fields, &ctx);
            }
            for (gi, g) in seg.header.groups.iter().enumerate() {
                shown += group_ui(ui, g, 0, Id::unique(("g", self.selected, gi)), &ctx);
            }
            if let Some(note) = &seg.header.note {
                note_box(ui, note, true);
            }
            if shown == 0 && !filter.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("No fields match the filter.").weak()));
            }
        });
        if save_png {
            self.save_png();
        }
    }

    /// Save the selected image, as currently displayed, to a PNG chosen by the user.
    fn save_png(&mut self) {
        let (Some(f), Some(view)) = (&self.file, self.view.as_ref().filter(|v| v.seg == self.selected)) else { return };
        let seg = &f.segments[self.selected];
        let Some(info) = seg.image.as_ref() else { return };
        let stem = f.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "image".into());
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save image as PNG")
            .set_file_name(format!("{stem}_image{}.png", seg.index))
            .add_filter("PNG image", &["png"])
            .save_file()
        else {
            return;
        };
        let img = render::render(&view.raster, &view.stats, info, &view.display);
        let msg = match crate::export::write_png(&path, &img) {
            Ok(()) => format!("Saved {} ({} × {})", path.display(), img.width(), img.height()),
            Err(e) => format!("Could not save the PNG: {e}"),
        };
        self.notice = Some((msg, std::time::Instant::now()));
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        if self.file.is_none() {
            self.empty_state(ui);
            return;
        }
        let f = self.file.as_ref().unwrap();
        let seg = &f.segments[self.selected];
        match seg.kind {
            SegKind::Image => self.image_area(ui),
            SegKind::FileHeader => {
                if let Some(i) = overview(ui, f) {
                    self.selected = i;
                }
            }
            _ => content_area(ui, f, seg),
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new("◈").size(56.0).color(ACCENT));
            ui.add_space(8.0);
            ui.label(RichText::new("Open a NITF file").size(22.0).strong());
            ui.label(RichText::new("NITF 2.0, NITF 2.1 and NSIF 1.0 · drop a file here or").weak());
            ui.add_space(8.0);
            if ui.add(egui::Button::new(RichText::new("Choose file…").size(15.0)).min_size(vec2(160.0, 32.0))).clicked() {
                self.open_dialog();
            }
            ui.add_space(6.0);
            ui.label(RichText::new("Press ? for keyboard and mouse shortcuts").small().weak());
            if let Some(e) = &self.error {
                ui.add_space(20.0);
                ui.set_max_width(560.0);
                note_box(ui, e, true);
            }
        });
    }

    fn image_area(&mut self, ui: &mut egui::Ui) {
        let sel = self.selected;
        let f = self.file.as_ref().unwrap();
        let seg = &f.segments[sel];
        let info = seg.image.as_ref().unwrap();

        if let Some((s, e)) = &self.view_error {
            if *s == sel {
                centered_message(ui, "This image could not be displayed", e);
                return;
            }
        }
        let Some(view) = self.view.as_mut().filter(|v| v.seg == sel) else {
            ui.centered_and_justified(|ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Decoding {} × {} image…", group_thousands(info.ncols as i64), group_thousands(info.nrows as i64)));
                });
            });
            return;
        };

        // Upload textures when display settings change.
        if view.rendered.as_ref() != Some(&view.display) {
            let img = render::render(&view.raster, &view.stats, info, &view.display);
            let max = ui.ctx().input(|i| i.max_texture_side).min(4096);
            view.tiles = make_tiles(ui.ctx(), &img, max, sel);
            view.rendered = Some(view.display.clone());
        }

        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, if ui.visuals().dark_mode { Color32::from_gray(18) } else { Color32::from_gray(225) });

        let (rw, rh) = (view.raster.width as f32, view.raster.height as f32);
        let fit = (rect.width() / rw).min(rect.height() / rh) * 0.95;
        if view.needs_fit {
            view.zoom = fit;
            view.center = vec2(rw / 2.0, rh / 2.0);
            view.needs_fit = false;
        }

        // Keyboard zoom.
        let ppp_now = ui.ctx().pixels_per_point();
        match self.zoom_cmd.take() {
            Some(ZoomCmd::In) => zoom_about(view, rect, rect.center(), 1.25, fit),
            Some(ZoomCmd::Out) => zoom_about(view, rect, rect.center(), 1.0 / 1.25, fit),
            Some(ZoomCmd::Fit) => view.needs_fit = true,
            Some(ZoomCmd::Actual) => view.zoom = view.raster.step as f32 / ppp_now,
            None => {}
        }

        // Pan & zoom.
        if resp.dragged() {
            view.center -= resp.drag_delta() / view.zoom;
        }
        if resp.double_clicked() {
            view.needs_fit = true;
        }
        if let Some(p) = resp.hover_pos() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            let factor = pinch * (scroll * 0.0025).exp();
            if (factor - 1.0).abs() > 1e-4 {
                zoom_about(view, rect, p, factor, fit);
            }
        }

        let to_screen = |v: &ImageView, rp: Pos2| -> Pos2 { rect.center() + (rp.to_vec2() - v.center) * v.zoom };
        let img_rect = Rect::from_min_max(to_screen(view, Pos2::ZERO), to_screen(view, pos2(rw, rh)));
        painter.rect_filled(img_rect, 0.0, Color32::from_gray(if ui.visuals().dark_mode { 30 } else { 205 }));
        for t in &view.tiles {
            let r = Rect::from_min_max(to_screen(view, t.rect.min), to_screen(view, t.rect.max));
            painter.image(t.tex.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        painter.rect_stroke(img_rect, 0.0, Stroke::new(1.0, Color32::from_gray(90)), egui::StrokeKind::Outside);

        // Hover readout.
        if let Some(p) = resp.hover_pos() {
            let rp = view.center + (p - rect.center()) / view.zoom;
            if rp.x >= 0.0 && rp.y >= 0.0 && rp.x < rw && rp.y < rh {
                let (x, y) = (rp.x as usize, rp.y as usize);
                self.hover.text = readout(view, info, x, y);
            }
        }

        // Info overlay.
        let step = view.raster.step;
        let ppp = ui.ctx().pixels_per_point();
        let pct = view.zoom * ppp / step as f32 * 100.0;
        let mut lines = vec![format!(
            "{} × {} px · {} band{} · {}-bit {} · {}",
            group_thousands(info.ncols as i64),
            group_thousands(info.nrows as i64),
            info.nbands(),
            if info.nbands() == 1 { "" } else { "s" },
            info.abpp.max(1),
            info.pvtype,
            info.compression_name()
        )];
        lines.push(format!("Zoom {pct:.0}%"));
        if step > 1 {
            lines.push(format!("Preview at 1/{step} resolution"));
        }
        lines.extend(view.raster.notes.iter().cloned());
        overlay_chip(ui, rect, &lines.join("\n"));

        // Zoom buttons, bottom right.
        let btn_area = Rect::from_min_size(rect.right_bottom() - vec2(170.0, 44.0), vec2(160.0, 34.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(btn_area), |ui| {
            Frame::popup(ui.style()).inner_margin(Margin::same(4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("−").on_hover_text("Zoom out").clicked() {
                        zoom_about(view, rect, rect.center(), 1.0 / 1.25, fit);
                    }
                    if ui.button("+").on_hover_text("Zoom in").clicked() {
                        zoom_about(view, rect, rect.center(), 1.25, fit);
                    }
                    if ui.button("Fit").on_hover_text("Fit to window (double-click)").clicked() {
                        view.needs_fit = true;
                    }
                    if ui.button("1:1").on_hover_text("One image pixel per screen pixel").clicked() {
                        view.zoom = step as f32 / ppp;
                    }
                });
            });
        });
    }
}

fn zoom_about(view: &mut ImageView, rect: Rect, p: Pos2, factor: f32, fit: f32) {
    let before = view.center + (p - rect.center()) / view.zoom;
    view.zoom = (view.zoom * factor).clamp(fit * 0.1, 64.0);
    let after = view.center + (p - rect.center()) / view.zoom;
    view.center += before - after;
}

fn make_tiles(ctx: &egui::Context, img: &egui::ColorImage, max: usize, seg: usize) -> Vec<Tile> {
    let (w, h) = (img.width(), img.height());
    let opts = TextureOptions {
        magnification: egui::TextureFilter::Nearest,
        minification: egui::TextureFilter::Linear,
        wrap_mode: egui::TextureWrapMode::ClampToEdge,
        mipmap_mode: Some(egui::TextureFilter::Linear),
    };
    let mut tiles = Vec::new();
    for ty in (0..h).step_by(max) {
        for tx in (0..w).step_by(max) {
            let tw = max.min(w - tx);
            let th = max.min(h - ty);
            let region = img.region_by_pixels([tx, ty], [tw, th]);
            let tex = ctx.load_texture(format!("seg{seg}-{tx}-{ty}"), region, opts);
            tiles.push(Tile {
                tex,
                rect: Rect::from_min_size(pos2(tx as f32, ty as f32), vec2(tw as f32, th as f32)),
            });
        }
    }
    tiles
}

fn band_name(info: &crate::nitf::ImageInfo, raster: &Raster, i: usize) -> String {
    if i >= info.nbands() {
        return raster.derived.get(i - info.nbands()).cloned().unwrap_or_else(|| format!("Band {}", i + 1));
    }
    let code = info.bands.get(i).map(|b| b.irepband.trim()).unwrap_or("");
    let sub = info.bands.get(i).map(|b| b.isubcat.trim()).unwrap_or("");
    let mut s = format!("Band {}", i + 1);
    if !code.is_empty() {
        s.push_str(&format!(" ({code})"));
    } else if !sub.is_empty() {
        s.push_str(&format!(" ({sub})"));
    }
    s
}

const CHANNEL_COLORS: [Color32; 3] = [
    Color32::from_rgb(0xf0, 0x60, 0x60),
    Color32::from_rgb(0x60, 0xd0, 0x70),
    Color32::from_rgb(0x60, 0x90, 0xf0),
];

/// Display controls, laid out vertically for the sidebar, with a histogram that shows the
/// current stretch range.
/// Returns true when "Save as PNG…" was clicked.
fn display_section(ui: &mut egui::Ui, view: &mut ImageView, info: &crate::nitf::ImageInfo) -> bool {
    let mut save = false;
    egui::CollapsingHeader::new(RichText::new("Display").strong().size(14.0))
        .id_salt(("display", view.seg))
        .default_open(true)
        .show(ui, |ui| {
            let nb = view.raster.nbands;
            let label_w = 64.0;
            let row = |ui: &mut egui::Ui, label: RichText, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.horizontal(|ui| {
                    ui.add_sized([label_w, 22.0], egui::Label::new(label));
                    add(ui);
                });
            };
            let raster = &view.raster;
            let d = &mut view.display;

            if nb >= 3 {
                row(ui, RichText::new("Mode"), &mut |ui| {
                    ui.selectable_value(&mut d.color, true, "Color");
                    ui.selectable_value(&mut d.color, false, "Single band");
                });
            }
            if d.color && nb >= 3 {
                for (k, name) in ["Red", "Green", "Blue"].iter().enumerate() {
                    row(ui, RichText::new(*name).color(CHANNEL_COLORS[k]), &mut |ui| {
                        egui::ComboBox::from_id_salt(("rgb", k))
                            .selected_text(band_name(info, raster, d.rgb[k]))
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                for b in 0..nb {
                                    ui.selectable_value(&mut d.rgb[k], b, band_name(info, raster, b));
                                }
                            });
                    });
                }
            } else if nb > 1 {
                row(ui, RichText::new("Band"), &mut |ui| {
                    egui::ComboBox::from_id_salt("gray")
                        .selected_text(band_name(info, raster, d.gray))
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for b in 0..nb {
                                ui.selectable_value(&mut d.gray, b, band_name(info, raster, b));
                            }
                        });
                });
            }
            let has_lut = !d.color && info.bands.get(d.gray).is_some_and(|b| !b.luts.is_empty());
            if has_lut {
                row(ui, RichText::new("Palette"), &mut |ui| {
                    ui.checkbox(&mut d.use_lut, "Apply lookup table");
                });
            }
            let lut_active = has_lut && d.use_lut;
            ui.add_enabled_ui(!lut_active, |ui| {
                row(ui, RichText::new("Stretch"), &mut |ui| {
                    egui::ComboBox::from_id_salt("stretch")
                        .selected_text(d.stretch.label())
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for s in Stretch::ALL {
                                ui.selectable_value(&mut d.stretch, s, s.label());
                            }
                        });
                });
                row(ui, RichText::new("Gamma"), &mut |ui| {
                    ui.spacing_mut().slider_width = (ui.available_width() - 60.0).max(60.0);
                    ui.add(egui::Slider::new(&mut d.gamma, 0.2..=3.0).fixed_decimals(2));
                });
                row(ui, RichText::new(""), &mut |ui| {
                    ui.checkbox(&mut d.invert, "Invert");
                });
            });

            ui.add_space(4.0);
            let shown: Vec<(usize, Color32)> = if d.color && nb >= 3 {
                d.rgb.iter().copied().zip(CHANNEL_COLORS).collect()
            } else {
                vec![(d.gray, ui.visuals().text_color())]
            };
            let ranges: Vec<Option<(f32, f32)>> = shown
                .iter()
                .map(|&(b, _)| (!lut_active).then(|| render::range_for(d.stretch, &view.stats[b], info)))
                .collect();
            histogram(ui, &view.stats, &shown, &ranges);
            ui.horizontal(|ui| {
                let note = if lut_active { "Colors come from the file's lookup table" } else { "Lines mark the stretch range; values outside it clip" };
                ui.label(RichText::new(note).small().weak());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Reset").on_hover_text("Restore default display settings").clicked() {
                        *d = DisplaySettings::defaults_for(info, raster);
                    }
                });
            });
            ui.add_space(2.0);
            let tip = if raster.step > 1 {
                format!(
                    "Save the image with these display settings. This large image is shown at 1/{} resolution, \
                     and the PNG is saved at that size ({} × {}).",
                    raster.step, raster.width, raster.height
                )
            } else {
                format!("Save the image with these display settings ({} × {} px)", raster.width, raster.height)
            };
            if ui.add_sized([ui.available_width(), 26.0], egui::Button::new("💾  Save as PNG…")).on_hover_text(tip).clicked() {
                save = true;
            }
        });
    ui.add_space(4.0);
    save
}

fn readout(view: &ImageView, info: &crate::nitf::ImageInfo, x: usize, y: usize) -> String {
    let step = view.raster.step;
    let (fx, fy) = (x * step, y * step);
    let px = view.raster.pixel(x, y);
    let vals: Vec<String> = px
        .iter()
        .enumerate()
        .take(8)
        .map(|(i, v)| {
            let code = info.bands.get(i).map(|b| b.irepband.trim()).filter(|c| !c.is_empty()).unwrap_or("");
            let label = if code.is_empty() || px.len() == 1 { if px.len() == 1 { "value".into() } else { format!("b{}", i + 1) } } else { code.to_string() };
            format!("{label} {}", fmt_value(*v))
        })
        .collect();
    let mut s = format!("x {fx}  y {fy}   {}", vals.join("  "));
    if px.len() > 8 {
        s.push_str(&format!("  … +{} bands", px.len() - 8));
    }
    if let Some(c) = info.corners {
        let u = (fx as f64 + 0.5) / info.ncols as f64;
        let v = (fy as f64 + 0.5) / info.nrows as f64;
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let lat = lerp(lerp(c[0].0, c[1].0, u), lerp(c[3].0, c[2].0, u), v);
        let lon = lerp(lerp(c[0].1, c[1].1, u), lerp(c[3].1, c[2].1, u), v);
        s.push_str(&format!("   ≈ {}", format_latlon(lat, lon)));
    }
    s
}

fn fmt_value(v: f32) -> String {
    if !v.is_finite() {
        "—".into()
    } else if v.fract() == 0.0 && v.abs() < 1e9 {
        format!("{}", v as i64)
    } else if v.abs() >= 100.0 {
        format!("{v:.1}")
    } else if v.abs() >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.4}")
    }
}

fn overlay_chip(ui: &egui::Ui, rect: Rect, text: &str) {
    let painter = ui.painter_at(rect);
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(12.0), Color32::from_gray(230));
    let pad = vec2(8.0, 6.0);
    let r = Rect::from_min_size(rect.left_top() + vec2(10.0, 10.0), galley.size() + pad * 2.0);
    painter.rect_filled(r, CornerRadius::same(6), Color32::from_black_alpha(170));
    painter.galley(r.min + pad, galley, Color32::WHITE);
}

fn drop_overlay(ctx: &egui::Context) {
    let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
    if !hovering {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
    let rect = ctx.content_rect();
    painter.rect_filled(rect, 0.0, Color32::from_black_alpha(180));
    painter.rect_stroke(rect.shrink(16.0), CornerRadius::same(12), Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Drop to open", egui::FontId::proportional(28.0), Color32::WHITE);
}

fn centered_message(ui: &mut egui::Ui, title: &str, body: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.3);
        ui.label(RichText::new(title).size(18.0).strong());
        ui.add_space(6.0);
        ui.set_max_width(520.0);
        ui.label(RichText::new(body).weak());
    });
}

fn chip(ui: &mut egui::Ui, text: &str, color: Color32) {
    Frame::NONE
        .fill(color.gamma_multiply(0.18))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(color));
        });
}

fn seg_icon(kind: SegKind) -> &'static str {
    match kind {
        SegKind::FileHeader => "📄",
        SegKind::Image => "🖼",
        SegKind::Graphic => "✏",
        SegKind::Label => "🏷",
        SegKind::Text => "🗒",
        SegKind::DataExtension => "📦",
        SegKind::ReservedExtension => "📦",
    }
}

fn section_name(kind: SegKind) -> &'static str {
    match kind {
        SegKind::FileHeader => "FILE",
        SegKind::Image => "IMAGES",
        SegKind::Graphic => "GRAPHICS",
        SegKind::Label => "LABELS",
        SegKind::Text => "TEXT",
        SegKind::DataExtension => "DATA EXTENSIONS",
        SegKind::ReservedExtension => "RESERVED EXTENSIONS",
    }
}

fn segment_summary(s: &Segment) -> String {
    match (&s.image, s.kind) {
        (Some(i), _) => format!("{} × {} · {} · {}", i.ncols, i.nrows, i.irep, i.compression_name()),
        (_, SegKind::FileHeader) => "Header & directory".into(),
        _ => short_bytes(s.data_len),
    }
}

fn segment_row(ui: &mut egui::Ui, s: &Segment, selected: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 46.0), Sense::click());
    let vis = ui.visuals();
    let bg = if selected {
        ACCENT.gamma_multiply(0.25)
    } else if resp.hovered() {
        vis.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), bg);
    if selected {
        p.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 8.0), vec2(3.0, rect.height() - 16.0)), CornerRadius::same(2), ACCENT);
    }
    let text = vis.text_color();
    let weak = vis.weak_text_color();
    p.text(rect.left_center() + vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, seg_icon(s.kind), egui::FontId::proportional(18.0), text);
    let mut title = s.label();
    if !s.title.is_empty() && s.kind != SegKind::FileHeader {
        title = format!("{title} · {}", s.title);
    }
    let x = rect.left() + 40.0;
    let max_w = rect.right() - x - 6.0;
    let mut job = egui::text::LayoutJob::simple_singleline(title, egui::FontId::proportional(13.5), text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
    let title_g = ui.painter().layout_job(job);
    p.galley(pos2(x, rect.top() + 6.0), title_g, text);
    let mut sub_job = egui::text::LayoutJob::simple_singleline(segment_summary(s), egui::FontId::proportional(11.5), weak);
    sub_job.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
    let sub = ui.painter().layout_job(sub_job);
    p.galley(pos2(x, rect.top() + 25.0), sub, weak);
    if s.tre_count > 0 {
        resp.clone().on_hover_text(format!("{} TRE{}", s.tre_count, if s.tre_count == 1 { "" } else { "s" }))
    } else {
        resp
    }
}

fn short_bytes(n: u64) -> String {
    human_bytes(n).split(" (").next().unwrap_or("").to_string()
}

fn segment_counts(f: &NitfFile) -> String {
    let mut parts = Vec::new();
    for k in [SegKind::Image, SegKind::Graphic, SegKind::Label, SegKind::Text, SegKind::DataExtension, SegKind::ReservedExtension] {
        let n = f.segments.iter().filter(|s| s.kind == k).count();
        if n > 0 {
            parts.push(format!("{n} {}{}", k.noun().to_lowercase(), if n == 1 { "" } else { "s" }));
        }
    }
    if parts.is_empty() {
        "No segments".into()
    } else {
        parts.join(" · ")
    }
}

// ───────────────────────────── Inspector ─────────────────────────────

struct FieldCtx<'a> {
    filter: &'a str,
    hide_empty: bool,
}

impl FieldCtx<'_> {
    fn visible(&self, f: &Field) -> bool {
        if self.hide_empty && f.is_empty() {
            return false;
        }
        if self.filter.is_empty() {
            return true;
        }
        let q = self.filter;
        f.tag.to_lowercase().contains(q)
            || f.name.to_lowercase().contains(q)
            || f.raw.to_lowercase().contains(q)
            || f.pretty.as_deref().is_some_and(|p| p.to_lowercase().contains(q))
    }

    fn group_matches(&self, g: &Group) -> bool {
        let q = self.filter;
        g.fields.iter().any(|f| self.visible(f))
            || g.groups.iter().any(|x| self.group_matches(x))
            || (!q.is_empty() && (g.title.to_lowercase().contains(q) || g.subtitle.to_lowercase().contains(q)))
    }
}

fn group_ui(ui: &mut egui::Ui, g: &Group, depth: usize, id: Id, ctx: &FieldCtx) -> usize {
    if !ctx.group_matches(g) && g.note.is_none() {
        return 0;
    }
    if !ctx.filter.is_empty() && !ctx.group_matches(g) {
        return 0;
    }
    let label = if g.subtitle.is_empty() || g.title.starts_with("TREs") {
        g.title.clone()
    } else {
        format!("{}  ·  {}", g.title, g.subtitle)
    };
    let mut title = RichText::new(label).strong();
    if depth == 0 {
        title = title.size(14.0);
    }
    // A filter that matches the group itself (e.g. a TRE tag) reveals the whole group.
    let q = ctx.filter;
    let all = FieldCtx { filter: "", hide_empty: ctx.hide_empty };
    let ctx = if !q.is_empty() && (g.title.to_lowercase().contains(q) || g.subtitle.to_lowercase().contains(q)) { &all } else { ctx };
    let header = egui::CollapsingHeader::new(title)
        .id_salt(id)
        .default_open(!g.collapsed && depth < 2)
        .open((!q.is_empty()).then_some(true));
    let mut shown = 0;
    let resp = header.show(ui, |ui| {
        if !g.subtitle.is_empty() && g.title.starts_with("TREs") {
            ui.label(RichText::new(format!("{} records", g.groups.len())).small().weak());
        }
        if let Some(n) = &g.note {
            note_box(ui, n, n.starts_with("Parsing stopped") || n.starts_with("Expected"));
        }
        shown += fields_ui(ui, &g.fields, ctx);
        for (i, sub) in g.groups.iter().enumerate() {
            shown += group_ui(ui, sub, depth + 1, id.with(i), ctx);
        }
        let hidden = g.fields.iter().filter(|f| ctx.hide_empty && f.is_empty()).count();
        if hidden > 0 && ctx.filter.is_empty() {
            ui.label(RichText::new(format!("{hidden} empty field{} hidden", if hidden == 1 { "" } else { "s" })).small().weak());
        }
    });
    let _ = resp;
    shown.max(1)
}

fn fields_ui(ui: &mut egui::Ui, fields: &[Field], ctx: &FieldCtx) -> usize {
    let mut n = 0;
    let name_w = (ui.available_width() * 0.38).clamp(110.0, 190.0);
    for f in fields.iter().filter(|f| ctx.visible(f)) {
        field_row(ui, f, name_w, n % 2 == 1);
        n += 1;
    }
    n
}

fn field_row(ui: &mut egui::Ui, f: &Field, name_w: f32, stripe: bool) {
    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let full_w = ui.available_width();
    let weak = ui.visuals().weak_text_color();
    let outer = ui.allocate_ui_with_layout(vec2(full_w, 0.0), Layout::left_to_right(Align::Min), |ui| {
        ui.allocate_ui_with_layout(vec2(name_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(name_w);
            ui.add(egui::Label::new(RichText::new(&f.name)).wrap());
            ui.label(RichText::new(&f.tag).monospace().size(10.5).color(weak));
        });
        let value_w = ui.available_width();
        ui.allocate_ui_with_layout(vec2(value_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(value_w);
            value_ui(ui, f);
        });
    });
    if stripe {
        let c = if ui.visuals().dark_mode { Color32::from_white_alpha(6) } else { Color32::from_black_alpha(8) };
        let row = outer.response.rect.expand2(vec2(3.0, 2.0));
        ui.painter().set(bg_idx, egui::Shape::rect_filled(row, 3.0, c));
    }
    ui.add_space(2.0);
}

fn value_ui(ui: &mut egui::Ui, f: &Field) -> egui::Response {
    let weak = ui.visuals().weak_text_color();
    if f.is_empty() {
        return ui.label(RichText::new("—").color(weak));
    }
    let tip = {
        let mut t = format!("{} · offset {} · {} byte{}", f.tag, group_thousands(f.offset as i64), f.len, if f.len == 1 { "" } else { "s" });
        if f.pretty.is_some() && f.raw.len() < 200 {
            t.push_str(&format!("\nRaw: \"{}\"", f.raw));
        }
        t.push_str("\nClick to copy");
        t
    };
    let resp = if f.tag == "FBKGC" || f.tag == "LTC" || f.tag == "LBC" {
        ui.horizontal(|ui| {
            let c = u32::from_str_radix(f.raw.trim(), 16).unwrap_or(0);
            let col = Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
            let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, col);
            ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, weak), egui::StrokeKind::Inside);
            ui.add(egui::Label::new(f.display()).sense(Sense::click()))
        })
        .inner
    } else {
        let text = f.display();
        let multiline = text.contains('\n');
        let rt = if multiline && text.len() > 200 { RichText::new(text).monospace().size(11.0) } else { RichText::new(text) };
        ui.add(egui::Label::new(rt).wrap().sense(Sense::click()))
    };
    let resp = resp.on_hover_text(tip);
    if resp.clicked() {
        ui.ctx().copy_text(f.display().to_string());
    }
    resp.context_menu(|ui| {
        if ui.button("Copy value").clicked() {
            ui.ctx().copy_text(f.display().to_string());
            ui.close();
        }
        if ui.button("Copy raw value").clicked() {
            ui.ctx().copy_text(f.raw.clone());
            ui.close();
        }
        if ui.button("Copy tag").clicked() {
            ui.ctx().copy_text(f.tag.clone());
            ui.close();
        }
    });
    resp
}

fn note_box(ui: &mut egui::Ui, text: &str, warn: bool) {
    let color = if warn { Color32::from_rgb(0xe0, 0xa0, 0x30) } else { ui.visuals().weak_text_color() };
    Frame::NONE
        .fill(color.gamma_multiply(0.08))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.4)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let rt = if text.contains("  ") || text.lines().count() > 3 { RichText::new(text).monospace().size(11.0) } else { RichText::new(text) };
            ui.add(egui::Label::new(rt).wrap());
        });
    ui.add_space(4.0);
}

fn stats_section(ui: &mut egui::Ui, v: &ImageView, info: &crate::nitf::ImageInfo) {
    egui::CollapsingHeader::new(RichText::new("Pixel Statistics").strong().size(14.0))
        .id_salt(("stats", v.seg))
        .default_open(false)
        .show(ui, |ui| {
            if v.raster.step > 1 {
                ui.label(RichText::new(format!("Computed from the 1/{} preview", v.raster.step)).small().weak());
            }
            egui::Grid::new(("statgrid", v.seg)).num_columns(5).striped(true).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                for h in ["Band", "Min", "Max", "Mean", "2–98%"] {
                    ui.label(RichText::new(h).small().weak());
                }
                ui.end_row();
                for (i, s) in v.stats.iter().enumerate().take(64) {
                    ui.label(band_name(info, &v.raster, i));
                    ui.label(fmt_value(s.min));
                    ui.label(fmt_value(s.max));
                    ui.label(format!("{:.1}", s.mean));
                    ui.label(format!("{} – {}", fmt_value(s.p2), fmt_value(s.p98)));
                    ui.end_row();
                }
            });
        });
    ui.add_space(4.0);
}

fn histogram(ui: &mut egui::Ui, stats: &[BandStats], shown: &[(usize, Color32)], ranges: &[Option<(f32, f32)>]) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 80.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    for (k, &(b, color)) in shown.iter().enumerate() {
        let Some(s) = stats.get(b) else { continue };
        let span = (s.max - s.min).max(f32::EPSILON);
        let x_of = |v: f32| rect.left() + rect.width() * ((v - s.min) / span).clamp(0.0, 1.0);
        let maxc = s.hist.iter().copied().max().unwrap_or(1).max(1) as f32;
        let n = s.hist.len();
        let pts: Vec<Pos2> = s
            .hist
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let x = rect.left() + rect.width() * i as f32 / (n - 1) as f32;
                // Square-root scale keeps small bins visible.
                let y = rect.bottom() - 4.0 - (rect.height() - 8.0) * (c as f32 / maxc).sqrt();
                pos2(x, y)
            })
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
        // Shade the clipped regions once (they coincide for typical stretches) and mark the edges.
        if let Some(Some((lo, hi))) = ranges.get(k) {
            let (xl, xh) = (x_of(*lo), x_of(*hi));
            for x in [xl, xh] {
                p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.5, color.gamma_multiply(0.8)));
            }
        }
    }
}

fn group_to_text(g: &Group) -> String {
    fn walk(g: &Group, depth: usize, out: &mut String) {
        let pad = "  ".repeat(depth);
        out.push_str(&format!("{pad}{}{}\n", g.title, if g.subtitle.is_empty() { String::new() } else { format!(" — {}", g.subtitle) }));
        for f in &g.fields {
            out.push_str(&format!("{pad}  {} ({}): {}\n", f.name, f.tag, f.display().replace('\n', &format!("\n{pad}    "))));
        }
        for s in &g.groups {
            walk(s, depth + 1, out);
        }
    }
    let mut s = String::new();
    walk(g, 0, &mut s);
    s
}

// ───────────────────────────── Other content ─────────────────────────────

/// File overview shown for the file header. Returns a segment to jump to.
fn overview(ui: &mut egui::Ui, f: &NitfFile) -> Option<usize> {
    let mut jump = None;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin::same(28)).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(760.0) - 8.0);
            let title = if f.title.is_empty() { "Untitled file".to_string() } else { f.title.clone() };
            ui.label(RichText::new(title).size(24.0).strong());
            let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(RichText::new(name).weak());
            ui.add_space(16.0);
            let h = &f.segments[0].header;
            let get = |tag: &str| h.find(tag).map(|x| x.display().to_string()).filter(|s| !s.trim().is_empty());
            ui.horizontal_wrapped(|ui| {
                stat_card(ui, "Format", &f.version_label);
                stat_card(ui, "Size", &short_bytes(f.file_len()));
                if let Some(d) = get("FDT") {
                    stat_card(ui, "Created", &d);
                }
                if let Some(o) = get("OSTAID") {
                    stat_card(ui, "Originating station", &o);
                }
                if let Some(o) = get("ONAME") {
                    stat_card(ui, "Originator", &o);
                }
                if let Some(c) = get("CLEVEL") {
                    stat_card(ui, "Complexity level", &c);
                }
            });
            ui.add_space(20.0);
            let imgs: Vec<_> = f.images().collect();
            if !imgs.is_empty() {
                ui.label(RichText::new("IMAGES").small().strong().weak());
                ui.add_space(4.0);
                for (i, s) in imgs {
                    let info = s.image.as_ref().unwrap();
                    let resp = Frame::group(ui.style())
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("🖼").size(26.0));
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(format!("{} · {}", s.label(), s.title)).strong());
                                    ui.label(
                                        RichText::new(format!(
                                            "{} × {} px · {} band{} · {}-bit · {} · {}",
                                            group_thousands(info.ncols as i64),
                                            group_thousands(info.nrows as i64),
                                            info.nbands(),
                                            if info.nbands() == 1 { "" } else { "s" },
                                            info.abpp,
                                            info.irep,
                                            info.compression_name()
                                        ))
                                        .weak(),
                                    );
                                    if let Some(c) = info.corners {
                                        let lat = c.iter().map(|p| p.0).sum::<f64>() / 4.0;
                                        let lon = c.iter().map(|p| p.1).sum::<f64>() / 4.0;
                                        ui.label(RichText::new(format!("Centre ≈ {}", format_latlon(lat, lon))).weak().small());
                                    }
                                });
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        jump = Some(i);
                    }
                    ui.add_space(6.0);
                }
            }
            let others: Vec<_> = f.segments.iter().enumerate().filter(|(_, s)| !matches!(s.kind, SegKind::Image | SegKind::FileHeader)).collect();
            if !others.is_empty() {
                ui.add_space(12.0);
                ui.label(RichText::new("OTHER SEGMENTS").small().strong().weak());
                for (i, s) in others {
                    if ui.link(format!("{} {} · {}", seg_icon(s.kind), s.label(), if s.title.is_empty() { short_bytes(s.data_len) } else { s.title.clone() })).clicked() {
                        jump = Some(i);
                    }
                }
            }
        });
    });
    jump
}

fn stat_card(ui: &mut egui::Ui, label: &str, value: &str) {
    Frame::group(ui.style()).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(label).small().weak());
            ui.label(RichText::new(value).strong());
        });
    });
}

fn content_area(ui: &mut egui::Ui, f: &NitfFile, seg: &Segment) {
    Frame::NONE.inner_margin(Margin::same(20)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} {}", seg_icon(seg.kind), seg.label())).size(18.0).strong());
            if !seg.title.is_empty() {
                ui.label(RichText::new(&seg.title).weak().size(15.0));
            }
        });
        ui.label(RichText::new(format!("{} of data at byte {}", short_bytes(seg.data_len), group_thousands(seg.data_offset as i64))).weak());
        ui.add_space(10.0);
        let start = (seg.data_offset as usize).min(f.data.len());
        let end = ((seg.data_offset + seg.data_len) as usize).min(f.data.len());
        let body: &[u8] = &f.data[start..end];
        let (text, mono) = match (&seg.text, seg.kind) {
            (Some(t), _) => (pretty_text(t), true),
            (None, SegKind::Graphic) => (
                format!(
                    "Rendering of CGM graphics isn't supported, but here are the raw bytes.\n\n{}",
                    preview_bytes(body, 4096)
                ),
                true,
            ),
            (None, _) if seg.tre_count > 0 => ("This segment's contents are decoded in the inspector on the right.".into(), false),
            (None, _) => (preview_bytes(body, 8192), true),
        };
        if seg.text.is_some() && ui.button("📋 Copy text").clicked() {
            ui.ctx().copy_text(seg.text.clone().unwrap_or_default());
        }
        Frame::NONE
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    let rt = if mono { RichText::new(text).monospace() } else { RichText::new(text) };
                    ui.add(egui::Label::new(rt).selectable(true).extend());
                });
            });
    });
}

/// Indent XML so DES payloads like SICD metadata are readable.
fn pretty_text(t: &str) -> String {
    let trimmed = t.trim_start();
    if !trimmed.starts_with('<') || t.lines().count() > 3 {
        return t.to_string();
    }
    let mut out = String::with_capacity(t.len() * 2);
    let mut depth: usize = 0;
    let mut rest = trimmed;
    while let Some(lt) = rest.find('<') {
        let text = rest[..lt].trim();
        if !text.is_empty() {
            out.push_str(text);
        }
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = &rest[lt..lt + gt + 1];
        let closing = tag.starts_with("</");
        let selfclosing = tag.ends_with("/>") || tag.starts_with("<?") || tag.starts_with("<!");
        if closing {
            depth = depth.saturating_sub(1);
            if !text.is_empty() {
                out.push_str(tag);
                out.push('\n');
                rest = &rest[lt + gt + 1..];
                continue;
            }
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(tag);
        if !closing && !selfclosing {
            depth += 1;
            // Keep short text content on the same line as its tag.
            let after = &rest[lt + gt + 1..];
            if let Some(next_lt) = after.find('<') {
                if !after[..next_lt].trim().is_empty() && after[next_lt..].starts_with("</") {
                    rest = after;
                    continue;
                }
            }
        }
        out.push('\n');
        rest = &rest[lt + gt + 1..];
    }
    out.push_str(rest);
    out
}
