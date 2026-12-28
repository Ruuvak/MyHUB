//! The camera behind a trait, so the app can be tested without one.

use uvc_proto::parse_configuration;

use crate::{
    CheckedControlWrite, ControlReading, DeviceNode, ProbeError, XuPolicy, XuQuery, XuSession,
    XuUnit, find_cameras, read_config_descriptor, read_controls, write_control,
};

/// Device Information unit selector that holds the firmware version.
const FIRMWARE_SELECTOR: u8 = 1;

/// How many cameras the system lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Absent,
    One,
    Several,
}

/// What the app asks of the camera. Only [`CameraBackend::write`] changes anything.
pub trait CameraBackend {
    /// PnP or sysfs enumeration only: the camera is not opened.
    fn presence(&mut self) -> Result<Presence, ProbeError>;
    fn read_controls(&mut self) -> Result<Vec<ControlReading>, ProbeError>;
    /// The 4 raw bytes of the firmware version.
    fn read_firmware(&mut self) -> Result<[u8; 4], ProbeError>;
    /// Whether [`CameraBackend::write`] works on this platform.
    fn writes_supported(&self) -> bool;
    /// Writes one control once and returns what the camera reads back.
    fn write(&mut self, write: &CheckedControlWrite) -> Result<ControlReading, ProbeError>;
}

/// The connected camera.
#[derive(Debug, Default)]
pub struct SystemCamera;

impl CameraBackend for SystemCamera {
    fn presence(&mut self) -> Result<Presence, ProbeError> {
        presence_of(find_cameras())
    }

    fn read_controls(&mut self) -> Result<Vec<ControlReading>, ProbeError> {
        read_controls()
    }

    fn read_firmware(&mut self) -> Result<[u8; 4], ProbeError> {
        let descriptors = parse_configuration(&read_config_descriptor()?.configuration)
            .map_err(|e| os("parsing the descriptor", e.to_string()))?;
        let request = XuPolicy::check(
            &descriptors,
            XuUnit::DeviceInformation.guid(),
            FIRMWARE_SELECTOR,
            XuQuery::GetCur,
        )
        .map_err(|e| os("checking the firmware request", e.to_string()))?;
        let value = XuSession::open(&descriptors)?.query(&request)?;
        <[u8; 4]>::try_from(value.as_slice()).map_err(|_| {
            os(
                "reading the firmware version",
                format!("{} bytes instead of 4", value.len()),
            )
        })
    }

    fn writes_supported(&self) -> bool {
        // Linux has no V4L2 write path yet.
        cfg!(windows)
    }

    fn write(&mut self, write: &CheckedControlWrite) -> Result<ControlReading, ProbeError> {
        write_control(write)
    }
}

fn os(context: &'static str, detail: String) -> ProbeError {
    ProbeError::Os { context, detail }
}

/// One camera is one device node (no interface number); its interfaces do not count.
fn presence_of(nodes: Result<Vec<DeviceNode>, ProbeError>) -> Result<Presence, ProbeError> {
    match nodes {
        Ok(nodes) => Ok(
            match nodes.iter().filter(|n| n.interface.is_none()).count() {
                0 => Presence::Absent,
                1 => Presence::One,
                _ => Presence::Several,
            },
        ),
        Err(ProbeError::NotFound) => Ok(Presence::Absent),
        Err(error) => Err(error),
    }
}

/// The version text of the 4 firmware bytes `[b0, b1, b2, b3]`: `b1.b0.u16le(b2, b3)`.
/// The layout is a hypothesis (unconfirmed against any vendor tool).
pub fn firmware_version([b0, b1, b2, b3]: [u8; 4]) -> String {
    format!("{b1}.{b0}.{}", u16::from_le_bytes([b2, b3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(interface: Option<u8>) -> DeviceNode {
        DeviceNode {
            id: String::new(),
            interface,
            name: None,
            class: None,
            service: None,
        }
    }

    #[test]
    fn presence_counts_device_nodes_only() {
        let one = vec![node(None), node(Some(0)), node(Some(2))];
        assert_eq!(presence_of(Ok(one)).unwrap(), Presence::One);
        let two = vec![node(None), node(None)];
        assert_eq!(presence_of(Ok(two)).unwrap(), Presence::Several);
        let absent = presence_of(Err(ProbeError::NotFound)).unwrap();
        assert_eq!(absent, Presence::Absent);
    }
}
