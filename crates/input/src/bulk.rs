//! Existing Saitek MI_01 driver access. The vendor probe has no output transfers, driver control
//! calls or HID commands. Passive reads are opt-in and use a dedicated handle.
#[cfg(any(windows, test))]
use crate::DeviceKind;

#[cfg(any(windows, test))]
fn classify(path: &str) -> Option<DeviceKind> {
    classify_for(path, "{826deb61-89e1-4cbd-94a7-02460b85772f}")
}

#[cfg(any(windows, test))]
fn classify_for(path: &str, class: &str) -> Option<DeviceKind> {
    let mut parts = path.split('#');
    if !parts.next()?.eq_ignore_ascii_case(r"\\?\usb") {
        return None;
    }
    let kind = match crate::interface_name(parts.next()?).as_str() {
        "VID_0738&PID_2215&MI_01" => DeviceKind::Stick,
        "VID_0738&PID_A215&MI_01" => DeviceKind::Throttle,
        _ => return None,
    };
    if parts.next()?.is_empty()
        || !parts.next()?.eq_ignore_ascii_case(class)
        || parts.next().is_some()
    {
        return None;
    }
    Some(kind)
}

#[cfg(windows)]
pub mod winusb;

#[derive(Debug, PartialEq)]
pub enum Observation {
    Opened,
    Idle,
    Received(u32),
}

#[cfg(windows)]
fn listen(file: &std::fs::File) -> std::io::Result<Observation> {
    use std::{io::Error, os::windows::io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, WAIT_TIMEOUT},
        Storage::FileSystem::ReadFile,
        System::IO::*,
    };
    let mut buffer = [0u8; 64];
    let mut op = OVERLAPPED::default();
    let handle = file.as_raw_handle();
    let mut bytes = 0;
    // SAFETY: Only one request is outstanding on this private handle, so
    // the file itself serves as the wait object. Keep op and buffer alive
    // through completion, including when cancellation races incoming data.
    unsafe {
        if ReadFile(
            handle,
            buffer.as_mut_ptr(),
            64,
            std::ptr::null_mut(),
            &mut op,
        ) == 0
        {
            let error = Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        if GetOverlappedResultEx(handle, &op, &mut bytes, 300, 0) == 0 {
            let wait_error = Error::last_os_error();
            CancelIoEx(handle, &op);
            if GetOverlappedResult(handle, &op, &mut bytes, 1) == 0 {
                let final_error = Error::last_os_error();
                if wait_error.raw_os_error() == Some(WAIT_TIMEOUT as i32)
                    && final_error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32)
                {
                    return Ok(Observation::Idle);
                }
                return Err(final_error);
            }
        }
    }
    Ok(Observation::Received(bytes))
}

/// The bulk interface GUID is shared by the two installed Saitek INF files.
#[cfg(windows)]
pub fn probe(passive: bool) -> Result<Vec<(DeviceKind, std::io::Result<Observation>)>, String> {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    use windows_sys::core::GUID;
    let guid = GUID::from_u128(0x826deb61_89e1_4cbd_94a7_02460b85772f);
    let paths =
        crate::presence::interface_paths(guid, |s| classify(s).map(|kind| (kind, s.to_owned())))
            .map_err(|code| format!("Bulk interface enumeration failed ({code:#x})"))?;
    Ok(paths
        .into_iter()
        .map(|(kind, path)| {
            // FILE_SHARE_READ | FILE_SHARE_WRITE permits sharing. The handle
            // itself requests GENERIC_READ only. Never create or truncate a file.
            let result = OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED)
                .open(path)
                .and_then(|file| {
                    if passive {
                        listen(&file)
                    } else {
                        Ok(Observation::Opened)
                    }
                });
            (kind, result)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_the_two_bulk_interfaces() {
        let path = r"\\?\usb#vid_0738&pid_2215&mi_01#sample#{826deb61-89e1-4cbd-94a7-02460b85772f}";
        assert_eq!(classify(path), Some(DeviceKind::Stick));
        assert_eq!(
            classify(&path.replace("2215", "A215")),
            Some(DeviceKind::Throttle)
        );
        for changed in [
            path.replace("mi_01", "mi_02"),
            path.replace("mi_01", "mi_00"),
            path.replace("0738", "1234"),
            path.replace("2215", "2222"),
            path.replace("826deb61", "00000000"),
            path.replace("usb", "hid"),
        ] {
            assert_eq!(classify(&changed), None);
        }
    }
}
