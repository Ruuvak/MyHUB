//! Platform-neutral control identities and their place in a UVC camera.
//!
//! Backends map [`ControlId`] to their own ids (DirectShow property ids, V4L2 CIDs);
//! the UVC unit and selector live here so every backend and the later extension-unit
//! work share them.

use serde::Serialize;

/// The unit of the VideoControl interface that owns a standard control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UvcUnit {
    CameraTerminal,
    ProcessingUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ControlId {
    Brightness,
    Contrast,
    Hue,
    Saturation,
    Sharpness,
    Gamma,
    /// Exists in the DirectShow property set only; UVC has no such control.
    ColorEnable,
    WhiteBalanceTemperature,
    WhiteBalanceComponent,
    BacklightCompensation,
    Gain,
    PowerLineFrequency,
    DigitalMultiplier,
    DigitalMultiplierLimit,
    ExposureTimeAbsolute,
    AutoExposureMode,
    AutoExposurePriority,
    Zoom,
    Pan,
    Tilt,
    Roll,
    Iris,
    Focus,
}

impl ControlId {
    pub const ALL: [Self; 23] = [
        Self::Brightness,
        Self::Contrast,
        Self::Hue,
        Self::Saturation,
        Self::Sharpness,
        Self::Gamma,
        Self::ColorEnable,
        Self::WhiteBalanceTemperature,
        Self::WhiteBalanceComponent,
        Self::BacklightCompensation,
        Self::Gain,
        Self::PowerLineFrequency,
        Self::DigitalMultiplier,
        Self::DigitalMultiplierLimit,
        Self::ExposureTimeAbsolute,
        Self::AutoExposureMode,
        Self::AutoExposurePriority,
        Self::Zoom,
        Self::Pan,
        Self::Tilt,
        Self::Roll,
        Self::Iris,
        Self::Focus,
    ];

    /// The control with this variant name, ignoring case.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|id| format!("{id:?}").eq_ignore_ascii_case(name))
    }

    /// Unit and control selector from the UVC 1.5 specification. `Pan` and `Tilt` share
    /// one selector (PanTilt absolute). `None` for controls UVC does not define.
    pub fn uvc(self) -> Option<(UvcUnit, u8)> {
        use ControlId as C;
        use UvcUnit::{CameraTerminal as Ct, ProcessingUnit as Pu};
        Some(match self {
            C::BacklightCompensation => (Pu, 0x01),
            C::Brightness => (Pu, 0x02),
            C::Contrast => (Pu, 0x03),
            C::Gain => (Pu, 0x04),
            C::PowerLineFrequency => (Pu, 0x05),
            C::Hue => (Pu, 0x06),
            C::Saturation => (Pu, 0x07),
            C::Sharpness => (Pu, 0x08),
            C::Gamma => (Pu, 0x09),
            C::WhiteBalanceTemperature => (Pu, 0x0A),
            C::WhiteBalanceComponent => (Pu, 0x0C),
            C::DigitalMultiplier => (Pu, 0x0E),
            C::DigitalMultiplierLimit => (Pu, 0x0F),
            C::AutoExposureMode => (Ct, 0x02),
            C::AutoExposurePriority => (Ct, 0x03),
            C::ExposureTimeAbsolute => (Ct, 0x04),
            C::Focus => (Ct, 0x06),
            C::Iris => (Ct, 0x09),
            C::Zoom => (Ct, 0x0B),
            C::Pan | C::Tilt => (Ct, 0x0D),
            C::Roll => (Ct, 0x0F),
            C::ColorEnable => return None,
        })
    }
}

/// Names of the Camera Terminal `bmControls` bits, by bit index.
pub(crate) const CAMERA_TERMINAL_BITS: [&str; 22] = [
    "Scanning Mode",
    "Auto-Exposure Mode",
    "Auto-Exposure Priority",
    "Exposure Time (Absolute)",
    "Exposure Time (Relative)",
    "Focus (Absolute)",
    "Focus (Relative)",
    "Iris (Absolute)",
    "Iris (Relative)",
    "Zoom (Absolute)",
    "Zoom (Relative)",
    "PanTilt (Absolute)",
    "PanTilt (Relative)",
    "Roll (Absolute)",
    "Roll (Relative)",
    "Reserved",
    "Reserved",
    "Focus, Auto",
    "Privacy",
    "Focus, Simple",
    "Window",
    "Region of Interest",
];

/// Names of the Processing Unit `bmControls` bits, by bit index.
pub(crate) const PROCESSING_UNIT_BITS: [&str; 19] = [
    "Brightness",
    "Contrast",
    "Hue",
    "Saturation",
    "Sharpness",
    "Gamma",
    "White Balance Temperature",
    "White Balance Component",
    "Backlight Compensation",
    "Gain",
    "Power Line Frequency",
    "Hue, Auto",
    "White Balance Temperature, Auto",
    "White Balance Component, Auto",
    "Digital Multiplier",
    "Digital Multiplier Limit",
    "Analog Video Standard",
    "Analog Video Lock Status",
    "Contrast, Auto",
];
