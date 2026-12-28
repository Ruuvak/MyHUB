//! Parser for the raw USB device and configuration descriptors of a UVC camera.

use serde::Serialize;

use crate::control::{CAMERA_TERMINAL_BITS, PROCESSING_UNIT_BITS};

const DT_DEVICE: u8 = 0x01;
const DT_CONFIGURATION: u8 = 0x02;
const DT_INTERFACE: u8 = 0x04;
const DT_ENDPOINT: u8 = 0x05;
const DT_INTERFACE_ASSOCIATION: u8 = 0x0B;
const DT_CS_INTERFACE: u8 = 0x24;

const CLASS_AUDIO: u8 = 0x01;
const CLASS_VIDEO: u8 = 0x0E;
const SUBCLASS_VIDEO_CONTROL: u8 = 0x01;

const VC_HEADER: u8 = 0x01;
const VC_INPUT_TERMINAL: u8 = 0x02;
const VC_OUTPUT_TERMINAL: u8 = 0x03;
const VC_SELECTOR_UNIT: u8 = 0x04;
const VC_PROCESSING_UNIT: u8 = 0x05;
const VC_EXTENSION_UNIT: u8 = 0x06;

const ITT_CAMERA: u16 = 0x0201;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("descriptor data is truncated: need {needed} bytes, have {have}")]
    Truncated { needed: usize, have: usize },
    #[error("malformed descriptor at offset {offset}: {reason}")]
    Malformed { offset: usize, reason: &'static str },
}

/// The device descriptor without its string indexes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceDescriptor {
    pub bcd_usb: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub max_packet_size0: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub bcd_device: u16,
    pub num_configurations: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigHeader {
    pub total_length: u16,
    pub num_interfaces: u8,
    pub configuration_value: u8,
    pub attributes: u8,
    pub max_power_ma: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Endpoint {
    pub address: u8,
    pub attributes: u8,
    pub max_packet_size: u16,
    pub interval: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Interface {
    pub number: u8,
    pub alternate: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub endpoints: Vec<Endpoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InterfaceAssociation {
    pub first_interface: u8,
    pub interface_count: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

/// One set bit of a `bmControls` field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ControlBit {
    pub bit: u8,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InputTerminal {
    pub id: u8,
    pub terminal_type: u16,
    /// Empty for input terminals that are not cameras.
    pub controls: Vec<ControlBit>,
}

/// An output terminal (ids only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Terminal {
    pub id: u8,
    pub terminal_type: u16,
    pub source_id: u8,
}

/// A selector unit (ids only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unit {
    pub id: u8,
    pub source_ids: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProcessingUnit {
    pub id: u8,
    pub source_id: u8,
    pub controls: Vec<ControlBit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtensionUnit {
    pub id: u8,
    /// Canonical text form, upper case.
    pub guid: String,
    pub num_controls: u8,
    /// Control selectors whose `bmControls` bit is set (bit 0 is selector 1).
    pub selectors: Vec<u8>,
    pub source_ids: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct VideoControl {
    pub interface: u8,
    /// `bcdUVC` from the class-specific header.
    pub uvc_version: Option<u16>,
    pub input_terminals: Vec<InputTerminal>,
    pub output_terminals: Vec<Terminal>,
    pub selector_units: Vec<Unit>,
    pub processing_units: Vec<ProcessingUnit>,
    pub extension_units: Vec<ExtensionUnit>,
}

/// A descriptor this parser does not decode, kept as read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RawDescriptor {
    /// Interface the descriptor follows, if any.
    pub interface: Option<u8>,
    pub descriptor_type: u8,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Descriptors {
    pub config: ConfigHeader,
    /// One entry per interface and alternate setting.
    pub interfaces: Vec<Interface>,
    pub associations: Vec<InterfaceAssociation>,
    pub video_control: Vec<VideoControl>,
    /// Any audio interface or audio function is declared.
    pub has_audio: bool,
    pub unknown: Vec<RawDescriptor>,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub fn parse_device(bytes: &[u8]) -> Result<DeviceDescriptor, ParseError> {
    let Some(d) = bytes.get(..18) else {
        return Err(ParseError::Truncated {
            needed: 18,
            have: bytes.len(),
        });
    };
    if d[0] < 18 || d[1] != DT_DEVICE {
        return Err(ParseError::Malformed {
            offset: 0,
            reason: "not a device descriptor",
        });
    }
    Ok(DeviceDescriptor {
        bcd_usb: le16(d, 2),
        class: d[4],
        subclass: d[5],
        protocol: d[6],
        max_packet_size0: d[7],
        vendor_id: le16(d, 8),
        product_id: le16(d, 10),
        bcd_device: le16(d, 12),
        num_configurations: d[17],
    })
}

/// Parses one configuration descriptor. Bytes past `wTotalLength` are ignored.
pub fn parse_configuration(bytes: &[u8]) -> Result<Descriptors, ParseError> {
    if bytes.len() < 9 {
        return Err(ParseError::Truncated {
            needed: 9,
            have: bytes.len(),
        });
    }
    let total = usize::from(le16(bytes, 2));
    if bytes[0] < 9 || bytes[1] != DT_CONFIGURATION || total < usize::from(bytes[0]) {
        return Err(ParseError::Malformed {
            offset: 0,
            reason: "not a configuration descriptor",
        });
    }
    let Some(blob) = bytes.get(..total) else {
        return Err(ParseError::Truncated {
            needed: total,
            have: bytes.len(),
        });
    };

    let mut out = Descriptors {
        config: ConfigHeader {
            total_length: le16(blob, 2),
            num_interfaces: blob[4],
            configuration_value: blob[5],
            attributes: blob[7],
            max_power_ma: u16::from(blob[8]) * 2,
        },
        interfaces: Vec::new(),
        associations: Vec::new(),
        video_control: Vec::new(),
        has_audio: false,
        unknown: Vec::new(),
    };

    let mut offset = usize::from(blob[0]);
    while offset < blob.len() {
        let length = usize::from(blob[offset]);
        if length < 2 {
            return Err(ParseError::Malformed {
                offset,
                reason: "descriptor length below 2",
            });
        }
        let Some(d) = blob.get(offset..offset + length) else {
            return Err(ParseError::Truncated {
                needed: offset + length,
                have: blob.len(),
            });
        };
        parse_one(&mut out, d, offset)?;
        offset += length;
    }
    Ok(out)
}

fn need(d: &[u8], length: usize, offset: usize) -> Result<(), ParseError> {
    if d.len() < length {
        return Err(ParseError::Malformed {
            offset,
            reason: "descriptor too short for its type",
        });
    }
    Ok(())
}

fn parse_one(out: &mut Descriptors, d: &[u8], offset: usize) -> Result<(), ParseError> {
    let current = out.interfaces.last();
    let interface = current.map(|i| i.number);
    let in_video_control =
        current.is_some_and(|i| i.class == CLASS_VIDEO && i.subclass == SUBCLASS_VIDEO_CONTROL);

    match d[1] {
        DT_INTERFACE => {
            need(d, 9, offset)?;
            out.has_audio |= d[5] == CLASS_AUDIO;
            out.interfaces.push(Interface {
                number: d[2],
                alternate: d[3],
                class: d[5],
                subclass: d[6],
                protocol: d[7],
                endpoints: Vec::new(),
            });
            if d[5] == CLASS_VIDEO
                && d[6] == SUBCLASS_VIDEO_CONTROL
                && !out.video_control.iter().any(|v| v.interface == d[2])
            {
                out.video_control.push(VideoControl {
                    interface: d[2],
                    ..VideoControl::default()
                });
            }
        }
        DT_ENDPOINT => {
            need(d, 7, offset)?;
            let Some(owner) = out.interfaces.last_mut() else {
                return Err(ParseError::Malformed {
                    offset,
                    reason: "endpoint before any interface",
                });
            };
            owner.endpoints.push(Endpoint {
                address: d[2],
                attributes: d[3],
                max_packet_size: le16(d, 4),
                interval: d[6],
            });
        }
        DT_INTERFACE_ASSOCIATION => {
            need(d, 8, offset)?;
            out.has_audio |= d[4] == CLASS_AUDIO;
            out.associations.push(InterfaceAssociation {
                first_interface: d[2],
                interface_count: d[3],
                class: d[4],
                subclass: d[5],
                protocol: d[6],
            });
        }
        DT_CS_INTERFACE if in_video_control => {
            need(d, 3, offset)?;
            let number = interface.unwrap_or_default();
            let Some(vc) = out.video_control.iter_mut().find(|v| v.interface == number) else {
                return Ok(());
            };
            if !parse_video_control(vc, d, offset)? {
                out.unknown.push(raw(interface, d));
            }
        }
        _ => out.unknown.push(raw(interface, d)),
    }
    Ok(())
}

fn raw(interface: Option<u8>, d: &[u8]) -> RawDescriptor {
    RawDescriptor {
        interface,
        descriptor_type: d[1],
        bytes: d.to_vec(),
    }
}

/// Returns `false` for a subtype that is not decoded.
fn parse_video_control(vc: &mut VideoControl, d: &[u8], offset: usize) -> Result<bool, ParseError> {
    match d[2] {
        VC_HEADER => {
            need(d, 5, offset)?;
            vc.uvc_version = Some(le16(d, 3));
        }
        VC_INPUT_TERMINAL => {
            need(d, 8, offset)?;
            let terminal_type = le16(d, 4);
            let controls = if terminal_type == ITT_CAMERA {
                need(d, 15, offset)?;
                let size = usize::from(d[14]);
                need(d, 15 + size, offset)?;
                named_bits(&d[15..15 + size], &CAMERA_TERMINAL_BITS)
            } else {
                Vec::new()
            };
            vc.input_terminals.push(InputTerminal {
                id: d[3],
                terminal_type,
                controls,
            });
        }
        VC_OUTPUT_TERMINAL => {
            need(d, 9, offset)?;
            vc.output_terminals.push(Terminal {
                id: d[3],
                terminal_type: le16(d, 4),
                source_id: d[7],
            });
        }
        VC_SELECTOR_UNIT => {
            need(d, 5, offset)?;
            let pins = usize::from(d[4]);
            need(d, 5 + pins, offset)?;
            vc.selector_units.push(Unit {
                id: d[3],
                source_ids: d[5..5 + pins].to_vec(),
            });
        }
        VC_PROCESSING_UNIT => {
            need(d, 8, offset)?;
            let size = usize::from(d[7]);
            need(d, 8 + size, offset)?;
            vc.processing_units.push(ProcessingUnit {
                id: d[3],
                source_id: d[4],
                controls: named_bits(&d[8..8 + size], &PROCESSING_UNIT_BITS),
            });
        }
        VC_EXTENSION_UNIT => {
            need(d, 22, offset)?;
            let pins = usize::from(d[21]);
            need(d, 23 + pins, offset)?;
            let size = usize::from(d[22 + pins]);
            need(d, 23 + pins + size, offset)?;
            vc.extension_units.push(ExtensionUnit {
                id: d[3],
                guid: guid_text(&d[4..20]),
                num_controls: d[20],
                selectors: set_bits(&d[23 + pins..23 + pins + size])
                    .filter_map(|bit| bit.checked_add(1))
                    .collect(),
                source_ids: d[22..22 + pins].to_vec(),
            });
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Indexes of the set bits, least significant bit of the first byte first.
fn set_bits(field: &[u8]) -> impl Iterator<Item = u8> + '_ {
    (0..=u8::MAX)
        .zip(
            field
                .iter()
                .flat_map(|byte| (0..8).map(move |i| byte >> i & 1)),
        )
        .filter_map(|(index, value)| (value == 1).then_some(index))
}

fn named_bits(field: &[u8], names: &[&str]) -> Vec<ControlBit> {
    set_bits(field)
        .map(|bit| ControlBit {
            bit,
            name: names
                .get(usize::from(bit))
                .map_or_else(|| format!("bit {bit}"), |name| (*name).to_owned()),
        })
        .collect()
}

/// `guidExtensionCode` as `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`: the first three
/// fields are little endian on the wire, the last eight bytes are in order.
fn guid_text(b: &[u8]) -> String {
    let data1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let data2 = le16(b, 4);
    let data3 = le16(b, 6);
    let tail: String = b[10..16].iter().map(|x| format!("{x:02X}")).collect();
    format!(
        "{data1:08X}-{data2:04X}-{data3:04X}-{:02X}{:02X}-{tail}",
        b[8], b[9]
    )
}
