// SPDX-License-Identifier: AGPL-3.0-or-later
// Typed access to the backend commands (docs/LLD.md section 8). Outside the desktop shell, as
// in `npm run dev` opened in a browser, the same functions answer from sample data, so the
// screens can be worked on without building the app.

import { useEffect, useState } from "react";

export type AppInfo = {
  name: string;
  version: string;
  license: string;
  library_path: string | null;
  default_library_path: string | null;
};
export type LibraryInfo = {
  root: string;
  schema_version: number;
  flights: number;
  vehicles: number;
  total_duration_s: number;
};
export type FlightRow = {
  flight_id: string;
  title: string | null;
  vehicle_id: string | null;
  vehicle: string | null;
  start_utc: string | null;
  start_source: "gps" | "user" | "path" | null;
  duration_s: number;
  armed_s: number | null;
  distance_m: number | null;
  max_alt_m: number | null;
  max_speed_ms: number | null;
  batt_used_mah: number | null;
  batt_min_v: number | null;
  failsafes: number;
  errors: number;
  crashes: number;
  markers: number;
  rating: number | null;
  location: string | null;
  track_preview: [number, number][] | null;
  dir: string;
  tags: string[];
  /** Height above the start in metres at evenly spaced times; for flights without a track. */
  alt_preview: (number | null)[] | null;
  /** Number of videos attached, and a frame of the first as a path inside the library folder. */
  videos: number;
  video_thumb: string | null;
};
export type TagRow = { tag: string; flights: number };
export type FlightDetail = FlightRow & {
  notes: string | null;
  firmware: string | null;
  autopilot: string | null;
  config_id: string | null;
  first_t_us: number;
  last_t_us: number;
  messages: number | null;
  skipped_bytes: number | null;
  imported_at: string;
  files: { role: string; name: string | null; orig_path: string | null; bytes: number | null; linked: boolean }[];
  series: { msg_type: string; rows: number; rate_hz: number | null; fields: number }[];
  video_list: VideoRow[];
};
export type VideoRow = {
  file_id: string;
  flight_id: string;
  name: string | null;
  duration_s: number;
  width: number;
  height: number;
  fps: number;
  codec: string | null;
  has_audio: boolean;
  /** Log time at which the video starts, microseconds. */
  offset_us: number;
  drift_ppm: number;
  /**
   * What holds the video in place: the camera's clock, the user, or nothing: `none` follows
   * the video before it, `before` ends where the video after it starts. `audio` and `motion`
   * are places found by comparing the video's sound or picture with the log.
   */
  sync_method: "none" | "before" | "metadata" | "manual" | "audio" | "motion";
  /** How sure a place found from sound or picture is, 0 to 1. */
  sync_conf: number | null;
  /** Absolute paths on this computer. */
  proxy_path: string;
  thumb_path: string | null;
  original_in_library: boolean;
};
export type FieldInfo = { name: string; unit: string | null; numeric: boolean };
/** One message type of a flight and what can be plotted from it. */
export type SeriesInfo = {
  msg_type: string;
  rows: number;
  rate_hz: number | null;
  instances: number[];
  fields: FieldInfo[];
};
export type SeriesRequest = {
  msg_type: string;
  field: string;
  instance: number | null;
  from_s: number;
  to_s: number;
  buckets: number;
};
/** A series reduced to buckets, each with its lowest and highest value. */
export type SeriesData = { t_s: number[]; min: number[]; max: number[]; samples: number };
export type VideoProgress = {
  job_id: number;
  flight_id: string;
  done: number;
  total: number;
  current: string | null;
  fraction: number;
  /** `copy` while the playback copy is made, `compare` while the video's place is looked for. */
  stage: "copy" | "compare";
};
export type VideoDone = {
  job_id: number;
  flight_id: string;
  attached: VideoRow[];
  failed: { path: string; code: string; message: string }[];
  cancelled: boolean;
};
/** What an MCAP export made. */
export type McapDone = { path: string; bytes: number; messages: number; channels: number; attachments: number; video_frames: number };
export type McapProgress = { job_id: number; flight_id: string; fraction: number };
export type McapFinished = {
  job_id: number;
  flight_id: string;
  exported: McapDone | null;
  cancelled: boolean;
  error: { code: string; message: string } | null;
};
/** What an export of a video with the telemetry over it should be like. */
export type ExportOptions = {
  /** The part to export, in seconds of the video; the whole when left out. */
  from_s?: number;
  to_s?: number;
  /** Leave out the take-off point on the map and what the source file says about itself. */
  privacy?: boolean;
  units?: "metric" | "metric_kmh" | "imperial";
  /** Scale down to this height when the video is taller; 0 keeps its size. */
  max_height?: number;
  /** What is shown and where; the standard layout when left out. */
  layout?: OverlayLayout;
  /** Encode on a graphics card where ffmpeg has one that works; seldom faster. */
  hardware?: boolean;
};
export type WidgetKind = "map" | "altitude" | "speed" | "battery" | "mode" | "captions";
export type Anchor = "top_left" | "top_center" | "top_right" | "bottom_left" | "bottom_center" | "bottom_right";
/** Widgets at the same place stack away from the edge in the order they are listed. */
export type OverlayLayout = { widgets: { kind: WidgetKind; anchor: Anchor; size?: number }[] };
export type Encoder = "software" | "nvenc" | "qsv" | "vaapi" | "video_toolbox";
export type Exported = { path: string; duration_s: number; width: number; height: number; frames: number; encoder: Encoder };
export type ExportProgress = { job_id: number; file_id: string; fraction: number };
export type ExportDone = {
  job_id: number;
  file_id: string;
  exported: Exported | null;
  cancelled: boolean;
  error: { code: string; message: string } | null;
};
export type SyncMethod = "audio" | "motion";
export type SyncFound = { file_id: string; method: SyncMethod; offset_us: number; confidence: number; score: number };
export type SyncProgress = { job_id: number; file_id: string; fraction: number };
/** How a search for a video's place ended. `placed` only when the result was a confident one. */
export type SyncDone = {
  job_id: number;
  file_id: string;
  found: SyncFound | null;
  placed: boolean;
  cancelled: boolean;
  error: { code: string; message: string } | null;
};
export type EventRow = {
  event_id: number;
  t_us: number;
  t_s: number;
  kind: "mode" | "arm" | "disarm" | "failsafe" | "error" | "crash" | "message" | "marker";
  severity: number;
  code: string | null;
  text: string | null;
  user_made: boolean;
};
export type VehicleRow = {
  vehicle_id: string;
  name: string;
  kind: string | null;
  board: string | null;
  frame: string | null;
  flights: number;
  /** Its first photo, as a path inside the library. */
  photo: string | null;
};
/** Everything about one vehicle. */
export type VehicleDetail = {
  vehicle_id: string;
  name: string;
  kind: string | null;
  board: string | null;
  board_uid: string | null;
  frame: string | null;
  notes: string | null;
  /** The parts list: the content of a vehicle_components.json of ArduPilot Methodic Configurator. */
  components: unknown;
  flights: number;
  flight_s: number;
  first_flight: string | null;
  last_flight: string | null;
  configs: number;
  /** Its photos in their order, as paths inside the library; the first is shown in lists. */
  photos: string[];
};
/** One parameter set in a vehicle's history. `changed` counts differences from the one before. */
export type ConfigRow = {
  config_id: string;
  firmware: string | null;
  autopilot: string | null;
  flights: number;
  first_used: string | null;
  last_used: string | null;
  params: number;
  changed: number | null;
};
export type ParamDiff = { name: string; before: number | null; after: number | null };
export type ParamRow = { name: string; value: number | null };
export type FlightFilter = {
  text?: string;
  vehicle_id?: string;
  /** Only flights flown with this parameter set. */
  config_id?: string;
  date_from?: string;
  date_to?: string;
  flags?: string[];
  tags?: string[];
  min_rating?: number;
  /** West, south, east, north in degrees. */
  bbox?: [number, number, number, number];
};
export type SortKey = "start" | "title" | "duration" | "distance" | "max_alt" | "imported";
export type FlightSort = { by: SortKey; descending: boolean };
export type FlightPatch = {
  title?: string;
  notes?: string;
  location?: string;
  rating?: number;
  tags?: string[];
  /** Moves the flight to another vehicle. */
  vehicle_id?: string;
};
export type Overview = { t_s: number[]; signals: Record<string, (number | null)[]> };
export type ImportOptions = { link?: boolean; date?: string; reimport?: boolean };
export type JobProgress = { job_id: number; done: number; total: number; current: string | null };
export type JobDone = {
  job_id: number;
  imported: number;
  already_there: number;
  dated: number;
  undated: number;
  failed: { path: string; code: string; message: string }[];
  cancelled: boolean;
  flight_ids: string[];
};
export type ApiError = { code: string; message: string };

/** Whether the log says what a citation says; filled in by ZipFlight, not by the model. */
export type CitationCheck = { ok: boolean; note: string; min?: number; max?: number };
/** A fragment of the log a statement rests on. Times are seconds since the log started. */
export type Citation = {
  kind: "metric" | "event" | "param" | null;
  metric?: string;
  min?: number;
  max?: number;
  unit?: string;
  start_s?: number;
  end_s?: number;
  text?: string;
  name?: string;
  value?: number;
  checked?: CitationCheck;
};
export type Statement = {
  statement: string;
  citations: Citation[];
  severity?: "info" | "low" | "medium" | "high" | "critical";
  confidence?: "low" | "medium" | "high";
  /** Set by ZipFlight when the model gave no citation at all. */
  uncited?: boolean;
};
export type GroupReport = {
  group: string;
  status: "ok" | "anomalies" | "insufficient_data";
  summary: string;
  findings: Statement[];
  data_gaps: string[];
  questions: string[];
};
export type Recommendation = {
  action: string;
  kind?: "parameter" | "hardware" | "test_flight" | "logging" | "procedure" | null;
  params: { name: string; from?: number | null; to: number }[];
  rationale: string;
  verify?: string | null;
  citations: Citation[];
};
export type AnalysisReport = {
  verdict: "problem_found" | "no_problem" | "inconclusive";
  headline: string;
  problem: Statement[];
  manifestation: Statement[];
  root_cause: Statement[];
  previous_recommendation: {
    provided: boolean;
    outcome: "resolved" | "partly_resolved" | "not_resolved" | "not_applied" | "cannot_tell" | "none";
    statements: Statement[];
  };
  recommendations: Recommendation[];
  other_findings: Statement[];
  data_gaps: string[];
};
export type GroupOutcome = {
  group: string;
  title: string;
  seconds: number;
  report: GroupReport | null;
  error: string | null;
  citations: { total: number; confirmed: number };
  repaired: boolean;
};
/** An analysis as it is stored beside the flight. */
export type AnalysisRecord = {
  schema: string;
  id: string;
  flight_id: string;
  created_utc: string;
  status: "complete" | "partial" | "failed" | "cancelled";
  seconds: number;
  runner: { runner?: string; version?: string | null } & Record<string, unknown>;
  groups: GroupOutcome[];
  report: AnalysisReport | null;
  error: string | null;
  citations: { total: number; confirmed: number };
  /** What the previous analysis of this vehicle recommended, as the Analyzer was told. */
  previous: { flight_id: string; flight_start_utc: string | null; headline: string } | null;
};
export type AnalysisStage = { stage: string; title: string; state: "waiting" | "running" | "done" | "failed"; note: string | null };
export type RunningAnalysis = { job_id: number; flight_id: string; stages: AnalysisStage[] };
export type AnalysisDone = { job_id: number; flight_id: string; record: AnalysisRecord | null; cancelled: boolean; error: ApiError | null };
export type AnalysisState = { ids: string[]; record: AnalysisRecord | null; running: RunningAnalysis | null };
/** One thing an analysis needs: whether it is in place, and what was found or what to do. */
export type AnalysisCheck = { id: "agents" | "aislang" | "proxy" | "image" | "library"; title: string; ok: boolean; detail: string };
/**
 * What an analysis needs on this computer. `project` is null while no folder with the agents
 * is known, as in a freshly installed app. The `_from` fields say where a place comes from:
 * `environment` cannot be changed in the settings.
 */
export type AnalysisSetup = {
  project: string | null;
  project_from: "environment" | "chosen" | "source";
  aislang: string;
  aislang_from: "environment" | "chosen" | "found";
  checks: AnalysisCheck[];
  problems: string[];
};
/** A metric in steps, each with its lowest, mean and highest value. Empty when `n` is 0. */
export type AnalysisSeries = { metric: string; unit?: string | null; n?: number; t_s?: number[]; min?: number[]; mean?: number[]; max?: number[] };

export const inDesktopApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (inDesktopApp) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<T>(command, args);
  }
  const { mockCall } = await import("./mock");
  return mockCall(command, args ?? {}) as Promise<T>;
}

/** Text for the user from whatever a command threw. */
export function errorText(err: unknown): string {
  if (err && typeof err === "object" && "message" in err) return String((err as ApiError).message);
  return String(err);
}

export const api = {
  appInfo: () => call<AppInfo>("app_info"),
  libraryInfo: () => call<LibraryInfo | null>("library_info"),
  libraryOpen: (path: string) => call<LibraryInfo>("library_open", { path }),
  flights: (filter: FlightFilter, sort: FlightSort) => call<FlightRow[]>("flights_list", { filter, sort }),
  vehicles: () => call<VehicleRow[]>("vehicles_list"),
  vehicle: (vehicleId: string) => call<VehicleDetail>("vehicle_get", { vehicleId }),
  updateVehicle: (vehicleId: string, patch: { name?: string; kind?: string; frame?: string; notes?: string }) =>
    call<VehicleDetail>("vehicle_update", { vehicleId, patch }),
  /** Makes a vehicle by hand; returns its id. */
  createVehicle: (name: string) => call<string>("vehicle_create", { name }),
  /** Merges `from` into `into`; `from` is gone afterwards. */
  mergeVehicles: (from: string, into: string) => call<VehicleDetail>("vehicle_merge", { from, into }),
  deleteVehicle: (vehicleId: string) => call<void>("vehicle_delete", { vehicleId }),
  addVehiclePhotos: (vehicleId: string, paths: string[]) => call<VehicleDetail>("vehicle_photos_add", { vehicleId, paths }),
  removeVehiclePhoto: (vehicleId: string, photo: string) => call<VehicleDetail>("vehicle_photo_remove", { vehicleId, photo }),
  /** Makes a photo the one lists show. */
  coverVehiclePhoto: (vehicleId: string, photo: string) => call<VehicleDetail>("vehicle_photo_cover", { vehicleId, photo }),
  /** Reads a parts list from a file into the vehicle; `null` removes the one it has. */
  vehicleComponents: (vehicleId: string, path: string | null) => call<VehicleDetail>("vehicle_components", { vehicleId, path }),
  vehicleConfigs: (vehicleId: string) => call<ConfigRow[]>("vehicle_configs", { vehicleId }),
  configDiff: (before: string, after: string) => call<ParamDiff[]>("config_diff", { before, after }),
  configParams: (configId: string) => call<ParamRow[]>("config_params", { configId }),
  exportConfig: (configId: string, path: string) => call<void>("config_export", { configId, path }),
  tags: () => call<TagRow[]>("tags_list"),
  flight: (flightId: string) => call<FlightDetail>("flight_get", { flightId }),
  events: (flightId: string, minSeverity = 0) => call<EventRow[]>("events_list", { flightId, minSeverity }),
  updateFlight: (flightId: string, patch: FlightPatch) =>
    call<FlightDetail>("flight_update", { flightId, patch }),
  deleteFlight: (flightId: string) => call<void>("flight_delete", { flightId }),
  overview: (flightId: string, signals: string[], buckets: number) =>
    call<Overview>("flight_overview", { flightId, signals, buckets }),
  seriesIndex: (flightId: string) => call<SeriesInfo[]>("series_index", { flightId }),
  series: (flightId: string, request: SeriesRequest) => call<SeriesData>("series_get", { flightId, request }),
  importPaths: (paths: string[], options: ImportOptions) => call<number>("import_paths", { paths, options }),
  cancelJob: (jobId: number) => call<void>("job_cancel", { jobId }),
  /** `maxHeight` is the height the playback copy is scaled down to; 0 keeps the video's size. */
  attachVideos: (flightId: string, paths: string[], link: boolean, maxHeight: number, findPlace: boolean) =>
    call<number>("video_attach", { flightId, paths, link, maxHeight, findPlace }),
  /**
   * Writes a flight as an MCAP file, for Foxglove and other tools: every logged message, the
   * original log and the parameters, and the videos when asked for. Returns the job.
   */
  exportMcap: (flightId: string, options: { videos: boolean; original_log: boolean }, path: string) =>
    call<number>("flight_export_mcap", { flightId, options, path }),
  /**
   * Exports a video with the telemetry drawn over it to `path`; with `wholeFlight`, all videos
   * of its flight as one file, one after another. Returns the job.
   */
  exportVideo: (fileId: string, options: ExportOptions, path: string, wholeFlight = false) =>
    call<number>("video_export", { fileId, options, path, wholeFlight }),
  /** Looks for a video's place from its sound or picture; `null` tries what is possible. Returns the job. */
  syncVideo: (fileId: string, method: SyncMethod | null) => call<number>("video_sync", { fileId, method }),
  /**
   * Places a video. With `driftPpm` its clock rate is set too: a second of video then lasts
   * `1 + driftPpm / 1e6` seconds of flight. Without, the rate it has is kept.
   */
  setVideoOffset: (fileId: string, offsetUs: number, driftPpm?: number) =>
    call<VideoRow>("video_set_offset", { fileId, offsetUs: Math.round(offsetUs), driftPpm: driftPpm ?? null }),
  /** Takes back a placement, one step per call; returns the flight's videos in their order. */
  resetVideo: (fileId: string) => call<VideoRow[]>("video_reset", { fileId }),
  /** Moves a video earlier (`by` below zero) or later among the flight's videos. */
  moveVideo: (fileId: string, by: number) => call<VideoRow[]>("video_move", { fileId, by }),
  removeVideo: (fileId: string) => call<void>("video_remove", { fileId }),
  /** A flight's stored analysis (the newest unless `id` names one) and what is running for it. */
  analysis: (flightId: string, id?: string) => call<AnalysisState>("flight_analysis", { flightId, id: id ?? null }),
  /**
   * Starts an analysis of the flight's telemetry by the aiSlang agents. Returns the job;
   * progress arrives as `analysis://progress`, the result as `analysis://done`.
   */
  analyze: (flightId: string) => call<number>("flight_analyze", { flightId }),
  /**
   * What an analysis needs on this computer, item by item. With a flight, also whether the
   * agents' tools can read that flight.
   */
  analysisCheck: (flightId?: string) => call<AnalysisSetup>("analysis_check", { flightId: flightId ?? null }),
  /** A metric around a cited span, for the plot under a citation. */
  analysisSeries: (flightId: string, metric: string, startS: number, endS: number) =>
    call<AnalysisSeries>("analysis_series", { flightId, metric, startS, endS }),
  /** Remembers the folder of the aiSlang project; `null` forgets it. Returns the folder in use. */
  setAnalysisProject: (path: string | null) => call<string>("analysis_set_project", { path }),
  /**
   * Remembers which program is `aislang`, if it answers as one; `null` has it looked for again.
   * Returns what the program in use says its version is.
   */
  setAislang: (path: string | null) => call<string | null>("analysis_set_aislang", { path }),
};

/** Subscribes to a backend event; returns the function that ends the subscription. */
export async function onEvent<T>(name: string, handler: (payload: T) => void): Promise<() => void> {
  if (inDesktopApp) {
    const { listen } = await import("@tauri-apps/api/event");
    return listen<T>(name, (e) => handler(e.payload));
  }
  const { mockListen } = await import("./mock");
  return mockListen(name, handler as (payload: unknown) => void);
}

/** Lets the user pick log files or a folder. Empty when they cancel or outside the app. */
export async function pickLogs(folder: boolean): Promise<string[]> {
  if (!inDesktopApp) return folder ? ["/sample/logs"] : ["/sample/logs/00000084.BIN"];
  const { open } = await import("@tauri-apps/plugin-dialog");
  const picked = folder
    ? await open({ directory: true, multiple: true })
    : await open({ multiple: true, filters: [{ name: "Flight logs", extensions: ["bin", "BIN", "ulg", "ULG"] }] });
  if (!picked) return [];
  return Array.isArray(picked) ? picked : [picked];
}

/** Lets the user pick pictures. Empty when they cancel. */
export async function pickImages(): Promise<string[]> {
  if (!inDesktopApp) return ["/sample/photo.jpg"];
  const { open } = await import("@tauri-apps/plugin-dialog");
  const extensions = ["jpg", "jpeg", "png", "webp", "gif", "avif"];
  const picked = await open({
    multiple: true,
    filters: [{ name: "Pictures", extensions: [...extensions, ...extensions.map((e) => e.toUpperCase())] }],
  });
  if (!picked) return [];
  return Array.isArray(picked) ? picked : [picked];
}

/** Lets the user pick one JSON file. Nothing when they cancel. */
export async function pickJson(): Promise<string | null> {
  if (!inDesktopApp) return "/sample/vehicle_components.json";
  const { open } = await import("@tauri-apps/plugin-dialog");
  const picked = await open({ multiple: false, filters: [{ name: "JSON", extensions: ["json", "JSON"] }] });
  return typeof picked === "string" ? picked : null;
}

/** Lets the user pick one program file. Nothing when they cancel. */
export async function pickProgram(): Promise<string | null> {
  if (!inDesktopApp) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const picked = await open({ multiple: false });
  return typeof picked === "string" ? picked : null;
}

/** Asks where to save a file, offering `name`. Nothing when the user cancels. */
export async function pickSavePath(name: string): Promise<string | null> {
  if (!inDesktopApp) return `/sample/${name}`;
  const { save } = await import("@tauri-apps/plugin-dialog");
  return (await save({ defaultPath: name })) ?? null;
}

/** Lets the user pick video files. Empty when they cancel. */
export async function pickVideos(): Promise<string[]> {
  if (!inDesktopApp) return ["/sample/dvr.mp4"];
  const { open } = await import("@tauri-apps/plugin-dialog");
  const extensions = ["mp4", "mov", "mkv", "avi", "m4v", "ts", "webm"];
  const picked = await open({
    multiple: true,
    filters: [{ name: "Videos", extensions: [...extensions, ...extensions.map((e) => e.toUpperCase())] }],
  });
  if (!picked) return [];
  return Array.isArray(picked) ? picked : [picked];
}

/** The address the webview can load a file on this computer from. */
export async function fileUrl(path: string): Promise<string> {
  if (!inDesktopApp) return path;
  const { convertFileSrc } = await import("@tauri-apps/api/core");
  return convertFileSrc(path);
}

let libraryRoot = "";
/** Tells this module where the open library is, so that paths inside it can be resolved. */
export function setLibraryRoot(root: string): void {
  libraryRoot = root;
}

/** The address of a file given by its path inside the library folder; `null` until known. */
export function useLibraryFileUrl(relative: string | null): string | null {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    setUrl(null);
    if (relative) {
      // Sample data outside the app gives addresses that are usable as they are.
      const path = relative.startsWith("/") || relative.startsWith("data:") ? relative : `${libraryRoot.replace(/[\\/]+$/, "")}/${relative}`;
      fileUrl(path).then((u) => current && setUrl(u));
    }
    return () => {
      current = false;
    };
  }, [relative]);
  return url;
}

export async function pickFolder(): Promise<string | null> {
  if (!inDesktopApp) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const picked = await open({ directory: true, multiple: false });
  return typeof picked === "string" ? picked : null;
}

/** Calls `handler` with the paths of files and folders dropped on the window. */
export async function onFilesDropped(
  handler: (paths: string[]) => void,
  hovering: (over: boolean) => void,
): Promise<() => void> {
  if (!inDesktopApp) return () => {};
  const { getCurrentWebview } = await import("@tauri-apps/api/webview");
  return getCurrentWebview().onDragDropEvent((event) => {
    const p = event.payload;
    if (p.type === "enter" || p.type === "over") hovering(true);
    else if (p.type === "leave") hovering(false);
    else if (p.type === "drop") {
      hovering(false);
      if (p.paths.length > 0) handler(p.paths);
    }
  });
}
