// SPDX-License-Identifier: AGPL-3.0-or-later
// The plots of the replay page: any logged series, several per plot, on one shared time axis
// that can be zoomed and panned.
//
// Data is asked for at the resolution of the screen: one bucket per pixel of plot width over
// the visible time range, each with its lowest and highest value. Zooming in asks again, so
// detail appears as far as the log has it, and a whole 30-minute flight costs no more to draw
// than ten seconds of it.
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type EventRow, type SeriesData, type SeriesInfo } from "./api";
import { clock } from "./format";

export type SeriesRef = { msg_type: string; field: string; instance: number | null };
/** `height` is set once the user has dragged the plot to a size; otherwise plots share the room. */
export type PlotSpec = { id: number; series: SeriesRef[]; height?: number };
type Saved = SeriesRef[] | { series: SeriesRef[]; height?: number };
const MIN_HEIGHT = 130;
type View = [number, number];

/** At most this many series share a plot: the palette has that many clearly distinct colours. */
const MAX_SERIES = 6;
const sig = (field: string): SeriesRef => ({ msg_type: "Signals", field, instance: null });

/** Ready-made stacks, built on the firmware-neutral signals so they fit any log. */
const PRESETS: { name: string; plots: SeriesRef[][] }[] = [
  { name: "Overview", plots: [[sig("alt_rel")], [sig("batt_v")], [sig("throttle")], [sig("roll"), sig("pitch")]] },
  { name: "Attitude", plots: [[sig("roll"), sig("pitch")], [sig("yaw")], [sig("rc_roll"), sig("rc_pitch"), sig("rc_yaw")]] },
  { name: "Battery", plots: [[sig("batt_v")], [sig("batt_a")], [sig("batt_mah")], [sig("throttle")]] },
  { name: "Motors", plots: [[sig("motor1"), sig("motor2"), sig("motor3"), sig("motor4")], [sig("throttle")], [sig("batt_v")]] },
  { name: "Vibration", plots: [[sig("vibe_x"), sig("vibe_y"), sig("vibe_z")], [sig("throttle")]] },
  { name: "Sticks", plots: [[sig("rc_roll"), sig("rc_pitch"), sig("rc_thr"), sig("rc_yaw")], [sig("roll"), sig("pitch")]] },
  { name: "Height and speed", plots: [[sig("alt_rel")], [sig("speed")], [sig("alt_msl")]] },
];

let nextId = 1;
const withIds = (plots: Saved[]): PlotSpec[] =>
  plots.map((p) => (Array.isArray(p) ? { id: nextId++, series: p } : { id: nextId++, series: p.series, height: p.height }));
const sameSeries = (a: SeriesRef, b: SeriesRef) =>
  a.msg_type === b.msg_type && a.field === b.field && a.instance === b.instance;
const keyOf = (s: SeriesRef) => `${s.msg_type}\u001f${s.field}\u001f${s.instance ?? ""}`;

function nameOf(s: SeriesRef): string {
  const instance = s.instance == null ? "" : `[${s.instance}]`;
  return s.msg_type === "Signals" ? s.field : `${s.msg_type}${instance}.${s.field}`;
}

/** A number with as many digits as the size of the range it is read in calls for. */
function tidy(value: number, range: number): string {
  if (!Number.isFinite(value)) return "–";
  const digits = range <= 0 ? 2 : Math.max(0, Math.min(5, 2 - Math.floor(Math.log10(range))));
  return value.toFixed(digits);
}

/** Time with as much precision as the visible range calls for. */
function timeText(seconds: number, range: number): string {
  if (range > 120) return clock(seconds);
  const s = Math.max(0, seconds);
  const digits = range > 10 ? 1 : range > 1 ? 2 : 3;
  return `${Math.floor(s / 60)}:${(s % 60).toFixed(digits).padStart(digits + 3, "0")}`;
}

type PlotProps = {
  flightId: string;
  spec: PlotSpec;
  index: SeriesInfo[];
  view: View;
  height: number;
  duration: number;
  now: number;
  hover: number | null;
  events: EventRow[];
  onHeight: (plotId: number, height: number | null) => void;
  onPlainWheel: () => void;
  onView: (view: View) => void;
  onHover: (t: number | null) => void;
  onSeek: (t: number) => void;
  onRemoveSeries: (plotId: number, series: SeriesRef) => void;
  onRemovePlot: (plotId: number) => void;
};

const Plot = memo(function Plot(props: PlotProps) {
  const { flightId, spec, view, height, duration, now, hover, events } = props;
  const frame = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(420);
  const [data, setData] = useState<Record<string, SeriesData>>({});
  const [failed, setFailed] = useState<Record<string, string>>({});
  const [left, top, bottom, right] = [46, 6, 16, 6];

  useEffect(() => {
    const el = frame.current;
    if (!el) return;
    const observer = new ResizeObserver(() => setWidth(Math.max(220, Math.round(el.clientWidth))));
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // Ask for what is visible, a moment after the view stops changing. What was drawn stays
  // until the new data is in, so zooming and panning do not flicker.
  const seriesKey = spec.series.map(keyOf).join("|");
  useEffect(() => {
    let current = true;
    const timer = window.setTimeout(() => {
      const buckets = Math.max(50, width - left - right);
      spec.series.forEach((s) => {
        api.series(flightId, { ...s, from_s: view[0], to_s: view[1], buckets })
          .then((d) => {
            if (!current) return;
            setData((old) => ({ ...old, [keyOf(s)]: d }));
            setFailed((old) => { const { [keyOf(s)]: _gone, ...rest } = old; return rest; });
          })
          .catch((err) => current && setFailed((old) => ({ ...old, [keyOf(s)]: String(err?.message ?? err) })));
      });
    }, 70);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [flightId, seriesKey, view[0], view[1], width]);

  const span = view[1] - view[0];
  const x = useCallback((t: number) => left + ((t - view[0]) / span) * (width - left - right), [view[0], span, width]);

  const drawn = useMemo(() => {
    let lo = Infinity;
    let hi = -Infinity;
    for (const s of spec.series) {
      const d = data[keyOf(s)];
      if (!d) continue;
      for (let i = 0; i < d.t_s.length; i++) {
        if (d.t_s[i] < view[0] || d.t_s[i] > view[1]) continue;
        lo = Math.min(lo, d.min[i]);
        hi = Math.max(hi, d.max[i]);
      }
    }
    if (!Number.isFinite(lo)) return null;
    if (hi - lo < 1e-9) [lo, hi] = [lo - 1, hi + 1];
    const pad = (hi - lo) * 0.08;
    [lo, hi] = [lo - pad, hi + pad];
    const y = (v: number) => top + (1 - (v - lo) / (hi - lo)) * (height - top - bottom);
    const paths = spec.series.map((s) => {
      const d = data[keyOf(s)];
      if (!d || d.t_s.length === 0) return null;
      // A gap in the log (more than a few buckets without samples) breaks the line.
      const gap = (span / Math.max(d.t_s.length, 1)) * 6;
      let line = "";
      let band = "";
      let run: number[] = [];
      const close = () => {
        if (run.length > 1 && run.some((i) => d.max[i] - d.min[i] > (hi - lo) * 0.004)) {
          band += `M${run.map((i) => `${x(d.t_s[i]).toFixed(1)} ${y(d.max[i]).toFixed(1)}`).join("L")}`;
          band += `L${[...run].reverse().map((i) => `${x(d.t_s[i]).toFixed(1)} ${y(d.min[i]).toFixed(1)}`).join("L")}Z`;
        }
        run = [];
      };
      for (let i = 0; i < d.t_s.length; i++) {
        const broken = i > 0 && d.t_s[i] - d.t_s[i - 1] > gap;
        if (broken) close();
        line += `${i === 0 || broken ? "M" : "L"}${x(d.t_s[i]).toFixed(1)} ${y((d.min[i] + d.max[i]) / 2).toFixed(1)}`;
        run.push(i);
      }
      close();
      return { line, band, single: d.t_s.length === 1 ? [x(d.t_s[0]), y(d.min[0])] : null };
    });
    return { lo, hi, y, paths };
  }, [data, seriesKey, view[0], view[1], width, height, x]);

  // Wheel zooms about the pointer; dragging pans; a press without movement jumps there.
  const svg = useRef<SVGSVGElement>(null);
  const drag = useRef<{ x: number; view: View; moved: boolean } | null>(null);
  const timeAt = (clientX: number) => {
    const box = svg.current!.getBoundingClientRect();
    return view[0] + ((clientX - box.left - left) / (box.width - left - right)) * span;
  };
  const latest = useRef({ view, duration, onView: props.onView, onPlainWheel: props.onPlainWheel });
  latest.current = { view, duration, onView: props.onView, onPlainWheel: props.onPlainWheel };
  useEffect(() => {
    const el = svg.current;
    if (!el) return;
    // Registered by hand: React's wheel listener cannot stop the page from scrolling.
    const wheel = (e: WheelEvent) => {
      const { view, duration, onView } = latest.current;
      const horizontal = Math.abs(e.deltaX) > Math.abs(e.deltaY);
      if (!horizontal && !e.ctrlKey && !e.metaKey && !e.shiftKey && !e.altKey) {
        // A plain wheel zooms only when there is no list to scroll past the plots.
        if (el.closest(".plot-stack")?.classList.contains("scrolls")) {
          latest.current.onPlainWheel();
          return;
        }
      }
      e.preventDefault();
      const box = el.getBoundingClientRect();
      const span = view[1] - view[0];
      if (horizontal) {
        const shift = (e.deltaX / (box.width - left - right)) * span;
        const from = Math.max(0, Math.min(duration - span, view[0] + shift));
        onView([from, from + span]);
        return;
      }
      const at = view[0] + ((e.clientX - box.left - left) / (box.width - left - right)) * span;
      const factor = Math.exp(e.deltaY * 0.0015);
      const next = Math.max(0.2, Math.min(duration, span * factor));
      let from = at - ((at - view[0]) / span) * next;
      from = Math.max(0, Math.min(duration - next, from));
      onView([from, from + next]);
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, []);

  const shown = hover ?? now;
  const readout = (s: SeriesRef): number | null => {
    const d = data[keyOf(s)];
    if (!d || d.t_s.length === 0) return null;
    // Nearest bucket to the time shown.
    let best = 0;
    let lo = 0;
    let hi = d.t_s.length - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (d.t_s[mid] < shown) lo = mid + 1;
      else hi = mid;
    }
    best = lo > 0 && Math.abs(d.t_s[lo - 1] - shown) < Math.abs(d.t_s[lo] - shown) ? lo - 1 : lo;
    if (Math.abs(d.t_s[best] - shown) > span / 20) return null;
    return (d.min[best] + d.max[best]) / 2;
  };
  const unitOf = (s: SeriesRef) =>
    props.index.find((m) => m.msg_type === s.msg_type)?.fields.find((f) => f.name === s.field)?.unit ?? "";
  const range = drawn ? drawn.hi - drawn.lo : 1;
  const inView = (t: number) => t >= view[0] && t <= view[1];
  // More grid lines as the plot gets taller.
  const steps = height >= 420 ? 6 : height >= 240 ? 4 : 2;
  const ticks = drawn
    ? Array.from({ length: steps + 1 }, (_, i) => drawn.lo + range * 0.08 + ((range * 0.84) / steps) * i)
    : [];
  const grip = useRef<{ y: number; height: number } | null>(null);

  return (
    <div className="plot big" ref={frame}>
      <div className="plot-legend">
        {spec.series.map((s, i) => {
          const value = readout(s);
          const unit = unitOf(s);
          return (
            <span key={keyOf(s)} className="legend-item" title={failed[keyOf(s)]}>
              <span className={`swatch s${i + 1}`} />
              <span className="legend-name">{nameOf(s)}</span>
              <span className="legend-value">
                {failed[keyOf(s)] ? "not in this log" : value == null ? "–" : `${tidy(value, range)}${unit ? ` ${unit}` : ""}`}
              </span>
              {spec.series.length > 1 && (
                <button className="legend-x" aria-label={`Remove ${nameOf(s)}`} title="Remove this series"
                  onClick={() => props.onRemoveSeries(spec.id, s)}>×</button>
              )}
            </span>
          );
        })}
        <span className="spacer" />
        <button className="legend-x" aria-label="Remove this plot" title="Remove this plot" onClick={() => props.onRemovePlot(spec.id)}>×</button>
      </div>
      <svg ref={svg} width={width} height={height} viewBox={`0 0 ${width} ${height}`}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { x: e.clientX, view, moved: false };
        }}
        onPointerMove={(e) => {
          const d = drag.current;
          if (!d) {
            const t = timeAt(e.clientX);
            props.onHover(inView(t) ? t : null);
            return;
          }
          const dx = e.clientX - d.x;
          if (Math.abs(dx) > 3) d.moved = true;
          if (!d.moved) return;
          const box = svg.current!.getBoundingClientRect();
          const width = d.view[1] - d.view[0];
          const from = Math.max(0, Math.min(duration - width, d.view[0] - (dx / (box.width - left - right)) * width));
          props.onView([from, from + width]);
        }}
        onPointerUp={(e) => {
          const d = drag.current;
          drag.current = null;
          if (d && !d.moved) {
            const t = timeAt(e.clientX);
            if (inView(t)) props.onSeek(t);
          }
        }}
        onPointerLeave={() => !drag.current && props.onHover(null)}
        onDoubleClick={() => props.onView([0, duration])}>
        <clipPath id={`clip-${spec.id}`}><rect x={left} y={0} width={width - left - right} height={height - bottom} /></clipPath>
        {drawn && ticks.map((v) => (
          <g key={v}>
            <line className="grid" x1={left} x2={width - right} y1={drawn.y(v)} y2={drawn.y(v)} />
            <text className="tick" x={left - 5} y={drawn.y(v) + 3.5} textAnchor="end">{tidy(v, range)}</text>
          </g>
        ))}
        <text className="tick" x={left} y={height - 3}>{timeText(view[0], span)}</text>
        <text className="tick" x={width - right} y={height - 3} textAnchor="end">{timeText(view[1], span)}</text>
        <g clipPath={`url(#clip-${spec.id})`}>
          {events.filter((e) => e.severity >= 2 && e.kind !== "message" && inView(e.t_s)).map((e) => (
            <line key={e.event_id} className="event-tick" x1={x(e.t_s)} x2={x(e.t_s)} y1={top} y2={height - bottom}>
              <title>{`${clock(e.t_s)}  ${e.text ?? e.kind}`}</title>
            </line>
          ))}
          {drawn?.paths.map((p, i) => p && (
            <g key={keyOf(spec.series[i])} className={`s${i + 1}`}>
              {p.band && <path className="band" d={p.band} />}
              <path className="line" d={p.line} />
              {p.single && <circle className="dot" cx={p.single[0]} cy={p.single[1]} r={3} />}
            </g>
          ))}
          {inView(now) && <line className="now" x1={x(now)} x2={x(now)} y1={top} y2={height - bottom} />}
          {hover != null && inView(hover) && <line className="cursor" x1={x(hover)} x2={x(hover)} y1={top} y2={height - bottom} />}
        </g>
        {!drawn && (
          <text className="tick" x={(width + left) / 2} y={height / 2} textAnchor="middle">
            {Object.keys(data).length + Object.keys(failed).length < spec.series.length ? "Loading…" : "Nothing logged here in this time range"}
          </text>
        )}
      </svg>
      <div className="plot-grip" role="separator" aria-orientation="horizontal"
        title="Drag to make this plot taller or shorter · double-click to share the room again"
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          grip.current = { y: e.clientY, height };
        }}
        onPointerMove={(e) => {
          const g = grip.current;
          if (g) props.onHeight(spec.id, Math.max(80, Math.min(2000, Math.round(g.height + e.clientY - g.y))));
        }}
        onPointerUp={() => (grip.current = null)}
        onDoubleClick={() => props.onHeight(spec.id, null)} />
    </div>
  );
});

/** Lets the user pick series from everything the flight logged. */
function Picker(props: {
  index: SeriesInfo[];
  plots: PlotSpec[];
  onAdd: (series: SeriesRef[], plotId: number | null) => void;
  onClose: () => void;
}) {
  const [filter, setFilter] = useState("");
  const [type, setType] = useState<string>(props.index[0]?.msg_type ?? "");
  const [instance, setInstance] = useState<number | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [target, setTarget] = useState<number | null>(null);
  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (m: SeriesInfo) =>
    words.every((w) => m.msg_type.toLowerCase().includes(w) || m.fields.some((f) => f.name.toLowerCase().includes(w)));
  const types = props.index.filter(matches);
  const current = props.index.find((m) => m.msg_type === type) ?? types[0];
  const fields = (current?.fields ?? []).filter((f) => f.numeric);
  const room = MAX_SERIES - (target == null ? 0 : props.plots.find((p) => p.id === target)?.series.length ?? 0);
  const choose = (name: string) => {
    setType(name);
    setPicked([]);
    const info = props.index.find((m) => m.msg_type === name);
    setInstance(info && info.instances.length > 0 ? info.instances[0] : null);
  };
  const toggle = (field: string) =>
    setPicked((p) => (p.includes(field) ? p.filter((f) => f !== field) : p.length < room ? [...p, field] : p));
  const add = () => {
    if (!current || picked.length === 0) return;
    props.onAdd(picked.map((field) => ({ msg_type: current.msg_type, field, instance: current.instances.length > 0 ? instance : null })), target);
    props.onClose();
  };
  return (
    <div className="picker" role="dialog" aria-label="Add series">
      <div className="picker-head">
        <input type="search" autoFocus placeholder="Find a message type or field" value={filter} onChange={(e) => setFilter(e.target.value)} />
        <button onClick={props.onClose} aria-label="Close">×</button>
      </div>
      <div className="picker-body">
        <ul className="picker-types">
          {types.map((m) => (
            <li key={m.msg_type}>
              <button className={m.msg_type === current?.msg_type ? "active" : ""} onClick={() => choose(m.msg_type)}>
                <span>{m.msg_type}</span>
                <span className="muted small">{m.rate_hz ? `${m.rate_hz >= 10 ? Math.round(m.rate_hz) : m.rate_hz.toFixed(1)} Hz` : `${m.rows}`}</span>
              </button>
            </li>
          ))}
          {types.length === 0 && <li className="muted small">Nothing matches.</li>}
        </ul>
        <div className="picker-fields">
          {current && current.instances.length > 1 && (
            <label className="check">Source
              <select value={instance ?? ""} onChange={(e) => setInstance(Number(e.target.value))}>
                {current.instances.map((n) => <option key={n} value={n}>{current.msg_type}[{n}]</option>)}
              </select>
            </label>
          )}
          {current?.msg_type === "Signals" && (
            <p className="muted small">The same signals for every autopilot, ten times a second. For full detail, pick the logged message types below it in the list.</p>
          )}
          {fields.map((f) => (
            <label key={f.name} className="check">
              <input type="checkbox" checked={picked.includes(f.name)} disabled={!picked.includes(f.name) && picked.length >= room}
                onChange={() => toggle(f.name)} />
              <span>{f.name}</span>
              {f.unit && <span className="muted small">{f.unit}</span>}
            </label>
          ))}
          {current && fields.length === 0 && <p className="muted small">This message type has only text, which cannot be plotted.</p>}
        </div>
      </div>
      <div className="picker-foot">
        <label className="check">Add to
          <select value={target ?? ""} onChange={(e) => { setTarget(e.target.value === "" ? null : Number(e.target.value)); setPicked([]); }}>
            <option value="">a new plot</option>
            {props.plots.filter((p) => p.series.length < MAX_SERIES).map((p) => (
              <option key={p.id} value={p.id}>{p.series.map(nameOf).join(", ").slice(0, 40)}</option>
            ))}
          </select>
        </label>
        <span className="muted small">{picked.length >= room ? `A plot holds up to ${MAX_SERIES} series.` : ""}</span>
        <span className="spacer" />
        <button className="primary" onClick={add} disabled={picked.length === 0}>
          Add {picked.length > 0 ? picked.length : ""} {picked.length === 1 ? "series" : "series"}
        </button>
      </div>
    </div>
  );
}

export default function PlotStack(props: {
  flightId: string;
  /** Plots are remembered per autopilot, since the message types differ between them. */
  autopilot: string;
  duration: number;
  now: number;
  events: EventRow[];
  /** Flight time the video covers, to offer zooming to it. */
  videoRange: [number, number] | null;
  onSeek: (t: number) => void;
}) {
  const { flightId, duration, now } = props;
  const storeKey = `zf.plots.${props.autopilot || "any"}`;
  const [plots, setPlots] = useState<PlotSpec[]>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(storeKey) ?? "null") as Saved[] | null;
      if (Array.isArray(saved) && saved.length > 0) return withIds(saved);
    } catch {
      // Fall through to the default.
    }
    return withIds(PRESETS[0].plots);
  });
  const [index, setIndex] = useState<SeriesInfo[]>([]);
  const [view, setView] = useState<View>([0, Math.max(duration, 1)]);
  const [hover, setHover] = useState<number | null>(null);
  const [follow, setFollow] = useState(true);
  const [picking, setPicking] = useState(false);

  useEffect(() => {
    api.seriesIndex(flightId).then(setIndex).catch(() => setIndex([]));
    setView([0, Math.max(duration, 1)]);
  }, [flightId, duration]);

  useEffect(() => {
    try {
      localStorage.setItem(storeKey, JSON.stringify(plots.map((p) => (p.height ? { series: p.series, height: p.height } : p.series))));
    } catch {
      // The plots then last until the page is left.
    }
  }, [plots, storeKey]);

  // Zoomed in and following: when the playback position moves out of the view (playing on, or
  // jumping to an event), the view goes with it. Only a change of position does this, so
  // zooming or panning away from it while paused is left alone.
  const span = view[1] - view[0];
  const zoomed = span < duration - 1e-6;
  const viewNow = useRef(view);
  viewNow.current = view;
  useEffect(() => {
    const [from, to] = viewNow.current;
    const width = to - from;
    if (!follow || width >= duration - 1e-6 || (now >= from && now <= to)) return;
    const start = Math.max(0, Math.min(duration - width, now - width * 0.1));
    setView([start, start + width]);
  }, [now, follow, duration]);

  const changeView = useCallback((next: View) => setView(next), []);
  const removeSeries = useCallback((plotId: number, series: SeriesRef) => {
    setPlots((all) => all.map((p) => (p.id === plotId ? { ...p, series: p.series.filter((s) => !sameSeries(s, series)) } : p)));
  }, []);
  const removePlot = useCallback((plotId: number) => setPlots((all) => all.filter((p) => p.id !== plotId)), []);
  const add = (series: SeriesRef[], plotId: number | null) =>
    setPlots((all) => {
      if (plotId == null) return [...all, { id: nextId++, series: series.slice(0, MAX_SERIES) }];
      return all.map((p) => {
        if (p.id !== plotId) return p;
        const fresh = series.filter((s) => !p.series.some((x) => sameSeries(x, s)));
        return { ...p, series: [...p.series, ...fresh].slice(0, MAX_SERIES) };
      });
    });
  const setHeight = useCallback((plotId: number, height: number | null) => {
    setPlots((all) => all.map((p) => (p.id === plotId ? { ...p, height: height ?? undefined } : p)));
  }, []);
  // Zoom in or out about the playback position when it is in view, else about the middle.
  const zoomBy = (factor: number) => {
    const at = now >= view[0] && now <= view[1] ? now : (view[0] + view[1]) / 2;
    const next = Math.max(0.2, Math.min(duration, span * factor));
    const from = Math.max(0, Math.min(duration - next, at - ((at - view[0]) / span) * next));
    setView([from, from + next]);
  };
  // Rolling the wheel over a plot while the plots scroll: say once how to zoom instead.
  const [wheelHint, setWheelHint] = useState(false);
  const hintTimer = useRef(0);
  const plainWheel = useCallback(() => {
    setWheelHint(true);
    window.clearTimeout(hintTimer.current);
    hintTimer.current = window.setTimeout(() => setWheelHint(false), 1600);
  }, []);
  useEffect(() => () => window.clearTimeout(hintTimer.current), []);
  const zoomTo = (from: number, to: number) => {
    const a = Math.max(0, Math.min(duration, from));
    const b = Math.max(a + 0.2, Math.min(duration, to));
    setView([a, b]);
  };

  // Plots share the height of the panel, so a single plot fills it; none gets smaller than
  // MIN_HEIGHT, and then the stack scrolls. Whether it scrolls decides what a plain mouse
  // wheel does over a plot.
  const stack = useRef<HTMLDivElement>(null);
  const [scrolls, setScrolls] = useState(false);
  const [room, setRoom] = useState(0);
  useEffect(() => {
    const el = stack.current;
    if (!el) return;
    const check = () => {
      setScrolls(el.scrollHeight > el.clientHeight + 4);
      setRoom(el.clientHeight);
    };
    check();
    const observer = new ResizeObserver(check);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  // Legend, grip and margins of a plot, beside its drawing.
  const AROUND = 48;
  const fixed = plots.filter((p) => p.height);
  const free = plots.length - fixed.length;
  const left = room - 12 - fixed.reduce((sum, p) => sum + p.height! + AROUND, 0);
  const shared = free > 0 ? Math.max(MIN_HEIGHT, Math.floor(left / free) - AROUND) : MIN_HEIGHT;
  useEffect(() => {
    const el = stack.current;
    if (el) setScrolls(el.scrollHeight > el.clientHeight + 4);
  }, [plots, shared]);

  return (
    <div className="plots-panel">
      <div className="plots-bar">
        <button onClick={() => setPicking(true)}>+ Add plot</button>
        <select value="" aria-label="Replace the plots with a ready-made set"
          onChange={(e) => { const preset = PRESETS.find((p) => p.name === e.target.value); if (preset) setPlots(withIds(preset.plots)); }}>
          <option value="">Presets…</option>
          {PRESETS.map((p) => <option key={p.name} value={p.name}>{p.name}</option>)}
        </select>
        <span className="spacer" />
        <span className="segmented" role="group" aria-label="Zoom">
          <button onClick={() => zoomTo(now - 15, now + 15)} title="Show 30 seconds around the playback position">30 s</button>
          <button onClick={() => zoomTo(now - 60, now + 60)} title="Show two minutes around the playback position">2 min</button>
          {props.videoRange && (
            <button onClick={() => zoomTo(props.videoRange![0], props.videoRange![1])} title="Show the part of the flight the video covers">Video</button>
          )}
          <button onClick={() => zoomBy(2)} disabled={!zoomed} aria-label="Zoom out" title="Zoom out">−</button>
          <button onClick={() => zoomBy(0.5)} aria-label="Zoom in" title="Zoom in">+</button>
          <button onClick={() => setView([0, duration])} className={zoomed ? "" : "active"} title="Show the whole flight (or double-click a plot)">All</button>
        </span>
        <label className="check small" title="When zoomed in, keep the playback position in view">
          <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} /> Follow
        </label>
      </div>
      <div className="muted small plots-hint">
        {scrolls ? <><kbd>Ctrl</kbd> + wheel zooms</> : "Wheel zooms"} · drag pans · click jumps there · double-click shows all
        {zoomed && <> · showing {timeText(view[0], span)} to {timeText(view[1], span)}</>}
      </div>
      <div className={`plot-stack ${scrolls ? "scrolls" : ""}`} ref={stack}>
        {plots.map((spec) => (
          <Plot key={spec.id} flightId={flightId} spec={spec} index={index} view={view} height={spec.height ?? shared}
            duration={duration} now={now} onHeight={setHeight} onPlainWheel={plainWheel}
            hover={hover} events={props.events} onView={changeView} onHover={setHover} onSeek={props.onSeek}
            onRemoveSeries={removeSeries} onRemovePlot={removePlot} />
        ))}
        {plots.length === 0 && <p className="muted center">No plots. Add one, or pick a preset.</p>}
      </div>
      {wheelHint && <div className="wheel-hint" role="status">Hold <kbd>Ctrl</kbd> and roll the wheel to zoom the plots</div>}
      {picking && <Picker index={index} plots={plots} onAdd={add} onClose={() => setPicking(false)} />}
    </div>
  );
}
