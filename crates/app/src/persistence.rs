//! Measure readable metadata separately from EEPROM or response-table contents.
use rhino_core::{
    native::{x55::Axis, Settings},
    AxisSource,
};
use std::{fs, path::Path};

fn axes() -> impl Iterator<Item = AxisSource> {
    AxisSource::ALL
        .into_iter()
        .filter(|&s| Axis::new(s).is_ok())
}

fn load(dir: &Path, source: AxisSource) -> Result<Settings, String> {
    let file = dir.join(format!("hid-{source}.json"));
    let json = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let value = serde_json::from_str(json.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    Axis::new(source)?
        .validate_settings(&value)
        .map_err(|e| format!("{source}: {e}"))?;
    Ok(value)
}

fn compare(before: &Path, after: &Path) -> Result<(), String> {
    let resolve = |p: &Path| {
        p.canonicalize()
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    if resolve(before)? == resolve(after)? {
        return Err("Choose two different snapshot directories".into());
    }
    let mut changes = 0;
    for source in axes() {
        let a = load(before, source)?;
        let b = load(after, source)?;
        if a == b {
            println!("{source} unchanged (center {})", a.center);
        } else {
            changes += 1;
            let old = serde_json::to_value(a).map_err(|e| e.to_string())?;
            let new = serde_json::to_value(b).map_err(|e| e.to_string())?;
            for (key, value) in old.as_object().ok_or("Invalid settings")? {
                if *value != new[key] {
                    println!("{source} {key} changed from {value} to {}", new[key]);
                }
            }
        }
    }
    println!(
        "Settings only. Device identity, power loss, firmware tables and EEPROM are unverified."
    );
    if changes > 0 {
        return Err(format!("Changed axis count: {changes}"));
    }
    Ok(())
}

fn capture(
    mut read: impl FnMut(AxisSource) -> Result<Settings, String>,
) -> Result<Vec<(AxisSource, Settings)>, String> {
    let mut values = Vec::new();
    for source in axes() {
        values.push((source, read(source)?));
    }
    for (source, first) in &values {
        if read(*source)? != *first {
            return Err(format!(
                "{source} changed between passes. Snapshot discarded."
            ));
        }
    }
    Ok(values)
}

pub fn run(command: &str, args: &[String]) -> Result<(), String> {
    match (command, args) {
        ("curve-snapshot", [out]) => {
            let dir = Path::new(out);
            if dir.try_exists().map_err(|e| e.to_string())? {
                return Err("Snapshot destination must be new".into());
            }
            let values = capture(rhino_input::curve::read)?;
            fs::create_dir(dir).map_err(|e| e.to_string())?;
            for (source, value) in values {
                let f = fs::File::create_new(dir.join(format!("hid-{source}.json")))
                    .map_err(|e| e.to_string())?;
                serde_json::to_writer_pretty(f, &value).map_err(|e| e.to_string())?;
            }
            println!("Two matching reads per axis saved in {out}. No settings changed.");
            Ok(())
        }
        ("curve-compare", [a, b]) => compare(Path::new(a), Path::new(b)),
        _ => Err("Expected curve-snapshot NEW_DIR or curve-compare BEFORE AFTER".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Settings {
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
    fn two_passes_require_stable_values() {
        let mut count = 0;
        assert_eq!(
            capture(|_| {
                count += 1;
                Ok(sample())
            })
            .unwrap()
            .len(),
            9
        );
        assert_eq!(count, 18);
        let mut n = 0;
        assert!(capture(|_| {
            n += 1;
            Ok(Settings {
                center: i32::from(n == 18),
                ..sample()
            })
        })
        .is_err());
        assert!(capture(|_| Err("Disconnected".into())).is_err());
    }
}
