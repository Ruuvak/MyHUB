//! The Logitech Brio 300 worker ("brio-worker").
//!
//! The camera is touched as little as possible. A check for its presence is PnP or sysfs
//! enumeration only and runs on start, on a hotplug wake, on a refresh and on the
//! [`hotplug::HOTPLUG_FALLBACK`] timer. The controls and the firmware version are read
//! when the camera appears (also when the module is switched on), on a refresh, on a wake
//! after a failed read, and around a write. There are no periodic reads.
//!
//! A write happens on a user command (one control, or reset to defaults) and once after a
//! connect, to put back the settings the user made earlier: the camera forgets them when
//! it loses power. A connect is the camera appearing, a video device event while one
//! camera is present (a replug the presence check did not see), or writes being turned on.
//! Restores keep [`RESTORE_GAP`]. Every write needs `allowDeviceWrites`, is on the app's list, passes
//! [`ControlPolicy`] with a range read just before, and keeps [`WRITE_INTERVAL`].

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use logitech_brio300::{
    CameraBackend, ControlPolicy, DEVICE_ID, DISPLAY_NAME, Presence, ProbeError, SystemCamera,
    WriteDenied, WriteRequest, firmware_version,
};
use myhub_core::{
    CameraControl, CameraSetting, CameraStatus, CameraUnit, CameraView, Connection, DeviceDetail,
    DeviceKind, DeviceSummary,
};
use tauri::Manager;
use uvc_proto::{ControlId, ControlReading, ValueUnit};

use crate::device_manager::{
    FlashFlag, ManagerState, Slot, WRITE_INTERVAL, clock_ms, lock, publish_slot, update_prefs,
};
use crate::hotplug;
use crate::settings::{self, SettingsState};

/// How long one wait for a command lasts, so that shutdown is noticed.
const SLICE: Duration = Duration::from_millis(250);
/// Least time between two restores of the stored settings, so a camera that keeps
/// reconnecting is not written to each time. A restore inside the gap waits.
const RESTORE_GAP: Duration = Duration::from_secs(10);
/// Restore and reset write these first: a mode switch or gain may change what follows.
const WRITE_FIRST: [ControlId; 3] = [
    ControlId::ExposureTimeAbsolute,
    ControlId::WhiteBalanceTemperature,
    ControlId::Gain,
];

/// The controls the app shows, in order, with their stable names.
const CONTROLS: [(ControlId, &str); 10] = [
    (ControlId::Brightness, "brightness"),
    (ControlId::Contrast, "contrast"),
    (ControlId::Saturation, "saturation"),
    (ControlId::Sharpness, "sharpness"),
    (ControlId::Gain, "gain"),
    (
        ControlId::WhiteBalanceTemperature,
        "whiteBalanceTemperature",
    ),
    (ControlId::ExposureTimeAbsolute, "exposureTimeAbsolute"),
    (ControlId::BacklightCompensation, "backlightCompensation"),
    (ControlId::PowerLineFrequency, "powerLineFrequency"),
    (ControlId::AutoExposurePriority, "autoExposurePriority"),
];

/// The controls the app writes, on top of the crate's policy. Power line frequency and
/// auto exposure priority report no capability and stay read only.
const APP_WRITABLE: [ControlId; 8] = [
    ControlId::Brightness,
    ControlId::Contrast,
    ControlId::Saturation,
    ControlId::Sharpness,
    ControlId::Gain,
    ControlId::WhiteBalanceTemperature,
    ControlId::ExposureTimeAbsolute,
    ControlId::BacklightCompensation,
];

/// The controls the app hands to the camera's auto mode.
const APP_AUTO: [ControlId; 2] = [
    ControlId::WhiteBalanceTemperature,
    ControlId::ExposureTimeAbsolute,
];

/// The answer of a write command: the new detail or a contract error code.
type WriteReply = Sender<Result<DeviceDetail, String>>;

pub enum CameraCommand {
    /// Change one control.
    Set {
        control: String,
        request: WriteRequest,
        /// After this instant the caller has given up: nothing is sent.
        deadline: Instant,
        reply: WriteReply,
    },
    /// Put every writable control back to auto or its default and forget the settings.
    Reset {
        deadline: Instant,
        reply: WriteReply,
    },
    /// Read the camera again and answer with the new detail.
    Refresh {
        reply: Sender<Option<DeviceDetail>>,
    },
    SettingsChanged,
    /// A device arrived or left (or shutdown).
    Wake,
}

/// The request of `set_camera_control`: `auto: true`, or a value with its unit.
pub fn camera_request(
    auto: Option<bool>,
    value: Option<i32>,
    unit: Option<CameraUnit>,
) -> Result<WriteRequest, String> {
    match (auto, value, unit) {
        (Some(true), None, None) => Ok(WriteRequest::Auto),
        (None | Some(false), Some(value), Some(unit)) => {
            Ok(WriteRequest::Manual(value, value_unit(unit)))
        }
        _ => Err("outOfRange".to_owned()),
    }
}

/// Why the camera is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    /// Start, the fallback timer or a module switch.
    Tick,
    Wake,
    Refresh,
}

/// What the worker needs from the app around it.
trait Host {
    fn stopping(&self) -> bool;
    fn module_on(&self) -> bool;
    fn writes_allowed(&self) -> bool;
    /// See [`hotplug::video_generation`].
    fn video_generation(&self) -> u64;
    /// Up while a write runs; shutdown waits for it.
    fn write_in_flight(&self) -> &Arc<AtomicBool>;
    fn publish(&self, detail: Option<DeviceDetail>, force: bool);
}

/// What is known about the camera, and the rules of when to touch it.
struct CameraMonitor<B> {
    backend: B,
    /// Holds the stored settings; `None` when the app has no config directory.
    prefs: Option<PathBuf>,
    /// What is published; `None` while the camera was never seen or the module is off.
    detail: Option<DeviceDetail>,
    enabled: bool,
    seen: Presence,
    /// The last read of the controls failed: a wake tries again.
    failed: bool,
    enumeration_failing: bool,
    /// The camera connected and its stored settings are not back yet.
    restore_due: bool,
    last_restore: Option<Instant>,
    restore_gap: Duration,
    /// The video event count and the write switch at the last look.
    generation: u64,
    writes: bool,
    last_write: Option<Instant>,
    write_interval: Duration,
}

impl<B: CameraBackend> CameraMonitor<B> {
    fn new(backend: B, prefs: Option<PathBuf>) -> Self {
        Self {
            backend,
            prefs,
            detail: None,
            enabled: true,
            seen: Presence::Absent,
            failed: false,
            enumeration_failing: false,
            restore_due: false,
            last_restore: None,
            restore_gap: RESTORE_GAP,
            generation: 0,
            writes: false,
            last_write: None,
            write_interval: WRITE_INTERVAL,
        }
    }

    /// Looks at the camera once and returns what to publish.
    fn step(&mut self, host: &impl Host, trigger: Trigger) -> Option<&DeviceDetail> {
        self.enabled = host.module_on();
        let writes = host.writes_allowed();
        let turned_on = writes && !self.writes;
        self.writes = writes;
        if !self.enabled {
            self.detail = None;
            self.seen = Presence::Absent;
            self.failed = false;
            self.restore_due = false;
            return None;
        }
        match self.backend.presence() {
            Err(e) => {
                if !self.enumeration_failing {
                    log_line!("myhub: camera enumeration failed: {e}");
                    self.enumeration_failing = true;
                }
            }
            Ok(presence) => {
                self.enumeration_failing = false;
                // Taken before anything is read: an event during this look counts later.
                let generation = host.video_generation();
                let replugged = generation != self.generation;
                self.generation = generation;
                match presence {
                    Presence::Absent => self.gone(),
                    Presence::Several => self.several(),
                    Presence::One => {
                        let appeared = self.seen != Presence::One || replugged;
                        self.seen = Presence::One;
                        if appeared {
                            log_line!("myhub: camera connected");
                        }
                        if appeared || turned_on {
                            self.restore_due = true;
                        }
                        if appeared
                            || trigger == Trigger::Refresh
                            || (self.failed && trigger == Trigger::Wake)
                        {
                            self.read();
                        }
                        // Owed until a good read and the gap allow it.
                        if self.restore_wait() == Some(Duration::ZERO) {
                            self.restore_due = false;
                            self.restore(host);
                        }
                    }
                }
            }
        }
        self.apply_access(host);
        self.detail.as_ref()
    }

    /// How long until the owed restore may run; `None` when none can.
    fn restore_wait(&self) -> Option<Duration> {
        (self.restore_due && !self.failed && self.seen == Presence::One).then(|| {
            self.last_restore.map_or(Duration::ZERO, |last| {
                self.restore_gap.saturating_sub(last.elapsed())
            })
        })
    }

    fn gone(&mut self) {
        self.seen = Presence::Absent;
        self.failed = false;
        self.restore_due = false;
        if let Some(detail) = self.detail.as_mut()
            && detail.summary.connection == Connection::Connected
        {
            log_line!("myhub: camera disconnected");
            detail.summary.connection = Connection::Disconnected;
            detail.updated_at_ms = clock_ms();
            if let Some(camera) = detail.camera.as_mut() {
                camera.status = None;
            }
        }
    }

    /// Two cameras of this model: nothing is read, there is no telling which is meant.
    fn several(&mut self) {
        if self.seen != Presence::Several {
            log_line!("myhub: more than one camera connected, none is read");
            self.detail = Some(detail_of(CameraView {
                status: Some(CameraStatus::MultipleCameras),
                ..CameraView::default()
            }));
        }
        self.seen = Presence::Several;
        self.failed = false;
        self.restore_due = false;
    }

    fn read(&mut self) {
        let mut view = CameraView::default();
        self.failed = false;
        match self.backend.read_controls() {
            Ok(readings) => view.controls = controls_of(&readings),
            Err(ProbeError::MultipleCameras) => return self.several(),
            Err(ProbeError::Unsupported(_)) => {
                view.status = Some(CameraStatus::ControlsUnavailable);
            }
            Err(e) => {
                log_line!("myhub: camera controls not read: {e}");
                view.status = Some(CameraStatus::ReadFailed);
                self.failed = true;
            }
        }
        match self.backend.read_firmware() {
            Ok(bytes) => {
                view.firmware = Some(firmware_version(bytes));
                view.firmware_raw = Some(bytes.iter().map(|b| format!("{b:02x}")).collect());
                let before = self.detail.as_ref().and_then(|d| d.camera.as_ref());
                if before.and_then(|c| c.firmware.as_ref()) != view.firmware.as_ref() {
                    log_line!(
                        "myhub: camera firmware {}",
                        view.firmware.as_deref().unwrap_or_default()
                    );
                }
            }
            Err(e) => log_line!("myhub: camera firmware not read: {e}"),
        }
        self.detail = Some(detail_of(view));
    }

    /// Reads the controls again after writes; a failure keeps what is shown.
    fn reread(&mut self) {
        match self.backend.read_controls() {
            Ok(readings) => {
                if let Some(detail) = self.detail.as_mut()
                    && let Some(camera) = detail.camera.as_mut()
                {
                    camera.controls = controls_of(&readings);
                    detail.updated_at_ms = clock_ms();
                }
            }
            Err(e) => log_line!("myhub: camera controls not read: {e}"),
        }
    }

    /// `readOnly` and `writable` from the setting, the platform and the connection.
    fn apply_access(&mut self, host: &impl Host) {
        let allowed = host.writes_allowed() && self.backend.writes_supported();
        let Some(detail) = self.detail.as_mut() else {
            return;
        };
        detail.read_only = !(allowed && detail.summary.connection == Connection::Connected);
        let read_only = detail.read_only;
        if let Some(camera) = detail.camera.as_mut() {
            for control in &mut camera.controls {
                control.writable = !read_only && writable(control);
            }
        }
    }

    /// Why nothing may be written right now.
    fn refusal(&self, host: &impl Host) -> Option<&'static str> {
        if !host.writes_allowed() {
            Some("writesDisabled")
        } else if !self.backend.writes_supported() || self.seen == Presence::Several {
            Some("notSupported")
        } else if host.stopping() || !host.module_on() || self.seen != Presence::One {
            Some("disconnected")
        } else {
            None
        }
    }

    /// One write of one control: the range is read, the request checked against it, then
    /// the backend writes once. Returns what the camera reads back, or an error code.
    fn write_one(
        &mut self,
        host: &impl Host,
        id: ControlId,
        request: WriteRequest,
        unit: Option<ValueUnit>,
        deadline: Option<Instant>,
    ) -> Result<ControlReading, String> {
        if !APP_WRITABLE.contains(&id) {
            return Err("notSupported".to_owned());
        }
        if let Some(code) = self.refusal(host) {
            return Err(code.to_owned());
        }
        let late = || deadline.is_some_and(|deadline| Instant::now() >= deadline);
        if late() {
            return Err("deviceError:timeout".to_owned());
        }
        let reading = self
            .backend
            .read_controls()
            .map_err(|e| probe_code(&e))?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| "notSupported".to_owned())?;
        if let Some(unit) = unit
            && reading.range.is_some_and(|range| range.unit != unit)
        {
            return Err("outOfRange".to_owned());
        }
        let checked =
            ControlPolicy::check_write(id, request, &reading).map_err(|e| denied_code(&e))?;
        if let Some(last) = self.last_write {
            thread::sleep(self.write_interval.saturating_sub(last.elapsed()));
        }
        // The flag goes up before the last checks, and shutdown sets the stop flag before
        // it reads this one, so one of the two sees the other.
        let _in_flight = FlashFlag::set(host.write_in_flight());
        if let Some(code) = self.refusal(host) {
            return Err(code.to_owned());
        }
        if late() {
            return Err("deviceError:timeout".to_owned());
        }
        let result = self.backend.write(&checked);
        self.last_write = Some(Instant::now());
        result.map_err(|e| {
            log_line!("myhub: camera write failed: {e}");
            probe_code(&e)
        })
    }

    /// A user's change of one control. The setting is stored only when the write worked.
    fn set(
        &mut self,
        host: &impl Host,
        control: &str,
        request: WriteRequest,
        deadline: Instant,
    ) -> Result<(), String> {
        let (id, name) = *CONTROLS
            .iter()
            .find(|(_, name)| *name == control)
            .ok_or_else(|| "notSupported".to_owned())?;
        let after = match self.write_one(host, id, request, None, Some(deadline)) {
            Ok(after) => after,
            Err(code) => {
                // The camera may hold something else now: show what it has.
                if code == "verifyFailed" || code.starts_with("deviceError:") {
                    self.reread();
                }
                self.apply_access(host);
                return Err(code);
            }
        };
        if let Some(new) = controls_of(std::slice::from_ref(&after)).pop() {
            self.store(name, request, &new);
            if let Some(detail) = self.detail.as_mut()
                && let Some(camera) = detail.camera.as_mut()
                && let Some(old) = camera.controls.iter_mut().find(|c| c.id == new.id)
            {
                *old = new;
                detail.updated_at_ms = clock_ms();
            }
        }
        self.apply_access(host);
        Ok(())
    }

    /// Remembers what the user chose. Auto keeps the manual value stored before.
    fn store(&self, name: &str, request: WriteRequest, after: &CameraControl) {
        let Some(path) = self.prefs.as_deref() else {
            return;
        };
        update_prefs(path, |prefs| {
            let before = prefs.camera.get(name).and_then(|s| s.value);
            let (auto, value) = match request {
                WriteRequest::Auto => (true, before),
                WriteRequest::Manual(value, _) => (false, Some(value)),
            };
            let setting = CameraSetting {
                auto,
                value,
                unit: after.unit,
            };
            prefs.camera.insert(name.to_owned(), setting);
        });
    }

    /// Puts the stored settings back, once per connect. A control that cannot be
    /// written is logged and left as it is.
    fn restore(&mut self, host: &impl Host) {
        if !host.writes_allowed() || !self.backend.writes_supported() {
            return;
        }
        let stored = self
            .prefs
            .as_deref()
            .and_then(settings::load_prefs)
            .map(|prefs| prefs.camera)
            .unwrap_or_default();
        if stored.is_empty() {
            return;
        }
        self.last_restore = Some(Instant::now());
        for (id, name) in write_order() {
            let Some(setting) = stored.get(name) else {
                continue;
            };
            let unit = value_unit(setting.unit);
            let request = match (setting.auto, setting.value) {
                (true, _) => WriteRequest::Auto,
                (false, Some(value)) => WriteRequest::Manual(value, unit),
                (false, None) => continue,
            };
            if let Err(code) = self.write_one(host, id, request, Some(unit), None) {
                log_line!("myhub: camera setting {name} not restored: {code}");
            }
        }
        self.reread();
    }

    /// Every writable control to auto (white balance, exposure) or to the camera's
    /// default, then the stored settings are dropped.
    fn reset(&mut self, host: &impl Host, deadline: Instant) -> Result<(), String> {
        if let Some(code) = self.refusal(host) {
            return Err(code.to_owned());
        }
        let readings = self.backend.read_controls().map_err(|e| probe_code(&e))?;
        let mut failed = false;
        for (id, name) in write_order() {
            let range = readings
                .iter()
                .find(|r| r.id == id && r.supported)
                .and_then(|r| r.range);
            let Some(range) = range.filter(|_| APP_WRITABLE.contains(&id)) else {
                continue;
            };
            let request = if APP_AUTO.contains(&id) && range.auto_capable {
                WriteRequest::Auto
            } else if range.manual_capable {
                WriteRequest::Manual(range.default, range.unit)
            } else {
                continue;
            };
            if let Err(code) = self.write_one(host, id, request, None, Some(deadline)) {
                log_line!("myhub: camera setting {name} not reset: {code}");
                failed = true;
            }
        }
        if let Some(path) = self.prefs.as_deref() {
            update_prefs(path, |prefs| prefs.camera.clear());
        }
        self.reread();
        self.apply_access(host);
        if failed {
            Err("deviceError:reset".to_owned())
        } else {
            Ok(())
        }
    }
}

/// [`CONTROLS`] in the order of a restore or reset: [`WRITE_FIRST`], then the rest.
fn write_order() -> impl Iterator<Item = (ControlId, &'static str)> {
    let first = WRITE_FIRST
        .iter()
        .filter_map(|first| CONTROLS.iter().find(|(id, _)| id == first));
    let rest = CONTROLS.iter().filter(|(id, _)| !WRITE_FIRST.contains(id));
    first.chain(rest).copied()
}

/// The app's list and what the camera says it can do.
fn writable(control: &CameraControl) -> bool {
    CONTROLS
        .iter()
        .find(|(_, name)| *name == control.id)
        .is_some_and(|(id, _)| {
            APP_WRITABLE.contains(id)
                && (control.can_manual || (control.can_auto && APP_AUTO.contains(id)))
        })
}

fn denied_code(denied: &WriteDenied) -> String {
    match denied {
        WriteDenied::NotWritable
        | WriteDenied::Unsupported
        | WriteDenied::NoManual
        | WriteDenied::NoAuto => "notSupported",
        WriteDenied::UnitMismatch { .. }
        | WriteDenied::BadStep(_)
        | WriteDenied::OutOfRange { .. }
        | WriteDenied::OffStep { .. } => "outOfRange",
        WriteDenied::WrongReading | WriteDenied::UnknownCurrent => "deviceError:read",
    }
    .to_owned()
}

fn probe_code(error: &ProbeError) -> String {
    match error {
        ProbeError::NotFound => "disconnected",
        ProbeError::MultipleCameras | ProbeError::Unsupported(_) => "notSupported",
        ProbeError::Refused(denied) => return denied_code(denied),
        ProbeError::ReadBackMismatch { .. } => "verifyFailed",
        ProbeError::SetFailed { .. } => "deviceError:set",
        ProbeError::Os { .. } => "deviceError:os",
    }
    .to_owned()
}

fn value_unit(unit: CameraUnit) -> ValueUnit {
    match unit {
        CameraUnit::Raw => ValueUnit::Raw,
        CameraUnit::Log2Seconds => ValueUnit::Log2Seconds,
        CameraUnit::HundredMicroseconds => ValueUnit::HundredMicroseconds,
    }
}

fn unit_of(unit: ValueUnit) -> CameraUnit {
    match unit {
        ValueUnit::Raw => CameraUnit::Raw,
        ValueUnit::Log2Seconds => CameraUnit::Log2Seconds,
        ValueUnit::HundredMicroseconds => CameraUnit::HundredMicroseconds,
    }
}

/// The supported controls of [`CONTROLS`], in that order.
fn controls_of(readings: &[ControlReading]) -> Vec<CameraControl> {
    CONTROLS
        .iter()
        .filter_map(|&(id, name)| {
            let reading = readings.iter().find(|r| r.id == id && r.supported)?;
            let range = reading.range?;
            Some(CameraControl {
                id: name.to_owned(),
                supported: true,
                min: range.min,
                max: range.max,
                step: range.step,
                default: range.default,
                current: range.current,
                unit: unit_of(range.unit),
                can_auto: range.auto_capable,
                can_manual: range.manual_capable,
                auto: range.auto_enabled,
                writable: false,
            })
        })
        .collect()
}

/// A connected camera, read only until [`CameraMonitor::apply_access`] says otherwise.
fn detail_of(view: CameraView) -> DeviceDetail {
    DeviceDetail {
        summary: DeviceSummary {
            id: DEVICE_ID.to_owned(),
            name: DISPLAY_NAME.to_owned(),
            kind: DeviceKind::Camera,
            connection: Connection::Connected,
            battery_percent: None,
        },
        vendor: "Logitech".to_owned(),
        transport: "USB".to_owned(),
        protocol: "UVC".to_owned(),
        read_only: true,
        updated_at_ms: clock_ms(),
        illustration: None,
        battery: None,
        dpi: None,
        report_rate: None,
        onboard: None,
        headset: None,
        keyboard: None,
        camera: Some(view),
    }
}

/// Drops the writes a later one makes pointless: a `Set` followed by a `Set` of the same
/// control or by a `Reset` answers `busy` without touching the camera.
fn supersede(queue: &mut VecDeque<CameraCommand>) {
    let mut newer: Vec<String> = Vec::new();
    let mut reset = false;
    let mut keep = VecDeque::with_capacity(queue.len());
    while let Some(command) = queue.pop_back() {
        match &command {
            CameraCommand::Set { control, reply, .. } if reset || newer.contains(control) => {
                let _ = reply.send(Err("busy".to_owned()));
                continue;
            }
            CameraCommand::Set { control, .. } => newer.push(control.clone()),
            CameraCommand::Reset { .. } => reset = true,
            _ => {}
        }
        keep.push_front(command);
    }
    *queue = keep;
}

/// Looks at the camera on start, on commands and every `fallback`, until stopping.
fn serve<B: CameraBackend>(
    monitor: &mut CameraMonitor<B>,
    host: &impl Host,
    commands: &Receiver<CameraCommand>,
    fallback: Duration,
) {
    let mut trigger = Some(Trigger::Tick);
    let mut refresh: Vec<Sender<Option<DeviceDetail>>> = Vec::new();
    let mut queue = VecDeque::new();
    let mut deadline = Instant::now() + fallback;
    while !host.stopping() {
        if let Some(trigger) = trigger.take() {
            let detail = monitor.step(host, trigger).cloned();
            host.publish(detail.clone(), trigger == Trigger::Refresh);
            for reply in refresh.drain(..) {
                let _ = reply.send(detail.clone());
            }
            // An owed restore waiting for the gap brings the next look closer.
            let wait = monitor.restore_wait().map_or(fallback, |w| w.max(SLICE));
            deadline = Instant::now() + fallback.min(wait);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let mut idle = None;
        if queue.is_empty() {
            match commands.recv_timeout(left.min(SLICE)) {
                Ok(command) => queue.push_back(command),
                Err(error) => idle = Some(error),
            }
        }
        // Everything already waiting is looked at before the next command runs.
        queue.extend(commands.try_iter());
        supersede(&mut queue);
        match queue.pop_front() {
            Some(CameraCommand::Refresh { reply }) => {
                // One read answers every queued refresh.
                refresh.push(reply);
                for command in std::mem::take(&mut queue) {
                    match command {
                        CameraCommand::Refresh { reply } => refresh.push(reply),
                        other => queue.push_back(other),
                    }
                }
                trigger = Some(Trigger::Refresh);
            }
            Some(CameraCommand::Set {
                control,
                request,
                deadline,
                reply,
            }) => {
                let result = monitor.set(host, &control, request, deadline);
                answer_write(monitor, host, result, reply);
            }
            Some(CameraCommand::Reset { deadline, reply }) => {
                let result = monitor.reset(host, deadline);
                answer_write(monitor, host, result, reply);
            }
            Some(CameraCommand::Wake) => trigger = Some(Trigger::Wake),
            Some(CameraCommand::SettingsChanged) => {
                if host.module_on() != monitor.enabled || host.writes_allowed() != monitor.writes {
                    trigger = Some(Trigger::Tick);
                } else {
                    monitor.apply_access(host);
                    host.publish(monitor.detail.clone(), false);
                }
            }
            None => {
                // The manager is gone: nothing to wake us, keep the pace.
                if idle == Some(RecvTimeoutError::Disconnected) {
                    thread::sleep(left.min(SLICE));
                }
                if Instant::now() >= deadline {
                    trigger = Some(Trigger::Tick);
                }
            }
        }
    }
}

/// Publishes what a write left behind, then answers the caller.
fn answer_write<B>(
    monitor: &CameraMonitor<B>,
    host: &impl Host,
    result: Result<(), String>,
    reply: WriteReply,
) {
    let detail = monitor.detail.clone();
    host.publish(detail.clone(), true);
    let answer = result.and_then(|()| detail.ok_or_else(|| "disconnected".to_owned()));
    let _ = reply.send(answer);
}

pub struct BrioWorker {
    pub app: tauri::AppHandle,
    pub state: Arc<Mutex<ManagerState>>,
    pub commands: Receiver<CameraCommand>,
    pub shutdown: Arc<AtomicBool>,
    pub write_in_flight: Arc<AtomicBool>,
    /// App config dir; the stored camera settings live under it.
    pub config_dir: Option<PathBuf>,
}

impl BrioWorker {
    pub fn run(self) {
        let prefs = self
            .config_dir
            .as_deref()
            .and_then(|dir| settings::prefs_path(dir, DEVICE_ID));
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            serve(
                &mut CameraMonitor::new(SystemCamera, prefs),
                &self,
                &self.commands,
                hotplug::HOTPLUG_FALLBACK,
            );
        }));
        if outcome.is_err() {
            log_line!("myhub: the camera worker panicked");
            // Nobody serves the camera any more: show it as disconnected.
            let cached = lock(&self.state).find(DEVICE_ID);
            if let Some(mut detail) = cached {
                detail.summary.connection = Connection::Disconnected;
                detail.read_only = true;
                if let Some(camera) = detail.camera.as_mut() {
                    camera.controls.iter_mut().for_each(|c| c.writable = false);
                }
                self.publish(Some(detail), false);
            }
        }
    }
}

impl Host for BrioWorker {
    fn stopping(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    fn module_on(&self) -> bool {
        self.app
            .try_state::<SettingsState>()
            .is_none_or(|s| s.modules().camera)
    }

    fn writes_allowed(&self) -> bool {
        self.app
            .try_state::<SettingsState>()
            .is_some_and(|s| s.get().allow_device_writes)
    }

    fn video_generation(&self) -> u64 {
        hotplug::video_generation()
    }

    fn write_in_flight(&self) -> &Arc<AtomicBool> {
        &self.write_in_flight
    }

    fn publish(&self, detail: Option<DeviceDetail>, force: bool) {
        publish_slot(
            &self.app,
            &self.state,
            self.stopping(),
            Slot::Camera,
            detail,
            force,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::AtomicU32;
    use std::sync::mpsc;

    use logitech_brio300::CheckedControlWrite;
    use uvc_proto::ControlRange;

    use super::*;
    use crate::device_manager::camera_status_text;
    use crate::settings::Language;

    #[derive(Default)]
    struct Fake {
        cameras: usize,
        controls_fail: bool,
        presence_calls: usize,
        control_reads: usize,
        firmware_reads: usize,
        /// Every write as `(control, value, auto, when)`.
        writes: Vec<(ControlId, i32, bool, Instant)>,
        /// Writes of this control read back something else.
        mismatch: Option<ControlId>,
        with_gain: bool,
    }

    impl Fake {
        /// Hue and (unless `with_gain`) gain are not supported; power line frequency and auto exposure
        /// priority report no capability.
        fn reading(&self, id: ControlId) -> ControlReading {
            let supported = id != ControlId::Hue && (self.with_gain || id != ControlId::Gain);
            let exposure = id == ControlId::ExposureTimeAbsolute;
            let unflagged = matches!(
                id,
                ControlId::PowerLineFrequency | ControlId::AutoExposurePriority
            );
            let written = self.writes.iter().rev().find(|w| w.0 == id);
            ControlReading {
                id,
                supported,
                range: supported.then_some(ControlRange {
                    unit: if exposure {
                        ValueUnit::Log2Seconds
                    } else {
                        ValueUnit::Raw
                    },
                    min: if exposure { -11 } else { 0 },
                    max: if exposure { -2 } else { 255 },
                    step: 1,
                    default: if exposure { -6 } else { 128 },
                    current: Some(written.map_or(100, |w| w.1)),
                    auto_capable: APP_AUTO.contains(&id),
                    manual_capable: !unflagged,
                    auto_enabled: Some(written.is_some_and(|w| w.2)),
                }),
                error: None,
            }
        }
    }

    impl CameraBackend for Fake {
        fn presence(&mut self) -> Result<Presence, ProbeError> {
            self.presence_calls += 1;
            Ok(match self.cameras {
                0 => Presence::Absent,
                1 => Presence::One,
                _ => Presence::Several,
            })
        }

        /// Every known control, in the driver's order.
        fn read_controls(&mut self) -> Result<Vec<ControlReading>, ProbeError> {
            self.control_reads += 1;
            if self.controls_fail {
                return Err(ProbeError::Os {
                    context: "listing capture devices",
                    detail: "COM error".to_owned(),
                });
            }
            Ok(ControlId::ALL
                .iter()
                .rev()
                .map(|&id| self.reading(id))
                .collect())
        }

        fn read_firmware(&mut self) -> Result<[u8; 4], ProbeError> {
            self.firmware_reads += 1;
            Ok([0x00, 0x01, 0x25, 0x00])
        }

        fn writes_supported(&self) -> bool {
            true
        }

        fn write(&mut self, write: &CheckedControlWrite) -> Result<ControlReading, ProbeError> {
            let id = write.control();
            self.writes
                .push((id, write.value(), write.auto(), Instant::now()));
            if self.mismatch == Some(id) {
                return Err(ProbeError::ReadBackMismatch {
                    control: id,
                    requested: write.value(),
                    requested_auto: write.auto(),
                    read: 0,
                    read_auto: false,
                });
            }
            Ok(self.reading(id))
        }
    }

    #[derive(Default)]
    struct TestHost {
        writes_off: Cell<bool>,
        module_off: Cell<bool>,
        /// Stop the loop after this many publishes.
        stop_after: usize,
        video_events: Cell<u64>,
        published: RefCell<Vec<Option<DeviceDetail>>>,
        in_flight: Arc<AtomicBool>,
    }

    impl Host for TestHost {
        fn stopping(&self) -> bool {
            self.stop_after > 0 && self.published.borrow().len() >= self.stop_after
        }

        fn module_on(&self) -> bool {
            !self.module_off.get()
        }

        fn writes_allowed(&self) -> bool {
            !self.writes_off.get()
        }

        fn video_generation(&self) -> u64 {
            self.video_events.get()
        }

        fn write_in_flight(&self) -> &Arc<AtomicBool> {
            &self.in_flight
        }

        fn publish(&self, detail: Option<DeviceDetail>, _force: bool) {
            self.published.borrow_mut().push(detail);
        }
    }

    /// A prefs file in its own temporary directory.
    struct Prefs(PathBuf);

    impl Prefs {
        fn new() -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("myhub-brio-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir.join("prefs.json"))
        }

        fn store(&self, settings: &[(&str, bool, Option<i32>, CameraUnit)]) {
            update_prefs(&self.0, |prefs| {
                for &(name, auto, value, unit) in settings {
                    let setting = CameraSetting { auto, value, unit };
                    prefs.camera.insert(name.to_owned(), setting);
                }
            });
        }

        fn camera(&self) -> Vec<(String, CameraSetting)> {
            settings::load_prefs(&self.0)
                .map(|p| p.camera.into_iter().collect())
                .unwrap_or_default()
        }
    }

    impl Drop for Prefs {
        fn drop(&mut self) {
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    fn monitor(cameras: usize, prefs: Option<&Prefs>) -> CameraMonitor<Fake> {
        let fake = Fake {
            cameras,
            ..Fake::default()
        };
        let mut monitor = CameraMonitor::new(fake, prefs.map(|p| p.0.clone()));
        monitor.write_interval = Duration::ZERO;
        monitor.restore_gap = Duration::ZERO;
        monitor
    }

    fn view(detail: Option<&DeviceDetail>) -> &CameraView {
        detail.and_then(|d| d.camera.as_ref()).expect("camera view")
    }

    fn control<'a>(detail: Option<&'a DeviceDetail>, id: &str) -> &'a CameraControl {
        let controls = &view(detail).controls;
        controls.iter().find(|c| c.id == id).expect("control")
    }

    fn written(monitor: &CameraMonitor<Fake>) -> Vec<(ControlId, i32, bool)> {
        monitor
            .backend
            .writes
            .iter()
            .map(|w| (w.0, w.1, w.2))
            .collect()
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    const RAW_140: WriteRequest = WriteRequest::Manual(140, ValueUnit::Raw);

    #[test]
    fn a_present_camera_has_its_controls_in_order_and_the_firmware() {
        let mut monitor = monitor(1, None);
        let host = TestHost::default();
        host.writes_off.set(true);
        let detail = monitor.step(&host, Trigger::Tick).cloned().unwrap();
        assert_eq!(detail.summary.id, "logitech-brio300");
        assert_eq!(detail.summary.connection, Connection::Connected);
        assert!(detail.read_only);
        let camera = view(Some(&detail));
        let ids: Vec<&str> = camera.controls.iter().map(|c| c.id.as_str()).collect();
        let expected: Vec<&str> = CONTROLS
            .iter()
            .map(|&(_, name)| name)
            .filter(|&name| name != "gain")
            .collect();
        assert_eq!(ids, expected);
        assert!(camera.controls.iter().all(|c| c.supported && !c.writable));
        assert_eq!(camera.firmware.as_deref(), Some("1.0.37"));
        assert_eq!(camera.firmware_raw.as_deref(), Some("00012500"));
        assert_eq!(camera.status, None);
        host.writes_off.set(false);
        monitor.apply_access(&host);
        let detail = monitor.detail.as_ref();
        assert!(!detail.unwrap().read_only);
        assert!(control(detail, "brightness").writable);
        assert!(!control(detail, "powerLineFrequency").writable);
        assert!(!control(detail, "autoExposurePriority").writable);
    }

    #[test]
    fn fallback_and_wakes_check_presence_without_reading_again() {
        let mut monitor = monitor(1, None);
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        for trigger in [Trigger::Tick, Trigger::Tick, Trigger::Wake, Trigger::Tick] {
            monitor.step(&host, trigger);
        }
        assert_eq!(monitor.backend.presence_calls, 5);
        assert_eq!(monitor.backend.control_reads, 1);
        assert_eq!(monitor.backend.firmware_reads, 1);
        monitor.step(&host, Trigger::Refresh);
        assert_eq!(monitor.backend.control_reads, 2);
        assert_eq!(monitor.backend.firmware_reads, 2);
    }

    #[test]
    fn an_absent_camera_is_unlisted_then_disconnected_and_read_again_on_return() {
        let mut monitor = monitor(0, None);
        let host = TestHost::default();
        assert!(monitor.step(&host, Trigger::Tick).is_none());
        monitor.backend.cameras = 1;
        monitor.step(&host, Trigger::Wake);
        monitor.backend.cameras = 0;
        let gone = monitor.step(&host, Trigger::Wake).unwrap();
        assert_eq!(gone.summary.connection, Connection::Disconnected);
        assert!(gone.read_only);
        assert_eq!(view(Some(gone)).firmware.as_deref(), Some("1.0.37"));
        assert_eq!(monitor.backend.control_reads, 1);
        monitor.backend.cameras = 1;
        monitor.step(&host, Trigger::Wake);
        assert_eq!(monitor.backend.control_reads, 2);
    }

    #[test]
    fn a_module_that_is_off_never_calls_the_backend() {
        let mut monitor = monitor(1, None);
        let host = TestHost {
            // Start, wake, settings change, set and refresh.
            stop_after: 5,
            ..TestHost::default()
        };
        host.module_off.set(true);
        let (commands, inbox) = mpsc::channel();
        let (write, written_answer) = mpsc::channel();
        let (reply, answer) = mpsc::channel();
        commands.send(CameraCommand::Wake).unwrap();
        commands.send(CameraCommand::SettingsChanged).unwrap();
        let set = CameraCommand::Set {
            control: "brightness".to_owned(),
            request: RAW_140,
            deadline: soon(),
            reply: write,
        };
        commands.send(set).unwrap();
        commands.send(CameraCommand::Refresh { reply }).unwrap();
        serve(&mut monitor, &host, &inbox, Duration::from_secs(60));
        assert_eq!(answer.try_recv(), Ok(None));
        assert_eq!(
            written_answer.try_recv().unwrap(),
            Err("disconnected".to_owned())
        );
        assert_eq!(monitor.backend.presence_calls, 0);
        assert_eq!(monitor.backend.control_reads, 0);
        assert!(monitor.backend.writes.is_empty());
    }

    #[test]
    fn two_cameras_give_a_clear_state_and_no_read() {
        let mut monitor = monitor(2, None);
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        let detail = monitor.step(&host, Trigger::Refresh).unwrap();
        assert_eq!(detail.summary.connection, Connection::Connected);
        assert_eq!(
            view(Some(detail)).status,
            Some(CameraStatus::MultipleCameras)
        );
        assert!(view(Some(detail)).controls.is_empty());
        assert_eq!(
            camera_status_text(Some(detail), Language::En).as_deref(),
            Some("Brio 300: more than one connected")
        );
        assert_eq!(monitor.backend.control_reads, 0);
        assert_eq!(monitor.backend.firmware_reads, 0);
    }

    #[test]
    fn a_failed_read_keeps_the_camera_listed_and_waits_for_a_wake() {
        let prefs = Prefs::new();
        prefs.store(&[("brightness", false, Some(140), CameraUnit::Raw)]);
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        monitor.backend.controls_fail = true;
        monitor.step(&host, Trigger::Tick);
        let detail = monitor.step(&host, Trigger::Tick).unwrap();
        assert_eq!(detail.summary.connection, Connection::Connected);
        assert_eq!(view(Some(detail)).status, Some(CameraStatus::ReadFailed));
        assert_eq!(monitor.backend.control_reads, 1);
        monitor.backend.controls_fail = false;
        let detail = monitor.step(&host, Trigger::Wake).unwrap();
        assert_eq!(view(Some(detail)).status, None);
        // The read that finally works is the connect read: the settings go back.
        assert_eq!(written(&monitor), [(ControlId::Brightness, 140, false)]);
    }

    #[test]
    fn a_write_is_refused_before_the_backend_when_off_or_not_on_the_app_list() {
        let prefs = Prefs::new();
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        let reads = monitor.backend.control_reads;
        for name in ["powerLineFrequency", "autoExposurePriority", "zoom"] {
            let result = monitor.set(&host, name, RAW_140, soon());
            assert_eq!(result, Err("notSupported".to_owned()), "{name}");
        }
        host.writes_off.set(true);
        let off = Err("writesDisabled".to_owned());
        assert_eq!(monitor.set(&host, "brightness", RAW_140, soon()), off);
        assert_eq!(monitor.reset(&host, soon()), off);
        assert_eq!(monitor.backend.control_reads, reads);
        assert!(monitor.backend.writes.is_empty());
        assert!(prefs.camera().is_empty());
    }

    #[test]
    fn a_good_write_is_stored_and_published_and_a_bad_one_is_not_stored() {
        let prefs = Prefs::new();
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        monitor.set(&host, "brightness", RAW_140, soon()).unwrap();
        assert_eq!(
            control(monitor.detail.as_ref(), "brightness").current,
            Some(140)
        );
        let stored = CameraSetting {
            auto: false,
            value: Some(140),
            unit: CameraUnit::Raw,
        };
        assert_eq!(prefs.camera(), [("brightness".to_owned(), stored)]);
        assert!(!host.in_flight.load(Ordering::SeqCst));

        monitor.backend.mismatch = Some(ControlId::Contrast);
        let result = monitor.set(&host, "contrast", RAW_140, soon());
        assert_eq!(result, Err("verifyFailed".to_owned()));
        let out = WriteRequest::Manual(999, ValueUnit::Raw);
        let result = monitor.set(&host, "saturation", out, soon());
        assert_eq!(result, Err("outOfRange".to_owned()));
        assert_eq!(prefs.camera().len(), 1);
    }

    #[test]
    fn stored_settings_go_back_once_per_connect() {
        let prefs = Prefs::new();
        prefs.store(&[("brightness", false, Some(140), CameraUnit::Raw)]);
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        assert_eq!(written(&monitor), [(ControlId::Brightness, 140, false)]);
        assert_eq!(
            control(monitor.detail.as_ref(), "brightness").current,
            Some(140)
        );
        monitor.step(&host, Trigger::Refresh);
        monitor.step(&host, Trigger::Wake);
        assert_eq!(monitor.backend.writes.len(), 1);
        monitor.backend.cameras = 0;
        monitor.step(&host, Trigger::Wake);
        monitor.backend.cameras = 1;
        monitor.step(&host, Trigger::Wake);
        assert_eq!(monitor.backend.writes.len(), 2);
    }

    #[test]
    fn a_stored_setting_that_no_longer_fits_is_skipped_and_the_rest_restored() {
        let prefs = Prefs::new();
        prefs.store(&[
            ("brightness", false, Some(999), CameraUnit::Raw),
            (
                "exposureTimeAbsolute",
                false,
                Some(-5),
                CameraUnit::HundredMicroseconds,
            ),
            ("powerLineFrequency", false, Some(1), CameraUnit::Raw),
            ("whiteBalanceTemperature", true, None, CameraUnit::Raw),
            ("backlightCompensation", false, Some(0), CameraUnit::Raw),
        ]);
        let mut monitor = monitor(1, Some(&prefs));
        monitor.step(&TestHost::default(), Trigger::Tick);
        let expected = [
            (ControlId::WhiteBalanceTemperature, 100, true),
            (ControlId::BacklightCompensation, 0, false),
        ];
        assert_eq!(written(&monitor), expected);
    }

    #[test]
    fn nothing_is_restored_while_writes_are_off() {
        let prefs = Prefs::new();
        prefs.store(&[("brightness", false, Some(140), CameraUnit::Raw)]);
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        host.writes_off.set(true);
        monitor.step(&host, Trigger::Tick);
        monitor.step(&host, Trigger::Refresh);
        assert!(monitor.backend.writes.is_empty());
        // Turning writes on brings the stored settings back, once.
        host.writes_off.set(false);
        monitor.step(&host, Trigger::Tick);
        monitor.step(&host, Trigger::Refresh);
        assert_eq!(written(&monitor), [(ControlId::Brightness, 140, false)]);
    }

    #[test]
    fn reset_writes_auto_or_the_default_and_forgets_the_settings() {
        let prefs = Prefs::new();
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        monitor.set(&host, "brightness", RAW_140, soon()).unwrap();
        monitor.backend.writes.clear();
        monitor.reset(&host, soon()).unwrap();
        let expected = [
            (ControlId::ExposureTimeAbsolute, 100, true),
            (ControlId::WhiteBalanceTemperature, 100, true),
            (ControlId::Brightness, 128, false),
            (ControlId::Contrast, 128, false),
            (ControlId::Saturation, 128, false),
            (ControlId::Sharpness, 128, false),
            (ControlId::BacklightCompensation, 128, false),
        ];
        assert_eq!(written(&monitor), expected);
        assert!(prefs.camera().is_empty());
        monitor.backend.mismatch = Some(ControlId::Contrast);
        let result = monitor.reset(&host, soon());
        assert_eq!(result, Err("deviceError:reset".to_owned()));
        assert_eq!(monitor.backend.writes.len(), 14, "the rest still ran");
    }

    #[test]
    fn a_refresh_keeps_an_owed_restore_and_owes_none_itself() {
        let prefs = Prefs::new();
        prefs.store(&[("brightness", false, Some(140), CameraUnit::Raw)]);
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        monitor.backend.controls_fail = true;
        monitor.step(&host, Trigger::Tick);
        monitor.step(&host, Trigger::Refresh);
        assert!(monitor.backend.writes.is_empty());
        monitor.backend.controls_fail = false;
        monitor.step(&host, Trigger::Refresh);
        monitor.step(&host, Trigger::Refresh);
        assert_eq!(written(&monitor), [(ControlId::Brightness, 140, false)]);
    }

    #[test]
    fn only_a_video_event_makes_a_present_camera_a_new_connect() {
        let prefs = Prefs::new();
        prefs.store(&[("brightness", false, Some(140), CameraUnit::Raw)]);
        let mut monitor = monitor(1, Some(&prefs));
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        let reads = monitor.backend.control_reads;
        // A wake from a mouse or keyboard event: the camera is not read.
        monitor.step(&host, Trigger::Wake);
        assert_eq!(monitor.backend.control_reads, reads);
        assert_eq!(monitor.backend.writes.len(), 1);
        host.video_events.set(2);
        monitor.step(&host, Trigger::Wake);
        assert!(monitor.backend.control_reads > reads);
        assert_eq!(monitor.backend.writes.len(), 2);
    }

    #[test]
    fn a_restore_inside_the_gap_waits_and_then_runs() {
        let prefs = Prefs::new();
        prefs.store(&[("brightness", false, Some(140), CameraUnit::Raw)]);
        let mut monitor = monitor(1, Some(&prefs));
        monitor.restore_gap = Duration::from_millis(300);
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        host.video_events.set(1);
        monitor.step(&host, Trigger::Wake);
        assert_eq!(monitor.backend.writes.len(), 1);
        assert!(monitor.restore_wait().is_some_and(|w| !w.is_zero()));
        thread::sleep(Duration::from_millis(300));
        monitor.step(&host, Trigger::Tick);
        assert_eq!(monitor.backend.writes.len(), 2);
        assert_eq!(monitor.restore_wait(), None);
    }

    #[test]
    fn a_restore_writes_the_modes_and_gain_first() {
        let prefs = Prefs::new();
        prefs.store(&[
            ("brightness", false, Some(140), CameraUnit::Raw),
            ("gain", false, Some(20), CameraUnit::Raw),
            ("whiteBalanceTemperature", false, Some(90), CameraUnit::Raw),
            (
                "exposureTimeAbsolute",
                false,
                Some(-5),
                CameraUnit::Log2Seconds,
            ),
        ]);
        let mut monitor = monitor(1, Some(&prefs));
        monitor.backend.with_gain = true;
        monitor.step(&TestHost::default(), Trigger::Tick);
        let order: Vec<ControlId> = monitor.backend.writes.iter().map(|w| w.0).collect();
        let expected = [
            ControlId::ExposureTimeAbsolute,
            ControlId::WhiteBalanceTemperature,
            ControlId::Gain,
            ControlId::Brightness,
        ];
        assert_eq!(order, expected);
    }

    #[test]
    fn queued_writes_keep_the_newest_and_refreshes_read_once() {
        let mut monitor = monitor(1, None);
        let host = TestHost {
            // Start, two writes, one refresh.
            stop_after: 4,
            ..TestHost::default()
        };
        let (commands, inbox) = mpsc::channel();
        let set = |control: &str, value| {
            let (reply, answer) = mpsc::channel();
            let command = CameraCommand::Set {
                control: control.to_owned(),
                request: WriteRequest::Manual(value, ValueUnit::Raw),
                deadline: soon(),
                reply,
            };
            commands.send(command).unwrap();
            answer
        };
        let refresh = || {
            let (reply, answer) = mpsc::channel();
            commands.send(CameraCommand::Refresh { reply }).unwrap();
            answer
        };
        let old = set("brightness", 10);
        let contrast = set("contrast", 20);
        let new = set("brightness", 30);
        let refreshes = [refresh(), refresh()];
        serve(&mut monitor, &host, &inbox, Duration::from_secs(60));
        assert_eq!(old.try_recv().unwrap(), Err("busy".to_owned()));
        assert!(contrast.try_recv().unwrap().is_ok());
        assert!(new.try_recv().unwrap().is_ok());
        assert!(refreshes.iter().all(|r| r.try_recv().is_ok()));
        let expected = [
            (ControlId::Contrast, 20, false),
            (ControlId::Brightness, 30, false),
        ];
        assert_eq!(written(&monitor), expected);
        // The start read, one per write, the one refresh.
        assert_eq!(monitor.backend.control_reads, 4);

        // A reset drops the writes queued before it, not the ones after.
        let (reply, _answer) = mpsc::channel();
        let before = set("brightness", 40);
        let reset = CameraCommand::Reset {
            deadline: soon(),
            reply,
        };
        commands.send(reset).unwrap();
        let after = set("brightness", 50);
        let mut queue: VecDeque<_> = inbox.try_iter().collect();
        supersede(&mut queue);
        assert_eq!(before.try_recv().unwrap(), Err("busy".to_owned()));
        assert!(after.try_recv().is_err());
        assert_eq!(queue.len(), 2);
    }

    #[test]
    fn two_writes_keep_the_interval() {
        let mut monitor = monitor(1, None);
        monitor.write_interval = WRITE_INTERVAL;
        let host = TestHost::default();
        monitor.step(&host, Trigger::Tick);
        monitor.set(&host, "brightness", RAW_140, soon()).unwrap();
        monitor.set(&host, "contrast", RAW_140, soon()).unwrap();
        let writes = &monitor.backend.writes;
        assert!(writes[1].3.duration_since(writes[0].3) >= WRITE_INTERVAL);
    }
}
