//! Standard control readings and the write policy.
//!
//! A control is written only through [`ControlPolicy::check_write`], which compares the
//! request with what the camera itself reported and returns a [`CheckedControlWrite`].
//! Backends accept nothing else. Out of range requests are refused, never clamped.
//! Extension units have their own policy and cannot be written at all.

use serde::Serialize;

use crate::control::ControlId;

/// What the numbers of a control mean. A request names its unit and the policy refuses
/// one that differs from the reading's, so a value cannot cross to a backend that counts
/// differently. Nothing is converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ValueUnit {
    /// The driver's own number. Not promised to mean the same on every platform.
    Raw,
    /// Exposure time as a power of two in seconds (DirectShow): -5 is 1/32 s.
    Log2Seconds,
    /// Exposure time in units of 100 microseconds (UVC and V4L2).
    HundredMicroseconds,
}

impl ValueUnit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Log2Seconds => "log2s",
            Self::HundredMicroseconds => "100us",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        [Self::Raw, Self::Log2Seconds, Self::HundredMicroseconds]
            .into_iter()
            .find(|unit| unit.label().eq_ignore_ascii_case(label))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ControlRange {
    /// Unit of `min`, `max`, `step`, `default` and `current`.
    pub unit: ValueUnit,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
    /// `None` when the range was read but the current value was not.
    pub current: Option<i32>,
    pub auto_capable: bool,
    pub manual_capable: bool,
    /// The auto flag of the current value.
    pub auto_enabled: Option<bool>,
}

/// What the camera reported about one control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ControlReading {
    pub id: ControlId,
    pub supported: bool,
    pub range: Option<ControlRange>,
    /// Why the control, or its current value, could not be read.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteRequest {
    /// Manual mode with this value, in this unit.
    Manual(i32, ValueUnit),
    /// Hand the control to the camera.
    Auto,
}

/// Controls that may be written.
const WRITABLE: [ControlId; 10] = [
    ControlId::Brightness,
    ControlId::Contrast,
    ControlId::Saturation,
    ControlId::Sharpness,
    ControlId::Gain,
    ControlId::WhiteBalanceTemperature,
    ControlId::ExposureTimeAbsolute,
    ControlId::AutoExposurePriority,
    ControlId::BacklightCompensation,
    ControlId::PowerLineFrequency,
];

/// Writable controls that may also be switched to auto.
const AUTO_SWITCHABLE: [ControlId; 2] = [
    ControlId::WhiteBalanceTemperature,
    ControlId::ExposureTimeAbsolute,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WriteDenied {
    #[error("this control is not on the write list")]
    NotWritable,
    #[error("the reading belongs to another control")]
    WrongReading,
    #[error("the camera does not report this control as supported")]
    Unsupported,
    #[error("the camera has no manual mode for this control")]
    NoManual,
    #[error("auto is not allowed or not supported for this control")]
    NoAuto,
    #[error("the current value is unknown, so it is not overwritten")]
    UnknownCurrent,
    #[error("the value is in {}, the camera counts in {}", given.label(), expected.label())]
    UnitMismatch {
        given: ValueUnit,
        expected: ValueUnit,
    },
    #[error("the camera reports a step of {0}")]
    BadStep(i32),
    #[error("{value} is outside {min}..={max}")]
    OutOfRange { value: i32, min: i32, max: i32 },
    #[error("{value} is not {min} plus a multiple of {step}")]
    OffStep { value: i32, min: i32, step: i32 },
}

/// A write that passed the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedControlWrite {
    control: ControlId,
    value: i32,
    unit: ValueUnit,
    auto: bool,
}

impl CheckedControlWrite {
    pub fn control(&self) -> ControlId {
        self.control
    }

    /// The value to send. With `auto` it is the current value, or the default when the
    /// current one is unknown: platform APIs want a value and ignore it in auto mode.
    pub fn value(&self) -> i32 {
        self.value
    }

    pub fn unit(&self) -> ValueUnit {
        self.unit
    }

    pub fn auto(&self) -> bool {
        self.auto
    }

    /// The request this write came from, to check it again against a new reading.
    pub fn request(&self) -> WriteRequest {
        if self.auto {
            WriteRequest::Auto
        } else {
            WriteRequest::Manual(self.value, self.unit)
        }
    }
}

pub struct ControlPolicy;

impl ControlPolicy {
    pub fn check_write(
        control: ControlId,
        requested: WriteRequest,
        reported: &ControlReading,
    ) -> Result<CheckedControlWrite, WriteDenied> {
        if !WRITABLE.contains(&control) {
            return Err(WriteDenied::NotWritable);
        }
        if reported.id != control {
            return Err(WriteDenied::WrongReading);
        }
        let range = reported
            .range
            .filter(|_| reported.supported)
            .ok_or(WriteDenied::Unsupported)?;
        let (value, auto) = match requested {
            WriteRequest::Auto => {
                if !range.auto_capable || !AUTO_SWITCHABLE.contains(&control) {
                    return Err(WriteDenied::NoAuto);
                }
                (range.current.unwrap_or(range.default), true)
            }
            WriteRequest::Manual(value, unit) => {
                if !range.manual_capable {
                    return Err(WriteDenied::NoManual);
                }
                if unit != range.unit {
                    return Err(WriteDenied::UnitMismatch {
                        given: unit,
                        expected: range.unit,
                    });
                }
                if range.current.is_none() {
                    return Err(WriteDenied::UnknownCurrent);
                }
                if range.step <= 0 {
                    return Err(WriteDenied::BadStep(range.step));
                }
                if value < range.min || value > range.max {
                    return Err(WriteDenied::OutOfRange {
                        value,
                        min: range.min,
                        max: range.max,
                    });
                }
                if (i64::from(value) - i64::from(range.min)) % i64::from(range.step) != 0 {
                    return Err(WriteDenied::OffStep {
                        value,
                        min: range.min,
                        step: range.step,
                    });
                }
                (value, false)
            }
        };
        Ok(CheckedControlWrite {
            control,
            value,
            unit: range.unit,
            auto,
        })
    }
}
