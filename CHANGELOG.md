# Changelog

All notable changes to MyHUB are listed here, newest first. The format follows Keep a Changelog and the versions follow SemVer.

## Unreleased

### Added

* Logitech Brio 300 webcam (USB 046D:0942) as a fourth device family, with its own module switch in Settings. The card shows brightness, contrast, saturation, sharpness, gain, white balance, exposure, backlight compensation, power line frequency, low light and the firmware version.
* Brio 300: brightness, contrast, saturation, sharpness, gain, white balance, exposure and backlight compensation can be changed from the card when device writes are on. Power line frequency and low light are shown read only. A reset button returns white balance and exposure to auto and the other controls to the defaults the camera reports.
* Brio 300: the camera forgets image settings when it is unplugged, so MyHUB stores the settings changed in the app and applies them again each time the camera connects.
* Brio 300: a live preview in the card, started with a button. The stream stops when the card is left, the camera is unplugged or the window is hidden to the tray.
* Hotplug also follows video devices (the camera interface class on Windows, video4linux on Linux).
* Linux: the .deb depends on gstreamer1.0-plugins-good and gstreamer1.0-pipewire for the preview. On Linux the camera card shows the firmware version only; image controls and the preview are not tested there yet.

## 0.2.0

### Added

* Linux: a udev rule for the Logitech LIGHTSPEED receiver and for Keychron keyboards and the Link receiver. The .deb installs it to /usr/lib/udev/rules.d/70-myhub.rules and reloads udev.
* Linux: an access banner. When a device is listed but cannot be opened because of missing permissions, the app says so and offers the rule file to save, with the install command.
* Linux: hotplug through a udev monitor on hidraw, so a device that is plugged in or removed wakes the device workers, as on Windows.
* Log file: backend log lines are also written to myhub.log in the app log folder, each with a UTC timestamp. The file moves to myhub.1.log at 1 MiB.
* Settings: a Logs row with the Open logs folder button.
* Release notes: this file. The release workflow takes the section for the tag as the release body.
* README brought up to date with the current devices, platforms and tools.

### Changed

* Logitech G502 X: MyHUB sets and saves DPI up to 8000. The mouse accepts up to 25600, a speed at which the cursor is hard to control. A stored DPI above 8000 is not sent to the mouse and is removed from the settings.

### Fixed

* Logitech G502 X: a profile read from the mouse is used only when its checksum matches. A failed check triggers one more read, and a profile that still fails is shown as unreadable. Before, a damaged read could show DPI levels such as 0, 0, 0, 25600, 0, and a DPI button press in app control then set the mouse to 25600.
* Log file: records profile checksum failures, changes in the DPI levels of the active profile and refused DPI writes.

## 0.1.1

### Changed

* Hardware is touched only when needed. The Sony headset worker connects only while the headset is connected. The Keychron worker does no HID enumeration while the keyboard is connected over USB. The mouse battery is updated from the mouse's own events.
* Windows: hotplug wakes the device workers.
* Settings: a module switch for each device family (Logitech, Sony, Keychron). A module that is off does not talk to its device.
* App control mode keeps the profile levels after an app start.

## 0.1.0

First release.

### Added

* Logitech G502 X LIGHTSPEED mouse over HID++ 2.0: battery, DPI levels, report rate and onboard profile saving.
* Sony WF-C710N earbuds over Bluetooth RFCOMM on Windows: battery, noise cancelling and ambient sound, equalizer, sidetone and multipoint.
* Keychron K2 HE keyboard: HE profile selection, actuation point, Rapid Trigger and lighting.
* Tray icon with a flyout, and optional launch at login.
* Built-in updater that installs signed releases from GitHub.
