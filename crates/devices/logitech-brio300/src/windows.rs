//! Windows backend. All `unsafe` of this crate lives here.
//!
//! Reads: PnP enumeration, the USB hub descriptor ioctls, the `GetRange`/`Get`
//! calls of `IAMVideoProcAmp` and `IAMCameraControl`, and `IKsControl` GET,
//! basic-support and set-support queries. No graph, no pin.
//! The only writes are the two `Set` calls in [`write_control`]; `IKsControl` is never
//! used to set anything.
//! Device paths and instance ids stay inside this module, they can hold the serial.

use std::ffi::c_void;
use std::mem::offset_of;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_IDW, CM_Get_Device_Interface_ListW,
    CM_Get_Parent, CR_SUCCESS, DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO,
    SETUP_DI_REGISTRY_PROPERTY, SP_DEVINFO_DATA, SPDRP_ADDRESS, SPDRP_CLASS, SPDRP_DEVICEDESC,
    SPDRP_FRIENDLYNAME, SPDRP_SERVICE, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::Devices::Usb::{
    GUID_DEVINTERFACE_USB_HUB, IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION,
    IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOT_FOUND, ERROR_SET_NOT_FOUND, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Media::DirectShow::{
    IAMCameraControl, IAMVideoProcAmp, IBaseFilter, ICreateDevEnum,
};
use windows::Win32::Media::KernelStreaming::{
    IKsControl, IKsTopologyInfo, KSIDENTIFIER, KSIDENTIFIER_0_0, KSNODETYPE_DEV_SPECIFIC, KSP_NODE,
    KSPROPERTY_CAMERACONTROL_PRIVACY, KSPROPERTY_CAMERACONTROL_S, KSPROPERTY_TYPE_BASICSUPPORT,
    KSPROPERTY_TYPE_GET, KSPROPERTY_TYPE_SETSUPPORT, KSPROPERTY_TYPE_TOPOLOGY,
    PROPSETID_VIDCAP_CAMERACONTROL,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_SystemDeviceEnum, CLSID_VideoInputDeviceCategory,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IEnumMoniker, IMoniker,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VariantClear};
use windows::core::{GUID, HRESULT, Interface, PCWSTR, w};

use crate::discovery;
use crate::{
    CheckedControlWrite, CheckedXuRequest, ControlId, ControlPolicy, ControlRange, ControlReading,
    Descriptors, DeviceNode, PRODUCT_ID, ProbeError, RawDescriptors, VENDOR_ID, ValueUnit, XuNode,
    XuPolicy, XuQuery, XuUnit, verify_read_back,
};

/// Lower case match for hardware ids, instance ids and device paths.
const ID_MATCH: &str = "vid_046d&pid_0942";

/// `USB_NODE_CONNECTION_INFORMATION_EX` without its pipe list (packed layout).
const CONNECTION_INFO_LEN: usize = 35;
/// Room for the pipe list: 30 entries of 11 bytes.
const CONNECTION_PIPES_LEN: usize = 30 * 11;
/// `USB_DESCRIPTOR_REQUEST` before its data: port index and setup packet.
const REQUEST_HEADER_LEN: usize = 12;
const CONFIG_HEADER_LEN: usize = 9;

/// `VideoProcAmp_Flags` and `CameraControl_Flags` share these values.
const FLAG_AUTO: i32 = 1;
const FLAG_MANUAL: i32 = 2;

/// `VideoProcAmpProperty` ids 0..=9, then the KS id of the power line frequency.
const PROC_AMP: [(i32, ControlId); 11] = [
    (0, ControlId::Brightness),
    (1, ControlId::Contrast),
    (2, ControlId::Hue),
    (3, ControlId::Saturation),
    (4, ControlId::Sharpness),
    (5, ControlId::Gamma),
    (6, ControlId::ColorEnable),
    (7, ControlId::WhiteBalanceTemperature),
    (8, ControlId::BacklightCompensation),
    (9, ControlId::Gain),
    (13, ControlId::PowerLineFrequency),
];

/// `CameraControlProperty` ids 0..=6, then the KS id of the auto exposure priority.
const CAMERA: [(i32, ControlId); 8] = [
    (0, ControlId::Pan),
    (1, ControlId::Tilt),
    (2, ControlId::Roll),
    (3, ControlId::Zoom),
    (4, ControlId::ExposureTimeAbsolute),
    (5, ControlId::Iris),
    (6, ControlId::Focus),
    (19, ControlId::AutoExposurePriority),
];

fn os_error(context: &'static str, error: windows::core::Error) -> ProbeError {
    ProbeError::Os {
        context,
        detail: error.to_string(),
    }
}

fn failed(context: &'static str, detail: impl Into<String>) -> ProbeError {
    ProbeError::Os {
        context,
        detail: detail.into(),
    }
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Replaces the instance part of a PnP id; on the device node it is the serial number.
fn mask_instance_id(id: &str, interface: Option<u8>) -> String {
    let stem = id.rsplit_once('\\').map_or("USB", |(stem, _)| stem);
    let mask = if interface.is_some() {
        "<instance>"
    } else {
        "<serial>"
    };
    format!("{stem}\\{mask}")
}

fn interface_number(id: &str) -> Option<u8> {
    let upper = id.to_ascii_uppercase();
    let at = upper.find("&MI_")? + 4;
    u8::from_str_radix(upper.get(at..at + 2)?, 16).ok()
}

struct DeviceList(HDEVINFO);

impl Drop for DeviceList {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetupDiGetClassDevsW and is destroyed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

impl DeviceList {
    fn present_usb() -> Result<Self, ProbeError> {
        // SAFETY: the enumerator is a static wide string.
        unsafe { SetupDiGetClassDevsW(None, w!("USB"), None, DIGCF_ALLCLASSES | DIGCF_PRESENT) }
            .map(Self)
            .map_err(|e| os_error("listing USB devices", e))
    }

    fn property(
        &self,
        data: &SP_DEVINFO_DATA,
        property: SETUP_DI_REGISTRY_PROPERTY,
    ) -> Option<Vec<u8>> {
        let mut buffer = vec![0u8; 1024];
        let mut needed = 0u32;
        // SAFETY: the buffer is passed with its length; `data` belongs to this list.
        unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                self.0,
                data,
                property,
                None,
                Some(&mut buffer),
                Some(&mut needed),
            )
        }
        .ok()?;
        buffer.truncate(needed as usize);
        Some(buffer)
    }

    /// A string property; for a multi-string, its first entry.
    fn text(&self, data: &SP_DEVINFO_DATA, property: SETUP_DI_REGISTRY_PROPERTY) -> Option<String> {
        let bytes = self.property(data, property)?;
        let wide: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Some(from_wide(&wide)).filter(|s| !s.is_empty())
    }

    fn number(&self, data: &SP_DEVINFO_DATA, property: SETUP_DI_REGISTRY_PROPERTY) -> Option<u32> {
        let bytes = self.property(data, property)?;
        Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
    }

    /// Present nodes of the camera with their instance ids.
    fn cameras(&self) -> Vec<(SP_DEVINFO_DATA, String)> {
        let mut found = Vec::new();
        for index in 0.. {
            let mut data = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: `data` has its size set.
            if unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut data) }.is_err() {
                break;
            }
            let mut id = [0u16; 512];
            // SAFETY: the buffer is passed as a slice.
            if unsafe { SetupDiGetDeviceInstanceIdW(self.0, &data, Some(&mut id), None) }.is_err() {
                continue;
            }
            let id = from_wide(&id);
            if id.to_ascii_lowercase().contains(ID_MATCH) {
                found.push((data, id));
            }
        }
        found
    }
}

pub fn find_cameras() -> Result<Vec<DeviceNode>, ProbeError> {
    let list = DeviceList::present_usb()?;
    let mut nodes: Vec<DeviceNode> = list
        .cameras()
        .iter()
        .map(|(data, id)| {
            let interface = interface_number(id);
            DeviceNode {
                id: mask_instance_id(id, interface),
                interface,
                name: list
                    .text(data, SPDRP_FRIENDLYNAME)
                    .or_else(|| list.text(data, SPDRP_DEVICEDESC)),
                class: list.text(data, SPDRP_CLASS),
                service: list.text(data, SPDRP_SERVICE),
            }
        })
        .collect();
    if nodes.is_empty() {
        return Err(ProbeError::NotFound);
    }
    nodes.sort_by_key(|node| node.interface);
    Ok(nodes)
}

/// Commands that talk to a camera refuse to guess which of several is meant.
fn single_camera() -> Result<(), ProbeError> {
    let list = DeviceList::present_usb()?;
    let devices = list
        .cameras()
        .iter()
        .filter(|(_, id)| interface_number(id).is_none())
        .count();
    match devices {
        0 => Err(ProbeError::NotFound),
        1 => Ok(()),
        _ => Err(ProbeError::MultipleCameras),
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateFileW and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Handle {
    /// Sends one of the two read-only hub ioctls, with one buffer in and out.
    fn hub_query(&self, code: u32, buffer: &mut [u8]) -> windows::core::Result<usize> {
        let mut returned = 0u32;
        let length = buffer.len() as u32;
        let pointer = buffer.as_mut_ptr().cast::<c_void>();
        // SAFETY: pointer and length describe `buffer`, which outlives this synchronous call.
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                Some(pointer),
                length,
                Some(pointer),
                length,
                Some(&mut returned),
                None,
            )
        }?;
        Ok((returned as usize).min(buffer.len()))
    }
}

/// The hub the camera hangs off, and the port number on it.
fn open_parent_hub() -> Result<(Handle, u32), ProbeError> {
    single_camera()?;
    let list = DeviceList::present_usb()?;
    let cameras = list.cameras();
    let (data, _) = cameras
        .iter()
        .find(|(_, id)| interface_number(id).is_none())
        .ok_or(ProbeError::NotFound)?;
    let port = list
        .number(data, SPDRP_ADDRESS)
        .ok_or_else(|| failed("finding the hub port", "the device has no port address"))?;

    let mut parent = 0u32;
    // SAFETY: plain out parameter.
    let result = unsafe { CM_Get_Parent(&mut parent, data.DevInst, 0) };
    if result != CR_SUCCESS {
        return Err(failed(
            "finding the parent hub",
            format!("CM error {}", result.0),
        ));
    }
    let mut hub_id = [0u16; 512];
    // SAFETY: the buffer is passed as a slice.
    let result = unsafe { CM_Get_Device_IDW(parent, &mut hub_id, 0) };
    if result != CR_SUCCESS {
        return Err(failed(
            "finding the parent hub",
            format!("CM error {}", result.0),
        ));
    }
    let mut paths = vec![0u16; 4096];
    // SAFETY: both strings are NUL terminated and the output is passed as a slice.
    let result = unsafe {
        CM_Get_Device_Interface_ListW(
            &GUID_DEVINTERFACE_USB_HUB,
            PCWSTR(hub_id.as_ptr()),
            &mut paths,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    if result != CR_SUCCESS || paths[0] == 0 {
        return Err(failed(
            "finding the parent hub",
            "the parent exposes no USB hub interface",
        ));
    }
    // SAFETY: the list starts with a NUL terminated path.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(paths.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| os_error("opening the parent hub", e))?;
    Ok((Handle(handle), port))
}

/// The cached device descriptor of the port, after checking that it is the camera.
fn device_descriptor(hub: &Handle, port: u32) -> Result<Vec<u8>, ProbeError> {
    let mut buffer = vec![0u8; CONNECTION_INFO_LEN + CONNECTION_PIPES_LEN];
    buffer[..4].copy_from_slice(&port.to_le_bytes());
    let returned = hub
        .hub_query(IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX, &mut buffer)
        .map_err(|e| os_error("reading the port information", e))?;
    if returned < CONNECTION_INFO_LEN {
        return Err(failed("reading the port information", "short reply"));
    }
    let device = buffer[4..22].to_vec();
    let vendor = u16::from_le_bytes([device[8], device[9]]);
    let product = u16::from_le_bytes([device[10], device[11]]);
    if (vendor, product) != (VENDOR_ID, PRODUCT_ID) {
        return Err(failed(
            "reading the port information",
            format!("the port holds {vendor:04X}:{product:04X}, not the camera"),
        ));
    }
    Ok(device)
}

/// Standard GET_DESCRIPTOR for configuration index 0.
fn get_configuration(hub: &Handle, port: u32, length: u16) -> Result<Vec<u8>, ProbeError> {
    let mut buffer = vec![0u8; REQUEST_HEADER_LEN + usize::from(length)];
    buffer[..4].copy_from_slice(&port.to_le_bytes());
    buffer[4] = 0x80; // bmRequestType: device to host, standard, device
    buffer[5] = 0x06; // bRequest: GET_DESCRIPTOR
    buffer[6..8].copy_from_slice(&0x0200u16.to_le_bytes()); // wValue: configuration, index 0
    buffer[10..12].copy_from_slice(&length.to_le_bytes()); // wIndex stays 0
    let returned = hub
        .hub_query(IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION, &mut buffer)
        .map_err(|e| os_error("reading the configuration descriptor", e))?;
    buffer.truncate(returned);
    if buffer.len() < REQUEST_HEADER_LEN + CONFIG_HEADER_LEN {
        return Err(failed(
            "reading the configuration descriptor",
            "short reply",
        ));
    }
    Ok(buffer.split_off(REQUEST_HEADER_LEN))
}

pub fn read_config_descriptor() -> Result<RawDescriptors, ProbeError> {
    let (hub, port) = open_parent_hub()?;
    let device = device_descriptor(&hub, port)?;
    let header = get_configuration(&hub, port, CONFIG_HEADER_LEN as u16)?;
    let total = u16::from_le_bytes([header[2], header[3]]);
    let configuration = get_configuration(&hub, port, total.max(CONFIG_HEADER_LEN as u16))?;
    Ok(RawDescriptors {
        device,
        configuration,
    })
}

struct Apartment {
    initialized: bool,
}

impl Apartment {
    fn enter() -> Self {
        // SAFETY: paired with CoUninitialize in drop only when it succeeds. A failure
        // (the thread already has another model) leaves COM usable.
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Self { initialized }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx of this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn device_path(moniker: &IMoniker) -> Option<String> {
    // SAFETY: BindToStorage yields a property bag without creating the filter.
    let bag: IPropertyBag = unsafe { moniker.BindToStorage(None, None) }.ok()?;
    let mut value = VARIANT::default();
    // SAFETY: the name is a static wide string and `value` is an empty VARIANT.
    unsafe { bag.Read(w!("DevicePath"), &mut value, None) }.ok()?;
    // SAFETY: the union field is read only when the type tag says BSTR.
    let path = unsafe {
        let inner = &value.Anonymous.Anonymous;
        (inner.vt == VT_BSTR).then(|| inner.Anonymous.bstrVal.to_string())
    };
    // SAFETY: `value` was filled by Read and is cleared once.
    let _ = unsafe { VariantClear(&mut value) };
    path
}

/// The capture filter of the camera. The filter is created, not added to a graph.
fn capture_filter() -> Result<IBaseFilter, ProbeError> {
    single_camera()?;
    let context = "listing capture devices";
    // SAFETY: standard COM activation of the system device enumerator.
    let enumerator: ICreateDevEnum =
        unsafe { CoCreateInstance(&CLSID_SystemDeviceEnum, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| os_error(context, e))?;
    let mut monikers: Option<IEnumMoniker> = None;
    // SAFETY: out parameter; it stays empty when the category has no device.
    unsafe { enumerator.CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &mut monikers, 0) }
        .map_err(|e| os_error(context, e))?;
    let monikers = monikers.ok_or(ProbeError::NotFound)?;
    loop {
        let mut next = [None];
        // SAFETY: one slot, so no fetched count is needed.
        let _ = unsafe { monikers.Next(&mut next, None) };
        let Some(moniker) = next[0].take() else {
            return Err(ProbeError::NotFound);
        };
        let matches =
            device_path(&moniker).is_some_and(|p| p.to_ascii_lowercase().contains(ID_MATCH));
        if matches {
            // SAFETY: binds the moniker to its filter object; no pin is connected.
            return unsafe { moniker.BindToObject(None, None) }
                .map_err(|e| os_error("opening the camera", e));
        }
    }
}

#[derive(Default)]
struct Range {
    min: i32,
    max: i32,
    step: i32,
    default: i32,
    caps: i32,
}

/// DirectShow counts exposure time in log2 seconds, unlike UVC and V4L2.
fn unit_of(id: ControlId) -> ValueUnit {
    match id {
        ControlId::ExposureTimeAbsolute => ValueUnit::Log2Seconds,
        _ => ValueUnit::Raw,
    }
}

fn reading(
    id: ControlId,
    range: windows::core::Result<Range>,
    current: impl FnOnce() -> windows::core::Result<(i32, i32)>,
) -> ControlReading {
    let range = match range {
        Ok(range) => range,
        Err(error) => {
            return ControlReading {
                id,
                supported: false,
                range: None,
                error: Some(error.to_string()),
            };
        }
    };
    let (current, error) = match current() {
        Ok(current) => (Some(current), None),
        Err(error) => (None, Some(error.to_string())),
    };
    ControlReading {
        id,
        supported: true,
        range: Some(ControlRange {
            unit: unit_of(id),
            min: range.min,
            max: range.max,
            step: range.step,
            default: range.default,
            current: current.map(|(value, _)| value),
            auto_capable: range.caps & FLAG_AUTO != 0,
            manual_capable: range.caps & FLAG_MANUAL != 0,
            auto_enabled: current.map(|(_, flags)| flags & FLAG_AUTO != 0),
        }),
        error,
    }
}

/// `GetRange` and `Get` of one interface for every property in `table`. Both interfaces
/// have the same signatures, hence a macro.
macro_rules! read_properties {
    ($interface:expr, $table:expr) => {
        $table.iter().map(|&(property, id)| {
            let mut r = Range::default();
            // SAFETY: five out parameters pointing at live fields.
            let range = unsafe {
                $interface.GetRange(
                    property,
                    &mut r.min,
                    &mut r.max,
                    &mut r.step,
                    &mut r.default,
                    &mut r.caps,
                )
            };
            reading(id, range.map(|()| r), || {
                let (mut value, mut flags) = (0, 0);
                // SAFETY: two out parameters.
                unsafe { $interface.Get(property, &mut value, &mut flags) }?;
                Ok((value, flags))
            })
        })
    };
}

pub fn read_controls() -> Result<Vec<ControlReading>, ProbeError> {
    // Declared first so that it is dropped after every COM pointer.
    let _apartment = Apartment::enter();
    let filter = capture_filter()?;
    let proc_amp: IAMVideoProcAmp = filter
        .cast()
        .map_err(|e| os_error("querying IAMVideoProcAmp", e))?;
    let camera: IAMCameraControl = filter
        .cast()
        .map_err(|e| os_error("querying IAMCameraControl", e))?;
    let mut readings: Vec<ControlReading> = read_properties!(proc_amp, PROC_AMP).collect();
    readings.extend(read_properties!(camera, CAMERA));
    Ok(readings)
}

/// One `Set` of a control, between two reads of it on the same interface. The request is
/// checked again against the range read here, just before the write.
macro_rules! write_property {
    ($interface:expr, $entry:expr, $write:expr) => {{
        let table = [$entry];
        let read = || {
            read_properties!($interface, table)
                .next()
                .ok_or(ProbeError::Unsupported("no such property"))
        };
        let before = read()?;
        let checked = ControlPolicy::check_write($write.control(), $write.request(), &before)?;
        let flags = if checked.auto() {
            FLAG_AUTO
        } else {
            FLAG_MANUAL
        };
        // SAFETY: plain integer arguments.
        if let Err(error) = unsafe { $interface.Set($entry.0, checked.value(), flags) } {
            let (mut value, mut flags) = (0, 0);
            // SAFETY: two out parameters.
            let now = unsafe { $interface.Get($entry.0, &mut value, &mut flags) }
                .ok()
                .map(|()| (value, flags & FLAG_AUTO != 0));
            return Err(ProbeError::SetFailed {
                control: checked.control(),
                detail: error.to_string(),
                now,
            });
        }
        verify_read_back(&checked, read()?)
    }};
}

/// Writes one standard control once and returns what the camera reports afterwards.
pub fn write_control(write: &CheckedControlWrite) -> Result<ControlReading, ProbeError> {
    // Declared first so that it is dropped after every COM pointer.
    let _apartment = Apartment::enter();
    let filter = capture_filter()?;
    let id = write.control();
    if let Some(&entry) = PROC_AMP.iter().find(|(_, control)| *control == id) {
        let proc_amp: IAMVideoProcAmp = filter
            .cast()
            .map_err(|e| os_error("querying IAMVideoProcAmp", e))?;
        write_property!(proc_amp, entry, write)
    } else if let Some(&entry) = CAMERA.iter().find(|(_, control)| *control == id) {
        let camera: IAMCameraControl = filter
            .cast()
            .map_err(|e| os_error("querying IAMCameraControl", e))?;
        write_property!(camera, entry, write)
    } else {
        Err(ProbeError::Unsupported(
            "the control has no Windows property",
        ))
    }
}

/// Largest extension unit value this module reads.
const MAX_XU_LENGTH: u16 = 4096;

/// The two read operations on a unit's selector. There is no set.
#[derive(Clone, Copy)]
enum KsRead {
    Get,
    BasicSupport,
}

fn unit_guid(unit: XuUnit) -> Result<GUID, ProbeError> {
    u128::from_str_radix(&unit.guid().replace('-', ""), 16)
        .map(GUID::from_u128)
        .map_err(|e| failed("building the property request", e.to_string()))
}

/// One `KSPROPERTY` query on a topology node. `flags` is one of the get, basic support
/// and set support types. Returns the call result and the byte count the driver reported.
fn ks_node_query(
    control: &IKsControl,
    set: GUID,
    id: u32,
    node: u32,
    flags: u32,
    buffer: &mut [u8],
) -> (windows::core::Result<()>, u32) {
    let mut property = KSP_NODE::default();
    property.Property.Anonymous.Anonymous = KSIDENTIFIER_0_0 {
        Set: set,
        Id: id,
        Flags: flags | KSPROPERTY_TYPE_TOPOLOGY,
    };
    property.NodeId = node;
    let data = if buffer.is_empty() {
        std::ptr::null_mut()
    } else {
        buffer.as_mut_ptr().cast::<c_void>()
    };
    let mut returned = 0u32;
    // SAFETY: the property is a live KSP_NODE passed with its size; `data` and the length
    // describe `buffer`, or are null and zero.
    let result = unsafe {
        control.KsProperty(
            (&raw const property).cast::<KSIDENTIFIER>(),
            size_of::<KSP_NODE>() as u32,
            data,
            buffer.len() as u32,
            &mut returned,
        )
    };
    (result, returned)
}

/// A query of the request's selector. An empty `buffer` asks for the length.
fn node_property(
    control: &IKsControl,
    request: &CheckedXuRequest,
    node: u32,
    operation: KsRead,
    buffer: &mut [u8],
) -> Result<(windows::core::Result<()>, u32), ProbeError> {
    let flags = match operation {
        KsRead::Get => KSPROPERTY_TYPE_GET,
        KsRead::BasicSupport => KSPROPERTY_TYPE_BASICSUPPORT,
    };
    Ok(ks_node_query(
        control,
        unit_guid(request.unit())?,
        u32::from(request.selector()),
        node,
        flags,
        buffer,
    ))
}

fn hresult(result: &windows::core::Result<()>) -> u32 {
    result.as_ref().map_or_else(|e| e.code().0 as u32, |()| 0)
}

/// Extension unit queries on one capture filter, opened once. Each unit's topology node
/// is found when the session opens, and its other requests go to that node only.
pub struct XuSession {
    units: Vec<XuNode>,
    /// Lengths already read, by unit and selector.
    lengths: Vec<(XuUnit, u8, u32)>,
    /// Every request is checked against these again.
    descriptors: Descriptors,
    control: IKsControl,
    topology_nodes: Vec<u32>,
    // Last, so that it is dropped after every COM pointer.
    _apartment: Apartment,
}

/// The filter's property interface and its device specific topology nodes. The filter
/// and the topology interface are released on return, so the caller's apartment only has
/// to outlive the returned interface.
fn kernel_streaming() -> Result<(IKsControl, Vec<u32>), ProbeError> {
    let filter = capture_filter()?;
    let control: IKsControl = filter
        .cast()
        .map_err(|e| os_error("querying IKsControl", e))?;
    let topology: IKsTopologyInfo = filter
        .cast()
        .map_err(|e| os_error("querying IKsTopologyInfo", e))?;
    let context = "listing topology nodes";
    // SAFETY: topology queries with plain out values.
    let count = unsafe { topology.NumNodes() }.map_err(|e| os_error(context, e))?;
    let mut nodes = Vec::new();
    for node in 0..count {
        // SAFETY: `node` is below the node count.
        let kind = unsafe { topology.get_NodeType(node) }.map_err(|e| os_error(context, e))?;
        if kind == KSNODETYPE_DEV_SPECIFIC {
            nodes.push(node);
        }
    }
    Ok((control, nodes))
}

impl XuSession {
    pub fn open(descriptors: &Descriptors) -> Result<Self, ProbeError> {
        // Declared first, so that an early return releases it last.
        let apartment = Apartment::enter();
        let (control, topology_nodes) = kernel_streaming()?;
        let mut session = Self {
            units: Vec::new(),
            lengths: Vec::new(),
            descriptors: descriptors.clone(),
            control,
            topology_nodes,
            _apartment: apartment,
        };
        let allowed = XuPolicy::allowed_requests(descriptors);
        for unit in XuPolicy::units(descriptors) {
            let Some(unit_id) = allowed
                .iter()
                .find(|r| r.unit() == unit)
                .map(CheckedXuRequest::unit_id)
            else {
                continue;
            };
            let mut found = XuNode {
                unit,
                unit_id,
                selector: None,
                node: None,
                set_support: Vec::new(),
                length_get: Vec::new(),
                problem: None,
            };
            match XuPolicy::discovery_request(descriptors, unit) {
                Ok(request) => session.discover(&request, &mut found)?,
                Err(e) => found.problem = Some(e.to_string()),
            }
            session.units.push(found);
        }
        reject_shared_nodes(&mut session.units);
        Ok(session)
    }

    fn discover(
        &mut self,
        request: &CheckedXuRequest,
        found: &mut XuNode,
    ) -> Result<(), ProbeError> {
        let guid = unit_guid(request.unit())?;
        let control = &self.control;
        let selector = u32::from(request.selector());
        found.selector = Some(request.selector());
        let lookup = discovery::find_node(
            &self.topology_nodes,
            |node| {
                let flags = KSPROPERTY_TYPE_SETSUPPORT;
                hresult(&ks_node_query(control, guid, 0, node, flags, &mut []).0)
            },
            |node| {
                let flags = KSPROPERTY_TYPE_GET;
                let (result, length) = ks_node_query(control, guid, selector, node, flags, &mut []);
                (hresult(&result), length)
            },
        )
        .map_err(|abort| {
            let name = request.unit().name();
            let short = &request.unit().guid()[..8];
            failed(
                "extension unit discovery stopped, nothing more was sent",
                format!(
                    "node {}, {name} ({short}), {}: HRESULT 0x{:08X}; earlier units: {}",
                    abort.node,
                    abort.step,
                    abort.code,
                    summary(&self.units)
                ),
            )
        })?;
        found.node = lookup.node;
        found.set_support = lookup.set_support;
        found.length_get = lookup.length_get;
        found.problem = lookup.problem.map(str::to_owned);
        if found.node.is_some() {
            self.lengths
                .push((request.unit(), request.selector(), lookup.length));
        }
        Ok(())
    }

    /// One entry per unit, in descriptor order.
    pub fn units(&self) -> &[XuNode] {
        &self.units
    }

    pub fn query(&mut self, request: &CheckedXuRequest) -> Result<Vec<u8>, ProbeError> {
        let checked = XuPolicy::check(
            &self.descriptors,
            request.unit().guid(),
            request.selector(),
            request.query(),
        );
        if checked != Ok(*request) {
            return Err(ProbeError::Unsupported(
                "the request does not match this camera's descriptor",
            ));
        }
        let node = self
            .units
            .iter()
            .find(|u| u.unit == request.unit())
            .and_then(|u| u.node)
            .ok_or(ProbeError::Unsupported("node not found"))?;
        match request.query() {
            XuQuery::GetLen => Ok(self.length(request, node)?.to_le_bytes().to_vec()),
            XuQuery::GetInfo => {
                let context = "GET_INFO is not available on Windows";
                let mut access = [0u8; 4];
                let (result, returned) = node_property(
                    &self.control,
                    request,
                    node,
                    KsRead::BasicSupport,
                    &mut access,
                )?;
                result.map_err(|e| os_error(context, e))?;
                if returned < 4 {
                    return Err(failed(context, "short basic support reply"));
                }
                Ok(access.to_vec())
            }
            XuQuery::GetCur => {
                let context = "reading the value";
                let mut value = vec![0u8; usize::from(self.length(request, node)?)];
                let (result, returned) =
                    node_property(&self.control, request, node, KsRead::Get, &mut value)?;
                result.map_err(|e| os_error(context, e))?;
                value.truncate(returned as usize);
                Ok(value)
            }
            _ => Err(ProbeError::Unsupported("this query is not implemented")),
        }
    }

    /// The length of the request's selector, read once. Longer than
    /// [`MAX_XU_LENGTH`] is an error.
    fn length(&mut self, request: &CheckedXuRequest, node: u32) -> Result<u16, ProbeError> {
        let context = "reading the length";
        let key = (request.unit(), request.selector());
        let cached = self.lengths.iter().find(|l| (l.0, l.1) == key);
        let length = if let Some(&(_, _, length)) = cached {
            length
        } else {
            let (result, length) =
                node_property(&self.control, request, node, KsRead::Get, &mut [])?;
            if !discovery::is_length_reply(hresult(&result)) {
                result.map_err(|e| os_error(context, e))?;
            }
            self.lengths.push((key.0, key.1, length));
            length
        };
        u16::try_from(length)
            .ok()
            .filter(|&l| l <= MAX_XU_LENGTH)
            .ok_or_else(|| failed(context, format!("the driver reports {length} bytes")))
    }
}

/// The node found for each unit so far, for an error message.
fn summary(units: &[XuNode]) -> String {
    if units.is_empty() {
        return "none".to_owned();
    }
    units
        .iter()
        .map(|u| {
            let node = u.node.map_or_else(|| "-".to_owned(), |n| n.to_string());
            format!("{} node {node}", u.unit.name())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Two units on one node mean the driver does not tell property sets apart there, so
/// neither is trusted.
fn reject_shared_nodes(units: &mut [XuNode]) {
    let nodes: Vec<Option<u32>> = units.iter().map(|u| u.node).collect();
    for unit in units {
        if unit.node.is_some() && nodes.iter().filter(|&&n| n == unit.node).count() > 1 {
            unit.node = None;
            unit.problem = Some("another unit matched the same node".to_owned());
        }
    }
}

/// `CT_PRIVACY_CONTROL`: 0 open, 1 closed.
fn privacy_state(value: i32) -> Result<Option<bool>, ProbeError> {
    match value {
        0 => Ok(Some(false)),
        1 => Ok(Some(true)),
        other => Err(failed(
            "reading the privacy state",
            format!("unexpected value {other}"),
        )),
    }
}

/// `Some(true)` when the shutter is closed, `None` when the driver has no such property.
pub fn read_privacy() -> Result<Option<bool>, ProbeError> {
    let _apartment = Apartment::enter();
    let filter = capture_filter()?;
    let camera: IAMCameraControl = filter
        .cast()
        .map_err(|e| os_error("querying IAMCameraControl", e))?;
    // -1 is not a privacy state, so a call that fills nothing is an error.
    let (mut value, mut flags) = (-1, 0);
    // SAFETY: two out parameters.
    if unsafe { camera.Get(KSPROPERTY_CAMERACONTROL_PRIVACY.0, &mut value, &mut flags) }.is_ok() {
        return privacy_state(value);
    }

    let control: IKsControl = filter
        .cast()
        .map_err(|e| os_error("querying IKsControl", e))?;
    let mut property = KSPROPERTY_CAMERACONTROL_S::default();
    property.Property.Anonymous.Anonymous = KSIDENTIFIER_0_0 {
        Set: PROPSETID_VIDCAP_CAMERACONTROL,
        Id: KSPROPERTY_CAMERACONTROL_PRIVACY.0 as u32,
        Flags: KSPROPERTY_TYPE_GET,
    };
    let mut data = property;
    let size = size_of::<KSPROPERTY_CAMERACONTROL_S>() as u32;
    let mut returned = 0u32;
    // SAFETY: both structs are live and passed with their size.
    let result = unsafe {
        control.KsProperty(
            (&raw const property).cast::<KSIDENTIFIER>(),
            size,
            (&raw mut data).cast::<c_void>(),
            size,
            &mut returned,
        )
    };
    match result {
        Ok(()) => {
            let needed = offset_of!(KSPROPERTY_CAMERACONTROL_S, Value) + size_of::<i32>();
            if (returned as usize) < needed {
                return Err(failed(
                    "reading the privacy state",
                    format!("short reply of {returned} bytes"),
                ));
            }
            privacy_state(data.Value)
        }
        Err(e)
            if e.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0)
                || e.code() == HRESULT::from_win32(ERROR_SET_NOT_FOUND.0) =>
        {
            Ok(None)
        }
        Err(e) => Err(os_error("reading the privacy state", e)),
    }
}
