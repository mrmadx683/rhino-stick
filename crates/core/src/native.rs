//! Hardware settings and offline X-55 tables. The legacy bridge is opt-in.
pub mod x55;
use crate::AxisSource;
use serde::{Deserialize, Serialize};
#[cfg(feature = "vendor-bridge")]
use std::io::Write;
#[cfg(feature = "vendor-bridge")]
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub deadband: f64,
    pub curvature: f64,
    pub x_saturation: f64,
    pub y_saturation: f64,
    pub curve: String,
    pub center: i32,
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        if !matches!(self.curve.as_str(), "SCurve" | "JCurve")
            || !(0.0..=99.9).contains(&self.deadband)
            || !(-100.0..=100.0).contains(&self.curvature)
            || !(0.1..=100.0).contains(&self.x_saturation)
            || !(0.1..=100.0).contains(&self.y_saturation)
            || (self.deadband * 10.).round() >= (self.x_saturation * 10.).round()
        {
            return Err(
                "Invalid X-55 curve. Check percentages and keep deadband below X saturation."
                    .into(),
            );
        }
        Ok(())
    }
}

#[cfg(feature = "vendor-bridge")]
pub fn read(source: AxisSource) -> Result<String, String> {
    invoke(source, None)
}

#[cfg(feature = "vendor-bridge")]
pub fn read_settings(source: AxisSource) -> Result<Settings, String> {
    serde_json::from_str(&read(source)?).map_err(|e| format!("Invalid driver response: {e}"))
}

#[cfg(feature = "vendor-bridge")]
pub fn apply_settings(source: AxisSource, settings: &Settings) -> Result<String, String> {
    settings.validate()?;
    invoke(source, Some(settings))
}

#[cfg(feature = "vendor-bridge")]
fn invoke(source: AxisSource, settings: Option<&Settings>) -> Result<String, String> {
    if matches!(source, AxisSource::NippleX | AxisSource::NippleY) {
        return Err("The X-55 mini-stick supports monitoring only.".into());
    }
    // The only strings interpolated are enum names and validated curve names.
    let mut command = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; try {{ & ([scriptblock]::Create([Console]::In.ReadToEnd())) -Axis {}",
        source.name()
    );
    if let Some(s) = settings {
        command.push_str(&format!(
            " -Action Apply -Curve {} -Deadband {} -Curvature {} -XSaturation {} -YSaturation {}",
            s.curve, s.deadband, s.curvature, s.x_saturation, s.y_saturation
        ));
    } else {
        command.push_str(" -Action Read");
    }
    command.push_str(" } catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }");
    let root = std::env::var_os("SystemRoot").ok_or("Native X-55 settings require Windows")?;
    let mut ps = Command::new(
        std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        ps.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = ps
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            &command,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot start Windows PowerShell: {e}"))?;
    let sent = child
        .stdin
        .take()
        .unwrap()
        .write_all(include_bytes!("../../../scripts/native.ps1"));
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{}: {}", source.label(), error.trim()));
    }
    sent.map_err(|e| e.to_string())?;
    let result = String::from_utf8_lossy(&output.stdout);
    let data = result.trim_start_matches('\u{feff}').trim();
    let _: Settings =
        serde_json::from_str(data).map_err(|e| format!("Invalid driver response: {e}"))?;
    Ok(data.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_invalid_settings_before_opening_device() {
        let mut s = Settings {
            deadband: 0.,
            curvature: 0.,
            x_saturation: 100.,
            y_saturation: 100.,
            curve: "SCurve".into(),
            center: 32768,
        };
        assert!(s.validate().is_ok());
        s.deadband = 5.;
        s.x_saturation = 5.01;
        assert!(s.validate().is_err());
        s.x_saturation = 100.;
        s.curve = "Other".into();
        assert!(s.validate().is_err());
        s.curve = "JCurve".into();
        s.curvature = f64::NAN;
        assert!(s.validate().is_err());
        assert!(x55::Axis::new(AxisSource::NippleY).is_err());
    }
}
