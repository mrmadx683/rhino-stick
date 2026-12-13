//! Pure engine for the X-55 Rhino H.O.T.A.S. bridge: profile schema,
//! axis calibration + curve pipeline, and mode-dial debounce.

pub mod calibrate;
pub mod engine;
pub mod native;

pub use calibrate::Capture;
pub use engine::{Engine, Frame, VIRTUAL_AXES, VIRTUAL_BUTTONS, VIRTUAL_POVS};

/// Stick buttons that exist physically on the X-55 grip.
///
/// The HID descriptor declares 17 one-bit buttons (bits 48..64), but **15, 16
/// and 17 are manufacturing headroom, not wired controls**. Measured: bit 63
/// (button 16) reads `1` at rest while 15 and 17 read `0`, i.e. an unwritten bit
/// that happens to sit high. Publishing them would hand games a permanently
/// stuck button, so the merged mask stops at 14.
pub const STICK_BUTTON_COUNT: u32 = 14;

/// Throttle buttons, all physically present.
pub const THROTTLE_BUTTON_COUNT: u32 = 35;

/// Total physical buttons the two devices produce after dropping the stick's
/// phantom buttons. Bounds the `from` side of a button mapping.
pub const PHYSICAL_BUTTONS: u32 = STICK_BUTTON_COUNT + THROTTLE_BUTTON_COUNT;

use serde::{Deserialize, Serialize};

/// Curve applied after deadzone, before output range scaling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    /// Identity (linear).
    Linear,
    /// `sign(x) * |x|^power` — power > 1 sharpens the center, < 1 flattens it.
    Exponential { power: f64 },
    /// Sum of `coeffs[i] * x^(i+1)` for odd-symmetric shaping; coeffs[0] is the linear term.
    Polynomial { coeffs: Vec<f64> },
}

impl Curve {
    pub fn apply(&self, x: f64) -> f64 {
        match self {
            Curve::Linear => x,
            Curve::Exponential { power } => {
                // `0.0.powf(negative)` is +inf, and `sign * inf` at x == 0 is
                // NaN, which would otherwise leak out of the pipeline. Clamp the
                // power at load time (see `AxisConfig::validate`) and guard the
                // origin here so a hand-edited profile cannot produce non-finite
                // output for any backend to sanitize later.
                let sign = x.signum();
                if x == 0.0 || !power.is_finite() {
                    return 0.0;
                }
                (sign * x.abs().powf(*power)).clamp(-1.0, 1.0)
            }
            Curve::Polynomial { coeffs } => {
                // Evaluate odd-symmetric polynomial: sum c_i * x^(2i+1)
                let mut acc = 0.0;
                for (i, &c) in coeffs.iter().enumerate() {
                    // Integral exponent: `powi` is exact and avoids powf's cost
                    // in the per-frame path.
                    acc += c * x.powi((2 * i + 1) as i32);
                }
                if acc.is_finite() {
                    acc
                } else {
                    x.signum()
                }
            }
        }
    }

    pub fn default_power(&self) -> Option<f64> {
        match self {
            Curve::Exponential { power } => Some(*power),
            _ => None,
        }
    }
}

/// How the physical axis maps to normalized space before shaping.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxisKind {
    /// Centered axis (stick): `center_raw` -> 0, ends -> +/-1.
    #[default]
    Centered,
    /// One-sided axis resting at its minimum (throttle quadrant): min -> -1, max -> +1.
    OneSidedMin,
    /// One-sided axis resting at its maximum: max -> -1, min -> +1.
    OneSidedMax,
}

/// Which physical control feeds a virtual axis.
///
/// The X-55 exposes eleven analog controls. The four
/// throttle-base controls keep their HID usage names (`Z`, `Rx`, `Rz`, `Ry`);
/// which physical knob that is gets confirmed by moving one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxisSource {
    StickX,
    StickY,
    /// Stick twist (HID `Rz` on the stick).
    StickTwist,
    /// Left throttle lever (HID `X` on the throttle).
    ThrottleLeft,
    /// Right throttle lever (HID `Y` on the throttle).
    ThrottleRight,
    /// Throttle base `Z`.
    AuxZ,
    /// Throttle base `Rx`.
    AuxRx,
    /// Throttle base `Rz`.
    AuxRz,
    /// Throttle base `Ry`.
    AuxRy,
    /// Throttle handle mini-stick / mouse nipple, HID Simulation X (page 0x05).
    NippleX,
    /// Throttle handle mini-stick / mouse nipple, HID Simulation Y (page 0x05).
    NippleY,
}

/// Index of the stick's 8-way hat inside [`Inputs::hats`].
pub const STICK_HAT: usize = 0;

/// Number of POV hat switches the X-55 exposes. Only the stick has a real one:
/// the throttle's two page-0x05 fields are presented as 4-bit hats by the
/// descriptor but measure as continuous analog (mini-stick / mouse nipple), so
/// they are exposed as [`AxisSource::NippleX`]/[`AxisSource::NippleY`] instead.
pub const PHYSICAL_POVS: usize = 1;

/// Hat position in centidegrees:
/// `0..=35990` clockwise from forward, or [`POV_RELEASED`] when centred.
pub type Pov = i16;

/// A hat switch at rest.
pub const POV_RELEASED: Pov = -1;

/// Convert a raw HID POV value to centidegrees.
///
/// Measured on the X-55 stick: the hat field is 4 bits with logical range
/// `1..=8` (physical 0..315 degrees), so there is no in-range neutral value -
/// the device reports `0` when the hat is centred. Directions are numbered
/// clockwise from forward.
pub fn hat_to_centidegrees(hat: i32) -> Pov {
    match hat & 0xf {
        n @ 1..=8 => (((n - 1) * 4500) % 36000) as Pov,
        // 0 is the measured rest value; anything else is out of range and is
        // treated as released rather than inventing an angle.
        _ => POV_RELEASED,
    }
}

/// A set of button numbers, 1-based, up to [`MAX_BUTTONS`].
///
/// The engine needs more than 64 buttons: one physical button can map to a
/// different virtual number per profile (the usual HOTAS mode-switch trick), so
/// the published set can reach `VIRTUAL_BUTTONS`. A single `u64` cannot hold
/// that, hence this fixed two-word bitset with no external dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ButtonSet {
    words: [u64; 2],
}

/// Highest button number the engine can represent (1-based).
pub const MAX_BUTTONS: u32 = 128;

impl ButtonSet {
    pub const EMPTY: Self = Self { words: [0; 2] };

    /// Build a set from the low 64 bits of a physical mask (buttons 1..=64).
    pub fn from_low64(mask: u64) -> Self {
        Self { words: [mask, 0] }
    }

    /// The low 64 bits, for callers that still work in a `u64` (physical state
    /// tops out at 52 buttons today).
    pub fn low64(self) -> u64 {
        self.words[0]
    }

    pub fn set(&mut self, button: u32) {
        if button == 0 || button > MAX_BUTTONS {
            return;
        }
        let index = (button - 1) / 64;
        let bit = (button - 1) % 64;
        self.words[index as usize] |= 1u64 << bit;
    }

    pub fn is_set(self, button: u32) -> bool {
        if button == 0 || button > MAX_BUTTONS {
            return false;
        }
        let index = (button - 1) / 64;
        let bit = (button - 1) % 64;
        self.words[index as usize] & (1u64 << bit) != 0
    }

    /// Bitwise NOT, used to subtract the dial buttons from a mask.
    pub fn complement(self) -> Self {
        Self {
            words: [!self.words[0], !self.words[1]],
        }
    }

    pub fn and(self, other: Self) -> Self {
        Self {
            words: [
                self.words[0] & other.words[0],
                self.words[1] & other.words[1],
            ],
        }
    }

    pub fn or(self, other: Self) -> Self {
        Self {
            words: [
                self.words[0] | other.words[0],
                self.words[1] | other.words[1],
            ],
        }
    }

    /// Clear every button above `count`.
    pub fn limit_to(self, count: u32) -> Self {
        let count = count.min(MAX_BUTTONS);
        let mut out = self;
        for button in (count + 1)..=MAX_BUTTONS {
            let index = (button - 1) / 64;
            let bit = (button - 1) % 64;
            out.words[index as usize] &= !(1u64 << bit);
        }
        out
    }

    pub fn is_empty(self) -> bool {
        self.words == [0, 0]
    }

    /// Iterate the pressed button numbers, ascending.
    pub fn iter(self) -> impl Iterator<Item = u32> {
        (1..=MAX_BUTTONS).filter(move |b| self.is_set(*b))
    }
}

impl std::ops::BitAnd for ButtonSet {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        self.and(rhs)
    }
}

impl std::ops::BitOr for ButtonSet {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.or(rhs)
    }
}

impl std::ops::Not for ButtonSet {
    type Output = Self;
    fn not(self) -> Self {
        self.complement()
    }
}

/// Raw values for every physical control, as read from the two devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inputs {
    /// Stick X, Y, twist.
    pub stick: [i32; 3],
    /// Left and right throttle levers.
    pub throttle: [i32; 2],
    /// Throttle base `Z`, `Rx`, `Rz`, `Ry`.
    pub aux: [i32; 4],
    /// Throttle handle mini-stick / mouse nipple, X then Y (HID Simulation page).
    pub nipple: [i32; 2],
    /// Merged button bitmask: bits 0..16 = stick buttons 1..17,
    /// bits 17..51 = throttle buttons 1..35.
    pub buttons: u64,
    /// Hat switches in centidegrees: `[stick, throttle field 1, throttle field 2]`.
    /// Only index [`STICK_HAT`] is a real POV; the other two slots exist so raw
    /// values can still be inspected, but they are not published as POVs.
    pub hats: [Pov; PHYSICAL_POVS],
}

impl Default for Inputs {
    fn default() -> Self {
        Self {
            stick: [0; 3],
            throttle: [0; 2],
            aux: [0; 4],
            nipple: [0; 2],
            buttons: 0,
            // A zeroed hat would read as "pressed forward"; rest is centred.
            hats: [POV_RELEASED; PHYSICAL_POVS],
        }
    }
}

impl AxisSource {
    /// Every physical control, in the order prompts should walk through them.
    pub const ALL: [AxisSource; 11] = [
        AxisSource::StickX,
        AxisSource::StickY,
        AxisSource::StickTwist,
        AxisSource::ThrottleLeft,
        AxisSource::ThrottleRight,
        AxisSource::AuxZ,
        AxisSource::AuxRx,
        AxisSource::AuxRz,
        AxisSource::AuxRy,
        AxisSource::NippleX,
        AxisSource::NippleY,
    ];

    /// Human-readable name, used in prompts and logs.
    pub fn label(self) -> &'static str {
        match self {
            AxisSource::StickX => "stick X (side to side)",
            AxisSource::StickY => "stick Y (forward/back)",
            AxisSource::StickTwist => "stick twist",
            AxisSource::ThrottleLeft => "left throttle lever",
            AxisSource::ThrottleRight => "right throttle lever",
            AxisSource::AuxZ => "throttle-base control Z",
            AxisSource::AuxRx => "throttle-base control Rx",
            AxisSource::AuxRz => "throttle-base control Rz",
            AxisSource::AuxRy => "throttle-base control Ry",
            AxisSource::NippleX => "mini-stick / nipple X",
            AxisSource::NippleY => "mini-stick / nipple Y",
        }
    }

    /// The snake_case name used in profile JSON (`stick_x`, `aux_rz`, …).
    pub fn name(self) -> &'static str {
        match self {
            AxisSource::StickX => "stick_x",
            AxisSource::StickY => "stick_y",
            AxisSource::StickTwist => "stick_twist",
            AxisSource::ThrottleLeft => "throttle_left",
            AxisSource::ThrottleRight => "throttle_right",
            AxisSource::AuxZ => "aux_z",
            AxisSource::AuxRx => "aux_rx",
            AxisSource::AuxRz => "aux_rz",
            AxisSource::AuxRy => "aux_ry",
            AxisSource::NippleX => "nipple_x",
            AxisSource::NippleY => "nipple_y",
        }
    }

    /// Parse a profile/CLI name, accepting either the snake_case name or the
    /// HID usage letter (`z`, `rx`, …).
    pub fn parse(name: &str) -> Option<Self> {
        let needle = name.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|source| source.name() == needle || source.name().replace("aux_", "") == needle)
    }

    /// Position in `ALL`, which is also the order of `Snapshot::raw`.
    pub fn index(self) -> usize {
        match self {
            AxisSource::StickX => 0,
            AxisSource::StickY => 1,
            AxisSource::StickTwist => 2,
            AxisSource::ThrottleLeft => 3,
            AxisSource::ThrottleRight => 4,
            AxisSource::AuxZ => 5,
            AxisSource::AuxRx => 6,
            AxisSource::AuxRz => 7,
            AxisSource::AuxRy => 8,
            AxisSource::NippleX => 9,
            AxisSource::NippleY => 10,
        }
    }

    /// Current raw reading for this control.
    pub fn sample(self, inputs: &Inputs) -> i32 {
        match self {
            AxisSource::StickX => inputs.stick[0],
            AxisSource::StickY => inputs.stick[1],
            AxisSource::StickTwist => inputs.stick[2],
            AxisSource::ThrottleLeft => inputs.throttle[0],
            AxisSource::ThrottleRight => inputs.throttle[1],
            AxisSource::AuxZ => inputs.aux[0],
            AxisSource::AuxRx => inputs.aux[1],
            AxisSource::AuxRz => inputs.aux[2],
            AxisSource::AuxRy => inputs.aux[3],
            AxisSource::NippleX => inputs.nipple[0],
            AxisSource::NippleY => inputs.nipple[1],
        }
    }
}

impl std::fmt::Display for AxisSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// One virtual axis: which control drives it and how it is shaped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AxisBinding {
    pub source: AxisSource,
    #[serde(flatten)]
    pub config: AxisConfig,
}

/// Per-axis calibration + shaping. Raw HID value is remapped to [-1, 1]
/// according to `kind`, then deadzone, curve, and output range are applied
/// in that order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AxisConfig {
    /// Raw HID minimum (e.g. 0 for a 1024-step throttle).
    pub raw_min: i32,
    /// Raw HID maximum (e.g. 1023).
    pub raw_max: i32,
    /// Raw value at physical center (for centered axes like the stick).
    #[serde(default = "default_center")]
    pub center_raw: i32,
    #[serde(default)]
    pub kind: AxisKind,
    /// Deadzone in normalized units [0..=1]; values inside are zeroed.
    #[serde(default)]
    pub deadzone: f64,
    #[serde(default = "Curve::linear_default")]
    pub curve: Curve,
    /// Output range after the curve; defaults to full [-1, 1].
    #[serde(default = "default_range")]
    pub output_min: f64,
    #[serde(default = "default_range_max")]
    pub output_max: f64,
    /// If false, this axis is not exposed on the virtual stick.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_center() -> i32 {
    0
}
fn default_range() -> f64 {
    -1.0
}
fn default_range_max() -> f64 {
    1.0
}
fn default_true() -> bool {
    true
}

impl Curve {
    fn linear_default() -> Self {
        Curve::Linear
    }
}

impl AxisConfig {
    /// Remap a raw HID value to normalized [-1, 1] space.
    ///
    /// Centered axes use the measured centre as the pivot and scale each side
    /// independently, so an axis whose rest value is not the midpoint (the
    /// stick's twist rests far off-centre) still reaches exactly +/-1.
    pub fn normalize(&self, raw: i32) -> f64 {
        match self.kind {
            AxisKind::Centered => {
                let raw = raw as f64;
                let center = self.center_raw as f64;
                let denom = if raw >= center {
                    self.raw_max as f64 - center
                } else {
                    center - self.raw_min as f64
                };
                if denom <= 0.0 {
                    0.0
                } else {
                    ((raw - center) / denom).clamp(-1.0, 1.0)
                }
            }
            AxisKind::OneSidedMin | AxisKind::OneSidedMax => {
                let span = (self.raw_max - self.raw_min).max(1);
                let forward =
                    ((raw as f64 - self.raw_min as f64) / span as f64 * 2.0 - 1.0).clamp(-1.0, 1.0);
                if self.kind == AxisKind::OneSidedMin {
                    forward
                } else {
                    -forward
                }
            }
        }
    }

    /// Full pipeline: raw HID value -> virtual axis value in [output_min, output_max].
    pub fn process(&self, raw: i32) -> f64 {
        let norm = self.normalize(raw);

        // Deadzone: zero inside, linearly rescale outside so there is no jump.
        let dz = self.deadzone.clamp(0.0, 0.999);
        let after_dz = if norm.abs() <= dz {
            0.0
        } else {
            (norm - norm.signum() * dz) / (1.0 - dz)
        };

        let curved = self.curve.apply(after_dz).clamp(-1.0, 1.0);
        // Scale to output range.
        let mid = (self.output_min + self.output_max) / 2.0;
        let half = (self.output_max - self.output_min) / 2.0;
        mid + curved * half
    }

    /// Convenience: normalized value at the physical center should be ~0.
    pub fn process_center(&self) -> f64 {
        self.process(self.center_raw)
    }

    /// Highest deadzone the pipeline accepts before an axis is effectively off.
    pub const DEADZONE_MAX: f64 = 0.999;

    /// Check one binding for nonsense a hand-edited profile can introduce.
    ///
    /// Returns human-readable problems, empty when the config is usable. Every
    /// entry point that reads profiles (load, GUI import, calibration) runs this
    /// so a typo becomes a warning instead of a silently dead or inverted axis.
    pub fn validate(&self, source: AxisSource, what: &str, errors: &mut Vec<String>) {
        if self.raw_min >= self.raw_max {
            errors.push(format!(
                "{what}: {source} has raw_min ({}) >= raw_max ({}); the axis reads as centred forever",
                self.raw_min, self.raw_max
            ));
        }
        if matches!(self.kind, AxisKind::Centered)
            && (self.center_raw < self.raw_min || self.center_raw > self.raw_max)
        {
            errors.push(format!(
                "{what}: {source} centre ({}) is outside the raw range [{}, {}]",
                self.center_raw, self.raw_min, self.raw_max
            ));
        }
        if !(0.0..=Self::DEADZONE_MAX).contains(&self.deadzone) {
            errors.push(format!(
                "{what}: {source} deadzone {} is outside 0..={}",
                self.deadzone,
                Self::DEADZONE_MAX
            ));
        }
        if !self.output_min.is_finite() || !self.output_max.is_finite() {
            errors.push(format!("{what}: {source} has a non-finite output range"));
        } else if self.output_min >= self.output_max {
            errors.push(format!(
                "{what}: {source} output_min ({}) >= output_max ({})",
                self.output_min, self.output_max
            ));
        }
        match &self.curve {
            Curve::Exponential { power } => {
                if !power.is_finite() || *power <= 0.0 {
                    errors.push(format!(
                        "{what}: {source} exponential curve power {power} must be a finite number > 0"
                    ));
                }
            }
            Curve::Polynomial { coeffs } => {
                if coeffs.iter().any(|c| !c.is_finite()) {
                    errors.push(format!(
                        "{what}: {source} polynomial curve has a non-finite coefficient"
                    ));
                }
                if coeffs.len() > 8 {
                    errors.push(format!(
                        "{what}: {source} polynomial curve has {} terms (max 8)",
                        coeffs.len()
                    ));
                }
            }
            Curve::Linear => {}
        }
    }
}

/// Physical button index -> preview button index (1-based).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ButtonMapping {
    /// 1-based physical button in merged numbering: 1..=17 stick, 18..=52 throttle.
    pub from: u32,
    /// 1-based virtual button number; 0 disables the mapping.
    #[serde(default)]
    pub to: u32,
}

/// One profile slot (M1/M2/M3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    /// Axis settings in preview order.
    #[serde(default)]
    pub axes: Vec<AxisBinding>,
    /// Empty means identity mapping (mode buttons excluded).
    #[serde(default)]
    pub buttons: Vec<ButtonMapping>,
}

impl Profile {
    /// Append human-readable problems with this profile to `errors`.
    pub fn validate(&self, name: &str, errors: &mut Vec<String>) {
        if self.axes.len() > crate::engine::VIRTUAL_AXES {
            errors.push(format!(
                "{name}: {} axes but only {} are published; the extras are ignored",
                self.axes.len(),
                crate::engine::VIRTUAL_AXES
            ));
        }
        let mut seen_sources = std::collections::HashSet::new();
        for (slot, binding) in self.axes.iter().enumerate() {
            if !seen_sources.insert(binding.source) {
                errors.push(format!(
                    "{name} axis {slot}: {source} is bound more than once",
                    source = binding.source.name()
                ));
            }
            binding
                .config
                .validate(binding.source, &format!("{name} axis {slot}"), errors);
        }
        let mut seen_to = std::collections::HashSet::new();
        for mapping in &self.buttons {
            if mapping.from == 0 || mapping.from > PHYSICAL_BUTTONS {
                errors.push(format!(
                    "{name}: button mapping `from` {} is out of range 1..={PHYSICAL_BUTTONS}",
                    mapping.from
                ));
            }
            if mapping.to > crate::engine::VIRTUAL_BUTTONS {
                errors.push(format!(
                    "{name}: button mapping `to` {} exceeds the device's {} buttons",
                    mapping.to,
                    crate::engine::VIRTUAL_BUTTONS
                ));
            }
            if mapping.to != 0 && !seen_to.insert(mapping.to) {
                errors.push(format!(
                    "{name}: two physical buttons map to virtual button {}",
                    mapping.to
                ));
            }
        }
    }
}

/// The three runtime-hot-swappable slots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profiles {
    pub m1: Profile,
    pub m2: Profile,
    pub m3: Profile,
}

impl Profiles {
    pub fn slot(&self, dial_position: usize) -> &Profile {
        match dial_position % 3 {
            0 => &self.m1,
            1 => &self.m2,
            _ => &self.m3,
        }
    }

    /// Mutable view of one slot, for editors and calibration.
    pub fn slot_mut(&mut self, slot: usize) -> &mut Profile {
        match slot % 3 {
            0 => &mut self.m1,
            1 => &mut self.m2,
            _ => &mut self.m3,
        }
    }

    /// Human-readable problems with any of the three profiles.
    ///
    /// Empty means every profile is safe to run. This is advisory: a profile
    /// with errors still loads (so it can be edited), but callers should show
    /// the list rather than let the axis silently misbehave.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (name, profile) in [("M1", &self.m1), ("M2", &self.m2), ("M3", &self.m3)] {
            profile.validate(name, &mut errors);
        }
        errors
    }

    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, String> {
        let text = std::fs::read_to_string(path.as_ref())
            .map_err(|e| format!("failed to read {}: {}", path.as_ref().display(), e))?;
        let mut profiles: Self =
            serde_json::from_str(&text).map_err(|e| format!("invalid profile JSON: {e}"))?;
        // Older profiles only had room for eight sources. Preserve their
        // ordering and calibration, filling missing controls in memory.
        let defaults = Self::default_rhino();
        for slot in 0..3 {
            let axes = &mut profiles.slot_mut(slot).axes;
            for binding in &defaults.slot(slot).axes {
                if !axes.iter().any(|b| b.source == binding.source) {
                    axes.push(binding.clone());
                }
            }
        }
        Ok(profiles)
    }

    pub fn save(&self, path: impl AsRef<std::path::Path>) -> Result<(), String> {
        let path = path.as_ref();
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize profiles: {e}"))?;
        // Write to a sibling temp file then rename, so a crash mid-write cannot
        // leave a truncated profiles.json. Rename can fail on Windows if the
        // target is open, so remove first (best-effort) and clean up on error.
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("json");
        let tmp = path.with_extension(format!("{ext}.tmp"));
        std::fs::write(&tmp, text)
            .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("failed to write {}: {e}", path.display()));
        }
        Ok(())
    }

    /// Measured defaults for the X-55 Rhino.
    ///
    /// Ranges come from Phase 0 captures: stick X/Y are 16-bit, twist is
    /// 12-bit, throttle levers are 10-bit, and the four throttle-base controls
    /// are 8-bit. Centres are the observed rest values, not nominal midpoints,
    /// because the hardware does not sit exactly at mid-travel.
    pub fn default_rhino() -> Self {
        // 16-bit stick axis, centred on the measured rest value.
        let stick16 = |source: AxisSource, center_raw: i32| AxisBinding {
            source,
            config: AxisConfig {
                raw_min: 0,
                raw_max: 65535,
                center_raw,
                kind: AxisKind::Centered,
                deadzone: 0.03,
                curve: Curve::Linear,
                output_min: -1.0,
                output_max: 1.0,
                enabled: true,
            },
        };
        // 12-bit twist.
        let twist = || AxisBinding {
            source: AxisSource::StickTwist,
            config: AxisConfig {
                raw_min: 0,
                raw_max: 4095,
                center_raw: 2200,
                kind: AxisKind::Centered,
                deadzone: 0.06,
                curve: Curve::Linear,
                output_min: -1.0,
                output_max: 1.0,
                enabled: true,
            },
        };
        // 10-bit throttle lever, one-sided from idle to full.
        let lever = |source: AxisSource| AxisBinding {
            source,
            config: AxisConfig {
                raw_min: 0,
                raw_max: 1023,
                center_raw: 0,
                kind: AxisKind::OneSidedMin,
                deadzone: 0.01,
                curve: Curve::Linear,
                output_min: -1.0,
                output_max: 1.0,
                enabled: true,
            },
        };
        // 8-bit throttle-base control, centred on its measured rest value.
        let aux = |source: AxisSource, center_raw: i32| AxisBinding {
            source,
            config: AxisConfig {
                raw_min: 0,
                raw_max: 255,
                center_raw,
                kind: AxisKind::Centered,
                deadzone: 0.04,
                curve: Curve::Linear,
                output_min: -1.0,
                output_max: 1.0,
                enabled: true,
            },
        };

        let mini = |source| {
            let mut binding = aux(source, 8);
            binding.config.raw_max = 15;
            binding
        };

        // Button layout, per profile.
        //
        // Throttle buttons 20..=33 get a different virtual number in each mode so
        // a game can bind M1/M2/M3 separately; every other button keeps the same
        // virtual number regardless of mode. Because a non-empty mapping list
        // *replaces* pass-through, the profiles must also re-list the buttons that
        // stay unchanged - otherwise they would silently stop reaching games.
        //
        // The range is 20..=33 rather than the initially requested 23..=36: stick
        // buttons 15/17 were dropped as phantom, which shifted every throttle
        // button down by three merged numbers.
        //
        // Merged numbering: stick 1..=14 -> 1..=14, throttle 1..=35 -> 15..=49.
        // Throttle button N is therefore merged number 14 + N. The dial (throttle
        // 32/33/34) sits inside the remapped range but is always swallowed by the
        // engine, so it is excluded here.
        let throttle_merged = |n: u32| STICK_BUTTON_COUNT + n;
        const REMAP_FIRST: u32 = 20;
        const REMAP_LAST: u32 = 33;
        // Virtual blocks the remapped range lands in, per mode. Kept clear of the
        // identity range (1..=49) so nothing collides.
        const M2_BASE: u32 = 60;
        const M3_BASE: u32 = 80;

        let buttons_for = |slot: usize| -> Vec<ButtonMapping> {
            let mut out = Vec::new();
            // Stick buttons: identical in every mode.
            for merged in 1..=STICK_BUTTON_COUNT {
                out.push(ButtonMapping {
                    from: merged,
                    to: merged,
                });
            }
            // Throttle buttons, outside the remapped range: identical per mode.
            for n in 1..=THROTTLE_BUTTON_COUNT {
                if (REMAP_FIRST..=REMAP_LAST).contains(&n) {
                    continue;
                }
                let merged = throttle_merged(n);
                out.push(ButtonMapping {
                    from: merged,
                    to: merged,
                });
            }
            // Throttle 23..=35: mode-dependent virtual numbers. M1 keeps identity.
            // The dial buttons are skipped entirely - they are swallowed, and
            // mapping them would only invite confusion.
            for n in REMAP_FIRST..=REMAP_LAST {
                if MODE_BUTTONS.contains(&n) {
                    continue;
                }
                let merged = throttle_merged(n);
                let to = match slot {
                    0 => merged,
                    1 => M2_BASE + (n - REMAP_FIRST),
                    _ => M3_BASE + (n - REMAP_FIRST),
                };
                out.push(ButtonMapping { from: merged, to });
            }
            out
        };

        let profile = |name: &str, slot: usize| Profile {
            name: name.to_string(),
            axes: vec![
                stick16(AxisSource::StickX, 32560),
                stick16(AxisSource::StickY, 32815),
                twist(),
                lever(AxisSource::ThrottleLeft),
                lever(AxisSource::ThrottleRight),
                aux(AxisSource::AuxZ, 128),
                aux(AxisSource::AuxRx, 127),
                aux(AxisSource::AuxRz, 123),
                aux(AxisSource::AuxRy, 109),
                mini(AxisSource::NippleX),
                mini(AxisSource::NippleY),
            ],
            buttons: buttons_for(slot),
        };

        Profiles {
            m1: profile("M1", 0),
            m2: profile("M2", 1),
            m3: profile("M3", 2),
        }
    }
}

/// HID button numbers (1-based) that carry the M1/M2/M3 dial, **on the throttle**.
///
/// The dial is a three-position rotary reporting three mutually exclusive
/// buttons: throttle 32 = M1, 33 = M2, 34 = M3. Measured with
/// `hid-dump watch --vid 0738 --pid a215` while cycling only the dial: those
/// three fields are the only ones that move, and the stick sends nothing.
///
/// An earlier revision used stick buttons 15/16/17 instead, which made mode
/// switching dead: the engine watched bits the dial never touches.
pub const MODE_BUTTONS: [u32; 3] = [32, 33, 34];

/// Read the dial position straight out of a **merged** button bitmask.
///
/// Merged layout: bits 0..16 are stick buttons 1..17, bits 17..51 are throttle
/// buttons 1..35. `MODE_BUTTONS` names *throttle* buttons, so each must be
/// offset into the merged mask before testing. Returns `None` when zero or
/// several mode buttons are down, which only happens mid-transition or on a
/// glitch.
pub fn mode_from_buttons(buttons: u64) -> Option<u8> {
    let mut found = None;
    for (slot, button) in MODE_BUTTONS.iter().enumerate() {
        let merged = STICK_BUTTON_COUNT + button - 1;
        if buttons & (1u64 << merged) != 0 {
            if found.is_some() {
                return None;
            }
            found = Some(slot as u8);
        }
    }
    found
}

/// Debounce for the mode dial. A new position is accepted only after
/// `stable_required` consecutive identical readings, so a bounce between
/// detents cannot swap profiles.
#[derive(Debug)]
pub struct ModeTracker {
    candidate: Option<u8>,
    stable_count: u32,
    position: Option<u8>,
    stable_required: u32,
}

impl ModeTracker {
    pub fn new(stable_required: u32) -> Self {
        Self {
            candidate: None,
            stable_count: 0,
            position: None,
            stable_required: stable_required.max(1),
        }
    }

    /// Feed the currently indicated slot (`None` = ambiguous). Returns
    /// `Some(slot)` when the accepted position changes.
    pub fn update(&mut self, reading: Option<u8>) -> Option<u8> {
        if reading == self.candidate {
            self.stable_count += 1;
        } else {
            self.candidate = reading;
            self.stable_count = 1;
        }

        if self.stable_count >= self.stable_required && reading != self.position {
            self.position = reading;
            return reading;
        }
        None
    }

    /// Last accepted slot, if any.
    pub fn position(&self) -> Option<u8> {
        self.position
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle_pipeline_full_range() {
        let cfg = AxisConfig {
            raw_min: 0,
            raw_max: 1023,
            center_raw: 0,
            kind: AxisKind::OneSidedMin,
            deadzone: 0.0,
            curve: Curve::Linear,
            output_min: -1.0,
            output_max: 1.0,
            enabled: true,
        };
        assert!((cfg.process(0) - (-1.0)).abs() < 1e-9);
        assert!((cfg.process(1023) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn deadzone_zeroes_center_and_rescales_edge() {
        let cfg = AxisConfig {
            raw_min: 0,
            raw_max: 1023,
            center_raw: 512,
            kind: AxisKind::Centered,
            deadzone: 0.5,
            curve: Curve::Linear,
            output_min: -1.0,
            output_max: 1.0,
            enabled: true,
        };
        assert_eq!(cfg.process(512), 0.0);
        // Inside the deadzone -> zero.
        assert_eq!(cfg.process(700), 0.0);
        // Full deflection stays near full output.
        assert!(cfg.process(1023) > 0.99);
    }

    #[test]
    fn exponential_curve_sharpens_center() {
        let c = Curve::Exponential { power: 2.0 };
        assert!((c.apply(0.5) - 0.25).abs() < 1e-9);
        assert!((c.apply(-0.5) + 0.25).abs() < 1e-9);
    }

    #[test]
    fn defaults_remap_throttle_20_to_33_per_mode() {
        let p = Profiles::default_rhino();
        let find = |profile: &Profile, from: u32| -> Option<u32> {
            profile
                .buttons
                .iter()
                .find(|m| m.from == from)
                .map(|m| m.to)
        };
        // Merged number for throttle button N. With 14 stick buttons, throttle
        // 20 -> merged 34 and throttle 33 -> merged 47.
        let merged = |n: u32| STICK_BUTTON_COUNT + n;
        assert_eq!(merged(20), 34);
        assert_eq!(merged(33), 47);

        // Throttle 23 is identity in M1, and moves in M2/M3.
        assert_eq!(find(&p.m1, merged(23)), Some(merged(23)));
        assert_eq!(find(&p.m2, merged(23)), Some(63));
        assert_eq!(find(&p.m3, merged(23)), Some(83));

        // Throttle 21 - the button reported as "still 21" in-game - is remapped.
        assert_eq!(find(&p.m1, merged(21)), Some(merged(21)));
        assert_eq!(find(&p.m2, merged(21)), Some(61));
        assert_eq!(find(&p.m3, merged(21)), Some(81));

        // Throttle 31 is the last one that actually remaps. The requested range
        // ends at 33, but throttle 32/33 are the MODE dial and are excluded.
        assert_eq!(find(&p.m2, merged(31)), Some(71));
        assert_eq!(find(&p.m3, merged(31)), Some(91));

        // A throttle button outside the range is identical in all three modes.
        for profile in [&p.m1, &p.m2, &p.m3] {
            assert_eq!(find(profile, merged(19)), Some(merged(19)));
            assert_eq!(find(profile, merged(34)), Some(merged(34)));
        }
        // Throttle 34 is just outside the range: identity in every mode.
        assert_eq!(find(&p.m1, merged(34)), Some(merged(34)));

        // Stick buttons are identical in every mode, and the phantom stick
        // buttons 15..=17 are not mapped (merged 15 is now throttle button 1).
        for profile in [&p.m1, &p.m2, &p.m3] {
            assert_eq!(find(profile, 1), Some(1));
            assert_eq!(find(profile, STICK_BUTTON_COUNT), Some(STICK_BUTTON_COUNT));
            // Nothing maps from beyond the physical count.
            assert_eq!(find(profile, PHYSICAL_BUTTONS + 1), None);
        }

        // The dial must never be *remapped*. Throttle 32/33 fall inside the
        // window and are skipped entirely; 34 falls outside it and so carries an
        // ordinary identity mapping, which is harmless because the engine masks
        // the dial before publishing regardless.
        for profile in [&p.m1, &p.m2, &p.m3] {
            for n in [32u32, 33] {
                assert_eq!(find(profile, merged(n)), None, "dial button {n} remapped");
            }
            assert_eq!(find(profile, merged(34)), Some(merged(34)));
        }

        // No two physical buttons may land on the same virtual number.
        for profile in [&p.m1, &p.m2, &p.m3] {
            let targets: std::collections::HashSet<u32> =
                profile.buttons.iter().map(|m| m.to).collect();
            assert_eq!(
                targets.len(),
                profile.buttons.len(),
                "{} has duplicate virtual buttons",
                profile.name
            );
        }
        // The generated defaults must themselves be valid.
        assert_eq!(p.validate(), Vec::<String>::new(), "defaults are invalid");
    }

    #[test]
    fn phantom_stick_buttons_are_not_merged() {
        // Stick 15/16/17 are manufacturing headroom; bit 63 (button 16) reads
        // high at rest, so it must never appear in the merged mask.
        assert_eq!(STICK_BUTTON_COUNT, 14);
        assert_eq!(PHYSICAL_BUTTONS, 49);
    }

    #[test]
    fn mode_comes_from_exclusive_buttons() {
        // The dial is on the throttle: buttons 32/33/34, which sit at merged
        // bits 48/49/50 (17 stick bits below them).
        let bit = |throttle_button: u32| 1u64 << (STICK_BUTTON_COUNT + throttle_button - 1);
        assert_eq!(mode_from_buttons(bit(32)), Some(0)); // M1
        assert_eq!(mode_from_buttons(bit(33)), Some(1)); // M2
        assert_eq!(mode_from_buttons(bit(34)), Some(2)); // M3
        assert_eq!(mode_from_buttons(0), None);
        assert_eq!(mode_from_buttons(bit(32) | bit(33)), None);
        // Stick buttons 15/16/17 must NOT select a mode: an earlier revision
        // assumed the dial was there, which made switching dead.
        assert_eq!(mode_from_buttons((1 << 14) | (1 << 15) | (1 << 16)), None);
    }

    #[test]
    fn mode_tracker_ignores_bounces() {
        let mut t = ModeTracker::new(3);
        // Lock M1.
        assert_eq!(t.update(Some(0)), None);
        assert_eq!(t.update(Some(0)), None);
        assert_eq!(t.update(Some(0)), Some(0));
        // A single glitch reading does not switch.
        assert_eq!(t.update(Some(1)), None);
        assert_eq!(t.update(None), None);
        assert_eq!(t.update(Some(0)), None);
        assert_eq!(t.position(), Some(0));
        // Three consistent readings do.
        assert_eq!(t.update(Some(2)), None);
        assert_eq!(t.update(Some(2)), None);
        assert_eq!(t.update(Some(2)), Some(2));
        assert_eq!(t.position(), Some(2));
    }

    #[test]
    fn axis_sources_round_trip_through_names() {
        for source in crate::AxisSource::ALL {
            assert_eq!(crate::AxisSource::parse(source.name()), Some(source));
        }
        assert_eq!(
            crate::AxisSource::parse("  Z "),
            Some(crate::AxisSource::AuxZ)
        );
        assert_eq!(
            crate::AxisSource::parse("rx"),
            Some(crate::AxisSource::AuxRx)
        );
        assert_eq!(crate::AxisSource::parse("nonsense"), None);
    }

    #[test]
    fn native_profiles_cover_all_controls_and_preserve_old_bindings() {
        let mut legacy = Profiles::default_rhino();
        legacy.m1.axes.swap(7, 8);
        legacy.m1.axes.truncate(8);
        legacy.m1.axes[0].config.center_raw = 33123;
        let path = std::env::temp_dir().join(format!("rhino-profile-{}.json", std::process::id()));
        legacy.save(&path).unwrap();
        let restored = Profiles::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(restored.m1.axes[..8], legacy.m1.axes);
        for slot in 0..3 {
            let axes = &restored.slot(slot).axes;
            assert_eq!(axes.len(), 11);
            for source in AxisSource::ALL {
                assert!(axes.iter().any(|a| a.source == source));
            }
            assert_eq!(axes[10].config.raw_max, 15);
        }
    }

    #[test]
    fn profiles_roundtrip() {
        let p = Profiles::default_rhino();
        let json = serde_json::to_string(&p).unwrap();
        let back: Profiles = serde_json::from_str(&json).unwrap();
        assert_eq!(back.m1.name, "M1");
        // The built-in defaults must themselves pass validation.
        assert!(
            p.validate().is_empty(),
            "defaults should be valid: {:?}",
            p.validate()
        );
    }

    #[test]
    fn unknown_profile_keys_are_rejected() {
        // A typo like `centre_raw` at the profile level must not load silently.
        let bad = r#"{ "m1": { "name": "M1", "axes": [], "buttons": [], "oops": 1 },
                       "m2": { "name": "M2" }, "m3": { "name": "M3" } }"#;
        let parsed: Result<Profiles, _> = serde_json::from_str(bad);
        assert!(parsed.is_err(), "unknown fields should fail to parse");
    }

    #[test]
    fn validate_flags_degenerate_and_inverted_configs() {
        let mut p = Profiles::default_rhino();
        // raw_min >= raw_max -> axis reads centred forever.
        p.m1.axes[0].config.raw_max = p.m1.axes[0].config.raw_min;
        // inverted output range.
        p.m1.axes[1].config.output_min = 1.0;
        p.m1.axes[1].config.output_max = -1.0;
        // bad exponential power.
        p.m2.axes[0].config.curve = Curve::Exponential { power: -2.0 };
        let errors = p.validate();
        assert!(errors.iter().any(|e| e.contains("raw_min")), "{errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("output_min")),
            "{errors:?}"
        );
        assert!(errors.iter().any(|e| e.contains("power")), "{errors:?}");
    }

    #[test]
    fn exponential_curve_is_finite_at_zero() {
        // 0.0.powf(negative) would be inf; the guard must return a finite value.
        let c = Curve::Exponential { power: -2.0 };
        assert_eq!(c.apply(0.0), 0.0);
        assert!(c.apply(0.5).is_finite());
    }

    #[test]
    fn hat_values_map_to_centidegrees() {
        assert_eq!(hat_to_centidegrees(0), POV_RELEASED);
        assert_eq!(hat_to_centidegrees(1), 0); // north
        assert_eq!(hat_to_centidegrees(3), 9000); // east
        assert_eq!(hat_to_centidegrees(5), 18000); // south
        assert_eq!(hat_to_centidegrees(7), 27000); // west
    }

    #[test]
    fn inputs_default_hats_are_released() {
        let i = Inputs::default();
        assert_eq!(i.hats, [POV_RELEASED; PHYSICAL_POVS]);
    }
}
