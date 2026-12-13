//! Read the Windows list of interface names without opening unrelated HIDs.
//! hidapi's Windows enumeration opens every device before filtering VID/PID.
use super::*;
use windows_sys::Win32::Devices::{
    DeviceAndDriverInstallation::*, HumanInterfaceDevice::GUID_DEVINTERFACE_HID,
};

fn x55(path: &str) -> Option<DiscoveredDevice> {
    let name = path.split('#').nth(1)?;
    let pid = match name.to_ascii_uppercase().as_str() {
        "VID_0738&PID_2215&MI_00" => PID_STICK,
        "VID_0738&PID_A215&MI_00" => PID_THROTTLE,
        _ => return None,
    };
    Some(DiscoveredDevice {
        kind: DeviceKind::from_pid(pid)?,
        pid,
        vid: VID_SAIKTEK,
        mi_index: 0,
        path: path.into(),
    })
}

fn present() -> Option<Vec<DiscoveredDevice>> {
    let guid = GUID_DEVINTERFACE_HID;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    for _ in 0..3 {
        let mut count = 0;
        // SAFETY: the GUID and count live through the call. A null device ID
        // requests all present interface names for the specified class.
        let size = unsafe {
            CM_Get_Device_Interface_List_SizeW(&mut count, &guid, std::ptr::null(), flags)
        };
        if size != CR_SUCCESS || count == 0 {
            return None;
        }
        let mut buffer = vec![0u16; count as usize];
        // SAFETY: count is in UTF-16 units, matching the allocated buffer.
        let result = unsafe {
            CM_Get_Device_Interface_ListW(
                &guid,
                std::ptr::null(),
                buffer.as_mut_ptr(),
                count,
                flags,
            )
        };
        match result {
            CR_BUFFER_SMALL => continue,
            CR_SUCCESS => {
                return Some(
                    buffer
                        .split(|c| *c == 0)
                        .take_while(|path| !path.is_empty())
                        .filter_map(|path| x55(&String::from_utf16_lossy(path)))
                        .collect(),
                )
            }
            _ => return None,
        }
    }
    None
}

impl RhinoHid {
    pub fn sync_inputs(&mut self, api: &HidApi) -> bool {
        let Some(paths) = present() else {
            return false;
        };
        let before = self.devices.len();
        self.devices.retain(|_, device| {
            paths.iter().any(|p| {
                p.path
                    .as_os_str()
                    .eq_ignore_ascii_case(device.info.path.as_os_str())
            })
        });
        let mut changed = self.devices.len() != before;
        for info in paths {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.devices.entry((info.kind, 0))
            {
                if let Ok(device) = RhinoInput::open(api, &info) {
                    entry.insert(device);
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hotplug_only_opens_rhino_game_interfaces() {
        for (id, kind) in [("2215", DeviceKind::Stick), ("a215", DeviceKind::Throttle)] {
            let path = format!(r"\\?\HID#VID_0738&PID_{id}&MI_00#sample");
            assert_eq!(x55(&path).unwrap().kind, kind);
            assert!(x55(&path.replace("MI_00", "MI_02")).is_none());
            assert!(x55(&path.replace("0738", "044F")).is_none());
        }
        assert!(x55(r"\\?\HID#VID_1234&PID_0001&MI_00#keyboard").is_none());
    }
    #[test]
    fn windows_interface_list_matches_initial_discovery() {
        let api = HidApi::new().unwrap();
        let listed = present().unwrap();
        for input in discover(&api).into_iter().filter(|d| d.mi_index == 0) {
            assert!(listed.iter().any(|p| p
                .path
                .as_os_str()
                .eq_ignore_ascii_case(input.path.as_os_str())));
        }
    }
}
