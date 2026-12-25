//! Native X-55 monitoring, device settings and local calibration profiles.

use std::collections::HashMap;
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use hidapi::HidApi;
use rhino_core::{native, AxisKind, AxisSource, Capture, Engine, Inputs, Profiles};
use rhino_input::{discover, merge_report, Descriptors, DeviceKind, RhinoHid};
mod persistence;

const USAGE: &str = "\
rhino — Saitek X-55 Rhino profile engine

usage:
  rhino list-devices          list every Rhino HID interface found
  rhino led [stick|throttle|both] [0..100]
                              read or set live LED brightness in percent
  rhino run [options]         monitor physical HID values and buttons
  rhino buttons [options]     monitor physical button changes and MODE dial
  rhino hid-read SOURCE [--out PATH]   query MI_02 directly without vendor software
  rhino curve-snapshot NEW_DIR         query all nine axes twice over MI_02
  rhino curve-compare BEFORE AFTER     compare two snapshot directories offline
  rhino curve-table SOURCE --settings PATH --out FILE   generate offline bulk data
  rhino native-read SOURCE [--out PATH]
                              direct HID by default, vendor reference with vendor-bridge
  rhino native-apply SOURCE --settings PATH --confirm
                              legacy write (requires vendor-bridge feature)
  rhino profiles [options]    print or re-save local profile JSON
  rhino calibrate [options]   measure controls and save a local profile

run and buttons options:
  --seconds N                 stop after N seconds (0 or omitted = until Ctrl-C)
  --profiles PATH             load local mode names and preview axes in run

profiles options:
  --from PATH                 load an existing profile file (round-trips edits)
  --write PATH                save the resulting JSON to PATH

calibrate options:
  --seconds N                 capture window per control (default 4)
  --out PATH                  output profile file (default profiles.json)
  --only SOURCE               calibrate one control, e.g. `--only aux_rz` (repeatable)
  --yes                       do not wait for Enter before each capture
  --profiles PATH             source file (default: existing output or defaults)

Native axes: stick_x, stick_y, stick_twist, throttle_left, throttle_right,
             aux_z, aux_rx, aux_ry, aux_rz.
Only native-apply and led with a level write hardware. Local preview profiles use a different format.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        println!("{USAGE}");
        return ExitCode::from(2);
    };

    let rest = &args[1..];
    let result = match command {
        "list-devices" => list_devices(),
        "led" => led(rest),
        "native-read" => native_read(rest, false),
        "hid-read" => native_read(rest, true),
        "curve-snapshot" | "curve-compare" => persistence::run(command, rest),
        "curve-table" => curve_table(rest),
        "native-apply" => native_apply(rest),
        "run" => monitor(rest, false),
        "buttons" => monitor(rest, true),
        "profiles" => export_profiles(rest),
        "calibrate" => calibrate(rest),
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

fn open_api() -> Result<HidApi, String> {
    HidApi::new().map_err(|e| format!("could not start hidapi: {e}"))
}

fn led(args: &[String]) -> Result<(), String> {
    use DeviceKind::*;
    let usage = "usage: rhino led [stick|throttle|both] [0..100]";
    let targets: &[DeviceKind] = match args.first().map(String::as_str) {
        Some("stick") => &[Stick],
        Some("throttle") => &[Throttle],
        Some("both") | None => &[Stick, Throttle],
        _ => return Err(usage.into()),
    };
    if args.len() > 2 {
        return Err(usage.into());
    }
    let level = args
        .get(1)
        .map(|s| s.parse::<u8>().ok().filter(|v| *v <= 100).ok_or(usage))
        .transpose()?;
    let mut errors = Vec::new();
    for &kind in targets {
        match rhino_input::lighting::brightness(kind, level) {
            Ok(value) => println!("{}: {value}%", kind.label()),
            Err(e) => errors.push(format!("{}: {e}", kind.label())),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(", "))
    }
}

fn list_devices() -> Result<(), String> {
    let api = open_api()?;
    let devices = discover(&api);
    if devices.is_empty() {
        return Err(format!(
            "no Rhino HID interfaces found (looking for VID {:04x}). Is the stick plugged in?",
            rhino_input::VID_SAIKTEK
        ));
    }

    println!("{:<9}  {:<2}  {:<9}  path", "device", "MI", "VID:PID");
    for d in &devices {
        println!(
            "{:<9}  {:<2}  {:04x}:{:04x}  {}",
            d.kind.label(),
            d.mi_index,
            d.vid,
            d.pid,
            d.path.display()
        );
    }
    println!("\n{} interface(s).", devices.len());
    Ok(())
}

fn source_arg(args: &[String]) -> Result<AxisSource, String> {
    let name = args.first().ok_or("provide an axis name, e.g. stick_x")?;
    AxisSource::parse(name).ok_or_else(|| format!("unknown control: {name}"))
}

fn curve_table(args: &[String]) -> Result<(), String> {
    let source = source_arg(args)?;
    let [flag, path, out, dest] = &args[1..] else {
        return Err("Expected --settings PATH --out FILE".into());
    };
    if flag != "--settings" || out != "--out" {
        return Err("Expected --settings PATH --out FILE".into());
    }
    let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let settings =
        serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let axis = native::x55::Axis::new(source)?;
    let bytes = axis.table(&settings)?;
    let packets = axis.bulk_chunks(&bytes)?.len();
    let mut file = std::fs::File::create_new(dest).map_err(|e| format!("{dest}: {e}"))?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    println!(
        "Generated {} bytes for {source} offline ({packets} x 64 bytes). No device accessed.",
        bytes.len()
    );
    Ok(())
}

fn native_read(args: &[String], direct: bool) -> Result<(), String> {
    let source = source_arg(args)?;
    let path = match &args[1..] {
        [] => None,
        [flag, path] if flag == "--out" => Some(path),
        _ => return Err("usage: rhino [hid-read|native-read] SOURCE [--out PATH]".into()),
    };
    let json = if direct {
        serde_json::to_string(&rhino_input::curve::read(source)?).map_err(|e| e.to_string())?
    } else {
        #[cfg(feature = "vendor-bridge")]
        {
            native::read(source)?
        }
        #[cfg(not(feature = "vendor-bridge"))]
        {
            serde_json::to_string(&rhino_input::curve::read(source)?).map_err(|e| e.to_string())?
        }
    };
    if let Some(path) = path {
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("cannot create {path}: {e}"))?;
        writeln!(file, "{json}").map_err(|e| format!("cannot write {path}: {e}"))?;
        println!("Saved {source} native settings to {path}");
    } else {
        println!("{json}");
    }
    Ok(())
}

#[cfg(any(test, feature = "vendor-bridge"))]
fn parse_apply(args: &[String]) -> Result<(AxisSource, &str), String> {
    let source = source_arg(args)?;
    let usage =
        "writing device settings requires: rhino native-apply SOURCE --settings PATH --confirm";
    match &args[1..] {
        [flag, path, confirm]
            if flag == "--settings" && confirm == "--confirm" && !path.starts_with("--") =>
        {
            Ok((source, path))
        }
        [confirm, flag, path]
            if flag == "--settings" && confirm == "--confirm" && !path.starts_with("--") =>
        {
            Ok((source, path))
        }
        _ => Err(usage.into()),
    }
}

#[cfg(not(feature = "vendor-bridge"))]
fn native_apply(_: &[String]) -> Result<(), String> {
    Err(
        "Hardware curve writes are disabled in this build. Use curve-table for offline review."
            .into(),
    )
}

#[cfg(feature = "vendor-bridge")]
fn native_apply(args: &[String]) -> Result<(), String> {
    let (source, path) = parse_apply(args)?;
    let json = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let settings: native::Settings = serde_json::from_str(json.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("invalid native settings in {path}: {e}"))?;
    println!("{}", native::apply_settings(source, &settings)?);
    Ok(())
}

/// Render a merged button mask as physical button numbers (1-based).
fn button_list(mask: u64) -> String {
    let mut parts = Vec::new();
    for bit in 0..64u32 {
        if mask & (1u64 << bit) != 0 {
            let number = bit + 1;
            // Name the half of the merged mask the button came from, which is
            // what tells you whether a stray press is stick or throttle.
            let label = if number <= rhino_core::STICK_BUTTON_COUNT {
                format!("stick{number}")
            } else {
                format!("throttle{}", number - rhino_core::STICK_BUTTON_COUNT)
            };
            parts.push(label);
        }
    }
    if parts.is_empty() {
        "(none)".to_string()
    } else {
        parts.join(", ")
    }
}

fn is_stick(source: AxisSource) -> bool {
    matches!(
        source,
        AxisSource::StickX | AxisSource::StickY | AxisSource::StickTwist
    )
}

fn monitor(args: &[String], buttons_only: bool) -> Result<(), String> {
    let opts = RunOptions::parse(args)?;
    let profiles = match &opts.profiles {
        Some(path) => Profiles::load(path)?,
        None => Profiles::default_rhino(),
    };
    for problem in profiles.validate() {
        eprintln!("profile warning: {problem}");
    }

    let api = open_api()?;
    let mut hid = RhinoHid::open_all(&api).map_err(|e| e.to_string())?;
    let descriptors = read_descriptors(&mut hid)?;
    let mut engine = Engine::new(profiles, 3);
    let mut inputs = Inputs::default();
    let mut seen_stick = false;
    let mut seen_throttle = false;
    let mut last_buttons = None;
    let mut last_axes = None;
    let mut last_mode = None;
    let mut next_axes = Instant::now();
    println!("Read-only monitor. Move each controller for its first reading. Ctrl-C stops.");
    let deadline =
        (opts.seconds > 0.0).then(|| Instant::now() + Duration::from_secs_f64(opts.seconds));
    while deadline.is_none_or(|end| Instant::now() < end) {
        let mut io_error = None;
        for (kind, report) in hid.poll_main(&mut io_error) {
            merge_report(kind, &report, &descriptors, &mut inputs);
            match kind {
                DeviceKind::Stick => seen_stick = true,
                DeviceKind::Throttle => seen_throttle = true,
            }
            let state = (inputs.buttons, seen_stick, seen_throttle);
            if last_buttons != Some(state) {
                let scope = match (seen_stick, seen_throttle) {
                    (true, true) => "buttons",
                    (true, false) => "buttons (stick only)",
                    _ => "buttons (throttle only)",
                };
                println!("{scope}: {}", button_list(inputs.buttons));
                last_buttons = Some(state);
            }
        }
        if let Some(err) = io_error {
            return Err(format!("device read failed: {err}"));
        }
        engine.observe_buttons(inputs.buttons);
        if let Some(mode) = engine.dial_slot() {
            if last_mode != Some(mode) {
                println!("dial: M{} ({})", mode + 1, engine.profile().name);
                last_mode = Some(mode);
                last_axes = None;
            }
        }
        let axes = (
            seen_stick,
            seen_throttle,
            inputs.stick,
            inputs.throttle,
            inputs.aux,
            inputs.nipple,
            inputs.hats,
        );
        if !buttons_only
            && (seen_stick || seen_throttle)
            && Instant::now() >= next_axes
            && last_axes != Some(axes)
        {
            if seen_stick {
                println!(
                    "stick [X Y twist] {:?}  hat (centidegrees, -1 released) {}",
                    inputs.stick, inputs.hats[0]
                );
            }
            if seen_throttle {
                println!(
                    "throttle [L R] {:?}  base [Z Rx Rz Ry] {:?}  mini [X Y] {:?}",
                    inputs.throttle, inputs.aux, inputs.nipple
                );
            }
            if opts.profiles.is_some() {
                let preview = engine
                    .profile()
                    .axes
                    .iter()
                    .filter(|axis| {
                        axis.config.enabled
                            && if is_stick(axis.source) {
                                seen_stick
                            } else {
                                seen_throttle
                            }
                    })
                    .map(|axis| {
                        format!(
                            "{}={:.3}",
                            axis.source,
                            axis.config.process(axis.source.sample(&inputs))
                        )
                    })
                    .collect::<Vec<_>>();
                println!(
                    "local preview M{}: {}",
                    engine.slot() + 1,
                    preview.join(" ")
                );
            }
            last_axes = Some(axes);
            next_axes = Instant::now() + Duration::from_millis(150);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

/// Read both devices' report descriptors, reporting which are present.
fn read_descriptors(hid: &mut RhinoHid) -> Result<Descriptors, String> {
    let descriptors = Descriptors::read(hid).map_err(|e| format!("report descriptor: {e}"))?;
    for (kind, fields) in [
        (DeviceKind::Stick, &descriptors.stick),
        (DeviceKind::Throttle, &descriptors.throttle),
    ] {
        if fields.is_empty() {
            println!("{}: not present", kind.label());
        } else {
            println!("{}: {} HID fields", kind.label(), fields.len());
        }
    }
    if descriptors.is_empty() {
        return Err("neither the stick nor the throttle is connected".to_string());
    }
    Ok(descriptors)
}

struct RunOptions {
    seconds: f64,
    profiles: Option<std::path::PathBuf>,
}

impl RunOptions {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut opts = Self {
            seconds: 0.0,
            profiles: None,
        };
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--seconds" | "-s" => {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| "--seconds needs a number".to_string())?;
                    opts.seconds = value
                        .parse::<f64>()
                        .map_err(|_| format!("not a number: {value}"))?;
                    if !opts.seconds.is_finite() || !(0.0..=86_400.0).contains(&opts.seconds) {
                        return Err("--seconds must be between 0 and 86400".into());
                    }
                    i += 2;
                }
                "--profiles" | "-p" => {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| "--profiles needs a file path".to_string())?;
                    opts.profiles = Some(value.into());
                    i += 2;
                }
                other => return Err(format!("unknown monitor option: {other}")),
            }
        }
        Ok(opts)
    }
}

fn export_profiles(args: &[String]) -> Result<(), String> {
    // Accept an optional input file so an edited profile can be pretty-printed
    // or re-saved; without it, dump the built-in defaults.
    let mut in_path: Option<&str> = None;
    let mut out_path: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--write" | "-w" => {
                out_path = Some(
                    args.get(i + 1)
                        .map(String::as_str)
                        .ok_or_else(|| "--write needs a path".to_string())?,
                );
                i += 2;
            }
            "--from" | "-f" => {
                in_path = Some(
                    args.get(i + 1)
                        .map(String::as_str)
                        .ok_or_else(|| "--from needs a path".to_string())?,
                );
                i += 2;
            }
            other => {
                // Bare path: treat as input for convenience.
                if in_path.is_none() {
                    in_path = Some(other);
                } else {
                    return Err(format!("unexpected argument: {other}"));
                }
                i += 1;
            }
        }
    }

    let profiles = match in_path {
        Some(path) => Profiles::load(path)?,
        None => Profiles::default_rhino(),
    };
    for problem in profiles.validate() {
        eprintln!("profile warning: {problem}");
    }

    match out_path {
        None => {
            let json = serde_json::to_string_pretty(&profiles)
                .map_err(|e| format!("failed to serialize profiles: {e}"))?;
            println!("{json}");
        }
        Some(path) => {
            profiles.save(path)?;
            println!("wrote {path}");
        }
    }
    Ok(())
}

fn calibrate(args: &[String]) -> Result<(), String> {
    let opts = CalibrateOptions::parse(args)?;

    let mut profiles = match &opts.profiles {
        Some(path) => Profiles::load(path)?,
        None if opts.out.exists() => Profiles::load(&opts.out)?,
        None => Profiles::default_rhino(),
    };
    for problem in profiles.validate() {
        eprintln!("profile warning: {problem}");
    }

    let mut targets = calibratable_sources(&profiles);
    if !opts.only.is_empty() {
        targets.retain(|source| opts.only.contains(source));
        if targets.is_empty() {
            return Err(
                "none of the requested controls are used by these profiles (try --only aux_rz)"
                    .to_string(),
            );
        }
    }
    if targets.is_empty() {
        return Err("these profiles do not drive any axes".to_string());
    }

    let api = open_api()?;
    let mut hid = RhinoHid::open_all(&api).map_err(|e| e.to_string())?;
    let descriptors = read_descriptors(&mut hid)?;

    println!(
        "\ncalibrating {} control(s), {:.0}s each.",
        targets.len(),
        opts.seconds
    );
    println!("  centred axes: sweep slowly to every stop, then let go and leave it centred");
    println!("  levers: sweep from idle to full, then leave it at idle\n");

    let mut captures: HashMap<AxisSource, Capture> = HashMap::new();

    for (index, source) in targets.iter().copied().enumerate() {
        let binding = binding_for(&profiles, source);
        let kind = binding.map(|b| b.config.kind).unwrap_or(AxisKind::Centered);
        let logical_span = binding
            .map(|b| b.config.raw_max.saturating_sub(b.config.raw_min).max(1))
            .unwrap_or(1023);

        println!("[{}/{}] {}", index + 1, targets.len(), source.label());
        println!(
            "      {}",
            match kind {
                AxisKind::Centered => "sweep to every stop, then leave it centred",
                AxisKind::OneSidedMin => "sweep from idle to full, then leave it at idle",
                AxisKind::OneSidedMax => "sweep from full to idle, then leave it at idle",
            }
        );

        if !opts.assume_yes {
            wait_for_enter("      press Enter to start… ")?;
        }
        print!("      capturing {:.0}s — move it now…", opts.seconds);
        io::stdout().flush().ok();
        let capture = capture_axis(&mut hid, source, logical_span, opts.seconds, &descriptors)?;
        println!();

        if capture.is_valid() {
            println!(
                "      min {}, max {}, span {}, rest {}",
                capture.min().unwrap_or(0),
                capture.max().unwrap_or(0),
                capture.span(),
                capture.rest()
            );
            if kind == AxisKind::Centered {
                let margin = (capture.span() / 50).max(1);
                if capture.rest() - capture.min().unwrap_or(0) <= margin
                    || capture.max().unwrap_or(0) - capture.rest() <= margin
                {
                    println!("      warning: released at an end stop; centre may be wrong");
                }
            }
        } else {
            println!(
                "      no usable movement (span {}); keeping the previous calibration",
                capture.span()
            );
        }
        captures.insert(source, capture);
    }

    let mut updated = 0;
    let mut unchanged = 0;
    for profile in [&mut profiles.m1, &mut profiles.m2, &mut profiles.m3] {
        for binding in &mut profile.axes {
            if let Some(capture) = captures.get(&binding.source) {
                if capture.apply(&mut binding.config) {
                    updated += 1;
                } else {
                    unchanged += 1;
                }
            }
        }
    }

    if updated == 0 {
        println!(
            "\nno usable calibration was captured ({} control(s) left as they were); {} not written",
            unchanged,
            opts.out.display()
        );
        return Ok(());
    }

    profiles.save(&opts.out)?;
    println!(
        "\nwrote {} — {} calibration(s) updated across M1/M2/M3, {} left as they were",
        opts.out.display(),
        updated,
        unchanged
    );
    println!("use it with: rhino run --profiles {}", opts.out.display());
    Ok(())
}

/// Sources referenced by any profile, in the order M1 lists them.
fn calibratable_sources(profiles: &Profiles) -> Vec<AxisSource> {
    let mut out = Vec::new();
    for profile in [&profiles.m1, &profiles.m2, &profiles.m3] {
        for binding in &profile.axes {
            if !out.contains(&binding.source) {
                out.push(binding.source);
            }
        }
    }
    out
}

fn binding_for(profiles: &Profiles, source: AxisSource) -> Option<&rhino_core::AxisBinding> {
    for profile in [&profiles.m1, &profiles.m2, &profiles.m3] {
        if let Some(binding) = profile.axes.iter().find(|b| b.source == source) {
            return Some(binding);
        }
    }
    None
}

fn wait_for_enter(prompt: &str) -> Result<(), String> {
    print!("{prompt}");
    io::stdout().flush().ok();
    let mut line = String::new();
    let read = io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("could not read stdin: {e}"))?;
    if read == 0 {
        return Err("stdin closed — use --yes for non-interactive runs".to_string());
    }
    Ok(())
}

/// Record one control for `seconds`, ignoring the first moments so that
/// startup zeros cannot be mistaken for travel.
fn capture_axis(
    hid: &mut RhinoHid,
    source: AxisSource,
    logical_span: i32,
    seconds: f64,
    descriptors: &Descriptors,
) -> Result<Capture, String> {
    let mut seen = false;
    let mut inputs = Inputs::default();
    let mut io_error: Option<rhino_input::InputError> = None;
    let mut capture = Capture::new(logical_span);
    let warm = Instant::now() + Duration::from_millis(250);
    let deadline = warm + Duration::from_secs_f64(seconds.clamp(0.1, 300.0));
    while Instant::now() < deadline {
        for (kind, report) in hid.poll_main(&mut io_error) {
            if (kind == DeviceKind::Stick) == is_stick(source) {
                merge_report(kind, &report, descriptors, &mut inputs);
                seen = true;
            }
        }
        if let Some(err) = io_error.take() {
            return Err(format!("device read failed during calibration: {err}"));
        }
        // A silent throttle must never contribute a synthetic minimum of zero.
        if seen && Instant::now() >= warm {
            capture.record(source.sample(&inputs));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(capture)
}

struct CalibrateOptions {
    profiles: Option<std::path::PathBuf>,
    out: std::path::PathBuf,
    seconds: f64,
    assume_yes: bool,
    only: Vec<AxisSource>,
}

impl CalibrateOptions {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut opts = Self {
            profiles: None,
            out: "profiles.json".into(),
            seconds: 4.0,
            assume_yes: false,
            only: Vec::new(),
        };
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--profiles" | "-p" => {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| "--profiles needs a file path".to_string())?;
                    opts.profiles = Some(value.into());
                    i += 2;
                }
                "--out" | "-o" => {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| "--out needs a file path".to_string())?;
                    opts.out = value.into();
                    i += 2;
                }
                "--seconds" | "-s" => {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| "--seconds needs a number".to_string())?;
                    opts.seconds = value
                        .parse::<f64>()
                        .map_err(|_| format!("not a number: {value}"))?;
                    if !opts.seconds.is_finite() || opts.seconds <= 0.0 {
                        return Err("--seconds must be greater than zero".to_string());
                    }
                    i += 2;
                }
                "--only" => {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| "--only needs a control name".to_string())?;
                    let source = AxisSource::parse(value)
                        .ok_or_else(|| format!("unknown control: {value}"))?;
                    opts.only.push(source);
                    i += 2;
                }
                "--yes" | "-y" => {
                    opts.assume_yes = true;
                    i += 1;
                }
                other => return Err(format!("unknown option for calibrate: {other}")),
            }
        }
        Ok(opts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn writes_require_axis_file_and_explicit_confirmation() {
        for line in [
            "",
            "stick_x --settings backup.json",
            "stick_x --settings --confirm",
            "stick_x --settings backup.json --yes",
            "unknown --settings backup.json --confirm",
            "stick_x --settings backup.json --confirm extra",
        ] {
            assert!(parse_apply(&args(line)).is_err(), "{line}");
        }
        for line in [
            "stick_x --settings backup.json --confirm",
            "stick_x --confirm --settings backup.json",
        ] {
            assert_eq!(
                parse_apply(&args(line)).unwrap(),
                (AxisSource::StickX, "backup.json")
            );
        }
    }

    #[test]
    fn monitor_rejects_invalid_time_and_output_options() {
        for line in [
            "--seconds NaN",
            "--seconds -1",
            "--seconds inf",
            "--device 1",
        ] {
            assert!(RunOptions::parse(&args(line)).is_err(), "{line}");
        }
        assert_eq!(
            RunOptions::parse(&args("--seconds 0")).unwrap().seconds,
            0.0
        );
    }

    #[test]
    fn physical_button_numbers_restart_at_throttle() {
        assert_eq!(
            button_list(1 | (1 << rhino_core::STICK_BUTTON_COUNT)),
            "stick1, throttle1"
        );
    }
}
