use crate::{joycon::*, radio::Radio, store::Store, worker::*};
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Pos2, Rect, RichText, Stroke, Vec2, vec2};
use std::{sync::Arc, time::Duration};

const NAMES: [&str; 4] = ["Body", "Buttons", "Accent", "Stick"];
const WHITE: [u8; 3] = [0xE6; 3];

pub fn stock(side: Side) -> Colors {
    let accent = if side == Side::Left { [0x9B, 0xE1, 0xE6] } else { [0xFF, 0x8C, 0x5F] };
    [[0x32; 3], [0xAA; 3], accent, [0x32; 3]]
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

struct Pane {
    side: Side,
    worker: Worker,
    draft: Colors,
    text: [String; 4],
    edited: bool,
    /// Serial and phase of the last frame, to notice a new Joy-Con or a finished write.
    last: (String, Phase),
}

pub struct App {
    panes: [Pane; 2],
    store: Arc<Store>,
    rt: tokio::runtime::Runtime,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, radio: Radio, store: Store) -> Self {
        cc.egui_ctx.all_styles_mut(|s| {
            s.spacing.button_padding = vec2(14.0, 8.0);
            s.spacing.item_spacing = vec2(8.0, 10.0);
            s.spacing.interact_size = vec2(40.0, 34.0);
            for (style, size) in [
                (egui::TextStyle::Body, 15.0),
                (egui::TextStyle::Button, 15.0),
                (egui::TextStyle::Monospace, 15.0),
                (egui::TextStyle::Heading, 20.0),
            ] {
                s.text_styles.get_mut(&style).unwrap().size = size;
            }
            let v = &mut s.visuals;
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = CornerRadius::same(8);
            }
        });
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (radio, store) = (Arc::new(radio), Arc::new(store));
        let panes = [Side::Left, Side::Right].map(|side| {
            let ctx = cc.egui_ctx.clone();
            let worker = spawn(rt.handle(), side, radio.clone(), store.clone(), move || ctx.request_repaint());
            let draft = stock(side);
            Pane { side, worker, draft, text: draft.map(hex), edited: false, last: Default::default() }
        });
        Self { panes, store, rt }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).inner_margin(16)).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 32.0);
                ui.columns(2, |c| {
                    for (pane, ui) in self.panes.iter_mut().zip(c) {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.push_id(pane.side.name(), |ui| pane.show(ui, &self.store));
                    }
                });
            });
        });
    }

    /// Lets a write finish and an unfinished backup save before the program ends.
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        for p in &mut self.panes {
            let _ = p.worker.tx.send(Cmd::Quit);
            let _ = self.rt.block_on(async { tokio::time::timeout(Duration::from_secs(40), &mut p.worker.task).await });
        }
    }
}

impl Pane {
    fn load(&mut self, c: Colors) {
        (self.draft, self.text) = (c, c.map(hex));
    }

    fn show(&mut self, ui: &mut egui::Ui, store: &Store) {
        let v = self.worker.view.lock().unwrap().clone();
        if let Some(c) = v.colors {
            let new = v.serial != self.last.0 && !self.edited;
            let written = self.last.1 == Phase::Write && v.phase == Phase::Ready && v.message.is_none();
            if new || written {
                self.load(c);
                self.edited = false;
            }
        }
        self.last = (v.serial.clone(), v.phase);

        let state = match v.phase {
            Phase::Off => "Not connected".into(),
            Phase::Waiting => "Hold SYNC on the Joy-Con".into(),
            Phase::Ready => "Connected".into(),
            Phase::Write => "Writing".into(),
            Phase::Backup => {
                let left = v.left.map(|d| d.as_secs()).map_or(String::new(), |s| match s {
                    0..60 => ", under 1 min left".into(),
                    _ => format!(", {} min left", (s + 30) / 60),
                });
                format!("{}%{left}", (v.progress * 100.0) as u32)
            }
        };
        ui.horizontal(|ui| {
            ui.heading(RichText::new(if self.side == Side::Left { "Left" } else { "Right" }).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(state));
        });
        draw(ui, self.side, &self.draft);

        ui.add_enabled_ui(v.phase != Phase::Write, |ui| {
            egui::Grid::new("colors").num_columns(3).spacing([10.0, 6.0]).show(ui, |ui| {
                for (i, name) in NAMES.iter().enumerate() {
                    ui.label(*name);
                    if ui.color_edit_button_srgb(&mut self.draft[i]).changed() {
                        self.text[i] = hex(self.draft[i]);
                        self.edited = true;
                    }
                    let bad = parse_hex(&self.text[i]).is_none();
                    let mut edit = egui::TextEdit::singleline(&mut self.text[i])
                        .font(egui::TextStyle::Monospace)
                        .char_limit(9)
                        .margin(vec2(8.0, 8.0))
                        .desired_width(90.0);
                    if bad {
                        edit = edit.text_color(ui.visuals().error_fg_color);
                    }
                    if ui.add(edit).changed() {
                        self.edited = true;
                        if let Some(c) = parse_hex(&self.text[i]) {
                            self.draft[i] = c;
                        }
                    }
                    ui.end_row();
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Original").on_hover_text("The colors in the oldest backup").clicked() {
                    self.load(v.backups.first().map_or(stock(self.side), |b| b.colors));
                    self.edited = true;
                }
                if ui.button("White").on_hover_text("Sets the accent to white").clicked() {
                    self.draft[2] = WHITE;
                    self.text[2] = hex(WHITE);
                    self.edited = true;
                }
            });
        });

        let send = |c| drop(self.worker.tx.send(c));
        ui.horizontal(|ui| match v.phase {
            Phase::Off => {
                if main_button(ui, true, "Connect").clicked() {
                    send(Cmd::Connect);
                }
            }
            Phase::Waiting => {
                if ui.button("Cancel").clicked() {
                    send(Cmd::Stop);
                }
            }
            Phase::Backup => {
                if ui.button("Stop").clicked() {
                    send(Cmd::Stop);
                }
                ui.add(egui::ProgressBar::new(v.progress).desired_height(10.0));
            }
            Phase::Write => {
                ui.spinner();
            }
            Phase::Ready => {
                let saved = !v.backups.is_empty();
                let bad = self.text.iter().any(|t| parse_hex(t).is_none());
                let why = if !saved {
                    "Back up this Joy-Con first"
                } else if v.stuck {
                    "The last write went wrong"
                } else if bad {
                    "One of the color codes isn't valid"
                } else {
                    "The Joy-Con already has these colors"
                };
                let can = saved && !v.stuck && !bad && v.colors != Some(self.draft);
                if main_button(ui, can, "Write colors").on_disabled_hover_text(why).clicked() {
                    send(Cmd::Write(self.draft));
                }
                if if saved { ui.button("Back up") } else { main_button(ui, true, "Back up") }.clicked() {
                    send(Cmd::Backup);
                }
                if ui.button("Disconnect").clicked() {
                    send(Cmd::Disconnect);
                }
            }
        });
        if let Some(m) = &v.message {
            ui.colored_label(ui.visuals().error_fg_color, m);
        }
        for b in v.backups.iter().rev() {
            ui.horizontal(|ui| {
                let hover = b.path.display().to_string();
                if ui.link(format!("Backup {}", b.time)).on_hover_text(hover).clicked() {
                    open_folder(b.path.parent().unwrap_or(&store.root));
                }
                for c in &b.colors {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                    ui.painter().circle(r.center(), 7.0, rgb(*c), ui.visuals().widgets.noninteractive.bg_stroke);
                }
            });
        }
    }
}

fn main_button(ui: &mut egui::Ui, enabled: bool, text: &str) -> egui::Response {
    if !enabled {
        return ui.add_enabled(false, egui::Button::new(text));
    }
    let v = ui.visuals();
    let (ink, paper) = (v.strong_text_color(), v.panel_fill);
    ui.add(egui::Button::new(RichText::new(text).color(paper)).fill(ink))
}

fn open_folder(p: &std::path::Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Ok(mut c) = std::process::Command::new(program).arg(p).spawn() {
        std::thread::spawn(move || c.wait());
    }
}

/// The picture the Switch 2 shows on its controller screen, measured in the console's pixels.
/// Bodies and rails are given for the left Joy-Con and mirrored for the right.
fn draw(ui: &mut egui::Ui, side: Side, c: &Colors) {
    const SCALE: f32 = 2.0;
    const TOP: f32 = 4.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0 * SCALE), egui::Sense::hover());
    let left = side == Side::Left;
    let o = (area.center_top() - vec2(42.0, TOP) * SCALE).round();
    let at = |x: f32, y: f32| o + vec2(x, y) * SCALE;
    let flip = |x: f32, y: f32| at(if left { x } else { 84.0 - x }, y);
    let ink = if ui.visuals().dark_mode { [0xAA; 3] } else { [0x10; 3] };
    let [body, buttons, accent, stick] = c.map(rgb);
    let p = ui.painter();

    let rail = |x: f32, top: f32, right: f32, r: f32, color| {
        let round = CornerRadius::same((r * SCALE) as u8);
        p.rect_filled(Rect::from_two_pos(flip(x, top), flip(right, 168.0 - top)), round, color);
    };
    rail(60.0, 15.0, 78.0, 1.0, outline(c[2], ink));
    rail(60.0, 18.0, 75.0, 0.0, accent);

    // One long curve from the straight side to the straight top, and the same below.
    let shell = |x: f32, top: f32, right: f32, bend: [f32; 4], color| {
        let [start, end, up, along] = bend;
        let curve = |i: i32| {
            let t = i as f32 / 40.0;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * t * u * u, 3.0 * t * t * u, t * t * t];
            let px = [x, x, end - along, end];
            let py = [start, start - up, top, top];
            let dot = |v: [f32; 4]| w.iter().zip(v).map(|(a, b)| a * b).sum::<f32>();
            (dot(px), dot(py))
        };
        let mut points: Vec<Pos2> = (0..=40).map(curve).map(|(x, y)| flip(x, y)).collect();
        points.extend([flip(right - 0.8, top), flip(right, top + 0.8)]);
        points.extend([flip(right, 167.2 - top), flip(right - 0.8, 168.0 - top)]);
        points.extend((0..=40).rev().map(curve).map(|(x, y)| flip(x, 168.0 - y)));
        if !left {
            points.reverse();
        }
        p.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    };
    shell(10.0, 5.0, 68.0, [63.1, 56.9, 45.0, 27.8], outline(c[0], ink));
    shell(13.0, 8.0, 65.0, [63.8, 57.3, 44.6, 25.7], body);

    let bar = |x: f32, y: f32, w: f32, h: f32| {
        p.rect_filled(Rect::from_min_max(at(x, y), at(x + w, y + h)), 0.0, buttons);
    };
    let (x, dots, ring) = if left { (40.0, 95.0, 52.0) } else { (44.0, 57.0, 100.0) };
    if left {
        bar(43.0, 22.0, 17.0, 5.0);
    } else {
        bar(24.0, 22.0, 17.0, 5.0);
        bar(30.0, 16.0, 5.0, 17.0);
    }
    for (dx, dy) in [(0.0, -12.0), (0.0, 12.0), (-12.0, 0.0), (12.0, 0.0)] {
        p.circle_filled(at(x + dx, dots + dy), 5.8 * SCALE, buttons);
    }
    p.circle_filled(at(x, ring), 14.0 * SCALE, accent);
    p.circle_filled(at(x, ring), 10.6 * SCALE, stick);
}

/// The console mixes 117/255 of the theme's line color into the fill, in linear light.
fn outline(fill: [u8; 3], ink: [u8; 3]) -> Color32 {
    let mix = |i: usize| {
        let [a, b] = [fill[i], ink[i]].map(egui::ecolor::linear_f32_from_gamma_u8);
        egui::ecolor::gamma_u8_from_linear_f32(a + (b - a) * 117.0 / 255.0)
    };
    rgb(std::array::from_fn(mix))
}

/// Two half Joy-Cons in the stock accents.
pub fn icon() -> egui::IconData {
    const N: usize = 64;
    let mut rgba = Vec::with_capacity(N * N * 4);
    for i in 0..N * N {
        let (x, y) = ((i % N) as f32 + 0.5, (i / N) as f32 + 0.5);
        let side = if x < 32.0 { Side::Left } else { Side::Right };
        let d = (x - 32.0).abs(); // from the middle
        let (cx, cy) = ((d - 14.0).max(0.0), (18.0 - y).max(y - 46.0).max(0.0));
        let inside = d > 2.0 && cx.hypot(cy) < 14.0;
        let dot = (d - 15.0).hypot(y - if side == Side::Left { 24.0 } else { 38.0 }) < 6.0;
        let c = if dot { [0x32; 3] } else { stock(side)[2] };
        rgba.extend([c[0], c[1], c[2], if inside { 255 } else { 0 }]);
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}
