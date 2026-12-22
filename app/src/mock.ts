// SPDX-License-Identifier: AGPL-3.0-or-later
// Sample data for working on the screens in a browser, without the desktop shell.
// Never loaded inside the app.
import type { AnalysisRecord, EventRow, FlightDetail, FlightFilter, FlightRow, FlightSort, JobDone, Overview, VideoRow } from "./api";
import { SAMPLE_STAGES, sampleAnalysis, sampleSeries } from "./mockAnalysis";

function track(n: number, lat: number, lon: number, size: number, turns: number): [number, number][] {
  return Array.from({ length: n }, (_, i) => {
    const a = (i / (n - 1)) * Math.PI * 2 * turns;
    const r = size * (0.4 + (0.6 * i) / n);
    return [lat + r * Math.sin(a), lon + r * Math.cos(a) * 1.3];
  });
}

function row(p: Partial<FlightRow> & { flight_id: string }): FlightRow {
  return {
    title: null, vehicle_id: "v4c2f8da305a0", vehicle: "MatekH743", start_utc: null, start_source: null,
    duration_s: 0, armed_s: null, distance_m: null, max_alt_m: null, max_speed_ms: null,
    batt_used_mah: null, batt_min_v: null, failsafes: 0, errors: 0, crashes: 0, markers: 0,
    rating: null, location: null, track_preview: null, dir: `flights/2026/${p.flight_id}`, tags: [], alt_preview: null, videos: 0, video_thumb: null, ...p,
  };
}

const profile = (top: number, wobble: number) =>
  Array.from({ length: 64 }, (_, i) => {
    const x = i / 63;
    return Math.round(top * Math.min(1, x * 12, (1 - x) * 25) * (0.75 + 0.25 * Math.sin(x * wobble)) * 10) / 10;
  });

let flights: FlightRow[] = [
  row({ flight_id: "53fb9a00e3813afd", title: "00000083", alt_preview: profile(10.8, 31), start_utc: "2026-11-29 00:00:00", start_source: "path",
        duration_s: 1663, armed_s: 1650, max_alt_m: 10.8, batt_min_v: 6.09, failsafes: 1, errors: 1,
        rating: 4, location: "Field by the river", tags: ["endurance", "camera", "new battery"] }),
  row({ flight_id: "a37bb994d3438f88", title: "00000082", alt_preview: profile(8.2, 23), start_utc: "2026-11-29 00:00:00", start_source: "path",
        duration_s: 1680, armed_s: 1662, max_alt_m: 8.2, batt_min_v: 6.06, failsafes: 1, errors: 1, tags: ["endurance"] }),
  row({ flight_id: "13f6b4122494b9d7", title: "00000079", alt_preview: profile(24.3, 17), start_utc: "2026-11-28 00:00:00", start_source: "path",
        duration_s: 2093, armed_s: 1710, max_alt_m: 24.3, batt_min_v: 6.04, failsafes: 1, errors: 1 }),
  row({ flight_id: "bc2fdbba6ccfa48c", title: "Radio failsafe test", start_utc: "2026-11-21 11:36:55",
        start_source: "gps", duration_s: 361, armed_s: 11, distance_m: 22, max_alt_m: 6.0, max_speed_ms: 6.6,
        batt_min_v: 5.97, failsafes: 1, errors: 2, track_preview: track(40, 45.0, 7.0, 0.0001, 0.6) }),
  row({ flight_id: "e74dc70a38e4f583", title: "First long-range loop", start_utc: "2026-11-20 11:43:42",
        start_source: "gps", duration_s: 962, armed_s: 894, distance_m: 1218, max_alt_m: 15.6, max_speed_ms: 9.4,
        batt_min_v: 5.99, errors: 1, rating: 5, tags: ["long range"], track_preview: track(180, 45.0, 7.0, 0.002, 2.3) }),
  row({ flight_id: "95b2e8b06d1f09ac", title: "sample_px4_events", vehicle_id: "v7551f40f0700", vehicle: "PX4_SITL",
        start_utc: "2024-03-18 14:49:10", start_source: "gps", duration_s: 31, armed_s: 15, distance_m: 3,
        max_alt_m: 2.2, max_speed_ms: 0.1, batt_min_v: 15.76, dir: "flights/2024/95b2e8b06d1f09ac",
        track_preview: track(30, 47.3977, 8.5456, 0.00002, 1) }),
  row({ flight_id: "0f1e2d3c4b5a6978", title: "bench test", alt_preview: profile(0.3, 9), start_utc: null, duration_s: 74, max_alt_m: 0.3,
        batt_min_v: 7.9, dir: "flights/undated/0f1e2d3c4b5a6978" }),
];
// A season of flights over one field, to try the map with many overlapping tracks.
for (let i = 0; i < 24; i++) {
  const day = new Date(Date.UTC(2026, 3, 4 + i * 9 + (i % 3) * 2, 9 + (i % 5), 10));
  const stamp = day.toISOString().slice(0, 19).replace("T", " ");
  flights.push(row({
    flight_id: `5ea50${String(i).padStart(11, "0")}`, title: `Field session ${i + 1}`, start_utc: stamp, start_source: "gps",
    duration_s: 400 + i * 23, armed_s: 380 + i * 23, distance_m: 600 + i * 55, max_alt_m: 12 + (i % 7) * 3,
    max_speed_ms: 8 + (i % 4), batt_min_v: 6.4 - (i % 5) * 0.08,
    track_preview: track(90, 45.0004 + (i % 4) * 0.0002, 7.0003 - (i % 3) * 0.0003, 0.0006 + (i % 5) * 0.0002, 1.2 + (i % 6) * 0.45),
  }));
}
// Videos per flight. `sample.mp4` only plays when such a file is served next to the page.
const BASE = import.meta.env.BASE_URL;
const videos: Record<string, VideoRow[]> = {};
const sampleVideo = (flightId: string, n: number): VideoRow => ({
  file_id: `v${flightId}${n}`, flight_id: flightId, name: n === 0 ? "dvr.mp4" : `dvr-${n + 1}.mp4`, duration_s: 35, width: 1280, height: 720, fps: 30,
  codec: "h264", has_audio: false, offset_us: 0, drift_ppm: 0, sync_method: "none", proxy_path: `${BASE}sample.mp4`,
  thumb_path: null, original_in_library: true, sync_conf: null,
});

// The build for the website (`npm run build:demo`) starts with videos on two flights, as long
// as the flights themselves, so that its scenarios have something to play. The files are the
// website's, in `media/` beside the page.
if (import.meta.env.MODE === "demo") {
  for (const [flightId, file] of [["e74dc70a38e4f583", "loop.mp4"], ["bc2fdbba6ccfa48c", "failsafe.mp4"]]) {
    const row = flights.find((f) => f.flight_id === flightId);
    if (!row) continue;
    videos[flightId] = [{
      ...sampleVideo(flightId, 0), name: "onboard.mp4", duration_s: row.duration_s, width: 640, height: 360, fps: 12,
      sync_method: "metadata", proxy_path: `${BASE}media/${file}`,
    }];
    row.videos = 1;
  }
}

/** The same rule as the library's: videos nothing holds in place are glued to a neighbour. */
function layOut(list: VideoRow[]) {
  const fixed = (v: VideoRow) => v.sync_method !== "none" && v.sync_method !== "before";
  let end = 0;
  list.forEach((v, i) => {
    const length = v.duration_s * (1e6 + v.drift_ppm);
    const next = list[i + 1];
    if (!fixed(v)) v.offset_us = v.sync_method === "before" && next && fixed(next) && next.offset_us - length >= 0 ? next.offset_us - length : end;
    end = v.offset_us + length;
  });
}

type MockVehicle = {
  vehicle_id: string; name: string; kind: string | null; board: string | null; board_uid: string | null;
  frame: string | null; notes: string | null; components: unknown; photos?: string[];
};
/** A made-up picture: a coloured card with a number. */
const samplePhoto = (n: number) =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300"><rect width="400" height="300" fill="hsl(${(n * 67) % 360} 45% 45%)"/><text x="200" y="165" font-size="60" text-anchor="middle" fill="white" font-family="sans-serif">Photo ${n}</text></svg>`)}`;
let photoCount = 0;
let vehicleList: MockVehicle[] = [
  { vehicle_id: "v4c2f8da305a0", name: "MatekH743", kind: "copter", board: "MatekH743", board_uid: "0034002A 3033510B 31333638", frame: "QUAD/X", notes: null, components: null },
  { vehicle_id: "v7551f40f0700", name: "PX4_SITL", kind: "copter", board: "PX4_SITL", board_uid: null, frame: "Quadrotor", notes: null, components: null },
];
const flightsOf = (vehicleId: string) => flights.filter((f) => f.vehicle_id === vehicleId);
function vehicleDetail(vehicleId: string) {
  const v = vehicleList.find((x) => x.vehicle_id === vehicleId);
  if (!v) throw { code: "vehicle.missing", message: "This vehicle is no longer in the library." };
  const mine = flightsOf(vehicleId);
  const dated = mine.map((f) => f.start_utc).filter(Boolean).sort() as string[];
  return {
    ...v, photos: v.photos ?? [], flights: mine.length, flight_s: mine.reduce((s, f) => s + f.duration_s, 0),
    first_flight: dated[0] ?? null, last_flight: dated[dated.length - 1] ?? null, configs: mine.length >= 3 ? 3 : Math.min(1, mine.length),
  };
}
const sampleDiff = [
  { name: "ATC_RAT_PIT_P", before: 0.135, after: 0.118 },
  { name: "ATC_RAT_RLL_P", before: 0.135, after: 0.112 },
  { name: "BATT_CAPACITY", before: 5000, after: 6000 },
  { name: "INS_HNTCH_ENABLE", before: null, after: 1 },
  { name: "INS_HNTCH_FREQ", before: null, after: 180 },
  { name: "MOT_SPIN_MIN", before: 0.15, after: 0.12 },
  { name: "WPNAV_ACCEL_C", before: 0, after: null },
];
const sampleParts = {
  "Format version": 1,
  Components: {
    "Flight Controller": { Product: { Manufacturer: "Matek", Model: "H743-Mini", URL: "", Version: "V3" }, Firmware: { Type: "ArduCopter", Version: "4.7.0" }, Notes: "" },
    Frame: { Product: { Manufacturer: "", Model: "LR4", URL: "", Version: "" }, Specifications: { "TOW min Kg": 0.25, "TOW max Kg": 0.35 } },
    Battery: { Product: { Manufacturer: "", Model: "2S 21700", URL: "", Version: "" }, Specifications: { Chemistry: "LiIon", "Capacity mAh": 6000, "Number of cells": 2 } },
    ESC: { Product: { Manufacturer: "HAKRC", Model: "15A 4in1", URL: "", Version: "" }, "FC Connection": { Type: "Main Out", Protocol: "DShot300" } },
    Propellers: { Product: { Manufacturer: "GEMFAN", Model: "4024", URL: "", Version: "" }, Specifications: { "Diameter inches": 4 } },
    "GNSS Receiver": { Product: { Manufacturer: "", Model: "", URL: "", Version: "" }, Notes: "" },
  },
};

const notes: Record<string, string> = {
  "53fb9a00e3813afd": "New battery pack, camera on board, no GPS. Same half hour as the flight before.",
};

/** Which of the made-up configs a flight used: the first two by date, the last one, or the rest. */
function configOf(f: FlightRow): string {
  const mine = flights.filter((x) => x.vehicle_id === f.vehicle_id);
  if (f.vehicle_id !== "v4c2f8da305a0" || mine.length < 3) return `c-${f.vehicle_id}`;
  const order = [...mine].sort((a, b) => (a.start_utc ?? "z").localeCompare(b.start_utc ?? "z"));
  const at = order.indexOf(f);
  return at < 2 ? "c1" : at === order.length - 1 ? "c3" : "c2";
}

function matches(f: FlightRow, filter: FlightFilter): boolean {
  const words = (filter.text ?? "").toLowerCase().split(/\s+/).filter(Boolean);
  const hay = [f.title, f.location, f.vehicle, notes[f.flight_id], f.flight_id, ...f.tags].join(" ").toLowerCase();
  if (!(filter.tags ?? []).every((t) => f.tags.some((x) => x.toLowerCase() === t.toLowerCase()))) return false;
  if (!words.every((w) => hay.includes(w))) return false;
  if (filter.vehicle_id && f.vehicle_id !== filter.vehicle_id) return false;
  if (filter.config_id && configOf(f) !== filter.config_id) return false;
  const day = f.start_utc?.slice(0, 10);
  if (filter.date_from && (!day || day < filter.date_from)) return false;
  if (filter.date_to && (!day || day > filter.date_to)) return false;
  const flags = filter.flags ?? [];
  const has: Record<string, number> = { failsafe: f.failsafes, error: f.errors, crash: f.crashes, marker: f.markers };
  if (flags.length > 0 && !flags.some((flag) => has[flag] > 0)) return false;
  if (filter.min_rating && (f.rating ?? 0) < filter.min_rating) return false;
  if (filter.bbox) {
    const [west, south, east, north] = filter.bbox;
    if (!f.track_preview?.some(([lat, lon]) => lat >= south && lat <= north && lon >= west && lon <= east)) return false;
  }
  return true;
}

function sorted(rows: FlightRow[], sort: FlightSort): FlightRow[] {
  const key: Record<string, (f: FlightRow) => string | number | null> = {
    start: (f) => f.start_utc, title: (f) => f.title?.toLowerCase() ?? null, duration: (f) => f.duration_s,
    distance: (f) => f.distance_m, max_alt: (f) => f.max_alt_m, imported: (f) => f.flight_id,
  };
  const get = key[sort.by];
  return [...rows].sort((a, b) => {
    const [x, y] = [get(a), get(b)];
    if (x == null || y == null) return x == null ? (y == null ? 0 : 1) : -1;
    return (x < y ? -1 : x > y ? 1 : 0) * (sort.descending ? -1 : 1);
  });
}

function events(f: FlightRow): EventRow[] {
  const e = (t_s: number, kind: EventRow["kind"], severity: number, text: string, code: string | null = null) =>
    ({ event_id: Math.round(t_s * 10), t_us: t_s * 1e6, t_s, kind, severity, code, text, user_made: false });
  const end = f.duration_s;
  const list = [
    e(0, "message", 0, "ArduCopter V4.7.0 (1511f271)"),
    e(0, "message", 0, "MatekH743 001C003B 32335106 35363935"),
    e(0.1, "mode", 0, "AltHold", "mode.althold"),
  ];
  if (f.track_preview && end > 300) {
    list.push(e(end * 0.2, "mode", 0, "Loiter", "mode.loiter"));
    list.push(e(end * 0.45, "mode", 0, "Auto", "mode.auto"));
    list.push(e(end * 0.8, "mode", 0, "Loiter", "mode.loiter"));
    list.push(e(end * 0.9, "mode", 0, "RTL", "mode.rtl"));
  }
  if (f.failsafes > 0) {
    list.push(e(end - 11, "failsafe", 2, "Battery failsafe", "failsafe.battery"));
    list.push(e(end - 11, "error", 2, "Flight mode change failed: RTL", "mode.change_failed"));
    list.push(e(end - 11, "mode", 0, "Land", "mode.land"));
  }
  list.push(e(end, "disarm", 0, "Disarmed", "disarm"));
  return list;
}

function overview(f: FlightRow, signals: string[], buckets: number): Overview {
  const n = Math.min(buckets, 300);
  const t_s = Array.from({ length: n }, (_, i) => ((i + 0.5) / n) * f.duration_s);
  const shape: Record<string, (x: number) => number | null> = {
    alt_rel: (x) => (f.max_alt_m ?? 5) * Math.sin(Math.PI * Math.min(1, x * 1.02)) ** 0.5 * (0.7 + 0.3 * Math.sin(x * 40)),
    batt_v: (x) => 8.2 - 2.0 * x ** 1.4 - 0.05 * Math.sin(x * 90),
    throttle: (x) => 0.22 + 0.11 * x + 0.02 * Math.sin(x * 70),
    speed: (x) => (f.track_preview ? (f.max_speed_ms ?? 5) * Math.abs(Math.sin(x * 9)) : null),
  };
  return { t_s, signals: Object.fromEntries(signals.filter((s) => s in shape).map((s) => [s, t_s.map((_, i) => shape[s](i / n))])) };
}

/** Analyses made in this session, newest first, by flight. */
const analyses: Record<string, AnalysisRecord[]> = {};
/** How long one round of the made-up analysis takes; the landing page's tour shortens it. */
const analysisStepMs = 900;

const listeners: Record<string, ((payload: unknown) => void)[]> = {};
const emit = (name: string, payload: unknown) => (listeners[name] ?? []).forEach((h) => h(payload));

export function mockListen(name: string, handler: (payload: unknown) => void): () => void {
  (listeners[name] ??= []).push(handler);
  return () => { listeners[name] = listeners[name].filter((h) => h !== handler); };
}

let library: string | null = "/home/you/ZipFlight";

export async function mockCall(command: string, args: Record<string, unknown>): Promise<unknown> {
  await new Promise((r) => setTimeout(r, 60));
  const find = () => {
    const f = flights.find((x) => x.flight_id === args.flightId);
    if (!f) throw { code: "flight.missing", message: "This flight is no longer in the library." };
    return f;
  };
  const detail = (f: FlightRow): FlightDetail => ({
    ...f, notes: notes[f.flight_id] ?? null, firmware: f.vehicle === "PX4_SITL" ? "PX4 v1.15.0-dev (cb09dde6)" : "ArduCopter V4.7.0 (1511f271)",
    autopilot: f.vehicle === "PX4_SITL" ? "px4" : "ardupilot", config_id: "c23d36d0c7cd1bf44", first_t_us: 0,
    last_t_us: f.duration_s * 1e6, messages: Math.round(f.duration_s * 470), skipped_bytes: 0, imported_at: "2026-11-30 19:10:02",
    files: [{ role: "log", name: `${f.title}.BIN`, orig_path: `/home/you/logs/${f.title}.BIN`, bytes: Math.round(f.duration_s * 18900), linked: false }],
    series: ["ATT", "BARO", "BAT", "CTUN", "IMU", "RCIN", "RCOU", "VIBE"].map((m) => ({ msg_type: m, rows: Math.round(f.duration_s * 10), rate_hz: 10, fields: 9 })),
    video_list: videos[f.flight_id] ?? [],
  });
  const allVideos = () => Object.values(videos).flat();
  switch (command) {
    case "app_info":
      return { name: "ZipFlight", version: "0.1.0", license: "AGPL-3.0-or-later", library_path: library, default_library_path: "/home/you/ZipFlight" };
    case "library_info":
    case "library_open":
      if (command === "library_open") library = String(args.path);
      return library && { root: library, schema_version: 2, flights: flights.length, vehicles: 2, total_duration_s: flights.reduce((s, f) => s + f.duration_s, 0) };
    case "flights_list":
      return sorted(flights.filter((f) => matches(f, (args.filter ?? {}) as FlightFilter)), (args.sort ?? { by: "start", descending: true }) as FlightSort);
    case "vehicles_list":
      return vehicleList.map((v) => ({ vehicle_id: v.vehicle_id, name: v.name, kind: v.kind, board: v.board, frame: v.frame, flights: flightsOf(v.vehicle_id).length, photo: v.photos?.[0] ?? null }));
    case "vehicle_photos_add": {
      const v = vehicleList.find((x) => x.vehicle_id === args.vehicleId)!;
      v.photos = [...(v.photos ?? []), ...(args.paths as string[]).flatMap(() => [samplePhoto(++photoCount), samplePhoto(++photoCount)])];
      return vehicleDetail(v.vehicle_id);
    }
    case "vehicle_photo_remove": {
      const v = vehicleList.find((x) => x.vehicle_id === args.vehicleId)!;
      v.photos = (v.photos ?? []).filter((p) => p !== args.photo);
      return vehicleDetail(v.vehicle_id);
    }
    case "vehicle_photo_cover": {
      const v = vehicleList.find((x) => x.vehicle_id === args.vehicleId)!;
      v.photos = [String(args.photo), ...(v.photos ?? []).filter((p) => p !== args.photo)];
      return vehicleDetail(v.vehicle_id);
    }
    case "vehicle_get":
      return vehicleDetail(String(args.vehicleId));
    case "vehicle_update": {
      const v = vehicleList.find((x) => x.vehicle_id === args.vehicleId)!;
      const patch = args.patch as Record<string, string | undefined>;
      if (patch.name !== undefined && !patch.name.trim()) throw { code: "store.invalid", message: "a vehicle needs a name" };
      for (const key of ["name", "kind", "frame", "notes"] as const) if (patch[key] !== undefined) v[key] = patch[key]!.trim() || null as never;
      flights.forEach((f) => { if (f.vehicle_id === v.vehicle_id) f.vehicle = v.name; });
      return vehicleDetail(v.vehicle_id);
    }
    case "vehicle_create": {
      const id = `vnew${vehicleList.length}`;
      vehicleList.push({ vehicle_id: id, name: String(args.name).trim(), kind: null, board: null, board_uid: null, frame: null, notes: null, components: null });
      return id;
    }
    case "vehicle_merge": {
      const into = vehicleList.find((x) => x.vehicle_id === args.into)!;
      flights.forEach((f) => { if (f.vehicle_id === args.from) { f.vehicle_id = into.vehicle_id; f.vehicle = into.name; } });
      vehicleList = vehicleList.filter((x) => x.vehicle_id !== args.from);
      return vehicleDetail(into.vehicle_id);
    }
    case "vehicle_delete":
      if (flightsOf(String(args.vehicleId)).length > 0) throw { code: "store.invalid", message: "this vehicle has flights; move them to another vehicle or merge it first" };
      vehicleList = vehicleList.filter((x) => x.vehicle_id !== args.vehicleId);
      return null;
    case "vehicle_components": {
      const v = vehicleList.find((x) => x.vehicle_id === args.vehicleId)!;
      v.components = args.path ? sampleParts : null;
      return vehicleDetail(v.vehicle_id);
    }
    case "vehicle_configs": {
      const mine = flightsOf(String(args.vehicleId));
      if (mine.length === 0) return [];
      const dated = mine.map((f) => f.start_utc).filter(Boolean).sort() as string[];
      if (args.vehicleId !== "v4c2f8da305a0" || mine.length < 3) {
        return [{ config_id: `c-${args.vehicleId}`, firmware: "PX4 v1.15.0", autopilot: "px4", flights: mine.length, first_used: dated[0] ?? null, last_used: dated[dated.length - 1] ?? null, params: 812, changed: null }];
      }
      const cut = [dated[0], dated[Math.floor(dated.length / 3)], dated[Math.floor((2 * dated.length) / 3)], dated[dated.length - 1]];
      return [
        { config_id: "c1", firmware: "ArduCopter V4.6.3", autopilot: "ardupilot", flights: 2, first_used: cut[0], last_used: cut[1], params: 1284, changed: null },
        { config_id: "c2", firmware: "ArduCopter V4.7.0", autopilot: "ardupilot", flights: mine.length - 3, first_used: cut[1], last_used: cut[2], params: 1297, changed: sampleDiff.length },
        { config_id: "c3", firmware: "ArduCopter V4.7.0", autopilot: "ardupilot", flights: 1, first_used: cut[3], last_used: cut[3], params: 1297, changed: 2 },
      ];
    }
    case "config_diff":
      if (args.before === args.after) return [];
      return args.before === "c2" && args.after === "c3" ? sampleDiff.slice(0, 2) : sampleDiff;
    case "config_params":
      return ["ANGLE_MAX", "ATC_ANG_PIT_P", "ATC_ANG_RLL_P", "ATC_RAT_PIT_D", "ATC_RAT_PIT_P", "ATC_RAT_RLL_D", "ATC_RAT_RLL_P", "BATT_AMP_PERVLT", "BATT_CAPACITY", "BATT_LOW_VOLT", "FRAME_CLASS", "FRAME_TYPE", "INS_GYRO_FILTER", "MOT_SPIN_ARM", "MOT_SPIN_MIN", "PILOT_SPEED_UP", "RTL_ALT", "WPNAV_SPEED"]
        .map((name, i) => ({ name, value: [3000, 4.5, 4.5, 0.0036, 0.135, 0.0036, 0.135, 40, 6000, 6.6, 1, 1, 40, 0.1, 0.15, 250, 1500, 800][i] }));
    case "config_export":
      return null;
    case "tags_list": {
      const counts = new Map<string, number>();
      flights.forEach((f) => f.tags.forEach((t) => counts.set(t, (counts.get(t) ?? 0) + 1)));
      return [...counts].map(([tag, n]) => ({ tag, flights: n })).sort((a, b) => b.flights - a.flights);
    }
    case "flight_get":
      return detail(find());
    case "events_list":
      return events(find()).filter((e) => e.severity >= Number(args.minSeverity ?? 0));
    case "flight_update": {
      const f = find();
      const patch = args.patch as { title?: string; notes?: string; location?: string; rating?: number; tags?: string[]; vehicle_id?: string };
      const to = vehicleList.find((v) => v.vehicle_id === patch.vehicle_id);
      if (to) { f.vehicle_id = to.vehicle_id; f.vehicle = to.name; }
      if (patch.tags !== undefined) f.tags = [...patch.tags].sort((a, b) => a.localeCompare(b));
      if (patch.title !== undefined) f.title = patch.title.trim() || null;
      if (patch.location !== undefined) f.location = patch.location.trim() || null;
      if (patch.rating !== undefined) f.rating = patch.rating || null;
      if (patch.notes !== undefined) notes[f.flight_id] = patch.notes.trim();
      return detail(f);
    }
    case "flight_delete":
      flights = flights.filter((f) => f.flight_id !== args.flightId);
      emit("library://changed", null);
      return null;
    case "flight_overview":
      return overview(find(), args.signals as string[], Number(args.buckets));
    case "video_attach": {
      const flightId = String(args.flightId);
      for (let i = 0; i <= 10; i++) {
        setTimeout(() => {
          emit("video://progress", { job_id: 2, flight_id: flightId, done: 0, total: 1, current: "/sample/dvr.mp4", fraction: i / 10, stage: args.findPlace && i > 7 ? "compare" : "copy" });
          if (i === 10) {
            const v = sampleVideo(flightId, (videos[flightId] ?? []).length);
            (videos[flightId] ??= []).push(v);
            layOut(videos[flightId]);
            const row = flights.find((f) => f.flight_id === flightId);
            if (row) { row.videos = videos[flightId].length; row.video_thumb = `${BASE}sample-thumb.jpg`; }
            emit("video://done", { job_id: 2, flight_id: flightId, attached: [v], failed: [], cancelled: false });
          }
        }, 150 * (i + 1));
      }
      return 2;
    }
    case "video_set_offset": {
      const v = allVideos().find((x) => x.file_id === args.fileId);
      if (!v) throw { code: "store.invalid", message: "This video is no longer in the library." };
      v.offset_us = Number(args.offsetUs);
      v.sync_method = "manual";
      v.sync_conf = null;
      if (args.driftPpm != null) v.drift_ppm = Number(args.driftPpm);
      layOut(videos[v.flight_id]);
      return v;
    }
    case "flight_analysis": {
      const stored = analyses[String(args.flightId)] ?? [];
      const record = (args.id ? stored.find((r) => r.id === args.id) : stored[0]) ?? null;
      return { ids: stored.map((r) => r.id), record, running: null };
    }
    case "analysis_check":
      return {
        project: "/home/you/zipflight/analysis", project_from: "source",
        aislang: "/home/you/.cargo/bin/aislang", aislang_from: "found",
        checks: [
          { id: "agents", title: "Agents", ok: true, detail: "9 agents in /home/you/zipflight/analysis" },
          { id: "aislang", title: "aislang program", ok: true, detail: "aislang 0.5.0 at /home/you/.cargo/bin/aislang" },
          { id: "proxy", title: "Model proxy", ok: true, detail: "LiteLLM answers at http://localhost:4000" },
          { id: "image", title: "Telemetry server", ok: true, detail: "zipflight.local/zf-mcp:local is built" },
          ...(args.flightId ? [{ id: "library", title: "Flight library", ok: true, detail: "Docker can read the library" }] : []),
        ],
        problems: [],
      };
    case "analysis_set_aislang":
      return "aislang 0.5.0";
    case "analysis_set_project":
      return String(args.path ?? "/home/you/zipflight/analysis");
    case "analysis_series":
      return sampleSeries(String(args.metric), Number(args.startS), Number(args.endS), find().duration_s);
    case "flight_analyze": {
      // The specialists finish three at a time, then the Analyzer; all of it made up.
      const f = find();
      const job = 6;
      const stages = SAMPLE_STAGES.map((s) => ({ ...s, state: "waiting", note: null as string | null }));
      const tell = () => emit("analysis://progress", { job_id: job, flight_id: f.flight_id, stages: stages.map((s) => ({ ...s })) });
      const step = analysisStepMs;
      stages.forEach((s, i) => {
        const last = i === stages.length - 1;
        const begin = last ? step * 4.2 : step * (Math.floor(i / 3) + 0.1);
        const end = last ? step * 6 : step * (Math.floor(i / 3) + 0.7 + (i % 3) * 0.15);
        setTimeout(() => { s.state = "running"; s.note = last ? "weighing the eight reports" : "reading the digest"; tell(); }, begin);
        setTimeout(() => { s.state = "done"; s.note = null; tell(); }, end);
      });
      setTimeout(() => {
        const now = new Date();
        const pad = (n: number) => String(n).padStart(2, "0");
        const day = `${now.getUTCFullYear()}-${pad(now.getUTCMonth() + 1)}-${pad(now.getUTCDate())}`;
        const time = `${pad(now.getUTCHours())}:${pad(now.getUTCMinutes())}:${pad(now.getUTCSeconds())}`;
        const record = sampleAnalysis(f.flight_id, f.duration_s, `${day.replaceAll("-", "")}T${time.replaceAll(":", "")}Z`, `${day} ${time}`);
        (analyses[f.flight_id] ??= []).unshift(record);
        emit("analysis://done", { job_id: job, flight_id: f.flight_id, record, cancelled: false, error: null });
      }, step * 6.2);
      setTimeout(tell, 0);
      return job;
    }
    case "flight_export_mcap": {
      for (let i = 0; i <= 10; i++) {
        setTimeout(() => {
          emit("mcap://progress", { job_id: 5, flight_id: args.flightId, fraction: i / 10 });
          if (i === 10) emit("mcap://done", { job_id: 5, flight_id: args.flightId, exported: { path: args.path, bytes: 50.7e6, messages: 524036, channels: 73, attachments: 2, video_frames: 0 }, cancelled: false, error: null });
        }, 150 * (i + 1));
      }
      return 5;
    }
    case "video_export": {
      (window as unknown as { zfLastExport?: unknown }).zfLastExport = args.options;
      const own = allVideos().find((x) => x.file_id === args.fileId);
      const length = args.wholeFlight && own
        ? videos[own.flight_id].reduce((sum, v) => sum + v.duration_s, 0)
        : Number((args.options as { to_s?: number }).to_s ?? 35) - Number((args.options as { from_s?: number }).from_s ?? 0);
      for (let i = 0; i <= 20; i++) {
        setTimeout(() => {
          emit("export://progress", { job_id: 4, file_id: args.fileId, fraction: i / 20 });
          if (i === 20) emit("export://done", { job_id: 4, file_id: args.fileId, exported: { path: args.path, duration_s: length, width: 1920, height: 1080, frames: Math.round(length * 30), encoder: (args.options as { hardware?: boolean }).hardware ? "nvenc" : "software" }, cancelled: false, error: null });
        }, 120 * (i + 1));
      }
      return 4;
    }
    case "video_sync": {
      const v = allVideos().find((x) => x.file_id === args.fileId);
      if (!v) throw { code: "store.invalid", message: "This video is no longer in the library." };
      if (args.method === "audio" && !v.has_audio) throw { code: "store.invalid", message: "this video has no sound" };
      // Made up: a second search of the same video comes back unsure, to show that case too.
      const sure = v.sync_method !== "motion";
      for (let i = 0; i <= 10; i++) {
        setTimeout(() => {
          emit("sync://progress", { job_id: 3, file_id: v.file_id, fraction: i / 10 });
          if (i < 10) return;
          const found = { file_id: v.file_id, method: "motion", offset_us: sure ? 95.3e6 : 301.7e6, confidence: sure ? 0.82 : 0.23, score: sure ? 0.74 : 0.31 };
          if (sure) {
            v.offset_us = found.offset_us;
            v.sync_method = "motion";
            v.sync_conf = found.confidence;
            layOut(videos[v.flight_id]);
          }
          emit("sync://done", { job_id: 3, file_id: v.file_id, found, placed: sure, cancelled: false, error: null });
        }, 150 * (i + 1));
      }
      return 3;
    }
    case "video_reset": {
      const v = allVideos().find((x) => x.file_id === args.fileId);
      if (!v) throw { code: "store.invalid", message: "This video is no longer in the library." };
      v.sync_conf = null;
      v.drift_ppm = 0;
      if (v.sync_method !== "none") v.sync_method = "none";
      else if (v.offset_us !== 0) { v.sync_method = "manual"; v.offset_us = 0; }
      layOut(videos[v.flight_id]);
      return videos[v.flight_id];
    }
    case "video_move": {
      const v = allVideos().find((x) => x.file_id === args.fileId);
      if (!v) throw { code: "store.invalid", message: "This video is no longer in the library." };
      const list = videos[v.flight_id];
      const from = list.indexOf(v);
      const to = Math.max(0, Math.min(list.length - 1, from + Number(args.by)));
      if (to !== from) {
        list.splice(from, 1);
        const next = list[to];
        v.sync_method = next && next.sync_method !== "none" && next.sync_method !== "before" && next.offset_us - v.duration_s * 1e6 >= 0 ? "before" : "none";
        list.splice(to, 0, v);
        layOut(list);
      }
      return list;
    }
    case "video_remove":
      for (const id of Object.keys(videos)) {
        videos[id] = videos[id].filter((x) => x.file_id !== args.fileId);
        layOut(videos[id]);
        const row = flights.find((f) => f.flight_id === id);
        if (row) { row.videos = videos[id].length; if (row.videos === 0) row.video_thumb = null; }
      }
      return null;
    case "series_index": {
      const field = (name: string, unit: string | null = null) => ({ name, unit, numeric: true });
      const f = find();
      const signals = ["roll", "pitch", "yaw", "alt_rel", "batt_v", "batt_a", "throttle", "motor1", "motor2", "motor3", "motor4",
        "vibe_x", "vibe_y", "vibe_z", "rc_roll", "rc_pitch", "rc_thr", "rc_yaw"];
      return [
        { msg_type: "Signals", rows: Math.round(f.duration_s * 10), rate_hz: 10, instances: [], fields: [...signals.map((s) => field(s)), ...(f.track_preview ? [field("speed", "m/s")] : [])] },
        { msg_type: "ATT", rows: Math.round(f.duration_s * 10), rate_hz: 10, instances: [], fields: [field("DesRoll", "deg"), field("Roll", "deg"), field("DesPitch", "deg"), field("Pitch", "deg"), field("Yaw", "degheading")] },
        { msg_type: "BAT", rows: Math.round(f.duration_s * 10), rate_hz: 10, instances: [0], fields: [field("Volt", "V"), field("Curr", "A"), field("CurrTot", "mAh")] },
        { msg_type: "IMU", rows: Math.round(f.duration_s * 50), rate_hz: 25, instances: [0, 1], fields: [field("GyrX", "rad/s"), field("GyrY", "rad/s"), field("GyrZ", "rad/s"), field("AccX", "m/s/s"), field("AccY", "m/s/s"), field("AccZ", "m/s/s")] },
        { msg_type: "MSG", rows: 30, rate_hz: null, instances: [], fields: [{ name: "Message", unit: null, numeric: false }] },
        { msg_type: "RCOU", rows: Math.round(f.duration_s * 10), rate_hz: 10, instances: [], fields: [1, 2, 3, 4].map((n) => field(`C${n}`, "PWM")) },
      ];
    }
    case "series_get": {
      // A made-up but stable signal per field: detail appears when zooming in, as with real data.
      const f = find();
      const r = args.request as { msg_type: string; field: string; instance: number | null; from_s: number; to_s: number; buckets: number };
      let seed = 0;
      for (const ch of r.msg_type + r.field + (r.instance ?? "")) seed = (seed * 31 + ch.charCodeAt(0)) % 9973;
      const value = (t: number) => {
        const x = t / Math.max(f.duration_s, 1);
        if (r.field === "batt_v" || r.field === "Volt") return 8.2 - 2.0 * x ** 1.4 + 0.03 * Math.sin(t * 1.7);
        if (r.field === "alt_rel") return (f.max_alt_m ?? 5) * Math.min(1, x * 12, (1 - x) * 25) * (0.75 + 0.25 * Math.sin(t / 37));
        if (r.field === "throttle") return 0.22 + 0.11 * x + 0.02 * Math.sin(t / 3) + 0.01 * Math.sin(t * 9);
        if (/^(motor|C)\d$/.test(r.field)) return 1400 + 120 * x + 40 * Math.sin(t / 2 + seed) + 25 * Math.sin(t * 13 + seed);
        const a = 3 + (seed % 7);
        return a * Math.sin(t / (5 + (seed % 11)) + seed) + (a / 4) * Math.sin(t * (4 + (seed % 5))) + (a / 10) * Math.sin(t * 31 + seed);
      };
      const from = Math.max(0, r.from_s);
      const to = Math.min(f.duration_s, r.to_s);
      const rate = r.msg_type === "IMU" ? 25 : 10;
      const path = f.track_preview;
      const onTrack = r.msg_type === "Signals" && ["lat", "lon", "yaw"].includes(r.field) && path;
      // Where the craft is along the preview track at a time, and which way that track runs there.
      const along = (t: number) => {
        const at = (Math.max(0, Math.min(f.duration_s, t)) / Math.max(f.duration_s, 1)) * (path!.length - 1);
        const i = Math.min(Math.floor(at), path!.length - 2);
        const [a, b] = [path![i], path![i + 1]];
        if (r.field === "yaw") {
          const bearing = (Math.atan2((b[1] - a[1]) * Math.cos((a[0] * Math.PI) / 180), b[0] - a[0]) * 180) / Math.PI;
          return (bearing + 360) % 360;
        }
        const k = r.field === "lat" ? 0 : 1;
        return a[k] + (b[k] - a[k]) * (at - i);
      };
      if (r.msg_type === "Signals" && ["lat", "lon", "speed"].includes(r.field) && !path) return { t_s: [], min: [], max: [], samples: 0 };
      const samples = Math.max(0, Math.floor((to - from) * rate));
      const n = Math.min(r.buckets, samples);
      const out = { t_s: [] as number[], min: [] as number[], max: [] as number[], samples };
      for (let i = 0; i < n; i++) {
        const a = from + ((to - from) * i) / n;
        const b = from + ((to - from) * (i + 1)) / n;
        const per = Math.max(1, Math.min(12, Math.round((b - a) * rate)));
        let lo = Infinity;
        let hi = -Infinity;
        for (let k = 0; k < per; k++) {
          const at = a + ((b - a) * (k + 0.5)) / per;
          const v = onTrack ? along(at) : value(at);
          lo = Math.min(lo, v);
          hi = Math.max(hi, v);
        }
        out.t_s.push((a + b) / 2);
        out.min.push(lo);
        out.max.push(hi);
      }
      return out;
    }
    case "import_paths": {
      const total = 4;
      for (let i = 0; i <= total; i++) {
        setTimeout(() => {
          emit("job://progress", { job_id: 1, done: i, total, current: i < total ? `/sample/logs/0000008${4 + i}.BIN` : null });
          if (i === total) {
            const done: JobDone = { job_id: 1, imported: 2, already_there: 1, dated: 0, undated: 1, cancelled: false, flight_ids: [],
              failed: [{ path: "/sample/logs/holiday.bin", code: "ingest.unsupported_format", message: "unsupported or unrecognised log format: /sample/logs/holiday.bin is neither an ArduPilot .bin nor a PX4 .ulg log" }] };
            emit("job://done", done);
          }
        }, 500 * (i + 1));
      }
      return 1;
    }
    default:
      return null;
  }
}
