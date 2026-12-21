// SPDX-License-Identifier: AGPL-3.0-or-later
// One flight played back: video (when there is one), the track on a map (when positions were
// logged), plots and events on a shared clock.
//
// The clock is flight time in seconds since the start of the log. While the video is playing
// and covers the current time, the video is the clock, so picture and plots cannot drift apart.
// Outside the video, or without one, a timer moves the clock.
import { useCallback, useEffect, useRef, useState } from "react";
import {
  api, errorText, fileUrl, onEvent, pickSavePath, pickVideos,
  type EventRow, type ExportDone, type ExportProgress, type FlightDetail, type SyncDone, type SyncMethod, type SyncProgress, type VideoDone, type VideoProgress, type VideoRow,
  type Anchor, type WidgetKind,
} from "./api";
import { clock, currentUnits, startText } from "./format";
import AnalysisPanel from "./Analysis";
import PlotStack from "./PlotStack";
import ReplayMap from "./ReplayMap";

const RATES = [0.5, 1, 2, 4, 8];
const PLOTS_MIN = 300;
const EVENT_ICON: Record<EventRow["kind"], string> = {
  mode: "◆", arm: "▶", disarm: "■", failsafe: "▲", error: "●", crash: "✖", message: "·", marker: "⚑",
};

/** Seconds with tenths, for placing a video: 1:23.4 */
function preciseClock(seconds: number): string {
  const sign = seconds < 0 ? "−" : "";
  // Rounded first, so that 119.96 s reads 2:00.0 and not 1:60.0.
  const s = Math.round(Math.abs(seconds) * 10) / 10;
  return `${sign}${Math.floor(s / 60)}:${(s % 60).toFixed(1).padStart(4, "0")}`;
}

/** Two tied moments this far apart in the video are enough to tell its clock rate. */
const TIE_APART_S = 20;
/** How long a video lasts on the flight's clock. */
const lengthOf = (v: VideoRow) => v.duration_s * (1 + v.drift_ppm / 1e6);

const OVERLAY_KEY = "zf.exportOverlay";
const WIDGET_NAMES: Record<WidgetKind, string> = {
  map: "Map", battery: "Battery", speed: "Speed", altitude: "Altitude", mode: "Mode", captions: "Events",
};
const ANCHORS: [Anchor, string][] = [
  ["top_left", "top left"], ["top_center", "top middle"], ["top_right", "top right"],
  ["bottom_left", "bottom left"], ["bottom_center", "bottom middle"], ["bottom_right", "bottom right"],
];
type OverlayChoice = { widgets: { kind: WidgetKind; anchor: Anchor; on: boolean }[]; size: number; hardware: boolean };
/** The same as the layout the export uses when none is given. */
const standardOverlay = (): OverlayChoice => ({
  widgets: [
    { kind: "map", anchor: "bottom_left", on: true },
    { kind: "battery", anchor: "bottom_right", on: true },
    { kind: "speed", anchor: "bottom_right", on: true },
    { kind: "altitude", anchor: "bottom_right", on: true },
    { kind: "mode", anchor: "top_left", on: true },
    { kind: "captions", anchor: "bottom_center", on: true },
  ],
  size: 1,
  hardware: false,
});
/** What was chosen last time, as far as it still makes sense; the standard otherwise. */
function loadOverlay(): OverlayChoice {
  const standard = standardOverlay();
  try {
    const kept = JSON.parse(localStorage.getItem(OVERLAY_KEY) ?? "null") as Partial<OverlayChoice> | null;
    if (!kept || !Array.isArray(kept.widgets)) return standard;
    const places = new Set(ANCHORS.map(([value]) => value));
    return {
      widgets: standard.widgets.map((w) => {
        const was = kept.widgets!.find((k) => k && k.kind === w.kind);
        return was && places.has(was.anchor) ? { kind: w.kind, anchor: was.anchor, on: was.on !== false } : w;
      }),
      size: [0.75, 1, 1.35].includes(kept.size as number) ? (kept.size as number) : 1,
      hardware: kept.hardware === true,
    };
  } catch {
    return standard;
  }
}

export default function Replay(props: {
  flightId: string;
  copyVideos: boolean;
  /** Whether maps load a street map from the internet. */
  streetMap: boolean;
  /** Height the playback copy is scaled down to; 0 keeps the video's size. */
  proxyHeight: number;
  /** Whether a video's place is looked for when it is attached. */
  findOnAttach: boolean;
  onBack: () => void;
  onChanged: () => void;
}) {
  const { flightId } = props;
  const [flight, setFlight] = useState<FlightDetail | null>(null);
  const [events, setEvents] = useState<EventRow[]>([]);
  const [failure, setFailure] = useState<string | null>(null);
  const [t, setT] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [rate, setRate] = useState(1);
  // What is known about a video file is kept with its id, so nothing of one video is ever
  // applied to another while the player changes over.
  const [loadedUrl, setLoadedUrl] = useState<{ id: string; url: string } | null>(null);
  const [failedId, setFailedId] = useState<string | null>(null);
  /** The video on screen and in the placement row; playback moves it on, and so can the user. */
  const [selected, setSelected] = useState<string | null>(null);
  const [progress, setProgress] = useState<VideoProgress | null>(null);
  // A search for a video's place that is running, and how the last one ended.
  const [searching, setSearching] = useState<SyncProgress | null>(null);
  const [searched, setSearched] = useState<SyncDone | null>(null);
  // Exporting the video with the telemetry over it: the choices while they are being made
  // (times are seconds of the video), the export while it runs, and what the last one made.
  const [exportChoice, setExportChoice] = useState<{ what: "one" | "part" | "all"; from: number; to: number; privacy: boolean; height: number } | null>(null);
  // What the overlay shows and where: kept between exports and between runs of the app.
  const [overlay, setOverlayState] = useState<OverlayChoice>(loadOverlay);
  const setOverlay = (next: OverlayChoice) => {
    setOverlayState(next);
    try {
      localStorage.setItem(OVERLAY_KEY, JSON.stringify(next));
    } catch {
      // Not kept for the next run; nothing else is lost.
    }
  };
  const [exporting, setExporting] = useState<ExportProgress | null>(null);
  const [exported, setExported] = useState<string | null>(null);
  const [allEvents, setAllEvents] = useState(false);
  const videoEl = useRef<HTMLVideoElement>(null);
  // What the stage shows when the flight has both a video and a track: one of them, or both
  // with one large and the other in a corner.
  const [view, setView] = useState<"video" | "map" | "both">(() => {
    try {
      const saved = localStorage.getItem("zf.replayView");
      return saved === "video" || saved === "map" ? saved : "both";
    } catch {
      return "both";
    }
  });
  const [large, setLarge] = useState<"video" | "map">(() => {
    try {
      return localStorage.getItem("zf.replayLarge") === "map" ? "map" : "video";
    } catch {
      return "video";
    }
  });
  const remember = (key: string, value: string) => {
    try {
      localStorage.setItem(key, value);
    } catch {
      // The choice then lasts until the app is closed.
    }
  };

  // Width of the plots column; the bar between the columns changes it.
  // What the column beside the replay shows.
  const [side, setSide] = useState<"plots" | "analysis">(() => {
    try {
      return localStorage.getItem("zf.replaySide") === "analysis" ? "analysis" : "plots";
    } catch {
      return "plots";
    }
  });
  const body = useRef<HTMLDivElement>(null);
  const [plotsWidth, setPlotsWidth] = useState(() => {
    try {
      const saved = Number(localStorage.getItem("zf.replayPlotsWidth"));
      return saved >= PLOTS_MIN ? saved : 480;
    } catch {
      return 480;
    }
  });
  const [dragging, setDragging] = useState(false);
  // The room for the plots is known only once the page is on screen, and changes with the window.
  const [, remeasure] = useState(0);
  const loaded = flight !== null;
  useEffect(() => {
    const el = body.current;
    if (!el) return;
    const observer = new ResizeObserver(() => remeasure((n) => n + 1));
    observer.observe(el);
    return () => observer.disconnect();
  }, [loaded]);
  // The plots may take most of the page but always leave the video a usable strip.
  const clampWidth = (w: number) => {
    const room = (body.current?.clientWidth ?? 1200) - 340;
    return Math.round(Math.max(PLOTS_MIN, Math.min(w, Math.max(PLOTS_MIN, room))));
  };
  const resizeTo = (w: number) => {
    const width = clampWidth(w);
    setPlotsWidth(width);
    try {
      localStorage.setItem("zf.replayPlotsWidth", String(width));
    } catch {
      // The width then lasts until the app is closed.
    }
  };

  const load = useCallback(() => {
    return Promise.all([api.flight(flightId), api.events(flightId)])
      .then(([f, e]) => {
        setFlight(f);
        setEvents(e);
      })
      .catch((err) => setFailure(errorText(err)));
  }, [flightId]);
  useEffect(() => {
    load();
  }, [load]);

  // One video is shown at a time. A flight can have several (the parts a camera split its
  // recording into, or two cameras), kept in an order. The one on screen stays while it covers
  // the current moment; when playback or a jump leaves it for a moment another one covers,
  // that one takes over.
  const videos = flight?.video_list ?? [];
  const covering = (list: VideoRow[], time: number, first: number) =>
    list.find((v) => time >= (v.offset_us - first) / 1e6 && time < (v.offset_us - first) / 1e6 + lengthOf(v));
  const video: VideoRow | null = !flight || videos.length === 0
    ? null
    : (videos.find((v) => v.file_id === selected) ?? covering(videos, t, flight.first_t_us) ?? videos[0]);
  const state = useRef({ videos, video, first: flight?.first_t_us ?? 0 });
  state.current = { videos, video, first: flight?.first_t_us ?? 0 };
  // Only a change of time does this: moving a video about must not take it off the screen.
  useEffect(() => {
    const { videos, video, first } = state.current;
    if (!video || covering([video], t, first)) return;
    const other = covering(videos, t, first);
    if (other) setSelected(other.file_id);
  }, [t]);
  const videoUrl = video && loadedUrl?.id === video.file_id ? loadedUrl.url : null;
  const videoFailed = video !== null && failedId === video.file_id;
  const duration = flight?.duration_s ?? 0;
  /** Flight time at which the video starts and ends. */
  const videoStart = video && flight ? (video.offset_us - flight.first_t_us) / 1e6 : 0;
  /** Seconds of flight a second of this video lasts: its clock may run a little fast or slow. */
  const pace = video ? 1 + video.drift_ppm / 1e6 : 1;
  // What the player says the file's length is can be a frame short of what was measured when
  // it was attached. The shorter of the two is where the video ends: past it the player has
  // nothing to show, and asking it to play again would only flash its last frame.
  const [playerLength, setPlayerLength] = useState<{ id: string; length: number } | null>(null);
  const videoLength = video
    ? Math.min(video.duration_s, playerLength?.id === video.file_id ? playerLength.length : Infinity) * pace
    : 0;
  // A picture held still while the flight's clock is moved to the moment it shows.
  const [frozen, setFrozen] = useState<{ id: string; at: number } | null>(null);
  const still = frozen && video && frozen.id === video.file_id ? frozen : null;
  // The moments of this video the user has tied to the log; two of them give its clock rate.
  const [ties, setTies] = useState<{ id: string; points: { at: number; t: number }[] } | null>(null);
  const videoEnd = video ? videoStart + videoLength - 0.05 : 0;
  const covers = useCallback(
    (time: number) => video !== null && !videoFailed && time >= videoStart && time < videoEnd,
    [video, videoFailed, videoStart, videoEnd],
  );

  useEffect(() => {
    if (!video) return;
    const id = video.file_id;
    fileUrl(video.proxy_path).then((url) => setLoadedUrl({ id, url }));
  }, [video?.file_id, video?.proxy_path]);

  // The latest values, for the animation loop, which must not restart on every tick.
  const live = useRef({ t, rate, duration, videoStart, covers, pace, still: still !== null });
  live.current = { t, rate, duration, videoStart, covers, pace, still: still !== null };

  useEffect(() => {
    if (!playing) {
      videoEl.current?.pause();
      return;
    }
    let frame = 0;
    let last = performance.now();
    const tick = (now: number) => {
      const { t, rate, duration, videoStart, covers, pace, still } = live.current;
      const el = videoEl.current;
      const dt = ((now - last) / 1000) * rate;
      last = now;
      let next: number;
      if (el && !still && covers(t) && el.readyState >= 2 && !el.ended) {
        el.playbackRate = rate;
        if (el.paused) {
          el.currentTime = Math.max(0, (t - videoStart) / pace);
          el.play().catch(() => {});
          next = t;
        } else {
          next = videoStart + el.currentTime * pace; // the video is the clock
        }
      } else {
        if (el && !el.paused) el.pause();
        next = t + dt;
      }
      if (next >= duration) {
        setT(duration);
        setPlaying(false);
        return;
      }
      setT(next);
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [playing]);

  const seek = useCallback((time: number) => {
    const { duration, videoStart, covers, pace, still } = live.current;
    const to = Math.max(0, Math.min(duration, time));
    setT(to);
    const el = videoEl.current;
    if (still) return;
    if (el && covers(to)) el.currentTime = (to - videoStart) / pace;
    else el?.pause();
  }, []);

  // While paused, the picture follows the clock (scrubbing, nudging the placement).
  useEffect(() => {
    const el = videoEl.current;
    if (still) {
      if (el && Math.abs(el.currentTime - still.at) > 0.02) el.currentTime = still.at;
      return;
    }
    if (!playing && el && covers(t) && Math.abs(el.currentTime - (t - videoStart) / pace) > 0.02) {
      el.currentTime = (t - videoStart) / pace;
    }
  }, [t, playing, covers, videoStart, pace, still?.at]);

  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement;
      if (["INPUT", "TEXTAREA", "SELECT", "BUTTON"].includes(target.tagName)) return;
      if (target.getAttribute("role") === "separator" || target.getAttribute("role") === "slider") return;
      if (e.key === " ") { e.preventDefault(); setPlaying((p) => !p); }
      if (e.key === "ArrowLeft") seek(live.current.t - (e.shiftKey ? 10 : 1));
      if (e.key === "ArrowRight") seek(live.current.t + (e.shiftKey ? 10 : 1));
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [seek]);

  // Attaching a video runs in the background.
  useEffect(() => {
    const subscriptions = [
      onEvent<VideoProgress>("video://progress", (p) => p.flight_id === flightId && setProgress(p)),
      onEvent<VideoDone>("video://done", (done) => {
        if (done.flight_id !== flightId) return;
        setProgress(null);
        // The newest one goes on screen, so that it can be seen where it was put.
        if (done.attached.length > 0) setSelected(done.attached[done.attached.length - 1].file_id);
        if (done.failed.length > 0) setFailure(done.failed.map((f) => f.message).join(" · "));
        load();
        props.onChanged();
      }),
      onEvent<SyncProgress>("sync://progress", (p) => setSearching((now) => (now && now.file_id === p.file_id ? p : now))),
      onEvent<ExportProgress>("export://progress", (p) => setExporting((now) => (now && now.file_id === p.file_id ? p : now))),
      onEvent<ExportDone>("export://done", (done) => {
        setExporting((now) => (now && now.file_id === done.file_id ? null : now));
        if (done.error) setFailure(done.error.message);
        if (done.exported) {
          const e = done.exported;
          const by = e.encoder && e.encoder !== "software" ? ", encoded by the graphics card" : "";
          setExported(`Saved ${e.path}: ${clock(e.duration_s)} of video, ${e.width}×${e.height}${by}.`);
        }
      }),
      onEvent<SyncDone>("sync://done", (done) => {
        setSearching((now) => (now && now.file_id === done.file_id ? null : now));
        if (done.cancelled) return;
        if (done.error) setFailure(done.error.message);
        setSearched(done);
        if (done.placed) load();
      }),
    ];
    return () => subscriptions.forEach((s) => s.then((off) => off()));
  }, [flightId, load, props.onChanged]);

  const attach = () =>
    pickVideos().then((paths) => {
      if (paths.length === 0) return;
      setFailure(null);
      setProgress({ job_id: 0, flight_id: flightId, done: 0, total: paths.length, current: paths[0], fraction: 0, stage: "copy" });
      api.attachVideos(flightId, paths, !props.copyVideos, props.proxyHeight, props.findOnAttach).catch((err) => {
        setProgress(null);
        setFailure(errorText(err));
      });
    });

  // Moving the video along the flight. Saved a moment after the last change.
  const [placing, setPlacing] = useState<number | null>(null);
  const start = placing ?? videoStart;
  const saveTimer = useRef(0);
  useEffect(() => {
    setPlacing(null);
    setFrozen(null);
  }, [video?.file_id]);
  /** Holds the picture shown now, so that the flight's clock can be moved under it. */
  const freeze = () => {
    const el = videoEl.current;
    if (!video || !el) return;
    setPlaying(false);
    el.pause();
    setFrozen({ id: video.file_id, at: el.currentTime });
  };
  /**
   * Says that the held picture shows the moment the flight's clock is at. One such moment
   * places the video. Two, far enough apart, also tell how fast its clock runs.
   */
  const tie = () => {
    if (!video || !flight || !still) return;
    window.clearTimeout(saveTimer.current);
    const point = { at: still.at, t };
    const earlier = ties?.id === video.file_id ? ties.points : [];
    const other = [...earlier].reverse().find((q) => Math.abs(q.at - point.at) >= TIE_APART_S);
    let newPace = pace;
    let points = [point];
    if (other) {
      const between = (point.t - other.t) / (point.at - other.at);
      if (Math.abs(between - 1) <= 0.02) {
        newPace = between;
        points = [other, point];
      } else {
        setFailure(
          `These two moments would mean the video's clock is ${Math.abs((between - 1) * 100).toFixed(0)}% off, which no camera is. Only the new one was used; the earlier one is forgotten.`,
        );
      }
    }
    const newStart = point.t - point.at * newPace;
    setSelected(video.file_id);
    setFrozen(null);
    setTies({ id: video.file_id, points });
    setPlacing(newStart);
    api.setVideoOffset(video.file_id, flight.first_t_us + newStart * 1e6, points.length === 2 ? (newPace - 1) * 1e6 : undefined)
      .then(() => load())
      .then(() => setPlacing(null))
      .catch((err) => setFailure(errorText(err)));
  };
  const place = (newStart: number) => {
    if (!video || !flight) return;
    setTies(null);
    setSelected(video.file_id);
    setPlacing(newStart);
    window.clearTimeout(saveTimer.current);
    saveTimer.current = window.setTimeout(() => {
      api.setVideoOffset(video.file_id, flight.first_t_us + newStart * 1e6)
        .then(() => load())
        .then(() => setPlacing(null))
        .catch((err) => setFailure(errorText(err)));
    }, 500);
  };
  const removeVideo = () => {
    if (!video) return;
    setPlaying(false);
    setSelected(null);
    api.removeVideo(video.file_id).then(() => { load(); props.onChanged(); }).catch((err) => setFailure(errorText(err)));
  };

  const reset = () => {
    if (!video) return;
    setTies(null);
    setFrozen(null);
    window.clearTimeout(saveTimer.current);
    setSelected(video.file_id);
    api.resetVideo(video.file_id).then(() => load()).then(() => setPlacing(null)).catch((err) => setFailure(errorText(err)));
  };
  const findPlace = (method: SyncMethod | null) => {
    if (!video) return;
    window.clearTimeout(saveTimer.current);
    setSelected(video.file_id);
    setSearched(null);
    setFailure(null);
    setTies(null);
    setFrozen(null);
    setSearching({ job_id: 0, file_id: video.file_id, fraction: 0 });
    api.syncVideo(video.file_id, method)
      .then((job_id) => setSearching((now) => (now ? { ...now, job_id } : now)))
      .catch((err) => {
        setSearching(null);
        setFailure(errorText(err));
      });
  };
  /** Where the video is at flight time `time`, in seconds of the video, kept inside it. */
  const inVideo = (time: number) =>
    Math.max(0, Math.min(video?.duration_s ?? 0, (time - (placing ?? videoStart)) / pace));
  const startExport = async () => {
    if (!video || !flight || !exportChoice) return;
    const choice = exportChoice;
    const part = choice.what === "part";
    if (part && choice.to - choice.from < 0.2) {
      setFailure("The part to export has no length: its end must come after its start.");
      return;
    }
    if (!overlay.widgets.some((w) => w.on)) {
      setFailure("Nothing is chosen to show over the video: tick at least one of the read-outs.");
      return;
    }
    const base = (flight.title ?? video.name ?? flight.flight_id).replace(/\.[^.]+$/, "").replace(/[^\w.-]+/g, "_");
    const path = await pickSavePath(`${choice.what === "all" ? (flight.title ?? flight.flight_id).replace(/[^\w.-]+/g, "_") : base}-telemetry.mp4`);
    if (!path) return;
    setFailure(null);
    setExported(null);
    setExportChoice(null);
    setExporting({ job_id: 0, file_id: video.file_id, fraction: 0 });
    api.exportVideo(video.file_id, {
      from_s: part ? choice.from : undefined,
      to_s: part ? choice.to : undefined,
      privacy: choice.privacy,
      units: currentUnits(),
      max_height: choice.height,
      layout: {
        widgets: overlay.widgets.filter((w) => w.on).map((w) => ({ kind: w.kind, anchor: w.anchor, size: overlay.size })),
      },
      hardware: overlay.hardware,
    }, path, choice.what === "all")
      .then((job_id) => setExporting((now) => (now ? { ...now, job_id } : now)))
      .catch((err) => {
        setExporting(null);
        setFailure(errorText(err));
      });
  };
  const moveInOrder = (by: number) => {
    if (!video) return;
    setTies(null);
    setFrozen(null);
    window.clearTimeout(saveTimer.current);
    setSelected(video.file_id);
    api.moveVideo(video.file_id, by).then(() => load()).then(() => setPlacing(null)).catch((err) => setFailure(errorText(err)));
  };
  /** Shows a video; when it does not cover the current moment, goes to where it starts. */
  const choose = (fileId: string) => {
    const v = videos.find((x) => x.file_id === fileId);
    if (!v || !flight) return;
    setSelected(fileId);
    if (!covering([v], t, flight.first_t_us)) seek((v.offset_us - flight.first_t_us) / 1e6);
  };

  if (!flight) {
    return (
      <div className="page">
        <button onClick={props.onBack}>← Library</button>
        <p className={failure ? "error" : "muted"}>{failure ?? "Loading…"}</p>
      </div>
    );
  }

  const shownEvents = allEvents ? events : events.filter((e) => e.kind !== "message" || e.severity >= 2);
  const current = [...shownEvents].reverse().find((e) => e.t_s <= t + 0.05);
  const mode = [...events].reverse().find((e) => e.kind === "mode" && e.t_s <= t)?.text;
  const percent = (time: number) => `${(Math.max(0, Math.min(duration, time)) / Math.max(duration, 1e-9)) * 100}%`;
  const scrub = (e: React.PointerEvent<HTMLDivElement>) => {
    const box = e.currentTarget.getBoundingClientRect();
    seek(((e.clientX - box.left) / box.width) * duration);
  };
  const begin = startText(flight);
  const startOf = (v: VideoRow) => (v === video ? start : (v.offset_us - flight.first_t_us) / 1e6);
  const tied = video && ties?.id === video.file_id ? ties.points.length : 0;
  // The flight modes as stretches of the timeline. A mode keeps its colour through the flight;
  // the first six get one each, in the order they first appear.
  const modeEvents = events.filter((e) => e.kind === "mode");
  const modeNames = [...new Set(modeEvents.map((e) => e.text ?? "?"))];
  const bands = modeEvents
    .map((e, i) => ({ name: e.text ?? "?", from: e.t_s, to: modeEvents[i + 1]?.t_s ?? duration }))
    .filter((b) => b.to > b.from);
  const hasTrack = (flight.track_preview?.length ?? 0) > 1;
  // Without a video (and none being made) the map has the stage to itself.
  const hasVideo = video !== null;
  const place_ = videos.indexOf(video as VideoRow);
  const held =
    video?.sync_method === "metadata" ? "from the camera's clock"
    : video?.sync_method === "audio" || video?.sync_method === "motion"
      ? `found by its ${video.sync_method === "audio" ? "sound" : "picture"}${video.sync_conf != null ? `, ${Math.round(video.sync_conf * 100)}% sure` : ""}`
    : video?.sync_method === "manual" ? "set by hand"
    : video?.sync_method === "before" ? "ends where the next video starts"
    : place_ > 0 ? "follows the video before it" : "at the start of the flight";
  const drift = video ? video.drift_ppm : 0;
  // Reset has nothing to do for a video that is where it belongs and at the start already.
  const canReset = video !== null && !(Math.abs(start) < 0.05 && (video.sync_method === "none" || video.sync_method === "metadata"));
  // The last search, when it is about the video on screen and did not place it.
  const guess = searched && video && searched.file_id === video.file_id && !searched.placed ? searched.found : null;
  const showMap = hasTrack && (view !== "video" || !hasVideo);
  const showVideo = !hasTrack || (hasVideo && view !== "map");
  const both = showMap && showVideo;
  const corner = both ? (large === "video" ? "map" : "video") : null;
  const showSide = (next: "plots" | "analysis") => {
    setSide(next);
    remember("zf.replaySide", next);
  };
  const swap = () => {
    const next = large === "video" ? "map" : "video";
    setLarge(next);
    remember("zf.replayLarge", next);
  };

  return (
    <div className="replay">
      <div className="replay-head">
        <button onClick={props.onBack}>← Library</button>
        <strong>{flight.title ?? "Untitled"}</strong>
        <span className="muted">{begin.text}{begin.estimated ? " (estimated)" : ""}{flight.vehicle ? ` · ${flight.vehicle}` : ""}</span>
        <span className="spacer" />
        {mode && <span className="mode-now" title="Flight mode at this moment">{mode}</span>}
      </div>
      {failure && <p className="error banner">{failure}</p>}

      <div className={`replay-body ${dragging ? "resizing" : ""}`} ref={body}>
        <div className="replay-left">
          <div className="stage">
            <div className={`pane ${corner === "video" ? "corner" : ""}`} style={{ visibility: showVideo ? "visible" : "hidden" }}>
            {video && videoUrl && !videoFailed ? (
              <>
                <video key={video.file_id} ref={videoEl} src={videoUrl} muted={!video.has_audio} playsInline preload="auto"
                  style={{ visibility: showVideo && (covers(t) || still) ? "visible" : "hidden" }}
                  onLoadedMetadata={(e) => {
                    const length = e.currentTarget.duration;
                    if (Number.isFinite(length) && length > 0) setPlayerLength({ id: video.file_id, length });
                  }}
                  onError={() => setFailedId(video.file_id)} />
                {!covers(t) && !still && (
                  <div className="stage-note">
                    {t < start ? `The video starts at ${clock(start)}` : "The video has ended"}
                  </div>
                )}
              </>
            ) : (video && !videoFailed) || progress ? null : (
              <div className="stage-note">
                {videoFailed ? <div className="error">The video could not be played.</div> : <div>No video for this flight yet.</div>}
                <button className="primary" onClick={attach}>Attach a video…</button>
                <div className="muted small">A copy that plays smoothly is made; this needs ffmpeg on this computer.</div>
              </div>
            )}
              {corner === "video" && <button className="pane-swap" onClick={swap} title="Make the video large and the map small" aria-label="Make the video large">⤢</button>}
            </div>
            {progress && (
              <div className="stage-progress" role="status">
                <span>{progress.stage === "compare" ? "Looking for the video's place" : "Making the playback copy"}{progress.total > 1 ? ` (${progress.done + 1} of ${progress.total})` : ""}…</span>
                <progress value={progress.fraction} max={1} />
                <button onClick={() => api.cancelJob(progress.job_id)} disabled={progress.job_id === 0}>Cancel</button>
              </div>
            )}
            {searching && !progress && (
              <div className="stage-progress" role="status">
                <span>Comparing the video with the log…</span>
                <progress value={searching.fraction} max={1} />
                <button onClick={() => api.cancelJob(searching.job_id)} disabled={searching.job_id === 0}>Cancel</button>
              </div>
            )}
            {still && (
              <div className="stage-hold" role="status">
                <span>
                  Picture held at {preciseClock(still.at)} of the video. Go to the moment of the flight it shows
                  (scrubber, plots or map), then:
                </span>
                <button className="primary" onClick={tie}>It belongs here</button>
                <button onClick={() => setFrozen(null)}>Cancel</button>
              </div>
            )}
            {showMap && (
              <div className={`pane ${corner === "map" ? "corner" : ""}`}>
                <ReplayMap flightId={flightId} duration={duration} now={t} streetMap={props.streetMap} onSeek={seek} />
                {corner === "map" && <button className="pane-swap" onClick={swap} title="Make the map large and the video small" aria-label="Make the map large">⤢</button>}
              </div>
            )}
          </div>

          <div className="transport">
            <button className="primary play" onClick={() => { if (t >= duration) seek(0); setPlaying(!playing); }}
              aria-label={playing ? "Pause" : "Play"}>
              {playing ? "❚❚" : "▶"}
            </button>
            <span className="time">{clock(t)} / {clock(duration)}</span>
            <select value={rate} onChange={(e) => setRate(Number(e.target.value))} aria-label="Playback speed">
              {RATES.map((r) => <option key={r} value={r}>{r}×</option>)}
            </select>
            <span className="muted small">Space plays · ← → step 1 s · Shift 10 s</span>
            <span className="spacer" />
            {hasTrack && !hasVideo && <button onClick={attach} disabled={progress !== null}>Attach a video…</button>}
            {hasTrack && hasVideo && (
              <span className="segmented" role="group" aria-label="What to show">
                {(["video", "both", "map"] as const).map((v) => (
                  <button key={v} className={view === v ? "active" : ""} onClick={() => { setView(v); remember("zf.replayView", v); }}>
                    {v === "video" ? "Video" : v === "map" ? "Map" : "Both"}
                  </button>
                ))}
              </span>
            )}
          </div>

          {bands.length > 0 && (
            <div className="mode-bands" aria-label="Flight modes"
              onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); scrub(e); }}
              onPointerMove={(e) => e.buttons === 1 && scrub(e)}>
              {bands.map((b) => {
                const slot = modeNames.indexOf(b.name);
                return (
                  <div key={b.from} className={`mode-band ${slot < 6 ? `s${slot + 1}` : "more"} ${t >= b.from && t < b.to ? "current" : ""}`}
                    style={{ left: percent(b.from), width: `calc(${percent(b.to)} - ${percent(b.from)})` }}
                    title={`${b.name} · ${clock(b.from)} to ${clock(b.to)} (${clock(b.to - b.from)})`}>
                    <span>{b.name}</span>
                  </div>
                );
              })}
            </div>
          )}
          <div className="scrubber" onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); scrub(e); }}
            onPointerMove={(e) => e.buttons === 1 && scrub(e)} role="slider" tabIndex={0}
            aria-label="Position in the flight" aria-valuemin={0} aria-valuemax={Math.round(duration)}
            aria-valuenow={Math.round(t)} aria-valuetext={clock(t)}>
            {videos.map((v) => (
              <div key={v.file_id} className={`scrub-video ${v === video ? "" : "other"}`}
                title={`${v.name ?? "Video"}: ${clock(startOf(v))} to ${clock(startOf(v) + lengthOf(v))}`}
                style={{ left: percent(startOf(v)), width: `calc(${percent(startOf(v) + lengthOf(v))} - ${percent(startOf(v))})` }} />
            ))}
            {events.filter((e) => e.severity >= 2 && e.kind !== "message").map((e) => (
              <div key={e.event_id} className="scrub-event" style={{ left: percent(e.t_s) }} title={`${clock(e.t_s)}  ${e.text ?? e.kind}`} />
            ))}
            <div className="scrub-done" style={{ width: percent(t) }} />
            <div className="scrub-head" style={{ left: percent(t) }} />
          </div>

          {video && (
            <div className="placement">
              {videos.length > 1 && (
                <span className="video-order" role="group" aria-label="This flight's videos, in order">
                  <button onClick={() => moveInOrder(-1)} disabled={place_ <= 0} aria-label="Move this video one place earlier"
                    title="Move this video one place earlier in the order. It lets go of where it was placed and joins its new neighbours.">◀</button>
                  <select value={video.file_id} onChange={(e) => choose(e.target.value)} aria-label="Which video to show"
                    title="This flight's videos in their order. Choosing one shows it.">
                    {videos.map((v, i) => (
                      <option key={v.file_id} value={v.file_id}>{i + 1}. {v.name ?? "Video"} · from {clock(startOf(v))}</option>
                    ))}
                  </select>
                  <button onClick={() => moveInOrder(1)} disabled={place_ >= videos.length - 1} aria-label="Move this video one place later"
                    title="Move this video one place later in the order. It lets go of where it was placed and joins its new neighbours.">▶</button>
                </span>
              )}
              <span>
                Video starts at <strong>{preciseClock(start)}</strong> of the flight
                <span className="muted"> · {held}</span>
                {Math.abs(drift) >= 1 && (
                  <span className="muted" title="How the video's clock runs against the log's, from two moments tied to the log. Reset forgets it.">
                    {" "}· clock {drift > 0 ? "slow" : "fast"} by {Math.abs(drift) >= 100 ? `${(Math.abs(drift) / 1e4).toFixed(2)}%` : `${Math.abs(drift).toFixed(0)} ppm`}
                  </span>
                )}
                {tied === 1 && <span className="muted"> · tied at one moment; a second, at least {TIE_APART_S} s away in the video, corrects its clock</span>}
                {tied === 2 && <span className="muted"> · tied at two moments</span>}
              </span>
              <span className="nudges" role="group" aria-label="Move the video along the flight">
                {[-10, -1, -0.1, 0.1, 1, 10].map((d) => (
                  <button key={d} onClick={() => place(start + d)} title={`Start the video ${Math.abs(d)} s ${d < 0 ? "earlier" : "later"}`}>
                    {d > 0 ? "+" : "−"}{Math.abs(d)}
                  </button>
                ))}
              </span>
              <button onClick={freeze} disabled={!covers(t) || still !== null || searching !== null}
                title="Tie a picture to the log by hand: pick a picture you can recognise in the plots or on the map (take-off, a sharp turn, landing), hold it, move the flight's clock to that moment and confirm. Doing this for a second picture, at least 20 seconds away in the video, also corrects a video clock that runs fast or slow.">
                Hold this picture…
              </button>
              <span className="find-place" role="group">
                <button onClick={() => findPlace(null)} disabled={searching !== null || progress !== null}
                  title={video.has_audio
                    ? "Look for where this video belongs by comparing it with the log: the sound of the motors against the motor outputs, and how the picture moves against how the craft turns. The surer of the two is taken."
                    : "Look for where this video belongs by comparing how the picture moves with how the craft turns in the log."}>
                  Find its place
                </button>
                {video.has_audio && (
                  <select value="" aria-label="Find its place by one method" disabled={searching !== null || progress !== null}
                    onChange={(e) => e.target.value && findPlace(e.target.value as SyncMethod)}>
                    <option value="">by…</option>
                    <option value="audio">its sound</option>
                    <option value="motion">its picture</option>
                  </select>
                )}
              </span>
              <button className="link" onClick={reset} disabled={!canReset}
                title="Take back the placement: first to where the video belongs (the camera's time, or right after the video before it), then to the start of the flight">Reset</button>
              <span className="spacer" />
              <span className="muted small">{video.name} · {video.width}×{video.height} · {video.fps.toFixed(1)} fps</span>
              <button className="link" disabled={exporting !== null}
                onClick={() => setExportChoice(exportChoice ? null : { what: "one", from: 0, to: video.duration_s, privacy: false, height: 0 })}
                title="Save this video with the flight's telemetry drawn over it: a small map with the track, height, speed, battery, flight mode and events">
                Export with telemetry…
              </button>
              <button className="link" onClick={attach} disabled={progress !== null}>Add another…</button>
              <button className="link" onClick={removeVideo}>Detach</button>
            </div>
          )}

          {exportChoice && video && (
            <div className="export-choice">
              <div className="row">
                <strong>Export with telemetry</strong>
                <label className="check">
                  <input type="radio" name="export-what" checked={exportChoice.what === "one"} onChange={() => setExportChoice({ ...exportChoice, what: "one" })} />
                  {videos.length > 1 ? "This video" : "The whole video"} ({clock(video.duration_s)})
                </label>
                <label className="check">
                  <input type="radio" name="export-what" checked={exportChoice.what === "part"} onChange={() => setExportChoice({ ...exportChoice, what: "part" })} />
                  A part of it
                </label>
                {videos.length > 1 && (
                  <label className="check" title="One file with all of this flight's videos, one after another in the order they come in the flight. It has the size of the first; the others are fitted into that with their shape kept.">
                    <input type="radio" name="export-what" checked={exportChoice.what === "all"} onChange={() => setExportChoice({ ...exportChoice, what: "all" })} />
                    All {videos.length} videos as one ({clock(videos.reduce((sum, v) => sum + v.duration_s, 0))})
                  </label>
                )}
              </div>
              {exportChoice.what === "part" && (
                <div className="row">
                  <span>From <strong>{preciseClock(exportChoice.from)}</strong> to <strong>{preciseClock(exportChoice.to)}</strong> of the video
                    ({clock(Math.max(0, exportChoice.to - exportChoice.from))})</span>
                  <button onClick={() => setExportChoice({ ...exportChoice, from: inVideo(t) })} disabled={!covers(t)}
                    title="Go to where the part should begin, then press this">Start here</button>
                  <button onClick={() => setExportChoice({ ...exportChoice, to: inVideo(t) })} disabled={!covers(t)}
                    title="Go to where the part should end, then press this">End here</button>
                </div>
              )}
              <div className="row overlay-widgets">
                <span>Show</span>
                {overlay.widgets.map((w, i) => (
                  <span key={w.kind} className="overlay-widget">
                    <label className="check">
                      <input type="checkbox" checked={w.on}
                        onChange={(e) => setOverlay({ ...overlay, widgets: overlay.widgets.map((x, j) => (j === i ? { ...x, on: e.target.checked } : x)) })} />
                      {WIDGET_NAMES[w.kind]}
                    </label>
                    <select value={w.anchor} disabled={!w.on} aria-label={`Where the ${WIDGET_NAMES[w.kind].toLowerCase()} goes`}
                      onChange={(e) => setOverlay({ ...overlay, widgets: overlay.widgets.map((x, j) => (j === i ? { ...x, anchor: e.target.value as Anchor } : x)) })}>
                      {ANCHORS.map(([value, name]) => <option key={value} value={value}>{name}</option>)}
                    </select>
                  </span>
                ))}
              </div>
              <div className="row">
                <label className="check">Read-outs
                  <select value={overlay.size} onChange={(e) => setOverlay({ ...overlay, size: Number(e.target.value) })}>
                    <option value={0.75}>small</option>
                    <option value={1}>standard</option>
                    <option value={1.35}>large</option>
                  </select>
                </label>
                <button className="link" onClick={() => setOverlay(standardOverlay())}>Standard layout</button>
                <label className="check" title="Only the last step, encoding, moves to the graphics card; reading the video and laying the read-outs over it stays on the processor. On many machines that makes no export faster, and on some slower: try one export each way. If the card cannot do it, the processor does it anyway.">
                  <input type="checkbox" checked={overlay.hardware} onChange={(e) => setOverlay({ ...overlay, hardware: e.target.checked })} />
                  Encode on the graphics card
                </label>
              </div>
              <div className="row">
                <label className="check">Size
                  <select value={exportChoice.height} onChange={(e) => setExportChoice({ ...exportChoice, height: Number(e.target.value) })}>
                    <option value={0}>as the original</option>
                    <option value={1080}>1080 lines at most</option>
                    <option value={720}>720 lines at most</option>
                  </select>
                </label>
                <label className="check" title="For videos you share: the take-off point is not marked on the map, and what the camera wrote into the file about place, time and itself is left out. The map never shows streets or coordinates, only the shape of the track.">
                  <input type="checkbox" checked={exportChoice.privacy} onChange={(e) => setExportChoice({ ...exportChoice, privacy: e.target.checked })} />
                  Leave out what tells where it was filmed
                </label>
                <span className="spacer" />
                <button className="primary" onClick={startExport}>Choose a file and export…</button>
                <button onClick={() => setExportChoice(null)}>Cancel</button>
              </div>
            </div>
          )}
          {exporting && (
            <div className="export-choice export-progress" role="status">
              <strong>Exporting with telemetry</strong>
              <progress value={exporting.fraction} max={1} />
              <span className="percent">{Math.round(exporting.fraction * 100)}%</span>
              <button onClick={() => api.cancelJob(exporting.job_id)} disabled={exporting.job_id === 0}>Cancel</button>
            </div>
          )}
          {exported && <p className="muted small">{exported} <button className="link" onClick={() => setExported(null)}>Dismiss</button></p>}

          {guess && video && (
            <p className="banner guess">
              No place stood out clearly enough to put the video there ({Math.round(guess.confidence * 100)}% sure).
              The best guess, by its {guess.method === "audio" ? "sound" : "picture"}, is that it starts
              at <strong>{preciseClock((guess.offset_us - flight.first_t_us) / 1e6)}</strong> of the flight.{" "}
              <button className="link" onClick={() => { setSearched(null); place((guess.offset_us - flight.first_t_us) / 1e6); }}>Put it there</button>{" "}
              <button className="link" onClick={() => setSearched(null)}>Dismiss</button>
            </p>
          )}

          <ul className="events replay-events">
            {shownEvents.map((e) => (
              <li key={e.event_id} className={`sev${e.severity} ${e.kind} ${e === current ? "current" : ""}`}>
                <button className="when link" onClick={() => seek(e.t_s)} title="Go to this moment">{clock(e.t_s)}</button>
                <span className="icon" aria-hidden>{EVENT_ICON[e.kind]}</span>
                <span>{e.text ?? e.kind}</span>
              </li>
            ))}
          </ul>
          <button className="link" onClick={() => setAllEvents(!allEvents)}>
            {allEvents ? "Hide log messages" : "Show log messages too"}
          </button>
        </div>

        <div className={`resizer ${dragging ? "dragging" : ""}`} role="separator" aria-orientation="vertical"
          aria-label="Width of the plots" aria-valuenow={plotsWidth} tabIndex={0}
          title="Drag to resize; double-click to reset"
          onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); setDragging(true); }}
          onPointerMove={(e) => {
            if (!dragging || !body.current) return;
            // The plots column ends at the body's right edge, inside its padding.
            const box = body.current.getBoundingClientRect();
            const padding = parseFloat(getComputedStyle(body.current).paddingRight) || 0;
            resizeTo(box.right - padding - e.clientX);
          }}
          onPointerUp={() => setDragging(false)}
          onPointerCancel={() => setDragging(false)}
          onDoubleClick={() => resizeTo(480)}
          onKeyDown={(e) => {
            // The stop is for the page's own arrow keys, which step through the flight.
            if (e.key === "ArrowLeft") { e.stopPropagation(); resizeTo(plotsWidth + 40); }
            if (e.key === "ArrowRight") { e.stopPropagation(); resizeTo(plotsWidth - 40); }
          }} />
        <div className="replay-right" style={{ width: clampWidth(plotsWidth) }}>
          <div className="side-tabs" role="tablist" aria-label="Beside the replay">
            <button role="tab" aria-selected={side === "plots"} onClick={() => showSide("plots")}>Plots</button>
            <button role="tab" aria-selected={side === "analysis"} onClick={() => showSide("analysis")}>Analysis</button>
          </div>
          <div className="side-body">
            {/* The plots stay as they are underneath: their zoom and layout survive a look at the analysis. */}
            <div className="side-plots" inert={side !== "plots"}>
              <PlotStack flightId={flightId} autopilot={flight.autopilot ?? ""} duration={duration} now={t} events={events}
                videoRange={video ? [start, start + videoLength] : null} onSeek={seek} />
            </div>
            {side === "analysis" && (
              <div className="side-analysis" role="tabpanel" aria-label="Analysis">
                <AnalysisPanel flightId={flightId} duration={duration} now={t} onSeek={seek} />
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
