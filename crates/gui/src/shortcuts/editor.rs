use super::*;
use crate::{theme, AQUA, GOLD, MUTED};
use eframe::egui::{self, vec2, Color32, RichText};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Editor {
    path: PathBuf,
    table: Table,
    capture: Option<(usize, usize)>,
    reveal: bool,
    undo: Option<Table>,
    batch: bool,
    cells: std::collections::BTreeSet<(usize, usize)>,
    message: String,
    failed: bool,
    assigned_only: bool,
}

fn load(path: &Path) -> Result<Table, String> {
    let bytes = match fs::read(path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(vec![Default::default(); N])
        }
        Err(e) => return Err(e.to_string()),
    };
    let table: Table = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if table.len() != N || table.iter().flatten().flatten().any(|c| c.code().is_none()) {
        return Err("Unrecognized button or keyboard key".into());
    }
    Ok(table)
}

fn save(path: &Path, table: &Table) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(table).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(&tmp, bytes)
        .and_then(|_| fs::rename(tmp, path))
        .map_err(|e| e.to_string())
}

fn name(id: usize) -> String {
    match id {
        0..14 => format!("Stick {:02}    {}", id + 1, LABELS[id]),
        14..49 => format!("Throttle {:02}    {}", id - 13, LABELS[id]),
        _ => format!("Stick    {}", LABELS[id]),
    }
}

impl Editor {
    pub fn new(shared: &Shared) -> Self {
        let path = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Rhino")
            .join("shortcuts.json");
        let (table, message, failed) = match load(&path) {
            Ok(t) => (t, "Changes save automatically".to_owned(), false),
            Err(e) => (
                vec![Default::default(); N],
                format!(
                    "Could not load {}. Editing disabled to protect your file. {e}",
                    path.display()
                ),
                true,
            ),
        };
        shared.lock().unwrap().table = table.clone();
        Self {
            path,
            table,
            capture: None,
            reveal: false,
            undo: None,
            batch: false,
            cells: Default::default(),
            message,
            failed,
            assigned_only: false,
        }
    }

    pub fn selected(&self, id: usize) -> bool {
        self.capture.is_some_and(|(b, _)| b == id) || self.cells.iter().any(|&(b, _)| b == id)
    }
    pub fn assigned(&self, id: usize) -> bool {
        self.table[id].iter().any(Option::is_some)
    }
    pub fn select(&mut self, id: usize, mode: usize) {
        if self.failed {
            return;
        }
        if self.batch {
            if self.capture.is_some() {
                return;
            }
            self.cells.insert((id, mode));
        } else {
            self.capture = Some((id, mode));
        }
        self.reveal = true;
        if self.table[id].iter().all(Option::is_none) {
            self.assigned_only = false;
        }
    }

    fn change(&mut self, shared: &Shared, id: usize, m: usize, chord: Option<Chord>) {
        if self.failed {
            return;
        }
        self.capture = None;
        let mut next = self.table.clone();
        let label = chord.as_ref().map_or("Cleared".into(), Chord::label);
        let message = if self.batch {
            for &(b, mode) in &self.cells {
                next[b][mode] = chord.clone();
            }
            format!("{} cells   ·   {label}", self.cells.len())
        } else {
            next[id][m] = chord;
            format!("{}   /   M{}   ·   {label}", name(id), m + 1)
        };
        if self.commit(shared, next) {
            self.message = format!("Saved   ·   {message}");
            self.cancel_batch();
        }
    }

    fn cancel_batch(&mut self) {
        self.cells.clear();
        self.capture = None;
        self.batch = false;
        self.reveal = false;
    }

    fn commit(&mut self, shared: &Shared, next: Table) -> bool {
        if self.failed {
            return false;
        }
        if let Err(e) = save(&self.path, &next) {
            self.message = format!("Could not save assignment. {e}");
            self.cancel_batch();
            return false;
        }
        self.undo = Some(std::mem::replace(&mut self.table, next));
        shared.lock().unwrap().table = self.table.clone();
        true
    }

    fn toggle(&mut self, cell: (usize, usize)) {
        self.batch = true;
        self.capture = None;
        if !self.cells.insert(cell) {
            self.cells.remove(&cell);
        }
    }

    pub fn leave(&mut self, shared: &Shared) {
        self.cancel_batch();
        shared.lock().unwrap().last_press = None;
    }

    fn listen(&mut self, ui: &mut egui::Ui, shared: &Shared) {
        if self.batch && self.capture.is_none() {
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                self.cancel_batch();
            } else if ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) {
                if let Some(&(id, m)) = self.cells.first() {
                    self.change(shared, id, m, None);
                }
            }
            return;
        }
        let Some((id, m)) = self.capture else { return };
        let pressed = ui.input(|input| {
            input.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                egui::Event::Copy => Some((Key::C, input.modifiers)),
                egui::Event::Cut => Some((Key::X, input.modifiers)),
                egui::Event::Paste(_) => Some((Key::V, input.modifiers)),
                _ => None,
            })
        });
        let Some((key, mods)) = pressed else { return };
        if key == Key::Escape {
            self.capture = None;
            return;
        }
        if key == Key::Backspace {
            self.change(shared, id, m, None);
            return;
        }
        let chord = Chord {
            key: key.name().into(),
            ctrl: mods.ctrl,
            alt: mods.alt,
            shift: mods.shift,
        };
        if chord.code().is_none() {
            self.cancel_batch();
            self.message = "Unsupported or reserved key. Try another shortcut.".into();
            return;
        }
        self.change(shared, id, m, Some(chord));
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        shared: &Shared,
        mode: Option<usize>,
        mut on_enable: impl FnMut(),
    ) {
        let focused = ui.input(|i| i.focused);
        let (pressed, mut enabled, target, error) = {
            let mut state = shared.lock().unwrap();
            (
                state.last_press.take(),
                state.enabled,
                state.target,
                state.error.take(),
            )
        };
        if !focused {
            self.capture = None;
        } else if let Some((id, pressed_mode)) = pressed {
            self.select(id, pressed_mode.or(mode).unwrap_or(0));
        }
        if let Some(e) = error {
            self.message = e;
        }
        if focused {
            self.listen(ui, shared);
        }
        let assigned = self.table.iter().flatten().flatten().count();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Button shortcuts").size(24.).strong());
            egui::Frame::new()
                .fill(theme::TILE)
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.colored_label(AQUA, format!("{assigned} assigned"));
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if enabled {
                    "  Stop shortcuts  "
                } else {
                    "  Enable shortcuts  "
                };
                if ui
                    .add_enabled(
                        enabled || assigned > 0,
                        if enabled {
                            egui::Button::new(RichText::new(label).strong().color(GOLD))
                                .min_size(vec2(0., 34.))
                        } else {
                            theme::primary(label)
                        },
                    )
                    .clicked()
                {
                    enabled = !enabled;
                    if enabled { on_enable(); }
                    let mut state = shared.lock().unwrap();
                    state.enabled = enabled;
                    state.target = None;
                    self.capture = None;
                }
                let mut state=shared.lock().unwrap();
                ui.add_enabled(!enabled,egui::Checkbox::new(&mut state.tap_only,"Tap only"))
                    .on_hover_text("Send an 80 ms tap per press, even if the switch stays on. Turn off for actions that require holding a key.");
            });
        });
        ui.add_space(4.);
        if enabled && mode.is_none() {
            ui.colored_label(
                GOLD,
                "Waiting for the mode dial. Move the throttle or turn the dial to sync.",
            );
        } else if enabled {
            ui.colored_label(GOLD,if target.is_some() {"Linked to one app. Output pauses elsewhere. Stop and enable again to switch games."}else{"Switch to your game. The first mapped press sends keys and links output to that app."});
        } else {
            ui.colored_label(
                MUTED,
                "Press a HOTAS button or click a cell, then type a shortcut.",
            );
        }
        ui.small("Games still receive physical buttons. Clear conflicting bindings in your game.");
        ui.add_space(7.);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!self.failed,egui::Button::new("Select multiple").selected(self.batch)).on_hover_text("Ctrl-click cells for quick selection. Click a row name to select all three modes.").clicked(){
                if self.batch {self.cancel_batch();} else {self.batch=true;self.capture=None;}
            }
            if ui.checkbox(&mut self.assigned_only, "Assigned only").changed() {
                self.cells.clear();self.capture=None;
            }
            ui.separator();
            if self.batch {
                ui.colored_label(AQUA,format!("{} selected",self.cells.len()));
                if self.capture.is_some(){
                    ui.colored_label(GOLD,"Press one shortcut for all…");
                }else if let Some(&(id,m))=self.cells.first(){
                    if ui.add(theme::primary("Bind key")).clicked(){self.capture=Some((id,m));}
                    if ui.button(RichText::new("Delete").color(GOLD)).clicked(){self.change(shared,id,m,None);}
                }else{
                    ui.label("Click a row to select all modes.");
                }
                if ui.button("Cancel").clicked(){self.cancel_batch();}
            } else if let Some((id, m)) = self.capture {
                ui.colored_label(
                    AQUA,
                    format!("{}    M{}    ·    Press keys…", name(id), m + 1),
                );
                if ui.button("Clear").clicked() {
                    self.change(shared, id, m, None);
                }
                if ui.button("Cancel").clicked() {
                    self.capture = None;
                }
            } else {
                ui.colored_label(
                    if self.failed || self.message.starts_with("Could") {
                        GOLD
                    } else {
                        MUTED
                    },
                    &self.message,
                );
                if self.undo.is_some() && ui.button("Undo").clicked()
                    && self.commit(shared,self.undo.clone().unwrap()) {
                        self.undo = None;
                        self.message="Last edit undone".into();
                }
            }
        });
        ui.add_space(6.);
        let width = ui.available_width() - 12.;
        let label_width = (width * 0.29).max(176.);
        let col = (width - label_width - 24.) / 3.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            let (r, _) = ui.allocate_exact_size(vec2(label_width, 30.), egui::Sense::hover());
            ui.painter().text(
                r.left_center() + vec2(8., 0.),
                egui::Align2::LEFT_CENTER,
                "PHYSICAL CONTROL",
                egui::FontId::monospace(12.),
                MUTED,
            );
            for m in 0..3 {
                let live = mode == Some(m);
                let (r, _) = ui.allocate_exact_size(vec2(col, 30.), egui::Sense::hover());
                if live {
                    ui.painter()
                        .rect_filled(r, 6, Color32::from_rgb(54, 44, 33));
                    ui.painter()
                        .circle_filled(r.center() - vec2(39., 0.), 3., GOLD);
                }
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    if live {
                        format!("  M{}   LIVE", m + 1)
                    } else {
                        format!("M{}", m + 1)
                    },
                    egui::FontId::monospace(13.),
                    if live { GOLD } else { MUTED },
                );
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("map-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for id in (0..14).chain(49..N).chain(14..45).chain([48]) {
                    if self.assigned_only && self.table[id].iter().all(Option::is_none) {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.;
                        let (r,row)=ui.allocate_exact_size(vec2(label_width,32.),egui::Sense::click());
                        let row=row.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let (tag,accent)=match id {
                            0..14=>(format!("S {:02}",id+1),AQUA),
                            14..49=>(format!("T {:02}",id-13),Color32::from_rgb(156,191,255)),
                            _=>("POV".to_owned(),AQUA)
                        };
                        if row.hovered() || self.selected(id) {ui.painter().rect_filled(r,6,theme::TILE);}
                        let chip=egui::Rect::from_center_size(r.left_center()+vec2(28.,0.),vec2(49.,23.));
                        ui.painter().rect_filled(chip,5,accent.gamma_multiply(0.115));
                        ui.painter().text(chip.center(),egui::Align2::CENTER_CENTER,tag,egui::FontId::monospace(12.),accent);
                        ui.painter().text(r.left_center()+vec2(65.,0.),egui::Align2::LEFT_CENTER,LABELS[id],egui::FontId::proportional(14.),theme::TEXT);
                        if row.clicked() {
                            row.surrender_focus();
                            if self.batch {
                                self.capture=None;
                                let remove=(0..3).all(|m|self.cells.contains(&(id,m)));
                                for m in 0..3 {
                                    if remove {self.cells.remove(&(id,m));} else {self.cells.insert((id,m));}
                                }
                            }else{self.select(id, mode.unwrap_or(0));}
                        }
                        for m in 0..3 {
                            let selected=self.cells.contains(&(id,m));
                            let active = self.capture == Some((id, m)) || (selected && self.capture.is_some());
                            let chord = self.table[id][m].as_ref();
                            let (rect,response)=ui.allocate_exact_size(vec2(col,32.),egui::Sense::click());
                            let response=response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Click to record  •  Ctrl-click to select  •  Right-click to clear");
                            let highlight=selected||active;
                            let bg=if highlight {theme::SELECTED} else if response.hovered(){theme::EDGE}
                                else if chord.is_some() && mode==Some(m){Color32::from_rgb(50,43,34)}
                                else if chord.is_some(){theme::TILE}
                                else if mode==Some(m){Color32::from_rgb(28,38,50)}else{theme::PANEL};
                            ui.painter().rect_filled(rect,6,bg);
                            if highlight||response.hovered() {
                                ui.painter().rect_stroke(rect,6,(1.,AQUA),egui::StrokeKind::Inside);
                            }
                            let label=if active {"Press keys…".to_owned()}else if let Some(chord)=chord {chord.label()}
                                else if response.hovered(){"+ Bind".into()}else{"—".into()};
                            let fg=if highlight||response.hovered(){AQUA}
                                else if chord.is_some() && mode==Some(m){GOLD}
                                else if chord.is_some(){AQUA}else{Color32::from_rgb(99,122,146)};
                            ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).text(rect.center(),egui::Align2::CENTER_CENTER,label,egui::FontId::proportional(14.),fg);
                            if (active || selected) && self.reveal {
                                response.scroll_to_me(Some(egui::Align::Center));
                                self.reveal = false;
                            }
                            if response.clicked() && !self.failed {
                                response.surrender_focus();
                                if self.batch || ui.input(|i|i.modifiers.ctrl){
                                    self.toggle((id,m));
                                }else{self.capture = Some((id, m));}
                            }
                            if !self.batch && response.secondary_clicked() && self.table[id][m].is_some() {
                                self.change(shared, id, m, None);
                            }
                        }
                    });
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_bind_delete_and_undo_are_single_edits() {
        let shared = Shared::default();
        let mut editor = Editor::new(&shared);
        let path = std::env::temp_dir().join(format!("rhino-batch-{}.json", std::process::id()));
        editor.path = path.clone();
        editor.failed = false;
        editor.table = vec![Default::default(); N];
        let key = Chord {
            key: "G".into(),
            ctrl: true,
            alt: false,
            shift: false,
        };
        editor.table[8][1] = Some(key.clone());
        editor.toggle((3, 0));
        editor.toggle((33, 2));
        editor.toggle((8, 1));
        editor.toggle((8, 1));
        editor.capture = Some((3, 0));
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: Key::G,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        });
        let ctx = egui::Context::default();
        ctx.run_ui(raw, |ui| editor.show(ui, &shared, Some(0), || {}))
            .textures_delta
            .clear();
        let bound = load(&path).unwrap();
        assert_eq!(bound[3][0], Some(key.clone()));
        assert_eq!(bound[33][2], Some(key.clone()));
        assert_eq!(bound.iter().flatten().flatten().count(), 3);
        editor.toggle((3, 0));
        editor.toggle((33, 2));
        editor.change(&shared, 3, 0, None);
        let saved = load(&path).unwrap();
        assert_eq!(saved[8][1], Some(key));
        assert_eq!(saved.iter().flatten().flatten().count(), 1);
        assert!(editor.commit(&shared, editor.undo.clone().unwrap()));
        assert_eq!(load(&path).unwrap(), bound);
        assert_eq!(shared.lock().unwrap().table, bound);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn physical_press_then_one_chord_saves_only_that_mode() {
        let path = std::env::temp_dir().join(format!("rhino-keys-{}.json", std::process::id()));
        let shared = Shared::default();
        let mut editor = Editor {
            path: path.clone(),
            table: vec![Default::default(); N],
            capture: None,
            reveal: false,
            undo: None,
            batch: false,
            cells: Default::default(),
            message: String::new(),
            failed: false,
            assigned_only: false,
        };
        let ctx = egui::Context::default();
        shared.lock().unwrap().last_press = Some((33, Some(2)));
        ctx.run_ui(Default::default(), |ui| {
            editor.show(ui, &shared, Some(2), || {})
        })
        .textures_delta
        .clear();
        assert_eq!(editor.capture, Some((33, 2)));
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: Key::G,
            physical_key: Some(Key::G),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        });
        ctx.run_ui(raw, |ui| editor.show(ui, &shared, Some(2), || {}))
            .textures_delta
            .clear();
        let table = load(&path).unwrap();
        assert_eq!(table[33][2].as_ref().unwrap().label(), "Ctrl + G");
        assert_eq!(table.iter().flatten().flatten().count(), 1);
        assert!(!shared.lock().unwrap().enabled);
        editor.change(&shared, 33, 2, None);
        assert!(load(&path).unwrap()[33][2].is_none());
        fs::remove_file(path).unwrap();
    }
}
