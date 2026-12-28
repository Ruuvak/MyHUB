import { useCallback, useEffect, useRef, useState } from "react";
import type { MessageKey } from "../../i18n/en";
import { useT } from "../../i18n/useT";
import { cameraMediaErrorKey, pickCamera } from "../../lib/camera";
import { onMainWindowHidden } from "../../lib/ipc";
import { useSettings } from "../../state/settings";
import { Button } from "../../ui";

/** Stops every track, so the camera and its light are released. */
function release(stream: MediaStream | null): void {
  stream?.getTracks().forEach((track) => track.stop());
}

/**
 * A stream of the Brio, or null when it cannot be told which camera that is. The first request opens the default camera:
 * the device labels are only readable once a stream was granted.
 */
async function openCamera(): Promise<MediaStream | null> {
  const first = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
  try {
    const picked = pickCamera(await navigator.mediaDevices.enumerateDevices());
    if (picked) {
      const track = first.getVideoTracks()[0];
      if (track && (track.getSettings().deviceId === picked.deviceId || track.label === picked.label)) return first;
    }
    release(first);
    if (!picked) return null;
    return await navigator.mediaDevices.getUserMedia({ video: { deviceId: { exact: picked.deviceId } }, audio: false });
  } catch (error) {
    release(first);
    throw error;
  }
}

/**
 * Live picture of the camera while its controls are being set. Only the button opens the camera. It is released on Stop,
 * on unmount (also a disconnect), when the main window hides to the tray and when the camera module is switched off.
 */
export function CameraPreview() {
  const t = useT();
  const { settings } = useSettings();
  const moduleOff = settings?.modules.camera === false;
  const [stream, setStream] = useState<MediaStream | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<MessageKey | null>(null);
  const video = useRef<HTMLVideoElement>(null);
  const current = useRef<MediaStream | null>(null);
  // Goes up with every start and stop: a camera that opens late for an old request is released.
  const request = useRef(0);

  const stop = useCallback(() => {
    request.current += 1;
    release(current.current);
    current.current = null;
    setStream(null);
    setStarting(false);
  }, []);

  useEffect(() => stop, [stop]);

  useEffect(() => {
    if (moduleOff) stop();
  }, [moduleOff, stop]);

  useEffect(() => {
    const unlisten = onMainWindowHidden(stop);
    return () => {
      unlisten.then(
        (off) => off(),
        () => {},
      );
    };
  }, [stop]);

  useEffect(() => {
    if (video.current) video.current.srcObject = stream;
  }, [stream]);

  const start = async () => {
    stop();
    setError(null);
    if (!navigator.mediaDevices?.getUserMedia) {
      setError("camera.preview.err.unsupported");
      return;
    }
    const mine = request.current;
    setStarting(true);
    try {
      const next = await openCamera();
      if (mine !== request.current) {
        release(next);
        return;
      }
      if (!next) {
        setError("camera.preview.err.notFound");
        return;
      }
      // Fires on unplug, not on our own stop().
      next.getVideoTracks().forEach((track) => track.addEventListener("ended", () => mine === request.current && stop()));
      current.current = next;
      setStream(next);
    } catch (e: unknown) {
      if (mine === request.current) setError(cameraMediaErrorKey(e));
    } finally {
      if (mine === request.current) setStarting(false);
    }
  };

  if (moduleOff) return null;
  return (
    <div className="flex flex-col items-start gap-2">
      {stream ? (
        <video
          ref={video}
          autoPlay
          muted
          playsInline
          aria-label={t("camera.preview.title")}
          className="aspect-video w-full rounded-panel border border-border bg-surface object-contain"
        />
      ) : null}
      <Button size="sm" disabled={starting} onClick={() => (stream ? stop() : void start())}>
        {t(stream ? "camera.preview.stop" : "camera.preview.start")}
      </Button>
      {error ? (
        <p role="alert" className="text-sm text-text-muted">
          {t(error)}
        </p>
      ) : null}
    </div>
  );
}
