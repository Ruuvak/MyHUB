//! Generic device model shared by the device modules and the app.
//!
//! These types are the Rust side of the IPC contract with the UI
//! (`.claude/crew/ipc-contract.md`): they serialize to camelCase JSON, enums as
//! lowercase (or camelCase where noted) strings. They carry data only; device
//! modules fill them and the app forwards them unchanged.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What kind of peripheral a device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    Mouse,
    Keyboard,
    Headset,
    Gamepad,
    Camera,
}

/// Whether the device is reachable right now. `Disconnected` means paired but
/// switched off or asleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Connection {
    Connected,
    Disconnected,
}

/// The short form of a device, used in lists and the tray.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSummary {
    /// Stable identifier without serial numbers.
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub connection: Connection,
    /// Last known battery level, `None` when the device has no battery data.
    pub battery_percent: Option<u8>,
}

/// The full device view: the summary fields plus everything the UI can show.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDetail {
    #[serde(flatten)]
    pub summary: DeviceSummary,
    pub vendor: String,
    pub transport: String,
    pub protocol: String,
    /// `true` unless device writes are allowed and the device is connected (see [`DeviceDetail::compute_read_only`]).
    pub read_only: bool,
    /// Unix milliseconds of the last successful read.
    pub updated_at_ms: u64,
    /// UI illustration key, `None` for a generic placeholder.
    pub illustration: Option<String>,
    pub battery: Option<BatteryInfo>,
    pub dpi: Option<DpiInfo>,
    pub report_rate: Option<ReportRateInfo>,
    pub onboard: Option<OnboardView>,
    /// Headset data (Sony WF-C710N); `None` for devices that are not headsets.
    pub headset: Option<HeadsetView>,
    /// Keyboard data (Keychron K2 HE); `None` for devices that are not keyboards.
    pub keyboard: Option<KeyboardView>,
    /// Webcam data (Logitech Brio 300); `None` for devices that are not cameras.
    pub camera: Option<CameraView>,
}

/// Webcam image controls and firmware (read only for now).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraView {
    /// Only the controls the camera supports, in a fixed order.
    pub controls: Vec<CameraControl>,
    /// `major.minor.build`; the layout of the raw bytes is unconfirmed.
    pub firmware: Option<String>,
    /// The 4 firmware bytes as lowercase hex.
    pub firmware_raw: Option<String>,
    /// Why there is less to show than usual; `None` when all is well.
    pub status: Option<CameraStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CameraStatus {
    /// Two or more cameras of this model: none is read.
    MultipleCameras,
    /// This platform cannot read the controls yet.
    ControlsUnavailable,
    /// Reading the controls failed.
    ReadFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CameraUnit {
    /// The driver's own number.
    Raw,
    /// Seconds as a power of two: -5 is 1/32 s.
    Log2Seconds,
    /// Units of 100 microseconds.
    HundredMicroseconds,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraControl {
    /// Stable name, e.g. `whiteBalanceTemperature`.
    pub id: String,
    pub supported: bool,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
    /// `None` when the value could not be read.
    pub current: Option<i32>,
    pub unit: CameraUnit,
    pub can_auto: bool,
    pub can_manual: bool,
    /// The current mode; `None` when it could not be read.
    pub auto: Option<bool>,
    pub writable: bool,
}

impl DeviceDetail {
    /// Contract rule: `!(allow_device_writes && connected)`. The mode does not
    /// matter: the app switches the mouse to host mode itself when a write needs it.
    pub fn compute_read_only(&self, allow_device_writes: bool) -> bool {
        !(allow_device_writes && self.summary.connection == Connection::Connected)
    }

    /// `true` when both details are equal in everything but `updated_at_ms`.
    pub fn same_content(&self, other: &Self) -> bool {
        let mut other = other.clone();
        other.updated_at_ms = self.updated_at_ms;
        *self == other
    }
}

/// Last values the user applied to a device, kept on the PC. `None` means the
/// user never set that value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DevicePrefs {
    pub dpi: Option<u16>,
    pub report_rate_hz: Option<u16>,
    /// The mode the user last chose: `host` is app control, `onboard` the mouse
    /// profiles (the default). Stored by enter and leave only; writes off, quit
    /// and shutdown return the mouse to onboard without changing it.
    pub mode: OnboardMode,
    /// The user profile sector (1..=5) that was active when app control was
    /// entered; the mouse reports no profile while in host mode.
    pub profile: Option<u16>,
    /// Webcam controls the user changed in the app, by control id. Empty for other
    /// devices.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub camera: BTreeMap<String, CameraSetting>,
}

/// What the user chose for one webcam control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraSetting {
    pub auto: bool,
    /// The manual value; `None` when the user only ever chose auto.
    pub value: Option<i32>,
    pub unit: CameraUnit,
}

/// Coarse battery level reported by the mouse (0x1004 byte 1) [INF].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BatteryLevel {
    Full,
    Good,
    Low,
    Critical,
}

/// Charging state of the mouse (0x1004 byte 2, Solaar's names) [INF].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChargingState {
    Discharging,
    Charging,
    AlmostFull,
    Full,
    SlowCharging,
    /// invalid_battery or thermal_error.
    Error,
    Unknown,
}

/// Battery state as the mouse reports it (the percent is the mouse's own figure).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryInfo {
    pub percent: u8,
    /// `None` when byte 1 is not exactly one of the known level flags.
    pub level: Option<BatteryLevel>,
    pub charging: ChargingState,
    /// 0x1004 byte 3 != 0 [INF].
    pub external_power: bool,
}

/// App-wide ceiling for any DPI MyHUB sends to a mouse or stores in a profile,
/// whatever the device's own list allows. App policy, not protocol.
pub const MYHUB_DPI_MAX: u16 = 8000;

/// Sensor resolution range and the current value, all in DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DpiInfo {
    pub min: u16,
    pub max: u16,
    pub step: u16,
    pub current: u16,
}

/// Supported report rates and the current one, in Hz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRateInfo {
    pub options_hz: Vec<u16>,
    pub current_hz: u16,
}

/// Who runs the profile logic: the host software or the device itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnboardMode {
    Host,
    #[default]
    Onboard,
}

/// Onboard profile memory as shown to the user (read only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnboardView {
    pub mode: Option<OnboardMode>,
    /// 1-based number of the active user profile, `None` when unknown.
    pub active_profile: Option<u8>,
    pub button_count: u8,
    /// User profiles first, then factory (ROM) profiles.
    pub profiles: Vec<ProfileInfo>,
    /// Number (3..=5) of the active profile when the mouse is in onboard mode and
    /// that profile's sector is enabled in the directory; `None` otherwise.
    /// Only such a profile can be saved to the mouse.
    pub writable_profile: Option<u8>,
}

/// Charging state of one headset cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CellCharging {
    NotCharging,
    Charging,
    Charged,
    Unknown,
}

/// One headset cell: a bud or the case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadsetCell {
    pub percent: u8,
    pub charging: CellCharging,
}

/// Per cell battery of a true wireless headset; a cell is `None` when not reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadsetBattery {
    pub left: Option<HeadsetCell>,
    pub right: Option<HeadsetCell>,
    pub case: Option<HeadsetCell>,
}

/// Noise cancelling or ambient sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NcAsmModeView {
    NoiseCancelling,
    Ambient,
}

/// Ambient sound flavour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AmbientModeView {
    Normal,
    Voice,
}

/// Noise cancelling / ambient sound state with the level range of the current ambient mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NcAsmView {
    pub mode: NcAsmModeView,
    pub ambient_mode: AmbientModeView,
    pub level: u8,
    pub level_min: u8,
    pub level_max: u8,
}

/// One equalizer preset the headset offers. `name` is a stable lowercase key
/// (`off`, `bright`, ..., `custom`, `user1`, `user2`) the UI translates; `None` when unlisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EqPresetView {
    pub id: u8,
    pub name: Option<String>,
}

/// Kind of one equalizer band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EqBandKindView {
    /// A frequency band; `hz` is set.
    Hz,
    /// The Clear Bass slider.
    ClearBass,
    /// Other specific information.
    Special,
    Unknown,
}

/// One band of `EqView.bands`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EqBandInfoView {
    pub kind: EqBandKindView,
    pub hz: Option<u32>,
}

/// Equalizer state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EqView {
    pub preset: u8,
    pub preset_name: Option<String>,
    pub presets: Vec<EqPresetView>,
    pub bands: Vec<u8>,
    pub step_count: u8,
    /// What each band is, same order and length as `bands`; `None` when not read or the
    /// length differs.
    pub band_info: Option<Vec<EqBandInfoView>>,
}

/// Headset specific data (read only for now).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadsetView {
    pub battery: Option<HeadsetBattery>,
    pub nc_asm: Option<NcAsmView>,
    pub eq: Option<EqView>,
    pub multipoint: Option<bool>,
    pub sidetone: Option<bool>,
    /// Codec in use, e.g. `AAC`.
    pub codec: Option<String>,
    pub firmware: Option<String>,
}

/// Key work mode of a Hall effect profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeModeView {
    Global,
    Static,
    RapidTrigger,
}

/// One Hall effect profile. The millimetre values are the profile's global word
/// (0.1 mm steps on the wire).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeProfileView {
    pub index: u8,
    /// `None` when the profile has no name.
    pub name: Option<String>,
    pub mode: HeModeView,
    pub actuation_mm: f32,
    pub press_mm: f32,
    pub release_mm: f32,
    /// Keys whose own mode is not `global`.
    pub per_key_overrides: u16,
    /// Keys that use a DKS slot.
    pub dks_keys: u16,
    /// Used snap tap pairs.
    pub snap_pairs: u16,
    /// Keys in analog mode.
    pub analog_keys: u16,
}

/// Hall effect state of a keyboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeView {
    /// 0-based index of the active profile.
    pub current_profile: u8,
    pub profiles: Vec<HeProfileView>,
    /// The four points `[x, y]` of the response curve.
    pub curve: Option<Vec<[u8; 2]>>,
}

/// Global lighting of a keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LightingView {
    pub brightness: u8,
    pub effect: u8,
    pub speed: u8,
    pub hue: u8,
    pub saturation: u8,
    /// Highest effect number the keyboard offers.
    pub effect_max: u8,
    pub per_key: bool,
    pub mix: bool,
    pub led_count: u8,
}

/// Idle timers of a keyboard, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimersView {
    pub backlight_off_s: u16,
    pub sleep_s: u16,
    pub he_scan_idle_s: u16,
}

/// One key of a keymap layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeymapKeyView {
    pub row: u8,
    pub col: u8,
    pub code: u16,
    /// QMK style name, e.g. `KC_A` or `MO(3)`.
    pub label: String,
}

/// One keymap layer; matrix slots without a physical key are left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeymapLayerView {
    pub index: u8,
    pub keys: Vec<KeymapKeyView>,
}

/// How the keyboard reaches the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionPath {
    /// The USB cable: the keyboard answers configuration frames.
    Usb,
    /// The 2.4 GHz receiver: only the link state can be read.
    Receiver,
}

/// Keyboard specific data (read only for now).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardView {
    pub firmware: String,
    pub via_protocol: u8,
    pub layer_count: u8,
    pub default_layer: Option<u8>,
    pub he: Option<HeView>,
    pub lighting: Option<LightingView>,
    pub timers: Option<TimersView>,
    pub keymap: Option<Vec<KeymapLayerView>>,
    /// Another configurator talks to the keyboard: the app sends nothing and waits.
    pub other_configurator: bool,
    pub connection_path: ConnectionPath,
    /// True only over USB and while no other configurator is active.
    pub configurable: bool,
    /// Unix ms of the USB read the shown settings come from; `None` over USB (live) and
    /// when no settings are known.
    #[serde(default)]
    pub cached_at_ms: Option<u64>,
    /// Firmware of the 2.4 GHz receiver (B3), when read.
    #[serde(default)]
    pub receiver_firmware: Option<String>,
}

/// One onboard profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInfo {
    /// `user-1`.. or `rom-1`..
    pub id: String,
    /// 1-based number within its group (user or ROM).
    pub number: u8,
    pub rom: bool,
    pub enabled: bool,
    pub name: Option<String>,
    /// `None` when the stored interval is not a valid one.
    pub report_rate_hz: Option<u16>,
    pub dpi_levels: Vec<u16>,
    pub default_dpi_index: u8,
    pub shift_dpi_index: u8,
    /// Only the first `button_count` slots.
    pub buttons: Vec<BindingInfo>,
    /// G-shift layer, only the first `button_count` slots.
    pub gshift: Vec<BindingInfo>,
    /// `false` for ROM sectors, which store no CRC.
    pub crc_ok: bool,
}

/// What a button slot is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BindingKind {
    Mouse,
    Keyboard,
    Consumer,
    Special,
    Unassigned,
    Unknown,
}

/// A device-side special function. Serializes camelCase (`wheelLeft`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SpecialAction {
    WheelLeft,
    WheelRight,
    DpiUp,
    DpiDown,
    DpiShift,
    ProfileCycle,
    GShift,
}

/// One button binding; only the fields that fit `kind` are set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BindingInfo {
    /// 0-based slot index; the UI labels it `G{slot+1}`.
    pub slot: u8,
    pub kind: BindingKind,
    /// Mouse button bitmask (0x01 left, 0x02 right, 0x04 middle, 0x08 back, 0x10 forward).
    pub mouse_buttons: Option<u16>,
    /// HID modifier bitmask for keyboard bindings.
    pub modifiers: Option<u8>,
    /// HID keyboard usage or consumer usage.
    pub usage: Option<u16>,
    pub special: Option<SpecialAction>,
    /// Raw special code, also set for codes without a known action.
    pub special_code: Option<u8>,
    /// The 4 raw binding bytes as lowercase hex.
    pub raw_hex: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> DeviceSummary {
        DeviceSummary {
            id: "g502x".into(),
            name: "G502 X".into(),
            kind: DeviceKind::Mouse,
            connection: Connection::Connected,
            battery_percent: Some(55),
        }
    }

    #[test]
    fn summary_serializes_as_ui_contract() {
        assert_eq!(
            serde_json::to_string(&summary()).unwrap(),
            r#"{"id":"g502x","name":"G502 X","kind":"mouse","connection":"connected","batteryPercent":55}"#
        );
    }

    fn detail() -> DeviceDetail {
        DeviceDetail {
            summary: summary(),
            vendor: "Logitech".into(),
            transport: "LIGHTSPEED".into(),
            protocol: "HID++ 2.0".into(),
            read_only: true,
            updated_at_ms: 1_700_000_000_000,
            illustration: Some("g502x".into()),
            battery: Some(BatteryInfo {
                percent: 55,
                level: Some(BatteryLevel::Good),
                charging: ChargingState::Discharging,
                external_power: false,
            }),
            dpi: Some(DpiInfo {
                min: 100,
                max: 25600,
                step: 50,
                current: 1600,
            }),
            report_rate: Some(ReportRateInfo {
                options_hz: vec![1000, 500],
                current_hz: 1000,
            }),
            headset: None,
            keyboard: None,
            camera: None,
            onboard: Some(OnboardView {
                mode: Some(OnboardMode::Host),
                active_profile: None,
                button_count: 11,
                writable_profile: Some(3),
                profiles: vec![ProfileInfo {
                    id: "user-1".into(),
                    number: 1,
                    rom: false,
                    enabled: true,
                    name: None,
                    report_rate_hz: Some(1000),
                    dpi_levels: vec![800, 1600],
                    default_dpi_index: 1,
                    shift_dpi_index: 0,
                    buttons: vec![BindingInfo {
                        slot: 4,
                        kind: BindingKind::Special,
                        mouse_buttons: None,
                        modifiers: None,
                        usage: None,
                        special: Some(SpecialAction::GShift),
                        special_code: Some(0x0b),
                        raw_hex: "900b0000".into(),
                    }],
                    gshift: vec![],
                    crc_ok: true,
                }],
            }),
        }
    }

    #[test]
    fn detail_flattens_summary_and_uses_camel_case() {
        let value = serde_json::to_value(detail()).unwrap();
        // Flattened summary fields sit at the top level.
        assert_eq!(value["id"], "g502x");
        assert_eq!(value["batteryPercent"], 55);
        assert!(value.get("summary").is_none());
        assert_eq!(value["readOnly"], true);
        assert_eq!(value["updatedAtMs"], 1_700_000_000_000u64);
        assert_eq!(value["battery"]["percent"], 55);
        assert_eq!(value["battery"]["level"], "good");
        assert_eq!(value["battery"]["charging"], "discharging");
        assert_eq!(value["battery"]["externalPower"], false);
        assert_eq!(value["onboard"]["writableProfile"], 3);
        assert_eq!(value["dpi"]["current"], 1600);
        assert_eq!(value["reportRate"]["optionsHz"][1], 500);
        assert_eq!(value["onboard"]["mode"], "host");
        assert!(value["onboard"]["activeProfile"].is_null());
        assert_eq!(value["onboard"]["buttonCount"], 11);
        let profile = &value["onboard"]["profiles"][0];
        assert_eq!(profile["reportRateHz"], 1000);
        assert_eq!(profile["defaultDpiIndex"], 1);
        assert_eq!(profile["crcOk"], true);
        let binding = &profile["buttons"][0];
        assert_eq!(binding["kind"], "special");
        assert_eq!(binding["special"], "gShift");
        assert_eq!(binding["specialCode"], 11);
        assert_eq!(binding["rawHex"], "900b0000");
        assert!(binding["mouseButtons"].is_null());
    }

    #[test]
    fn charging_states_serialize_camel_case() {
        let name = |c: ChargingState| {
            serde_json::to_value(c)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(name(ChargingState::AlmostFull), "almostFull");
        assert_eq!(name(ChargingState::SlowCharging), "slowCharging");
        assert_eq!(name(ChargingState::Error), "error");
        assert_eq!(name(ChargingState::Unknown), "unknown");
        let level = serde_json::to_value(BatteryLevel::Critical).unwrap();
        assert_eq!(level, "critical");
    }

    #[test]
    fn special_actions_serialize_camel_case() {
        let names: Vec<String> = [
            SpecialAction::WheelLeft,
            SpecialAction::WheelRight,
            SpecialAction::DpiUp,
            SpecialAction::DpiDown,
            SpecialAction::DpiShift,
            SpecialAction::ProfileCycle,
            SpecialAction::GShift,
        ]
        .iter()
        .map(|a| {
            serde_json::to_value(a)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
        assert_eq!(
            names,
            [
                "wheelLeft",
                "wheelRight",
                "dpiUp",
                "dpiDown",
                "dpiShift",
                "profileCycle",
                "gShift"
            ]
        );
    }

    #[test]
    fn read_only_follows_the_contract() {
        let mut d = detail();
        assert!(!d.compute_read_only(true));
        assert!(d.compute_read_only(false));
        d.summary.connection = Connection::Disconnected;
        assert!(d.compute_read_only(true));
        d.summary.connection = Connection::Connected;
        // The onboard mode is irrelevant.
        d.onboard.as_mut().unwrap().mode = Some(OnboardMode::Onboard);
        assert!(!d.compute_read_only(true));
        d.onboard.as_mut().unwrap().mode = None;
        assert!(!d.compute_read_only(true));
        d.onboard = None;
        assert!(!d.compute_read_only(true));
    }

    #[test]
    fn device_prefs_round_trip_and_tolerate_missing_fields() {
        let prefs = DevicePrefs {
            dpi: Some(1200),
            report_rate_hz: None,
            mode: OnboardMode::Host,
            profile: Some(3),
            camera: Default::default(),
        };
        let json = serde_json::to_string(&prefs).unwrap();
        assert_eq!(
            json,
            r#"{"dpi":1200,"reportRateHz":null,"mode":"host","profile":3}"#
        );
        // An old file without a mode means onboard, without a profile none.
        let old: DevicePrefs = serde_json::from_str(r#"{"dpi":800}"#).unwrap();
        assert_eq!(old.mode, OnboardMode::Onboard);
        assert_eq!(old.profile, None);
        let old: DevicePrefs = serde_json::from_str(r#"{"dpi":800,"mode":"host"}"#).unwrap();
        assert_eq!(old.profile, None);
        // An old file has no camera section; a stored one survives the round trip.
        assert!(old.camera.is_empty());
        let text = r#"{"camera":{"gain":{"auto":false,"value":7,"unit":"raw"}}}"#;
        let camera: DevicePrefs = serde_json::from_str(text).unwrap();
        assert_eq!(camera.camera["gain"].value, Some(7));
        assert!(
            serde_json::to_string(&camera)
                .unwrap()
                .contains(r#""unit":"raw""#)
        );
        assert_eq!(serde_json::from_str::<DevicePrefs>(&json).unwrap(), prefs);
        assert_eq!(
            serde_json::from_str::<DevicePrefs>("{}").unwrap(),
            DevicePrefs::default()
        );
    }

    #[test]
    fn same_content_ignores_the_timestamp_only() {
        let a = detail();
        let mut b = detail();
        b.updated_at_ms += 60_000;
        assert!(a.same_content(&b));
        b.summary.battery_percent = Some(54);
        assert!(!a.same_content(&b));
    }
}
