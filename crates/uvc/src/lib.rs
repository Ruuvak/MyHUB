//! Pure UVC (USB Video Class) descriptor parsing and control identities. No I/O.

pub mod control;
pub mod descriptor;
pub mod write;
pub mod xu;

pub use control::{ControlId, UvcUnit};
pub use descriptor::{
    ConfigHeader, ControlBit, Descriptors, DeviceDescriptor, Endpoint, ExtensionUnit,
    InputTerminal, Interface, InterfaceAssociation, ParseError, ProcessingUnit, RawDescriptor,
    Terminal, Unit, VideoControl, parse_configuration, parse_device,
};
pub use write::{
    CheckedControlWrite, ControlPolicy, ControlRange, ControlReading, ValueUnit, WriteDenied,
    WriteRequest,
};
pub use xu::{CheckedXuRequest, XuDenied, XuPolicy, XuQuery, XuUnit};
