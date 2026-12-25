//! Read hub metadata and GET_DESCRIPTOR(Configuration) only. No bulk transfers.
#[cfg(not(windows))]
fn main() {
    eprintln!("USB hub inventory requires Windows");
}

#[cfg(windows)]
fn main() -> Result<(), String> {
    use rhino_input::{usb::endpoints, DeviceKind, VID_SAIKTEK};
    use std::{
        fs::{File, OpenOptions},
        os::windows::io::AsRawHandle,
    };
    use windows_sys::Win32::{
        Devices::{DeviceAndDriverInstallation::*, Usb::*},
        System::IO::DeviceIoControl,
    };

    fn get(hub: &File, code: u32, data: &mut [u8]) -> std::io::Result<usize> {
        let len = data.len() as u32;
        let p = data.as_mut_ptr().cast();
        let mut received = 0;
        // SAFETY: synchronous buffered IOCTLs with a live, initialized buffer.
        if unsafe {
            DeviceIoControl(
                hub.as_raw_handle(),
                code,
                p,
                len,
                p,
                len,
                &mut received,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(received as usize)
    }
    let guid = GUID_DEVINTERFACE_USB_HUB;
    let mut n = 0;
    let mut names;
    // SAFETY: the API returns a UTF-16 count. Never parse a failed list.
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(&mut n, &guid, std::ptr::null(), 0) != CR_SUCCESS
            || n == 0
        {
            return Err("No USB hubs".into());
        }
        names = vec![0u16; n as usize];
        if CM_Get_Device_Interface_ListW(&guid, std::ptr::null(), names.as_mut_ptr(), n, 0)
            != CR_SUCCESS
        {
            return Err("Hub list changed".into());
        }
    }
    let mut found = std::collections::HashSet::new();
    for path in names.split(|v| *v == 0).take_while(|s| !s.is_empty()) {
        let Ok(hub) = OpenOptions::new()
            .read(true)
            .open(String::from_utf16_lossy(path))
        else {
            continue;
        };
        let mut info = [0u8; 512];
        if !matches!(
            get(&hub, IOCTL_USB_GET_NODE_INFORMATION, &mut info),
            Ok(7..)
        ) {
            continue;
        }
        // USB_NODE_INFORMATION starts with a 4-byte type then a hub descriptor.
        for port in 1..=info[6] {
            let mut connection = [0u8; 1024];
            connection[0] = port;
            if !matches!(
                get(
                    &hub,
                    IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
                    &mut connection
                ),
                Ok(22..)
            ) {
                continue;
            }
            // USB_DEVICE_DESCRIPTOR follows ConnectionIndex. VID and PID are at 8 and 10.
            if u16::from_le_bytes([connection[12], connection[13]]) != VID_SAIKTEK {
                continue;
            }
            let Some(kind) =
                DeviceKind::from_pid(u16::from_le_bytes([connection[14], connection[15]]))
            else {
                continue;
            };
            let mut request = [0u8; 4108];
            request[0] = port;
            // Setup packet at offset 4, data at 12. Standard IN, GET_DESCRIPTOR, configuration 0.
            request[4..12].copy_from_slice(&[0x80, 6, 0, 2, 0, 0, 0, 16]);
            let len = get(
                &hub,
                IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION,
                &mut request,
            )
            .map_err(|e| e.to_string())?;
            let config = request.get(12..len).ok_or("Missing configuration")?;
            let list = endpoints(config)?;
            let revision = u16::from_le_bytes([connection[16], connection[17]]);
            println!(
                "{kind:?} port {port}, bcdDevice {revision:04X}, configuration {} bytes",
                config.len()
            );
            for ep in list {
                println!(
                    "MI_{:02} alt {} class {:02X} EP 0x{:02X} {} {} {} bytes interval {}",
                    ep.interface,
                    ep.alternate,
                    ep.class,
                    ep.address,
                    if ep.address & 128 == 0 { "OUT" } else { "IN" },
                    ["control", "iso", "bulk", "interrupt"][ep.transfer as usize],
                    ep.packet_bytes,
                    ep.interval
                );
            }
            found.insert(kind);
        }
    }
    if found.len() != 2 {
        return Err("Could not inspect both X-55 devices via the USB hubs".into());
    }
    Ok(())
}
