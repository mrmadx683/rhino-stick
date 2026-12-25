//! Per-instance X-55 setup. Only the final driver selection runs elevated.
use eframe::egui;
use std::{
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

extern "C" {
    fn rhino_driver(slot: u32, action: u32, token: *const u16, out: *mut u16, capacity: u32)
        -> u32;
    fn rhino_elevate(args: *const u16) -> u32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn native(slot: u32, action: u32, token: &str) -> Result<String, u32> {
    let mut out = [0u16; 2048];
    // SAFETY: terminated input and writable UTF-16 buffer live for the call.
    let code = unsafe {
        rhino_driver(
            slot,
            action,
            wide(token).as_ptr(),
            out.as_mut_ptr(),
            out.len() as u32,
        )
    };
    if code != 0 {
        return Err(code);
    }
    Ok(String::from_utf16_lossy(
        out.split(|x| *x == 0).next().unwrap_or_default(),
    ))
}
fn safe(s: &str) -> bool {
    s.len() < 640
        && s.split('|').count() == 5
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || br"\|&_.-".contains(&b))
}
pub fn dispatch() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--x55-driver")) {
        return;
    }
    let args: Vec<_> = args.filter_map(|s| s.into_string().ok()).collect();
    let mut code = 87;
    if let [s, a, t] = args.as_slice() {
        if let (Ok(slot @ 0..=5), Ok(action @ 3..=4)) = (s.parse(), a.parse()) {
            if safe(t) {
                code = native(slot, action, t).err().unwrap_or(0);
            }
        }
    }
    std::process::exit(code as i32)
}

fn root(slot: u32) -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::other("Local app data unavailable"))?;
    Ok(PathBuf::from(base)
        .join("Rhino")
        .join("DriverBackups")
        .join(slot.to_string()))
}

fn tree(src: &Path, dst: &Path, copy: bool) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if fs::symlink_metadata(&from)?.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Unexpected link in driver package"));
        }
        if entry.file_type()?.is_dir() {
            if copy {
                fs::create_dir(&to)?;
            }
            tree(&from, &to, copy)?;
        } else if copy {
            let mut file = fs::File::create_new(to)?;
            io::copy(&mut fs::File::open(from)?, &mut file)?;
            file.sync_all()?;
        } else if fs::read(from)? != fs::read(to)? {
            return Err(io::Error::other(
                "Saved package does not match the Windows Driver Store",
            ));
        }
    }
    Ok(())
}
fn verify(dir: &Path, token: &str, source: &str) -> io::Result<()> {
    if fs::read_to_string(dir.join("binding.txt"))? != token
        || !safe(token)
        || fs::read_to_string(dir.join("binding.crc"))?
            != format!("{:08x}", crc32fast::hash(token.as_bytes()))
    {
        return Err(io::Error::other("Backup record mismatch"));
    }
    if !source.is_empty() {
        let inf = Path::new(source);
        if !inf.is_file() {
            return Err(io::Error::other("Original driver missing"));
        }
        tree(
            inf.parent()
                .ok_or_else(|| io::Error::other("Invalid package"))?,
            &dir.join("package"),
            false,
        )?;
    }
    Ok(())
}
fn save(base: &Path, token: &str, source: &str) -> io::Result<PathBuf> {
    use io::Write;
    fs::create_dir_all(base)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let dir = base.join(format!("{stamp:032}"));
    fs::create_dir(&dir)?;
    if !source.is_empty() {
        let package = dir.join("package");
        fs::create_dir(&package)?;
        tree(
            Path::new(source)
                .parent()
                .ok_or_else(|| io::Error::other("No package folder"))?,
            &package,
            true,
        )?;
    }
    let mut checksum = fs::File::create_new(dir.join("binding.crc"))?;
    checksum.write_all(format!("{:08x}", crc32fast::hash(token.as_bytes())).as_bytes())?;
    checksum.sync_all()?;
    let mut file = fs::File::create_new(dir.join("binding.txt"))?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    verify(&dir, token, source)?;
    Ok(dir)
}

#[derive(Clone)]
struct Job {
    slot: u32,
    token: String,
    backup: Option<PathBuf>,
}
struct Row {
    label: String,
    job: Option<Job>,
}
fn blocked(label: impl Into<String>) -> Row {
    Row {
        label: label.into(),
        job: None,
    }
}
fn message(n: u32) -> String {
    match n {
        1168 => "Not connected".into(),
        52 => "Multiple matches. Connect one at a time.".into(),
        183 => "Custom USB registration. Left alone.".into(),
        1223 => "Windows approval cancelled.".into(),
        3010 => "Reconnect this controller, then rescan. Windows may require a restart.".into(),
        _ => format!(
            "Windows error {n:#x} · {}",
            io::Error::from_raw_os_error(n as i32)
        ),
    }
}
fn restore_job(slot: u32, identity: &str, base: &Path) -> Result<Option<Job>, String> {
    if !base.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let mut dirs = fs::read_dir(base)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect::<Vec<_>>();
    dirs.sort();
    for dir in dirs.into_iter().rev() {
        let Ok(token) = fs::read_to_string(dir.join("binding.txt")) else {
            continue;
        };
        if !safe(&token)
            || !token
                .get(..identity.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(identity))
        {
            continue;
        }
        let source = native(slot, 2, &token).map_err(message)?;
        verify(&dir, &token, &source).map_err(|e| e.to_string())?;
        return Ok(Some(Job {
            slot,
            token,
            backup: Some(dir),
        }));
    }
    Ok(None)
}
fn inspect(slot: u32) -> Row {
    let raw = match native(slot, 0, "") {
        Ok(v) => v,
        Err(e) => return blocked(message(e)),
    };
    let f = raw.split('|').collect::<Vec<_>>();
    if f.len() != 8 {
        return blocked("Unexpected device properties");
    }
    let current = format!("{}  ·  {}", f[2], f[3]);
    let Ok(base) = root(slot) else {
        return blocked("Cannot find backup folder");
    };
    let token = f[..5].join("|");
    if !safe(&token) {
        return blocked("Unsupported device identifier");
    }
    let label = match f[5] {
        "restart" => return blocked(format!("Reconnect and rescan · {current} · code {}", f[7])),
        "ready" => {
            let label = format!("Ready  ·  {current}");
            return match restore_job(slot, &format!("{}|{}|", f[0], f[1]), &base) {
                Ok(job) => Row { label, job },
                Err(e) => blocked(format!("{label} · Rollback unavailable · {e}")),
            };
        }
        "missing" => "No driver · Install WinUSB".into(),
        "guid" => "WinUSB needs interface registration".into(),
        "legacy" => format!("Saitek  ·  {current} · code {}", f[7]),
        _ => return blocked(format!("Unsupported  ·  {current} · code {}", f[7])),
    };
    if let Err(e) = native(slot, 1, &token) {
        return blocked(format!(
            "{label} · Cannot verify both drivers · {}",
            message(e)
        ));
    }
    Row {
        label,
        job: Some(Job {
            slot,
            token,
            backup: None,
        }),
    }
}

fn apply(job: Job) -> Result<String, String> {
    let base = root(job.slot).map_err(|e| e.to_string())?;
    change(job, &base, native, |args| {
        // SAFETY: args is terminated and retained until the helper exits.
        unsafe { rhino_elevate(args.as_ptr()) }
    })
}

fn change(
    job: Job,
    base: &Path,
    query: impl Fn(u32, u32, &str) -> Result<String, u32>,
    elevate: impl Fn(&[u16]) -> u32,
) -> Result<String, String> {
    let slot = job.slot;
    let token = &job.token;
    let undo = job.backup.is_some();
    let action = if undo { 2 } else { 1 };
    if !safe(token) {
        return Err("Invalid device record".into());
    }
    let source = query(slot, action, token).map_err(message)?;
    if let Some(dir) = job.backup {
        verify(&dir, token, &source).map_err(|e| e.to_string())?;
    } else {
        save(base, token, &source).map_err(|e| format!("Backup failed · {e}"))?;
    }
    let args = wide(&format!("--x55-driver {slot} {} \"{token}\"", action + 2));
    let code = elevate(&args);
    if code != 0 {
        return Err(message(code));
    }
    for _ in 0..12 {
        thread::sleep(Duration::from_millis(350));
        if let Ok(raw) = query(slot, 0, "") {
            if matches_result(&raw, token, undo) {
                return Ok(if undo {
                    "Original binding restored."
                } else {
                    "Microsoft driver active. Backup verified."
                }
                .into());
            }
        }
    }
    Err(message(3010))
}
fn matches_result(raw: &str, token: &str, undo: bool) -> bool {
    let f = raw.split('|').collect::<Vec<_>>();
    let t = token.split('|').collect::<Vec<_>>();
    if f.len() != 8 || t.len() != 5 || f[..2] != t[..2] {
        return false;
    }
    if undo {
        f[..5] == t[..] && matches!(f[5], "legacy" | "missing" | "guid")
    } else {
        f[5] == "ready"
    }
}

#[derive(Default)]
pub struct Panel {
    visible: bool,
    rows: Vec<Row>,
    note: String,
    pending: Option<thread::JoinHandle<(String, Vec<Row>)>>,
}
impl Panel {
    pub fn open(&mut self) {
        self.visible = true;
        self.start(None);
    }
    fn start(&mut self, job: Option<Job>) {
        if self.pending.is_some() {
            return;
        }
        self.note = if job.is_some() {
            "Verifying backup and driver selection. Keep the controller connected…"
        } else {
            "Checking Windows drivers… "
        }
        .into();
        self.pending = Some(thread::spawn(move || {
            let note = job
                .map(|j| apply(j).unwrap_or_else(|e| e))
                .unwrap_or_default();
            (note, (0..6).map(inspect).collect())
        }));
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        if self.pending.as_ref().is_some_and(|p| p.is_finished()) {
            (self.note, self.rows) =
                self.pending.take().unwrap().join().unwrap_or_else(|_| {
                    ("Scan interrupted. Rescan to check Windows.".into(), vec![])
                });
        }
        if !self.visible {
            return;
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        let mut open = true;
        egui::Window::new("Native driver setup").open(&mut open).default_width(640.).vscroll(true).collapsible(false).show(ctx,|ui|{
            ui.label("Close games and stop shortcuts first. Each change affects one interface. Rhino saves a verified local backup before switching. Approve the Windows prompt to continue.");
            ui.add_space(6.);
            let mut next=None;
            ui.add_enabled_ui(self.pending.is_none(),|ui|{
                for (i,row) in self.rows.iter().enumerate(){
                    if i%3==0{
                        ui.separator();
                        ui.colored_label(crate::AQUA,if i==0{"X-55 STICK"}else{"X-55 THROTTLE"});
                    }
                    let (name,target)=[("Game input","Microsoft HID"),("Hardware curves","WinUSB"),("LEDs & control","Microsoft HID")][i%3];
                    ui.horizontal(|ui|{
                        ui.vertical(|ui|{
                            ui.strong(format!("MI_0{}    {name}   ·   {target}",i%3));
                            ui.label(&row.label);
                        });
                        if let Some(job)=&row.job{
                            let undo=job.backup.is_some();
                            let old=job.token.split('|').nth(2).unwrap_or_default();
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                                let label=if undo{format!("Roll back · {old}")}else{format!("Set up {target}")};
                                if ui.button(label).clicked(){next=Some(job.clone())}
                            });
                        }
                    });
                }
            });
            if let Some(job)=next{self.start(Some(job));}
            ui.separator();
            ui.label("Rollback uses the original USB port and installed package. A blocked Saitek driver can stop working again. Rolling back to “none” removes the WinUSB binding and resets that interface’s settings.");
            ui.weak(r"Backups   %LOCALAPPDATA%\Rhino\DriverBackups");
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(self.pending.is_none(),egui::Button::new("Rescan")).clicked(){self.start(None);}
                if self.pending.is_some(){ui.spinner();}
                ui.colored_label(crate::GOLD,&self.note);
            });
        });
        self.visible = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires both native X-55 controllers and staged original packages"]
    fn live_candidates() {
        for slot in 0..6 {
            let row = native(slot, 0, "");
            println!("{slot} {row:?}");
            let row = row.unwrap();
            let f: Vec<_> = row.split('|').collect();
            assert_eq!(f[5], "ready");
            let inf = std::env::var(format!("RHINO_OLD_{slot}")).unwrap();
            let record = format!(
                "{}|{}|{}|0",
                f[..2].join("|"),
                inf,
                if slot % 3 == 0 {
                    "7.0.55.13"
                } else {
                    "7.0.53.6"
                }
            );
            assert!(safe(&record));
            let source = native(slot, 2, &record).unwrap();
            println!("Source {source}");
            assert!(Path::new(&source).is_file());
            let temp =
                std::env::temp_dir().join(format!("rhino-probe-{}-{slot}", std::process::id()));
            let dir = save(&temp, &record, &source).unwrap();
            verify(&dir, &record, &source).unwrap();
            fs::remove_dir_all(&temp).unwrap();
            if std::env::var_os("RHINO_VERIFY_IMPORT").is_some() && slot % 3 != 0 {
                let job = inspect(slot).job.expect("missing rollback");
                assert_eq!(job.token, record);
                assert!(job.backup.is_some());
            }
            assert!(native((slot + 1) % 6, 2, &record).is_err());
        }
    }

    #[test]
    fn simulated_switch_and_rollback() {
        let root = std::env::temp_dir().join(format!(
            "rhino-setup-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let package = root.join("source");
        fs::create_dir(&package).unwrap();
        let inf = package.join("x.inf");
        fs::write(&inf, "driver").unwrap();
        let token = "device|rev|oem5.inf|1.2.3.4|0";
        let base = root.join("backups");
        let job = Job {
            slot: 1,
            token: token.into(),
            backup: None,
        };
        let setup = |_: u32, action: u32, _: &str| match action {
            1 | 2 => Ok(inf.to_string_lossy().into_owned()),
            0 => Ok("device|rev|winusb.inf|10|1|ready||0".into()),
            _ => panic!(),
        };
        assert!(change(job.clone(), &inf, setup, |_| panic!("backup failed")).is_err());
        assert!(change(
            job.clone(),
            &base,
            |_, _, _| Err(5),
            |_| panic!("failed preflight")
        )
        .is_err());
        assert!(change(job.clone(), &base, setup, |args| {
            let dir = fs::read_dir(&base).unwrap().next().unwrap().unwrap().path();
            verify(&dir, token, inf.to_str().unwrap()).unwrap();
            assert!(String::from_utf16_lossy(args).contains("--x55-driver 1 3 "));
            0
        })
        .is_ok());
        let dir = fs::read_dir(&base).unwrap().next().unwrap().unwrap().path();
        let undo = Job {
            backup: Some(dir.clone()),
            ..job
        };
        assert!(change(
            undo.clone(),
            &base,
            |s, a, t| if a == 0 {
                Ok(format!("{token}|legacy||0"))
            } else {
                setup(s, a, t)
            },
            |args| {
                assert!(String::from_utf16_lossy(args).contains("--x55-driver 1 4 "));
                0
            }
        )
        .is_ok());
        fs::write(dir.join("package/x.inf"), "corrupt").unwrap();
        assert!(change(undo, &base, setup, |_| panic!("broken backup")).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn refuse_wrong_device_or_pending_restart() {
        let token = "a|b|none|0|0";
        assert!(!safe("a|b|oem1.inf\"|0|0"));
        assert!(!matches_result("c|b|winusb.inf|2|1|ready||0", token, false));
        assert!(!matches_result(
            "a|b|winusb.inf|2|1|restart||0",
            token,
            false
        ));
        assert!(matches_result("a|b|none|0|0|missing||28", token, true));
        assert!(!matches_result("a|b|none|0|1|missing||28", token, true));
    }
}
