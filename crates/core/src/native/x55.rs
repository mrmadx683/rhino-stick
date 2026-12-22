//! X-55 feature reports and offline curve generation. No device I/O.
use super::{AxisSource, Settings};

#[derive(Clone, Copy, Debug)]
pub struct Axis {
    usage: u8,
    bits: u8,
    pub stick: bool,
}

impl Axis {
    pub fn new(source: AxisSource) -> Result<Self, String> {
        use AxisSource::*;
        let (usage, bits, stick) = match source {
            StickX => (0x30, 16, true),
            StickY => (0x31, 16, true),
            StickTwist => (0x35, 12, true),
            ThrottleLeft => (0x30, 10, false),
            ThrottleRight => (0x31, 10, false),
            AuxZ => (0x32, 8, false),
            AuxRx => (0x33, 8, false),
            AuxRy => (0x34, 8, false),
            AuxRz => (0x35, 8, false),
            NippleX | NippleY => return Err("Mini-stick has no known hardware curve".into()),
        };
        Ok(Self { usage, bits, stick })
    }

    pub fn query(self) -> [u8; 64] {
        let mut report = [0; 64];
        report[..4].copy_from_slice(&[11, 2, 0, self.usage]);
        report
    }

    /// Ignore unrelated traffic. An unset axis can have a zero embedded ID.
    pub fn decode(self, data: &[u8]) -> Result<Option<Settings>, String> {
        if !data.starts_with(&[255, 11, 2, 0, self.usage]) {
            return Ok(None);
        }
        let body = data.get(5..20).ok_or("Truncated X-55 curve reply")?;
        let id = u32::from_be_bytes(body[..4].try_into().unwrap());
        if id != 0 && id != 0x10000 + u32::from(self.usage) {
            return Err("Incorrect axis in X-55 reply".into());
        }
        let word = |i: usize| u16::from_be_bytes([body[i], body[i + 1]]);
        let s = Settings {
            x_saturation: f64::from(word(4)) / 10.,
            y_saturation: f64::from(word(6)) / 10.,
            deadband: f64::from(word(8)) / 10.,
            curvature: (f64::from(word(10)) - 500.) / 5.,
            curve: match body[12] {
                0 => "SCurve",
                1 => "JCurve",
                _ => return Err("Unknown curve type".into()),
            }
            .into(),
            center: i32::from(word(13)),
        };
        self.check(&s)?;
        Ok(Some(s))
    }

    fn check(self, s: &Settings) -> Result<(), String> {
        s.validate()?;
        if !(0..(1_i32 << self.bits) - 1).contains(&s.center) {
            return Err("Center outside usable axis range".into());
        }
        Ok(())
    }

    /// Build big-endian samples. Match the original editor's integer binning.
    pub fn table(self, s: &Settings) -> Result<Vec<u8>, String> {
        self.check(s)?;
        let n = 1usize << self.bits;
        let max = n - 1;
        let unit = |p: f64| (p * 10.).round_ties_even() / 1000.;
        let dead = (n as f64 * unit(s.deadband)) as usize;
        let x = (n as f64 * unit(s.x_saturation)) as usize;
        let y = (max as f64 * unit(s.y_saturation)) as usize;
        let k = (500. + s.curvature * 5.).round_ties_even() / 500. - 1.;
        let symmetric = s.curve == "SCurve";
        let mid = (n - dead) / 2;
        let (left, right, low, high, gap) = if symmetric {
            if x < n - x {
                (x, n - x, y, max - y, n - 2 * mid)
            } else {
                (n - x, x, max - y, y, n - 2 * mid)
            }
        } else {
            (dead, x, 0, y, 0)
        };
        if right <= left + gap || high == low {
            return Err("Curve collapses at this axis resolution".into());
        }
        let span = right - left - gap;
        let mut samples = Vec::with_capacity(n);
        for i in 0..n {
            let value = if i < left {
                low
            } else if i >= right {
                high
            } else if symmetric && (mid..n - mid).contains(&i) {
                max / 2
            } else {
                let index = i - left - if symmetric && i >= n - mid { gap } else { 0 };
                if index + 1 == span {
                    high
                } else {
                    bezier(index, span, low, high, k, symmetric)?
                }
            };
            samples.push(value as u16);
        }
        // Center zero disables resampling. Accumulate the fractional position
        // to retain the editor's floor rounding on both halves.
        let center = s.center as usize;
        let mut pos = 0.0_f64;
        let half = (max / 2) as f64;
        let mut step = if center == 0 {
            1.
        } else {
            half / center as f64
        };
        let mut bytes = Vec::with_capacity(n * if self.bits > 8 { 2 } else { 1 });
        for i in 0..n {
            let sample = samples[if i == max { max } else { pos.floor() as usize }];
            if self.bits > 8 {
                bytes.extend_from_slice(&sample.to_be_bytes())
            } else {
                bytes.push(sample as u8)
            }
            if i == center && center != 0 {
                step = half / (max - center) as f64
            }
            pos += step;
        }
        Ok(bytes)
    }
}

// Select the same integer X bin as the editor, with a bounded search.
fn bezier(
    index: usize,
    span: usize,
    low: usize,
    high: usize,
    k: f64,
    symmetric: bool,
) -> Result<usize, String> {
    let cubic = |start: f64, end: f64, bend: f64| {
        let half = (end - start) / 2.;
        let p2 = start + half + half * bend;
        let p1 = if symmetric {
            start + half - half * bend
        } else {
            p2
        };
        let c = 3. * (p1 - start);
        let b = 3. * (p2 - p1) - c;
        let a = end - start - c - b;
        move |t: f64| (a * (t * t * t) + b * (t * t) + c * t + start) as usize
    };
    let x = cubic(0., span as f64, k);
    let y = cubic(low as f64, high as f64, -k);
    let (mut t, mut delta) = (0., 0.5);
    for _ in 0..128 {
        match x(t).cmp(&index) {
            std::cmp::Ordering::Equal => return Ok(y(t)),
            std::cmp::Ordering::Less => t += delta,
            std::cmp::Ordering::Greater => {
                t -= delta;
                delta *= 0.5;
            }
        }
    }
    Err("Could not resolve curve sample".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use AxisSource::*;

    fn defaults() -> Settings {
        Settings {
            deadband: 0.,
            curvature: 0.,
            x_saturation: 100.,
            y_saturation: 100.,
            curve: "SCurve".into(),
            center: 0,
        }
    }

    #[test]
    fn read_frame_and_reply_checks() {
        let axis = Axis::new(StickX).unwrap();
        assert_eq!(&axis.query()[..4], &[11, 2, 0, 48]);
        let mut data = [
            255, 11, 2, 0, 48, 0, 1, 0, 48, 3, 232, 3, 132, 0, 25, 1, 244, 0, 128, 0,
        ];
        let s = axis.decode(&data).unwrap().unwrap();
        assert_eq!(
            (
                s.x_saturation,
                s.y_saturation,
                s.deadband,
                s.curvature,
                s.center
            ),
            (100., 90., 2.5, 0., 32768)
        );
        assert!(Axis::new(StickY).unwrap().decode(&data).unwrap().is_none());
        assert!(axis.decode(&data[..19]).is_err());
        data[8] = 49;
        assert!(axis.decode(&data).is_err());
        data[5..9].fill(0);
        assert_eq!(axis.decode(&data).unwrap().unwrap(), s);
        data[17] = 2;
        assert!(axis.decode(&data).is_err());
    }

    #[test]
    fn linear_tables_include_both_endpoints() {
        for source in AxisSource::ALL {
            let Ok(axis) = Axis::new(source) else {
                continue;
            };
            let data = axis.table(&defaults()).unwrap();
            let n = 1usize << axis.bits;
            assert_eq!(data.len(), n * if axis.bits > 8 { 2 } else { 1 });
            for i in 0..n {
                let val = if axis.bits > 8 {
                    u16::from_be_bytes([data[2 * i], data[2 * i + 1]])
                } else {
                    data[i] as u16
                };
                // X spans n bins, Y spans n-1. Truncation can lose one count.
                if i == 0 || i == n - 1 {
                    assert_eq!(usize::from(val), i);
                } else {
                    assert!((i - 1..=i).contains(&usize::from(val)));
                }
            }
        }
    }

    #[test]
    fn centered_and_one_sided_deadbands() {
        let axis = Axis::new(AuxZ).unwrap();
        let mut s = defaults();
        s.deadband = 25.;
        let data = axis.table(&s).unwrap();
        assert_eq!(&data[96..160], &[127; 64]);
        s.curve = "JCurve".into();
        s.y_saturation = 80.;
        s.curvature = 40.;
        let data = axis.table(&s).unwrap();
        assert_eq!(&data[..64], &[0; 64]);
        assert_eq!(data[255], 204);
        assert!(data.windows(2).all(|p| p[0] <= p[1]));
    }

    #[test]
    fn center_and_quantization() {
        let axis = Axis::new(AuxRx).unwrap();
        let mut s = defaults();
        s.center = 64;
        let data = axis.table(&s).unwrap();
        assert_eq!((data[0], data[64], data[255]), (0, 126, 255));
        s.center = 256;
        assert!(axis.table(&s).is_err());
        s.center = 0;
        s.curve = "JCurve".into();
        s.x_saturation = 0.1;
        assert!(axis.table(&s).is_err());
        assert!(Axis::new(NippleX).is_err());
    }
}
