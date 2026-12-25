//! User-defined keyboard chords. Only the focused editor records keys.
//! The HID worker dispatches edges even when the window is minimized.
mod editor;
#[cfg(test)]
mod tests;
pub use editor::Editor;
use eframe::egui::Key;
use rhino_core::Inputs;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const N: usize = 57;
const DIAL: u64 = 7 << 45;
const LABELS: [&str; N] = [
    "Trigger",
    "A",
    "B",
    "C",
    "D",
    "Pinky",
    "H1 · 1",
    "H1 · 2",
    "H1 · 3",
    "H1 · 4",
    "H2 · 1",
    "H2 · 2",
    "H2 · 3",
    "H2 · 4",
    "E",
    "F push",
    "G push",
    "H",
    "I",
    "SW 1",
    "SW 2",
    "SW 3",
    "SW 4",
    "SW 5",
    "SW 6",
    "TGL 1 up",
    "TGL 1 down",
    "TGL 2 up",
    "TGL 2 down",
    "TGL 3 up",
    "TGL 3 down",
    "TGL 4 up",
    "TGL 4 down",
    "H3 · 1",
    "H3 · 2",
    "H3 · 3",
    "H3 · 4",
    "H4 · 1",
    "H4 · 2",
    "H4 · 3",
    "H4 · 4",
    "K1 up",
    "K1 down",
    "Scroll forward",
    "Scroll back",
    "M1",
    "M2",
    "M3",
    "SBK",
    "Hat north",
    "Hat NE",
    "Hat east",
    "Hat SE",
    "Hat south",
    "Hat SW",
    "Hat west",
    "Hat NW",
];

fn control_mask(inputs: &Inputs) -> u64 {
    let mut bits = inputs.buttons & !DIAL & ((1 << 49) - 1);
    if inputs.hats[0] >= 0 {
        bits |= 1 << (49 + inputs.hats[0] / 4500);
    }
    bits
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Chord {
    key: String,
    ctrl: bool,
    shift: bool,
    alt: bool,
}

impl Chord {
    fn label(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl + ")
        }
        if self.shift {
            s.push_str("Shift + ")
        }
        if self.alt {
            s.push_str("Alt + ")
        }
        s.push_str(&self.key);
        s
    }

    fn code(&self) -> Option<u16> {
        use Key::*;
        let key = Key::from_name(&self.key)?;
        if (self.alt && matches!(key, F4 | Tab | Escape))
            || (self.ctrl && (key == Escape || (self.alt && key == Delete)))
        {
            return None;
        }
        Some(match key {
            Tab => 9,
            Enter => 13,
            Space => 32,
            PageUp => 33,
            PageDown => 34,
            End => 35,
            Home => 36,
            ArrowLeft => 37,
            ArrowUp => 38,
            ArrowRight => 39,
            ArrowDown => 40,
            Insert => 45,
            Delete => 46,
            Semicolon | Colon => 186,
            Equals | Plus => 187,
            Comma => 188,
            Minus => 189,
            Period => 190,
            Slash | Questionmark => 191,
            Backtick => 192,
            OpenBracket | OpenCurlyBracket => 219,
            Backslash | Pipe => 220,
            CloseBracket | CloseCurlyBracket => 221,
            Quote => 222,
            _ => {
                let name = key.name();
                if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
                    name.as_bytes()[0] as u16
                } else {
                    111 + name
                        .strip_prefix('F')?
                        .parse::<u16>()
                        .ok()
                        .filter(|f| (1..=24).contains(f))?
                }
            }
        })
    }
}

type Table = Vec<[Option<Chord>; 3]>;
pub type Shared = Mutex<State>;

#[derive(Default)]
pub struct State {
    pub enabled: bool,
    tap_only: bool,
    target: Option<u32>,
    table: Table,
    last_press: Option<(usize, Option<usize>)>,
    error: Option<String>,
}

impl State {
    pub fn target_active(&self, foreground: Option<u32>) -> bool {
        self.enabled && self.target.is_some() && self.target == foreground
    }
}

#[derive(Default)]
pub struct Dispatcher {
    previous: u64,
    initialized: bool,
    active: u64,
    context: Option<(u32, usize)>,
    down: Vec<u16>,
    taps: Vec<(usize, Instant)>,
    retry_at: Option<Instant>,
}

impl Dispatcher {


    fn edges(
        &mut self,
        state: &mut State,
        mask: u64,
        slot: Option<usize>,
        pid: Option<u32>,
        first: bool,
    ) -> Vec<u16> {
        let rising = mask & !self.previous;
        let new = if first || !self.initialized {
            0
        } else {
            rising
        };
        self.previous = mask;
        self.initialized = true;
        if rising != 0 && pid.is_none() {
            state.last_press = Some((rising.trailing_zeros() as usize, slot));
        }
        if !state.enabled {
            state.target = None;
        }
        let context = pid
            .zip(slot)
            .filter(|(p, _)| state.enabled && state.target.is_none_or(|t| t == *p));
        if context != self.context {
            self.active = 0;
            self.taps.clear();
            self.context = context;
        }
        let Some((p, mode)) = context else {
            return Vec::new();
        };
        if state.tap_only {
            // A latching switch or a lost release report must not keep the
            // simulated keyboard key down in tap mode.
            let now = Instant::now();
            self.taps
                .retain(|&(id, until)| until > now && new & (1 << id) == 0);
            let mut rising = new;
            while rising != 0 {
                self.taps.push((
                    rising.trailing_zeros() as usize,
                    now + Duration::from_millis(80),
                ));
                rising &= rising - 1;
            }
            self.active = self
                .taps
                .iter()
                .fold(0u64, |bits, &(id, _)| bits | (1 << id));
        } else {
            self.active = (self.active | new) & mask;
        }
        let mut keys = Vec::new();
        let mut active = self.active;
        while active != 0 {
            let id = active.trailing_zeros() as usize;
            active &= active - 1;
            if let Some(Some(chord)) = state.table.get(id).map(|row| &row[mode]) {
                if let Some(key) = chord.code() {
                    state.target = Some(p);
                    for (on, k) in [
                        (chord.ctrl, 17),
                        (chord.shift, 16),
                        (chord.alt, 18),
                        (true, key),
                    ] {
                        if on && !keys.contains(&k) {
                            keys.push(k);
                        }
                    }
                }
            }
        }
        // Release main keys before shared modifiers, regardless of button order.
        keys.sort_by_key(|k| !(16..=18).contains(k));
        keys
    }

    pub fn update(
        &mut self,
        state: &mut State,
        inputs: &Inputs,
        slot: Option<usize>,
        pid: Option<u32>,
        first: bool,
    ) {
        if let Some(deadline) = self.retry_at {
            state.enabled = false;
            if Instant::now() >= deadline {
                self.reset();
            }
            return;
        }
        let next = self.edges(state, control_mask(inputs), slot, pid, first);
        if let Some((_, mode)) = &mut state.last_press {
            if mode.is_none() {
                *mode = rhino_core::mode_from_buttons(inputs.buttons).map(usize::from);
            }
        }
        if self.down == next {
            return;
        }
        if !self.transition(&next, send) {
            state.enabled = false;
            state.error=Some("Windows could not deliver a shortcut. Output paused. Check that Rhino and the game run at the same privilege level.".into());
            self.reset();
        }
    }

    fn transition(&mut self, next: &[u16], mut emit: impl FnMut(u16, bool) -> bool) -> bool {
        let mut released = true;
        for i in (0..self.down.len()).rev() {
            let key = self.down[i];
            if !next.contains(&key) {
                if emit(key, false) {
                    self.down.remove(i);
                } else {
                    // Keep this release pending. Always attempt the remaining
                    // keys, particularly Ctrl, Shift and Alt.
                    released = false;
                }
            }
        }
        if !released {
            return false;
        }
        for &key in next {
            if !self.down.contains(&key) {
                if !emit(key, true) {
                    return false;
                }
                self.down.push(key);
            }
        }
        self.down.copy_from_slice(next);
        true
    }

    pub fn reset(&mut self) {
        self.retry_at = if self.transition(&[], send) {
            None
        } else {
            Some(Instant::now() + Duration::from_millis(100))
        };
        self.initialized = false;
        self.active = 0;
        self.context = None;
        self.taps.clear();
    }
}

impl Drop for Dispatcher {
    fn drop(&mut self) {
        self.reset();
        for _ in 0..3 {
            if self.down.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            self.reset();
        }
    }
}

#[cfg(windows)]
pub fn foreground(enabled: bool) -> Option<u32> {
    if !enabled {
        return None;
    }
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let mut pid = 0;
    // SAFETY: the output parameter is valid and a missing window returns zero.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
    }
    (pid != 0 && pid != std::process::id()).then_some(pid)
}

#[cfg(windows)]
fn send(key: u16, pressed: bool) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    // SAFETY: virtual keys come from the allowlist above. The INPUT union holds
    // the keyboard member and remains valid for this synchronous call.
    unsafe {
        let scan = MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC_EX);
        let mut flags = if pressed { 0 } else { KEYEVENTF_KEYUP };
        if scan != 0 {
            flags |= KEYEVENTF_SCANCODE;
        }
        if scan >> 8 == 0xe0 {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: if scan == 0 { key } else { 0 },
                    wScan: (scan & 255) as u16,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) == 1
    }
}

#[cfg(not(windows))]
pub fn foreground(_: bool) -> Option<u32> {
    None
}
#[cfg(not(windows))]
fn send(_: u16, _: bool) -> bool {
    false
}
