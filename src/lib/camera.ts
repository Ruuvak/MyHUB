import type { MessageKey } from "../i18n/en";
import type { CameraView } from "./types";

/** The line that explains a camera status; null when there is none. */
export function cameraStatusKey(status: CameraView["status"]): MessageKey | null {
  return status ? `camera.status.${status}` : null;
}

/**
 * The Brio among the video inputs: by USB ids, then by name. A single camera with another label is taken as it; with
 * several and no match it is unknown (null).
 */
export function pickCamera(devices: MediaDeviceInfo[]): MediaDeviceInfo | null {
  const cameras = devices.filter((d) => d.kind === "videoinput");
  const labelled = (part: string) => cameras.find((d) => d.label.toLowerCase().includes(part));
  return labelled("046d:0942") ?? labelled("brio 300") ?? (cameras.length === 1 ? (cameras[0] ?? null) : null);
}

/** The line for a failed getUserMedia or enumerateDevices. */
export function cameraMediaErrorKey(error: unknown): MessageKey {
  switch (error instanceof Error ? error.name : "") {
    case "NotAllowedError":
    case "SecurityError":
      return "camera.preview.err.denied";
    case "NotFoundError":
    case "OverconstrainedError":
      return "camera.preview.err.notFound";
    case "NotSupportedError":
    case "TypeError":
      return "camera.preview.err.unsupported";
    default:
      return "camera.preview.err.busy";
  }
}
