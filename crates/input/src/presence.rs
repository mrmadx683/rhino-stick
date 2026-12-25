//! Read the Windows list of interface names without opening unrelated HIDs.
//! hidapi's Windows enumeration opens every device before filtering VID/PID.
use super::*;
use windows_sys::Win32::Devices::{
    DeviceAndDriverInstallation::*, HumanInterfaceDevice::GUID_DEVINTERFACE_HID,
};

fn x55(path: &str) -> Option<DiscoveredDevice> {
    x55_hid(path).filter(|device| device.mi_index == 0)
}

fn x55_hid(path: &str) -> Option<DiscoveredDevice> {
    let name = path.split('#').nth(1)?;
    let (pid, mi_index) = match crate::interface_name(name).as_str() {
        "VID_0738&PID_2215&MI_00" => (PID_STICK, 0),
        "VID_0738&PID_A215&MI_00" => (PID_THROTTLE, 0),
        "VID_0738&PID_2215&MI_02" => (PID_STICK, 2),
        "VID_0738&PID_A215&MI_02" => (PID_THROTTLE, 2),
        _ => return None,
    };
    Some(DiscoveredDevice {
        kind: DeviceKind::from_pid(pid)?,
        pid,
        vid: VID_SAIKTEK,
        mi_index,
        path: path.into(),
    })
}

/// Inventory game and control paths without opening HID devices.
pub fn x55_hid_paths() -> Result<Vec<DiscoveredDevice>, u32> {
    interface_paths(GUID_DEVINTERFACE_HID, x55_hid)
}

fn present() -> Option<Vec<DiscoveredDevice>> {
    interface_paths(GUID_DEVINTERFACE_HID, x55).ok()
}

pub(crate) fn interface_paths<T>(
    guid: windows_sys::core::GUID,
    select: impl Fn(&str) -> Option<T>,
) -> Result<Vec<T>, u32> {
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    for _ in 0..3 {
        let mut count = 0;
        // SAFETY: the GUID and count live through the call. A null device ID
        // requests all present interface names for the specified class.
        let size = unsafe {
            CM_Get_Device_Interface_List_SizeW(&mut count, &guid, std::ptr::null(), flags)
        };
        if size != CR_SUCCESS {
            return Err(size);
        }
        if count == 0 {
            return Ok(Vec::new());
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
                return Ok(buffer
                    .split(|c| *c == 0)
                    .take_while(|path| !path.is_empty())
                    .filter_map(|path| select(&String::from_utf16_lossy(path)))
                    .collect())
            }
            _ => return Err(result),
        }
    }
    Err(CR_BUFFER_SMALL)
}

fn input_node(id: &str) -> Option<usize> {
    let mut parts = id.split('\\');
    if !matches!(parts.next()?.to_ascii_uppercase().as_str(), "HID" | "USB") {
        return None;
    }
    match crate::interface_name(parts.next()?).as_str() {
        "VID_0738&PID_2215&MI_00" => Some(0),
        "VID_0738&PID_A215&MI_00" => Some(1),
        _ => None,
    }
}

/// Problem devices can disappear from the HID interface list. Ask PnP for
/// present nodes separately without opening unrelated input handles.
pub fn driver_problems() -> [Option<u32>; 2] {
    let hid = problems_for(windows_sys::core::w!("HID"));
    let usb = problems_for(windows_sys::core::w!("USB"));
    [hid[0].or(usb[0]), hid[1].or(usb[1])]
}

fn problems_for(filter: windows_sys::core::PCWSTR) -> [Option<u32>; 2] {
    let mut result = [None; 2];
    let flags = CM_GETIDLIST_FILTER_PRESENT | CM_GETIDLIST_FILTER_ENUMERATOR;
    let mut count = 0;
    // SAFETY: the filter is NUL terminated and count is a writable DWORD.
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut count, filter, flags) } != CR_SUCCESS || count == 0
    {
        return result;
    }
    let mut ids = vec![0u16; count as usize];
    // SAFETY: count is in UTF-16 units. A hotplug race retries at the next check.
    if unsafe { CM_Get_Device_ID_ListW(filter, ids.as_mut_ptr(), count, flags) } != CR_SUCCESS {
        return result;
    }
    for id in ids.split_inclusive(|v| *v == 0).take_while(|v| v.len() > 1) {
        if id.last() != Some(&0) {
            break;
        }
        let Some(index) = input_node(&String::from_utf16_lossy(&id[..id.len() - 1])) else {
            continue;
        };
        let (mut node, mut status, mut code) = (0, 0, 0);
        // SAFETY: id includes its terminator, and the output variables live
        // through the synchronous Configuration Manager calls.
        unsafe {
            if CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS
                && CM_Get_DevNode_Status(&mut status, &mut code, node, 0) == CR_SUCCESS
                && status & DN_HAS_PROBLEM != 0
            {
                result[index] = Some(code);
            }
        }
    }
    result
}

impl RhinoHid {
    pub fn sync_inputs(&mut self, api: &HidApi) -> [bool; 2] {
        let mut changed = [false; 2];
        let Some(paths) = present() else {
            return changed;
        };
        self.devices.retain(|(kind, _), device| {
            let keep = paths.iter().any(|p| {
                p.path
                    .as_os_str()
                    .eq_ignore_ascii_case(device.info.path.as_os_str())
            });
            if !keep {
                changed[usize::from(*kind == DeviceKind::Throttle)] = true;
            }
            keep
        });
        for info in paths {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.devices.entry((info.kind, 0))
            {
                if let Ok(device) = RhinoInput::open(api, &info) {
                    entry.insert(device);
                    changed[usize::from(info.kind == DeviceKind::Throttle)] = true;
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
    fn only_game_input_nodes_report_driver_problems() {
        assert_eq!(input_node(r"HID\VID_0738&PID_2215&MI_00\sample"), Some(0));
        assert_eq!(input_node(r"hid\vid_0738&pid_a215&mi_00\sample"), Some(1));
        assert_eq!(input_node(r"USB\VID_0738&PID_2215&MI_00\sample"), Some(0));
        assert_eq!(input_node(r"USB\VID_0738&PID_A215&MI_00\sample"), Some(1));
        assert_eq!(input_node(r"USB\VID_0738&PID_A215&MI_01\sample"), None);
        assert_eq!(input_node(r"USB\VID_0738&PID_2215\sample"), None);
        assert_eq!(input_node(r"HID\VID_0738&PID_2215&MI_02\sample"), None);
    }
    #[test]
    fn hotplug_only_opens_rhino_game_interfaces() {
        for (id, kind) in [("2215", DeviceKind::Stick), ("a215", DeviceKind::Throttle)] {
            let path = format!(r"\\?\HID#VID_0738&PID_{id}&MI_00#sample");
            assert_eq!(x55(&path).unwrap().kind, kind);
            assert!(x55(&path.replace("MI_00", "MI_02")).is_none());
            let control = x55_hid(&path.replace("MI_00", "MI_02")).unwrap();
            assert_eq!((control.kind, control.mi_index), (kind, 2));
            assert!(x55_hid(&path.replace("MI_00", "MI_01")).is_none());
            assert!(x55(&path.replace("0738", "044F")).is_none());
        }
        assert!(x55(r"\\?\HID#VID_1234&PID_0001&MI_00#keyboard").is_none());
    }
    #[test]
    fn redirected_x55_ids_keep_their_original_paths() {
        for (pid, rev, index) in [("2215", "0057", 0), ("A215", "0077", 1)] {
            let name = format!("VID_0738&PID_{pid}&REV_{rev}&MI_00");
            let path = format!(r"\\?\HID#{name}#sample");
            assert_eq!(input_node(&format!(r"HID\{name}\sample")), Some(index));
            assert_eq!(x55(&path).unwrap().path, std::path::PathBuf::from(&path));
            assert!(x55_hid(&path.replace("MI_00", "MI_02")).is_some());
            assert!(x55_hid(&path.replace("MI_00", "MI_01")).is_none());
            assert!(x55(&path.replace(rev, "9999")).is_none());
            assert!(x55(&path.replace("MI_00", "MI_00&COL01")).is_none());
        }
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
