//! Shared desktop theme and top-level navigation.
use crate::{RhinoApp, Snapshot};
use eframe::egui::{self, *};

pub const AQUA: Color32 = Color32::from_rgb(74, 227, 199);
pub const GOLD: Color32 = Color32::from_rgb(255, 190, 90);
pub const MUTED: Color32 = Color32::from_rgb(160, 179, 201);
pub const TEXT: Color32 = Color32::from_rgb(235, 243, 251);
pub const BASE: Color32 = Color32::from_rgb(12, 18, 28);
pub const PANEL: Color32 = Color32::from_rgb(18, 27, 41);
pub const TILE: Color32 = Color32::from_rgb(26, 39, 56);
pub const EDGE: Color32 = Color32::from_rgb(44, 61, 80);
pub const SELECTED: Color32 = Color32::from_rgb(20, 72, 75);

pub fn configure(ctx: &Context) {
    // Use the installed Windows typeface. Retain egui's glyph fallbacks.
    let mut fonts = FontDefinitions::default();
    if let Some(dir) = std::env::var_os("WINDIR") {
        let dir = std::path::PathBuf::from(dir).join("Fonts");
        for (file, family) in [
            ("segoeui.ttf", FontFamily::Proportional),
            ("seguisb.ttf", FontFamily::Name("Display".into())),
        ] {
            let mut list = fonts.families[&FontFamily::Proportional].clone();
            if let Ok(bytes) = std::fs::read(dir.join(file)) {
                fonts
                    .font_data
                    .insert(file.into(), FontData::from_owned(bytes).into());
                list.insert(0, file.into());
            }
            fonts.families.insert(family, list);
        }
    }
    let base = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .entry(FontFamily::Name("Display".into()))
        .or_insert(base);
    ctx.set_fonts(fonts);
    // Keep widgets in sync with our painted panels even when Windows
    // reports its light theme after the first frame.
    ctx.set_theme(Theme::Dark);
    let mut v = Visuals::dark();
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.panel_fill = BASE;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(8, 14, 23);
    v.faint_bg_color = PANEL;
    v.weak_text_color = Some(MUTED);
    v.hyperlink_color = AQUA;
    v.selection.bg_fill = SELECTED;
    v.selection.stroke = Stroke::new(1.5, AQUA);
    v.widgets.noninteractive.fg_stroke.color = TEXT;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1., EDGE);
    v.widgets.noninteractive.bg_fill = TILE;
    for (widget, fill, border, fg) in [
        (&mut v.widgets.inactive, TILE, EDGE, TEXT),
        (
            &mut v.widgets.hovered,
            Color32::from_rgb(37, 57, 77),
            MUTED,
            Color32::WHITE,
        ),
        (&mut v.widgets.active, SELECTED, AQUA, TEXT),
        (&mut v.widgets.open, SELECTED, AQUA, TEXT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1., border);
        widget.fg_stroke = Stroke::new(1.5, fg);
        widget.corner_radius = 6.into();
        widget.expansion = 0.;
    }
    v.widgets.inactive.bg_fill = Color32::from_rgb(53, 73, 95);
    ctx.set_visuals(v);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = vec2(8., 6.);
        style.spacing.button_padding = vec2(11., 5.);
        style.spacing.interact_size.y = 27.;
        for (kind, size) in [
            (TextStyle::Body, 14.),
            (TextStyle::Button, 14.),
            (TextStyle::Small, 12.),
            (TextStyle::Heading, 19.),
        ] {
            style.text_styles.insert(kind, FontId::proportional(size));
        }
    });
}

#[test]
fn windows_theme_changes_keep_rhino_contrast() {
    let ctx = Context::default();
    configure(&ctx);
    for theme in [Theme::Light, Theme::Dark, Theme::Light] {
        let input = RawInput {
            system_theme: Some(theme),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let v = ui.visuals();
            assert_eq!(v.panel_fill, BASE);
            assert_eq!(v.window_fill, PANEL);
            assert_eq!(v.text_color(), TEXT);
            assert_eq!(v.widgets.inactive.weak_bg_fill, TILE);
        });
        output.textures_delta.clear();
    }
}

pub fn primary(label: &str) -> Button<'_> {
    Button::new(RichText::new(label).strong().color(BASE))
        .fill(AQUA)
        .stroke(Stroke::NONE)
        .min_size(vec2(0., 34.))
}

/// Match the window and taskbar icon to the three bars in the header.
pub fn icon() -> IconData {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            let dx = (x - 32i32).abs();
            let bar = (0..3).any(|i| {
                let line = y - 12 - 15 * i;
                (0..10).contains(&line) && dx <= 26 - 8 * i - line / 2
            });
            let c = if bar {
                AQUA
            } else if dx.max((y - 32).abs()) > 29 && dx + (y - 32).abs() > 56 {
                Color32::TRANSPARENT
            } else {
                PANEL
            };
            rgba.extend_from_slice(&c.to_array());
        }
    }
    IconData {
        rgba,
        width: 64,
        height: 64,
    }
}

pub fn side() -> Frame {
    Frame::new()
        .fill(PANEL)
        .inner_margin(Margin::symmetric(15, 10))
}

fn symbol(p: &Painter, center: Pos2, id: usize, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    let line = |a: f32, b: f32, x: f32, y: f32| {
        p.line_segment([center + vec2(a, b), center + vec2(x, y)], stroke);
    };
    match id {
        2 => {
            for x in [-4., 4.] {
                for y in [-4., 4.] {
                    p.rect_stroke(
                        Rect::from_center_size(center + vec2(x, y), vec2(5.5, 5.5)),
                        1,
                        stroke,
                        StrokeKind::Middle,
                    );
                }
            }
        }
        4 => {
            p.add(Shape::line(
                [
                    (-9., 0.),
                    (-5., 0.),
                    (-2., -7.),
                    (2., 7.),
                    (5., 0.),
                    (9., 0.),
                ]
                .map(|(x, y)| center + vec2(x, y))
                .to_vec(),
                stroke,
            ));
        }
        3 => {
            p.circle_stroke(center, 4., stroke);
            for i in 0..8 {
                let unit = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                p.line_segment([center + unit * 6., center + unit * 8.5], stroke);
            }
        }
        0 => {
            for (y, x) in [(-5., -3.), (0., 4.), (5., -1.)] {
                line(-8., y, x - 2., y);
                line(x + 2., y, 8., y);
                p.circle_filled(center + vec2(x, y), 2., color);
            }
        }
        _ => {
            line(-7., -7., -7., 7.);
            line(-7., 7., 8., 7.);
            p.add(Shape::line(
                [(-5., 4.), (-1., 3.), (3., 0.), (7., -7.)]
                    .map(|(x, y)| center + vec2(x, y))
                    .to_vec(),
                stroke,
            ));
        }
    }
}

fn status(ui: &mut Ui, name: &str, present: bool, live: bool) {
    let (color, label) = if live {
        (AQUA, "Live")
    } else if present {
        (GOLD, "Move to sync")
    } else {
        (MUTED, "Offline")
    };
    let (dot, _) = ui.allocate_exact_size(vec2(10., 12.), Sense::hover());
    ui.painter().circle_filled(dot.center(), 4., color);
    ui.label(RichText::new(name).strong());
    ui.colored_label(color, label);
    ui.add_space(12.);
}

impl RhinoApp {
    fn driver_bar(&mut self, ui: &mut Ui, s: &Snapshot) {
        let missing = !s.stick || !s.throttle;
        let pending = self
            .reconnect_requested
            .is_some_and(|(n, _)| n == s.driver_checks);
        if self
            .reconnect_requested
            .is_some_and(|(_, t)| t.elapsed().as_secs() >= 4)
        {
            self.reconnect_requested = None;
        }
        if !missing && self.center_tab != 0 && self.reconnect_requested.is_none() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let ready = !self.hardware.busy() && s.calibration.is_none() && !pending;
            if ui.add_enabled(ready, Button::new("Reconnect X-55"))
                .on_hover_text("Check Windows for both game controllers again. No drivers are installed or changed.")
                .clicked() {
                self.shared.reconnect();
                self.reconnect_requested=Some((s.driver_checks,std::time::Instant::now()));
            }
            if pending || s.driver_checks==0 {
                ui.colored_label(MUTED,"Checking Windows game controllers…");
            } else if missing {
                for (i,(name,connected)) in [("Stick",s.stick),("Throttle",s.throttle)].into_iter().enumerate(){
                    if !connected {
                        let label=match s.driver_codes[i] {
                            Some(52)=>format!("{name} driver signature blocked (Code 52)"),
                            Some(code)=>format!("{name} driver error (Code {code})"),
                            None=>format!("Waiting for {name}"),
                        };
                        ui.colored_label(GOLD,label);
                    }
                }
                ui.small("Retrying automatically");
            } else {
                ui.colored_label(AQUA,"Both game-input drivers connected");
                ui.small("Connects automatically on launch");
            }
        });
    }

    pub fn top_bar(&mut self, ui: &mut Ui, s: &Snapshot) {
        egui::Panel::top("heading")
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(22, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(57.);
                    let (logo, _) = ui.allocate_exact_size(vec2(38., 32.), Sense::hover());
                    for (y, w) in [(3., 35.), (12., 26.), (21., 17.)] {
                        let o = logo.min + vec2(0., y);
                        ui.painter().add(Shape::convex_polygon(
                            vec![o, o + vec2(w, 0.), o + vec2(w - 6., 6.), o + vec2(6., 6.)],
                            AQUA,
                            Stroke::NONE,
                        ));
                    }
                    ui.label(
                        RichText::new("RHINO")
                            .size(23.)
                            .strong()
                            .extra_letter_spacing(1.5),
                    );
                    ui.label(RichText::new("X-55").monospace().size(16.).color(AQUA));
                    ui.add_space(18.);
                    status(ui, "Stick", s.stick, s.stick_synced);
                    status(ui, "Throttle", s.throttle, s.throttle_synced);
                    if ui.button("Setup help").clicked() {
                        self.setup_open = true;
                    }
                    let mut state = self.shared.shortcuts.lock().unwrap();
                    if state.enabled
                        && self.center_tab != 2
                        && ui.button("Stop shortcuts").clicked()
                    {
                        state.enabled = false;
                    }
                    drop(state);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        for i in (0..3).rev() {
                            let active = s.dial_slot == Some(i);
                            let (r, _) = ui.allocate_exact_size(vec2(40., 25.), Sense::hover());
                            ui.painter()
                                .rect_filled(r, 5, if active { GOLD } else { TILE });
                            ui.painter().text(
                                r.center(),
                                Align2::CENTER_CENTER,
                                format!("M{}", i + 1),
                                FontId::monospace(13.),
                                if active { BASE } else { MUTED },
                            );
                        }
                        ui.label(RichText::new("MODE  ").monospace().size(12.).color(MUTED));
                    });
                });
                self.driver_bar(ui, s);
                if let Some(message) = &s.error {
                    ui.colored_label(GOLD, message);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.;
                    for (id, title, width) in [
                        (2, "Button shortcuts", 162.),
                        (1, "Preview & calibration", 195.),
                        (3, "LED lighting", 137.),
                        (4, "Measure jitter", 152.),
                        (0, "Device curves", 151.),
                    ] {
                        let (r, resp) = ui.allocate_exact_size(vec2(width, 39.), Sense::click());
                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                        if resp.clicked() && !self.hardware.writing() {
                            self.center_tab = id;
                        }
                        let active = id == self.center_tab;
                        let fg = if active {
                            AQUA
                        } else if resp.hovered() {
                            TEXT
                        } else {
                            MUTED
                        };
                        if active || resp.hovered() {
                            ui.painter().rect_filled(
                                r,
                                CornerRadius {
                                    nw: 7,
                                    ne: 7,
                                    ..Default::default()
                                },
                                if active {
                                    Color32::from_rgb(19, 49, 57)
                                } else {
                                    TILE
                                },
                            );
                        }
                        if active {
                            ui.painter().hline(r.x_range(), r.bottom() - 1., (2., AQUA));
                        }
                        symbol(ui.painter(), r.left_center() + vec2(22., 0.), id, fg);
                        ui.painter().text(
                            r.left_center() + vec2(40., -1.),
                            Align2::LEFT_CENTER,
                            title,
                            FontId::new(14., FontFamily::Name("Display".into())),
                            fg,
                        );
                    }
                });
            });
    }
}
