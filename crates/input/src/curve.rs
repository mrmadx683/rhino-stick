//! X-55 MI_02 settings reads and explicit, verified WinUSB updates.
use crate::{DeviceKind, DiscoveredDevice, RhinoInput};
use rhino_core::{
    native::{x55::Axis, Settings},
    AxisSource,
};
use std::{
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[cfg(windows)]
pub mod hardware;

// LED commands and settings share MI_02. Never interleave them with a table.
pub(crate) fn lock() -> Result<MutexGuard<'static, ()>, String> {
    static CONTROL: Mutex<()> = Mutex::new(());
    CONTROL
        .lock()
        .map_err(|_| "Controller task failed. Restart Rhino.".into())
}

fn control(api: &hidapi::HidApi, axis: Axis) -> Result<DiscoveredDevice, String> {
    let kind = if axis.stick {
        DeviceKind::Stick
    } else {
        DeviceKind::Throttle
    };
    #[cfg(windows)]
    let devices = crate::x55_hid_paths().map_err(|e| format!("HID discovery failed {e:#x}"))?;
    #[cfg(windows)]
    let _ = api;
    #[cfg(not(windows))]
    let devices = crate::discover(api);
    let mut candidates = devices
        .into_iter()
        .filter(|d| d.kind == kind && d.mi_index == 2);
    let info = candidates
        .next()
        .ok_or("X-55 control interface MI_02 unavailable")?;
    if candidates.next().is_some() {
        return Err("Multiple matching X-55 control interfaces".into());
    }
    Ok(info)
}

pub fn read(source: AxisSource) -> Result<Settings, String> {
    let _guard = lock()?;
    let axis = Axis::new(source)?;
    let api = hidapi::HidApi::new().map_err(|e| e.to_string())?;
    let info = control(&api, axis)?;
    let mut device = RhinoInput::open(&api, &info).map_err(|e| e.to_string())?;
    query(&mut device, axis).map(|v| v.0)
}

fn query(device: &mut RhinoInput, axis: Axis) -> Result<(Settings, [u8; 64]), String> {
    let mut buf = [0; 64];
    for _ in 0..32 {
        if device
            .try_read_report(&mut buf)
            .map_err(|e| e.to_string())?
            == 0
        {
            let query = axis.query();
            device
                .send_feature_report(query[0], &query[1..])
                .map_err(|e| e.to_string())?;
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let n = device.read_report(&mut buf).map_err(|e| e.to_string())?;
                if let Some(settings) = axis.decode(&buf[..n])? {
                    if n != 64 {
                        return Err("Incomplete X-55 settings report".into());
                    }
                    return Ok((settings, buf));
                }
            }
            return Err("No matching curve reply. Close other X-55 software and retry.".into());
        }
    }
    Err("Control interface busy. Close other X-55 software and retry.".into())
}
