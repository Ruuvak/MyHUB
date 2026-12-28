// First: its `log_line!` macro is used by every module below.
#[macro_use]
pub mod logfile;

pub mod access;
pub mod backup;
pub mod brio;
pub mod device_manager;
pub mod flyout;
pub mod hotplug;
pub mod keychron;
pub mod settings;
pub mod sony;
pub mod tray;
pub mod updater;

use std::sync::Mutex;

use serde::Serialize;
use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

use device_manager::{
    CAMERA_RESET_WAIT, DeviceManager, REFRESH_WAIT, SAVE_WAIT, SaveRequest, SaveResult, WRITE_WAIT,
    WriteOp, lock,
};
use keychron::{KEYBOARD_SETTINGS_WAIT, KEYBOARD_WRITE_WAIT, TravelModeArg};
use myhub_core::{CameraUnit, DeviceDetail, DevicePrefs, DeviceSummary};
use settings::{Settings, SettingsState};
use sony::{AmbientArg, NcModeArg, SONY_WRITE_WAIT, SonyWrite, ToggleArg};

/// The hotplug registration, dropped on exit.
struct HotplugState(Mutex<Option<hotplug::Hotplug>>);

const SETTINGS_CHANGED_EVENT: &str = "settings-changed";
const SELECT_DEVICE_EVENT: &str = "select-device";
/// Sent to the main window when it hides to the tray, so the camera preview stops.
const MAIN_HIDDEN_EVENT: &str = "main-window-hidden";
/// Argument the OS autostart entry passes; such a launch always starts hidden in the tray.
const AUTOSTART_ARG: &str = "--autostart";

/// Brings the OS autostart entry in line with the setting. Failures are logged only.
/// Debug builds never touch it, so `tauri dev` does not register the dev exe.
fn sync_autostart(app: &AppHandle, launch_at_login: bool) {
    if cfg!(debug_assertions) {
        return;
    }
    let manager = app.autolaunch();
    let enabled = match manager.is_enabled() {
        Ok(enabled) => enabled,
        Err(e) => {
            log_line!("myhub: cannot read autostart state: {e}");
            return;
        }
    };
    let result = match (launch_at_login, enabled) {
        (true, false) => manager.enable(),
        (false, true) => manager.disable(),
        _ => return,
    };
    if let Err(e) = result {
        log_line!("myhub: cannot update autostart: {e}");
    }
}

#[derive(Serialize)]
struct AppInfo {
    name: &'static str,
    version: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        name: "MyHUB",
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[tauri::command]
fn get_settings(state: State<'_, SettingsState>) -> Settings {
    state.get()
}

#[tauri::command]
fn set_settings(
    app: AppHandle,
    state: State<'_, SettingsState>,
    settings: Settings,
) -> Result<Settings, String> {
    let stored = state.set(settings)?;
    sync_autostart(&app, stored.launch_at_login);
    tray::apply_settings(&app, &stored);
    // The device status line is localized too.
    if let Some(devices) = app.try_state::<DeviceManager>() {
        devices.refresh_tray(&app);
        // readOnly depends on allowDeviceWrites.
        devices.settings_changed();
    }
    if let Err(e) = app.emit(SETTINGS_CHANGED_EVENT, &stored) {
        log_line!("myhub: cannot emit {SETTINGS_CHANGED_EVENT}: {e}");
    }
    Ok(stored)
}

#[tauri::command]
fn list_devices(devices: State<'_, DeviceManager>) -> Vec<DeviceSummary> {
    devices.devices()
}

#[tauri::command]
fn get_device_detail(devices: State<'_, DeviceManager>, id: String) -> Option<DeviceDetail> {
    devices.detail(&id)
}

/// Re-reads the device now (read tier only). Waits up to five seconds for the
/// worker; `null` when the device is unknown, asleep, not readable or the
/// worker did not answer in time.
#[tauri::command]
async fn refresh_device(
    devices: State<'_, DeviceManager>,
    id: String,
) -> Result<Option<DeviceDetail>, String> {
    let Some(answer) = devices.request_refresh(&id) else {
        return Ok(None);
    };
    // The wait blocks, so it must not run on an async worker thread.
    tauri::async_runtime::spawn_blocking(move || answer.recv_timeout(REFRESH_WAIT).ok().flatten())
        .await
        .map_err(|e| e.to_string())
}

/// Runs a write command on the worker and waits for its answer. Errors are the
/// contract codes (`writesDisabled`, `disconnected`, `notHostMode`,
/// `outOfRange`, `verifyFailed`, `deviceError:<code>`).
async fn run_write(
    devices: State<'_, DeviceManager>,
    id: String,
    op: WriteOp,
) -> Result<DeviceDetail, String> {
    let answer = devices
        .request_write(&id, op)
        .ok_or_else(|| "disconnected".to_owned())?;
    // The wait blocks, so it must not run on an async worker thread.
    tauri::async_runtime::spawn_blocking(move || {
        answer
            .recv_timeout(WRITE_WAIT)
            .map_err(|_| "deviceError:timeout".to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Runs a headset write on the headset worker and waits for its answer. Errors are
/// the contract codes (`writesDisabled`, `disconnected`, `outOfRange`,
/// `notSupported`, `verifyFailed`, `confirmRequired`, `alertMissing`,
/// `alertRefused`, `deviceError:<code>`).
async fn run_sony_write(
    devices: State<'_, DeviceManager>,
    id: String,
    op: Result<SonyWrite, String>,
) -> Result<DeviceDetail, String> {
    let op = op?;
    let answer = devices
        .request_sony_write(&id, op)
        .ok_or_else(|| "disconnected".to_owned())?;
    // The wait blocks, so it must not run on an async worker thread.
    tauri::async_runtime::spawn_blocking(move || {
        answer
            .recv_timeout(SONY_WRITE_WAIT)
            .map_err(|_| "deviceError:timeout".to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Sets noise cancelling or ambient sound on the headset. Needs `allowDeviceWrites`.
#[tauri::command]
async fn set_nc_asm(
    devices: State<'_, DeviceManager>,
    id: String,
    mode: NcModeArg,
    ambient_mode: AmbientArg,
    level: i64,
) -> Result<DeviceDetail, String> {
    run_sony_write(devices, id, SonyWrite::nc_asm(mode, ambient_mode, level)).await
}

/// Selects an EQ preset on the headset. Needs `allowDeviceWrites`.
#[tauri::command]
async fn set_eq_preset(
    devices: State<'_, DeviceManager>,
    id: String,
    preset: i64,
) -> Result<DeviceDetail, String> {
    run_sony_write(devices, id, SonyWrite::eq_preset(preset)).await
}

/// Writes the bands of the CUSTOM EQ preset. Needs `allowDeviceWrites`.
#[tauri::command]
async fn set_eq_bands(
    devices: State<'_, DeviceManager>,
    id: String,
    bands: Vec<i64>,
) -> Result<DeviceDetail, String> {
    run_sony_write(devices, id, SonyWrite::eq_bands(&bands)).await
}

/// Switches sidetone or multipoint. Multipoint drops the Bluetooth link and needs
/// `confirmDisconnect`; the answer is then the detail with the headset
/// disconnected, and the final state arrives as `device-detail-changed`.
#[tauri::command]
async fn set_headset_toggle(
    devices: State<'_, DeviceManager>,
    id: String,
    setting: ToggleArg,
    on: bool,
    confirm_disconnect: Option<bool>,
) -> Result<DeviceDetail, String> {
    let op = SonyWrite::toggle(setting, on, confirm_disconnect.unwrap_or(false));
    run_sony_write(devices, id, Ok(op)).await
}

/// Sets the current DPI (volatile, never flash). Needs `allowDeviceWrites`.
#[tauri::command]
async fn set_dpi(
    devices: State<'_, DeviceManager>,
    id: String,
    dpi: u16,
) -> Result<DeviceDetail, String> {
    run_write(devices, id, WriteOp::Dpi(dpi)).await
}

/// Sets the report rate in Hz (volatile, never flash). Needs `allowDeviceWrites`.
#[tauri::command]
async fn set_report_rate(
    devices: State<'_, DeviceManager>,
    id: String,
    hz: u16,
) -> Result<DeviceDetail, String> {
    run_write(devices, id, WriteOp::ReportRate(hz)).await
}

/// Saves DPI levels, indexes and report rate into the active onboard profile
/// (flash write). Needs `allowDeviceWrites`; the target is the active profile
/// only when `onboard.writableProfile` is set. A backup of the sector is taken
/// first. Errors: `writesDisabled`, `disconnected`, `notOnboardMode`,
/// `profileNotWritable`, `outOfRange`, `backupFailed`,
/// `flashWriteFailed:<restored|restoreFailed|notAttempted|notNeeded>`,
/// `deviceError:<code>`.
#[tauri::command]
async fn save_profile_to_mouse(
    devices: State<'_, DeviceManager>,
    id: String,
    dpi_levels: Option<Vec<u16>>,
    default_dpi_index: Option<u8>,
    shift_dpi_index: Option<u8>,
    report_rate_hz: Option<u16>,
) -> Result<SaveResult, String> {
    let request = SaveRequest {
        dpi_levels,
        default_dpi_index,
        shift_dpi_index,
        report_rate_hz,
    };
    let answer = devices
        .request_save(&id, request)
        .ok_or_else(|| "disconnected".to_owned())?;
    // The wait blocks, so it must not run on an async worker thread.
    tauri::async_runtime::spawn_blocking(move || {
        answer
            .recv_timeout(SAVE_WAIT)
            .map_err(|_| "deviceError:timeout".to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Enters the temporary HOST mode (0x8100 fn1, verified): the mouse buttons,
/// profiles and LEDs stop until it is left. Needs `allowDeviceWrites`. Errors:
/// `writesDisabled`, `disconnected`, `notHostMode`, `deviceError:<code>`.
#[tauri::command]
async fn enter_temporary_mode(
    devices: State<'_, DeviceManager>,
    id: String,
) -> Result<DeviceDetail, String> {
    run_mode(devices, id, true).await
}

/// Leaves the temporary HOST mode (back to the onboard profile). A no-op success
/// when this app did not switch the mouse.
#[tauri::command]
async fn leave_temporary_mode(
    devices: State<'_, DeviceManager>,
    id: String,
) -> Result<DeviceDetail, String> {
    run_mode(devices, id, false).await
}

async fn run_mode(
    devices: State<'_, DeviceManager>,
    id: String,
    enter: bool,
) -> Result<DeviceDetail, String> {
    let answer = devices
        .request_mode(&id, enter)
        .ok_or_else(|| "disconnected".to_owned())?;
    // The wait blocks, so it must not run on an async worker thread.
    tauri::async_runtime::spawn_blocking(move || {
        answer
            .recv_timeout(WRITE_WAIT)
            .map_err(|_| "deviceError:timeout".to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Changes one control of the webcam: `auto: true`, or `value` with its `unit`. Only the
/// camera id is accepted. Needs `allowDeviceWrites`. Errors: `writesDisabled`,
/// `disconnected`, `notSupported`, `outOfRange`, `verifyFailed`, `deviceError:<kind>`.
#[tauri::command]
async fn set_camera_control(
    devices: State<'_, DeviceManager>,
    id: String,
    control: String,
    auto: Option<bool>,
    value: Option<i32>,
    unit: Option<CameraUnit>,
) -> Result<DeviceDetail, String> {
    let request = brio::camera_request(auto, value, unit);
    let answer = devices
        .request_camera_control(&id, control, request)
        .ok_or_else(|| "disconnected".to_owned())?;
    wait_camera(answer, WRITE_WAIT).await
}

/// Puts the webcam's writable controls back to auto or their defaults and forgets the
/// stored settings. Same errors as `set_camera_control`, and `deviceError:reset` when a
/// control could not be reset.
#[tauri::command]
async fn reset_camera_controls(
    devices: State<'_, DeviceManager>,
    id: String,
) -> Result<DeviceDetail, String> {
    let answer = devices
        .request_camera_reset(&id)
        .ok_or_else(|| "disconnected".to_owned())?;
    wait_camera(answer, CAMERA_RESET_WAIT).await
}

/// Waits for a camera answer off the async worker threads.
async fn wait_camera(
    answer: std::sync::mpsc::Receiver<Result<DeviceDetail, String>>,
    wait: std::time::Duration,
) -> Result<DeviceDetail, String> {
    tauri::async_runtime::spawn_blocking(move || {
        answer
            .recv_timeout(wait)
            .map_err(|_| "deviceError:timeout".to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Makes HE profile `profile` (0-based) the active one on the K2 HE. Only the keyboard id
/// is accepted. Needs `allowDeviceWrites` and the keyboard on the cable; the app never
/// sends A9 1F. Errors: `writesDisabled`, `usbRequired`, `disconnected`, `busy`,
/// `outOfRange`, `verifyFailed`, `notSupported`, `deviceError:<kind>`.
#[tauri::command]
async fn set_keyboard_profile(
    devices: State<'_, DeviceManager>,
    id: String,
    profile: i64,
) -> Result<DeviceDetail, String> {
    let answer = devices
        .request_keyboard_profile(&id, profile)
        .ok_or_else(|| "disconnected".to_owned())?;
    // The wait blocks, so it must not run on an async worker thread.
    tauri::async_runtime::spawn_blocking(move || {
        answer
            .recv_timeout(KEYBOARD_WRITE_WAIT)
            .map_err(|_| "deviceError:timeout".to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Sets the global travel (actuation point, Rapid Trigger) of the CURRENT HE profile on the
/// K2 HE and saves it to the keyboard (A9 14, A9 1F, only when a value changes). `profile` is the 0-based profile the UI shows as active; another current profile gives `profileChanged` before any write. Millimetres in, 0.1 mm on the wire.
/// Errors: `writesDisabled`, `usbRequired`, `disconnected`, `busy`, `outOfRange`,
/// `verifyFailed`, `verifyFailed:saved`, `profileChanged`, `notSupported`,
/// `deviceError:<kind>` (also `status`, `budget`).
#[tauri::command]
async fn set_keyboard_travel(
    devices: State<'_, DeviceManager>,
    id: String,
    profile: i64,
    mode: TravelModeArg,
    actuation_mm: f64,
    press_mm: f64,
    release_mm: f64,
) -> Result<DeviceDetail, String> {
    let answer = devices
        .request_keyboard_travel(&id, profile, mode, actuation_mm, press_mm, release_mm)
        .ok_or_else(|| "disconnected".to_owned())?;
    wait_keyboard(answer).await
}

/// Changes the global lighting of the K2 HE and saves it (VIA 07 03 per field, VIA 09 03).
/// Hue and saturation go together. Same errors as `set_keyboard_travel`.
#[tauri::command]
async fn set_keyboard_lighting(
    devices: State<'_, DeviceManager>,
    id: String,
    effect: Option<i64>,
    brightness: Option<i64>,
    speed: Option<i64>,
    hue: Option<i64>,
    saturation: Option<i64>,
) -> Result<DeviceDetail, String> {
    let answer = devices
        .request_keyboard_lighting(&id, effect, brightness, speed, hue, saturation)
        .ok_or_else(|| "disconnected".to_owned())?;
    wait_keyboard(answer).await
}

/// Waits for a travel or lighting answer off the async worker threads.
async fn wait_keyboard(
    answer: std::sync::mpsc::Receiver<Result<DeviceDetail, String>>,
) -> Result<DeviceDetail, String> {
    tauri::async_runtime::spawn_blocking(move || {
        answer
            .recv_timeout(KEYBOARD_SETTINGS_WAIT)
            .map_err(|_| "deviceError:timeout".to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The values last applied to the device, `null` when there are none.
#[tauri::command]
fn get_device_prefs(devices: State<'_, DeviceManager>, id: String) -> Option<DevicePrefs> {
    devices.prefs(&id)
}

/// Shows and focuses the main window; with a device id the UI is told to
/// select that device.
#[tauri::command]
fn open_main_window(app: AppHandle, device_id: Option<String>) {
    flyout::hide(&app);
    tray::show_main_window(&app);
    if let Some(id) = device_id
        && let Err(e) = app.emit_to(tray::MAIN_WINDOW, SELECT_DEVICE_EVENT, id)
    {
        log_line!("myhub: cannot emit {SELECT_DEVICE_EVENT}: {e}");
    }
}

/// Opens the folder that holds `myhub.log` in the OS file manager. Errors: `noLogDir`,
/// `openFailed`.
#[tauri::command]
fn open_logs_folder(app: AppHandle) -> Result<(), String> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|_| "noLogDir".to_owned())?;
    std::fs::create_dir_all(&dir).map_err(|_| "openFailed".to_owned())?;
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    // Spawn only: explorer exits with 1 even when it opened the folder.
    match std::process::Command::new(program).arg(&dir).spawn() {
        Ok(mut child) => {
            // Reaped off thread, so xdg-open leaves no zombie.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(e) => {
            log_line!("myhub: cannot open the logs folder: {e}");
            Err("openFailed".to_owned())
        }
    }
}

#[tauri::command]
fn hide_flyout(app: AppHandle) {
    flyout::hide(&app);
}

/// WebKitGTK ships with media streams off; the camera preview needs them.
#[cfg(target_os = "linux")]
fn enable_media_stream(app: &AppHandle) {
    use webkit2gtk::{SettingsExt, WebViewExt};

    let Some(window) = app.get_webview_window(tray::MAIN_WINDOW) else {
        return;
    };
    let result = window.with_webview(|webview| {
        if let Some(settings) = WebViewExt::settings(&webview.inner()) {
            settings.set_enable_media_stream(true);
        }
    });
    if let Err(e) = result {
        log_line!("myhub: cannot enable media streams: {e}");
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // The single-instance plugin must be registered first.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }))
        // The camera preview of the main window; nothing else is granted, the microphone
        // included.
        .on_permission_request(|webview, kind| match kind {
            PermissionKind::Camera if webview.label() == tray::MAIN_WINDOW => {
                PermissionResponse::Allow
            }
            _ => PermissionResponse::Default,
        })
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_positioner::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_ARG]),
        ))
        .setup(|app| {
            if let Ok(dir) = app.path().app_log_dir()
                && let Err(e) = logfile::init(&dir)
            {
                log_line!("myhub: cannot open the log file in {}: {e}", dir.display());
            }
            log_line!("myhub: starting, version {}", env!("CARGO_PKG_VERSION"));
            #[cfg(target_os = "linux")]
            enable_media_stream(app.handle());
            let config_dir = app.path().app_config_dir()?;
            let state = SettingsState::load(config_dir.join(settings::SETTINGS_FILE));
            let current = state.get();
            app.manage(state);
            app.manage(flyout::FlyoutState::default());
            app.manage(updater::PendingUpdate::default());
            app.manage(access::AccessIssues::default());
            sync_autostart(app.handle(), current.launch_at_login);
            let autostarted = std::env::args().any(|a| a == AUTOSTART_ARG);

            let tray_ok = match tray::init(app, &current) {
                Ok(()) => true,
                Err(e) => {
                    log_line!("myhub: tray icon unavailable: {e}");
                    false
                }
            };
            // Started after the tray so the first status update finds it.
            let devices = DeviceManager::start(app.handle().clone());
            // After the workers run: a HID arrival wakes the scanners (no-op off Windows).
            let waker = devices.scan_waker();
            app.manage(HotplugState(Mutex::new(hotplug::Hotplug::start(
                move || waker.wake(),
            ))));
            app.manage(devices);
            // Without a tray there is no way to bring a hidden window back.
            if !(current.start_minimized || autostarted) || !tray_ok {
                tray::show_main_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let app = window.app_handle();
            match window.label() {
                tray::MAIN_WINDOW => {
                    if let WindowEvent::ThemeChanged(theme) = event {
                        tray::set_theme(app, *theme);
                    }
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let has_tray = app.try_state::<tray::TrayState>().is_some();
                        let close_to_tray = app
                            .try_state::<SettingsState>()
                            .is_some_and(|s| s.get().close_to_tray);
                        if close_to_tray && has_tray {
                            api.prevent_close();
                            let _ = window.hide();
                            if let Err(e) = app.emit_to(tray::MAIN_WINDOW, MAIN_HIDDEN_EVENT, ()) {
                                log_line!("myhub: cannot emit {MAIN_HIDDEN_EVENT}: {e}");
                            }
                        } else {
                            // The hidden flyout window would keep the app
                            // alive after the main window is gone.
                            app.exit(0);
                        }
                    }
                }
                flyout::FLYOUT_WINDOW => match event {
                    WindowEvent::Focused(false) => flyout::on_blur(app),
                    // Never destroy it: it is shown again from the tray.
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        flyout::hide(app);
                    }
                    _ => {}
                },
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            get_settings,
            set_settings,
            list_devices,
            get_device_detail,
            refresh_device,
            set_dpi,
            set_report_rate,
            get_device_prefs,
            enter_temporary_mode,
            leave_temporary_mode,
            save_profile_to_mouse,
            set_nc_asm,
            set_eq_preset,
            set_eq_bands,
            set_headset_toggle,
            set_keyboard_profile,
            set_camera_control,
            reset_camera_controls,
            set_keyboard_travel,
            set_keyboard_lighting,
            open_main_window,
            hide_flyout,
            open_logs_folder,
            access::get_access_issues,
            access::save_udev_rule,
            updater::check_for_update,
            updater::install_update
        ])
        .build(tauri::generate_context!())
        .expect("error while building MyHUB")
        .run(|app, event| {
            if let RunEvent::Exit = event
                && let Some(hot) = app.try_state::<HotplugState>()
            {
                // Unregistered before the workers stop.
                drop(lock(&hot.0).take());
            }
            if let RunEvent::Exit = event
                && let Some(devices) = app.try_state::<DeviceManager>()
            {
                devices.shutdown();
            }
        });
}
