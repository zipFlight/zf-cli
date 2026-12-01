// SPDX-License-Identifier: AGPL-3.0-or-later
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useLibraryFileUrl, type EventRow, type FlightRow } from "./api";
import { clock } from "./format";

/** The flight's ground track as a small drawing; north is up. */
export function TrackThumb(props: { points: [number, number][] | null; size?: number; wide?: boolean }) {
  const { points, size = 44 } = props;
  // The large drawing is twice as wide as it is high.
  const [width, height] = props.wide ? [size, size / 2] : [size, size];
  const path = useMemo(() => {
    if (!points || points.length < 2) return null;
    const lats = points.map((p) => p[0]);
    const lons = points.map((p) => p[1]);
    const [minLat, maxLat] = [Math.min(...lats), Math.max(...lats)];
    const [minLon, maxLon] = [Math.min(...lons), Math.max(...lons)];
    // A degree of longitude is shorter than one of latitude away from the equator.
    const squeeze = Math.cos(((minLat + maxLat) / 2) * (Math.PI / 180));
    const w = Math.max((maxLon - minLon) * squeeze, 1e-9);
    const h = Math.max(maxLat - minLat, 1e-9);
    const pad = props.wide ? 12 : 4;
    const scale = Math.min((width - 2 * pad) / w, (height - 2 * pad) / h);
    const x = (lon: number) => (width - w * scale) / 2 + (lon - minLon) * squeeze * scale;
    const y = (lat: number) => (height - h * scale) / 2 + (maxLat - lat) * scale;
    return {
      d: points.map((p, i) => `${i ? "L" : "M"}${x(p[1]).toFixed(1)} ${y(p[0]).toFixed(1)}`).join(" "),
      start: [x(points[0][1]), y(points[0][0])],
    };
  }, [points, width, height, props.wide]);
  if (!path) {
    return <div className="thumb empty" style={{ width, height }} title="No GPS track in this log" />;
  }
  return (
    <svg className="thumb" viewBox={`0 0 ${width} ${height}`} width={width} height={height} role="img"
      aria-label="Ground track, north up">
      <path d={path.d} />
      <circle cx={path.start[0]} cy={path.start[1]} r={2.5} />
    </svg>
  );
}

/**
 * Height over time, for a flight that has no GPS track. Drawn as a filled profile standing on a
 * baseline, in another colour and on another background than a track, so the two kinds of
 * thumbnail are not mistaken for each other.
 */
export function HeightThumb(props: { values: (number | null)[]; size?: number; wide?: boolean }) {
  const { values, size = 44 } = props;
  const [width, height] = props.wide ? [size, size / 2] : [size, size];
  const shape = useMemo(() => {
    const present = values.filter((v): v is number => v != null);
    if (present.length < 2) return null;
    const lo = Math.min(0, ...present);
    const hi = Math.max(lo + 0.5, ...present);
    const pad = props.wide ? 12 : 4;
    const base = height - pad;
    const x = (i: number) => pad + (i / (values.length - 1)) * (width - 2 * pad);
    const y = (v: number) => base - ((v - lo) / (hi - lo)) * (height - 2 * pad);
    let line = "";
    let area = "";
    let from: number | null = null;
    values.forEach((v, i) => {
      if (v != null) {
        line += `${from == null ? "M" : "L"}${x(i).toFixed(1)} ${y(v).toFixed(1)} `;
        if (from == null) {
          from = i;
          area += `M${x(i).toFixed(1)} ${base} `;
        }
        area += `L${x(i).toFixed(1)} ${y(v).toFixed(1)} `;
      }
      if (from != null && (v == null || i === values.length - 1)) {
        area += `L${x(v == null ? i - 1 : i).toFixed(1)} ${base} Z `;
        from = null;
      }
    });
    return { line, area, base, pad, hi };
  }, [values, width, height, props.wide]);
  if (!shape) return <div className="thumb empty" style={{ width, height }} title="No GPS track in this log" />;
  return (
    <svg className="thumb height" viewBox={`0 0 ${width} ${height}`} width={width} height={height} role="img"
      aria-label="Height over time; this flight has no GPS track">
      <title>Height over time (no GPS track)</title>
      <path className="fill" d={shape.area} />
      <path className="line" d={shape.line} />
      <line className="ground" x1={shape.pad} x2={width - shape.pad} y1={shape.base} y2={shape.base} />
      {props.wide && <text x={shape.pad} y={shape.pad + 6}>Height, no GPS</text>}
    </svg>
  );
}

/** The picture that stands for a flight: its track, else its height profile, else a blank. */
export function FlightThumb(props: {
  f: Pick<FlightRow, "track_preview" | "alt_preview" | "videos" | "video_thumb">;
  size?: number;
  wide?: boolean;
}) {
  const { f, ...rest } = props;
  const picture = useLibraryFileUrl(f.video_thumb);
  const [broken, setBroken] = useState<string | null>(null);
  // A flight with video shows a frame of it, marked as playable; that says "there is video
  // here" at a glance. Until the picture has loaded, and if it cannot be, the drawing stands in.
  if (picture && broken !== picture) {
    const size = rest.size ?? 44;
    const [width, height] = rest.wide ? [size, size / 2] : [size, size];
    const label = f.videos > 1 ? `${f.videos} videos attached` : "Video attached";
    return (
      <span className={`thumb video ${rest.wide ? "wide" : ""}`} style={rest.wide ? undefined : { width, height }} title={label}>
        <img src={picture} alt={label} width={width} height={height} onError={() => setBroken(picture)} />
        <span className="play-mark" aria-hidden>▶{f.videos > 1 ? ` ${f.videos}` : ""}</span>
      </span>
    );
  }
  if ((!f.track_preview || f.track_preview.length < 2) && f.alt_preview) return <HeightThumb values={f.alt_preview} {...rest} />;
  return <TrackThumb points={f.track_preview} {...rest} />;
}

/** Flags for what went wrong in a flight. Each has an icon and a word, not colour alone. */
export function Badges(props: {
  f: Pick<FlightRow, "failsafes" | "errors" | "crashes" | "markers">;
  /** Icon and count only, for table rows; the word is in the tooltip and for screen readers. */
  compact?: boolean;
}) {
  const { f, compact } = props;
  const badge = (n: number, tone: string, icon: string, word: string) => {
    if (n <= 0) return null;
    const label = n > 1 ? `${word} ×${n}` : word;
    return (
      <span className={`badge ${tone}`} title={compact ? label : undefined} aria-label={label}>
        {icon}{compact ? (n > 1 ? ` ${n}` : "") : ` ${label}`}
      </span>
    );
  };
  return (
    <span className="badges">
      {badge(f.crashes, "critical", "✖", "Crash")}
      {badge(f.failsafes, "warning", "▲", "Failsafe")}
      {badge(f.errors, "serious", "●", "Error")}
      {badge(f.markers, "", "⚑", "Marker")}
    </span>
  );
}

export function Stars({ value, onChange }: { value: number | null; onChange?: (rating: number) => void }) {
  const rating = value ?? 0;
  if (!onChange) {
    return rating > 0 ? <span className="stars" aria-label={`${rating} of 5`}>{"★".repeat(rating)}</span> : null;
  }
  return (
    <span className="stars editable">
      {[1, 2, 3, 4, 5].map((n) => (
        <button key={n} className={n <= rating ? "on" : ""} aria-label={`Rate ${n} of 5`}
          title={n === rating ? "Clear rating" : `Rate ${n} of 5`} onClick={() => onChange(n === rating ? 0 : n)}>
          ★
        </button>
      ))}
    </span>
  );
}

type PlotProps = {
  title: string;
  unit: string;
  digits: number;
  t: number[];
  values: (number | null)[];
  events: EventRow[];
  /** Time under the pointer, shared by the plots of one flight so their cursors line up. */
  cursor: number | null;
  onCursor: (t: number | null) => void;
  /** Playback position in seconds, drawn as a line of its own; clicking the plot moves it. */
  now?: number;
  onPick?: (t: number) => void;
};

/**
 * One signal over the whole flight. One series, so the title names it and there is no legend.
 * Serious events are ticks along the top; the pointer shows the value at its time.
 */
export function OverviewPlot({ title, unit, digits, t, values, events, cursor, onCursor, now, onPick }: PlotProps) {
  // Drawn at the panel's real width, so a wider panel shows more of the curve at the same
  // text size instead of a magnified picture.
  const frame = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(372);
  useEffect(() => {
    const el = frame.current;
    if (!el) return;
    const observer = new ResizeObserver(() => setWidth(Math.max(200, Math.round(el.clientWidth))));
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const [height, left, top, bottom] = [110, 38, 8, 16];
  const ref = useRef<SVGSVGElement>(null);
  const geometry = useMemo(() => {
    const present = values.filter((v): v is number => v != null);
    if (present.length < 2 || t.length < 2) return null;
    let [lo, hi] = [Math.min(...present), Math.max(...present)];
    if (hi - lo < 1e-9) [lo, hi] = [lo - 1, hi + 1];
    const pad = (hi - lo) * 0.08;
    [lo, hi] = [lo - pad, hi + pad];
    const tEnd = t[t.length - 1] + (t[1] - t[0]) / 2;
    const x = (s: number) => left + (s / tEnd) * (width - left - 4);
    const y = (v: number) => top + (1 - (v - lo) / (hi - lo)) * (height - top - bottom);
    // Break the line where the log has no value.
    let d = "";
    let pen = false;
    values.forEach((v, i) => {
      if (v == null) pen = false;
      else {
        d += `${pen ? "L" : "M"}${x(t[i]).toFixed(1)} ${y(v).toFixed(1)} `;
        pen = true;
      }
    });
    return { d, x, y, lo, hi, tEnd };
  }, [t, values, width]);

  if (!geometry) {
    return (
      <div className="plot" ref={frame}>
        <div className="plot-title">{title}</div>
        <div className="plot-empty">Not in this log</div>
      </div>
    );
  }
  const { d, x, y, lo, hi, tEnd } = geometry;
  // The readout follows the pointer; without one, the playback position.
  const shown = cursor ?? now ?? null;
  const index = shown == null ? -1 : Math.min(t.length - 1, Math.max(0, Math.round((shown / tEnd) * t.length - 0.5)));
  const timeAt = (e: React.PointerEvent | React.MouseEvent) => {
    const box = ref.current!.getBoundingClientRect();
    const s = (((e.clientX - box.left) / box.width) * width - left) / (width - left - 4);
    return s >= 0 && s <= 1 ? s * tEnd : null;
  };
  const at = index >= 0 ? values[index] : null;
  const move = (e: React.PointerEvent) => {
    const box = ref.current!.getBoundingClientRect();
    const s = (((e.clientX - box.left) / box.width) * width - left) / (width - left - 4);
    onCursor(s >= 0 && s <= 1 ? s * tEnd : null);
  };
  return (
    <div className="plot" ref={frame}>
      <div className="plot-title">
        {title}
        <span className="plot-readout">
          {index >= 0 ? `${clock(t[index])}  ${at == null ? "–" : `${at.toFixed(digits)} ${unit}`}` : unit}
        </span>
      </div>
      <svg ref={ref} width={width} height={height} viewBox={`0 0 ${width} ${height}`} onPointerMove={move}
        onPointerLeave={() => onCursor(null)} style={onPick ? { cursor: "pointer" } : undefined}
        onClick={(e) => { const at = timeAt(e); if (onPick && at != null) onPick(at); }}>
        {[hi - (hi - lo) * 0.08, lo + (hi - lo) * 0.08].map((v) => (
          <g key={v}>
            <line className="grid" x1={left} x2={width - 4} y1={y(v)} y2={y(v)} />
            <text className="tick" x={left - 5} y={y(v) + 3.5} textAnchor="end">{v.toFixed(digits)}</text>
          </g>
        ))}
        <text className="tick" x={left} y={height - 3}>0:00</text>
        <text className="tick" x={width - 4} y={height - 3} textAnchor="end">{clock(tEnd)}</text>
        {events.filter((e) => e.severity >= 2 && e.kind !== "message").map((e) => (
          <line key={e.event_id} className="event-tick" x1={x(e.t_s)} x2={x(e.t_s)} y1={top} y2={height - bottom}>
            <title>{`${clock(e.t_s)}  ${e.text ?? e.kind}`}</title>
          </line>
        ))}
        <path className="series" d={d} />
        {now != null && <line className="now" x1={x(Math.min(now, tEnd))} x2={x(Math.min(now, tEnd))} y1={top} y2={height - bottom} />}
        {cursor != null && index >= 0 && <line className="cursor" x1={x(t[index])} x2={x(t[index])} y1={top} y2={height - bottom} />}
        {index >= 0 && at != null && <circle className="cursor-dot" cx={x(t[index])} cy={y(at)} r={4} />}
      </svg>
    </div>
  );
}

/** Text that is edited in place and saved when the field is left or Enter is pressed. */
export function EditableText(props: {
  value: string | null;
  placeholder: string;
  multiline?: boolean;
  /** One paragraph that wraps and grows with its text; Enter saves. For long titles. */
  wrap?: boolean;
  className?: string;
  onSave: (value: string) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? props.value ?? "";
  const area = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = area.current;
    if (!props.wrap || !el) return;
    const fit = () => {
      el.style.height = "auto";
      el.style.height = `${el.scrollHeight + 2}px`;
    };
    fit();
    // The panel can be resized, which changes where the text wraps.
    const observer = new ResizeObserver(fit);
    observer.observe(el.parentElement ?? el);
    return () => observer.disconnect();
  }, [shown, props.wrap]);
  const commit = () => {
    if (draft !== null && draft.trim() !== (props.value ?? "")) props.onSave(draft);
    setDraft(null);
  };
  const common = {
    className: `editable ${props.className ?? ""}`,
    value: shown,
    placeholder: props.placeholder,
    onChange: (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => setDraft(e.target.value),
    onBlur: commit,
  };
  if (props.wrap) {
    return (
      <textarea ref={area} rows={1} {...common} onKeyDown={(e) => {
        if (e.key === "Enter") { e.preventDefault(); e.currentTarget.blur(); }
        if (e.key === "Escape") { setDraft(null); e.currentTarget.blur(); }
      }} />
    );
  }
  if (props.multiline) return <textarea rows={3} {...common} />;
  return (
    <input {...common} onKeyDown={(e) => {
      if (e.key === "Enter") e.currentTarget.blur();
      if (e.key === "Escape") { setDraft(null); e.currentTarget.blur(); }
    }} />
  );
}

/** A flight's tags as small labels. With `onPick`, each is a button (used to filter by it). */
export function Tags({ tags, onPick }: { tags: string[]; onPick?: (tag: string) => void }) {
  if (tags.length === 0) return null;
  return (
    <span className="tags">
      {tags.map((tag) =>
        onPick ? (
          <button key={tag} className="tag" title={`Show flights tagged "${tag}"`}
            onClick={(e) => { e.stopPropagation(); onPick(tag); }}>
            {tag}
          </button>
        ) : (
          <span key={tag} className="tag">{tag}</span>
        ),
      )}
    </span>
  );
}

/** Tags that can be removed and added. Enter or a comma adds; Backspace in the empty box removes the last. */
export function TagEditor(props: { tags: string[]; known: string[]; onChange: (tags: string[]) => void }) {
  const [draft, setDraft] = useState("");
  const add = (text: string) => {
    const typed = text.split(",").map((t) => t.trim().replace(/\s+/g, " ")).filter(Boolean);
    const fresh = typed.filter((t) => !props.tags.some((x) => x.toLowerCase() === t.toLowerCase()));
    if (fresh.length > 0) props.onChange([...props.tags, ...fresh]);
    setDraft("");
  };
  const unused = props.known.filter((k) => !props.tags.some((t) => t.toLowerCase() === k.toLowerCase()));
  return (
    <div className="tag-editor">
      {props.tags.map((tag) => (
        <span key={tag} className="tag">
          {tag}
          <button aria-label={`Remove tag ${tag}`} title="Remove" onClick={() => props.onChange(props.tags.filter((t) => t !== tag))}>×</button>
        </span>
      ))}
      <input value={draft} placeholder={props.tags.length ? "Add tag" : "Add tags, e.g. long range"} list="known-tags"
        aria-label="Add tag" size={Math.max(8, draft.length + 1)}
        onChange={(e) => (e.target.value.includes(",") ? add(e.target.value) : setDraft(e.target.value))}
        onBlur={() => draft.trim() && add(draft)}
        onKeyDown={(e) => {
          if (e.key === "Enter") { e.preventDefault(); add(draft); }
          if (e.key === "Backspace" && draft === "" && props.tags.length > 0) props.onChange(props.tags.slice(0, -1));
        }} />
      <datalist id="known-tags">{unused.map((k) => <option key={k} value={k} />)}</datalist>
    </div>
  );
}
