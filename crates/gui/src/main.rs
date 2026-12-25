//! Native X-55 monitor and profile editor.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(windows)]
mod drivers;
mod editor;
mod hardware;
mod jitter;
mod lighting;
mod runtime;
mod setup;
#[cfg(windows)]
mod startup;
mod shortcuts;
mod theme;
#[cfg(windows)]
mod windows_calibration;
use eframe::egui::{self, vec2, Color32, RichText};
use rhino_core::{AxisSource, Profiles};
use runtime::{Shared, Snapshot};
use std::sync::Arc;
use theme::{AQUA, GOLD, MUTED};
const NAMES: [&str; 11] = [
    "Stick X",
    "Stick Y",
    "Twist",
    "Left lever",
    "Right lever",
    "Rotary Z",
    "Rotary Rx",
    "Rotary Rz",
    "Rotary Ry",
    "Mini-stick X",
    "Mini-stick Y",
];
const MAX: [i32; 11] = [65535, 65535, 4095, 1023, 1023, 255, 255, 255, 255, 15, 15];

impl Snapshot {
    fn synced(&self, source: AxisSource) -> bool {
        if source.index() < 3 {
            self.stick_synced
        } else {
            self.throttle_synced
        }
    }
    fn fraction(&self, i: usize) -> f32 {
        (self.raw[i] as f32 / MAX[i] as f32).clamp(0., 1.)
    }
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    drivers::dispatch();
    startup::run()
}

#[cfg(not(windows))]
fn main() -> eframe::Result<()> {
    launch()
}

fn launch() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(theme::icon())
            .with_inner_size([1220.0, 810.0])
            .with_min_inner_size([980.0, 620.0])
            .with_title("X-55 Rhino | Native control"),
        ..Default::default()
    };
    eframe::run_native(
        "Rhino X-55",
        options,
        Box::new(|cc| Ok(Box::new(RhinoApp::new(cc)))),
    )
}

pub struct RhinoApp {
    pub shared: Arc<Shared>,
    /// The editor's working copy; pushed to the worker when it changes.
    pub profiles: Profiles,
    /// What was last pushed, so edits can be detected by comparison.
    pushed: Profiles,
    pub slot: usize,
    pub axis: usize,

    hardware: hardware::Panel,
    lights: lighting::Panel,
    shortcuts: shortcuts::Editor,
    setup_open: bool,
    #[cfg(windows)]
    drivers: drivers::Panel,
    #[cfg(windows)]
    win_cal: windows_calibration::Panel,
    reconnect_requested: Option<(u64, std::time::Instant)>,
    trace: std::collections::VecDeque<(f64, f32)>,
    center_tab: usize,
    pub capture_seconds: f64,
    path: String,
    note: Option<String>,
    engine_thread: Option<std::thread::JoinHandle<()>>,
}

impl RhinoApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::configure(&cc.egui_ctx);
        let path = setup::profile_path();
        let (profiles, note) = if std::path::Path::new(&path).exists() {
            match Profiles::load(&path) {
                Ok(p) => (p, None),
                Err(e) => (
                    Profiles::default_rhino(),
                    Some(format!("Using defaults. Could not load file — {e}")),
                ),
            }
        } else {
            (Profiles::default_rhino(), None)
        };
        let shared = Shared::new(profiles.clone());
        let shortcuts = shortcuts::Editor::new(&shared.shortcuts);
        let engine_thread = Some(runtime::spawn(shared.clone()));
        Self {
            shared,
            pushed: profiles.clone(),
            profiles,
            slot: 0,
            axis: 0,
            hardware: hardware::Panel::startup(),
            lights: lighting::Panel::new(),
            shortcuts,
            setup_open: false,
            #[cfg(windows)]
            drivers: Default::default(),
            #[cfg(windows)]
            win_cal: Default::default(),
            reconnect_requested: None,
            trace: Default::default(),
            center_tab: 2,
            capture_seconds: 4.,
            path,
            note,
            engine_thread,
        }
    }

    fn live_panel(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        egui::Panel::left("axes")
            .default_size(276.)
            .frame(theme::side())
            .resizable(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(8.);
                    ui.heading("Physical axes");
                    ui.colored_label(MUTED, "Select a control to inspect it.");
                    for (i, source) in AxisSource::ALL.iter().enumerate() {
                        if i == 0 || i == 3 {
                            ui.add_space(10.);
                            ui.colored_label(
                                AQUA,
                                RichText::new(if i == 0 { "STICK" } else { "THROTTLE" })
                                    .monospace(),
                            );
                        }
                        let (rect, response) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 34.),
                            egui::Sense::click(),
                        );
                        if response.clicked() && self.axis != i && !self.hardware.busy() {
                            self.axis = i;
                            self.trace.clear();
                            self.hardware = hardware::Panel::startup();
                        }
                        let p = ui.painter();
                        if i == self.axis || response.hovered() {
                            p.rect_filled(
                                rect,
                                5,
                                if i == self.axis {
                                    ui.visuals().selection.bg_fill
                                } else {
                                    ui.visuals().widgets.inactive.bg_fill
                                },
                            );
                        }
                        p.text(
                            rect.left_center() + vec2(9., 0.),
                            egui::Align2::LEFT_CENTER,
                            NAMES[i],
                            egui::FontId::proportional(14.),
                            Color32::WHITE,
                        );
                        let raw = if s.synced(*source) {
                            s.raw[i].to_string()
                        } else {
                            "—".to_owned()
                        };
                        p.text(
                            rect.right_center() - vec2(90., 0.),
                            egui::Align2::RIGHT_CENTER,
                            raw,
                            egui::FontId::monospace(13.),
                            MUTED,
                        );
                        let bar = egui::Rect::from_center_size(
                            rect.right_center() - vec2(45., 0.),
                            vec2(72., 6.),
                        );
                        p.rect_filled(bar, 3, ui.visuals().extreme_bg_color);
                        if s.synced(*source) {
                            p.rect_filled(
                                egui::Rect::from_min_size(bar.min, vec2(72. * s.fraction(i), 6.)),
                                3,
                                AQUA,
                            );
                        }
                    }
                    ui.add_space(12.);
                    ui.separator();
                    ui.small("Raw values from each physical device");
                });
            });
    }

    fn trace(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        let now = ui.input(|input| input.time);
        let synced = snapshot.synced(AxisSource::ALL[self.axis]);
        if synced {
            self.trace.push_back((now, snapshot.fraction(self.axis)));
            while self.trace.front().is_some_and(|(time, _)| now - time > 5.) {
                self.trace.pop_front();
            }
        } else {
            self.trace.clear();
        }
        let (rect, painter) =
            ui.allocate_painter(vec2(ui.available_width(), 104.), egui::Sense::hover());
        let r = rect.rect;
        painter.rect_filled(r, 7, ui.visuals().extreme_bg_color);
        let plot = r.shrink2(vec2(12., 10.));
        let top = plot.top() + 21.;
        let color = ui.visuals().widgets.inactive.bg_fill;
        let value = if synced {
            format!("{} / {}", snapshot.raw[self.axis], MAX[self.axis])
        } else {
            "Awaiting movement".to_owned()
        };
        painter.text(
            plot.left_top(),
            egui::Align2::LEFT_TOP,
            "LIVE INPUT   /   5 s",
            egui::FontId::monospace(12.),
            MUTED,
        );
        painter.text(
            plot.right_top(),
            egui::Align2::RIGHT_TOP,
            value,
            egui::FontId::monospace(13.),
            AQUA,
        );
        for i in 0..=5 {
            let x = plot.left() + plot.width() * i as f32 / 5.;
            painter.vline(x, top..=plot.bottom(), (1., color));
        }
        for y in [top, (top + plot.bottom()) * 0.5, plot.bottom()] {
            painter.hline(plot.x_range(), y, (1., color));
        }
        let points: Vec<_> = self
            .trace
            .iter()
            .map(|(time, fraction)| {
                egui::pos2(
                    plot.right() - ((now - time) / 5.) as f32 * plot.width(),
                    plot.bottom() - fraction * (plot.bottom() - top),
                )
            })
            .collect();
        if let Some(last) = points.last() {
            painter.circle_filled(*last, 3.5, GOLD);
        }
        painter.add(egui::Shape::line(points, (2., AQUA)));
        ui.add_space(9.);
    }

    fn buttons(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        egui::Panel::right("buttons")
            .default_size(272.)
            .frame(theme::side())
            .resizable(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(10.);
                    ui.heading("Input monitor");
                    ui.colored_label(MUTED, "Click a number to bind a key.");
                    let n = rhino_core::STICK_BUTTON_COUNT;
                    for (name, offset, count, synced) in [
                        ("STICK", 0, n, s.stick_synced),
                        (
                            "THROTTLE",
                            n,
                            rhino_core::THROTTLE_BUTTON_COUNT,
                            s.throttle_synced,
                        ),
                    ] {
                        ui.add_space(12.);
                        ui.colored_label(AQUA, RichText::new(name).monospace());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(4., 4.);
                            for i in 1..=count {
                                let pressed = synced && s.buttons & (1u64 << (i + offset - 1)) != 0;
                                let dial = offset == n && rhino_core::MODE_BUTTONS.contains(&i);
                                let (rect, response) = ui.allocate_exact_size(
                                    vec2(30., 29.),
                                    if dial {
                                        egui::Sense::hover()
                                    } else {
                                        egui::Sense::click()
                                    },
                                );
                                let id = (i + offset - 1) as usize;
                                if response.clicked() && !dial && !self.hardware.writing() {
                                    response.surrender_focus();
                                    self.center_tab = 2;
                                    self.shortcuts.select(id, s.dial_slot.unwrap_or(0));
                                }
                                let color = if pressed {
                                    if dial {
                                        GOLD
                                    } else {
                                        AQUA
                                    }
                                } else {
                                    theme::TILE
                                };
                                ui.painter().rect_filled(rect, 6, color);
                                if !pressed {
                                    ui.painter().rect_stroke(
                                        rect,
                                        6,
                                        (1., theme::EDGE),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                if !dial && self.shortcuts.assigned(id) {
                                    ui.painter().circle_filled(
                                        rect.right_bottom() - vec2(5., 5.),
                                        2.,
                                        if pressed { theme::BASE } else { AQUA },
                                    );
                                }
                                if !dial
                                    && (response.hovered()
                                        || self.center_tab == 2 && self.shortcuts.selected(id))
                                {
                                    ui.painter().rect_stroke(
                                        rect,
                                        5,
                                        (1.5, AQUA),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    i.to_string(),
                                    egui::FontId::monospace(13.),
                                    if pressed { Color32::BLACK } else { MUTED },
                                );
                            }
                        });
                    }
                    ui.add_space(5.);
                    ui.small("Dot = assigned    /    32–34 = mode dial");
                    ui.add_space(14.);
                    ui.separator();
                    ui.colored_label(AQUA, RichText::new("STICK HAT").monospace());
                    let hat = s.hats[0];
                    let active = s.stick_synced && hat >= 0;
                    let (rect, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), 116.),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .circle_stroke(rect.center(), 42., (1., theme::EDGE));
                    ui.painter().circle_filled(rect.center(), 28., theme::BASE);
                    for i in 0..8 {
                        let angle = i as f32 * std::f32::consts::FRAC_PI_4;
                        let pos = rect.center() + vec2(angle.sin(), -angle.cos()) * 42.;
                        ui.painter().circle_filled(
                            pos,
                            9.,
                            if active && i == i32::from(hat) / 4500 {
                                AQUA
                            } else {
                                ui.visuals().widgets.inactive.bg_fill
                            },
                        );
                    }
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        if active {
                            hat_direction(hat)
                        } else if s.stick_synced {
                            "Idle"
                        } else {
                            "—"
                        },
                        egui::FontId::proportional(13.),
                        Color32::WHITE,
                    );
                });
            });
    }

    fn preview(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        ui.label("Local preview only. Calibration here leaves both controllers unchanged.");
        ui.horizontal_wrapped(|ui| {
            for i in 0..3 {
                ui.selectable_value(&mut self.slot, i, format!("M{}", i + 1));
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.profiles.slot_mut(self.slot).name)
                    .desired_width(135.),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.path)
                    .desired_width(180.0)
                    .hint_text("profiles.json"),
            );
            if ui.button("Save").clicked() {
                match self.profiles.save(&self.path) {
                    Ok(()) => self.note = Some(format!("saved {}", self.path)),
                    Err(e) => self.note = Some(format!("save failed: {e}")),
                }
            }
            if ui.button("Load").clicked() {
                match Profiles::load(&self.path) {
                    Ok(loaded) => {
                        self.note = Some(format!("loaded {}", self.path));
                        self.pushed = loaded.clone();
                        self.profiles = loaded;
                        self.shared.set_profiles(self.pushed.clone());
                    }
                    Err(e) => self.note = Some(format!("load failed: {e}")),
                }
            }
            if ui.button("Defaults").clicked() {
                let defaults = Profiles::default_rhino();
                self.note = Some("restored measured defaults".to_string());
                self.pushed = defaults.clone();
                self.profiles = defaults;
                self.shared.set_profiles(self.pushed.clone());
            }
        });
        if let Some(msg) = &self.note {
            ui.colored_label(GOLD, msg);
        }
        self.axis_editor(ui, snapshot);
    }
}
/// Human-readable direction for a hat angle in centidegrees.
fn hat_direction(centidegrees: i16) -> &'static str {
    // Snap to the nearest 45-degree sector, matching how an 8-way hat is used.
    let sector = (((centidegrees as f64 + 2250.0) / 4500.0) as i32 % 8 + 8) % 8;
    match sector {
        0 => "N (up)",
        1 => "NE",
        2 => "E (right)",
        3 => "SE",
        4 => "S (down)",
        5 => "SW",
        6 => "W (left)",
        _ => "NW",
    }
}

impl eframe::App for RhinoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        startup::ready();
        // A calibration finished on the worker: adopt the measured values.
        if let Some(profiles) = self.shared.take_calibrated() {
            self.note = Some("calibration applied to M1/M2/M3".to_string());
            self.pushed = profiles.clone();
            self.profiles = profiles;
        }

        let snapshot = self.shared.snapshot();
        if self.hardware.writing() && ui.ctx().input(|i| i.viewport().close_requested()) {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.hardware.poll() {
            self.trace.clear();
            self.shared.jitter.lock().unwrap().invalidate(self.axis);
        }
        self.lights
            .poll([snapshot.stick, snapshot.throttle], self.center_tab == 3);

        self.top_bar(ui, &snapshot);
        setup::show(
            ui.ctx(),
            &mut self.setup_open,
            &snapshot,
            &self.shared,
            #[cfg(windows)]
            &mut self.win_cal,
            #[cfg(windows)]
            &mut self.drivers,
        );
        #[cfg(windows)]
        self.drivers.show(ui.ctx());

        if self.center_tab < 2 {
            self.live_panel(ui, &snapshot);
        }
        if self.center_tab >= 2 || ui.available_width() > 830. {
            self.buttons(ui, &snapshot);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BASE)
                    .inner_margin(egui::Margin::symmetric(22, 16)),
            )
            .show(ui, |ui| {
                if self.center_tab == 2 {
                    self.shortcuts
                        .show(ui, &self.shared.shortcuts, snapshot.dial_slot, || {});
                    return;
                }
                self.shortcuts.leave(&self.shared.shortcuts);
                if self.center_tab == 4 {
                    let mut selected = None;
                    egui::ScrollArea::vertical()
                        .id_salt("jitter")
                        .show(ui, |ui| {
                            selected = self.shared.jitter.lock().unwrap().show(
                                ui,
                                &snapshot,
                                self.hardware.busy(),
                            );
                        });
                    if let Some((id, band)) = selected {
                        self.axis = id;
                        self.trace.clear();
                        self.hardware = hardware::Panel::for_jitter(AxisSource::ALL[id], band);
                        self.center_tab = 0;
                    }
                    return;
                }
                if self.center_tab == 3 {
                    egui::ScrollArea::vertical()
                        .id_salt("lights")
                        .show(ui, |ui| self.lights.show(ui));
                    return;
                }
                ui.label(RichText::new(NAMES[self.axis]).size(25.).strong());
                let source = AxisSource::ALL[self.axis];
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(MUTED, source.label());
                    #[cfg(windows)]
                    if ui
                        .add_enabled(
                            !self.hardware.busy(),
                            egui::Button::new("Windows calibration"),
                        )
                        .clicked()
                    {
                        self.win_cal.open(self.axis < 3);
                    }
                });
                ui.add_space(8.);
                egui::ScrollArea::vertical()
                    .id_salt((self.axis, self.center_tab))
                    .show(ui, |ui| {
                        if self.center_tab == 0 {
                            self.trace(ui, &snapshot);
                            self.hardware.show(
                                ui,
                                source,
                                if self.axis < 3 {
                                    snapshot.stick
                                } else {
                                    snapshot.throttle
                                },
                            );
                        } else {
                            self.trace.clear();
                            self.preview(ui, &snapshot);
                        }
                    });
            });
        #[cfg(windows)]
        self.win_cal.show(ui.ctx());
        if self.profiles != self.pushed {
            self.shared.set_profiles(self.profiles.clone());
            self.pushed = self.profiles.clone();
        }

        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
}

impl Drop for RhinoApp {
    fn drop(&mut self) {
        self.hardware.finish_write();
        self.shared.request_quit();
        // Wait (bounded) for the worker to close HID handles,
        // so a relaunch does not hit "device already in use". The worker now polls
        // quit inside its capture loop, so this returns within a few ms.
        if let Some(handle) = self.engine_thread.take() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}
