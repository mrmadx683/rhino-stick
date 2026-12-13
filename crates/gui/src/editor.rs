//! The central panel: editor for the selected physical axis.

use eframe::egui;
use rhino_core::{AxisConfig, AxisKind, AxisSource, Curve};

use crate::runtime::Snapshot;
use crate::RhinoApp;

/// Which row of the curve-kind combo a curve maps to.
fn curve_kind(curve: &Curve) -> u8 {
    match curve {
        Curve::Linear => 0,
        Curve::Exponential { .. } => 1,
        Curve::Polynomial { .. } => 2,
    }
}

impl RhinoApp {
    pub fn axis_editor(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        let slot = self.slot;
        let live_source = AxisSource::ALL[self.axis];
        let Some(axis) = self
            .profiles
            .slot(slot)
            .axes
            .iter()
            .position(|value| value.source == live_source)
        else {
            ui.label("This axis has no local settings. Load a profile or restore defaults.");
            return;
        };
        let synced = snapshot.synced(live_source);
        let live_raw = snapshot.raw[live_source.index()];
        let profile = self.profiles.slot_mut(slot);
        let binding = &mut profile.axes[axis];

        // --- source / type -------------------------------------------------
        egui::Grid::new("axis-basic")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label("Rest position");
                egui::ComboBox::from_id_salt("axis-kind")
                    .selected_text(match binding.config.kind {
                        AxisKind::Centered => "centered (springs back)",
                        AxisKind::OneSidedMin => "one-sided, rests at minimum",
                        AxisKind::OneSidedMax => "one-sided, rests at maximum",
                    })
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut binding.config.kind,
                            AxisKind::Centered,
                            "centered (springs back)",
                        );
                        ui.selectable_value(
                            &mut binding.config.kind,
                            AxisKind::OneSidedMin,
                            "one-sided, rests at minimum",
                        );
                        ui.selectable_value(
                            &mut binding.config.kind,
                            AxisKind::OneSidedMax,
                            "one-sided, rests at maximum",
                        );
                    });
                ui.end_row();
            });

        ui.add_space(10.0);
        ui.separator();

        // --- calibration numbers -------------------------------------------
        let cfg = &mut binding.config;
        ui.add_space(6.0);
        ui.heading("Calibration");
        ui.colored_label(
            crate::MUTED,
            "Set the limits and resting position using raw device readings.",
        );

        egui::Grid::new("axis-cal")
            .num_columns(4)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label("Minimum");
                ui.add(egui::DragValue::new(&mut cfg.raw_min).speed(1.0));
                if ui
                    .add_enabled(synced, egui::Button::new("Use live"))
                    .clicked()
                {
                    cfg.raw_min = live_raw;
                }
                if synced {
                    ui.monospace(format!("live {live_raw}"));
                } else {
                    ui.label("No sample");
                }
                ui.end_row();

                ui.label("Maximum");
                ui.add(egui::DragValue::new(&mut cfg.raw_max).speed(1.0));
                if ui
                    .add_enabled(synced, egui::Button::new("Use live"))
                    .clicked()
                {
                    cfg.raw_max = live_raw;
                }
                ui.label("");
                ui.end_row();

                ui.label("Center");
                ui.add_enabled(
                    cfg.kind == AxisKind::Centered,
                    egui::DragValue::new(&mut cfg.center_raw).speed(1.0),
                );
                if ui
                    .add_enabled(
                        synced && cfg.kind == AxisKind::Centered,
                        egui::Button::new("Use live"),
                    )
                    .clicked()
                {
                    cfg.center_raw = live_raw;
                }
                ui.label(
                    egui::RichText::new(if cfg.kind == AxisKind::Centered {
                        "rest position"
                    } else {
                        "set from the resting end"
                    })
                    .small(),
                );
                ui.end_row();
            });

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Slider::new(&mut cfg.deadzone, 0.0..=0.30)
                    .text("deadzone")
                    .fixed_decimals(3),
            );
            ui.small(format!(
                "{:.1}% of half-travel ignored at rest",
                cfg.deadzone * 100.0
            ));
            if ui.small_button("Clear").clicked() {
                cfg.deadzone = 0.0;
            }
        });

        ui.add_space(6.0);

        // --- response curve -------------------------------------------------
        ui.heading("Response curve");
        ui.horizontal_wrapped(|ui| {
            let mut kind = curve_kind(&cfg.curve);
            egui::ComboBox::from_id_salt("curve-kind")
                .selected_text(match kind {
                    0 => "linear",
                    1 => "exponential",
                    _ => "polynomial",
                })
                .width(130.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut kind, 0, "linear");
                    ui.selectable_value(&mut kind, 1, "exponential");
                    ui.selectable_value(&mut kind, 2, "polynomial");
                });
            if kind != curve_kind(&cfg.curve) {
                cfg.curve = match kind {
                    0 => Curve::Linear,
                    1 => Curve::Exponential { power: 2.0 },
                    _ => Curve::Polynomial {
                        coeffs: vec![1.0, -0.2],
                    },
                };
            }

            match &mut cfg.curve {
                Curve::Linear => {
                    ui.small("Input and output match");
                }
                Curve::Exponential { power } => {
                    ui.add(
                        egui::Slider::new(power, 0.30..=4.0)
                            .logarithmic(true)
                            .text("power")
                            .fixed_decimals(2),
                    );
                    if ui.small_button("1.5").clicked() {
                        *power = 1.5;
                    }
                    if ui.small_button("2.0").clicked() {
                        *power = 2.0;
                    }
                }
                Curve::Polynomial { coeffs } => {
                    let mut remove = false;
                    for (i, c) in coeffs.iter_mut().enumerate() {
                        ui.label(egui::RichText::new(format!("x^{}", 2 * i + 1)).monospace());
                        ui.add(
                            egui::DragValue::new(c)
                                .speed(0.01)
                                .range(-4.0..=4.0)
                                .fixed_decimals(2),
                        );
                    }
                    if ui.small_button("+").clicked() && coeffs.len() < 5 {
                        coeffs.push(0.0);
                    }
                    if coeffs.len() > 1 && ui.small_button("-").clicked() {
                        remove = true;
                    }
                    if remove {
                        coeffs.pop();
                    }
                }
            }
        });
        ui.small("exponential power > 1 softens the centre; polynomial terms are odd powers only");

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Output range");
            ui.add(
                egui::DragValue::new(&mut cfg.output_min)
                    .speed(0.05)
                    .range(-1.0..=1.0)
                    .fixed_decimals(2),
            );
            ui.label("to");
            ui.add(
                egui::DragValue::new(&mut cfg.output_max)
                    .speed(0.05)
                    .range(-1.0..=1.0)
                    .fixed_decimals(2),
            );
            if ui.small_button("Full").clicked() {
                cfg.output_min = -1.0;
                cfg.output_max = 1.0;
            }
        });

        ui.add_space(8.0);
        let preview = snapshot.filtered[live_source.index()];
        if synced {
            let mapped = cfg.process(preview);
            ui.label(
                egui::RichText::new(format!(
                    "raw {live_raw}  →  preview {preview}  →  out {mapped:+.3}"
                ))
                .monospace(),
            );
            ui.add_space(6.0);
        }
        curve_plot(ui, cfg, synced.then_some(preview));

        // --- calibration capture -------------------------------------------
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        ui.label(egui::RichText::new("Measure this control").strong());
        ui.small(
            "Press Measure, sweep slowly to every stop, then leave it at the rest \
             position as the timer ends. Updates all three local profiles.",
        );
        ui.add_space(4.0);

        let busy = snapshot.calibration.is_some();
        let mut capture_seconds = self.capture_seconds;
        let mut start = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Duration");
            ui.add(
                egui::DragValue::new(&mut capture_seconds)
                    .range(1.0..=15.0)
                    .suffix(" s"),
            );
            if ui
                .add_enabled(
                    !busy && synced,
                    egui::Button::new(egui::RichText::new("Measure").strong()),
                )
                .clicked()
            {
                start = true;
            }
            if busy {
                ui.spinner();
            }
            if !synced {
                ui.small("Move this control to sync");
            }
        });
        self.capture_seconds = capture_seconds;
        if start {
            self.shared
                .request_calibration(binding.source, capture_seconds);
        }

        if let Some(calibration) = &snapshot.calibration {
            ui.add_space(4.0);
            ui.add(
                egui::ProgressBar::new(calibration.progress())
                    .text(format!(
                        "{}: {:.1}s left",
                        calibration.source.label(),
                        (calibration.seconds - calibration.elapsed).max(0.0)
                    ))
                    .desired_height(16.0),
            );
            ui.small(format!(
                "seen min {}  max {}  span {}  now {}",
                calibration.live_min,
                calibration.live_max,
                calibration.live_max - calibration.live_min,
                calibration.live_value
            ));
        }
    }
}

/// Draw the raw -> output response, with the dead band and live marker.
fn curve_plot(ui: &mut egui::Ui, config: &AxisConfig, live_raw: Option<i32>) {
    let width = ui.available_width().clamp(200.0, 680.0);
    let (response, painter) = ui.allocate_painter(egui::vec2(width, 190.0), egui::Sense::hover());
    let rect = response.rect;
    let visuals = ui.visuals();
    painter.rect_filled(rect, egui::CornerRadius::same(4), visuals.extreme_bg_color);

    let inner = rect.shrink2(egui::vec2(30.0, 14.0));
    let raw_span = (config.raw_max - config.raw_min).max(1) as f64;
    let lo = config.output_min.min(config.output_max);
    let hi = config.output_min.max(config.output_max);
    let out_span = (hi - lo).abs().max(1e-6);

    let map_x =
        |raw: f64| inner.left() + ((raw - config.raw_min as f64) / raw_span) as f32 * inner.width();
    let map_y = |value: f64| inner.bottom() - ((value - lo) / out_span) as f32 * inner.height();

    // Grid.
    let grid = crate::theme::EDGE;
    for step in 0..=4 {
        let y = inner.top() + inner.height() * step as f32 / 4.0;
        painter.line_segment(
            [egui::pos2(inner.left(), y), egui::pos2(inner.right(), y)],
            egui::Stroke::new(1.0, grid),
        );
    }
    for step in 0..=4 {
        let x = inner.left() + inner.width() * step as f32 / 4.0;
        painter.line_segment(
            [egui::pos2(x, inner.top()), egui::pos2(x, inner.bottom())],
            egui::Stroke::new(1.0, grid),
        );
    }

    // Zero line.
    let zero_y = map_y(0.0).clamp(inner.top(), inner.bottom());
    painter.line_segment(
        [
            egui::pos2(inner.left(), zero_y),
            egui::pos2(inner.right(), zero_y),
        ],
        egui::Stroke::new(1.0, egui::Color32::from_gray(90)),
    );

    // Dead band: contiguous columns whose normalized value is inside it.
    if config.deadzone > 0.0 {
        let mut run: Option<f32> = None;
        for i in 0..=240 {
            let raw = config.raw_min as f64 + raw_span * i as f64 / 240.0;
            let inside = config.normalize(raw as i32).abs() <= config.deadzone;
            let x = map_x(raw);
            match (inside, run) {
                (true, None) => run = Some(x),
                (false, Some(start)) => {
                    painter.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(start, inner.top()),
                            egui::pos2(x, inner.bottom()),
                        ),
                        0,
                        egui::Color32::from_rgba_unmultiplied(120, 160, 220, 22),
                    );
                    run = None;
                }
                _ => {}
            }
        }
        if let Some(start) = run {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(start, inner.top()),
                    egui::pos2(inner.right(), inner.bottom()),
                ),
                0,
                egui::Color32::from_rgba_unmultiplied(120, 160, 220, 22),
            );
        }
    }

    // Centre line.
    if config.kind == AxisKind::Centered {
        let x = map_x(config.center_raw as f64);
        painter.line_segment(
            [egui::pos2(x, inner.top()), egui::pos2(x, inner.bottom())],
            egui::Stroke::new(1.0, egui::Color32::from_gray(80)),
        );
    }

    // The curve itself.
    let points: Vec<egui::Pos2> = (0..=240)
        .map(|i| {
            let raw = config.raw_min as f64 + raw_span * i as f64 / 240.0;
            egui::pos2(map_x(raw), map_y(config.process(raw as i32)))
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(2.0, crate::AQUA),
    ));

    // Live marker.
    if let Some(live_raw) = live_raw {
        let marker = egui::pos2(
            map_x(live_raw as f64).clamp(inner.left(), inner.right()),
            map_y(config.process(live_raw)).clamp(inner.top(), inner.bottom()),
        );
        painter.circle_filled(marker, 4.0, crate::GOLD);
    }
    // Labels.
    let label_color = crate::MUTED;
    painter.text(
        egui::pos2(rect.left() + 4.0, inner.top()),
        egui::Align2::LEFT_TOP,
        format!("{:+.2}", hi),
        egui::FontId::monospace(10.0),
        label_color,
    );
    painter.text(
        egui::pos2(rect.left() + 4.0, inner.bottom()),
        egui::Align2::LEFT_BOTTOM,
        format!("{:+.2}", lo),
        egui::FontId::monospace(10.0),
        label_color,
    );
    painter.text(
        egui::pos2(inner.left(), rect.bottom() - 2.0),
        egui::Align2::LEFT_BOTTOM,
        config.raw_min.to_string(),
        egui::FontId::monospace(10.0),
        label_color,
    );
    painter.text(
        egui::pos2(inner.right(), rect.bottom() - 2.0),
        egui::Align2::RIGHT_BOTTOM,
        config.raw_max.to_string(),
        egui::FontId::monospace(10.0),
        label_color,
    );
}
