import { Faders } from "@phosphor-icons/react";
import { useEffect, useId, useRef, useState } from "react";
import { ReadOnlyNote } from "../../components/device/ReadOnlyNote";
import { SliderRow } from "../../components/device/SliderRow";
import type { MessageKey } from "../../i18n/en";
import { useT } from "../../i18n/useT";
import { cameraStatusKey } from "../../lib/camera";
import { cx } from "../../lib/cx";
import { resetCameraControls, setCameraControl, type CameraChange } from "../../lib/ipc";
import type { CameraControl, DeviceDetail } from "../../lib/types";
import { Button, Panel, Switch } from "../../ui";
import { CameraPreview } from "./CameraPreview";
import { useCameraWrite } from "./useCameraWrite";

const LABELS: Record<string, MessageKey> = {
  brightness: "camera.control.brightness",
  contrast: "camera.control.contrast",
  saturation: "camera.control.saturation",
  sharpness: "camera.control.sharpness",
  gain: "camera.control.gain",
  whiteBalanceTemperature: "camera.control.whiteBalanceTemperature",
  exposureTimeAbsolute: "camera.control.exposureTimeAbsolute",
  backlightCompensation: "camera.control.backlightCompensation",
  powerLineFrequency: "camera.control.powerLineFrequency",
  autoExposurePriority: "camera.control.autoExposurePriority",
};

/**
 * Camera view: the image controls the camera reports and its firmware version. A slider writes when it is released,
 * a switch when it is flipped. What the backend marks as not writable is only shown.
 */
export function CameraPanel({ detail, onDetail }: { detail: DeviceDetail; onDetail: (next: DeviceDetail) => void }) {
  const t = useT();
  const write = useCameraWrite(detail.id, onDetail);
  const camera = detail.camera;
  if (!camera) return null;
  const status = cameraStatusKey(camera.status);
  const resettable = camera.controls.some((c) => c.writable);

  return (
    <div className="flex flex-col gap-4">
      {detail.connection === "connected" ? <CameraPreview /> : null}
      {status ? <ReadOnlyNote icon="info" text={t(status)} /> : null}

      <div className={cx("flex flex-col gap-4", detail.connection !== "connected" && "opacity-60")}>
        {camera.controls.length > 0 ? (
          <Panel title={t("camera.title")} icon={<Faders size={18} weight="regular" aria-hidden="true" />}>
            <div className="flex flex-col gap-4 px-4 pt-2 pb-4">
              {camera.controls.map((control) => (
                <ControlRow
                  key={control.id}
                  control={control}
                  onWrite={(change) => write.run(() => setCameraControl(detail.id, control.id, change))}
                />
              ))}
              {resettable ? (
                <div>
                  <Button size="sm" disabled={write.pending} onClick={() => void write.run(() => resetCameraControls(detail.id))}>
                    {t("camera.reset")}
                  </Button>
                </div>
              ) : null}
              {write.error ? (
                <p role="alert" className="text-sm text-danger">
                  {write.error}
                </p>
              ) : null}
            </div>
          </Panel>
        ) : null}
        {camera.firmware ? (
          <p className="text-sm text-text-muted">
            {t("camera.firmware")} <span className="font-mono tabular-nums text-text">{camera.firmware}</span>
          </p>
        ) : null}
      </div>

      {detail.readOnly ? <ReadOnlyNote /> : null}
    </div>
  );
}

/** One control: a slider or a switch with the value, and the auto switch where the camera has an auto mode. */
function ControlRow({ control, onWrite }: { control: CameraControl; onWrite: (change: CameraChange) => Promise<void> }) {
  const t = useT();
  const nameId = useId();
  const autoId = useId();
  const [draft, setDraft] = useState<number | null>(null);
  // The value the user moved the slider to and has not sent yet. A release without a move sends nothing.
  const moved = useRef<number | null>(null);
  const lastManual = useRef<number | null>(null);
  // Writes of this control the camera has not answered yet.
  const pending = useRef(0);
  const labelKey = LABELS[control.id];
  const label = labelKey ? t(labelKey) : control.id;
  const auto = control.auto === true;
  const disabled = !control.writable;

  useEffect(() => {
    const { current, min, max } = control;
    if (control.auto === false && current !== null && current >= min && current <= max) lastManual.current = current;
  }, [control]);

  /** Writes a change; after the last answer the control shows what the camera reports again. */
  const write = (change: CameraChange) => {
    pending.current += 1;
    void onWrite(change).then(() => {
      pending.current -= 1;
      if (pending.current === 0 && moved.current === null) setDraft(null);
    });
  };

  const send = (value: number) => {
    setDraft(value);
    write({ value, unit: control.unit });
  };

  if (control.id === "backlightCompensation" && control.min === 0 && control.max === 1) {
    const value = draft ?? control.current;
    return (
      <div className="flex items-center gap-3 text-sm text-text-muted">
        <span id={nameId}>{label}</span>
        <span className="ml-auto font-mono tabular-nums text-text">{value === null ? "--" : formatValue(control, value, t)}</span>
        <Switch checked={value === 1} disabled={disabled} onChange={(on) => send(on ? 1 : 0)} labelledBy={nameId} />
      </div>
    );
  }

  // In auto the reported value can be outside the range (white balance 0, exposure -14): it is not shown.
  const reported = auto ? control.default : (control.current ?? control.default);
  const value = draft ?? Math.min(control.max, Math.max(control.min, reported));
  const unknown = draft === null && control.current === null;
  const display = auto ? t("camera.auto") : unknown ? "--" : formatValue(control, draft ?? reported, t);

  return (
    <div className="flex flex-col gap-1">
      <SliderRow
        label={label}
        value={value}
        min={control.min}
        max={control.max}
        step={control.step}
        display={display}
        disabled={disabled || auto}
        onChange={(next) => {
          moved.current = next;
          setDraft(next);
        }}
        onCommit={() => {
          const next = moved.current;
          moved.current = null;
          if (next === null) return;
          if (next === control.current && pending.current === 0) setDraft(null);
          else send(next);
        }}
      />
      {control.canAuto ? (
        <div className="flex items-center justify-end gap-2 text-xs text-text-muted">
          <span id={nameId} className="sr-only">
            {label}
          </span>
          <span id={autoId}>{t("camera.auto")}</span>
          <Switch
            checked={auto}
            disabled={disabled || (auto && !control.canManual)}
            onChange={(on) => {
              setDraft(null);
              if (on) write({ auto: true });
              else send(lastManual.current ?? control.default);
            }}
            labelledBy={`${nameId} ${autoId}`}
          />
        </div>
      ) : null}
    </div>
  );
}

function formatValue(control: CameraControl, value: number, t: ReturnType<typeof useT>): string {
  switch (control.id) {
    case "whiteBalanceTemperature":
      return `${value} K`;
    case "powerLineFrequency":
      if (value === 0) return t("camera.off");
      return value === 1 ? "50 Hz" : value === 2 ? "60 Hz" : String(value);
    case "backlightCompensation":
    case "autoExposurePriority":
      return value === 0 ? t("camera.off") : t("camera.on");
  }
  if (control.unit === "log2Seconds") return value < 0 ? `1/${2 ** -value} s` : `${2 ** value} s`;
  if (control.unit === "hundredMicroseconds") return `${value / 10} ms`;
  return String(value);
}
