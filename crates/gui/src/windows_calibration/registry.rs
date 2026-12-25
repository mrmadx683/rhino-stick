//! Only the active instance's per-axis "Calibration" binary values are mutable.
use super::{directinput, Controller, State};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::joyConfigChanged,
    Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{CommitTransaction, CreateTransaction},
    System::Registry::*,
};

const ROOT: &str =
    r"System\CurrentControlSet\Control\MediaProperties\PrivateProperties\DirectInput";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn ok(code: u32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!(
            "Windows registry error. {}",
            std::io::Error::from_raw_os_error(code as i32)
        ))
    }
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: only owned registry handles are wrapped.
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
struct Transaction(HANDLE);
impl Transaction {
    fn new() -> Result<Self, String> {
        // SAFETY: default security, timeout, and transaction ID.
        let handle = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Self(handle))
    }
    fn commit(self) -> Result<(), String> {
        // SAFETY: a live transaction owned by self.
        if unsafe { CommitTransaction(self.0) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}
impl Drop for Transaction {
    fn drop(&mut self) {
        // SAFETY: closing the last handle rolls back an uncommitted transaction.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

impl Key {
    fn at(path: &str, tx: Option<&Transaction>, writable: bool) -> Result<Option<Self>, String> {
        let name = wide(path);
        let mut key = null_mut();
        let access = KEY_READ | if writable { KEY_SET_VALUE } else { 0 };
        // SAFETY: absolute HKCU subkey names are terminated. Every opened
        // subkey in a change explicitly participates in the same transaction.
        let rc = unsafe {
            match tx {
                Some(t) => RegOpenKeyTransactedW(
                    HKEY_CURRENT_USER,
                    name.as_ptr(),
                    0,
                    access,
                    &mut key,
                    t.0,
                    null(),
                ),
                None => RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, access, &mut key),
            }
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        ok(rc)?;
        Ok(Some(Self(key)))
    }

    fn children(&self) -> Result<Vec<String>, String> {
        let mut names = vec![];
        loop {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            // SAFETY: length is in UTF-16 units and optional outputs are unused.
            let rc = unsafe {
                RegEnumKeyExW(
                    self.0,
                    names.len() as u32,
                    buf.as_mut_ptr(),
                    &mut len,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if rc == ERROR_NO_MORE_ITEMS {
                return Ok(names);
            }
            ok(rc)?;
            names.push(String::from_utf16(&buf[..len as usize]).map_err(|e| e.to_string())?);
        }
    }
    fn bytes<const N: usize>(&self, name: &str) -> Result<Option<[u8; N]>, String> {
        let mut buf = [0; N];
        let mut size = N as u32;
        let mut ty = 0;
        // SAFETY: buf has size bytes, the value name lives through the call.
        let rc = unsafe {
            RegQueryValueExW(
                self.0,
                wide(name).as_ptr(),
                null(),
                &mut ty,
                buf.as_mut_ptr(),
                &mut size,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        ok(rc)?;
        if ty != REG_BINARY || size as usize != N {
            return Err(format!("Unrecognized Windows {name} format."));
        }
        Ok(Some(buf))
    }
    fn set(&self, name: &str, value: Option<&[u8]>) -> Result<(), String> {
        let name = wide(name);
        // SAFETY: input buffers are live throughout the synchronous calls.
        unsafe {
            ok(match value {
                Some(v) => RegSetValueExW(
                    self.0,
                    name.as_ptr(),
                    0,
                    REG_BINARY,
                    v.as_ptr(),
                    v.len() as u32,
                ),
                None => RegDeleteValueW(self.0, name.as_ptr()),
            })
        }
    }
}

fn find_slot(root: &str, guid: [u8; 16]) -> Result<String, String> {
    let unknown = "Windows has no matching calibration record for this controller.";
    let root_key = Key::at(root, None, false)?.ok_or(unknown)?;
    let mut result = None;
    for id in root_key.children()? {
        if id.parse::<u32>().is_err() {
            continue;
        }
        let path = format!(r"{root}\{id}");
        let key = Key::at(&path, None, false)?.ok_or(unknown)?;
        if key.bytes("GUID")? == Some(guid) && result.replace(path).is_some() {
            return Err("Multiple matching records. No calibration changes allowed.".into());
        }
    }
    result.ok_or_else(|| unknown.into())
}

fn snapshot(
    slot: &str,
    controller: Controller,
    guid: [u8; 16],
    tx: Option<&Transaction>,
) -> Result<State, String> {
    let key = Key::at(slot, tx, false)?.ok_or("Windows controller record missing.")?;
    if key.bytes("GUID")? != Some(guid) {
        return Err("Controller identity changed. Check again.".into());
    }
    let mut state = State::defaults(controller, guid);
    let axes = format!(r"{slot}\Type\Axes");
    if let Some(parent) = Key::at(&axes, tx, false)? {
        for id in parent.children()? {
            let axis = Key::at(&format!(r"{axes}\{id}"), tx, false)?.ok_or("Axis disappeared.")?;
            if let Some(raw) = axis.bytes::<12>("Calibration")? {
                let index = id
                    .parse::<usize>()
                    .map_err(|_| "Unexpected Windows axis name.")?;
                if index.to_string() != id || index >= state.axes.len() {
                    return Err("Unsupported Windows calibration axis.".into());
                }
                state.axes[index] = Some(std::array::from_fn(|i| {
                    u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap())
                }));
            }
        }
    }
    state.validate()?;
    Ok(state)
}

pub(super) fn read(controller: Controller) -> Result<State, String> {
    let guid = directinput::active(controller)?;
    let root = format!(r"{ROOT}\VID_0738&PID_{:04X}\Calibration", controller.pid());
    let slot = find_slot(&root, guid)?;
    snapshot(&slot, controller, guid, None)
}

fn replace(slot: &str, before: &State, after: &State) -> Result<(), String> {
    before.validate()?;
    after.validate()?;
    if before.controller != after.controller || before.guid != after.guid {
        return Err("Wrong controller backup.".into());
    }
    let tx = Transaction::new()?;
    if snapshot(slot, before.controller, before.guid, Some(&tx))? != *before {
        return Err("Calibration changed since the last check. Review it again.".into());
    }
    for (i, value) in after.axes.iter().enumerate() {
        if before.axes[i] == *value {
            continue;
        }
        let path = format!(r"{slot}\Type\Axes\{i}");
        let key = Key::at(&path, Some(&tx), true)?.ok_or("Axis key missing. No values changed.")?;
        let raw = value.map(|v| v.map(u32::to_le_bytes).as_flattened().to_vec());
        key.set("Calibration", raw.as_deref())?;
    }
    if snapshot(slot, before.controller, before.guid, Some(&tx))? != *after {
        return Err("Windows calibration verification failed. Change canceled.".into());
    }
    tx.commit()
}

pub(super) fn change(before: &State, after: &State) -> Result<(), String> {
    if directinput::active(before.controller)? != before.guid {
        return Err("Controller changed. Check again.".into());
    }
    let root = format!(
        r"{ROOT}\VID_0738&PID_{:04X}\Calibration",
        before.controller.pid()
    );
    let slot = find_slot(&root, before.guid)?;
    replace(&slot, before, after)?;
    // SAFETY: documented reload notification takes a reserved zero.
    let result = unsafe { joyConfigChanged(0) };
    if snapshot(&slot, before.controller, before.guid, None)? != *after || result != 0 {
        return Err(
            "The change was committed but Windows could not confirm the refresh. Check again."
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows_calibration::backup;
    use std::time::{SystemTime, UNIX_EPOCH};
    // Create a unique disposable test key outside the real DirectInput tree.
    struct Scratch(String);
    impl Drop for Scratch {
        fn drop(&mut self) {
            assert!(self.0.starts_with(r"Software\RhinoCalibrationTest-"));
            assert_eq!(self.0.matches('\\').count(), 1);
            // SAFETY: this exact path was created exclusively for this test.
            unsafe {
                RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr());
            }
        }
    }
    fn create(path: &str) -> Key {
        let mut handle = null_mut();
        let mut created = 0;
        // SAFETY: creates only private HKCU test data with an owned handle.
        ok(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                null(),
                0,
                KEY_ALL_ACCESS,
                null(),
                &mut handle,
                &mut created,
            )
        })
        .unwrap();
        assert_eq!(created, REG_CREATED_NEW_KEY);
        Key(handle)
    }

    #[test]
    #[ignore = "writes only an isolated HKCU test fixture and removes it on exit"]
    fn isolated_transaction_roundtrip() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("RhinoCalibrationTest-{}-{stamp}", std::process::id());
        let path = format!(r"Software\{name}");
        drop(create(&path));
        let scratch = Scratch(path);
        let root = &scratch.0;
        let folder = std::env::temp_dir().join(name);
        let guid = [1u8; 16];
        let slot = format!(r"{root}\1");
        create(&slot).set("GUID", Some(&guid)).unwrap();
        let other = format!(r"{root}\0");
        create(&other).set("GUID", Some(&[2; 16])).unwrap();
        let other_axis = create(&format!(r"{other}\Type\Axes\0"));
        other_axis.set("Calibration", Some(&[3; 12])).unwrap();
        let original = [(0, 31198u32, 65535u32), (1, 32765, 65535), (5, 2047, 4095)];
        for (i, center, max) in original {
            let a = create(&format!(r"{slot}\Type\Axes\{i}"));
            a.set(
                "Calibration",
                Some([0, center, max].map(u32::to_le_bytes).as_flattened()),
            )
            .unwrap();
            a.set("Unrelated", Some(&[7])).unwrap();
        }
        assert_eq!(find_slot(root, guid).unwrap(), slot);
        let read = || snapshot(&slot, Controller::Stick, guid, None).unwrap();
        let before = read();
        assert_eq!(before.count(), 3);
        let defaults = State::defaults(Controller::Stick, guid);
        let apply = |a: &State, b: &State| replace(&slot, a, b);
        backup::apply(&folder, &before, None, apply).unwrap();
        assert_eq!(read(), defaults);
        let (backups, skipped) = backup::list(&folder, &defaults).unwrap();
        assert_eq!((backups.len(), skipped), (1, 0));
        // Two changes stage successfully. The missing twist key must abort both.
        let mut bad = before.clone();
        bad.axes[5] = None;
        let twist = format!(r"{slot}\Type\Axes\5");
        // SAFETY: removing a single disposable empty calibration fixture.
        ok(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&twist).as_ptr()) }).unwrap();
        assert!(apply(&defaults, &before).is_err());
        assert_eq!(read(), defaults);
        drop(create(&twist));
        assert!(apply(&before, &bad).is_err());
        std::thread::sleep(std::time::Duration::from_millis(25));
        backup::apply(&folder, &defaults, Some(&backups[0]), apply).unwrap();
        assert_eq!(read(), before);
        assert_eq!(backup::list(&folder, &before).unwrap().0.len(), 2);
        let x = Key::at(&format!(r"{slot}\Type\Axes\0"), None, false)
            .unwrap()
            .unwrap();
        assert_eq!(x.bytes("Unrelated").unwrap(), Some([7]));
        assert_eq!(other_axis.bytes("Calibration").unwrap(), Some([3; 12]));
        create(&format!(r"{root}\2"))
            .set("GUID", Some(&guid))
            .unwrap();
        assert!(find_slot(root, guid).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
        drop(x);
        drop(other_axis);
        drop(scratch);
    }
}
