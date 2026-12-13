//! Guided calibration: turn a sweep of raw HID movement into calibration
//! values for one axis.
//!
//! The measurement itself is time-boxed and hardware-agnostic, so it lives
//! here and is unit tested; the CLI only handles prompts and report reading.

use crate::{AxisConfig, AxisKind};

/// How many trailing samples are averaged to find the rest position.
///
/// At the ~400 Hz polling rate this is roughly the last 120 ms, which is long
/// enough to smooth stick noise and short enough to trust if the user lets go
/// of the control as the window closes.
const REST_SAMPLES: usize = 48;

/// One measurement window for a single physical control.
#[derive(Debug, Clone)]
pub struct Capture {
    min: i32,
    max: i32,
    recent: Vec<i32>,
    count: u32,
    logical_span: i32,
}

impl Capture {
    /// `logical_span` is the axis's declared travel in raw counts, used to
    /// decide whether a sweep moved far enough to be believable.
    pub fn new(logical_span: i32) -> Self {
        Self {
            min: i32::MAX,
            max: i32::MIN,
            recent: Vec::with_capacity(REST_SAMPLES),
            count: 0,
            logical_span: logical_span.max(1),
        }
    }

    pub fn record(&mut self, raw: i32) {
        self.count += 1;
        self.min = self.min.min(raw);
        self.max = self.max.max(raw);
        if self.recent.len() == REST_SAMPLES {
            self.recent.remove(0);
        }
        self.recent.push(raw);
    }

    pub fn samples(&self) -> u32 {
        self.count
    }

    pub fn min(&self) -> Option<i32> {
        (self.count > 0).then_some(self.min)
    }

    pub fn max(&self) -> Option<i32> {
        (self.count > 0).then_some(self.max)
    }

    pub fn span(&self) -> i32 {
        if self.count == 0 {
            0
        } else {
            self.max - self.min
        }
    }

    /// Mean of the most recent samples — where the control was left.
    pub fn rest(&self) -> i32 {
        if self.recent.is_empty() {
            0
        } else {
            let sum: i64 = self.recent.iter().map(|v| *v as i64).sum();
            (sum / self.recent.len() as i64) as i32
        }
    }

    /// A sweep counts only if the control moved at least 20% of its travel.
    ///
    /// The threshold has to clear sensor noise: the stick's twist idles with a
    /// ~200-count jitter out of 4095 (about 5%), so a looser test would happily
    /// "calibrate" an axis the user never touched. A real sweep covers most of
    /// the range; anything smaller is not worth overwriting good values with.
    pub fn is_valid(&self) -> bool {
        self.count > 0 && self.span() >= (self.logical_span / 5).max(8)
    }

    /// Write the measured values into `config`. Returns false (and leaves the
    /// config untouched) when the sweep was not usable.
    pub fn apply(&self, config: &mut AxisConfig) -> bool {
        if !self.is_valid() {
            return false;
        }
        config.raw_min = self.min;
        config.raw_max = self.max;
        // One-sided axes rest at an end by definition, so only centred axes
        // take their centre from where the control was released.
        config.center_raw = match config.kind {
            AxisKind::Centered => self.rest(),
            AxisKind::OneSidedMin => config.raw_min,
            AxisKind::OneSidedMax => config.raw_max,
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AxisKind, Curve};

    fn config(kind: AxisKind, span: i32) -> AxisConfig {
        AxisConfig {
            raw_min: 0,
            raw_max: span,
            center_raw: span / 2,
            kind,
            deadzone: 0.0,
            curve: Curve::Linear,
            output_min: -1.0,
            output_max: 1.0,
            enabled: true,
        }
    }

    #[test]
    fn a_still_control_is_not_valid_and_changes_nothing() {
        let mut capture = Capture::new(1023);
        for raw in 500..520 {
            capture.record(raw);
        }
        assert!(!capture.is_valid());

        let mut cfg = config(AxisKind::Centered, 1023);
        let before = cfg.center_raw;
        assert!(!capture.apply(&mut cfg));
        assert_eq!(cfg.center_raw, before);
        assert_eq!((cfg.raw_min, cfg.raw_max), (0, 1023));
    }

    #[test]
    fn idle_noise_on_a_high_resolution_axis_is_rejected() {
        // The twist axis idles with roughly this much jitter out of 4095.
        let mut capture = Capture::new(4095);
        for raw in [2048, 2200, 2402, 2130, 2310] {
            capture.record(raw);
        }
        assert!(!capture.is_valid(), "span {} must not pass", capture.span());
    }

    #[test]
    fn a_partial_but_deliberate_sweep_still_counts() {
        let mut capture = Capture::new(1023);
        // A third of the travel is clearly not noise.
        for raw in (200..=560).step_by(10) {
            capture.record(raw);
        }
        assert!(capture.is_valid());
    }

    #[test]
    fn a_full_sweep_calibrates_ends_and_centre() {
        let mut capture = Capture::new(65535);
        for raw in (1000..=64000).step_by(500) {
            capture.record(raw);
        }
        // User releases it centred.
        for _ in 0..60 {
            capture.record(32500);
        }
        assert!(capture.is_valid());

        let mut cfg = config(AxisKind::Centered, 65535);
        assert!(capture.apply(&mut cfg));
        assert_eq!(cfg.raw_min, 1000);
        assert_eq!(cfg.raw_max, 64000);
        assert_eq!(cfg.center_raw, 32500);
    }

    #[test]
    fn one_sided_axes_take_their_centre_from_the_end() {
        let mut capture = Capture::new(1023);
        for raw in 0..=1023 {
            capture.record(raw);
        }
        let mut cfg = config(AxisKind::OneSidedMin, 1023);
        assert!(capture.apply(&mut cfg));
        assert_eq!(cfg.center_raw, 0);

        let mut cfg = config(AxisKind::OneSidedMax, 1023);
        assert!(capture.apply(&mut cfg));
        assert_eq!(cfg.center_raw, 1023);
    }

    #[test]
    fn rest_is_the_recent_average_not_the_last_sample() {
        let mut capture = Capture::new(4095);
        capture.record(0);
        capture.record(4095);
        // A single noisy frame at the end must barely move the rest value.
        for _ in 0..REST_SAMPLES - 1 {
            capture.record(2200);
        }
        capture.record(2600);
        let rest = capture.rest();
        assert!((2180..=2220).contains(&rest), "rest was {rest}");
    }
}
