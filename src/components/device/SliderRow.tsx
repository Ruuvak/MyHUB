/** Label, range input and the value on the right. Shared by the keyboard editors and the camera card. */
export function SliderRow({
  label,
  value,
  min,
  max,
  step = 1,
  display,
  disabled,
  onChange,
  onCommit,
  strip,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  display: string;
  disabled: boolean;
  onChange: (value: number) => void;
  /** Called when the thumb or key is released, for writes that must not follow every change. */
  onCommit?: (value: number) => void;
  /** A CSS gradient shown as a thin strip under the slider (hue and saturation). */
  strip?: string;
}) {
  const commit = onCommit ? (input: HTMLInputElement) => onCommit(Number(input.value)) : undefined;
  return (
    <label className="flex flex-col gap-1 text-sm text-text-muted">
      <span className="flex items-center gap-3">
        <span className="shrink-0">{label}</span>
        <span className="ml-auto font-mono tabular-nums text-text">{display}</span>
      </span>
      <input
        type="range"
        aria-label={label}
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        onChange={(event) => onChange(Number(event.currentTarget.value))}
        onPointerUp={commit && ((event) => commit(event.currentTarget))}
        onKeyUp={commit && ((event) => commit(event.currentTarget))}
        className="h-5 w-full accent-accent disabled:opacity-50"
      />
      {strip ? <span aria-hidden="true" className="h-1.5 w-full rounded-pill border border-border" style={{ background: strip }} /> : null}
    </label>
  );
}
