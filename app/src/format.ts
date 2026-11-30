// SPDX-License-Identifier: AGPL-3.0-or-later
// How values are written on screen. Metric units; a units setting comes later.
import type { FlightRow } from "./api";

export const dash = "–";

export function duration(seconds: number | null | undefined): string {
  if (seconds == null) return dash;
  const s = Math.round(seconds);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const rest = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${rest}` : `${m}:${rest}`;
}

export function distance(metres: number | null | undefined): string {
  if (metres == null) return dash;
  return metres >= 1000 ? `${(metres / 1000).toFixed(2)} km` : `${Math.round(metres)} m`;
}

export function fixed(value: number | null | undefined, digits: number, unit: string): string {
  return value == null ? dash : `${value.toFixed(digits)} ${unit}`;
}

export function bytes(n: number | null | undefined): string {
  if (n == null) return dash;
  if (n >= 1 << 20) return `${(n / (1 << 20)).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} kB`;
}

/** Time into the flight, as m:ss. */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

const dayFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const timeFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/**
 * When a flight started, in the computer's time zone. A date that did not come from the log's
 * GPS time is the day only (unless the user gave a time) and is marked as estimated.
 */
export function startText(f: Pick<FlightRow, "start_utc" | "start_source">): { text: string; estimated: boolean } {
  if (!f.start_utc) return { text: "No date", estimated: false };
  const estimated = f.start_source !== "gps" && f.start_source !== null;
  if (estimated && f.start_utc.endsWith("00:00:00")) {
    // A bare day has no time zone to convert.
    const [y, m, d] = f.start_utc.slice(0, 10).split("-").map(Number);
    return { text: dayFormat.format(new Date(y, m - 1, d)), estimated };
  }
  return { text: timeFormat.format(new Date(f.start_utc.replace(" ", "T") + "Z")), estimated };
}
