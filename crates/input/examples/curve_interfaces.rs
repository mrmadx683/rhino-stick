//! Windows HID metadata only. No HID feature requests or pipe transfers.
#[cfg(windows)]
fn capabilities(path: &std::path::Path) -> std::io::Result<String> {
    use std::{
        fs::OpenOptions,
        io::Error,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Devices::HumanInterfaceDevice::*;

    // Desired access 0 requests metadata only, even if other clients hold input.
    let file = OpenOptions::new().access_mode(0).share_mode(3).open(path)?;
    struct Data(PHIDP_PREPARSED_DATA);
    impl Drop for Data {
        fn drop(&mut self) {
            // SAFETY: the one owned HidD allocation is freed exactly once.
            unsafe {
                HidD_FreePreparsedData(self.0);
            }
        }
    }
    let mut raw = 0;
    // SAFETY: the device file and output slot stay valid throughout this call.
    if !unsafe { HidD_GetPreparsedData(file.as_raw_handle(), &mut raw) } {
        return Err(Error::last_os_error());
    }
    let data = Data(raw);
    let mut caps = HIDP_CAPS::default();
    // SAFETY: data and the full output structure live through the call.
    let status = unsafe { HidP_GetCaps(data.0, &mut caps) };
    if status != HIDP_STATUS_SUCCESS {
        return Err(Error::other(format!("HidP_GetCaps failed {status:#x}")));
    }
    let mut count = caps.NumberFeatureValueCaps;
    let mut values = vec![HIDP_VALUE_CAPS::default(); usize::from(count)];
    if count != 0 {
        // SAFETY: count is the number of allocated HIDP_VALUE_CAPS entries.
        let status =
            unsafe { HidP_GetValueCaps(HidP_Feature, values.as_mut_ptr(), &mut count, data.0) };
        if status != HIDP_STATUS_SUCCESS {
            return Err(Error::other(format!(
                "HidP_GetValueCaps failed {status:#x}"
            )));
        }
    }
    let mut fields: Vec<_> = values
        .iter()
        .take(count.into())
        .map(|v| (v.ReportID, v.ReportCount, v.BitSize))
        .collect();
    fields.sort_unstable();
    Ok(format!("maximum report bytes IN {} OUT {} feature {}, feature (ID, count, bits) {:?}, feature button caps {}",
        caps.InputReportByteLength,caps.OutputReportByteLength,caps.FeatureReportByteLength,fields,caps.NumberFeatureButtonCaps))
}

#[cfg(windows)]
fn main() -> Result<(), String> {
    use rhino_input::{bulk::winusb, x55_hid_paths, DeviceKind};
    let paths = x55_hid_paths().map_err(|e| format!("HID enumeration failed {e:#x}"))?;
    let bulk = winusb::probe()?;
    for kind in [DeviceKind::Stick, DeviceKind::Throttle] {
        for mi in [0, 2] {
            let mut matches = paths.iter().filter(|p| p.kind == kind && p.mi_index == mi);
            let line = match (matches.next(), matches.next()) {
                (Some(device), None) => capabilities(&device.path)
                    .unwrap_or_else(|e| format!("Metadata unavailable ({e})")),
                (None, _) => "HID path missing".into(),
                _ => "Multiple paths, skipped".into(),
            };
            println!("{kind:?} MI_{mi:02} {line}");
        }
        let mut matches = bulk.iter().filter(|(k, _)| *k == kind);
        let line = match (matches.next(), matches.next()) {
            (Some((_, Ok(()))), None) => "Rhino WinUSB pipe descriptors match".into(),
            (Some((_, Err(e))), None) => format!("WinUSB inspection failed ({e})"),
            (None, _) => "No path under Rhino's WinUSB GUID".into(),
            _ => "Multiple WinUSB paths".into(),
        };
        println!("{kind:?} MI_01 {line}");
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    println!("Windows only");
}
