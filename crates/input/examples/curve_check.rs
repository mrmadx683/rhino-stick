//! Exercise the exact GUI read and WinUSB readiness checks without applying settings.
#[cfg(windows)]
fn main() -> Result<(), String> {
    use rhino_core::{
        native::x55::{Axis, CurvePlan},
        AxisSource,
    };
    for source in AxisSource::ALL {
        if Axis::new(source).is_err() {
            continue;
        }
        let loaded = rhino_input::curve::hardware::inspect(source)?;
        let plan = CurvePlan::new(source, &loaded.settings)?;
        let status = match loaded.target {
            Ok(_) => "WinUSB paired".to_string(),
            Err(message) => message,
        };
        println!(
            "{source} {} bytes, dead zone {}%, {status}",
            plan.table().len(),
            loaded.settings.deadband
        );
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    println!("Windows only");
}
