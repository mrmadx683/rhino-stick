//! Read before editing. Never infer a device curve from a local profile.
use crate::{AQUA, GOLD, MUTED};
use eframe::egui::{self, RichText};
use rhino_core::{
    native::{self, Settings},
    AxisSource,
};

enum Reply {
    Read(Settings),
    Applied,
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

    fn read(&mut self, source: AxisSource) {
        self.confirm = false;
        self.notice = None;
        self.pending = Some(std::thread::spawn(move || {
            native::read_settings(source).map(Reply::Read)
        }));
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
            let applied = matches!(reply, Ok(Reply::Applied));
            self.notice = match reply {
                Ok(Reply::Read(data)) => {
                    self.original = Some(data.clone());
                    self.draft = Some(data);
                    measurement.map(|(i,band)|{
                        let draft=self.draft.as_mut().unwrap();
                        match band.suggest(i,draft){
                            Ok(value)=>{
                                let old=draft.deadband;
                                draft.deadband=value;
                                format!("Suggested dead band   {old:.1}% to {value:.1}%. Review before applying, then measure again.")
                            }
                            Err(message)=>message.to_owned(),
                        }
                    })
                }
                Ok(Reply::Applied) => {
                    Some("Settings applied. Read again to inspect the saved values.".into())
                }
                Err(e) => Some(e),
            };
            return applied;
        }
        false
    }

    pub fn show(&mut self, ui: &mut egui::Ui, source: AxisSource, present: bool) {
        if matches!(source, AxisSource::NippleX | AxisSource::NippleY) {
            ui.label("The mini-stick supports live monitoring and local preview only.");
            return;
        }
        if !present {
            self.draft = None;
            self.original = None;
            self.confirm = false;
            ui.colored_label(GOLD, "Connect the controller to read its settings.");
            return;
        }
        if self.initial_read {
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
                ui.label("Waiting for the X-55…");
            } else if self.original.is_some() {
                ui.colored_label(AQUA, "Device values loaded");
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
            ui.label("Read this axis to edit its dead band, curvature and saturation. Changes take effect only after you confirm them.");
            return;
        };
        ui.separator();
        ui.add_space(8.);
        ui.heading("Hardware response");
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
                        ("Dead band", &mut draft.deadband, 0., 99.9, 0.1),
                        ("Curvature", &mut draft.curvature, -100., 100., 0.2),
                        ("X saturation", &mut draft.x_saturation, 0.1, 100., 0.1),
                        ("Y saturation", &mut draft.y_saturation, 0.1, 100., 0.1),
                    ] {
                        ui.label(label);
                        ui.visuals_mut().selection.bg_fill = AQUA;
                        ui.add(
                            egui::Slider::new(value, min..=max)
                                .step_by(step)
                                .fixed_decimals(1)
                                .suffix("%")
                                .clamping(egui::SliderClamping::Edits),
                        );
                        ui.end_row();
                    }
                    ui.label("Center");
                    ui.monospace(draft.center.to_string());
                    ui.end_row();
                });
        });
        ui.add_space(10.);
        ui.colored_label(MUTED,"X saturation limits input travel. Y saturation limits output. Center stays at the value read from the controller.");
        ui.add_space(10.);
        ui.separator();
        let valid = (draft.deadband * 10.).round() < (draft.x_saturation * 10.).round();
        if !valid {
            ui.colored_label(GOLD, "Set X saturation above the dead band.");
        }
        if self.confirm {
            ui.colored_label(GOLD,format!("Write the settings shown above to {}? This changes the physical controller for all games.",source.label()));
            ui.small(r"Previous settings are backed up in %LOCALAPPDATA%\Rhino\Backups.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    self.confirm = false;
                }
                if ui
                    .button(RichText::new("Confirm hardware write").color(GOLD))
                    .clicked()
                {
                    let data = draft.clone();
                    self.pending = Some(std::thread::spawn(move || {
                        native::apply_settings(source, &data).map(|_| Reply::Applied)
                    }));
                    self.confirm = false;
                }
            });
        } else {
            let changed = draft != original;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        valid && changed,
                        egui::Button::new(RichText::new(" Apply to device… ").color(AQUA)),
                    )
                    .clicked()
                {
                    self.confirm = true;
                }
                if ui
                    .add_enabled(changed, egui::Button::new("Undo edits"))
                    .clicked()
                {
                    *draft = original.clone();
                }
                if changed {
                    ui.colored_label(GOLD, "Pending changes");
                }
            });
        }
    }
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
}
