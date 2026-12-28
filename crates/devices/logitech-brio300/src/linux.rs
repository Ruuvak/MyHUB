//! Linux backend: sysfs, `UVCIOC_CTRL_QUERY` read requests and `VIDIOC_G_CTRL`. The
//! `serial` file is never opened.

use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use uvc_proto::parse_configuration;

use crate::{
    CheckedControlWrite, CheckedXuRequest, ControlReading, Descriptors, DeviceNode, PRODUCT_ID,
    ProbeError, RawDescriptors, VENDOR_ID, XuNode, XuPolicy, XuQuery,
};

const SYSFS_USB: &str = "/sys/bus/usb/devices";
const SYSFS_VIDEO: &str = "/sys/class/video4linux";
const DEVICE_DESCRIPTOR_LEN: usize = 18;

fn os_error(context: &'static str, error: std::io::Error) -> ProbeError {
    ProbeError::Os {
        context,
        detail: error.to_string(),
    }
}

fn attribute(dir: &Path, name: &str) -> Option<String> {
    let text = fs::read_to_string(dir.join(name)).ok()?;
    Some(text.trim().to_owned())
}

fn hex_attribute(dir: &Path, name: &str) -> Option<u16> {
    u16::from_str_radix(&attribute(dir, name)?, 16).ok()
}

fn driver(dir: &Path) -> Option<String> {
    let target = fs::read_link(dir.join("driver")).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

/// Sysfs directories of the connected cameras, named by bus and port.
fn camera_dirs() -> Result<Vec<PathBuf>, ProbeError> {
    let entries = fs::read_dir(SYSFS_USB).map_err(|e| os_error("listing USB devices", e))?;
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|dir| {
            hex_attribute(dir, "idVendor") == Some(VENDOR_ID)
                && hex_attribute(dir, "idProduct") == Some(PRODUCT_ID)
        })
        .collect();
    dirs.sort();
    if dirs.is_empty() {
        return Err(ProbeError::NotFound);
    }
    Ok(dirs)
}

pub fn find_cameras() -> Result<Vec<DeviceNode>, ProbeError> {
    let mut nodes = Vec::new();
    for dir in camera_dirs()? {
        let Some(port) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        nodes.push(DeviceNode {
            id: port.clone(),
            interface: None,
            name: attribute(&dir, "product"),
            class: attribute(&dir, "bDeviceClass"),
            service: driver(&dir),
        });
        // Interface directories are children named `<port>:<config>.<interface>`.
        let prefix = format!("{port}:");
        let entries = fs::read_dir(&dir).map_err(|e| os_error("listing interfaces", e))?;
        let mut interfaces: Vec<DeviceNode> = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with(&prefix) {
                    return None;
                }
                let child = entry.path();
                Some(DeviceNode {
                    interface: hex_attribute(&child, "bInterfaceNumber")
                        .and_then(|n| u8::try_from(n).ok()),
                    name: attribute(&child, "interface"),
                    class: attribute(&child, "bInterfaceClass"),
                    service: driver(&child),
                    id: name,
                })
            })
            .collect();
        interfaces.sort_by_key(|node| node.interface);
        nodes.append(&mut interfaces);
    }
    Ok(nodes)
}

/// Commands that talk to a camera refuse to guess which of several is meant.
fn single_camera_dir() -> Result<PathBuf, ProbeError> {
    let mut dirs = camera_dirs()?;
    if dirs.len() > 1 {
        return Err(ProbeError::MultipleCameras);
    }
    dirs.pop().ok_or(ProbeError::NotFound)
}

/// The sysfs `descriptors` file holds the device descriptor and then every
/// configuration descriptor.
pub fn read_config_descriptor() -> Result<RawDescriptors, ProbeError> {
    let dir = single_camera_dir()?;
    let mut bytes = fs::read(dir.join("descriptors"))
        .map_err(|e| os_error("reading the descriptors file", e))?;
    if bytes.len() < DEVICE_DESCRIPTOR_LEN + 4 {
        return Err(ProbeError::Os {
            context: "reading the descriptors file",
            detail: "file is too short".to_owned(),
        });
    }
    let mut configuration = bytes.split_off(DEVICE_DESCRIPTOR_LEN);
    let total = usize::from(u16::from_le_bytes([configuration[2], configuration[3]]));
    configuration.truncate(total);
    Ok(RawDescriptors {
        device: bytes,
        configuration,
    })
}

pub fn read_controls() -> Result<Vec<ControlReading>, ProbeError> {
    Err(ProbeError::Unsupported(
        "reading controls is not implemented yet on Linux (V4L2 comes later)",
    ))
}

/// `UVC_GET_CUR`, `UVC_GET_LEN` and `UVC_GET_INFO`. No other request code exists here.
const UVC_GET_CUR: u8 = 0x81;
const UVC_GET_LEN: u8 = 0x85;
const UVC_GET_INFO: u8 = 0x86;

/// `V4L2_CID_PRIVACY`.
const V4L2_CID_PRIVACY: u32 = 0x009A_0910;

/// Largest extension unit value this module reads.
const MAX_XU_LENGTH: u16 = 4096;

/// `_IOWR` of the generic ioctl encoding.
const fn iowr(kind: u8, number: u8, size: usize) -> u32 {
    (3 << 30) | ((size as u32) << 16) | ((kind as u32) << 8) | number as u32
}

/// `struct uvc_xu_control_query`.
#[repr(C)]
struct UvcXuControlQuery {
    unit: u8,
    selector: u8,
    query: u8,
    size: u16,
    data: *mut u8,
}

/// `struct v4l2_control`.
#[repr(C)]
struct V4l2Control {
    id: u32,
    value: i32,
}

const UVCIOC_CTRL_QUERY: u32 = iowr(b'u', 0x21, size_of::<UvcXuControlQuery>());
const VIDIOC_G_CTRL: u32 = iowr(b'V', 27, size_of::<V4l2Control>());

/// The capture node of the camera. `uvcvideo` gives the capture node index 0 and
/// the metadata node index 1.
fn open_video_node() -> Result<File, ProbeError> {
    let context = "finding the video node";
    let dir = single_camera_dir()?;
    let camera = fs::canonicalize(dir).map_err(|e| os_error(context, e))?;
    let entries = fs::read_dir(SYSFS_VIDEO).map_err(|e| os_error(context, e))?;
    let name = entries
        .filter_map(|entry| entry.ok())
        .find(|entry| {
            let path = entry.path();
            // `device` links to the interface directory, a child of the camera.
            attribute(&path, "index").as_deref() == Some("0")
                && fs::canonicalize(path.join("device"))
                    .is_ok_and(|interface| interface.parent() == Some(camera.as_path()))
        })
        .map(|entry| entry.file_name())
        .ok_or_else(|| ProbeError::Os {
            context,
            detail: "the camera has no capture node; is uvcvideo loaded?".to_owned(),
        })?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(Path::new("/dev").join(name))
        .map_err(|e| os_error("opening the video node", e))
}

/// One read request to an extension unit; `buffer` must have the length the request needs.
fn xu_read(
    video: &File,
    request: &CheckedXuRequest,
    code: u8,
    buffer: &mut [u8],
) -> Result<(), ProbeError> {
    let mut query = UvcXuControlQuery {
        unit: request.unit_id(),
        selector: request.selector(),
        query: code,
        size: buffer.len() as u16,
        data: buffer.as_mut_ptr(),
    };
    // SAFETY: the struct matches the kernel layout and `data` holds `size` bytes.
    let result = unsafe { libc::ioctl(video.as_raw_fd(), UVCIOC_CTRL_QUERY as _, &raw mut query) };
    if result < 0 {
        return Err(os_error(
            "querying the extension unit",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

fn xu_length(video: &File, request: &CheckedXuRequest) -> Result<u16, ProbeError> {
    let mut length = [0u8; 2];
    xu_read(video, request, UVC_GET_LEN, &mut length)?;
    Ok(u16::from_le_bytes(length))
}

/// Extension unit queries on one video node, opened once. Linux addresses a unit by its
/// id, so there is no node discovery.
pub struct XuSession {
    video: File,
    /// The descriptor of the camera that receives the requests.
    descriptors: Descriptors,
}

impl XuSession {
    /// The caller's descriptor is not used: requests are checked against the one read
    /// here, because the unit id goes to the device as is.
    pub fn open(_descriptors: &Descriptors) -> Result<Self, ProbeError> {
        let descriptors =
            parse_configuration(&read_config_descriptor()?.configuration).map_err(|e| {
                ProbeError::Os {
                    context: "parsing the descriptor",
                    detail: e.to_string(),
                }
            })?;
        Ok(Self {
            video: open_video_node()?,
            descriptors,
        })
    }

    pub fn units(&self) -> &[XuNode] {
        &[]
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
        let video = &self.video;
        match request.query() {
            XuQuery::GetLen => Ok(xu_length(video, request)?.to_le_bytes().to_vec()),
            XuQuery::GetInfo => {
                let mut info = [0u8; 1];
                xu_read(video, request, UVC_GET_INFO, &mut info)?;
                Ok(info.to_vec())
            }
            XuQuery::GetCur => {
                let length = xu_length(video, request)?;
                if length > MAX_XU_LENGTH {
                    return Err(ProbeError::Unsupported("the value is too long"));
                }
                let mut value = vec![0u8; usize::from(length)];
                xu_read(video, request, UVC_GET_CUR, &mut value)?;
                Ok(value)
            }
            _ => Err(ProbeError::Unsupported("this query is not implemented")),
        }
    }
}

/// `Some(true)` when the shutter is closed, `None` when the driver has no such control.
pub fn read_privacy() -> Result<Option<bool>, ProbeError> {
    let video = open_video_node()?;
    let mut control = V4l2Control {
        id: V4L2_CID_PRIVACY,
        value: 0,
    };
    // SAFETY: the struct matches the kernel layout.
    let result = unsafe { libc::ioctl(video.as_raw_fd(), VIDIOC_G_CTRL as _, &raw mut control) };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EINVAL) {
            return Ok(None);
        }
        return Err(os_error("reading the privacy state", error));
    }
    Ok(Some(control.value != 0))
}

pub fn write_control(_write: &CheckedControlWrite) -> Result<ControlReading, ProbeError> {
    Err(ProbeError::Unsupported(
        "writing controls is not implemented yet on Linux (V4L2 comes later)",
    ))
}
