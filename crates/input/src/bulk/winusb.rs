//! WinUSB probes and the validated MI_01 transport for native axis updates.
use super::{classify_for, DeviceKind, Observation};
use std::{
    fs::OpenOptions,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
};
use windows_sys::{
    core::GUID,
    Win32::{Devices::Usb::*, Storage::FileSystem::FILE_FLAG_OVERLAPPED},
};

const CLASS: &str = "{1826518b-e8a1-4072-93f1-15b424bd39f5}";
const GUID_ID: GUID = GUID::from_u128(0x1826518b_e8a1_4072_93f1_15b424bd39f5);

fn validate(
    d: USB_INTERFACE_DESCRIPTOR,
    mut pipes: [WINUSB_PIPE_INFORMATION; 2],
) -> io::Result<()> {
    pipes.sort_by_key(|p| p.PipeId);
    if d.bInterfaceNumber != 1
        || d.bAlternateSetting != 0
        || d.bNumEndpoints != 2
        || d.bInterfaceClass != 255
        || d.bInterfaceSubClass != 0
        || d.bInterfaceProtocol != 0
        || pipes.map(|p| p.PipeId) != [4, 0x83]
        || pipes
            .iter()
            .any(|p| p.PipeType != UsbdPipeTypeBulk || p.MaximumPacketSize != 64)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected X-55 bulk interface or pipes",
        ));
    }
    Ok(())
}

fn check_device(kind: DeviceKind, data: &[u8]) -> io::Result<()> {
    if data.len() != 18
        || data[..2] != [18, 1]
        || u16::from_le_bytes([data[8], data[9]]) != crate::VID_SAIKTEK
        || DeviceKind::from_pid(u16::from_le_bytes([data[10], data[11]])) != Some(kind)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected WinUSB device descriptor",
        ));
    }
    Ok(())
}

pub(crate) struct Port {
    handle: WINUSB_INTERFACE_HANDLE,
    _file: std::fs::File,
    release: u16,
}

impl Drop for Port {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner. The underlying file is still open.
        unsafe {
            WinUsb_Free(self.handle);
        }
    }
}

impl Port {
    fn open(path: &str, kind: DeviceKind, exclusive: bool) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(if exclusive { 0 } else { 3 })
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)?;
        let mut handle = std::ptr::null_mut();
        let mut desc = USB_INTERFACE_DESCRIPTOR::default();
        let mut pipes = [WINUSB_PIPE_INFORMATION::default(); 2];
        // SAFETY: The shared file outlives the WinUSB session. All output pointers
        // refer to initialized stack storage and all calls are synchronous.
        unsafe {
            if WinUsb_Initialize(file.as_raw_handle(), &mut handle) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut port = Self {
                handle,
                _file: file,
                release: 0,
            };
            let mut device = [0u8; 18];
            let mut length = 0;
            if WinUsb_GetDescriptor(handle, 1, 0, 0, device.as_mut_ptr(), 18, &mut length) == 0 {
                return Err(io::Error::last_os_error());
            }
            check_device(kind, device.get(..length as usize).unwrap_or_default())?;
            if WinUsb_QueryInterfaceSettings(handle, 0, &mut desc) == 0 {
                return Err(io::Error::last_os_error());
            }
            for (i, pipe) in pipes.iter_mut().enumerate() {
                if WinUsb_QueryPipe(handle, 0, i as u8, pipe) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            validate(desc, pipes)?;
            port.release = u16::from_le_bytes([device[12], device[13]]);
            Ok(port)
        }
    }

    pub(crate) fn for_curves(kind: DeviceKind, path: &str) -> Result<Self, String> {
        let port = Self::open(path, kind, true).map_err(|e| {
            format!(
                "Cannot open {kind:?} WinUSB exclusively. Close other X-55 editors and retry. {e}"
            )
        })?;
        let expected = match kind {
            DeviceKind::Stick => 0x57,
            DeviceKind::Throttle => 0x77,
        };
        if port.release != expected {
            return Err(format!(
                "Unsupported {kind:?} USB release {:04x}",
                port.release
            ));
        }
        let ms = 4000u32;
        // SAFETY: the verified bulk OUT pipe belongs to this live session.
        if unsafe {
            WinUsb_SetPipePolicy(
                port.handle,
                4,
                PIPE_TRANSFER_TIMEOUT,
                4,
                std::ptr::from_ref(&ms).cast(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(port)
    }

    pub(crate) fn write_block(&self, bytes: &[u8; 64]) -> io::Result<()> {
        let mut sent = 0;
        // SAFETY: both buffers live through the synchronous 64-byte write.
        if unsafe {
            WinUsb_WritePipe(
                self.handle,
                4,
                bytes.as_ptr(),
                64,
                &mut sent,
                std::ptr::null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if sent != 64 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                format!("Only {sent} of 64 bytes sent"),
            ));
        }
        Ok(())
    }
}

fn inspect(path: &str, kind: DeviceKind, listen: bool) -> io::Result<Observation> {
    let port = Port::open(path, kind, false)?;
    let handle = port.handle;
    if !listen {
        return Ok(Observation::Opened);
    }
    // Host-side timeout on this private WinUSB session only. Refuse
    // to submit a synchronous read if a bounded wait cannot be set.
    let timeout = 300u32;
    // SAFETY: local buffers and the owning port outlive both synchronous calls.
    unsafe {
        if WinUsb_SetPipePolicy(
            handle,
            0x83,
            PIPE_TRANSFER_TIMEOUT,
            4,
            std::ptr::from_ref(&timeout).cast(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut packet = [0u8; 64];
        let mut received = 0;
        if WinUsb_ReadPipe(
            handle,
            0x83,
            packet.as_mut_ptr(),
            64,
            &mut received,
            std::ptr::null(),
        ) == 0
        {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_SEM_TIMEOUT as i32)
            {
                return Ok(Observation::Idle);
            }
            return Err(err);
        }
        Ok(Observation::Received(received))
    }
}

/// Enumerate registered X-55 WinUSB interfaces without opening either device.
pub fn paths() -> Result<Vec<(DeviceKind, String)>, String> {
    crate::presence::interface_paths(GUID_ID, |path| {
        classify_for(path, CLASS).map(|kind| (kind, path.to_owned()))
    })
    .map_err(|e| format!("WinUSB enumeration failed ({e:#x})"))
}

pub fn probe() -> Result<Vec<(DeviceKind, io::Result<()>)>, String> {
    Ok(paths()?
        .into_iter()
        .map(|(kind, path)| (kind, inspect(&path, kind, false).map(|_| ())))
        .collect())
}

/// One passive read on one unambiguous controller. Close other upload clients first.
pub fn listen_once(kind: DeviceKind) -> Result<Observation, String> {
    let mut matches = paths()?.into_iter().filter(|(k, _)| *k == kind);
    let (_, path) = matches.next().ok_or("Requested WinUSB path missing")?;
    if matches.next().is_some() {
        return Err("Multiple matching X-55 interfaces".into());
    }
    inspect(&path, kind, true).map_err(|err| format!("{kind:?} MI_01: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verifies_device_before_read() {
        let mut d = [
            18, 1, 0, 2, 0, 0, 0, 64, 0x38, 7, 0x15, 0x22, 0x57, 0, 1, 2, 3, 1,
        ];
        check_device(DeviceKind::Stick, &d).unwrap();
        assert!(check_device(DeviceKind::Throttle, &d).is_err());
        assert!(check_device(DeviceKind::Stick, &d[..10]).is_err());
        d[11] = 0xa2;
        check_device(DeviceKind::Throttle, &d).unwrap();
        d[8] = 0;
        assert!(check_device(DeviceKind::Throttle, &d).is_err());
    }
    #[test]
    fn binding_template_targets_only_x55_bulk_devices() {
        let template = include_str!("../../../../drivers/winusb/rhino-bulk.inf.in");
        let models = template.split_once("[Rhino.NTamd64]").unwrap().1;
        let ids: Vec<_> = models
            .lines()
            .map(str::trim)
            .take_while(|line| !line.starts_with('['))
            .filter(|line| !line.is_empty())
            .map(|line| line.split_once("= Bulk, ").unwrap().1)
            .collect();
        assert_eq!(
            ids,
            [
                r"USB\VID_0738&PID_2215&MI_01",
                r"USB\VID_0738&PID_A215&MI_01"
            ]
        );
        assert_eq!(template.matches("VID_").count(), 2);
        assert!(template.contains(&format!("HKR,,DeviceInterfaceGUIDs,0x00010000,\"{CLASS}\"")));
        assert!(template.contains("Needs = WINUSB.NT.Services"));
        assert!(!template.contains("CopyFiles"));
    }

    #[test]
    fn restricts_binding_and_endpoints() {
        let path = format!(r"\\?\usb#vid_0738&pid_a215&mi_01#example#{CLASS}");
        assert_eq!(classify_for(&path, CLASS), Some(DeviceKind::Throttle));
        assert!(super::super::classify(&path).is_none());
        assert!(classify_for(&path.replace("mi_01", "mi_00"), CLASS).is_none());
        let mut d = USB_INTERFACE_DESCRIPTOR {
            bInterfaceNumber: 1,
            bNumEndpoints: 2,
            bInterfaceClass: 255,
            ..Default::default()
        };
        let good = [0x83, 4].map(|id| WINUSB_PIPE_INFORMATION {
            PipeId: id,
            PipeType: UsbdPipeTypeBulk,
            MaximumPacketSize: 64,
            Interval: 0,
        });
        validate(d, good).unwrap();
        for field in 0..3 {
            let mut bad = good;
            match field {
                0 => bad[0].PipeId = 3,
                1 => bad[1].PipeType = 3,
                _ => bad[0].MaximumPacketSize = 32,
            }
            assert!(validate(d, bad).is_err());
        }
        d.bInterfaceNumber = 2;
        assert!(validate(d, good).is_err());
    }
}
