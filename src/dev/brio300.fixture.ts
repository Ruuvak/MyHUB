/**
 * Dev preview only: a Logitech Brio 300 shaped like the backend answers (see ipc-contract.md, "Logitech
 * Brio 300"), with values read from the camera. Loaded through src/dev/demo.ts when the URL has
 * `?demo=brio300`, `?demo=brio300-failed` or `?demo=all`. No serial number.
 */
import type { CameraControl, DeviceDetail } from "../lib/types";

type Extra = Partial<Pick<CameraControl, "unit" | "canAuto" | "canManual" | "auto">>;

function control(id: string, min: number, max: number, step: number, def: number, current: number, extra: Extra = {}): CameraControl {
  return { id, supported: true, min, max, step, default: def, current, unit: "raw", canAuto: false, canManual: true, auto: false, writable: false, ...extra };
}

const CONTROLS: CameraControl[] = [
  control("brightness", 0, 255, 1, 128, 128),
  control("contrast", 0, 255, 1, 128, 128),
  control("saturation", 0, 255, 1, 128, 128),
  control("sharpness", 0, 255, 1, 128, 160),
  control("gain", 0, 255, 1, 0, 0),
  control("whiteBalanceTemperature", 2800, 7500, 10, 4000, 0, { canAuto: true, auto: true }),
  control("exposureTimeAbsolute", -11, -2, 1, -6, -14, { unit: "log2Seconds", canAuto: true, auto: true }),
  control("backlightCompensation", 0, 1, 1, 1, 1),
  control("powerLineFrequency", 0, 2, 1, 2, 1, { canManual: false }),
  control("autoExposurePriority", 0, 1, 1, 1, 0, { canManual: false }),
];

export function buildBrio300Detail(readFailed: boolean): DeviceDetail {
  return {
    id: "logitech-brio300",
    name: "Logitech Brio 300",
    kind: "camera",
    connection: "connected",
    batteryPercent: null,
    vendor: "Logitech",
    transport: "USB",
    protocol: "UVC",
    readOnly: true,
    updatedAtMs: Date.now(),
    illustration: null,
    battery: null,
    dpi: null,
    reportRate: null,
    onboard: null,
    headset: null,
    keyboard: null,
    camera: {
      controls: readFailed ? [] : CONTROLS,
      firmware: "1.0.37",
      firmwareRaw: "00012500",
      status: readFailed ? "readFailed" : null,
    },
  };
}
