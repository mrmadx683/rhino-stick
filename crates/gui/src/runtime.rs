//! Background engine thread and the snapshot the UI draws from.
//!
//! A worker thread owns both physical devices and reports their readings.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rhino_core::{mode_from_buttons, AxisSource, Capture, Inputs, ModeTracker, Profiles};
use rhino_input::{merge_report, Descriptors, DeviceKind, RhinoHid};

/// One in-progress calibration, for the progress bar.
#[derive(Debug, Clone)]
pub struct CalibrationState {
    pub source: AxisSource,
    pub seconds: f64,
    pub elapsed: f64,
    /// Recent samples, so the UI can show the sweep as it happens.
    pub live_min: i32,
    pub live_max: i32,
    pub live_value: i32,
}

impl CalibrationState {
    pub fn progress(&self) -> f32 {
        if self.seconds <= 0.0 {
            1.0
        } else {
            (self.elapsed / self.seconds).clamp(0.0, 1.0) as f32
        }
    }
}

/// Everything the UI needs to draw one frame of live data.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub devices_open: bool,
    /// Whether each controller main interface is currently present.
    pub stick: bool,
    pub throttle: bool,
    /// False until that controller sends its first report (it only talks on
    /// change), so the UI can say the readings are still the safe default.
    pub stick_synced: bool,
    pub throttle_synced: bool,
    /// Profile the dial currently selects, if a controller is talking (0 = M1).
    pub dial_slot: Option<usize>,
    /// Latest raw readings, in `AxisSource::ALL` order.
    pub raw: [i32; rhino_core::AxisSource::ALL.len()],
    pub filtered: [i32; rhino_core::AxisSource::ALL.len()],
    /// Raw merged physical button mask.
    pub buttons: u64,
    /// Physical hat switches as centidegrees (-1 = released), stick hat first.
    pub hats: [i16; rhino_core::PHYSICAL_POVS],
    pub error: Option<String>,
    pub calibration: Option<CalibrationState>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            devices_open: false,
            stick: false,
            throttle: false,
            stick_synced: false,
            throttle_synced: false,
            dial_slot: None,
            raw: [0; rhino_core::AxisSource::ALL.len()],
            filtered: [0; rhino_core::AxisSource::ALL.len()],
            buttons: 0,
            // A released hat, not "pressed north", so the panel reads correctly
            // before the first report arrives.
            hats: [rhino_core::POV_RELEASED; rhino_core::PHYSICAL_POVS],
            error: None,
            calibration: None,
        }
    }
}

/// State shared between the UI thread and the engine thread.
pub struct Shared {
    pub jitter: Mutex<crate::jitter::Monitor>,
    pub shortcuts: crate::shortcuts::Shared,
    profiles: Mutex<Profiles>,
    snapshot: Mutex<Snapshot>,
    quit: AtomicBool,
    /// Pending `(source, seconds)` calibration request.
    calibration_request: Mutex<Option<(AxisSource, f64)>>,
    /// Profiles produced by a finished calibration, picked up by the UI.
    calibrated: Mutex<Option<Profiles>>,
}

impl Shared {
    pub fn new(profiles: Profiles) -> Arc<Self> {
        Arc::new(Self {
            jitter: Default::default(),
            shortcuts: Default::default(),
            profiles: Mutex::new(profiles),
            snapshot: Mutex::new(Snapshot::default()),
            quit: AtomicBool::new(false),
            calibration_request: Mutex::new(None),
            calibrated: Mutex::new(None),
        })
    }

    pub fn profiles(&self) -> Profiles {
        self.profiles.lock().unwrap().clone()
    }

    pub fn set_profiles(&self, profiles: Profiles) {
        *self.profiles.lock().unwrap() = profiles;
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn request_quit(&self) {
        self.quit.store(true, Ordering::Relaxed);
    }

    pub fn request_calibration(&self, source: AxisSource, seconds: f64) {
        *self.calibration_request.lock().unwrap() = Some((source, seconds));
    }

    fn take_calibration(&self) -> Option<(AxisSource, f64)> {
        self.calibration_request.lock().unwrap().take()
    }

    /// Calibration results waiting to be adopted by the editor.
    pub fn take_calibrated(&self) -> Option<Profiles> {
        self.calibrated.lock().unwrap().take()
    }
}

pub fn spawn(shared: Arc<Shared>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("rhino-engine".to_string())
        .spawn(move || worker(shared))
        .expect("could not start the engine thread")
}

/// The two controllers plus their decode tables.
struct Devices {
    api: hidapi::HidApi,
    hid: RhinoHid,
    descriptors: Descriptors,
    inputs: Inputs,
    /// Whether each controller has sent a real report yet.
    ///
    /// The X-55 firmware ignores GET_REPORT(Input) and the throttle only talks
    /// when a control moves, so until the first report the cached state is just
    /// the safe default: levers closed, base controls at their minimum.
    stick_synced: bool,
    throttle_synced: bool,
    /// Last HID read error, surfaced to the UI instead of freezing values.
    io_error: Option<rhino_input::InputError>,
}

impl Devices {
    fn open() -> Result<Self, String> {
        let api = hidapi::HidApi::new().map_err(|e| format!("could not start hidapi: {e}"))?;
        let mut hid = RhinoHid::open_all(&api).map_err(|e| e.to_string())?;
        let descriptors =
            Descriptors::read(&mut hid).map_err(|e| format!("report descriptor: {e}"))?;
        Ok(Self {
            api,
            hid,
            descriptors,
            inputs: Inputs::default(),
            stick_synced: false,
            throttle_synced: false,
            io_error: None,
        })
    }

    fn poll(&mut self) {
        self.poll_with(|_, _, _| {});
    }

    fn poll_with(&mut self, mut report_ready: impl FnMut(&Inputs, bool, DeviceKind)) {
        for (kind, report) in self.hid.poll_main(&mut self.io_error) {
            merge_report(kind, &report, &self.descriptors, &mut self.inputs);
            let first = match kind {
                DeviceKind::Stick => !self.stick_synced,
                DeviceKind::Throttle => !self.throttle_synced,
            };
            match kind {
                DeviceKind::Stick => self.stick_synced = true,
                DeviceKind::Throttle => self.throttle_synced = true,
            }
            report_ready(&self.inputs, first, kind);
        }
    }

    #[cfg(not(windows))]
    fn sync_inputs(&mut self) -> bool {
        if self.api.refresh_devices().is_err() {
            return false;
        }
        let dropped = self.hid.drop_missing(&self.api);
        let added = match self.hid.rescan(&self.api) {
            Ok(n) => n,
            Err(e) => {
                // A failed rescan is usually transient (device mid-enumeration);
                // surface it rather than silently continuing with stale handles.
                if self.io_error.is_none() {
                    self.io_error = Some(e);
                }
                0
            }
        };
        added > 0 || dropped > 0
    }

    fn maintain(&mut self) -> bool {
        #[cfg(windows)]
        let changed = self.hid.sync_inputs(&self.api);
        #[cfg(not(windows))]
        let changed = self.sync_inputs();
        if changed {
            match Descriptors::read(&mut self.hid) {
                Ok(descriptors) => self.descriptors = descriptors,
                Err(e) => {
                    // Keep the old tables but flag the problem: publishing values
                    // decoded with stale offsets is worse than showing an error.
                    if self.io_error.is_none() {
                        self.io_error = Some(e);
                    }
                }
            }
            // Do not keep publishing an unplugged controller's last position.
            self.inputs = Inputs::default();
            self.stick_synced = false;
            self.throttle_synced = false;
            return true;
        }
        false
    }

    /// Raw readings in `AxisSource::ALL` order. Derived from `sample()` so the
    /// array can never drift out of sync with the enum (a hand-written list did).
    fn raw(&self) -> [i32; rhino_core::AxisSource::ALL.len()] {
        let inputs = &self.inputs;
        let mut out = [0i32; rhino_core::AxisSource::ALL.len()];
        for (slot, source) in rhino_core::AxisSource::ALL.iter().enumerate() {
            out[slot] = source.sample(inputs);
        }
        out
    }
}

fn worker(shared: Arc<Shared>) {
    let mut keys = crate::shortcuts::Dispatcher::default();
    let mut devices: Option<Devices> = None;
    let mut mode = ModeTracker::new(3);
    let mut last_maintenance = Instant::now();

    loop {
        if shared.quit.load(Ordering::Relaxed) {
            return;
        }

        if devices.is_none() {
            match Devices::open() {
                Ok(open) => {
                    *shared.snapshot.lock().unwrap() = Snapshot {
                        devices_open: true,
                        ..Snapshot::default()
                    };
                    devices = Some(open);
                }
                Err(message) => {
                    let mut snapshot = shared.snapshot.lock().unwrap();
                    snapshot.devices_open = false;
                    snapshot.error = Some(message);
                    drop(snapshot);
                    std::thread::sleep(Duration::from_millis(400));
                    continue;
                }
            }
        }

        if let Some((source, seconds)) = shared.take_calibration() {
            shared.jitter.lock().unwrap().interrupt();
            keys.reset();
            let devices = devices.as_mut().expect("opened above");
            calibrate(&shared, devices, source, seconds);
            continue;
        }

        // Hot-plug refresh, twice a second at most.
        if last_maintenance.elapsed() >= Duration::from_millis(500) {
            let devices = devices.as_mut().expect("opened above");
            if devices.maintain() {
                *shared.jitter.lock().unwrap() = Default::default();
                keys.reset();
                mode = ModeTracker::new(3);
            }
            last_maintenance = Instant::now();
        }
        let devices = devices.as_mut().expect("opened above");
        if devices.descriptors.is_empty() {
            // Keep our HID context while unplugged. Recreating it repeatedly
            // would enumerate the whole system, including the keyboard.
            keys.reset();
            shared.shortcuts.lock().unwrap().enabled = false;
            *shared.snapshot.lock().unwrap() = Snapshot {
                error: Some("Controllers disconnected".into()),
                ..Default::default()
            };
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }

        // Preserve short taps even when press and release share a HID batch.
        let stick_only = devices.descriptors.throttle.is_empty();
        let mut mapped = shared.shortcuts.lock().unwrap();
        let focused = crate::shortcuts::foreground(mapped.enabled);
        let slot = if stick_only {
            Some(0)
        } else {
            mode.position().map(usize::from)
        };
        let mut jitter = shared.jitter.lock().unwrap();
        devices.poll_with(|inputs, first, kind| {
            jitter.report(kind, inputs);
            let stable = stick_only || mode_from_buttons(inputs.buttons).map(usize::from) == slot;
            keys.update(&mut mapped, inputs, slot.filter(|_| stable), focused, first);
        });
        let filtered = jitter.tick(devices.raw());
        drop(jitter);
        // A dead handle (unplug) must not look like "no input": show it once.
        if let Some(e) = devices.io_error.take() {
            shared.jitter.lock().unwrap().interrupt();
            keys.reset();
            mapped.enabled = false;
            shared.snapshot.lock().unwrap().error = Some(format!("device read failed: {e}"));
        }
        let present = (
            !devices.descriptors.stick.is_empty(),
            !devices.descriptors.throttle.is_empty(),
        );

        mode.update(mode_from_buttons(devices.inputs.buttons));
        let slot = if stick_only {
            Some(0)
        } else {
            mode.position().map(usize::from)
        };
        let stable =
            stick_only || mode_from_buttons(devices.inputs.buttons).map(usize::from) == slot;
        keys.update(
            &mut mapped,
            &devices.inputs,
            slot.filter(|_| stable),
            focused,
            false,
        );
        drop(mapped);
        {
            let mut snapshot = shared.snapshot.lock().unwrap();
            if !snapshot.devices_open && (present.0 || present.1) {
                snapshot.devices_open = true;
                snapshot.error = None;
            }
            snapshot.dial_slot = slot;
            snapshot.raw = devices.raw();
            snapshot.filtered = filtered;
            snapshot.buttons = devices.inputs.buttons;
            snapshot.hats = devices.inputs.hats;
            snapshot.stick = present.0;
            snapshot.throttle = present.1;
            snapshot.stick_synced = devices.stick_synced;
            snapshot.throttle_synced = devices.throttle_synced;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

/// Record one control, then write the measured values into all three profiles.
fn calibrate(shared: &Shared, devices: &mut Devices, source: AxisSource, seconds: f64) {
    let profiles = shared.profiles();
    let binding = profiles
        .m1
        .axes
        .iter()
        .find(|binding| binding.source == source)
        .or_else(|| profiles.m2.axes.iter().find(|b| b.source == source))
        .or_else(|| profiles.m3.axes.iter().find(|b| b.source == source));

    let span = match binding {
        Some(binding) => (binding.config.raw_max - binding.config.raw_min).max(1),
        None => 1023,
    };

    // Let the device stream settle first so the capture does not begin with a
    // stale report from before the button was pressed.
    let warm = Instant::now() + Duration::from_millis(200);
    while Instant::now() < warm {
        devices.poll();
        std::thread::sleep(Duration::from_millis(2));
    }

    let mut capture = Capture::new(span);
    let start = Instant::now();
    let mut ticks = 0u32;
    loop {
        devices.poll();
        let raw = source.sample(&devices.inputs);
        capture.record(raw);
        ticks += 1;

        // ~30 Hz is enough for a progress bar, and keeps the lock cheap.
        if ticks.is_multiple_of(16) {
            let mut snapshot = shared.snapshot.lock().unwrap();
            snapshot.calibration = Some(CalibrationState {
                source,
                seconds,
                elapsed: start.elapsed().as_secs_f64(),
                live_min: capture.min().unwrap_or(raw),
                live_max: capture.max().unwrap_or(raw),
                live_value: raw,
            });
        }

        if start.elapsed().as_secs_f64() >= seconds {
            break;
        }
        // Closing the window must not be held hostage by a 15 s capture.
        if shared.quit.load(Ordering::Relaxed) {
            shared.snapshot.lock().unwrap().calibration = None;
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let valid = capture.is_valid();
    // Re-read the profiles: the user may have kept editing during the capture,
    // and those edits must not be overwritten by the copy we started with.
    let mut updated = shared.profiles();
    if valid {
        let mut touched = 0;
        for profile in [&mut updated.m1, &mut updated.m2, &mut updated.m3] {
            for binding in &mut profile.axes {
                if binding.source == source && capture.apply(&mut binding.config) {
                    touched += 1;
                }
            }
        }
        if touched > 0 {
            shared.set_profiles(updated.clone());
        }
    }

    let mut snapshot = shared.snapshot.lock().unwrap();
    snapshot.calibration = None;
    snapshot.raw = devices.raw();
    snapshot.buttons = devices.inputs.buttons;
    snapshot.hats = devices.inputs.hats;
    snapshot.error = None;
    if valid {
        *shared.calibrated.lock().unwrap() = Some(updated);
    } else {
        snapshot.error = Some(format!(
            "{} barely moved (span {}) - capture discarded, previous values kept",
            source.label(),
            capture.span()
        ));
    }
}
