import { useState } from "react";

/** The part to keep, in seconds. `end: null` means up to the end of the video. */
export interface Part {
  start: number;
  end: number | null;
}

export const WHOLE: Part = { start: 0, end: null };
/** Shortest part that can be chosen, in seconds. */
const MIN_PART = 0.1;

const round = (sec: number) => Math.round(sec * 100) / 100;

/** 83.4 -> "1:23.40" */
function formatExact(sec: number) {
  const total = Math.round(sec * 100);
  const h = Math.floor(total / 360000);
  const m = Math.floor((total % 360000) / 6000);
  const s = ((total % 6000) / 100).toFixed(2).padStart(5, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** Accepts "83.4", "1:23,4" and "0:01:23". Null when it is not a time. */
function parseTime(text: string) {
  const parts = text.trim().replace(",", ".").split(":");
  if (parts.length > 3 || !parts.every((p, i) => (i === parts.length - 1 ? /^\d+(\.\d*)?$/ : /^\d+$/).test(p))) return null;
  return parts.reduce((sum, p) => sum * 60 + Number(p), 0);
}

function TimeInput(props: { label: string; value: number; disabled: boolean; onChange: (sec: number) => void }) {
  // Only holds what is being typed; otherwise the box shows the real value.
  const [text, setText] = useState<string | null>(null);
  function commit() {
    const sec = text == null ? null : parseTime(text);
    if (sec != null) props.onChange(sec);
    setText(null);
  }
  return (
    <input
      className="time-input"
      aria-label={props.label}
      value={text ?? formatExact(props.value)}
      disabled={props.disabled}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        if (e.key === "Escape") setText(null);
      }}
    />
  );
}

export function Trim(props: {
  duration: number;
  part: Part;
  disabled: boolean;
  /** Current position of the preview, or null when it cannot play. */
  position: (() => number) | null;
  /** `shown` is the moment the preview should jump to. */
  onChange: (part: Part, shown: number) => void;
}) {
  const { duration, part, disabled, position, onChange } = props;
  const start = part.start;
  const end = part.end ?? duration;
  const gap = Math.min(MIN_PART, duration);

  const change = (s: number, e: number, shown: number) =>
    onChange({ start: s, end: e >= duration ? null : e }, shown);
  function setStart(sec: number) {
    const s = Math.max(0, Math.min(round(sec), end - gap));
    change(s, end, s);
  }
  function setEnd(sec: number) {
    const e = Math.min(duration, Math.max(round(sec), start + gap));
    change(start, e, e);
  }
  // Marking a moment on the far side of the other mark begins a new choice.
  function startHere(sec: number) {
    if (sec < end - gap) return setStart(sec);
    const s = Math.max(0, Math.min(round(sec), duration - gap));
    change(s, duration, s);
  }
  function endHere(sec: number) {
    if (sec > start + gap) return setEnd(sec);
    const e = Math.max(round(sec), gap);
    change(0, e, e);
  }

  // The handles are 16px wide and stay inside the track.
  const at = (sec: number) => `calc(8px + (100% - 16px) * ${sec / duration})`;
  const slider = { type: "range", min: 0, max: duration, step: "any", disabled } as const;

  return (
    <div className="trim" role="group" aria-label="Kırpma">
      <div className="trim-track">
        <div className="trim-line" />
        <div className="trim-part" style={{ left: at(start), right: `calc(100% - ${at(end)})` }} />
        <input
          {...slider}
          aria-label="Başlangıç çubuğu"
          aria-valuetext={formatExact(start)}
          value={start}
          // Where both handles meet, the one that still has room stays on top.
          style={{ zIndex: start > duration / 2 ? 2 : 1 }}
          onChange={(e) => setStart(Number(e.target.value))}
        />
        <input
          {...slider}
          aria-label="Bitiş çubuğu"
          aria-valuetext={formatExact(end)}
          value={end}
          style={{ zIndex: start > duration / 2 ? 1 : 2 }}
          onChange={(e) => setEnd(Number(e.target.value))}
        />
      </div>
      <div className="trim-row">
        <div className="trim-side">
          <TimeInput label="Başlangıç" value={start} disabled={disabled} onChange={setStart} />
          <button
            disabled={disabled || !position}
            title="Videonun şu an durduğu yeri başlangıç yapar"
            onClick={() => position && startHere(position())}
          >
            Buradan başlat
          </button>
        </div>
        <div className="trim-side">
          <button
            disabled={disabled || !position}
            title="Videonun şu an durduğu yeri bitiş yapar"
            onClick={() => position && endHere(position())}
          >
            Burada bitir
          </button>
          <TimeInput label="Bitiş" value={end} disabled={disabled} onChange={setEnd} />
        </div>
      </div>
      <div className="trim-row muted">
        <span>
          Kalan parça: <strong>{formatExact(end - start)}</strong>
        </span>
        <button className="ghost" disabled={disabled || (start === 0 && part.end == null)} onClick={() => onChange(WHOLE, 0)}>
          Kırpmayı kaldır
        </button>
      </div>
    </div>
  );
}
