//! Run with cargo run -p rhino-input --example bulk_probe
#[cfg(windows)]
fn main() -> Result<(), String> {
    use rhino_input::{bulk, DeviceKind};
    let passive = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--listen" => true,
        _ => return Err("Usage: bulk_probe [--listen]".into()),
    };
    let handles = bulk::probe(passive)?;
    let mut ok = true;
    for kind in [DeviceKind::Stick, DeviceKind::Throttle] {
        let paths: Vec<_> = handles.iter().filter(|(k, _)| *k == kind).collect();
        let label = kind.label();
        match paths.as_slice() {
            [(_, Ok(status))] => println!("{label} MI_01 read-only {status:?}"),
            [(_, Err(e))] => {
                ok = false;
                eprintln!("{label} MI_01 probe failed: {e}");
            }
            other => {
                ok = false;
                eprintln!("{label} MI_01 found {} matching paths", other.len());
            }
        }
    }
    if !ok {
        return Err("Incomplete bulk access".into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Saitek driver probe requires Windows");
}
