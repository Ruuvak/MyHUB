//! Control write policy tests. No device.

use uvc_proto::{
    ControlId, ControlPolicy, ControlRange, ControlReading, ValueUnit, WriteDenied, WriteRequest,
};

/// Range 100..=200 in steps of 10, manual only, current 130.
fn reading(id: ControlId) -> ControlReading {
    ControlReading {
        id,
        supported: true,
        range: Some(ControlRange {
            unit: ValueUnit::Raw,
            min: 100,
            max: 200,
            step: 10,
            default: 150,
            current: Some(130),
            auto_capable: false,
            manual_capable: true,
            auto_enabled: Some(false),
        }),
        error: None,
    }
}

/// A manual request in raw units.
fn manual(value: i32) -> WriteRequest {
    WriteRequest::Manual(value, ValueUnit::Raw)
}

fn check(
    reading: &ControlReading,
    request: WriteRequest,
) -> Result<uvc_proto::CheckedControlWrite, WriteDenied> {
    ControlPolicy::check_write(reading.id, request, reading)
}

#[test]
fn a_value_in_range_passes() {
    let brightness = reading(ControlId::Brightness);
    for value in [100, 140, 200] {
        let write = check(&brightness, manual(value)).unwrap();
        assert_eq!((write.value(), write.auto()), (value, false));
    }
}

#[test]
fn out_of_range_and_off_step_are_refused_without_clamping() {
    let brightness = reading(ControlId::Brightness);
    for value in [90, 210, i32::MIN, i32::MAX] {
        assert!(matches!(
            check(&brightness, manual(value)),
            Err(WriteDenied::OutOfRange { .. })
        ));
    }
    assert!(matches!(
        check(&brightness, manual(145)),
        Err(WriteDenied::OffStep { .. })
    ));
}

#[test]
fn unlisted_controls_are_refused() {
    for id in [ControlId::Zoom, ControlId::Focus, ControlId::ColorEnable] {
        assert_eq!(
            check(&reading(id), manual(140)),
            Err(WriteDenied::NotWritable)
        );
    }
    // Privacy is not even a control this crate can name.
    assert_eq!(ControlId::from_name("privacy"), None);
}

#[test]
fn what_the_camera_does_not_support_is_refused() {
    let mut brightness = reading(ControlId::Brightness);
    brightness.supported = false;
    assert_eq!(
        check(&brightness, manual(140)),
        Err(WriteDenied::Unsupported)
    );
}

#[test]
fn auto_needs_the_capability_and_an_auto_control() {
    let mut white = reading(ControlId::WhiteBalanceTemperature);
    assert_eq!(check(&white, WriteRequest::Auto), Err(WriteDenied::NoAuto));
    white.range.as_mut().unwrap().auto_capable = true;
    let write = check(&white, WriteRequest::Auto).unwrap();
    assert_eq!((write.value(), write.auto()), (130, true));

    let mut brightness = reading(ControlId::Brightness);
    brightness.range.as_mut().unwrap().auto_capable = true;
    assert_eq!(
        check(&brightness, WriteRequest::Auto),
        Err(WriteDenied::NoAuto)
    );
}

#[test]
fn a_step_of_zero_or_below_is_refused() {
    for step in [0, -1] {
        let mut brightness = reading(ControlId::Brightness);
        brightness.range.as_mut().unwrap().step = step;
        assert_eq!(
            check(&brightness, manual(140)),
            Err(WriteDenied::BadStep(step))
        );
    }
}

#[test]
fn a_negative_exposure_range_works_in_its_own_unit_only() {
    let mut exposure = reading(ControlId::ExposureTimeAbsolute);
    let range = exposure.range.as_mut().unwrap();
    (range.min, range.max, range.step) = (-11, -2, 1);
    range.unit = ValueUnit::Log2Seconds;
    let seconds = |value| WriteRequest::Manual(value, ValueUnit::Log2Seconds);
    for value in [-11, -5, -2] {
        let write = check(&exposure, seconds(value)).unwrap();
        assert_eq!(
            (write.value(), write.unit()),
            (value, ValueUnit::Log2Seconds)
        );
    }
    for value in [-12, -1] {
        assert!(matches!(
            check(&exposure, seconds(value)),
            Err(WriteDenied::OutOfRange { .. })
        ));
    }
    assert!(matches!(
        check(&exposure, manual(-5)),
        Err(WriteDenied::UnitMismatch { .. })
    ));
}

#[test]
fn an_inverted_range_or_an_unknown_current_value_is_refused() {
    let mut brightness = reading(ControlId::Brightness);
    let range = brightness.range.as_mut().unwrap();
    (range.min, range.max) = (200, 100);
    assert!(matches!(
        check(&brightness, manual(150)),
        Err(WriteDenied::OutOfRange { .. })
    ));

    let mut brightness = reading(ControlId::Brightness);
    brightness.range.as_mut().unwrap().current = None;
    assert_eq!(
        check(&brightness, manual(140)),
        Err(WriteDenied::UnknownCurrent)
    );
}

#[test]
fn a_control_reporting_no_capability_is_refused() {
    let mut power = reading(ControlId::PowerLineFrequency);
    power.range.as_mut().unwrap().manual_capable = false;
    assert_eq!(check(&power, manual(140)), Err(WriteDenied::NoManual));
}
