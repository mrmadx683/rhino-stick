//! Current-user DirectInput calibration is separate from device curves and local previews.
mod directinput;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize, Default)]
enum Controller {
    #[default]
    Stick,
    Throttle,
}
impl Controller {
    fn pid(self) -> u16 {
        match self {
            Self::Stick => rhino_input::PID_STICK,
            Self::Throttle => rhino_input::PID_THROTTLE,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Stick => "stick",
            Self::Throttle => "throttle",
        }
    }
}

mod backup;
mod registry;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    controller: Controller,
    guid: [u8; 16],
    axes: [Option<[u32; 3]>; 8],
}
impl State {
    fn defaults(controller: Controller, guid: [u8; 16]) -> Self {
        Self {
            controller,
            guid,
            axes: [None; 8],
        }
    }
    fn validate(&self) -> Result<(), String> {
        if self.guid == [0; 16] {
            return Err("Missing controller identity.".into());
        }
        for (index, v) in self.axes.iter().enumerate() {
            let Some([min, center, max]) = *v else {
                continue;
            };
            let limit = match (self.controller, index) {
                (Controller::Stick, 0 | 1) => 65535,
                (Controller::Stick, 5) => 4095,
                (Controller::Throttle, 0 | 1) => 1023,
                (Controller::Throttle, 2..=5) => 255,
                (Controller::Throttle, 6 | 7) => 15,
                _ => return Err("Unexpected axis in calibration.".into()),
            };
            if !(min < center && center < max && max <= limit) {
                return Err("Unrecognized calibration range. Changes are disabled.".into());
            }
        }
        Ok(())
    }
    fn count(&self) -> usize {
        self.axes.iter().flatten().count()
    }
}

use crate::{AQUA, GOLD, MUTED};
use backup::Backup;
use eframe::egui;
use std::thread::JoinHandle;

struct View {
    current: State,
    backups: Vec<Backup>,
    skipped: usize,
}

impl View {
    fn scan(controller: Controller) -> Result<Self, String> {
        let current = registry::read(controller)?;
        let (backups, skipped) = backup::list(&backup::folder(&current)?, &current)?;
        Ok(Self {
            current,
            backups,
            skipped,
        })
    }
}

#[derive(Clone)]
enum Action {
    Reset,
    Restore(Backup),
}
impl Action {
    fn run(self, before: &State) -> Result<String, String> {
        if registry::read(before.controller)? != *before {
            return Err(
                "Calibration changed. Review the refreshed values before trying again.".into(),
            );
        }
        let source = match &self {
            Self::Reset => None,
            Self::Restore(item) => Some(item),
        };
        backup::apply(&backup::folder(before)?, before, source, registry::change)
    }
}

struct Reply {
    view: Result<View, String>,
    outcome: Option<Result<String, String>>,
}

#[derive(Default)]
pub struct Panel {
    open: bool,
    controller: Controller,
    view: Option<View>,
    outcome: Option<Result<String, String>>,
    selected: usize,
    confirm: Option<Action>,
    worker: Option<JoinHandle<Reply>>,
    writing: bool,
}

impl Drop for Panel {
    fn drop(&mut self) {
        if self.writing {
            if let Some(job) = self.worker.take() {
                let _ = job.join();
            }
        }
    }
}

impl Panel {
    pub fn open(&mut self, stick: bool) {
        if self.worker.is_some() {
            return;
        }
        self.open = true;
        self.controller = if stick {
            Controller::Stick
        } else {
            Controller::Throttle
        };
        self.start(None);
    }

    fn start(&mut self, change: Option<(State, Action)>) {
        let controller = self.controller;
        self.view = None;
        self.outcome = None;
        self.confirm = None;
        self.selected = 0;
        self.writing = change.is_some();
        self.worker = Some(std::thread::spawn(move || {
            let outcome = change.map(|(before, action)| action.run(&before));
            Reply {
                view: View::scan(controller),
                outcome,
            }
        }));
    }

    fn poll(&mut self) {
        if self.worker.as_ref().is_some_and(|j| j.is_finished()) {
            self.writing = false;
            match self.worker.take().unwrap().join() {
                Ok(Reply { view, outcome }) => {
                    self.outcome = outcome;
                    match view {
                        Ok(v) => {
                            self.selected = v
                                .backups
                                .iter()
                                .position(|b| b.state != v.current)
                                .unwrap_or(0);
                            self.view = Some(v);
                        }
                        Err(e) => {
                            let msg = match self.outcome.take() {
                                None => e,
                                Some(Ok(s) | Err(s)) => format!("{s} {e}"),
                            };
                            self.outcome = Some(Err(msg));
                        }
                    }
                }
                Err(_) => {
                    self.outcome = Some(Err("Windows check interrupted. Check again.".into()))
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.poll();
        if !self.open {
            return;
        }
        if self.writing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let dialog = egui::Modal::new(egui::Id::unique("windows-calibration"))
            .show(ctx, |ui| self.dialog(ui));
        if dialog.should_close() && !self.writing {
            self.open = false;
        }
    }
    fn dialog(&mut self, ui: &mut egui::Ui) {
        ui.set_width(500.);
        ui.heading("Windows calibration");
        ui.label(
            "Windows can adjust the values games receive after the X-55 processes its curves.",
        );
        ui.add_space(8.);
        let busy = self.worker.is_some();
        ui.add_enabled_ui(!busy && self.confirm.is_none(), |ui| {
            ui.horizontal(|ui| {
                for (c, name) in [
                    (Controller::Stick, "Stick"),
                    (Controller::Throttle, "Throttle"),
                ] {
                    if ui.selectable_label(self.controller == c, name).clicked()
                        && self.controller != c
                    {
                        self.open(c == Controller::Stick);
                    }
                }
                if ui.button("Check again").clicked() && self.worker.is_none() {
                    self.start(None);
                }
            });
        });
        ui.separator();
        if let Some(outcome) = &self.outcome {
            match outcome {
                Ok(msg) => ui.colored_label(AQUA, msg),
                Err(msg) => ui.colored_label(GOLD, msg),
            };
        }
        if self.worker.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if self.writing {
                    "Backing up and verifying changes…"
                } else {
                    "Checking this controller…"
                });
            });
        } else if let Some(view) = self.view.as_ref() {
            let mut apply = None;
            egui::ScrollArea::vertical()
                .max_height((ui.ctx().content_rect().height() - 255.).max(150.))
                .show(ui, |ui| {
                    apply = view.controls(ui, &mut self.selected, &mut self.confirm);
                });
            if let Some(change) = apply {
                self.start(Some((view.current.clone(), change)));
            }
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.writing, egui::Button::new("Close"))
                .clicked()
            {
                self.open = false;
            }
            ui.colored_label(MUTED, "Hardware curves and Rhino profiles stay unchanged.");
        });
    }
}

impl View {
    fn controls(
        &self,
        ui: &mut egui::Ui,
        selected: &mut usize,
        confirm: &mut Option<Action>,
    ) -> Option<Action> {
        let mut apply = None;
        let current = &self.current;
        let name = current.controller.label();
        let count = current.count();
        if count == 0 {
            ui.colored_label(AQUA, format!("Windows defaults active for the {name}."));
        } else {
            ui.strong(format!("Saved Windows calibration on {count} axes"));
            ui.small("Saved values can be intentional. Reset only if Windows input looks wrong.");
        }
        if let Some(action) = confirm.as_ref() {
            let (verb, desired) = match action {
                Action::Reset => ("Reset", State::defaults(current.controller, current.guid)),
                Action::Restore(item) => ("Restore", item.state.clone()),
            };
            ui.add_space(6.);
            ui.colored_label(
                GOLD,
                format!("{verb} Windows calibration for the {name} only?"),
            );
            compare(ui, current, &desired);
            ui.label("Close games first. Rhino will save and verify the current settings before making the change.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    *confirm = None;
                }
                if ui
                    .button(format!("Confirm {}", verb.to_lowercase()))
                    .clicked()
                {
                    apply = confirm.take();
                }
            });
        } else {
            if count > 0 {
                compare(ui, current, current);
                if ui.button("Reset to Windows defaults…").clicked() {
                    *confirm = Some(Action::Reset);
                }
            }
            ui.add_space(8.);
            ui.separator();
            ui.strong("Calibration backups");
            if self.skipped > 0 {
                ui.colored_label(
                    GOLD,
                    format!("Skipped {} invalid or unrelated backups.", self.skipped),
                );
            }
            if self.backups.is_empty() {
                ui.colored_label(MUTED, "No saved backups for this controller yet.");
            } else {
                egui::ComboBox::from_id_salt("saved-calibration")
                    .selected_text(self.backups[*selected].label())
                    .width(335.)
                    .show_ui(ui, |ui| {
                        for (i, b) in self.backups.iter().enumerate() {
                            ui.selectable_value(selected, i, b.label());
                        }
                    });
                let b = &self.backups[*selected];
                if &b.state == current {
                    ui.small("Matches the current calibration.");
                } else if ui.button("Restore backup…").clicked() {
                    *confirm = Some(Action::Restore(b.clone()));
                }
            }
            ui.small("Rhino saves and verifies a backup before every reset or restore.");
            ui.small(r"%LOCALAPPDATA%\Rhino\WindowsCalibration");
        }

        apply
    }
}

fn compare(ui: &mut egui::Ui, before: &State, after: &State) {
    let labels = match before.controller {
        Controller::Stick => ["X", "Y", "", "", "", "Twist", "", ""],
        Controller::Throttle => ["X", "Y", "Z", "Rx", "Ry", "Rz", "Slider 1", "Slider 2"],
    };
    let triple = |value: Option<[u32; 3]>| match value {
        Some([lo, mid, hi]) => format!("{lo} / {mid} / {hi}"),
        None => "Default".into(),
    };
    ui.add_space(6.);
    egui::Grid::new("calibration-values")
        .striped(true)
        .spacing([14., 5.])
        .show(ui, |ui| {
            ui.strong("Axis");
            ui.strong("Min / Center / Max");
            if before != after {
                ui.strong("After change");
            }
            ui.end_row();
            for (i, label) in labels.iter().enumerate() {
                if before.axes[i].is_none() && after.axes[i].is_none() {
                    continue;
                }
                ui.label(*label);
                ui.monospace(triple(before.axes[i]));
                if before != after {
                    ui.colored_label(AQUA, triple(after.axes[i]));
                }
                ui.end_row();
            }
        });
    ui.add_space(8.);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opening_and_reviewing_reset_do_not_start_writes() {
        let mut current = State::defaults(Controller::Stick, [1; 16]);
        current.axes[0] = Some([0, 31198, 65535]);
        let mut panel = Panel::default();
        panel.open = true;
        panel.view = Some(View {
            current: current.clone(),
            backups: vec![],
            skipped: 0,
        });
        let ctx = egui::Context::default();
        for confirm in [None, Some(Action::Reset)] {
            panel.confirm = confirm;
            ctx.run_ui(Default::default(), |ui| panel.show(ui.ctx()))
                .textures_delta
                .clear();
            assert!(panel.worker.is_none() && !panel.writing);
            assert_eq!(panel.view.as_ref().unwrap().current, current);
        }
    }

    #[test]
    #[ignore = "requires both connected X-55 game controllers"]
    fn connected_calibration() {
        for c in [Controller::Stick, Controller::Throttle] {
            let live = registry::read(c).unwrap();
            let dir = backup::folder(&live).unwrap();
            let (available, skipped) = backup::list(&dir, &live).unwrap();
            println!(
                "{c:?} overrides {}, available backups {}, skipped {skipped}",
                live.count(),
                available.len()
            );
            let mut panel = Panel::default();
            panel.open = true;
            panel.controller = c;
            panel.view = Some(View::scan(c).unwrap());
            let ctx = egui::Context::default();
            ctx.run_ui(Default::default(), |ui| panel.show(ui.ctx()))
                .textures_delta
                .clear();
            for b in available {
                panel.confirm = Some(Action::Restore(b.clone()));
                ctx.run_ui(Default::default(), |ui| panel.show(ui.ctx()))
                    .textures_delta
                    .clear();
                assert!(panel.worker.is_none() && !panel.writing);
                println!("{} X {:?}", b.label(), b.state.axes[0]);
            }
            assert_eq!(registry::read(c).unwrap(), live);
        }
    }
}
