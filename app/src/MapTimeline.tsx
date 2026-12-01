// SPDX-License-Identifier: AGPL-3.0-or-later
// A period picker for the map: a small histogram of flights over time with two handles.
// The step is a day, a week, a month or a year, whichever suits how far apart the flights are.
import { useMemo, useRef } from "react";

export type Step = "day" | "week" | "month" | "year";
export type Timeline = {
  step: Step;
  /** Start of each bucket, local time, oldest first; one extra entry marks the end of the last. */
  edges: Date[];
  /** Number of flights per bucket. */
  counts: number[];
};

const DAY = 86_400_000;

function floor(date: Date, step: Step): Date {
  const d = new Date(date.getFullYear(), date.getMonth(), date.getDate());
  if (step === "week") d.setDate(d.getDate() - ((d.getDay() + 6) % 7)); // weeks start on Monday
  if (step === "month") d.setDate(1);
  if (step === "year") d.setMonth(0, 1);
  return d;
}

function next(date: Date, step: Step): Date {
  const d = new Date(date);
  if (step === "day") d.setDate(d.getDate() + 1);
  else if (step === "week") d.setDate(d.getDate() + 7);
  else if (step === "month") d.setMonth(d.getMonth() + 1);
  else d.setFullYear(d.getFullYear() + 1);
  return d;
}

/** Buckets covering all `times`. `null` when there is nothing to choose between. */
export function buildTimeline(times: Date[]): Timeline | null {
  if (times.length < 2) return null;
  const min = Math.min(...times.map((t) => t.getTime()));
  const max = Math.max(...times.map((t) => t.getTime()));
  const days = (max - min) / DAY;
  const step: Step = days <= 45 ? "day" : days <= 400 ? "week" : days <= 2000 ? "month" : "year";
  const edges = [floor(new Date(min), step)];
  while (edges[edges.length - 1].getTime() <= max) edges.push(next(edges[edges.length - 1], step));
  if (edges.length < 3) return null; // a single bucket
  const counts = new Array(edges.length - 1).fill(0);
  times.forEach((t) => counts[bucketOf(edges, t)]++);
  return { step, edges, counts };
}

export function bucketOf(edges: Date[], time: Date): number {
  let i = edges.length - 2;
  while (i > 0 && time < edges[i]) i--;
  return i;
}

const dayText = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const dayYearText = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric" });
const monthText = new Intl.DateTimeFormat(undefined, { month: "short", year: "numeric" });

/** The chosen period in words, such as "Nov 16 – Nov 29, 2026" or "2024 – 2026". */
export function periodText(t: Timeline, from: number, to: number): string {
  const start = t.edges[from];
  const end = new Date(t.edges[to + 1].getTime() - DAY); // last day inside the period
  if (t.step === "year") {
    return from === to ? String(start.getFullYear()) : `${start.getFullYear()} – ${end.getFullYear()}`;
  }
  if (t.step === "month") {
    return from === to ? monthText.format(start) : `${monthText.format(start)} – ${monthText.format(end)}`;
  }
  if (start.getTime() === end.getTime()) return dayYearText.format(start);
  const sameYear = start.getFullYear() === end.getFullYear();
  return `${(sameYear ? dayText : dayYearText).format(start)} – ${dayYearText.format(end)}`;
}

const STEP_WORD: Record<Step, string> = { day: "day", week: "week", month: "month", year: "year" };

export default function MapTimeline(props: {
  timeline: Timeline;
  from: number;
  to: number;
  onChange: (from: number, to: number) => void;
}) {
  const { timeline, from, to, onChange } = props;
  const n = timeline.counts.length;
  const track = useRef<HTMLDivElement>(null);
  const dragging = useRef<"from" | "to" | null>(null);
  const tallest = useMemo(() => Math.max(1, ...timeline.counts), [timeline]);
  const whole = from === 0 && to === n - 1;

  const bucketAt = (clientX: number) => {
    const box = track.current!.getBoundingClientRect();
    return Math.max(0, Math.min(n - 1, Math.floor(((clientX - box.left) / box.width) * n)));
  };
  const move = (handle: "from" | "to", bucket: number) => {
    if (handle === "from") onChange(Math.min(bucket, to), to);
    else onChange(from, Math.max(bucket, from));
  };
  const handle = (which: "from" | "to") => {
    const value = which === "from" ? from : to;
    // The "from" handle sits on the left edge of its bucket, the "to" handle on the right edge.
    const position = ((which === "from" ? value : value + 1) / n) * 100;
    return (
      <div className={`handle ${which}`} style={{ left: `${position}%` }} role="slider" tabIndex={0}
        aria-label={which === "from" ? "Start of the period" : "End of the period"}
        aria-valuemin={0} aria-valuemax={n - 1} aria-valuenow={value}
        aria-valuetext={periodText(timeline, value, value)}
        onPointerDown={(e) => { e.stopPropagation(); e.currentTarget.setPointerCapture(e.pointerId); dragging.current = which; }}
        // Letting go of a handle is not a click on the bucket underneath.
        onClick={(e) => e.stopPropagation()}
        onPointerMove={(e) => {
          if (dragging.current !== which) return;
          // Aim at the bucket whose edge is nearest the pointer.
          const box = track.current!.getBoundingClientRect();
          const edge = Math.round(((e.clientX - box.left) / box.width) * n);
          move(which, Math.max(0, Math.min(n - 1, which === "from" ? edge : edge - 1)));
        }}
        onPointerUp={() => { dragging.current = null; }}
        onPointerCancel={() => { dragging.current = null; }}
        onKeyDown={(e) => {
          const delta = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
          if (delta) { e.preventDefault(); move(which, Math.max(0, Math.min(n - 1, value + delta))); }
          if (e.key === "Home") move(which, which === "from" ? 0 : from);
          if (e.key === "End") move(which, which === "from" ? to : n - 1);
        }} />
    );
  };

  return (
    <div className="timeline">
      <div className="timeline-track" ref={track} title={`Click a ${STEP_WORD[timeline.step]} to show only it; drag the handles to set a period`}
        onClick={(e) => { const b = bucketAt(e.clientX); onChange(b, b); }}
>
        {timeline.counts.map((count, i) => (
          <div key={i} className={`bar ${i >= from && i <= to ? "in" : ""}`}
            style={{ height: count === 0 ? 2 : `${18 + (82 * count) / tallest}%` }} />
        ))}
        <div className="timeline-window" style={{ left: `${(from / n) * 100}%`, width: `${((to - from + 1) / n) * 100}%` }} />
        {handle("from")}
        {handle("to")}
      </div>
      <div className="timeline-text">
        <span>{periodText(timeline, from, to)}</span>
        <span className="muted"> · by {STEP_WORD[timeline.step]}</span>
        {!whole && <button className="link" onClick={() => onChange(0, n - 1)}>All time</button>}
      </div>
    </div>
  );
}
