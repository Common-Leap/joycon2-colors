use crate::{joycon::*, radio::Radio, store::Store, worker::*};
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Pos2, Rect, RichText, Stroke, Vec2, vec2};
use std::{sync::Arc, time::Duration};

/// What each stored color is for. The order is the one in memory.
fn names(kind: Kind, n: usize) -> &'static [&'static str] {
    match (kind, n) {
        (Kind::GameCube, _) => &[],
        (Kind::Pro, 9) => &[
            "Body",
            "Buttons",
            "Top bar",
            "Grips",
            "Left shoulder",
            "Right shoulder",
            "Sticks",
            "Left stick ring",
            "Right stick ring",
        ],
        (Kind::Pro, _) => &["Body", "Buttons", "Accent", "Grips"],
        (_, 5) => &["Body", "Buttons", "Stick ring", "Stick", "Rail"],
        _ => &["Body", "Buttons", "Accent", "Stick"],
    }
}

/// The ones that a controller with four colors shows in its accent.
fn accents(n: usize) -> &'static [usize] {
    match n {
        9 => &[2, 4, 5, 7, 8],
        5 => &[2, 4],
        4 => &[2],
        _ => &[],
    }
}

/// The colors of the drawn parts, as the console makes them from four stored ones.
fn parts(kind: Kind, c: &Colors) -> Colors {
    match (kind, c.len()) {
        (Kind::Pro, 4) => [0, 1, 2, 3, 2, 2, 0, 2, 2].map(|i| c[i]).to_vec(),
        (_, 4) => [0, 1, 2, 3, 2].map(|i| c[i]).to_vec(),
        _ => c.clone(),
    }
}

const WHITE: [u8; 3] = [0xE6; 3];

/// What the console shows for a controller without colors of its own.
pub fn stock(kind: Kind, n: usize) -> Colors {
    let four = match kind {
        Kind::Left => vec![[0x32; 3], [0xAA; 3], [0x9B, 0xE1, 0xE6], [0x32; 3]],
        Kind::Right => vec![[0x32; 3], [0xAA; 3], [0xFF, 0x8C, 0x5F], [0x32; 3]],
        Kind::Pro => vec![[0x23; 3], [0xA0; 3], [0xE6; 3], [0x32; 3]],
        Kind::GameCube => vec![[0; 3]; 4],
    };
    if n > 4 { parts(kind, &four) } else { four }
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

fn hex(c: &[u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn rgb(c: &[u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

struct Pane {
    kind: Kind,
    worker: Worker,
    draft: Colors,
    text: Vec<String>,
    edited: bool,
    /// Serial and phase of the last frame, to notice a new Joy-Con or a finished write.
    last: (String, Phase),
}

pub struct App {
    panes: [Pane; 4],
    /// The first pane on the open tab.
    tab: usize,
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
        let panes = Kind::ALL.map(|kind| {
            let ctx = cc.egui_ctx.clone();
            let worker = spawn(rt.handle(), kind, radio.clone(), store.clone(), move || ctx.request_repaint());
            let draft = stock(kind, 4);
            Pane { kind, worker, text: draft.iter().map(hex).collect(), draft, edited: false, last: Default::default() }
        });
        Self { panes, tab: 0, store, rt }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).inner_margin(16)).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (tab, name) in [(0, "Joy-Con 2"), (2, "Pro Controller 2"), (3, "GameCube")] {
                        ui.selectable_value(&mut self.tab, tab, name);
                    }
                });
                let open = if self.tab == 0 { &mut self.panes[..2] } else { &mut self.panes[self.tab..][..1] };
                let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 32.0);
                ui.columns(open.len(), |c| {
                    for (pane, ui) in open.iter_mut().zip(c) {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.push_id(pane.kind.name(), |ui| pane.show(ui, &self.store));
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
        self.text = c.iter().map(hex).collect();
        self.draft = c;
    }

    fn show(&mut self, ui: &mut egui::Ui, store: &Store) {
        let v = self.worker.view.lock().unwrap().clone();
        // Shown even if the console doesn't use the stored colors, but not editable then.
        let fixed = v.colors.as_ref().is_some_and(|c| c.is_empty());
        if let Some(c) = v.colors.clone() {
            let c = if fixed { stock(self.kind, 4) } else { c };
            let new = v.serial != self.last.0 && (!self.edited || fixed || c.len() != self.draft.len());
            let written = self.last.1 == Phase::Write && v.phase == Phase::Ready && v.message.is_none();
            if new || written {
                self.load(c);
                self.edited = false;
            }
        }
        self.last = (v.serial.clone(), v.phase);

        let state = match v.phase {
            Phase::Off => "Not connected".into(),
            Phase::Waiting => match v.transport {
                Transport::Usb => "Plug in via USB (or Charging Grip)".into(),
                Transport::Ble => "Hold SYNC on the controller".into(),
            },
            Phase::Ready => match v.transport {
                Transport::Usb => "Connected (USB)".into(),
                Transport::Ble => "Connected (Bluetooth)".into(),
            },
            Phase::Write => "Writing".into(),
            Phase::Backup => {
                let left = v.left.map(|d| d.as_secs()).map_or(String::new(), |s| match s {
                    0 => ", <1s left".into(),
                    1..60 => format!(", {s}s left"),
                    _ => format!(", {} min left", (s + 30) / 60),
                });
                format!("{}%{left}", (v.progress * 100.0) as u32)
            }
        };
        ui.horizontal(|ui| {
            let name = match self.kind {
                Kind::Left => "Left",
                Kind::Right => "Right",
                Kind::Pro => "Pro Controller 2",
                Kind::GameCube => "GameCube controller",
            };
            ui.heading(RichText::new(name).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(state));
        });
        match self.kind {
            Kind::Pro => draw_pro(ui, &parts(self.kind, &self.draft)),
            Kind::GameCube => {}
            _ => draw_joycon(ui, self.kind, &parts(self.kind, &self.draft)),
        }

        if self.kind != Kind::GameCube {
            ui.add_enabled_ui(v.phase != Phase::Write && !fixed, |ui| self.edit(ui, &v));
        }

        let send = |c| drop(self.worker.tx.send(c));
        ui.horizontal(|ui| match v.phase {
            Phase::Off => {
                if main_button(ui, true, "Connect USB")
                    .on_hover_text("Fast backup via Charging Grip or USB cable")
                    .clicked()
                {
                    send(Cmd::Connect(Transport::Usb));
                }
                if ui.button("Connect Bluetooth").on_hover_text("Connect wirelessly by holding SYNC").clicked() {
                    send(Cmd::Connect(Transport::Ble));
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
                let why = if fixed {
                    "The console doesn't use the colors stored on this controller"
                } else if !saved {
                    "Back up this controller first"
                } else if v.stuck {
                    "The last write went wrong"
                } else if bad {
                    "One of the color codes isn't valid"
                } else {
                    "The controller already has these colors"
                };
                let can = saved && !v.stuck && !bad && !fixed && v.colors.as_ref() != Some(&self.draft);
                if self.kind != Kind::GameCube
                    && main_button(ui, can, "Write colors").on_disabled_hover_text(why).clicked()
                {
                    send(Cmd::Write(self.draft.clone()));
                }
                if if saved { ui.button("Back up") } else { main_button(ui, true, "Back up") }.clicked() {
                    send(Cmd::Backup);
                }
                if ui.button("Disconnect").clicked() {
                    send(Cmd::Disconnect);
                }
            }
        });
        if v.phase == Phase::Ready && v.transport == Transport::Usb && self.kind != Kind::GameCube && !fixed {
            ui.small("USB backup is fast; if writing colors over USB is refused, disconnect and use Bluetooth.");
        }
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
                    ui.painter().circle(r.center(), 7.0, rgb(c), ui.visuals().widgets.noninteractive.bg_stroke);
                }
            });
        }
    }

    fn edit(&mut self, ui: &mut egui::Ui, v: &View) {
        let n = self.draft.len();
        // Nine colors go in pairs, with both stick rings in one row.
        let rows: &[&[usize]] = match n {
            9 => &[&[0, 1], &[2, 3], &[4, 5], &[7, 8], &[6]],
            5 => &[&[0], &[1], &[2], &[3], &[4]],
            _ => &[&[0], &[1], &[2], &[3]],
        };
        egui::Grid::new(("colors", n)).num_columns(3 * rows[0].len()).spacing([10.0, 6.0]).show(ui, |ui| {
            for row in rows {
                for i in *row {
                    self.edit_one(ui, *i, names(self.kind, n)[*i]);
                }
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Original").on_hover_text("The colors in the oldest backup").clicked() {
                let first = v.backups.first().map(|b| b.colors.clone()).filter(|c| c.len() == n);
                self.load(first.unwrap_or_else(|| stock(self.kind, n)));
                self.edited = true;
            }
            if ui.button("White").on_hover_text("Sets the accent to white").clicked() {
                for i in accents(n) {
                    self.draft[*i] = WHITE;
                    self.text[*i] = hex(&WHITE);
                }
                self.edited = true;
            }
        });
    }

    fn edit_one(&mut self, ui: &mut egui::Ui, i: usize, name: &str) {
        ui.label(name);
        if ui.color_edit_button_srgb(&mut self.draft[i]).changed() {
            self.text[i] = hex(&self.draft[i]);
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
        if ui.add_sized([106.0, 34.0], edit).changed() {
            self.edited = true;
            if let Some(c) = parse_hex(&self.text[i]) {
                self.draft[i] = c;
            }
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
fn draw_joycon(ui: &mut egui::Ui, kind: Kind, c: &Colors) {
    const SCALE: f32 = 2.0;
    const TOP: f32 = 4.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0 * SCALE), egui::Sense::hover());
    let left = kind == Kind::Left;
    let o = (area.center_top() - vec2(42.0, TOP) * SCALE).round();
    let at = |x: f32, y: f32| o + vec2(x, y) * SCALE;
    let flip = |x: f32, y: f32| at(if left { x } else { 84.0 - x }, y);
    let ink = ink(ui);
    let [body, buttons, ring, stick, rail_color] = std::array::from_fn(|i| rgb(&c[i]));
    let p = ui.painter();

    let rail = |x: f32, top: f32, right: f32, r: f32, color| {
        let round = CornerRadius::same((r * SCALE) as u8);
        p.rect_filled(Rect::from_two_pos(flip(x, top), flip(right, 168.0 - top)), round, color);
    };
    rail(60.0, 15.0, 78.0, 1.0, outline(&c[4], ink));
    rail(60.0, 18.0, 75.0, 0.0, rail_color);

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
    shell(10.0, 5.0, 68.0, [63.1, 56.9, 45.0, 27.8], outline(&c[0], ink));
    shell(13.0, 8.0, 65.0, [63.8, 57.3, 44.6, 25.7], body);

    let bar = |x: f32, y: f32, w: f32, h: f32| {
        p.rect_filled(Rect::from_min_max(at(x, y), at(x + w, y + h)), 0.0, buttons);
    };
    let (x, dots, y) = if left { (40.0, 95.0, 52.0) } else { (44.0, 57.0, 100.0) };
    if left {
        bar(43.0, 22.0, 17.0, 5.0);
    } else {
        bar(24.0, 22.0, 17.0, 5.0);
        bar(30.0, 16.0, 5.0, 17.0);
    }
    for (dx, dy) in [(0.0, -12.0), (0.0, 12.0), (-12.0, 0.0), (12.0, 0.0)] {
        p.circle_filled(at(x + dx, dots + dy), 5.8 * SCALE, buttons);
    }
    p.circle_filled(at(x, y), 14.0 * SCALE, ring);
    p.circle_filled(at(x, y), 10.6 * SCALE, stick);
}

/// The console mixes 117/255 of the theme's line color into the fill, in linear light.
fn outline(fill: &[u8; 3], ink: [u8; 3]) -> Color32 {
    let mix = |i: usize| {
        let [a, b] = [fill[i], ink[i]].map(egui::ecolor::linear_f32_from_gamma_u8);
        egui::ecolor::gamma_u8_from_linear_f32(a + (b - a) * 117.0 / 255.0)
    };
    rgb(&std::array::from_fn(mix))
}

/// The console's line color in its light and dark theme.
fn ink(ui: &egui::Ui) -> [u8; 3] {
    if ui.visuals().dark_mode { [0xAA; 3] } else { [0x10; 3] }
}

type Curve<'a> = &'a [(f32, f32)];

/// A smooth line through the points.
fn smooth(p: Curve) -> Vec<(f32, f32)> {
    let mut out = vec![p[0]];
    for i in 0..p.len() - 1 {
        let [a, b, c, d] = [p[i.saturating_sub(1)], p[i], p[i + 1], p[(i + 2).min(p.len() - 1)]];
        for s in 1..=8 {
            let t = s as f32 / 8.0;
            let f = |a: f32, b: f32, c: f32, d: f32| {
                b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
            };
            out.push((f(a.0, b.0, c.0, d.0), f(a.1, b.1, c.1, d.1)));
        }
    }
    out
}

/// The Pro Controller 2 from the same screen. Curves are for the left half.
fn draw_pro(ui: &mut egui::Ui, c: &Colors) {
    const SCALE: f32 = 2.0;
    const EDGE: f32 = 3.0;
    // The middle of the outline, from the shoulder around the handle to the underside.
    const GRIP: Curve = &[
        (28.2, 20.2),
        (26.0, 23.6),
        (22.3, 31.0),
        (19.9, 39.6),
        (18.0, 48.3),
        (16.4, 57.1),
        (14.7, 65.9),
        (13.2, 74.7),
        (11.6, 83.5),
        (10.3, 92.3),
        (9.2, 101.2),
        (8.7, 110.1),
        (10.1, 118.9),
        (14.6, 126.6),
        (22.4, 130.7),
        (31.1, 129.9),
        (37.7, 124.1),
        (42.4, 116.5),
        (46.5, 108.6),
        (50.5, 100.6),
        (53.0, 96.8),
        (57.1, 95.0),
        (62.0, 95.0),
    ];
    const BODY: Curve = &[
        (96.0, 11.5),
        (86.4, 11.5),
        (77.3, 11.8),
        (68.2, 12.0),
        (59.2, 12.7),
        (50.2, 13.7),
        (41.3, 15.4),
        (32.8, 18.6),
        (26.7, 24.7),
        (25.8, 33.7),
        (25.2, 42.8),
        (25.9, 51.8),
        (28.4, 60.5),
        (32.3, 68.7),
        (37.2, 76.3),
        (42.8, 83.4),
        (50.3, 88.4),
        (59.2, 89.8),
        (68.3, 89.8),
        (96.0, 89.8),
    ];
    const SHOULDER_TOP: Curve = &[
        (27.8, 22.0),
        (30.6, 16.7),
        (34.6, 12.2),
        (39.7, 9.0),
        (45.3, 6.9),
        (51.3, 5.7),
        (57.3, 5.1),
        (63.0, 5.1),
        (68.1, 8.7),
        (72.4, 12.0),
    ];
    const SHOULDER_BOTTOM: Curve =
        &[(27.2, 22.8), (35.1, 19.3), (44.5, 16.4), (54.2, 14.9), (63.9, 14.0), (73.4, 13.0)];

    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 134.0 * SCALE), egui::Sense::hover());
    let o = (area.center_top() - vec2(96.0, 1.0) * SCALE).round();
    let at = |(x, y): (f32, f32)| o + vec2(x, y) * SCALE;
    let half = |right: bool| move |(x, y): (f32, f32)| at((if right { 192.0 - x } else { x }, y));
    let ink = ink(ui);
    let [body, buttons, bar, grips, _, _, sticks, left_ring, right_ring] = std::array::from_fn(|i| rgb(&c[i]));
    let p = ui.painter();
    // Fills between two lines with as many points. Its edges need a line over them.
    let between = |a: &[Pos2], b: &[Pos2], color| {
        let mut m = egui::Mesh::default();
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            m.colored_vertex(*a, color);
            m.colored_vertex(*b, color);
            if i > 0 {
                let k = i as u32 * 2;
                m.add_triangle(k - 2, k - 1, k);
                m.add_triangle(k - 1, k, k + 1);
            }
        }
        p.add(m);
    };

    let grip = smooth(GRIP);
    let low = grip.iter().enumerate().max_by(|a, b| a.1.1.total_cmp(&b.1.1)).unwrap().0;
    // Where a side of the handle crosses a height.
    let cross = |side: &mut dyn Iterator<Item = &(f32, f32)>, y: f32| {
        let mut last = *side.next().unwrap();
        for q in side {
            if q.1 >= y {
                return last.0 + (q.0 - last.0) * ((y - last.1) / (q.1 - last.1).max(0.001)).clamp(0.0, 1.0);
            }
            last = *q;
        }
        last.0
    };
    let (top, under, bottom) = (GRIP[0].1, 95.0, grip[low].1);
    for right in [false, true] {
        let h = half(right);
        let rows = |from: f32, to: f32| (0..=60).map(move |i| from + (to - from) * i as f32 / 60.0);
        let outer = |y| h((cross(&mut grip[..=low].iter(), y), y));
        let a: Vec<_> = rows(top, under).map(outer).collect();
        let b: Vec<_> = rows(top, under).map(|y| h((96.0, y))).collect();
        between(&a, &b, grips);
        let a: Vec<_> = rows(under, bottom).map(outer).collect();
        let b: Vec<_> = rows(under, bottom).map(|y| h((cross(&mut grip[low..].iter().rev(), y), y))).collect();
        between(&a, &b, grips);
    }
    let mut line: Vec<_> = grip.iter().copied().map(half(false)).collect();
    line.extend(grip.iter().rev().copied().map(half(true)));
    p.add(egui::Shape::line(line, Stroke::new(EDGE * SCALE, outline(&c[3], ink))));

    let shell = smooth(BODY);
    let mut points: Vec<_> = shell.iter().rev().copied().map(half(true)).collect();
    points.extend(shell.iter().copied().map(half(false)));
    points.reverse();
    points.dedup();
    p.add(egui::Shape::convex_polygon(points, body, Stroke::NONE));

    let resample = |p: Curve, n: usize| -> Vec<(f32, f32)> {
        let s = smooth(p);
        (0..=n)
            .map(|i| {
                let at = i as f32 / n as f32 * (s.len() - 1) as f32;
                let (a, b) = (s[at as usize], s[(at as usize + 1).min(s.len() - 1)]);
                (a.0 + (b.0 - a.0) * at.fract(), a.1 + (b.1 - a.1) * at.fract())
            })
            .collect()
    };
    for right in [false, true] {
        let color = &c[4 + right as usize];
        let [top, bottom] =
            [SHOULDER_TOP, SHOULDER_BOTTOM].map(|c| resample(c, 60).into_iter().map(half(right)).collect::<Vec<_>>());
        between(&top, &bottom, rgb(color));
        p.add(egui::Shape::line(bottom, Stroke::new(1.0, rgb(color))));
        p.add(egui::Shape::line(top, Stroke::new(EDGE * SCALE, outline(color, ink))));
    }
    let sheet = |y: f32, x: f32, low: f32, color| {
        let points = [(x, y), (192.0 - x, y), (192.0 - low, 13.0), (low, 13.0)].map(at).to_vec();
        p.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    };
    sheet(7.5, 69.6, 74.0, outline(&c[2], ink));
    sheet(10.2, 71.8, 74.0, bar);

    let block = |x: f32, y: f32, w: f32, h: f32| {
        p.rect_filled(Rect::from_min_max(at((x, y)), at((x + w, y + h))), 0.0, buttons);
    };
    block(57.0, 65.0, 24.0, 8.0);
    block(65.0, 57.0, 8.0, 24.0);
    for q in [(139.0, 31.0), (127.0, 42.0), (151.0, 42.0), (139.0, 53.0)] {
        p.circle_filled(at(q), 6.0 * SCALE, buttons);
    }
    for (q, ring) in [((48.0, 42.0), left_ring), ((116.0, 69.0), right_ring)] {
        p.circle_filled(at(q), 12.0 * SCALE, ring);
        p.circle_filled(at(q), 8.6 * SCALE, sticks);
    }
}

/// Two half Joy-Cons in the stock accents.
pub fn icon() -> egui::IconData {
    const N: usize = 64;
    let mut rgba = Vec::with_capacity(N * N * 4);
    for i in 0..N * N {
        let (x, y) = ((i % N) as f32 + 0.5, (i / N) as f32 + 0.5);
        let kind = if x < 32.0 { Kind::Left } else { Kind::Right };
        let d = (x - 32.0).abs(); // from the middle
        let (cx, cy) = ((d - 14.0).max(0.0), (18.0 - y).max(y - 46.0).max(0.0));
        let inside = d > 2.0 && cx.hypot(cy) < 14.0;
        let dot = (d - 15.0).hypot(y - if kind == Kind::Left { 24.0 } else { 38.0 }) < 6.0;
        let c = if dot { [0x32; 3] } else { stock(kind, 4)[2] };
        rgba.extend([c[0], c[1], c[2], if inside { 255 } else { 0 }]);
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}
