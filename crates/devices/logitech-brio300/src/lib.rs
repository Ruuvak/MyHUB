//! Logitech Brio 300 webcam (UVC, no HID interface). Reads, and writes a few
//! standard image controls.
//!
//! Each platform backend provides the same functions: [`find_cameras`],
//! [`read_config_descriptor`], [`read_controls`], [`XuSession`], [`read_privacy`] and [`write_control`].
//! [`write_control`] is the only function that changes anything on the camera.
//!
//! [`XuSession::query`] takes only a [`CheckedXuRequest`]. It returns the control value
//! for `GetCur`, the length as `u16` little endian for `GetLen`, and for `GetInfo` what
//! the OS gives: on Windows the 4 byte KS access flags, on Linux the UVC info byte. Bit 0
//! is get and bit 1 is set in both.

use serde::Serialize;
pub use uvc_proto::{
    CheckedControlWrite, CheckedXuRequest, ControlId, ControlPolicy, ControlRange, ControlReading,
    Descriptors, ValueUnit, WriteDenied, WriteRequest, XuPolicy, XuQuery, XuUnit,
};

#[cfg(any(windows, test))]
mod discovery;
mod system;
pub use system::{CameraBackend, Presence, SystemCamera, firmware_version};

#[cfg(windows)]
#[path = "windows.rs"]
mod backend;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod backend;

#[cfg(not(any(windows, target_os = "linux")))]
#[path = "unsupported.rs"]
mod backend;

pub use backend::{
    XuSession, find_cameras, read_config_descriptor, read_controls, read_privacy, write_control,
};

/// Stable device id in the app, without the serial number.
pub const DEVICE_ID: &str = "logitech-brio300";
pub const DISPLAY_NAME: &str = "Logitech Brio 300";
pub const VENDOR_ID: u16 = 0x046D;
pub const PRODUCT_ID: u16 = 0x0942;

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("no Brio 300 (046D:0942) found; is it plugged in?")]
    NotFound,
    #[error("more than one Brio 300 (046D:0942) is connected; leave only one plugged in")]
    MultipleCameras,
    #[error("setting {control:?} failed: {detail}; {}", state_text(*now))]
    SetFailed {
        control: ControlId,
        detail: String,
        /// Value and auto flag read after the failure.
        now: Option<(i32, bool)>,
    },
    #[error("refused, nothing was written: {0}")]
    Refused(#[from] WriteDenied),
    #[error(
        "{control:?} was written but reads back differently: requested {requested} (auto \
         {requested_auto}), read {read} (auto {read_auto})"
    )]
    ReadBackMismatch {
        control: ControlId,
        requested: i32,
        requested_auto: bool,
        read: i32,
        read_auto: bool,
    },
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("{context}: {detail}")]
    Os {
        context: &'static str,
        detail: String,
    },
}

fn state_text(now: Option<(i32, bool)>) -> String {
    now.map_or_else(
        || "state unknown".to_owned(),
        |(value, auto)| format!("it now reads {value} (auto {auto})"),
    )
}

/// One device or interface node of the camera. Never carries the serial number.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceNode {
    /// Platform node name with serial and instance parts masked.
    pub id: String,
    /// USB interface number; `None` for the device node itself.
    pub interface: Option<u8>,
    pub name: Option<String>,
    pub class: Option<String>,
    /// Driver service (Windows) or kernel driver (Linux).
    pub service: Option<String>,
}

/// Descriptor bytes as the device reports them.
#[derive(Debug, Clone)]
pub struct RawDescriptors {
    /// The 18 byte device descriptor.
    pub device: Vec<u8>,
    /// The first configuration descriptor.
    pub configuration: Vec<u8>,
}

/// How the session found one extension unit.
#[derive(Debug, Clone, Serialize)]
pub struct XuNode {
    pub unit: XuUnit,
    pub unit_id: u8,
    /// Selector of the discovery length read; `None` when the unit has no usable one.
    pub selector: Option<u8>,
    /// Topology node of the unit; `None` when it was not found.
    pub node: Option<u32>,
    /// `(node, HRESULT)` of every property set support query.
    pub set_support: Vec<(u32, u32)>,
    /// `(node, HRESULT)` of every discovery length read.
    pub length_get: Vec<(u32, u32)>,
    /// Why there is no node.
    pub problem: Option<String>,
}

/// Compares the reading taken after a write with the request. In auto mode the camera
/// picks the value, so only the mode is compared.
#[cfg(any(windows, test))]
fn verify_read_back(
    write: &CheckedControlWrite,
    after: ControlReading,
) -> Result<ControlReading, ProbeError> {
    let current = after
        .range
        .and_then(|r| Some((r.current?, r.auto_enabled?)));
    let Some((read, read_auto)) = current else {
        return Err(ProbeError::Os {
            context: "reading back after the write (the write was sent)",
            detail: after.error.unwrap_or_else(|| "no value".to_owned()),
        });
    };
    if read_auto != write.auto() || (!write.auto() && read != write.value()) {
        return Err(ProbeError::ReadBackMismatch {
            control: write.control(),
            requested: write.value(),
            requested_auto: write.auto(),
            read,
            read_auto,
        });
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(current: Option<i32>, auto_enabled: Option<bool>) -> ControlReading {
        ControlReading {
            id: ControlId::WhiteBalanceTemperature,
            supported: true,
            range: Some(ControlRange {
                unit: ValueUnit::Raw,
                min: 2000,
                max: 7500,
                step: 10,
                default: 4000,
                current,
                auto_capable: true,
                manual_capable: true,
                auto_enabled,
            }),
            error: None,
        }
    }

    fn write(request: WriteRequest) -> CheckedControlWrite {
        let before = reading(Some(4000), Some(true));
        ControlPolicy::check_write(before.id, request, &before).unwrap()
    }

    #[test]
    fn a_matching_read_back_passes() {
        let manual = write(WriteRequest::Manual(5000, ValueUnit::Raw));
        assert!(verify_read_back(&manual, reading(Some(5000), Some(false))).is_ok());
        // In auto the camera picks the value.
        let auto = write(WriteRequest::Auto);
        assert!(verify_read_back(&auto, reading(Some(3000), Some(true))).is_ok());
    }

    #[test]
    fn a_different_value_mode_or_no_value_fails() {
        let manual = write(WriteRequest::Manual(5000, ValueUnit::Raw));
        for after in [(4990, false), (5000, true)] {
            assert!(matches!(
                verify_read_back(&manual, reading(Some(after.0), Some(after.1))),
                Err(ProbeError::ReadBackMismatch { .. })
            ));
        }
        assert!(matches!(
            verify_read_back(&manual, reading(None, None)),
            Err(ProbeError::Os { .. })
        ));
    }
}
