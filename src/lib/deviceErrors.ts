import type { MessageKey } from "../i18n/en";

/** Pulls the contract error string out of whatever a rejected invoke produced. */
export function errorCode(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "";
}

const headsetErrorKeys = {
  writesDisabled: "hs.err.writesDisabled",
  disconnected: "hs.err.disconnected",
  outOfRange: "hs.err.outOfRange",
  notSupported: "hs.err.notSupported",
  verifyFailed: "hs.err.verifyFailed",
  confirmRequired: "hs.err.confirmRequired",
  alertMissing: "hs.err.alertMissing",
  alertRefused: "hs.err.alertRefused",
  "deviceError:timeout": "hs.err.timeout",
} as const satisfies Record<string, MessageKey>;

/** Maps a headset write error code to a localized message key plus placeholder values. */
export function headsetErrorMessage(error: unknown): { key: MessageKey; vars?: Record<string, string> } {
  const code = errorCode(error);
  const known = (headsetErrorKeys as Record<string, MessageKey | undefined>)[code];
  if (known) return { key: known };
  if (code.startsWith("deviceError:")) return { key: "hs.err.device", vars: { code: code.slice("deviceError:".length) } };
  return { key: "hs.err.unknown" };
}

/** Maps a set_dpi / set_report_rate error code to a localized message key plus placeholder values. */
export function deviceErrorMessage(error: unknown): { key: MessageKey; vars?: Record<string, string> } {
  const code = errorCode(error);
  switch (code) {
    case "writesDisabled":
      return { key: "err.writesDisabled" };
    case "notSupported":
      return { key: "err.notSupported" };
    case "notHostMode":
      return { key: "err.notHostMode" };
    case "disconnected":
      return { key: "err.disconnected" };
    case "outOfRange":
      return { key: "err.outOfRange" };
    case "verifyFailed":
      return { key: "err.verifyFailed" };
    case "profileNotWritable":
      return { key: "err.profileNotWritable" };
    case "notOnboardMode":
      return { key: "err.notOnboardMode" };
    case "backupFailed":
      return { key: "err.backupFailed" };
  }
  if (code.startsWith("savedReselectFailed")) {
    const sector = /^0x([0-9a-f]+)$/i.exec(code.slice("savedReselectFailed:".length));
    const value = sector ? parseInt(sector[1] ?? "", 16) : NaN;
    if (value >= 0x0001 && value <= 0x0005) return { key: "err.savedReselectFailed", vars: { n: String(value) } };
    if (value >= 0x0101 && value <= 0x0105) return { key: "err.savedReselectFailed", vars: { n: `ROM ${value - 0x0100}` } };
    return { key: "err.savedReselectUnknown" };
  }
  if (code.startsWith("flashWriteFailed:")) {
    switch (code.slice("flashWriteFailed:".length)) {
      case "restored":
        return { key: "err.flash.restored" };
      case "restoreFailed":
        return { key: "err.flash.restoreFailed" };
      case "unknown":
        return { key: "err.flash.unknown" };
      case "notNeeded":
        return { key: "err.flash.notNeeded" };
    }
    return { key: "err.flash.unknown" };
  }
  if (code.startsWith("deviceError:")) return { key: "err.device", vars: { code: code.slice("deviceError:".length) } };
  return { key: "err.unknown" };
}

const keyboardErrorKeys = {
  writesDisabled: "keyboard.err.writesDisabled",
  disconnected: "keyboard.err.disconnected",
  usbRequired: "keyboard.err.usbRequired",
  busy: "keyboard.err.busy",
  outOfRange: "keyboard.err.outOfRange",
  verifyFailed: "keyboard.err.verifyFailed",
  "verifyFailed:saved": "keyboard.err.verifyFailedSaved",
  profileChanged: "keyboard.err.profileChanged",
  notSupported: "keyboard.err.notSupported",
  "deviceError:timeout": "keyboard.err.timeout",
  "deviceError:budget": "keyboard.err.budget",
  "deviceError:status": "keyboard.err.status",
} as const satisfies Record<string, MessageKey>;

/** Maps a set_keyboard_profile, set_keyboard_travel or set_keyboard_lighting error code to a localized message key plus placeholder values. */
export function keyboardErrorMessage(error: unknown): { key: MessageKey; vars?: Record<string, string> } {
  const code = errorCode(error);
  const known = (keyboardErrorKeys as Record<string, MessageKey | undefined>)[code];
  if (known) return { key: known };
  if (code.startsWith("deviceError:")) return { key: "keyboard.err.device", vars: { code: code.slice("deviceError:".length) } };
  return { key: "keyboard.err.unknown" };
}

const cameraErrorKeys = {
  writesDisabled: "camera.err.writesDisabled",
  disconnected: "camera.err.disconnected",
  notSupported: "camera.err.notSupported",
  outOfRange: "camera.err.outOfRange",
  verifyFailed: "camera.err.verifyFailed",
  "deviceError:timeout": "camera.err.timeout",
  "deviceError:reset": "camera.err.reset",
} as const satisfies Record<string, MessageKey>;

/** Maps a set_camera_control or reset_camera_controls error code to a localized message key plus placeholder values. */
export function cameraErrorMessage(error: unknown): { key: MessageKey; vars?: Record<string, string> } {
  const code = errorCode(error);
  const known = (cameraErrorKeys as Record<string, MessageKey | undefined>)[code];
  if (known) return { key: known };
  if (code.startsWith("deviceError:")) return { key: "camera.err.device", vars: { code: code.slice("deviceError:".length) } };
  return { key: "camera.err.unknown" };
}
