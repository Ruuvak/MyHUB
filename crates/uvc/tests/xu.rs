//! XU policy tests on a synthetic descriptor. No device.

use uvc_proto::{Descriptors, XuDenied, XuPolicy, XuQuery, XuUnit, parse_configuration};

const EVERY_QUERY: [XuQuery; 8] = [
    XuQuery::GetInfo,
    XuQuery::GetLen,
    XuQuery::GetCur,
    XuQuery::GetMin,
    XuQuery::GetMax,
    XuQuery::GetDef,
    XuQuery::GetRes,
    XuQuery::SetCur,
];

/// A camera with three extension units: ids 3, 6 and 8.
fn camera() -> Descriptors {
    // Video control interface, then units with a two or three byte selector bitmap.
    let mut body = vec![9, 0x04, 0, 0, 0, 0x0E, 0x01, 0, 0];
    for (id, unit, bitmap) in [
        (3, XuUnit::DeviceInformation, [0x01, 0x08, 0x00]), // selectors 1, 12
        (6, XuUnit::PeripheralControl, [0x00, 0x80, 0x01]), // selectors 16, 17
        (8, XuUnit::Realtek, [0x00, 0x06, 0x00]),           // selectors 10, 11
    ] {
        body.extend_from_slice(&[28, 0x24, 0x06, id]);
        body.extend_from_slice(&guid_bytes(unit.guid()));
        body.extend_from_slice(&[3, 1, 2, 3]);
        body.extend_from_slice(&bitmap);
        body.push(0);
    }
    let total = (body.len() + 9) as u16;
    let mut blob = vec![9, 0x02];
    blob.extend_from_slice(&total.to_le_bytes());
    blob.extend_from_slice(&[1, 1, 0, 0x80, 250]);
    blob.extend_from_slice(&body);
    parse_configuration(&blob).unwrap()
}

/// Wire order: the first three fields little endian.
fn guid_bytes(text: &str) -> [u8; 16] {
    let mut b = u128::from_str_radix(&text.replace('-', ""), 16)
        .unwrap()
        .to_be_bytes();
    b[..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    b
}

#[test]
fn allowed_reads_pass_with_the_declared_unit_id() {
    let camera = camera();
    for (unit, selector, id) in [
        (XuUnit::DeviceInformation, 1, 3),
        (XuUnit::PeripheralControl, 16, 6),
    ] {
        let request = XuPolicy::check(&camera, unit.guid(), selector, XuQuery::GetCur).unwrap();
        assert_eq!((request.unit_id(), request.selector()), (id, selector));
    }
    // 4 declared selectors with GetLen and GetInfo, plus the two values.
    assert_eq!(XuPolicy::allowed_requests(&camera).len(), 10);
}

#[test]
fn writes_and_ranges_are_denied_everywhere() {
    let camera = camera();
    for unit in camera.video_control[0].extension_units.iter() {
        for &selector in &unit.selectors {
            let check = |query| XuPolicy::check(&camera, &unit.guid, selector, query);
            assert_eq!(check(XuQuery::SetCur), Err(XuDenied::Write));
            for query in [
                XuQuery::GetMin,
                XuQuery::GetMax,
                XuQuery::GetDef,
                XuQuery::GetRes,
            ] {
                assert!(check(query).is_err());
            }
        }
    }
}

#[test]
fn realtek_is_denied_for_every_query() {
    let camera = camera();
    for selector in [10, 11] {
        for query in EVERY_QUERY {
            assert!(XuPolicy::check(&camera, XuUnit::Realtek.guid(), selector, query).is_err());
        }
    }
    assert!(
        XuPolicy::allowed_requests(&camera)
            .iter()
            .all(|r| r.unit_id() != 8)
    );
}

#[test]
fn factory_reset_value_is_not_readable() {
    let guid = XuUnit::DeviceInformation.guid();
    assert_eq!(
        XuPolicy::check(&camera(), guid, 12, XuQuery::GetCur),
        Err(XuDenied::NotAllowed)
    );
}

#[test]
fn undeclared_selectors_and_units_are_denied() {
    let camera = camera();
    let check =
        |unit: XuUnit, selector| XuPolicy::check(&camera, unit.guid(), selector, XuQuery::GetLen);
    assert_eq!(
        check(XuUnit::DeviceInformation, 2),
        Err(XuDenied::NotDeclared)
    );
    assert_eq!(
        check(XuUnit::VideoStatistics, 1),
        Err(XuDenied::NotDeclared)
    );
}

#[test]
fn unknown_guid_is_denied() {
    let test_debug = "1F5D4CA9-DE11-4487-840D-50933C8EC8D1";
    assert_eq!(
        XuPolicy::check(&camera(), test_debug, 1, XuQuery::GetLen),
        Err(XuDenied::UnknownUnit)
    );
}

#[test]
fn discovery_uses_the_lowest_selector_and_never_a_realtek_one() {
    let mut camera = camera();
    let units = XuPolicy::units(&camera);
    assert_eq!(
        units,
        [XuUnit::DeviceInformation, XuUnit::PeripheralControl]
    );
    let selector = |camera: &Descriptors, unit| {
        XuPolicy::discovery_request(camera, unit).map(|r| (r.selector(), r.query()))
    };
    assert_eq!(selector(&camera, units[0]), Ok((1, XuQuery::GetLen)));
    assert_eq!(selector(&camera, units[1]), Ok((16, XuQuery::GetLen)));
    camera.video_control[0].extension_units[2].selectors.push(1);
    assert_eq!(selector(&camera, units[0]), Err(XuDenied::DiscoveryRefused));
}
