# ZipFlight MVP: High-Level Design

Status: draft 2, 2026-11-29
Scope: phase 1 (MVP) of the product concept. Desktop only, fully offline.
Companion documents: [LLD.md](LLD.md), [MVP_PLAN.md](MVP_PLAN.md).

## 1. Purpose

A desktop app that keeps every flight's logs, videos, GPS track and drone configuration together,
replays them in sync, and exports a video with telemetry burned in.

The MVP proves one thing: a pilot can drop a log and a video into the app and get a synced,
searchable flight record in under a minute, with no account and no network.

## 2. Scope

| In the MVP | Not in the MVP |
|---|---|
| Import ArduPilot `.bin` and PX4 `.ulg` | Betaflight, INAV, DJI, `.tlog` |
| Import any video file ffmpeg can read | Live capture from a video or MAVLink stream |
| Automatic video-to-log sync with manual nudge | Multi-camera editing |
| Library: list, map, search, tags, notes, event badges and filter | Cloud, accounts, sharing |
| Vehicle profiles and parameter snapshots with diff | MCP server, AI analysis, simulation |
| Replay: video, map and plots on one timeline | Ground-control features |
| Video export with mini-map, altitude, speed, battery, captions | Full studio (effects, themes, YouTube upload) |
| Linux first, then Windows and macOS builds | Android and iOS |

## 3. Design goals

1. **Offline by default.** No network calls in the MVP. Map tiles are optional and cached.
2. **Open data.** The library is a plain folder. Telemetry is Parquet, the catalog is one DuckDB file,
   originals are kept untouched. A user can read everything without the app.
3. **Never lose an original.** Imports copy or reference source files and verify a content hash.
4. **Fast on large logs.** A 30-minute log at high logging rates (hundreds of MB) imports in under 60 s
   and plots at interactive speed.
5. **Reusable core.** All logic lives in Rust crates with no dependency on Tauri, so a later
   live recorder, CLI, MCP server or mobile shell can reuse it.

## 4. Architecture

```mermaid
flowchart LR
  subgraph UI["WebView (React + TypeScript)"]
    LIB[Library screen]
    FL[Flight screen: video, map, plots]
    VEH[Vehicles screen]
    EXP[Export dialog]
  end

  subgraph SHELL["Tauri 2 shell (Rust)"]
    CMD[Commands and events]
    JOBS[Job runner]
  end

  subgraph CORE["Core crates (Rust, no Tauri)"]
    ING[zf-ingest: log parsers]
    MODEL[zf-model: types, canonical signals]
    STORE[zf-store: DuckDB catalog, Parquet, files]
    SYNC[zf-sync: video-log alignment]
    MEDIA[zf-media: ffmpeg probe, proxy, encode]
    REND[zf-render: overlay drawing]
  end

  subgraph DISK["Library folder"]
    DB[(catalog.duckdb)]
    PQ[(telemetry *.parquet)]
    ORIG[(original logs and videos)]
    PROXY[(video proxies, thumbnails)]
  end

  FF[[ffmpeg / ffprobe sidecar]]

  UI <-- IPC --> CMD
  CMD --> JOBS
  CMD --> STORE
  JOBS --> ING --> MODEL
  JOBS --> SYNC
  JOBS --> MEDIA --> FF
  JOBS --> REND --> MEDIA
  ING --> STORE
  STORE --> DB
  STORE --> PQ
  STORE --> ORIG
  MEDIA --> PROXY
```

### 4.1 Components

| Component | Responsibility |
|---|---|
| **Frontend** | Screens, timeline, plots, map. Holds no business logic and never touches files directly. |
| **Tauri shell** | Exposes typed commands, emits progress events, runs long jobs off the UI thread, owns app config. |
| **zf-model** | Shared types: flight, vehicle, message, canonical signals, time model, errors. |
| **zf-ingest** | Streaming parsers for `.bin` and `.ulg` behind one trait. Maps firmware-specific messages to canonical signals. |
| **zf-store** | Library folder layout, DuckDB schema and migrations, Parquet writing, queries with downsampling. |
| **zf-sync** | Estimates the offset between a video and its log, with a confidence score. |
| **zf-media** | Wraps ffprobe and ffmpeg: metadata, audio extraction, proxy and thumbnail generation, final encode. |
| **zf-render** | Draws overlay frames (map, gauges, captions) for export. |
| **zf-cli** | Thin command-line front end over the same crates, used for tests and batch import. |

## 5. Data architecture

Three stores, each used for what it is good at.

| Store | Holds | Why |
|---|---|---|
| `catalog.duckdb` | Flights, vehicles, parameters, events, tags, notes, file index | One file, SQL search, joins across flights |
| Parquet per flight and message type | Full-rate telemetry | Columnar and compressed; DuckDB queries it in place |
| Plain files | Original logs and videos, proxies, thumbnails | Nothing to convert, nothing to lose |

MCAP is an **export format**, not the primary store. The existing `ap2mcap.py` behaviour becomes
"Export flight as MCAP" for Foxglove users.

Time model: every sample carries `t_us`, the autopilot's own clock in microseconds since boot, as logged. UTC is derived
from GPS time when available and stored per flight as an offset. A video is placed on the flight
timeline by `offset_us` and an optional drift factor.

## 6. Main flows

### 6.1 Import

1. User drops files or a folder on the window.
2. Shell hashes each file and skips known ones.
3. Files are grouped into flights: one log is one flight; videos attach to the log they overlap or sit beside.
4. Parser streams the log into Parquet and extracts the summary: start time, duration, track,
   distance, maximum altitude and speed, battery use, firmware, board, parameters, events.
5. Vehicle is matched by board id and frame parameters, or created.
6. For each video: probe, make proxy and thumbnail, run sync.
7. Catalog rows are written in one transaction. UI updates from progress events.

### 6.2 Replay

The HTML video element is the master clock. The frontend maps video time to `t_us`, moves the map
marker and the plot cursor, and asks the backend for series data downsampled to the plot's pixel width.
Flights without video use a timer as the clock.

### 6.3 Export

1. User picks a time range, a layout preset and quality.
2. Backend loads the needed signals at output frame rate.
3. `zf-render` draws transparent overlay frames and pipes them to ffmpeg.
4. ffmpeg composites overlay on the source video and encodes. Progress is reported per frame.

## 7. Technology choices

| Area | Choice | Alternatives considered | Reason |
|---|---|---|---|
| Shell | Tauri 2 | Electron, Qt, egui | Small binaries, Rust backend, web UI skills; proven with DuckDB by Open DroneLog |
| Frontend | React + TypeScript + Vite | Svelte, Solid | Largest pool of components; team familiarity matters more than size here |
| Plots | uPlot | ECharts, Plotly | Handles hundreds of thousands of points smoothly; small |
| Map | MapLibre GL JS | Leaflet, Cesium | Vector rendering, offline tile cache, free |
| Catalog | DuckDB (`duckdb` crate, bundled) | SQLite | Reads Parquet directly, fast analytics; SQLite would need a separate telemetry engine |
| Telemetry | Parquet (zstd) via `arrow`/`parquet` crates | MCAP, raw `.bin` on demand | Columnar reads for plots, open, small |
| Video | ffmpeg and ffprobe as sidecar processes | GStreamer bindings, pure-Rust codecs | Reads every camera format; a GPL build with x264 and x265, which the AGPL app licence allows |
| Overlay drawing | `tiny-skia` + `cosmic-text` | Headless webview capture, ASS subtitles | Deterministic, fast, no browser needed |
| Hashing | BLAKE3 | SHA-256 | Speed on multi-GB videos |

## 8. Cross-cutting concerns

- **Concurrency.** One DuckDB connection pool owned by `zf-store`; a single writer task serialises
  writes. Parsing and encoding run in a job runner with a small worker pool and cancellation.
- **Errors.** Core crates return typed errors. The shell converts them to `{code, message, detail}`
  for the UI. A failed import never leaves a half-written flight: files are written to a staging
  directory and renamed at commit.
- **Security.** Tauri capabilities allow only the declared commands. File access is limited to the
  library root and paths the user picks. No remote content is loaded in the webview.
- **Privacy.** Nothing leaves the machine. Crash logs stay local.
- **Migrations.** The catalog carries a schema version; migrations run at start-up after a backup copy.
- **Logging.** `tracing` to a rotating file in the app data directory.

## 9. Licence

Decided on 2026-11-29: the desktop app is open source under **AGPL-3.0-or-later**.

- All crates and the frontend carry the AGPL licence header and an SPDX identifier.
- ffmpeg ships as a GPL build with x264 and x265. Each release includes ffmpeg's licence texts and
  a link to the exact source and build script.
- Dependencies must be AGPL-compatible (MIT, Apache-2.0, BSD, MPL-2.0, LGPL). `cargo deny` and a
  licence check for npm packages enforce this in CI.
- Contributors sign a contributor licence agreement, so the project can offer other terms later.
- The ZipFlight name and logo are trademarks and are not licensed with the code.
- The future cloud backend is a separate code base and is outside this design. Paid features live
  there, never behind a switch in the desktop app.

## 10. Risks and spikes

| Risk | Impact | Spike or mitigation |
|---|---|---|
| Video playback in WebKitGTK on Linux depends on installed GStreamer codecs | Replay may not play H.264 on some distros | Works on the test workstation with Tauri 2.13 (decision 0001). Fallback: VP9/WebM proxies. Verify packaged builds in M7 |
| GPL obligations for the bundled ffmpeg | Non-compliant releases | Reproducible ffmpeg build in CI; ship licence texts and a link to the exact source with every release |
| Sync accuracy without usable audio (many DVRs record none) | Wrong alignment | Confidence score, always-available manual nudge, second method based on image motion vs gyro |
| PX4 ULog parser maturity in Rust | Extra work | Evaluate existing crates in the spike; the format is documented and can be implemented in-house |
| DuckDB file growth and single-writer model | Slow writes during big imports | Keep telemetry out of the catalog; batch catalog writes |
| NFS-hosted libraries | File locking problems with DuckDB | Detect network file systems and warn; recommend a local library |

## 11. What carries forward

The core crates are written so later phases add shells, not rewrites:

- a live recorder (MAVLink and video stream) feeds the same ingest sink;
- an MCP server and CLI call the same store queries;
- cloud sync uploads the same Parquet and catalog rows;
- a mobile shell reuses the crates through Tauri's Android target.
