import { useCallback, useEffect, useRef, useState } from "react";
import { useT } from "../../i18n/useT";
import { cameraErrorMessage, errorCode } from "../../lib/deviceErrors";
import { refreshDevice } from "../../lib/ipc";
import type { DeviceDetail } from "../../lib/types";

/**
 * Runs the camera writes of the card: tracks whether one is pending and the inline error text, hands the new detail to
 * the parent, and re-reads after a timeout (the state is unknown then). The backend runs writes one at a time.
 */
export function useCameraWrite(id: string, onDetail: (next: DeviceDetail) => void) {
  const t = useT();
  const [running, setRunning] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const run = useCallback(
    async (call: () => Promise<DeviceDetail>): Promise<void> => {
      setRunning((n) => n + 1);
      setError(null);
      try {
        const next = await call();
        if (alive.current) onDetail(next);
      } catch (e: unknown) {
        // "busy": a newer change took this one's place, and that one answers.
        if (!alive.current || errorCode(e) === "busy") return;
        const { key, vars } = cameraErrorMessage(e);
        setError(t(key, vars));
        if (errorCode(e) === "deviceError:timeout") {
          refreshDevice(id).then(
            (next) => {
              if (next && alive.current) onDetail(next);
            },
            () => {},
          );
        }
      } finally {
        if (alive.current) setRunning((n) => n - 1);
      }
    },
    [id, onDetail, t],
  );

  return { pending: running > 0, error, run };
}
