//! Expected host traffic for one X-55 axis. No device I/O or save operation.
use super::{Axis, Settings};
use crate::AxisSource;

pub struct CurvePlan {
    source: AxisSource,
    start: [u8; 64],
    table: Vec<u8>,
    finish: [u8; 64],
    metadata: [u8; 64],
}

#[derive(Debug, PartialEq)]
pub enum Transfer<'a> {
    ControlFeature(&'a [u8; 64]),
    BulkOut(&'a [u8; 64]),
}

impl CurvePlan {
    pub fn new(source: AxisSource, settings: &Settings) -> Result<Self, String> {
        let axis = Axis::new(source)?;
        let table = axis.table(settings)?;
        axis.bulk_chunks(&table)?;
        let feature = |operation| {
            let mut frame = [0u8; 64];
            frame[..4].copy_from_slice(&[11, operation, 0, axis.usage]);
            frame
        };
        let mut metadata = feature(1);
        let id = 0x10000 + u32::from(axis.usage);
        metadata[4..8].copy_from_slice(&id.to_be_bytes());
        for (word, value) in metadata[8..16].as_chunks_mut::<2>().0.iter_mut().zip([
            settings.x_saturation * 10.,
            settings.y_saturation * 10.,
            settings.deadband * 10.,
            500. + settings.curvature * 5.,
        ]) {
            word.copy_from_slice(&(value.round_ties_even() as u16).to_be_bytes());
        }
        metadata[16] = u8::from(settings.curve == "JCurve");
        metadata[17..19].copy_from_slice(&(settings.center as u16).to_be_bytes());
        // A plan must describe the same values that the hardware can represent.
        // Reject finer precision instead of silently altering requested settings.
        let mut echo = [0u8; 20];
        echo[..5].copy_from_slice(&[255, 11, 2, 0, axis.usage]);
        echo[5..].copy_from_slice(&metadata[4..19]);
        if axis.decode(&echo)?.as_ref() != Some(settings) {
            return Err("Use 0.1% steps for deadband and saturation, 0.2% for curvature".into());
        }
        Ok(Self {
            source,
            start: feature(3),
            table,
            finish: feature(4),
            metadata,
        })
    }

    /// Reject an accidental inversion or a flat response at the axis resolution.
    /// Offline export and reconstruction of an existing backup remain lossless.
    pub fn for_upload(source: AxisSource, settings: &Settings) -> Result<Self, String> {
        let plan = Self::new(source, settings)?;
        let last = (1usize << Axis::new(source)?.bits) - 1;
        if plan.sample(0) >= plan.sample(last) {
            return Err("Saturation would reverse or disable this axis. For an S curve, try both values above 50%.".into());
        }
        Ok(plan)
    }

    fn sample(&self, index: usize) -> u16 {
        if self.table.len() == 256 {
            u16::from(self.table[index])
        } else {
            let i = index * 2;
            u16::from_be_bytes([self.table[i], self.table[i + 1]])
        }
    }

    /// Normalized samples from the actual table for plotting the draft.
    pub fn preview(&self) -> [f32; 129] {
        let last = if self.table.len() == 256 {
            255
        } else {
            self.table.len() / 2 - 1
        };
        std::array::from_fn(|i| f32::from(self.sample(i * last / 128)) / last as f32)
    }

    /// Stick and throttle can share the same HID usage. Retain the full source.
    pub fn source(&self) -> AxisSource {
        self.source
    }
    pub fn table(&self) -> &[u8] {
        &self.table
    }
    pub fn transfers(&self) -> impl Iterator<Item = Transfer<'_>> {
        use Transfer::*;
        std::iter::once(ControlFeature(&self.start))
            .chain(self.table.as_chunks::<64>().0.iter().map(BulkOut))
            .chain([ControlFeature(&self.finish), ControlFeature(&self.metadata)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Settings {
        Settings {
            deadband: 2.5,
            curvature: -20.,
            x_saturation: 100.,
            y_saturation: 90.,
            curve: "SCurve".into(),
            center: 0,
        }
    }

    #[test]
    fn plans_nine_axes_without_command_five_or_save() {
        let mut count = 0;
        let mut total = 0;
        for source in AxisSource::ALL {
            if matches!(source, AxisSource::NippleX | AxisSource::NippleY) {
                assert!(CurvePlan::new(source, &sample()).is_err());
                continue;
            }
            let axis = Axis::new(source).unwrap();
            let mut settings = sample();
            if !axis.stick {
                settings.curve = "JCurve".into()
            }
            let plan = CurvePlan::new(source, &settings).unwrap();
            assert_eq!(plan.source(), source);
            let mut sequence = plan.transfers();
            assert_eq!(sequence.next(), Some(Transfer::ControlFeature(&plan.start)));
            for chunk in axis.bulk_chunks(plan.table()).unwrap() {
                assert_eq!(sequence.next(), Some(Transfer::BulkOut(chunk)));
                total += 1;
            }
            assert_eq!(
                sequence.next(),
                Some(Transfer::ControlFeature(&plan.finish))
            );
            assert_eq!(
                sequence.next(),
                Some(Transfer::ControlFeature(&plan.metadata))
            );
            assert!(sequence.next().is_none());
            for (report, op) in [(&plan.start, 3), (&plan.finish, 4), (&plan.metadata, 1)] {
                assert_eq!(report[..4], [11, op, 0, axis.usage]);
            }
            count += 1;
        }
        assert_eq!((count, total), (9, 4304));
    }

    #[test]
    fn packs_big_endian_metadata_and_rejects_lossy_values() {
        let mut s = sample();
        s.center = 34125;
        let p = CurvePlan::new(AxisSource::StickX, &s).unwrap();
        assert_eq!(
            p.metadata[..19],
            [11, 1, 0, 48, 0, 1, 0, 48, 3, 232, 3, 132, 0, 25, 1, 144, 0, 133, 77]
        );
        assert!(p.metadata[19..].iter().all(|&b| b == 0));
        s.center = 0;
        s.deadband = 2.54;
        assert!(CurvePlan::new(AxisSource::AuxZ, &s).is_err());
    }
}
