//! Offline only. Inspect one normalized host trace from one device and axis.
use rhino_core::native::x55::{Axis, CurvePlan, Transfer};
use rhino_core::AxisSource;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Feature { prefix: Vec<u8>, status: u32 },
    Bulk(Vec<u8>),
    UploadFinished,
}

fn check(axis: Axis, table: &[u8], events: &[Event], no_save: bool) -> Result<bool, String> {
    axis.bulk_chunks(table)?;
    if no_save
        && events
            .iter()
            .any(|e| matches!(e, Event::Feature{prefix,..} if prefix.starts_with(&[1,1])))
    {
        return Err("Trace contains an EEPROM save request, regardless of its status".into());
    }
    let usage = axis.query()[3];
    let mut iter = events.iter();
    let feature = |event: Option<&Event>, expected: &[u8]| match event {
        Some(Event::Feature { prefix, status }) if prefix == expected => {
            if *status == 0 {
                Ok(())
            } else {
                Err(format!("Feature {expected:?} returned {status}"))
            }
        }
        _ => Err(format!("Expected feature prefix {expected:?}")),
    };
    feature(iter.next(), &[11, 3, 0, usage])?;
    let mut offset = 0;
    while offset < table.len() {
        let Some(Event::Bulk(bytes)) = iter.next() else {
            return Err(format!("Missing bulk data at byte {offset}"));
        };
        if !(1..=64).contains(&bytes.len()) || !table[offset..].starts_with(bytes) {
            return Err(format!("Invalid bulk completion at byte {offset}"));
        }
        offset += bytes.len();
    }
    for operation in [4, 1] {
        let event = iter.next();
        // Historical traces retained only two bytes for these operations.
        // Require the full usage for a session-only candidate.
        if !no_save && matches!(event,Some(Event::Feature{prefix,..}) if prefix.len()==2) {
            feature(event, &[11, operation])?;
        } else {
            feature(event, &[11, operation, 0, usage])?;
        }
    }
    if !matches!(iter.next(), Some(Event::UploadFinished)) {
        return Err("Missing upload callback".into());
    }
    let Some(save) = iter.next() else {
        return Ok(false);
    };
    feature(Some(save), &[1, 1])?;
    if iter.next().is_some() {
        return Err("Unexpected trailing events".into());
    }
    Ok(true)
}

fn dry_run(source: &str, path: &str, reference: &str) -> Result<(), String> {
    let axis = AxisSource::parse(source).ok_or("Unknown axis")?;
    let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let settings =
        serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let plan = CurvePlan::new(axis, &settings)?;
    let table = std::fs::read(reference).map_err(|e| e.to_string())?;
    let mut events: Vec<_> = plan
        .transfers()
        .map(|transfer| match transfer {
            Transfer::ControlFeature(report) => Event::Feature {
                prefix: report[..4].to_vec(),
                status: 0,
            },
            Transfer::BulkOut(packet) => Event::Bulk(packet.to_vec()),
        })
        .collect();
    events.push(Event::UploadFinished);
    check(Axis::new(axis)?, &table, &events, true)?;
    println!(
        "Offline {} plan matches reference. {} bulk packets and three HID features. No save request or device access.",
        plan.source(), plan.table().len() / 64
    );
    Ok(())
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    let (source, table, trace, no_save) = match &args[1..] {
        [flag, source, path, reference] if flag == "--plan" => return dry_run(source, path, reference),
        [source, table, trace] => (source, table, trace, false),
        [source, table, trace, flag] if flag == "--no-save" => (source, table, trace, true),
        _ => return Err(
            "Expected AXIS TABLE.bin TRACE.json [--no-save] or --plan AXIS SETTINGS.json REFERENCE.bin".into()
        ),
    };
    let source: AxisSource =
        serde_json::from_value(source.as_str().into()).map_err(|e| e.to_string())?;
    let table = std::fs::read(table).map_err(|e| e.to_string())?;
    let events: Vec<Event> =
        serde_json::from_reader(std::fs::File::open(trace).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let save = check(Axis::new(source)?, &table, &events, no_save)?;
    println!("Host sequence matches. Save request observed = {save}. Firmware acceptance and persistence unknown.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(prefix: &[u8]) -> Event {
        Event::Feature {
            prefix: prefix.to_vec(),
            status: 0,
        }
    }

    #[test]
    fn no_save_requires_matching_axis_and_rejects_even_failed_save_attempts() {
        let axis = Axis::new(AxisSource::AuxZ).unwrap();
        let table = vec![0; 256];
        let mut events = vec![feature(&[11, 3, 0, 0x32])];
        events.extend(table.chunks(64).map(|b| Event::Bulk(b.to_vec())));
        events.extend([
            feature(&[11, 4, 0, 0x32]),
            feature(&[11, 1, 0, 0x32]),
            Event::UploadFinished,
        ]);
        assert!(!check(axis, &table, &events, true).unwrap());
        for i in [5, 6] {
            let op = if i == 5 { 4 } else { 1 };
            events[i] = feature(&[11, op]);
            assert!(check(axis, &table, &events, true).is_err());
            events[i] = feature(&[11, op, 0, 0x33]);
            assert!(check(axis, &table, &events, true).is_err());
            events[i] = feature(&[11, op, 0, 0x32]);
        }
        for status in [0, 5] {
            events.push(Event::Feature {
                prefix: vec![1, 1],
                status,
            });
            assert!(check(axis, &table, &events, true)
                .unwrap_err()
                .contains("EEPROM"));
            events.pop();
        }
    }

    #[test]
    fn separates_callback_from_save_and_checks_partial_completions() {
        let axis = Axis::new(AxisSource::AuxZ).unwrap();
        let table = (0..=255).collect::<Vec<u8>>();
        let mut events = vec![feature(&[11, 3, 0, 0x32])];
        events.extend(table.chunks(59).map(|b| Event::Bulk(b.to_vec())));
        events.extend([feature(&[11, 4]), feature(&[11, 1]), Event::UploadFinished]);
        assert!(!check(axis, &table, &events, false).unwrap());
        events.push(feature(&[1, 1]));
        assert!(check(axis, &table, &events, false).unwrap());
        assert!(check(
            Axis::new(AxisSource::AuxRx).unwrap(),
            &table,
            &events,
            false
        )
        .is_err());
        events.swap(6, 7);
        assert!(check(axis, &table, &events, false).is_err());
        events.swap(6, 7);
        events[9] = Event::Feature {
            prefix: vec![1, 1],
            status: 5,
        };
        assert!(check(axis, &table, &events, false).is_err());
        events.pop();
        for bad in [vec![], vec![0; 65], vec![1; 59], vec![0]] {
            events[1] = Event::Bulk(bad);
            assert!(check(axis, &table, &events, false).is_err());
        }
    }
}
