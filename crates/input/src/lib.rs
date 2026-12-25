//! USB HID input layer for the Saitek X-55 Rhino H.O.T.A.S.
//!
//! The stick and throttle assembly are two separate USB devices (each with a
//! main HID interface at MI_00 and a second one at MI_02). This crate finds
//! them by VID/PID, opens their HID interfaces, and reads input reports.

use std::collections::HashMap;
use std::ffi::CString;
use std::path::PathBuf;

use hidapi::{HidApi, HidDevice};
use thiserror::Error;

pub mod bulk;

// RemoteFX puts the hardware revision in the instance name. Normalize only
// the two observed product/revision pairs for matching, never for opening.
#[cfg(any(windows, test))]
fn interface_name(name: &str) -> String {
    let name = name.to_ascii_uppercase();
    for (pid, rev) in [("2215", "0057"), ("A215", "0077")] {
        let model = format!("VID_0738&PID_{pid}");
        if let Some(mi) = name.strip_prefix(&format!("{model}&REV_{rev}&MI_")) {
            return format!("{model}&MI_{mi}");
        }
    }
    name
}

pub mod curve;
pub mod descriptor;
pub mod lighting;
#[cfg(windows)]
mod presence;
#[cfg(windows)]
pub use presence::{driver_problems, x55_hid_paths};
pub mod state;
pub mod usb;

pub use descriptor::{decode_input, parse_descriptor, Field};
pub use state::{merge_report, StickState, ThrottleState};

/// Vendor ID for Saitek / Mad Catz devices (from PnP DeviceID).
pub const VID_SAIKTEK: u16 = 0x0738;

/// Product ID of the X-55 Rhino stick.
pub const PID_STICK: u16 = 0x2215;

/// Product ID of the X-55 Rhino throttle assembly (dual quadrants).
pub const PID_THROTTLE: u16 = 0xA215;

#[derive(Debug, Error)]
pub enum InputError {
    #[error("{0:?} read failed: {1}")]
    Read(DeviceKind, Box<InputError>),
    #[error("hidapi error: {0}")]
    Hid(#[from] hidapi::HidError),
    #[error("device not found: {0}")]
    NotFound(String),
    #[error("invalid device path: {0}")]
    BadPath(String),
}

/// Which physical Rhino device a HID interface belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Stick,
    Throttle,
}

impl DeviceKind {
    pub fn from_pid(pid: u16) -> Option<Self> {
        match pid {
            PID_STICK => Some(DeviceKind::Stick),
            PID_THROTTLE => Some(DeviceKind::Throttle),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Stick => "stick",
            DeviceKind::Throttle => "throttle",
        }
    }
}

/// A discovered HID interface of one of the Rhino devices.
#[derive(Debug, Clone)]
pub struct DiscoveredDevice {
    pub kind: DeviceKind,
    /// MI index parsed from the Windows device path (0 = main HID, 2 = second).
    pub mi_index: u8,
    pub vid: u16,
    pub pid: u16,
    pub path: PathBuf,
}

/// Parse the `MI_XX` interface index out of a Windows device path such as
/// `HID\VID_0738&PID_2215&MI_00#...`. Returns 0 when absent (Linux paths).
pub fn parse_mi_index(path: &str) -> u8 {
    for segment in path.split(['\\', '#']) {
        let upper = segment.trim().to_ascii_uppercase();
        if let Some(idx) = upper.find("MI_") {
            if let Ok(v) = upper[idx + 3..].parse::<u32>() {
                return v as u8;
            }
        }
    }
    0
}

/// Enumerate all HID interfaces of the Rhino stick and throttle.
pub fn discover(api: &HidApi) -> Vec<DiscoveredDevice> {
    let mut out = Vec::new();
    for d in api.device_list() {
        if d.vendor_id() != VID_SAIKTEK {
            continue;
        }
        let Some(kind) = DeviceKind::from_pid(d.product_id()) else {
            continue;
        };
        let path_str = d.path().to_string_lossy();
        out.push(DiscoveredDevice {
            kind,
            mi_index: parse_mi_index(&path_str),
            vid: d.vendor_id(),
            pid: d.product_id(),
            path: PathBuf::from(&*path_str),
        });
    }
    out.sort_by_key(|d| (d.kind as u8, d.mi_index));
    out
}

/// An opened Rhino HID interface that can read input reports.
pub struct RhinoInput {
    pub info: DiscoveredDevice,
    device: HidDevice,
}

impl RhinoInput {
    /// Open the given discovered device for polling reads.
    pub fn open(api: &HidApi, info: &DiscoveredDevice) -> Result<Self, InputError> {
        let path = info.path.to_string_lossy();
        let path =
            CString::new(path.as_bytes()).map_err(|_| InputError::BadPath(path.into_owned()))?;
        let device = api.open_path(&path)?;
        device.set_blocking_mode(false)?;
        Ok(Self {
            info: info.clone(),
            device,
        })
    }

    /// Read this interface's HID report descriptor and decode its fields.
    ///
    /// Descriptors are stable for a device model, so this is done once per
    /// interface at startup and reused for every report.
    pub fn read_descriptor(&mut self) -> Result<Vec<Field>, InputError> {
        let mut buf = [0u8; 4096];
        let len = self.device.get_report_descriptor(&mut buf)?;
        if len == 0 {
            return Err(InputError::BadPath(
                "driver returned an empty report descriptor".to_string(),
            ));
        }
        Ok(parse_descriptor(&buf[..len]))
    }

    /// Read one input report. Returns the number of bytes read (0 on timeout).
    pub fn read_report(&mut self, buf: &mut [u8]) -> Result<usize, InputError> {
        Ok(self.device.read_timeout(buf, 2)?)
    }

    /// Non-blocking read: returns immediately with 0 bytes when nothing is
    /// queued. Windows waits in ~15 ms steps, which is too coarse to pace a
    /// 250 Hz loop, so polling uses this and the caller decides the cadence.
    pub fn try_read_report(&mut self, buf: &mut [u8]) -> Result<usize, InputError> {
        Ok(self.device.read_timeout(buf, 0)?)
    }

    /// Read a feature report — used to query device state. `buf[0]` is
    /// overwritten with the report ID, as hidapi expects it there.
    pub fn get_feature_report(
        &mut self,
        report_id: u8,
        buf: &mut [u8],
    ) -> Result<usize, InputError> {
        if buf.is_empty() {
            return Err(InputError::BadPath("empty feature buffer".to_string()));
        }
        buf[0] = report_id;
        Ok(self.device.get_feature_report(buf)?)
    }

    /// Send a feature report — used for LED / mode commands. `buf` is the
    /// payload only; the report ID is prepended here.
    pub fn send_feature_report(&mut self, report_id: u8, buf: &[u8]) -> Result<(), InputError> {
        let mut data = Vec::with_capacity(buf.len() + 1);
        data.push(report_id);
        data.extend_from_slice(buf);
        Ok(self.device.send_feature_report(&data)?)
    }
}

/// Decoded report descriptors for the two main (MI_00) interfaces.
#[derive(Debug, Clone, Default)]
pub struct Descriptors {
    pub stick: Vec<Field>,
    pub throttle: Vec<Field>,
}

impl Descriptors {
    /// Read both descriptors from the interfaces that are currently open.
    /// A missing device simply leaves its table empty.
    pub fn read(hid: &mut RhinoHid) -> Result<Self, InputError> {
        let mut out = Self::default();
        if let Some(device) = hid.main_of(DeviceKind::Stick) {
            out.stick = device.read_descriptor()?;
        }
        if let Some(device) = hid.main_of(DeviceKind::Throttle) {
            out.throttle = device.read_descriptor()?;
        }
        Ok(out)
    }

    /// No controller is usable (neither descriptor was read).
    pub fn is_empty(&self) -> bool {
        self.stick.is_empty() && self.throttle.is_empty()
    }
}

/// All opened Rhino HID interfaces, keyed by (kind, MI index).
pub struct RhinoHid {
    pub devices: HashMap<(DeviceKind, u8), RhinoInput>,
}

impl RhinoHid {
    /// Open game inputs only. Leave MI_02 free for the Saitek control driver.
    /// Partial unplug is tolerated: missing
    /// devices are simply absent from the map and can be re-opened later.
    pub fn open_all(api: &HidApi) -> Result<Self, InputError> {
        let mut devices = HashMap::new();
        for info in discover(api).into_iter().filter(|d| d.mi_index == 0) {
            match RhinoInput::open(api, &info) {
                Ok(dev) => {
                    devices.insert((dev.info.kind, dev.info.mi_index), dev);
                }
                Err(e) => eprintln!(
                    "warning: failed to open {:?} MI_{:02}: {}",
                    info.kind, info.mi_index, e
                ),
            }
        }
        Ok(Self { devices })
    }

    /// Re-open any interfaces that are currently missing (plug-in recovery).
    pub fn rescan(&mut self, api: &HidApi) -> Result<usize, InputError> {
        let mut added = 0;
        for info in discover(api).into_iter().filter(|d| d.mi_index == 0) {
            let key = (info.kind, info.mi_index);
            if let std::collections::hash_map::Entry::Vacant(e) = self.devices.entry(key) {
                if let Ok(dev) = RhinoInput::open(api, &info) {
                    e.insert(dev);
                    added += 1;
                }
            }
        }
        Ok(added)
    }

    /// Drop interfaces whose device has disappeared (unplug detection).
    pub fn drop_missing(&mut self, api: &HidApi) -> usize {
        let present: Vec<(DeviceKind, u8)> = discover(api)
            .into_iter()
            .map(|d| (d.kind, d.mi_index))
            .collect();
        let before = self.devices.len();
        self.devices.retain(|k, _| present.contains(k));
        before - self.devices.len()
    }

    /// Read pending reports from each device's main (MI_00) interface.
    ///
    /// Only MI_00 carries input data; the MI_02 interfaces are vendor control
    /// endpoints that never report, so polling them would only add latency.
    /// Each interface is drained up to `MAX_REPORTS_PER_TICK` per call so a
    /// burst (both devices reporting after a button change) cannot fall behind
    /// the HID queue at 400 Hz. A read error — typically an unplugged device —
    /// is returned in `error` instead of being swallowed, so the caller can tell
    /// "no report this tick" (normal for a silent throttle) from "handle died".
    pub fn poll_main(&mut self, error: &mut Option<InputError>) -> Vec<(DeviceKind, Vec<u8>)> {
        const MAX_REPORTS_PER_TICK: usize = 8;
        let mut out = Vec::new();
        for ((kind, mi), dev) in &mut self.devices {
            if *mi != 0 {
                continue;
            }
            for _ in 0..MAX_REPORTS_PER_TICK {
                let mut buf = [0u8; 64];
                match dev.try_read_report(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => out.push((*kind, buf[..n].to_vec())),
                    Err(e) => {
                        if error.is_none() {
                            *error = Some(InputError::Read(*kind, Box::new(e)));
                        }
                        break;
                    }
                }
            }
        }
        out
    }

    /// Read one report from every open interface. Returns per-device reports.
    pub fn poll_all(&mut self) -> HashMap<(DeviceKind, u8), Vec<u8>> {
        let mut out = HashMap::new();
        for ((kind, mi), dev) in &mut self.devices {
            let mut buf = [0u8; 64];
            match dev.read_report(&mut buf) {
                Ok(n) if n > 0 => {
                    out.insert((*kind, *mi), buf[..n].to_vec());
                }
                _ => {}
            }
        }
        out
    }

    /// The main (MI_00) interface of a device kind, if open.
    pub fn main_of(&mut self, kind: DeviceKind) -> Option<&mut RhinoInput> {
        self.devices.get_mut(&(kind, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mi_index_from_windows_path() {
        assert_eq!(
            parse_mi_index(r"HID\VID_0738&PID_2215&MI_00#7&1234.0000#{...}"),
            0
        );
        assert_eq!(
            parse_mi_index(r"HID\VID_0738&PID_A215&MI_02#7&1234.0001#{...}"),
            2
        );
    }

    #[test]
    fn parses_no_mi_as_zero() {
        assert_eq!(parse_mi_index("/dev/hidraw0"), 0);
    }

    #[test]
    fn maps_pids_to_kinds() {
        assert_eq!(DeviceKind::from_pid(PID_STICK), Some(DeviceKind::Stick));
        assert_eq!(
            DeviceKind::from_pid(PID_THROTTLE),
            Some(DeviceKind::Throttle)
        );
        assert_eq!(DeviceKind::from_pid(0x1234), None);
    }
}
