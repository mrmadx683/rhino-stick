use crate::{AQUA, GOLD, MUTED};
use eframe::egui::{self, vec2, RichText};
use rhino_input::{lighting::brightness, DeviceKind};
use std::{fs, path::PathBuf, thread::JoinHandle};

const KINDS: [DeviceKind; 2] = [DeviceKind::Stick, DeviceKind::Throttle];
const NAMES: [&str; 2] = ["Stick", "Throttle"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_loaded_panel_does_not_change_brightness() {
        let mut panel = Panel::new();
        for (lamp, v) in panel.lamps.iter_mut().zip([15, 20]) {
            lamp.present = true;
            lamp.actual = Some(v);
            lamp.slider = v;
        }
        egui::Context::default()
            .run_ui(Default::default(), |ui| panel.show(ui))
            .textures_delta
            .clear();
        assert!(panel.lamps.iter().all(Lamp::ready));
        assert_eq!(panel.lamps.map(|lamp| lamp.slider), [15, 20]);
    }

    #[test]
    fn verified_change_preserves_disconnected_peer() {
        let mut panel = Panel::new();
        panel.path = Some(std::env::temp_dir().join(format!("rhino-auto-{}.json",std::process::id())));
        panel.saved = [Some(75), Some(25)];
        let lamp = &mut panel.lamps[1];
        lamp.present = true;
        lamp.user_change = true;
        lamp.actual = Some(0);
        panel.poll([false,true],false);
        assert_eq!(panel.saved,[Some(75),Some(0)]);
        fs::remove_file(panel.path.unwrap()).unwrap();
    }

    #[test]
    fn remember_and_forget_only_update_local_settings() {
        let path = std::env::temp_dir().join(format!("rhino-lights-{}.json", std::process::id()));
        let mut panel = Panel::new();
        panel.path = Some(path.clone());
        panel.remember([Some(0), Some(85)]).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "[0,85]");
        panel.remember([None, None]).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "[null,null]");
        assert!(panel.lamps.iter().all(|l| l.job.is_none()));
        fs::remove_file(path).unwrap();
    }
}

#[derive(Default)]
struct Lamp {
    present: bool,
    actual: Option<u8>,
    slider: u8,
    error: Option<String>,
    user_change: bool,
    job: Option<JoinHandle<Result<u8, String>>>,
}

impl Lamp {
    fn start(&mut self, index: usize, value: Option<u8>) {
        if !self.present || self.job.is_some() {
            return;
        }
        self.error = None;
        let kind = KINDS[index];
        self.job = Some(std::thread::spawn(move || {
            let mut result = brightness(kind, value);
            if value.is_some() {
                for delay in [250, 750, 1500] {
                    if result.is_ok() { break; }
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    result = brightness(kind, value);
                }
            }
            result
        }));
    }

    fn poll(&mut self) {
        if self.job.as_ref().is_some_and(|h| h.is_finished()) {
            let job = self.job.take().unwrap();
            match job
                .join()
                .unwrap_or_else(|_| Err("LED worker stopped".into()))
            {
                Ok(value) => {
                    self.actual = Some(value);
                    self.slider = value;
                }
                Err(e) => {
                    self.error = Some(e);
                    self.actual = None;
                }
            }
        }
    }

    fn ready(&self) -> bool {
        self.present && self.actual.is_some() && self.job.is_none()
    }
}

pub struct Panel {
    lamps: [Lamp; 2],
    visible: bool,
    linked: bool,
    saved: [Option<u8>; 2],
    path: Option<PathBuf>,
    notice: Option<String>,
}

impl Panel {
    pub fn new() -> Self {
        let path = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("Rhino").join(if cfg!(feature="standalone") {
                "standalone-lighting.json"
            } else {
                "lighting.json"
            }));
        let saved = path
            .as_ref()
            .and_then(|p| fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<[Option<u8>; 2]>(&bytes).ok())
            .filter(|v| v.iter().flatten().all(|&n| n <= 100))
            .unwrap_or_default();
        Self {
            lamps: Default::default(),
            visible: false,
            linked: false,
            saved,
            path,
            notice: None,
        }
    }

    pub fn poll(&mut self, present: [bool; 2], visible: bool) {
        let mut levels = self.saved;
        for (index, lamp) in self.lamps.iter_mut().enumerate() {
            lamp.poll();
            if lamp.job.is_none() && std::mem::take(&mut lamp.user_change) {
                levels[index] = lamp.actual.or(levels[index]);
            }
            if lamp.present != present[index] {
                *lamp = Lamp {
                    present: present[index],
                    ..Lamp::default()
                };
                if visible || levels[index].is_some() {
                    lamp.start(index, levels[index]);
                }
            } else if visible && !self.visible {
                lamp.start(index, None);
            }
        }
        if levels != self.saved {
            self.notice = self.remember(levels).err();
        }
        self.visible = visible;
    }

    fn remember(&mut self, levels: [Option<u8>; 2]) -> Result<(), String> {
        let path = self
            .path
            .as_ref()
            .ok_or("Missing local application folder")?;
        let bytes = serde_json::to_vec(&levels).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::create_dir_all(path.parent().unwrap())
            .and_then(|_| fs::write(&tmp, bytes))
            .and_then(|_| fs::rename(&tmp, path))
            .map_err(|e| e.to_string())?;
        self.saved = levels;
        Ok(())
    }

    fn change(&mut self, index: usize, value: u8) {
        for (i, lamp) in self.lamps.iter_mut().enumerate() {
            if (self.linked || index == i) && lamp.ready() && lamp.actual != Some(value) {
                lamp.slider = value;
                lamp.user_change = true;
                lamp.start(i, Some(value));
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let busy = self.lamps.iter().any(|l| l.job.is_some());
        let both = self.lamps.iter().all(Lamp::ready);
        let any = self.lamps.iter().any(Lamp::ready);
        ui.horizontal(|ui| {
            ui.label(RichText::new("LED brightness").strong().size(24.));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!busy, egui::Button::new("  Refresh  "))
                    .clicked()
                {
                    for (i, lamp) in self.lamps.iter_mut().enumerate() {
                        lamp.start(i, None);
                    }
                }
                ui.add_enabled(
                    both,
                    egui::Checkbox::new(&mut self.linked, "Adjust together"),
                );
            });
        });
        ui.colored_label(MUTED,"Release a slider or select a preset to change the lights. Rhino checks each controller’s response.");
        ui.add_space(12.);
        let mut action = None;
        for (i, lamp) in self.lamps.iter_mut().enumerate() {
            egui::Frame::new()
                .fill(crate::theme::PANEL)
                .stroke((1., crate::theme::EDGE))
                .corner_radius(9)
                .inner_margin(18)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(NAMES[i]).strong().size(19.));
                        if !lamp.present {
                            ui.colored_label(MUTED, "Offline");
                        } else if lamp.job.is_some() {
                            ui.spinner();
                            ui.label("Checking…");
                        } else if let Some(v) = lamp.actual {
                            ui.colored_label(MUTED, format!("  /  {v}% on device"));
                        }
                        if let Some(e) = &lamp.error {
                            ui.colored_label(GOLD, e);
                        }
                    });
                    ui.add_space(8.);
                    ui.add_enabled_ui(lamp.ready() && (!self.linked || !busy), |ui| {
                        ui.horizontal(|ui| {
                            ui.visuals_mut().selection.bg_fill = AQUA;
                            ui.spacing_mut().slider_width = (ui.available_width() - 95.).max(140.);
                            let response = ui.add(
                                egui::Slider::new(&mut lamp.slider, 0..=100).show_value(false),
                            );
                            if response.drag_stopped()
                                || (response.changed() && !response.dragged())
                            {
                                action = Some((i, lamp.slider));
                            }
                            ui.label(
                                RichText::new(format!("{}%", lamp.slider))
                                    .size(21.)
                                    .monospace()
                                    .color(AQUA),
                            );
                        });
                        ui.add_space(7.);
                        ui.horizontal(|ui| {
                            for (v, label) in [
                                (0, "Off"),
                                (10, "10%"),
                                (25, "25%"),
                                (50, "50%"),
                                (75, "75%"),
                                (100, "Full"),
                            ] {
                                if ui
                                    .add_sized(
                                        vec2(66., 27.),
                                        egui::Button::new(label).selected(lamp.actual == Some(v)),
                                    )
                                    .clicked()
                                {
                                    action = Some((i, v));
                                }
                            }
                        });
                    });
                });
            ui.add_space(10.);
        }
        if let Some((i, v)) = action {
            self.change(i, v);
        }
        ui.add_space(4.);
        ui.heading("On connection");
        let levels = std::array::from_fn(|i| self.lamps[i].actual.or(self.saved[i]));
        let mut save = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    any && !busy && action.is_none(),
                    crate::theme::primary("Remember current levels"),
                )
                .clicked()
            {
                save = Some(levels);
            }
            if self.saved != [None, None] {
                let label = |v: Option<u8>| v.map_or("unchanged".into(), |n| format!("{n}%"));
                ui.colored_label(
                    AQUA,
                    format!(
                        "Stick {}   /   Throttle {}",
                        label(self.saved[0]),
                        label(self.saved[1])
                    ),
                );
                if ui.button("Forget").clicked() {
                    save = Some([None, None]);
                }
            }
        });
        if let Some(s) = save {
            self.notice = self.remember(s).err();
        }
        if let Some(e) = &self.notice {
            ui.colored_label(GOLD, format!("Could not save lighting settings. {e}"));
        }
        ui.colored_label(MUTED,"Each adjustment is saved after verification. Rhino restores each device at launch and on reconnect.");
    }
}
