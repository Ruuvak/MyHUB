use crate::{
    CheckedControlWrite, CheckedXuRequest, ControlReading, Descriptors, DeviceNode, ProbeError,
    RawDescriptors, XuNode,
};

const MESSAGE: &str = "not implemented on this platform";

pub fn find_cameras() -> Result<Vec<DeviceNode>, ProbeError> {
    Err(ProbeError::Unsupported(MESSAGE))
}

pub fn read_config_descriptor() -> Result<RawDescriptors, ProbeError> {
    Err(ProbeError::Unsupported(MESSAGE))
}

pub fn read_controls() -> Result<Vec<ControlReading>, ProbeError> {
    Err(ProbeError::Unsupported(MESSAGE))
}

/// Cannot be opened on this platform.
pub struct XuSession;

impl XuSession {
    pub fn open(_descriptors: &Descriptors) -> Result<Self, ProbeError> {
        Err(ProbeError::Unsupported(MESSAGE))
    }

    pub fn units(&self) -> &[XuNode] {
        &[]
    }

    pub fn query(&mut self, _request: &CheckedXuRequest) -> Result<Vec<u8>, ProbeError> {
        Err(ProbeError::Unsupported(MESSAGE))
    }
}

pub fn read_privacy() -> Result<Option<bool>, ProbeError> {
    Err(ProbeError::Unsupported(MESSAGE))
}

pub fn write_control(_write: &CheckedControlWrite) -> Result<ControlReading, ProbeError> {
    Err(ProbeError::Unsupported(MESSAGE))
}
