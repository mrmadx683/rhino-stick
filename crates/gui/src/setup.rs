//! Windows game input is independent of the two optional configuration interfaces.
use crate::{
    runtime::Shared,
    theme::{AQUA, GOLD, MUTED},
    Snapshot,
};
use eframe::egui;

pub fn profile_path() -> String {
    if cfg!(feature = "standalone") {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            let dir = std::path::PathBuf::from(base).join("Rhino");
            if std::fs::create_dir_all(&dir).is_ok() {
                return dir.join("profiles.json").to_string_lossy().into_owned();
            }
        }
    }
    "profiles.json".to_owned()
}

fn status(connected: bool, synced: bool, problem: Option<u32>, checks: u64) -> String {
    match (connected, synced, problem, checks) {
        (true, true, ..) => "Receiving input".into(),
        (true, false, ..) => "Connected. Move a control to test.".into(),
        (_, _, _, 0) => "Looking for game input…".into(),
        (_, _, Some(52), _) => "Windows blocked a driver signature (52)".into(),
        (_, _, Some(22), _) => "Disabled in Device Manager (22)".into(),
        (_, _, Some(28), _) => "No driver selected (28)".into(),
        (_, _, Some(code), _) => format!("Windows reports problem {code}"),
        _ => "No open game input. Check USB and retry.".into(),
    }
}

#[cfg(windows)]
fn windows_panel(ui: &mut egui::Ui, label: &str, tool: &str, file: &str) {
    if ui.button(label).clicked() {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let system = std::path::PathBuf::from(root).join("System32");
            if std::process::Command::new(system.join(tool))
                .arg(system.join(file))
                .spawn()
                .is_err()
            {
                ui.ctx().data_mut(|d| {
                    d.insert_temp(
                        egui::Id::unique("panel-error"),
                        format!("Press Win + R and run {file}."),
                    )
                });
            }
        }
    }
}

pub fn show(ctx: &egui::Context, open: &mut bool, s: &Snapshot, shared: &Shared, #[cfg(windows)] win_cal:&mut crate::windows_calibration::Panel, #[cfg(windows)] drivers:&mut crate::drivers::Panel) {
    egui::Window::new("Set up your X-55")
        .open(open).collapsible(false).default_width(530.).resizable(false)
        .anchor(egui::Align2::CENTER_CENTER,egui::Vec2::ZERO)
        .vscroll(true).show(ctx,|ui|{
            #[cfg(windows)]
            if ui.button("Native driver setup").clicked(){drivers.open();}
            ui.label("Plug in the stick, throttle or both. Windows handles game input. No Saitek installer or virtual joystick is required.");
            ui.add_space(8.);
            for (i,name,id,connected,synced) in [
                (0,"Stick","2215",s.stick,s.stick_synced),
                (1,"Throttle","A215",s.throttle,s.throttle_synced)
            ]{
                ui.horizontal_wrapped(|ui|{
                    ui.strong(name);
                    ui.colored_label(if connected {AQUA} else {GOLD},status(connected,synced,s.driver_codes[i],s.driver_checks));
                });
                ui.monospace(format!("VID_0738&PID_{id}&MI_00"));
            }
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(s.calibration.is_none(),egui::Button::new("Check again")).clicked(){shared.reconnect();}
                #[cfg(windows)] {
                    if ui.button("Windows calibration").clicked(){win_cal.open(s.stick || !s.throttle);}
                    windows_panel(ui,"Game Controllers","control.exe","joy.cpl");
                    windows_panel(ui,"Device Manager","mmc.exe","devmgmt.msc");
                }
            });
            if let Some(msg)=ctx.data(|d|d.get_temp::<String>(egui::Id::unique("panel-error"))){ui.label(msg);}
            ui.separator();
            ui.strong("Test in Windows");
            ui.label("Open Game Controllers, select the X-55 and open Properties. Move a lever or press a button. Bind each physical controller in your game. Keep Rhino running for keyboard shortcuts.");
            if !s.stick || !s.throttle {
                ui.add_space(8.);
                ui.strong("Missing a controller?");
                ui.label("Try a direct USB port and close other controller tools. In Device Manager, check Properties → Details → Device instance path against the ID above.");
                ui.label("For a blocked HID game input, choose Update driver → Browse my computer → Let me pick. Keep compatible hardware selected. Choose HID-compliant game controller from Microsoft only if offered for that HID entry.");
                ui.label("For a disabled entry, choose Enable device. Use Native driver setup for supported changes. Leave USB parents alone. If Windows offers no compatible match, stop.");
            }
            ui.add_space(6.);
            ui.colored_label(MUTED,"Lighting and curve reads use a separate control interface. They are optional. Local previews do not change game axes.");
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_status_does_not_require_control_interfaces() {
        assert_eq!(status(true, true, None, 1), "Receiving input");
        assert!(status(true, false, None, 1).contains("Move"));
        assert!(status(false, false, Some(52), 1).contains("signature"));
        assert!(status(false, false, Some(22), 1).contains("Disabled"));
        assert!(status(false, false, None, 1).contains("USB"));
    }
}
