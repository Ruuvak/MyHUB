//! Logitech Brio 300 webcam (UVC, no HID interface). Read only.
//!
//! Each platform backend provides the same functions: [`find_cameras`],
//! [`read_config_descriptor`], [`read_controls`], [`XuSession`] and [`read_privacy`].
//!
//! [`XuSession::query`] takes only a [`CheckedXuRequest`]. It returns the control value
//! for `GetCur`, the length as `u16` little endian for `GetLen`, and for `GetInfo` what
//! the OS gives: on Windows the 4 byte KS access flags, on Linux the UVC info byte. Bit 0
//! is get and bit 1 is set in both.

use serde::Serialize;
pub use uvc_proto::{CheckedXuRequest, ControlId, Descriptors, XuPolicy, XuQuery, XuUnit};

#[cfg(any(windows, test))]
mod discovery;

#[cfg(windows)]
#[path = "windows.rs"]
mod backend;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod backend;

#[cfg(not(any(windows, target_os = "linux")))]
#[path = "unsupported.rs"]
mod backend;

pub use backend::{XuSession, find_cameras, read_config_descriptor, read_controls, read_privacy};

pub const DISPLAY_NAME: &str = "Logitech Brio 300";
pub const VENDOR_ID: u16 = 0x046D;
pub const PRODUCT_ID: u16 = 0x0942;

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("no Brio 300 (046D:0942) found; is it plugged in?")]
    NotFound,
    #[error("more than one Brio 300 (046D:0942) is connected; leave only one plugged in")]
    MultipleCameras,
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("{context}: {detail}")]
    Os {
        context: &'static str,
        detail: String,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ControlRange {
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

#[derive(Debug, Clone, Serialize)]
pub struct ControlReading {
    pub id: ControlId,
    pub supported: bool,
    pub range: Option<ControlRange>,
    /// Why the control, or its current value, could not be read.
    pub error: Option<String>,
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
