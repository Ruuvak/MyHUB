//! Probe for the Logitech Brio 300. Read only except `set ... --write`.
//!
//! Usage:
//! `brio_probe list`
//! `brio_probe descriptors [--json] [--raw]`
//! `brio_probe controls [--json]`
//! `brio_probe xu`
//! `brio_probe privacy`
//! `brio_probe set <control> <value[:unit]|auto> [--write]`
//!
//! * `list`: the camera's device and interface nodes with their drivers. The serial
//!   number is masked.
//! * `descriptors`: the device and first configuration descriptor, parsed. On Windows
//!   read through the parent hub with standard GET_DESCRIPTOR only, on Linux from sysfs.
//!   `--raw` adds a hex dump of the configuration descriptor. No string descriptor is
//!   fetched.
//! * `controls`: range, step, default, current value and auto/manual flags of the
//!   standard controls (Windows only for now). No stream is started.
//!
//! * `xu`: every extension unit query the read allowlist permits for this camera: length,
//!   info flags, and the value of the firmware version and microphone enable. On Windows
//!   it first prints which topology node each unit matched and what the others answered.
//!   Unit,
//!   selector and query come from the allowlist only, never from the command line.
//! * `privacy`: the state of the privacy shutter.
//!
//! * `set`: one standard image control, named as `controls` prints it (case ignored).
//!   Without `--write` it prints the range, the current value, the request and the
//!   policy's verdict, writes nothing and exits 0. With `--write` it writes once and
//!   reads back; a refusal or a different read-back is a failure (Windows only for now).
//!   A value without a unit is `raw`. Where `controls` shows another unit it must be
//!   named, e.g. `-5:log2s` for the exposure time on Windows. Nothing is converted.
//!
//! WRITING REQUIRES EXPLICIT USER APPROVAL for each run. No other command writes.
//!
//! Exit codes: 0 ok, 1 no camera found, 2 bad arguments, 3 failure.

use std::process::ExitCode;

use logitech_brio300::{
    CheckedXuRequest, ControlId, ControlPolicy, ControlReading, DISPLAY_NAME, ProbeError,
    ValueUnit, WriteDenied, WriteRequest, XuNode, XuQuery, XuSession, find_cameras,
    read_config_descriptor, read_controls, read_privacy, write_control,
};
use uvc_proto::{
    ControlBit, Descriptors, DeviceDescriptor, XuPolicy, XuUnit, parse_configuration, parse_device,
};

const USAGE: &str = "usage: brio_probe list | descriptors [--json] [--raw] | controls [--json] | xu | privacy | set <control> <value[:unit]|auto> [--write]";

enum Command {
    List,
    Descriptors {
        json: bool,
        raw: bool,
    },
    Controls {
        json: bool,
    },
    Xu,
    Privacy,
    Set {
        control: ControlId,
        request: WriteRequest,
        write: bool,
    },
}

fn parse_args(args: &[String]) -> Option<Command> {
    let (name, flags) = args.split_first()?;
    if name == "set" {
        return parse_set(flags);
    }
    let allowed: &[&str] = match name.as_str() {
        "descriptors" => &["--json", "--raw"],
        "controls" => &["--json"],
        _ => &[],
    };
    if !flags.iter().all(|f| allowed.contains(&f.as_str())) {
        return None;
    }
    let has = |flag: &str| flags.iter().any(|f| f == flag);
    match name.as_str() {
        "list" => Some(Command::List),
        "xu" => Some(Command::Xu),
        "privacy" => Some(Command::Privacy),
        "descriptors" => Some(Command::Descriptors {
            json: has("--json"),
            raw: has("--raw"),
        }),
        "controls" => Some(Command::Controls {
            json: has("--json"),
        }),
        _ => None,
    }
}

fn parse_set(args: &[String]) -> Option<Command> {
    let (control, value, write) = match args {
        [control, value] => (control, value, false),
        [control, value, flag] if flag == "--write" => (control, value, true),
        _ => return None,
    };
    let request = if value.eq_ignore_ascii_case("auto") {
        WriteRequest::Auto
    } else {
        let (number, unit) = match value.split_once(':') {
            Some((number, label)) => (number, ValueUnit::from_label(label)?),
            None => (value.as_str(), ValueUnit::Raw),
        };
        WriteRequest::Manual(number.parse().ok()?, unit)
    };
    Some(Command::Set {
        control: ControlId::from_name(control)?,
        request,
        write,
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = parse_args(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = match command {
        Command::List => list(),
        Command::Descriptors { json, raw } => descriptors(json, raw),
        Command::Controls { json } => controls(json),
        Command::Xu => xu(),
        Command::Privacy => privacy(),
        Command::Set {
            control,
            request,
            write,
        } => set(control, request, write),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            match error.downcast_ref::<ProbeError>() {
                Some(ProbeError::NotFound) => ExitCode::from(1),
                _ => ExitCode::from(3),
            }
        }
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn list() -> Result<()> {
    println!("{DISPLAY_NAME}");
    for node in find_cameras()? {
        let interface = node
            .interface
            .map_or_else(|| "device".to_owned(), |n| format!("interface {n}"));
        println!(
            "{interface}: {}  name={}  class={}  driver={}",
            node.id,
            node.name.as_deref().unwrap_or("-"),
            node.class.as_deref().unwrap_or("-"),
            node.service.as_deref().unwrap_or("-"),
        );
    }
    Ok(())
}

fn hex_dump(bytes: &[u8]) -> String {
    bytes
        .chunks(16)
        .enumerate()
        .map(|(row, chunk)| {
            let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
            format!("{:04X}  {}\n", row * 16, hex.join(" "))
        })
        .collect()
}

fn descriptors(json: bool, raw: bool) -> Result<()> {
    let bytes = read_config_descriptor()?;
    let device = parse_device(&bytes.device)?;
    let parsed = parse_configuration(&bytes.configuration);
    // A parse failure must not hide the bytes that caused it.
    if raw && (!json || parsed.is_err()) {
        println!(
            "configuration descriptor, {} bytes:",
            bytes.configuration.len()
        );
        print!("{}", hex_dump(&bytes.configuration));
    }
    let parsed = parsed?;
    if json {
        let mut value = serde_json::json!({ "device": device, "configuration": parsed });
        if raw {
            value["raw_configuration"] = serde_json::json!(hex_dump(&bytes.configuration));
        }
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        print_descriptors(&device, &parsed);
    }
    Ok(())
}

fn bits(controls: &[ControlBit]) -> String {
    controls
        .iter()
        .map(|c| format!("[{}] {}", c.bit, c.name))
        .collect::<Vec<_>>()
        .join(", ")
}

fn print_descriptors(device: &DeviceDescriptor, parsed: &Descriptors) {
    println!(
        "device {:04X}:{:04X}  bcdDevice {:04X}  USB {:04X}  configurations {}",
        device.vendor_id,
        device.product_id,
        device.bcd_device,
        device.bcd_usb,
        device.num_configurations
    );
    println!(
        "configuration {}: {} bytes, {} interfaces, {} mA",
        parsed.config.configuration_value,
        parsed.config.total_length,
        parsed.config.num_interfaces,
        parsed.config.max_power_ma
    );
    for a in &parsed.associations {
        println!(
            "function: interfaces {}+{}  class {:02X}/{:02X}/{:02X}",
            a.first_interface, a.interface_count, a.class, a.subclass, a.protocol
        );
    }
    for i in &parsed.interfaces {
        let endpoints: Vec<String> = i
            .endpoints
            .iter()
            .map(|e| format!("{:02X}({})", e.address, e.max_packet_size))
            .collect();
        println!(
            "interface {} alt {}: class {:02X}/{:02X}/{:02X}  endpoints {}",
            i.number,
            i.alternate,
            i.class,
            i.subclass,
            i.protocol,
            endpoints.join(" ")
        );
    }
    for vc in &parsed.video_control {
        let version = vc
            .uvc_version
            .map_or_else(|| "?".to_owned(), |v| format!("{v:04X}"));
        println!("VideoControl interface {}: UVC {version}", vc.interface);
        for t in &vc.input_terminals {
            println!("  input terminal {}: type {:04X}", t.id, t.terminal_type);
            println!("    controls: {}", bits(&t.controls));
        }
        for u in &vc.selector_units {
            println!("  selector unit {}: sources {:?}", u.id, u.source_ids);
        }
        for u in &vc.processing_units {
            println!("  processing unit {}: source {}", u.id, u.source_id);
            println!("    controls: {}", bits(&u.controls));
        }
        for u in &vc.extension_units {
            println!(
                "  extension unit {}: {}  bNumControls {}  sources {:?}",
                u.id, u.guid, u.num_controls, u.source_ids
            );
            println!("    selectors: {:?}", u.selectors);
        }
        for t in &vc.output_terminals {
            println!(
                "  output terminal {}: type {:04X}, source {}",
                t.id, t.terminal_type, t.source_id
            );
        }
    }
    println!(
        "audio interface declared: {}",
        if parsed.has_audio { "yes" } else { "no" }
    );
    println!("descriptors not decoded: {}", parsed.unknown.len());
}

fn controls(json: bool) -> Result<()> {
    let readings = read_controls()?;
    if json {
        println!("{}", serde_json::to_string_pretty(&readings)?);
    } else {
        for reading in &readings {
            print_control(reading);
        }
    }
    Ok(())
}

fn print_control(reading: &ControlReading) {
    let name = format!("{:?}", reading.id);
    let error = reading.error.as_deref().unwrap_or("-");
    let Some(r) = reading.range else {
        println!("{name:<24} not supported ({error})");
        return;
    };
    let current = r
        .current
        .map_or_else(|| format!("unread ({error})"), |v| v.to_string());
    let caps = match (r.auto_capable, r.manual_capable) {
        (true, true) => "auto+manual",
        (true, false) => "auto",
        (false, true) => "manual",
        (false, false) => "none",
    };
    let mode = match r.auto_enabled {
        Some(true) => "auto",
        Some(false) => "manual",
        None => "-",
    };
    println!(
        "{name:<24} unit {:<5} min {} max {} step {} default {} current {current}  caps {caps}  now {mode}",
        r.unit.label(),
        r.min,
        r.max,
        r.step,
        r.default
    );
}

fn hex_line(bytes: &[u8]) -> String {
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
    hex.join(" ")
}

/// The raw GET_INFO value (little endian) with its get and set bits.
fn info_text(info: &[u8]) -> String {
    let raw = info
        .iter()
        .rev()
        .fold(0u32, |raw, &byte| raw << 8 | u32::from(byte));
    format!(
        "0x{raw:0width$X} (get {}, set {})",
        raw & 1 != 0,
        raw & 2 != 0,
        width = info.len() * 2
    )
}

fn print_node(unit: &XuNode) {
    let found = match (unit.node, &unit.problem) {
        (Some(node), _) => format!("node {node}"),
        (None, Some(problem)) => format!("node not found ({problem})"),
        (None, None) => "node not found".to_owned(),
    };
    let selector = unit
        .selector
        .map_or_else(|| "-".to_owned(), |s| s.to_string());
    println!(
        "discovery: unit {} {}, selector {selector}: {found}",
        unit.unit_id,
        unit.unit.name()
    );
    for &(node, code) in &unit.set_support {
        println!("  node {node} SETSUPPORT: HRESULT 0x{code:08X}");
    }
    for &(node, code) in &unit.length_get {
        println!("  node {node} length read: HRESULT 0x{code:08X}");
    }
}

/// What a value probably means; the unit names and layouts are unconfirmed.
fn meaning(request: &CheckedXuRequest, value: &[u8]) -> String {
    match (request.unit(), request.selector(), value) {
        (XuUnit::DeviceInformation, 1, &[major, minor, low, high]) => format!(
            "firmware {major}.{minor}.{} (guess)",
            u16::from_le_bytes([low, high])
        ),
        (XuUnit::PeripheralControl, 16, &[enabled]) => format!("mic enabled byte {enabled}"),
        _ => String::new(),
    }
}

fn xu() -> Result<()> {
    let bytes = read_config_descriptor()?;
    let descriptors = parse_configuration(&bytes.configuration)?;
    let requests = XuPolicy::allowed_requests(&descriptors);
    if requests.is_empty() {
        return Err("the descriptor declares no extension unit on the allowlist".into());
    }
    let mut session = XuSession::open(&descriptors)?;
    for unit in session.units() {
        print_node(unit);
    }
    let mut answered = false;
    // The requests of one selector are next to each other.
    for group in
        requests.chunk_by(|a, b| (a.unit_id(), a.selector()) == (b.unit_id(), b.selector()))
    {
        let Some(first) = group.first() else {
            continue;
        };
        let lost = |u: &XuNode| u.unit == first.unit() && u.node.is_none();
        if session.units().iter().any(lost) {
            continue;
        }
        println!(
            "unit {} {}, selector {}",
            first.unit_id(),
            first.unit().name(),
            first.selector()
        );
        for request in group {
            let label = match request.query() {
                XuQuery::GetLen => "len",
                XuQuery::GetInfo => "info",
                _ => "cur",
            };
            match session.query(request) {
                Ok(reply) => {
                    answered = true;
                    let text = match (request.query(), reply.as_slice()) {
                        (XuQuery::GetLen, &[low, high]) => {
                            u16::from_le_bytes([low, high]).to_string()
                        }
                        (XuQuery::GetInfo, info) => info_text(info),
                        _ => format!("{}  {}", hex_line(&reply), meaning(request, &reply)),
                    };
                    println!("  {label:<5}{text}");
                }
                Err(error @ ProbeError::NotFound) => return Err(error.into()),
                Err(error) => println!("  {label:<5}error: {error}"),
            }
        }
    }
    if !answered {
        return Err("no extension unit query was answered".into());
    }
    Ok(())
}

fn privacy() -> Result<()> {
    match read_privacy()? {
        Some(true) => println!("privacy shutter: closed"),
        Some(false) => println!("privacy shutter: open"),
        None => println!("privacy shutter: not reported by the driver"),
    }
    Ok(())
}

fn set(control: ControlId, request: WriteRequest, write: bool) -> Result<()> {
    let before = read_controls()?
        .into_iter()
        .find(|reading| reading.id == control);
    let verdict = match &before {
        Some(reading) => {
            print!("before:    ");
            print_control(reading);
            ControlPolicy::check_write(control, request, reading)
        }
        None => Err(WriteDenied::Unsupported),
    };
    let requested = match request {
        WriteRequest::Manual(value, unit) => format!("{value} {} (manual)", unit.label()),
        WriteRequest::Auto => "auto".to_owned(),
    };
    println!("requested: {control:?} = {requested}");
    if !write {
        match verdict {
            Ok(_) => println!("dry run: allowed; add --write to send it. Nothing was written."),
            Err(denied) => println!("dry run: refused: {denied}. Nothing was written."),
        }
        return Ok(());
    }
    let checked = verdict.map_err(ProbeError::from)?;
    let after = write_control(&checked)?;
    print!("read back: ");
    print_control(&after);
    Ok(())
}
