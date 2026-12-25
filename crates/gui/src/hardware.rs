//! Read before editing. Never infer a device curve from a local profile.
use crate::{AQUA, GOLD, MUTED};
use eframe::egui;
use rhino_core::{
    native::{self, x55::CurvePlan, Settings},
    AxisSource,
};
#[cfg(windows)]
use rhino_input::curve::hardware::{self, Target};

struct Reply {
    settings: Settings,
    #[cfg(windows)]
    target: Result<Target, String>,
    backup: Option<std::path::PathBuf>,
}

fn inspect(source: AxisSource) -> Result<Reply, String> {
    #[cfg(windows)]
    {
        let loaded = hardware::inspect(source)?;
        Ok(Reply {
            settings: loaded.settings,
            target: loaded.target,
            backup: None,
        })
    }
    #[cfg(not(windows))]
    {
        Ok(Reply {
            settings: rhino_input::curve::read(source)?,
            backup: None,
        })
    }
}

#[derive(Default)]
pub struct Panel {
    measurement: Option<(usize, crate::jitter::Band)>,
    initial_read: bool,
    pending: Option<std::thread::JoinHandle<Result<Reply, String>>>,
    original: Option<Settings>,
    draft: Option<Settings>,
    notice: Option<String>,
    confirm: bool,
    writing: bool,
    #[cfg(windows)]
    target: Option<Target>,
    status: Option<String>,
    plot: Option<(Settings, Result<[f32; 129], String>)>,
}

impl Panel {
    pub fn for_jitter(source: AxisSource, band: crate::jitter::Band) -> Self {
        let mut panel = Self {
            measurement: Some((source.index(), band)),
            ..Self::default()
        };
        panel.read(source);
        panel
    }
    pub fn startup() -> Self {
        Self {
            initial_read: true,
            ..Default::default()
        }
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn finish_write(&mut self) {
        if self.writing {
            if let Some(job) = self.pending.take() {
                let _ = job.join();
            }
        }
    }
    pub fn writing(&self) -> bool {
        self.writing
    }

    fn read(&mut self, source: AxisSource) {
        self.confirm = false;
        self.notice = None;
        self.pending = Some(std::thread::spawn(move || inspect(source)));
    }

    pub fn poll(&mut self) -> bool {
        if self.pending.as_ref().is_some_and(|job| job.is_finished()) {
            let reply = self
                .pending
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err("Driver task stopped unexpectedly.".into()));
            self.original = None;
            self.draft = None;
            let measurement = self.measurement.take();
            let attempted = self.writing;
            self.writing = false;
            self.status = None;
            #[cfg(windows)]
            {
                self.target = None;
            }
            self.notice = match reply {
                Ok(reply) => {
                    #[cfg(windows)]
                    match reply.target {
                        Ok(target) => self.target = Some(target),
                        Err(e) => self.status = Some(e),
                    }
                    let data = reply.settings;
                    self.original = Some(data.clone());
                    self.draft = Some(data);
                    if let Some(path) = reply.backup {
                        Some(format!(
                            "Applied. Two settings reads matched. Backup saved in {}",
                            path.display()
                        ))
                    } else {
                        measurement.map(|(i, band)| {
                            let draft=self.draft.as_mut().unwrap();
                            match band.suggest(i,draft) {
                                Ok(value)=>{
                                    let old=draft.deadband;
                                    draft.deadband=value;
                                    format!("Suggested dead zone {old:.1}% to {value:.1}%. Review before applying.")
                                }
                                Err(message)=>message.to_owned(),
                            }
                        })
                    }
                }
                Err(e) => Some(e),
            };
            return attempted;
        }
        false
    }

    pub fn show(&mut self, ui: &mut egui::Ui, source: AxisSource, present: bool) {
        if matches!(source, AxisSource::NippleX | AxisSource::NippleY) {
            ui.label("The mini-stick supports live monitoring and local preview only.");
            return;
        }
        if !present {
            self.initial_read = true;
            self.draft = None;
            self.original = None;
            self.confirm = false;
            if let Some(note) = &self.notice {
                ui.colored_label(GOLD, note);
            }
            ui.colored_label(GOLD, "Connect the controller to read its settings.");
            return;
        }
        if self.initial_read && !self.busy() {
            self.initial_read = false;
            self.read(source);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.busy() && !self.confirm,
                    egui::Button::new(" Read from device "),
                )
                .on_hover_text("Reload the current hardware values and discard unsaved edits.")
                .clicked()
            {
                self.read(source);
            }
            if self.busy() {
                ui.spinner();
                ui.label(if self.writing {
                    "Updating and checking this axis. Keep the controller connected."
                } else {
                    "Reading the X-55..."
                });
            } else if self.original.is_some() {
                ui.colored_label(
                    AQUA,
                    if cfg!(windows) && self.status.is_none() {
                        "WinUSB ready"
                    } else {
                        "Device values loaded"
                    },
                );
            }
        });
        ui.add_space(10.);
        if let Some(msg) = &self.notice {
            ui.colored_label(GOLD, msg);
        }
        if self.busy() {
            return;
        }
        let (Some(original), Some(draft)) = (&self.original, &mut self.draft) else {
            ui.heading("Hardware response");
            ui.label("Read this axis to edit its response table.");
            return;
        };
        ui.separator();
        ui.add_space(8.);
        ui.heading("Hardware response");
        if let Some(msg) = &self.status {
            ui.colored_label(MUTED, msg);
        }
        ui.add_space(6.);
        ui.add_enabled_ui(!self.confirm, |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 205.).clamp(100., 485.);
            egui::Grid::new("driver-settings")
                .spacing([12., 16.])
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Curve");
                    ui.horizontal(|ui| {
                        for (value, label) in [("SCurve", "S curve"), ("JCurve", "J curve")] {
                            ui.selectable_value(&mut draft.curve, value.to_owned(), label);
                        }
                    });
                    ui.end_row();
                    for (label, value, min, max, step) in [
                        ("Dead zone", &mut draft.deadband, 0., 99.9, 0.1),
                        ("Curvature", &mut draft.curvature, -100., 100., 0.2),
                        ("Input saturation", &mut draft.x_saturation, 0.1, 100., 0.1),
                        ("Output saturation", &mut draft.y_saturation, 0.1, 100., 0.1),
                    ] {
                        ui.label(label);
                        ui.visuals_mut().selection.bg_fill = AQUA;
                        if ui.add(
                            egui::Slider::new(value, min..=max)
                                .step_by(step)
                                .fixed_decimals(1)
                                .suffix("%")
                                .clamping(egui::SliderClamping::Edits),
                        ).changed() {
                            let units=if step==0.2 {5.} else {10.};
                            *value=(*value*units).round()/units;
                        }
                        ui.end_row();
                    }
                    ui.label("Hardware center").on_hover_text("Leave this unchanged unless you measured the physical center. Windows calibration is separate.");
                    ui.add(
                        egui::DragValue::new(&mut draft.center)
                            .range(0..=crate::MAX[source.index()] - 1),
                    );

                    ui.end_row();
                });
        });
        ui.add_space(10.);
        ui.small("Input saturation adjusts travel. Output saturation limits the range. Center 0 disables hardware recentering.");
        if self.plot.as_ref().is_none_or(|(old, _)| old != draft) {
            self.plot = Some((
                draft.clone(),
                CurvePlan::for_upload(source, draft).map(|p| p.preview()),
            ));
        }
        let preview = &self.plot.as_ref().unwrap().1;
        match preview {
            Ok(samples) => draw_curve(ui, samples),
            Err(e) => {
                ui.colored_label(GOLD, e);
            }
        }
        let changed = draft != original;
        let valid = preview.is_ok();
        #[cfg(windows)]
        if let Some(target) = &self.target {
            if self.confirm {
                ui.colored_label(
                    GOLD,
                    format!(
                        "Apply to {} for all games? Keep the controller connected.",
                        source.label()
                    ),
                );
                ui.small("Rhino backs up this axis first. No EEPROM save is sent. Closing Rhino does not undo changes.");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Cancel").clicked() {
                        self.confirm = false;
                    }
                    if ui
                        .add_enabled(
                            valid && changed,
                            egui::Button::new(egui::RichText::new("Confirm apply").color(GOLD)),
                        )
                        .clicked()
                    {
                        let data = draft.clone();
                        let target = target.clone();
                        self.confirm = false;
                        self.writing = true;
                        self.notice = None;
                        self.pending = Some(std::thread::spawn(move || {
                            let (loaded, path) = target.apply(&data)?;
                            Ok(Reply {
                                settings: loaded.settings,
                                target: loaded.target,
                                backup: Some(path),
                            })
                        }));
                    }
                });
                return;
            }
            ui.horizontal_wrapped(|ui| {
                let apply =
                    egui::Button::new(egui::RichText::new(" Apply to device… ").color(AQUA));
                if ui.add_enabled(valid && changed, apply).clicked() {
                    self.confirm = true;
                }
                let load = ui.button("Load last backup");
                if load
                    .on_hover_text("Load the last backup as a draft. Review and apply to restore.")
                    .clicked()
                {
                    self.notice = Some(match target.previous() {
                        Ok(data) => {
                            *draft = data;
                            "Backup loaded as a draft. Review and apply to restore.".into()
                        }
                        Err(e) => e,
                    });
                }
                if changed {
                    ui.colored_label(GOLD, "Unsaved edits");
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(draft != original, egui::Button::new("Undo edits"))
                .clicked()
            {
                *draft = original.clone();
                self.notice = None;
            }
            if ui
                .add_enabled(valid, egui::Button::new("Export response table"))
                .clicked()
            {
                self.notice =
                    Some(export(source, draft).unwrap_or_else(|e| format!("Export failed. {e}")));
            }
        });
    }
}

fn draw_curve(ui: &mut egui::Ui, samples: &[f32; 129]) {
    let (response, painter) =
        ui.allocate_painter(egui::vec2(ui.available_width(), 96.), egui::Sense::hover());
    let rect = response.rect.shrink(5.);
    painter.rect_filled(response.rect, 5, ui.visuals().extreme_bg_color);
    let point = |x: f32, y: f32| {
        egui::pos2(
            rect.left() + rect.width() * x,
            rect.bottom() - rect.height() * y,
        )
    };
    for p in [0.25, 0.5, 0.75] {
        painter.line_segment([point(p, 0.), point(p, 1.)], (1., crate::theme::EDGE));
        painter.line_segment([point(0., p), point(1., p)], (1., crate::theme::EDGE));
    }
    painter.line_segment([point(0., 0.), point(1., 1.)], (1., MUTED));
    let points = samples
        .iter()
        .enumerate()
        .map(|(i, y)| point(i as f32 / 128., *y))
        .collect();
    painter.add(egui::Shape::line(points, (2., AQUA)));
    response.on_hover_text("Input travel runs left to right. The turquoise line shows the draft hardware output. Grey shows linear response.");
}

fn export(source: AxisSource, draft: &Settings) -> Result<String, String> {
    use std::{
        fs,
        io::Write,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    let axis = native::x55::Axis::new(source)?;
    let bytes = axis.table(draft)?;
    let json = serde_json::to_vec_pretty(draft).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let root =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Missing local application folder")?)
            .join("Rhino")
            .join("Tables");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let folder = root.join(format!("{}-{stamp}", source.name()));
    fs::create_dir(&folder).map_err(|e| e.to_string())?;
    for (ext, data) in [("json", &json), ("bin", &bytes)] {
        fs::File::create_new(folder.join(format!("{}.{ext}", source.name())))
            .and_then(|mut f| f.write_all(data))
            .map_err(|e| e.to_string())?;
    }
    Ok(format!(
        "Exported {} bytes and settings to {}",
        bytes.len(),
        folder.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded() -> Panel {
        let settings = Settings {
            curve: "SCurve".into(),
            center: 32767,
            curvature: -12.4,
            deadband: 2.3,
            x_saturation: 98.,
            y_saturation: 99.2,
        };
        Panel {
            original: Some(settings.clone()),
            draft: Some(settings),
            ..Panel::default()
        }
    }

    #[test]
    fn rendering_preserves_device_values_and_does_not_start_a_write() {
        let mut panel = loaded();
        let before = panel.original.clone();
        egui::Context::default()
            .run_ui(Default::default(), |ui| {
                panel.show(ui, AxisSource::StickX, true);
            })
            .textures_delta
            .clear();
        assert_eq!(panel.draft, before);
        assert!(!panel.confirm && !panel.busy());
    }

    #[test]
    fn disconnect_drops_pending_confirmation_and_forces_fresh_read() {
        let mut panel = loaded();
        panel.confirm = true;
        egui::Context::default()
            .run_ui(Default::default(), |ui| {
                panel.show(ui, AxisSource::StickX, false);
            })
            .textures_delta
            .clear();
        assert!(panel.original.is_none() && panel.draft.is_none());
        assert!(!panel.confirm && !panel.busy());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "read-only GUI check requiring a physical X-55 stick with Rhino WinUSB"]
    fn physical_stick_edit_and_review_do_not_write() {
        let reply = inspect(AxisSource::StickX).unwrap();
        let mut draft = reply.settings.clone();
        draft.deadband = 6.;
        draft.curvature = -12.4;
        draft.x_saturation = 95.;
        draft.y_saturation = 90.;
        let mut panel = Panel {
            original: Some(reply.settings.clone()),
            target: Some(reply.target.unwrap()),
            draft: Some(draft.clone()),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        for confirm in [false, true] {
            panel.confirm = confirm;
            ctx.run_ui(Default::default(), |ui| {
                panel.show(ui, AxisSource::StickX, true);
            })
            .textures_delta
            .clear();
            assert!(!panel.writing() && !panel.busy());
            assert_eq!(panel.draft.as_ref(), Some(&draft));
            assert!(panel.plot.as_ref().unwrap().1.is_ok());
        }
        assert_eq!(
            rhino_input::curve::read(AxisSource::StickX).unwrap(),
            reply.settings
        );
    }
}
