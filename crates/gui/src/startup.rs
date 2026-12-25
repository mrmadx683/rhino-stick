//! Windows startup diagnostics must work without a graphics context.
use rhino_input::{driver_problems, x55_hid_paths, DeviceKind};
use std::sync::OnceLock;
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION};

static DEVICES: OnceLock<String> = OnceLock::new();
static READY: std::sync::Once = std::sync::Once::new();

fn status(present: bool, problem: Option<u32>) -> String {
    match problem {
        Some(code) => format!("Windows device error {code} (check Device Manager)"),
        None if present => "game input detected".into(),
        None => "game input missing (check USB or Setup help)".into(),
    }
}

fn inventory() -> String {
    let paths = match x55_hid_paths() {
        Ok(p) => p,
        Err(code) => {
            return format!("Windows HID check failed ({code:#x}). Connection status unknown.")
        }
    };
    let problems = driver_problems();
    let bulk = rhino_input::bulk::winusb::paths();
    let mut lines = Vec::new();
    for (i, kind) in [DeviceKind::Stick, DeviceKind::Throttle]
        .into_iter()
        .enumerate()
    {
        let has = |mi| paths.iter().any(|p| p.kind == kind && p.mi_index == mi);
        let curves = match &bulk {
            Ok(list) if list.iter().any(|(k, _)| *k == kind) => "detected",
            Ok(_) => "missing",
            Err(_) => "unknown",
        };
        let control = if has(2) { "detected" } else { "missing" };
        lines.push(format!(
            "{kind:?} — {}\n   WinUSB {curves}, control HID {control}",
            status(has(0), problems[i])
        ));
    }
    lines.join("\n")
}

fn report(stage: &str) -> String {
    let devices = DEVICES
        .get()
        .map(String::as_str)
        .unwrap_or("Device check incomplete");
    let text =
        format!("{stage}\n\n{devices}\n\nWinUSB and control HID are optional for game input.");
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let dir = std::path::PathBuf::from(base).join("Rhino");
        let file = dir.join("startup.txt");
        if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&file, &text).is_ok() {
            return format!("{text}\n\nReport saved to {}", file.display());
        }
    }
    text
}

fn show(stage: &str, error: bool) {
    let message: Vec<u16> = report(stage)
        .replace('\0', " ")
        .encode_utf16()
        .chain([0])
        .collect();
    let icon = if error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    // SAFETY: Both strings are terminated and valid until the dialog closes.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            windows_sys::core::w!("Rhino X-55 | Startup check"),
            icon,
        );
    }
}

pub fn ready() {
    READY.call_once(|| {
        report("Rhino opened successfully. OpenGL initialized.");
    });
}

pub fn run() -> std::process::ExitCode {
    let previous = std::panic::take_hook();
    let main = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == main && !READY.is_completed() {
            show(&format!("Rhino stopped during startup.\n{info}\n\nIf this mentions OpenGL, check your graphics driver or VM graphics support."), true);
        }
        previous(info);
    }));
    DEVICES.get_or_init(inventory);
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check")) {
        show("Device check only. Graphics have not been tested.", false);
        return std::process::ExitCode::SUCCESS;
    }
    report("Starting Rhino. Waiting for the first window and OpenGL.");
    match super::launch() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            let hint = match e {
                eframe::Error::Glutin(_) | eframe::Error::NoGlutinConfigs(..) | eframe::Error::OpenGL(_) =>
                    "Windows could not initialize OpenGL. Check the graphics driver from your PC or GPU manufacturer. In a VM, check OpenGL support.",
                _ => "Check the Windows display session and the error below.",
            };
            let what = if READY.is_completed() {
                "Rhino stopped."
            } else {
                "Rhino could not open."
            };
            show(&format!("{what} {hint}\n\n{e}"), true);
            std::process::ExitCode::FAILURE
        }
    }
}

#[test]
fn distinguishes_missing_and_blocked_inputs() {
    assert!(status(false, None).contains("missing"));
    assert!(status(true, None).contains("detected"));
    assert!(status(false, Some(28)).contains("28"));
    assert!(status(true, Some(52)).contains("52"));
}
