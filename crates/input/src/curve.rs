//! Read-only curve query over MI_02. No bulk handle or vendor DLL needed.
use crate::{discover, DeviceKind, RhinoInput};
use rhino_core::{
    native::{x55::Axis, Settings},
    AxisSource,
};
use std::time::{Duration, Instant};

pub fn read(source: AxisSource) -> Result<Settings, String> {
    let axis = Axis::new(source)?;
    let kind = if axis.stick {
        DeviceKind::Stick
    } else {
        DeviceKind::Throttle
    };
    let api = hidapi::HidApi::new().map_err(|e| e.to_string())?;
    let devices = discover(&api);
    let mut candidates = devices.iter().filter(|d| d.kind == kind && d.mi_index == 2);
    let info = candidates
        .next()
        .ok_or("X-55 control interface MI_02 unavailable")?;
    if candidates.next().is_some() {
        return Err("Multiple matching X-55 control interfaces".into());
    }
    let mut device = RhinoInput::open(&api, info).map_err(|e| e.to_string())?;
    let mut buf = [0; 64];
    device
        .try_read_report(&mut buf)
        .map_err(|e| e.to_string())?;
    let query = axis.query();
    device
        .send_feature_report(query[0], &query[1..])
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let n = device.read_report(&mut buf).map_err(|e| e.to_string())?;
        if let Some(settings) = axis.decode(&buf[..n])? {
            return Ok(settings);
        }
    }
    Err(format!(
        "No matching curve reply for {source}. Close other X-55 software and retry."
    ))
}
