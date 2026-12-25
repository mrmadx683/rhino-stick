#[cfg(windows)]
fn main() -> Result<(), String> {
    use rhino_input::{bulk::winusb, DeviceKind};
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        let kind = match args.as_slice() {
            [flag, device] if flag == "--listen" && device == "stick" => DeviceKind::Stick,
            [flag, device] if flag == "--listen" && device == "throttle" => DeviceKind::Throttle,
            _ => return Err("Expected no arguments or --listen stick|throttle".into()),
        };
        let result = winusb::listen_once(kind)?;
        println!(
            "{kind:?} MI_01 verified. One passive bulk IN 83 read (300 ms timeout): {result:?}"
        );
        return Ok(());
    }
    let devices = rhino_input::bulk::winusb::probe()?;
    if devices.is_empty() {
        println!("No Rhino WinUSB MI_01 bindings found. No device opened.");
    }
    for (kind, result) in devices {
        result.map_err(|e| format!("{kind:?}: {e}"))?;
        println!("{kind:?} MI_01 matches bulk OUT 04 and IN 83, 64 bytes.");
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    println!("Windows only");
}
