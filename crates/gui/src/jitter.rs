//! Measure actual HID reports. Keep sensor data separate from the local
//! preview and the optional, user-confirmed device dead band.
use crate::{runtime::Snapshot, AQUA, GOLD, MAX, MUTED, NAMES};
use eframe::egui::{self, RichText};
use rhino_core::{native::Settings, AxisSource, Inputs};
use rhino_input::DeviceKind;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(4);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_outliers_do_not_expand_band() {
        let band = Band::measure(&[99, 101, 99, 65535, 100, 99, 101, 100, 99]);
        assert_eq!((band.min, band.max), (99, 65535));
        assert_eq!((band.low, band.high), (99, 101));
    }
    #[test]
    fn scan_counts_real_reports_only_and_skips_deliberate_travel() {
        let mut monitor = Monitor {
            start: Some(Instant::now()),
            ..Default::default()
        };
        for v in 0..20 {
            monitor.report(
                DeviceKind::Stick,
                &Inputs {
                    stick: [v * 3000, 32768 + v % 2, 2048],
                    ..Default::default()
                },
            );
            monitor.tick();
        }
        monitor.finish();
        assert_eq!(monitor.bands[0].count, 20);
        assert_eq!(monitor.bands[3].count, 0);
        assert!(
            !monitor.bands[0].reviewable(0)
                && monitor.bands[1].reviewable(1)
                && !monitor.bands[2].reviewable(2)
        );
        monitor.invalidate(1);
        assert!(!monitor.bands[1].valid(1));
    }
    #[test]
    fn estimates_only_near_hardware_rest_and_respects_saturation() {
        let mut settings = Settings {
            deadband: 0.,
            curvature: 0.,
            x_saturation: 100.,
            y_saturation: 100.,
            curve: "SCurve".into(),
            center: 0,
        };
        let band = Band::measure(&[32768, 32750, 32768, 32750, 32768, 32750]);
        assert_eq!(band.suggest(0, &settings), Ok(0.1));
        settings.curve = "JCurve".into();
        assert!(band.suggest(0, &settings).is_err());
        let lever = Band::measure(&[0, 5, 0, 5, 0, 5]);
        assert_eq!(lever.suggest(3, &settings), Ok(0.5));
        settings.x_saturation = 0.4;
        assert!(lever.suggest(3, &settings).is_err());
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Band {
    count: usize,
    min: i32,
    max: i32,
    low: i32,
    high: i32,
}

fn median(a: i32, b: i32, c: i32) -> i32 {
    a.clamp(b.min(c), b.max(c))
}

impl Band {
    fn measure(samples: &[i32]) -> Self {
        let mut out = Self {
            count: samples.len(),
            min: *samples.iter().min().unwrap_or(&0),
            max: *samples.iter().max().unwrap_or(&0),
            ..Default::default()
        };
        // Do not widen a dead band to cover isolated spikes.
        let mut medians = samples.windows(3).map(|s| median(s[0], s[1], s[2]));
        if let Some(v) = medians.next() {
            out.low = v;
            out.high = v;
            for x in medians {
                out.low = out.low.min(x);
                out.high = out.high.max(x);
            }
        }
        out
    }
    fn valid(self, i: usize) -> bool {
        self.count >= 5 && self.high - self.low <= (MAX[i] / 10).max(1)
    }
    fn reviewable(self, i: usize) -> bool {
        i < 9 && self.valid(i) && self.low != self.high
    }
    pub fn suggest(self, i: usize, s: &Settings) -> Result<f64, &'static str> {
        if !self.reviewable(i) {
            return Err("No sustained jitter to correct.");
        }
        // Normalized S curves have a center dead band, J curves start at zero.
        // Input may already have a response curve, so this is an estimate.
        let range = MAX[i] as f64;
        let fraction = match s.curve.as_str() {
            "SCurve" => {
                ((self.high as f64 * 2. - range)
                    .abs()
                    .max((self.low as f64 * 2. - range).abs()))
                    / range
            }
            "JCurve" => self.high as f64 / range,
            _ => return Err("Unknown hardware curve."),
        };
        let suggested = ((s.deadband + fraction * 100.) * 10.).ceil() / 10.;
        if suggested > 15. || suggested >= s.x_saturation {
            return Err("The readings are too far from the curve’s rest point. A hardware dead band would remove too much travel. Measure again at rest.");
        }
        Ok(suggested)
    }
}

#[derive(Default)]
pub struct Monitor {
    start: Option<Instant>,
    samples: [Vec<i32>; 11],
    bands: [Band; 11],
    message: String,
}

impl Monitor {
    pub fn invalidate(&mut self, axis: usize) {
        self.interrupt();
        self.bands[axis] = Band::default();
        self.message = format!(
            "{} changed. Measure again to estimate its dead zone.",
            NAMES[axis]
        );
    }
    pub fn interrupt(&mut self) {
        if self.start.take().is_some() {
            self.message =
                "Measurement interrupted. Try again when the controllers are idle.".into();
        }
    }
    pub fn report(&mut self, kind: DeviceKind, inputs: &Inputs) {
        let range = match kind {
            DeviceKind::Stick => 0..3,
            DeviceKind::Throttle => 3..11,
        };
        for i in range {
            let raw = AxisSource::ALL[i].sample(inputs);
            if self.start.is_some() {
                self.samples[i].push(raw);
            }
        }
    }
    fn finish(&mut self) {
        self.start = None;
        let mut count = 0;
        for (i, samples) in self.samples.iter().enumerate() {
            let band = Band::measure(samples);
            self.bands[i] = band;
            if band.reviewable(i) {
                count += 1;
            }
        }
        self.message = format!("Scan complete   -   {count} axes to review");
    }
    pub fn tick(&mut self) {
        if self.start.is_some_and(|time| time.elapsed() >= WINDOW) {
            self.finish();
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, s: &Snapshot, busy: bool) -> Option<(usize, Band)> {
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Measure jitter").strong().size(24.));
            if let Some(start) = self.start {
                ui.add(
                    egui::ProgressBar::new((start.elapsed().as_secs_f32() / 4.).min(1.))
                        .desired_width(180.)
                        .show_percentage(),
                );
                if ui.button("Cancel").clicked() {
                    self.interrupt();
                }
            } else {
                if ui
                    .add_enabled(
                        (s.stick || s.throttle) && s.calibration.is_none() && !busy,
                        crate::theme::primary("Measure for 4 seconds"),
                    )
                    .clicked()
                {
                    self.samples.iter_mut().for_each(Vec::clear);
                    self.start = Some(Instant::now());
                    self.message.clear();
                }
                if ui.button("Clear scan").clicked() {
                    *self = Self::default();
                }
            }
            ui.colored_label(MUTED, &self.message);
        });
        ui.colored_label(MUTED,"Move the throttle once to sync. Center the stick and keep the controls still during the scan.");
        ui.add_space(10.);
        let width = ui.available_width();
        let show_span = width > 790.;
        let bar_width = (width - 720.).clamp(62., 255.);
        egui::Grid::new("noise-grid")
            .striped(true)
            .spacing([if width < 760. { 9. } else { 16. }, 8.])
            .min_col_width(41.)
            .show(ui, |ui| {
                for h in [
                    "Control",
                    "Reports",
                    "Min",
                    "Max",
                    "Span",
                    "Travel",
                    "Raw",
                    "Status",
                    "Dead zone",
                ] {
                    if h == "Travel" && !show_span {
                        continue;
                    }
                    ui.label(RichText::new(h).color(MUTED).strong());
                }
                ui.end_row();
                for (i, source) in AxisSource::ALL.into_iter().enumerate() {
                    let band = self.bands[i];
                    let scanning = self.start.is_some();
                    let n = if scanning {
                        self.samples[i].len()
                    } else {
                        band.count
                    };
                    let synced = s.synced(source);
                    ui.label(NAMES[i]);
                    ui.monospace(n.to_string());
                    for v in [band.min, band.max, band.max - band.min] {
                        ui.monospace(if n == 0 || scanning {
                            "—".to_owned()
                        } else {
                            v.to_string()
                        });
                    }
                    if show_span {
                        let pct = 100. * (band.max - band.min) as f32 / MAX[i] as f32;
                        let (r, response) = ui
                            .allocate_exact_size(egui::vec2(bar_width, 22.), egui::Sense::hover());
                        let rail =
                            egui::Rect::from_center_size(r.center(), egui::vec2(r.width(), 6.));
                        ui.painter().rect_filled(rail, 3, crate::theme::EDGE);
                        if n > 0 && !scanning {
                            let mut fill = rail;
                            fill.set_width((pct / 10.).min(1.) * rail.width());
                            ui.painter()
                                .rect_filled(fill, 3, if pct > 5. { GOLD } else { AQUA });
                            response.on_hover_text(format!(
                                "{pct:.3}% of full travel including spikes. The bar fills at 10%."
                            ));
                        }
                    }
                    let label = |v: i32| if synced { v.to_string() } else { "—".into() };
                    ui.monospace(label(s.raw[i]));
                    if !scanning && band.valid(i) && band.low != band.high {
                        ui.colored_label(AQUA, "Noise");
                    } else if !scanning && n >= 5 && !band.valid(i) {
                        ui.colored_label(GOLD, "Moved");
                    } else {
                        ui.colored_label(
                            MUTED,
                            if scanning {
                                "…"
                            } else if n == 0 {
                                "—"
                            } else if n < 5 {
                                "Too few"
                            } else {
                                "Stable"
                            },
                        );
                    }
                    if !scanning && band.reviewable(i) && synced {
                        if ui
                            .add_enabled(!busy, egui::Button::new("Review dead band"))
                            .clicked()
                        {
                            clicked = Some((i, band));
                        }
                    } else {
                        ui.colored_label(MUTED, "—");
                    }
                    ui.end_row();
                }
            });
        ui.add_space(12.);
        ui.separator();
        ui.label(
            "Review a dead zone for the native response table. Scanning never changes the device.",
        );
        ui.colored_label(
            MUTED,
            "S curves use the center. J curves use the minimum. Keep controls at rest.",
        );
        ui.small("A stationary throttle can stay silent. Scans skip axes with fewer than five samples or over 10% sustained travel.");
        clicked
    }
}
