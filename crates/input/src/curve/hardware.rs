//! Native X-55 curve updates. There is no EEPROM command or automatic apply.
use super::*;
use crate::bulk::winusb::{self, Port};
use rhino_core::native::x55::{CurvePlan, Transfer};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    thread::sleep,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Devices::{DeviceAndDriverInstallation::*, Properties::*};

#[derive(Clone, Debug, PartialEq)]
struct Pair {
    parent: String,
    bulk: String,
    hid: PathBuf,
}

// Resolve the owning devnode, then walk to the physical composite device.
// VID/PID alone cannot tell two identical sticks apart.
fn parent(path: &str, pid: u16) -> Result<String, String> {
    let name: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut id = [0u16; 256];
    let mut bytes = std::mem::size_of_val(&id) as u32;
    let (mut node, mut ty) = (0, 0);
    let prefix = format!("USB\\VID_0738&PID_{pid:04X}\\");
    let rev = match pid {
        crate::PID_STICK => "0057",
        crate::PID_THROTTLE => "0077",
        _ => return Err("Unknown X-55 product".into()),
    };
    let redirected = format!("USB\\VID_0738&PID_{pid:04X}&REV_{rev}\\");
    // SAFETY: name is NUL-terminated. The property call takes bytes, the ID
    // call takes UTF-16 units. All output storage lives across the calls.
    unsafe {
        if CM_Get_Device_Interface_PropertyW(
            name.as_ptr(),
            &DEVPKEY_Device_InstanceId,
            &mut ty,
            id.as_mut_ptr().cast(),
            &mut bytes,
            0,
        ) != CR_SUCCESS
            || ty != DEVPROP_TYPE_STRING
            || !id.contains(&0)
            || CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS
        {
            return Err("Cannot identify the controller interface.".into());
        }
        for _ in 0..5 {
            let mut next = 0;
            if CM_Get_Parent(&mut next, node, 0) != CR_SUCCESS
                || CM_Get_Device_IDW(next, id.as_mut_ptr(), id.len() as u32, 0) != CR_SUCCESS
            {
                break;
            }
            node = next;
            let len = id.iter().position(|&v| v == 0).ok_or("Invalid device ID")?;
            let value = String::from_utf16_lossy(&id[..len]).to_ascii_uppercase();
            if value.starts_with(&prefix) || value.starts_with(&redirected) {
                return Ok(value);
            }
        }
    }
    Err("Cannot verify the X-55 USB parent.".into())
}

fn connect(info: &DiscoveredDevice) -> Result<(Pair, Port), String> {
    let mut found = winusb::paths()?
        .into_iter()
        .filter(|(kind, _)| *kind == info.kind);
    let (_, bulk) = found.next().ok_or_else(|| {
        format!(
            "Export only. The {} needs the Rhino WinUSB binding on MI_01 to apply changes.",
            info.kind.label()
        )
    })?;
    if found.next().is_some() {
        return Err("More than one matching WinUSB interface.".into());
    }
    let port = Port::for_curves(info.kind, &bulk)?;
    let physical = parent(&bulk, info.pid)?;
    if parent(&info.path.to_string_lossy(), info.pid)? != physical {
        return Err("The HID and WinUSB interfaces belong to different devices.".into());
    }
    Ok((
        Pair {
            parent: physical,
            bulk,
            hid: info.path.clone(),
        },
        port,
    ))
}

pub struct Loaded {
    pub settings: Settings,
    pub target: Result<Target, String>,
}

#[derive(Clone)]
pub struct Target {
    source: AxisSource,
    pair: Pair,
    report: [u8; 64],
}

/// Read-only preflight. Failure to open WinUSB must not block HID or export.
pub fn inspect(source: AxisSource) -> Result<Loaded, String> {
    let _guard = lock()?;
    let axis = Axis::new(source)?;
    let api = hidapi::HidApi::new().map_err(|e| e.to_string())?;
    let info = control(&api, axis)?;
    let mut device = RhinoInput::open(&api, &info).map_err(|e| e.to_string())?;
    let (settings, report) = query(&mut device, axis)?;
    let target = connect(&info).and_then(|(pair, _)| {
        let target = Target {
            source,
            pair,
            report,
        };
        target.folder()?;
        Ok(target)
    });
    Ok(Loaded { settings, target })
}

impl Target {
    fn folder(&self) -> Result<PathBuf, String> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or("Missing local application folder")?;
        // Do not use arbitrary characters from a device ID as directory names.
        let instance = self.pair.parent.rsplit('\\').next().unwrap_or("");
        if instance.is_empty()
            || !instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"&_-".contains(&b))
        {
            return Err("Unsupported USB instance name for backup".into());
        }
        Ok(PathBuf::from(base)
            .join("Rhino")
            .join("Backups")
            .join(self.source.name())
            .join(instance))
    }

    /// Return the last saved settings as an editable draft, never auto-apply.
    pub fn previous(&self) -> Result<Settings, String> {
        let root = self.folder()?;
        previous(&root, self.source)
    }

    /// Reopen the exact pair, hold both handles until verification or recovery.
    pub fn apply(&self, draft: &Settings) -> Result<(Loaded, PathBuf), String> {
        let folder = self.folder()?;
        let _guard = lock()?;
        let axis = Axis::new(self.source)?;
        let api = hidapi::HidApi::new().map_err(|e| e.to_string())?;
        let info = control(&api, axis)?;
        let control = RhinoInput::open(&api, &info).map_err(|e| e.to_string())?;
        let (pair, port) = connect(&info)?;
        if self.pair != pair {
            return Err("Controller changed. Read this axis again.".into());
        }
        let mut link = Link { control, port };
        let (report, path) = update(&mut link, self.source, &self.report, draft, &folder)?;
        Ok((
            Loaded {
                settings: draft.clone(),
                target: Ok(Target {
                    source: self.source,
                    pair,
                    report,
                }),
            },
            path,
        ))
    }
}

fn backup(
    root: &Path,
    plan: &CurvePlan,
    settings: &Settings,
    report: &[u8; 64],
) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let path = root.join(format!("{stamp:032}"));
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    let save = || -> std::io::Result<()> {
        fs::create_dir_all(root)?;
        fs::create_dir(&path)?;
        for (name, bytes) in [
            ("report.bin", report.as_slice()),
            ("table.bin", plan.table()),
            ("settings.tmp", &json),
        ] {
            let mut file = fs::File::create_new(path.join(name))?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        fs::rename(path.join("settings.tmp"), path.join("settings.json"))
    };
    save().map_err(|e| format!("Backup failed. No upload started. {e}"))?;
    Ok(path)
}

trait Transport {
    fn read(&mut self, axis: Axis) -> Result<[u8; 64], String>;
    fn send(&mut self, item: Transfer<'_>) -> Result<(), String>;
    fn wait(&self, ms: u64);
}

struct Link {
    control: RhinoInput,
    port: Port,
}
impl Transport for Link {
    fn read(&mut self, axis: Axis) -> Result<[u8; 64], String> {
        query(&mut self.control, axis).map(|v| v.1)
    }
    fn send(&mut self, item: Transfer<'_>) -> Result<(), String> {
        match item {
            Transfer::ControlFeature(f) => self
                .control
                .send_feature_report(f[0], &f[1..])
                .map_err(|e| e.to_string()),
            Transfer::BulkOut(bytes) => self.port.write_block(bytes).map_err(|e| e.to_string()),
        }
    }
    fn wait(&self, ms: u64) {
        sleep(Duration::from_millis(ms))
    }
}

fn stable(link: &mut impl Transport, axis: Axis) -> Result<[u8; 64], String> {
    let first = link.read(axis)?;
    link.wait(180);
    if first != link.read(axis)? {
        return Err("Settings changed between reads.".into());
    }
    link.wait(30);
    Ok(first)
}

fn upload(
    link: &mut impl Transport,
    plan: &CurvePlan,
    expected: &Settings,
) -> Result<[u8; 64], String> {
    let axis = Axis::new(plan.source())?;
    for (i, item) in plan.transfers().enumerate() {
        let control = matches!(item, Transfer::ControlFeature(_));
        link.send(item)
            .map_err(|e| format!("Transfer {i} failed. {e}"))?;
        if control {
            link.wait(30)
        }
    }
    link.wait(200);
    let readback = stable(link, axis)?;
    if axis.decode(&readback)?.as_ref() != Some(expected) {
        return Err("The controller returned different settings.".into());
    }
    Ok(readback)
}

fn update(
    link: &mut impl Transport,
    source: AxisSource,
    expected: &[u8; 64],
    draft: &Settings,
    root: &Path,
) -> Result<([u8; 64], PathBuf), String> {
    let axis = Axis::new(source)?;
    let old = axis
        .decode(expected)?
        .ok_or("Wrong axis in original settings.")?;
    if draft == &old {
        return Err("No changes to apply.".into());
    }
    let next = CurvePlan::for_upload(source, draft)?;
    let original = CurvePlan::new(source, &old)?;
    if stable(link, axis)? != *expected {
        return Err("Controller settings changed. Read this axis again.".into());
    }
    let path = backup(root, &original, &old, expected)?;
    match upload(link, &next, draft) {
        Ok(data) => Ok((data, path)),
        Err(error) => {
            // Never reopen or retarget during recovery, even after disconnect.
            let recovery = match upload(link, &original, &old) {
                Ok(_) => "Previous settings restored and verified.".to_owned(),
                Err(e) => format!(
                    "Restore unverified ({e}). Reconnect and check this axis before playing."
                ),
            };
            Err(format!("{error} {recovery} Backup at {}", path.display()))
        }
    }
}

fn previous(root: &Path, source: AxisSource) -> Result<Settings, String> {
    let dir = fs::read_dir(root)
        .map_err(|_| "No backup found for this axis on this USB port.")?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("settings.json").is_file())
        .max()
        .ok_or("No completed backup found.")?;
    let load = |name: &str| fs::read(dir.join(name)).map_err(|e| e.to_string());
    let data: Settings =
        serde_json::from_slice(&load("settings.json")?).map_err(|e| e.to_string())?;
    let report = load("report.bin")?;
    if report.len() != 64
        || Axis::new(source)?.decode(&report)?.as_ref() != Some(&data)
        || load("table.bin")? != CurvePlan::new(source, &data)?.table()
    {
        return Err("The saved settings do not match the backup.".into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests;
