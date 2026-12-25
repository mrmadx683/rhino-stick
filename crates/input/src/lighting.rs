//! X-55 MI_02 LED brightness. The vendor's group feature uses report 9,
//! selector 2. No broadcast or device-wide EEPROM save is sent.
use crate::{discover, DeviceKind, RhinoInput};
use std::time::{Duration, Instant};

fn command(level: Option<u8>) -> Result<[u8; 64], String> {
    let mut packet = [0; 64];
    packet[0] = 9;
    packet[2] = 2;
    match level {
        None => packet[1] = 2,
        Some(v @ 0..=100) => packet[3] = v,
        _ => return Err("Brightness must be between 0 and 100 percent".into()),
    }
    Ok(packet)
}

fn reply(data: &[u8]) -> Option<u8> {
    match data {
        [255, 9, 2, 2, level @ 0..=100, ..] => Some(*level),
        _ => None,
    }
}

/// Read the device brightness, optionally changing it before reading back.
pub fn brightness(kind: DeviceKind, level: Option<u8>) -> Result<u8, String> {
    let _guard = crate::curve::lock()?;
    let packet = command(level)?;
    let api = hidapi::HidApi::new().map_err(|e| e.to_string())?;
    let devices = discover(&api);
    let mut matches = devices.iter().filter(|d| d.kind == kind && d.mi_index == 2);
    let info = matches.next().ok_or("LED control interface unavailable")?;
    if matches.next().is_some() {
        return Err("Multiple matching controllers connected".into());
    }
    let mut dev = RhinoInput::open(&api, info).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 64];
    // Start the asynchronous HID read before requesting the reply.
    dev.try_read_report(&mut buf).map_err(|e| e.to_string())?;
    if level.is_some() {
        dev.send_feature_report(packet[0], &packet[1..])
            .map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(25));
    }
    let query = command(None)?;
    dev.send_feature_report(query[0], &query[1..])
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_millis(800);
    while Instant::now() < deadline {
        let n = dev.read_report(&mut buf).map_err(|e| e.to_string())?;
        if let Some(actual) = reply(&buf[..n]) {
            if level.is_some_and(|v| v != actual) {
                return Err(format!(
                    "Device returned {actual}%. Refresh to check the current level."
                ));
            }
            return Ok(actual);
        }
    }
    Err("No LED response. Close the Saitek profiler and refresh.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn led_commands_are_scoped_and_bounded() {
        assert_eq!(&command(None).unwrap()[..4], &[9, 2, 2, 0]);
        for v in [0, 1, 50, 100] {
            let packet = command(Some(v)).unwrap();
            assert_eq!(&packet[..4], &[9, 0, 2, v]);
            assert!(packet[4..].iter().all(|&x| x == 0));
        }
        assert!(command(Some(101)).is_err());
    }
    #[test]
    fn led_reply_ignores_other_features_and_bad_values() {
        assert_eq!(reply(&[255, 9, 2, 2, 0]), Some(0));
        assert_eq!(reply(&[255, 9, 2, 2, 100, 0]), Some(100));
        for data in [
            &[255, 9, 2, 2][..],
            &[255, 9, 2, 2, 101],
            &[255, 11, 2, 2, 50],
            &[255, 9, 1, 2, 50],
        ] {
            assert_eq!(reply(data), None);
        }
    }
}
