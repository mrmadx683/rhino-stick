//! A backup contains calibration triples, never executable registry paths.
use super::State;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    state: State,
    crc32: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Backup {
    path: PathBuf,
    pub state: State,
}

pub(super) fn folder(s: &State) -> Result<PathBuf, String> {
    let base =
        std::env::var_os("LOCALAPPDATA").ok_or("Cannot locate the local application folder.")?;
    Ok(PathBuf::from(base)
        .join("Rhino")
        .join("WindowsCalibration")
        .join(format!(
            "{}-{:032x}",
            s.controller.label(),
            u128::from_be_bytes(s.guid)
        )))
}

fn checksum(state: &State) -> Result<u32, String> {
    let data = serde_json::to_vec(state).map_err(|e| e.to_string())?;
    Ok(crc32fast::hash(&data))
}

impl Backup {
    pub fn label(&self) -> String {
        let name = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let date = name
            .get(..19)
            .unwrap_or(&name)
            .replace('_', " ")
            .replace('.', ":");
        let n = self.state.count();
        if n == 0 {
            format!("{date}   Defaults")
        } else {
            format!("{date}   {n} custom axes")
        }
    }
    fn load(path: &Path, current: &State) -> Result<Self, String> {
        let info = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !info.is_file() || info.len() > 4096 {
            return Err("Invalid calibration backup file.".into());
        }
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        let record: Record =
            serde_json::from_slice(&bytes).map_err(|_| "Unreadable calibration backup.")?;
        let state = record.state;
        state.validate()?;
        if record.version != 1
            || record.crc32 != checksum(&state)?
            || state.guid != current.guid
            || state.controller != current.controller
        {
            return Err("Backup is damaged or belongs to a different controller.".into());
        }
        Ok(Self {
            state,
            path: path.to_owned(),
        })
    }
    pub fn recheck(&self, current: &State) -> Result<State, String> {
        let verified = Self::load(&self.path, current)?;
        if verified != *self {
            return Err("Backup changed since review.".into());
        }
        Ok(verified.state)
    }
}

pub(super) fn list(dir: &Path, current: &State) -> Result<(Vec<Backup>, usize), String> {
    let mut valid = vec![];
    let mut skipped = 0;
    if dir.try_exists().map_err(|e| e.to_string())? {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_none_or(|v| v != "json") {
                continue;
            }
            match Backup::load(&path, current) {
                Ok(item) => valid.push(item),
                Err(_) => skipped += 1,
            }
        }
        valid.sort_by(|a, b| b.path.cmp(&a.path));
    }
    Ok((valid, skipped))
}

fn save(dir: &Path, state: &State) -> Result<Backup, String> {
    state.validate()?;
    let mut now = Default::default();
    // SAFETY: writes a single caller-owned SYSTEMTIME.
    unsafe { GetLocalTime(&mut now) };
    let path = dir.join(format!(
        "{:04}-{:02}-{:02}_{:02}.{:02}.{:02}.{:03}.json",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
    ));
    let record = Record {
        version: 1,
        state: state.clone(),
        crc32: checksum(state)?,
    };
    let bytes = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut file = fs::File::create_new(&path).map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| e.to_string())?;
    drop(file);
    let saved = Backup {
        path,
        state: state.clone(),
    };
    saved.recheck(state)?;
    Ok(saved)
}

pub(super) fn apply(
    dir: &Path,
    current: &State,
    restore: Option<&Backup>,
    change: impl FnOnce(&State, &State) -> Result<(), String>,
) -> Result<String, String> {
    let next = match restore {
        Some(b) => b.recheck(current)?,
        None => State::defaults(current.controller, current.guid),
    };
    if &next == current {
        return Err("These settings are already active.".into());
    }
    let saved = save(dir, current).map_err(|e| format!("Backup failed. No changes made. {e}"))?;
    change(current, &next)?;
    let action = if restore.is_some() {
        "restored"
    } else {
        "reset"
    };
    Ok(format!(
        "Windows calibration {action} and verified. Previous settings saved as {}.",
        saved.label()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows_calibration::Controller;
    fn sample() -> State {
        let mut state = State::defaults(Controller::Stick, [1; 16]);
        state.axes[0] = Some([0, 31198, 65535]);
        state
    }
    fn scratch(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("rhino-calibration-{name}-{stamp}"))
    }
    #[test]
    fn persists_before_change_and_refuses_overwrite_if_save_fails() {
        let dir = scratch("save");
        let current = sample();
        apply(&dir, &current, None, |before, after| {
            let items = list(&dir, before).unwrap().0;
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].recheck(before).unwrap(), current);
            assert_eq!(after.count(), 0);
            Ok(())
        })
        .unwrap();
        let file = list(&dir, &current).unwrap().0[0].path.clone();
        assert!(apply(&file, &current, None, |_, _| panic!(
            "write after failed backup"
        ))
        .is_err());
        assert!(apply(
            &dir,
            &current,
            Some(&list(&dir, &current).unwrap().0[0]),
            |_, _| panic!("unnecessary write")
        )
        .is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_corrupt_replaced_or_cross_device_backups() {
        let dir = scratch("corrupt");
        let current = sample();
        let b = save(&dir, &current).unwrap();
        let default = State::defaults(Controller::Stick, current.guid);
        for wrong in [
            State::defaults(Controller::Throttle, current.guid),
            State::defaults(Controller::Stick, [2; 16]),
        ] {
            assert_eq!(list(&dir, &wrong).unwrap(), (vec![], 1));
            assert!(b.recheck(&wrong).is_err());
        }
        let mut edited = current.clone();
        edited.axes[0] = Some([0, 30000, 65535]);
        let mut record = Record {
            version: 1,
            state: edited.clone(),
            crc32: checksum(&current).unwrap(),
        };
        fs::write(&b.path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(Backup::load(&b.path, &current).is_err());
        record.crc32 = checksum(&edited).unwrap();
        fs::write(&b.path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(apply(&dir, &default, Some(&b), |_, _| panic!(
            "replaced after review"
        ))
        .is_err());
        fs::write(&b.path, b"{").unwrap();
        assert_eq!(list(&dir, &current).unwrap(), (vec![], 1));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_unexpected_axis_and_malformed_limits() {
        let mut s = sample();
        s.axes[2] = Some([0, 128, 255]);
        assert!(s.validate().is_err());
        s.controller = Controller::Throttle;
        assert!(s.validate().is_err());
        s.axes[0] = Some([0, 512, 1023]);
        assert!(s.validate().is_ok());
        s.axes[2] = Some([0, 0, 255]);
        assert!(s.validate().is_err());
    }
}
