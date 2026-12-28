//! Tests on a hand-built synthetic descriptor of a UVC 1.5 camera. No device.

use uvc_proto::{ParseError, parse_configuration};

const DEVICE_INFO_GUID: [u8; 16] = [
    0xE4, 0x8E, 0x67, 0x69, 0x0F, 0x41, 0xDB, 0x40, 0xA8, 0x50, 0x74, 0x20, 0xD7, 0xD8, 0x24, 0x0E,
];
const PERIPHERAL_GUID: [u8; 16] = [
    0x21, 0x2D, 0xE5, 0xFF, 0x30, 0x80, 0x2C, 0x4E, 0x82, 0xD9, 0xF5, 0x87, 0xD0, 0x05, 0x40, 0xBD,
];

/// Prefixes `body` with its `bLength`.
fn desc(body: &[u8]) -> Vec<u8> {
    let mut d = vec![body.len() as u8 + 1];
    d.extend_from_slice(body);
    d
}

fn extension_unit(id: u8, guid: [u8; 16], bitmap: &[u8]) -> Vec<u8> {
    let mut body = vec![0x24, 0x06, id];
    body.extend_from_slice(&guid);
    body.extend_from_slice(&[3, 1, 2, bitmap.len() as u8]);
    body.extend_from_slice(bitmap);
    body.push(0);
    desc(&body)
}

fn camera(extra: &[Vec<u8>]) -> Vec<u8> {
    let mut parts = vec![
        desc(&[0x0B, 0, 2, 0x0E, 0x03, 0, 0]),
        desc(&[0x04, 0, 0, 1, 0x0E, 0x01, 0, 0]),
        desc(&[0x24, 0x01, 0x50, 0x01, 0, 0, 0, 0, 0, 0, 1, 1]),
        // Camera terminal 1: bits 1, 2, 3, 9, 11.
        desc(&[
            0x24, 0x02, 1, 0x01, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0x0E, 0x0A, 0x00,
        ]),
        // Processing unit 2 from 1: bits 0, 1, 10, 12.
        desc(&[0x24, 0x05, 2, 1, 0, 0x40, 3, 0x03, 0x14, 0x00, 0, 0]),
        extension_unit(3, DEVICE_INFO_GUID, &[0x05]),
        extension_unit(4, PERIPHERAL_GUID, &[0x00, 0x80]),
        desc(&[0x24, 0x03, 5, 0x01, 0x01, 0, 4, 0]),
        desc(&[0x05, 0x83, 0x03, 0x10, 0x00, 8]),
        desc(&[0x04, 1, 0, 0, 0x0E, 0x02, 0, 0]),
        desc(&[0x24, 0x01, 1, 0, 0]),
    ];
    parts.extend_from_slice(extra);
    let body: Vec<u8> = parts.concat();
    let total = (body.len() + 9) as u16;
    let mut blob = vec![9, 0x02];
    blob.extend_from_slice(&total.to_le_bytes());
    blob.extend_from_slice(&[2, 1, 0, 0x80, 250]);
    blob.extend_from_slice(&body);
    blob
}

#[test]
fn parses_interfaces_units_and_guids() {
    let parsed = parse_configuration(&camera(&[])).unwrap();
    assert_eq!(parsed.config.max_power_ma, 500);
    assert_eq!(parsed.associations[0].interface_count, 2);
    assert_eq!(parsed.interfaces.len(), 2);
    assert_eq!(parsed.interfaces[0].endpoints[0].address, 0x83);
    let vc = &parsed.video_control[0];
    assert_eq!(vc.uvc_version, Some(0x0150));
    assert_eq!(vc.input_terminals[0].terminal_type, 0x0201);
    assert_eq!(vc.processing_units[0].source_id, 1);
    assert_eq!(vc.output_terminals[0].source_id, 4);
    let xu = &vc.extension_units;
    assert_eq!(xu[0].guid, "69678EE4-410F-40DB-A850-7420D7D8240E");
    assert_eq!(xu[1].guid, "FFE52D21-8030-4E2C-82D9-F587D00540BD");
    assert_eq!((xu[1].id, xu[1].num_controls), (4, 3));
    assert_eq!(xu[1].source_ids, [2]);
}

#[test]
fn decodes_control_bitmaps() {
    let parsed = parse_configuration(&camera(&[])).unwrap();
    let vc = &parsed.video_control[0];
    let names = |controls: &[uvc_proto::ControlBit]| -> Vec<String> {
        controls.iter().map(|c| c.name.clone()).collect()
    };
    assert_eq!(
        names(&vc.input_terminals[0].controls),
        [
            "Auto-Exposure Mode",
            "Auto-Exposure Priority",
            "Exposure Time (Absolute)",
            "Zoom (Absolute)",
            "PanTilt (Absolute)",
        ]
    );
    assert_eq!(
        names(&vc.processing_units[0].controls),
        [
            "Brightness",
            "Contrast",
            "Power Line Frequency",
            "White Balance Temperature, Auto",
        ]
    );
    assert_eq!(vc.extension_units[0].selectors, [1, 3]);
    assert_eq!(vc.extension_units[1].selectors, [16]);
}

#[test]
fn detects_an_audio_interface() {
    assert!(!parse_configuration(&camera(&[])).unwrap().has_audio);
    let audio = desc(&[0x04, 2, 0, 0, 0x01, 0x01, 0, 0]);
    assert!(parse_configuration(&camera(&[audio])).unwrap().has_audio);
}

#[test]
fn truncated_input_is_an_error() {
    let blob = camera(&[]);
    for length in 0..blob.len() {
        assert!(matches!(
            parse_configuration(&blob[..length]),
            Err(ParseError::Truncated { .. })
        ));
    }
}

#[test]
fn malformed_lengths_are_errors() {
    // A zero length descriptor, and an extension unit whose pin count runs past its end.
    let zero = vec![0, 0x24];
    assert!(parse_configuration(&camera(&[zero])).is_err());
    let mut blob = camera(&[]);
    let at = blob.windows(3).position(|w| w == [0x24, 0x06, 3]).unwrap() - 1;
    blob[at + 21] = 200;
    assert!(matches!(
        parse_configuration(&blob),
        Err(ParseError::Malformed { .. })
    ));
}

#[test]
fn unknown_descriptor_is_kept_raw() {
    let odd = desc(&[0xFE, 1, 2, 3]);
    let parsed = parse_configuration(&camera(std::slice::from_ref(&odd))).unwrap();
    let kept = parsed.unknown.last().unwrap();
    assert_eq!(kept.descriptor_type, 0xFE);
    assert_eq!(kept.interface, Some(1));
    assert_eq!(kept.bytes, odd);
}
