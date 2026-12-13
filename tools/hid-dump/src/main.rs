//! `hid-dump` — phase 0 recon tool for the X-55 Rhino.
//!
//! `list`     enumerate HID interfaces (all of them, or filtered by VID/PID)
//! `dump`     print each interface's report descriptor as a decoded field table
//! `features` probe vendor feature report IDs
//! `watch`    poll input reports and show which fields move, with min/max seen
//! `modes`    log only button-mask changes (the M1/M2/M3 dial lives there)
//! `seed`     GET_REPORT(Input): read the current report without waiting

use std::process::ExitCode;
use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice};
use rhino_input::descriptor::{decode_input, Field};

const USAGE: &str = "\
hid-dump — HID inspector

usage:
  hid-dump list [--vid 0x0738] [--pid 0x2215] [--mi 0]
  hid-dump dump [--vid 0x0738] [--pid 0x2215] [--mi 0]
  hid-dump watch [--vid 0x0738] [--pid 0x2215] [--mi 0] [--seconds 15]
  hid-dump features [--vid 0x0738] [--mi 2]
  hid-dump modes [--seconds 60]   log button-mask changes (mode switch on 15/16/17)
  hid-dump seed  [--vid 0x0738] [--pid 0xA215] [--mi 0]   read the current input report

options:
  --vid HEX      filter by vendor id
  --pid HEX      filter by product id
  --mi N         filter by HID interface index (0 = main, 2 = second)
  --seconds N    watch duration (default 15)
  --quiet, -q    suppress the per-change log, print only the summary";

struct Filter {
    vid: Option<u16>,
    pid: Option<u16>,
    mi: Option<u8>,
    seconds: f64,
    quiet: bool,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        println!("{USAGE}");
        return ExitCode::from(2);
    };

    let filter = match parse_filter(&args[1..]) {
        Ok(f) => f,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };

    let result = match command {
        "list" => list(&filter),
        "dump" => dump(&filter),
        "features" => features(&filter),
        "modes" => modes(&filter),
        "seed" => seed(&filter),
        "watch" => watch(&filter),
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        other => {
            eprintln!("unknown command: {other}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn parse_filter(args: &[String]) -> Result<Filter, String> {
    let mut filter = Filter {
        vid: None,
        pid: None,
        mi: None,
        seconds: 15.0,
        quiet: false,
    };

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        if flag == "--quiet" || flag == "-q" {
            filter.quiet = true;
            i += 1;
            continue;
        }
        let value = args
            .get(i + 1)
            .ok_or_else(|| format!("{flag} needs a value"))?;
        match flag {
            "--vid" => filter.vid = Some(parse_hex(value)?),
            "--pid" => filter.pid = Some(parse_hex(value)?),
            "--mi" => {
                filter.mi = Some(
                    value
                        .parse()
                        .map_err(|_| format!("not an interface index: {value}"))?,
                )
            }
            "--seconds" | "-s" => {
                let parsed: f64 = value
                    .parse()
                    .map_err(|_| format!("not a number: {value}"))?;
                // Duration::from_secs_f64 panics on negative/NaN/infinite, and an
                // absurd window is never intended. Reject those as CLI errors.
                if !parsed.is_finite() || parsed <= 0.0 || parsed > 3600.0 {
                    return Err(format!(
                        "--seconds must be a finite number in (0, 3600]: {value}"
                    ));
                }
                filter.seconds = parsed;
            }
            other => return Err(format!("unknown option: {other}")),
        }
        i += 2;
    }
    Ok(filter)
}

fn parse_hex(value: &str) -> Result<u16, String> {
    // Strip a single 0x/0X prefix (not repeated), then parse as hex.
    let trimmed = value.trim();
    let trimmed = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    u16::from_str_radix(trimmed, 16).map_err(|_| format!("not a hex id (e.g. 0738): {value}"))
}

fn open_api() -> Result<HidApi, String> {
    HidApi::new().map_err(|e| format!("could not start hidapi: {e}"))
}

/// Paths of the interfaces matching the filter, in stable order.
fn matching(api: &HidApi, filter: &Filter) -> Vec<std::ffi::CString> {
    let mut paths = Vec::new();
    for info in api.device_list() {
        if filter.vid.is_some_and(|v| info.vendor_id() != v) {
            continue;
        }
        if filter.pid.is_some_and(|p| info.product_id() != p) {
            continue;
        }
        if filter
            .mi
            .is_some_and(|mi| rhino_input::parse_mi_index(&info.path().to_string_lossy()) != mi)
        {
            continue;
        }
        paths.push(info.path().to_owned());
    }
    paths.sort();
    paths
}

fn describe(info_path: &str) -> String {
    let mi = rhino_input::parse_mi_index(info_path);
    format!("MI_{mi:02}  {info_path}")
}

fn list(filter: &Filter) -> Result<(), String> {
    let api = open_api()?;
    let mut shown = 0;
    for info in api.device_list() {
        if filter.vid.is_some_and(|v| info.vendor_id() != v) {
            continue;
        }
        if filter.pid.is_some_and(|p| info.product_id() != p) {
            continue;
        }
        shown += 1;
        let path = info.path().to_string_lossy();
        println!(
            "{:04x}:{:04x}  mi={:<2}  if={:<2}  {:<28}  {}",
            info.vendor_id(),
            info.product_id(),
            rhino_input::parse_mi_index(&path),
            info.interface_number(),
            info.product_string().unwrap_or("(no product string)"),
            path,
        );
    }
    println!("\n{shown} interface(s).");
    Ok(())
}

fn dump(filter: &Filter) -> Result<(), String> {
    let api = open_api()?;
    let paths = matching(&api, filter);
    if paths.is_empty() {
        return Err("no matching HID interfaces".to_string());
    }

    for path in paths {
        let path_str = path.to_string_lossy().into_owned();
        println!("\n=== {} ===", describe(&path_str));
        let device = api
            .open_path(&path)
            .map_err(|e| format!("could not open {path_str}: {e}"))?;

        let fields = read_descriptor(&device)?;
        if fields.is_empty() {
            println!("  (no input fields in descriptor)");
        } else {
            println!(
                "  {:<4}  {:<6}  {:<6}  {:<9}  {:<9}  usage",
                "rid", "bit", "size", "logical", "phys"
            );
            for f in &fields {
                println!(
                    "  {:<4}  {:<6}  {:<6}  {:<9}  {:<9}  {}",
                    f.report_id,
                    f.bit_offset,
                    f.bit_size,
                    format!("{}..{}", f.logical_min, f.logical_max),
                    f.physical.as_deref().unwrap_or_default(),
                    f.usage_label(),
                );
            }
        }
    }
    Ok(())
}

fn read_descriptor(device: &HidDevice) -> Result<Vec<Field>, String> {
    let mut buf = [0u8; 4096];
    let len = device
        .get_report_descriptor(&mut buf)
        .map_err(|e| format!("could not read report descriptor: {e}"))?;
    if len == 0 {
        return Err("driver returned an empty report descriptor".to_string());
    }
    Ok(rhino_input::descriptor::parse_descriptor(&buf[..len]))
}

/// Probe every feature report ID on the matching interfaces.
///
/// Some of the X-55's state (notably mode/LED registers) is only exposed
/// through vendor feature reports, never through input reports.
fn features(filter: &Filter) -> Result<(), String> {
    let api = open_api()?;
    let paths = matching(&api, filter);
    if paths.is_empty() {
        return Err("no matching HID interfaces".to_string());
    }

    for path in paths {
        let path_str = path.to_string_lossy().into_owned();
        println!("\n=== {} ===", describe(&path_str));
        let device = api
            .open_path(&path)
            .map_err(|e| format!("could not open {path_str}: {e}"))?;
        device
            .set_blocking_mode(false)
            .map_err(|e| format!("could not configure {path_str}: {e}"))?;

        let mut found = 0;
        for id in 0u16..=255 {
            let mut buf = [0u8; 65];
            buf[0] = id as u8;
            if let Ok(n) = device.get_feature_report(&mut buf) {
                if n > 0 {
                    found += 1;
                    let shown: Vec<String> = buf[..n.min(buf.len())]
                        .iter()
                        .take(24)
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    println!("  feature {id:#04x} ({n} bytes): {}", shown.join(" "));
                }
            }
        }
        println!("  {found} readable feature report(s)");
    }
    Ok(())
}

/// Ask the device for its current input report with GET_REPORT(Input).
///
/// Some controllers (the X-55 throttle) only send a report when a control
/// moves, so this is how a freshly opened app learns the current position
/// without waiting for the user to touch something.
fn seed(filter: &Filter) -> Result<(), String> {
    let api = open_api()?;
    let paths = matching(&api, filter);
    if paths.is_empty() {
        return Err("no matching HID interface".to_string());
    }
    for path in paths {
        let path_str = path.to_string_lossy().into_owned();
        println!("=== {} ===", describe(&path_str));
        let device = api
            .open_path(&path)
            .map_err(|e| format!("could not open {path_str}: {e}"))?;
        let fields = read_descriptor(&device).unwrap_or_default();

        let mut buf = [0u8; 64];
        match device.get_input_report(&mut buf) {
            Ok(n) if n > 0 => {
                let hex: Vec<String> = buf[..n].iter().map(|b| format!("{b:02x}")).collect();
                println!("  {n} bytes: {}", hex.join(" "));
                for (index, value) in decode_input(&fields, &buf[..n]) {
                    let field = &fields[index];
                    println!(
                        "  page={:#06x} usage={:<3} value={value}",
                        field.usage_page, field.usage
                    );
                }
            }
            Ok(_) => println!("  0 bytes - device returned no report"),
            Err(e) => println!("  GET_REPORT(Input) failed: {e}"),
        }
    }
    Ok(())
}

/// Log only button-mask changes, with timestamps.
///
/// The X-55 reports its M1/M2/M3 mode dial as three mutually exclusive buttons
/// (15, 16, 17 on the stick), so this is the right tool for finding which
/// position the dial is in without drowning in axis noise.
fn modes(filter: &Filter) -> Result<(), String> {
    let api = open_api()?;
    let paths = matching(&api, filter);
    let path = paths
        .first()
        .ok_or_else(|| "no matching HID interface".to_string())?;
    let path_str = path.to_string_lossy().into_owned();
    println!("=== {} ===", describe(&path_str));

    let device = api
        .open_path(path)
        .map_err(|e| format!("could not open {path_str}: {e}"))?;
    device
        .set_blocking_mode(false)
        .map_err(|e| format!("could not configure {path_str}: {e}"))?;
    let fields = read_descriptor(&device)?;

    let start = Instant::now();
    let deadline = start + Duration::from_secs_f64(filter.seconds);
    let mut buf = [0u8; 256];
    let mut last_mask = u64::MAX;

    println!("logging button changes for {}s…", filter.seconds);
    while Instant::now() < deadline {
        let n = match device.read_timeout(&mut buf, 100) {
            Ok(0) => continue,
            Ok(n) => n,
            Err(e) => {
                println!("read error: {e}");
                break;
            }
        };

        let mut mask = 0u64;
        for (index, value) in decode_input(&fields, &buf[..n]) {
            let field = &fields[index];
            if field.usage_page == 0x09 && value != 0 && field.usage >= 1 && field.usage <= 64 {
                mask |= 1u64 << (field.usage - 1);
            }
        }

        if mask != last_mask {
            last_mask = mask;
            let pressed: Vec<String> = (0..52)
                .filter(|b| mask & (1 << b) != 0)
                .map(|b| (b + 1).to_string())
                .collect();
            let mode = [15, 16, 17]
                .iter()
                .position(|b| mask & (1 << (b - 1)) != 0)
                .map(|p| format!("M{}", p + 1))
                .unwrap_or_else(|| "M?".to_string());
            println!(
                "t={:7.2}s  mode={mode}  mask={mask:012x}  buttons=[{}]",
                start.elapsed().as_secs_f64(),
                pressed.join(", ")
            );
        }
    }
    Ok(())
}

fn watch(filter: &Filter) -> Result<(), String> {
    let api = open_api()?;
    let paths = matching(&api, filter);
    if paths.is_empty() {
        return Err("no matching HID interfaces".to_string());
    }

    for path in paths {
        let path_str = path.to_string_lossy().into_owned();
        println!("\n=== {} ===", describe(&path_str));
        let device = api
            .open_path(&path)
            .map_err(|e| format!("could not open {path_str}: {e}"))?;
        device
            .set_blocking_mode(false)
            .map_err(|e| format!("could not configure {path_str}: {e}"))?;

        let fields = match read_descriptor(&device) {
            Ok(f) => f,
            Err(e) => {
                println!("  {e}");
                continue;
            }
        };
        watch_device(&device, &fields, filter.seconds, filter.quiet);
    }
    Ok(())
}

fn watch_device(device: &HidDevice, fields: &[Field], seconds: f64, quiet: bool) {
    // Per-field extremes and distinct-value counts, keyed by field index.
    let mut see_min: Vec<Option<i64>> = vec![None; fields.len()];
    let mut see_max: Vec<Option<i64>> = vec![None; fields.len()];
    // Bounded set: only the first VALUE_CAP distinct values are retained (the
    // sole consumer prints up to 16). A long capture on a 16-bit axis would
    // otherwise grow this without limit. `distinct` counts all of them.
    const VALUE_CAP: usize = 64;
    let mut values: Vec<std::collections::BTreeSet<i64>> = vec![Default::default(); fields.len()];
    let mut distinct: Vec<u64> = vec![0; fields.len()];

    let mut buf = [0u8; 256];
    let deadline = Instant::now() + Duration::from_secs_f64(seconds);
    let mut reports = 0u64;
    let mut last: Option<Vec<u8>> = None;
    let start = Instant::now();

    println!("  watching for {seconds}s — move one control at a time…");
    if quiet {
        println!("  quiet capture: values are summarised when it ends");
    }
    while Instant::now() < deadline {
        let n = match device.read_timeout(&mut buf, 100) {
            Ok(0) => continue,
            Ok(n) => n,
            Err(e) => {
                println!("  read error: {e}");
                return;
            }
        };
        reports += 1;
        let frame = &buf[..n];
        if last.as_deref() == Some(frame) {
            continue;
        }
        last = Some(frame.to_vec());

        let decoded = decode_input(fields, frame);
        for (i, value) in decoded {
            let entry = &mut values[i];
            let known = entry.contains(&value);
            if !known {
                distinct[i] += 1;
                if entry.len() < VALUE_CAP {
                    entry.insert(value);
                }
            }
            let is_new = !known;
            let min = see_min[i].get_or_insert(value);
            let max = see_max[i].get_or_insert(value);
            if value < *min {
                *min = value;
            }
            if value > *max {
                *max = value;
            }
            if !quiet && is_new && entry.len() <= 16 {
                println!(
                    "  t={:6.2}s  #{:<3} {:<28} = {value}",
                    start.elapsed().as_secs_f64(),
                    i,
                    fields[i].usage_label(),
                );
            }
        }
    }

    println!("\n  {reports} reports in {seconds}s. Fields that moved:");
    for (i, field) in fields.iter().enumerate() {
        let (Some(min), Some(max)) = (see_min[i], see_max[i]) else {
            continue;
        };
        let distinct = distinct[i];
        if distinct > 1 || min != max {
            let sample: Vec<String> = values[i].iter().take(6).map(|v| v.to_string()).collect();
            println!(
                "  #{:<3} {:<28} min={min:<8} max={max:<8} distinct={distinct:<4} [{}]",
                i,
                field.usage_label(),
                sample.join(", ")
            );
        }
    }
}
