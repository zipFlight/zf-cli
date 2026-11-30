// SPDX-License-Identifier: AGPL-3.0-or-later
// How values are written on screen, in the units chosen in Settings.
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

/** Which units values are shown in. Stored values are always SI. */
export type Units = "metric" | "metric_kmh" | "imperial";
export const UNIT_CHOICES: [Units, string][] = [
  ["metric", "Metric (m, m/s)"],
  ["metric_kmh", "Metric (m, km/h)"],
  ["imperial", "Imperial (ft, mph)"],
];
const UNITS_KEY = "zf.units";
let units: Units = (() => {
  try {
    const saved = localStorage.getItem(UNITS_KEY);
    return UNIT_CHOICES.some(([id]) => id === saved) ? (saved as Units) : "metric";
  } catch {
    return "metric";
  }
})();
export const currentUnits = () => units;
/** Changes the units. The caller re-renders the screens (the app keys them by this value). */
export function setUnits(next: Units): void {
  units = next;
  try {
    localStorage.setItem(UNITS_KEY, next);
  } catch {
    // The choice then lasts until the app is closed.
  }
}

const FEET = 3.28084;
/** A height or short length: value in the current unit, and that unit. */
export function lengthIn(metres: number): [number, string] {
  return units === "imperial" ? [metres * FEET, "ft"] : [metres, "m"];
}
export function speedIn(metresPerSecond: number): [number, string] {
  if (units === "imperial") return [metresPerSecond * 2.236936, "mph"];
  if (units === "metric_kmh") return [metresPerSecond * 3.6, "km/h"];
  return [metresPerSecond, "m/s"];
}

export function distance(metres: number | null | undefined): string {
  if (metres == null) return dash;
  if (units === "imperial") {
    const feet = metres * FEET;
    return feet >= 5280 / 2 ? `${(feet / 5280).toFixed(2)} mi` : `${Math.round(feet)} ft`;
  }
  return metres >= 1000 ? `${(metres / 1000).toFixed(2)} km` : `${Math.round(metres)} m`;
}

export function height(metres: number | null | undefined): string {
  if (metres == null) return dash;
  const [value, unit] = lengthIn(metres);
  return `${value.toFixed(unit === "ft" ? 0 : 1)} ${unit}`;
}

export function speed(metresPerSecond: number | null | undefined): string {
  if (metresPerSecond == null) return dash;
  const [value, unit] = speedIn(metresPerSecond);
  return `${value.toFixed(1)} ${unit}`;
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
