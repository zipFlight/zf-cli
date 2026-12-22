# ZipFlight MVP: Plan

Status: draft 2, 2026-11-29
Design references: [HLD.md](HLD.md), [LLD.md](LLD.md).

Effort figures are estimates for one experienced developer working full time. They are planning
guesses, not commitments. Total: about 14 weeks.

## Milestones

| # | Milestone | Weeks | Done when |
|---|---|---|---|
| M0 | Spikes and skeleton | 1.5 | Risks below are answered; workspace builds; CI runs |
| M1 | Ingest and store | 3 | `zf-cli import` turns `.bin` and `.ulg` into a library that passes golden tests |
| M2 | Library UI | 2 | Drag-and-drop import, flight list, filters, event badges and event filter, map of tracks, tags and notes |
| M3 | Replay | 2.5 | Video, map marker and plots move together; plot presets; events list |
| M4 | Sync | 1.5 | Audio and motion methods; confidence shown; manual lock |
| M5 | Vehicles and configs | 1 | Vehicle profiles, config history, parameter diff between flights |
| M6 | Video export | 2 | MVP overlay preset exports at real time or faster; MCAP export |
| M7 | Packaging and beta | 1 | AppImage and `.deb`; Windows MSI; ten outside testers importing their own flights |

## M0 status (2026-11-30)

| Item | Status |
|---|---|
| Workspace skeleton, `zf-*` crates, `zf` CLI | Done; `cargo test`, `clippy` and `fmt` pass |
| Tauri app shell and React frontend | Done; runs on the Linux workstation and shows log probe results (Tauri 2.13, Rust 1.92 or newer) |
| AGPL `LICENSE`, `CONTRIBUTING.md`, `deny.toml` | Done; `cargo deny` not yet run |
| CI workflow | Written as `ci/github-ci.yml`; move it to `.github/workflows/ci.yml` |
| Spike 1: video in the Linux webview | Done: [decision 0001](decisions/0001-video-webview.md) |
| Spike 2: ffmpeg GPL build | Done for Linux in M7 (`tools/build-ffmpeg.sh`); Windows open |
| Spike 3: log parser crates | Done: [decision 0003](decisions/0003-log-parsers.md) |
| Spike 4: DuckDB over Parquet | Done: [decision 0004](decisions/0004-duckdb-parquet.md) |
| Spike 5: overlay throughput | Done: [decision 0005](decisions/0005-overlay-rendering.md) |

## M1 status (2026-11-30)

| Item | Status |
|---|---|
| ArduPilot parser with scaling, units, instances, validated resync | Done; identical to pymavlink on four BFQ logs and the pymavlink sample |
| Event extraction for ArduPilot (modes, arming, failsafes, errors, crash, text) | Done for Copter, Plane and Rover mode tables; built into the code, not yet TOML tables |
| `zf inspect <log> [--json]` and `tools/check_parser.py` | Done |
| PX4 reader on the `px4-ulog` crate | Done; identical to pyulog (rows, instances, sums of every numeric field, parameters) on 10 sample logs from PX4 v1.6 to v1.15, checked with `tools/check_px4.py` |
| PX4 events (mode, arming, failsafe from `vehicle_status`; log lines), vehicle facts, canonical signals | Done; not yet seen on a real PX4 flight of our own |
| Parquet sink, min/max levels, summary sink | Done; one parse feeds both sinks |
| Library layout, DuckDB schema v1, staged import, `zf import / list / verify` | Done; four BFQ logs (88 MB) import in 1 to 2 s each, telemetry takes about 70% of the log's size |
| Canonical `signals.parquet` (10 Hz merged signals) | Done for ArduPilot; about 0.8 MB for a 30-minute flight |
| Date for flights without GPS time | Done: `--date`, else a date in the file's path; marked as estimated |
| Schema migrations, `zf import --reimport`, `zf remove` | Done; schema version 2 |

## M2 status (2026-11-30)

| Item | Status |
|---|---|
| Queries: flight list with filters and sort, flight detail, events, edit, overview, vehicles (`zf-store/src/query.rs`) | Done, tested |
| Tauri commands and import job with progress, cancel and `library://changed` | Done; compiles and passes clippy, not yet run by hand |
| Library screen: table, track thumbnails, event badges, search, vehicle, date and flag filters, sort | Done |
| Import from the app: files, folders, drag and drop; result summary with reasons for failures | Done |
| Flight panel: title, rating, place, notes, statistics, track, overview plots with event ticks, event list, remove | Done |
| Settings: library folder, copy or link, theme (system, light, dark), units (metric with m/s or km/h, imperial) | Done |
| Tags: edit on the flight, shown in list and cards, filter and search by tag | Done |
| Card view with sort menu; resizable flight panel | Done |
| `--reimport` keeps title, notes, place, rating and tags | Done |
| Map of all tracks, click to select, "List flights in this area" filter | Done. Background is optional and off by default: plain surface, or a street map from OpenFreeMap through MapLibre GL, with fall-back to plain when the server cannot be reached. No tile cache of our own yet; the webview's cache is all there is |
| Height-profile thumbnails for flights without a GPS track (schema version 3, filled in for older flights when the library opens) | Done |
| Types exported with `specta`; TanStack Query and Zustand | Not used so far: types are written by hand in `app/src/api.ts`, state is plain React. To revisit when the flight page (M3) adds the playback clock |

## M3 status (2026-12-01)

| Item | Status |
|---|---|
| `zf-media`: probe, playback copy (H.264, scaled down to a chosen height, 1080 by default, keyframe every second, no B-frames, frames kept at their own times), thumbnail; progress and cancel | Done; tested against ffmpeg 6.1 here, version switch for 4.4 covered by a unit test only |
| Videos in the library: schema version 4, attach in two phases (encode without holding the library, then record), placement on the timeline, detach, kept across `--reimport`; `zf video` | Done, tested |
| First placement from the camera's clock against the flight's GPS time | Done; a clock that puts the video wholly outside the flight is not believed; flights without GPS time start the video with the log until it is placed by hand |
| Replay page: video, shared clock, scrubber with video extent and event ticks, plots with playback line and click-to-seek, event list with seek, speed, keyboard | Done in a first form; checked in a browser on sample data |
| Placing a video by hand: nudges and "Picture is now" | Done; stands in for M4's automatic sync |
| Video thumbnail with a play mark as the flight's picture in table and cards | Done |
| Plot stack: any logged numeric series (`series_index`, `series_get` with one min/max bucket per pixel of the visible range), up to 6 series per plot, wheel zoom, drag pan, follow playback, presets on the canonical signals, picker by message type, field and instance, plots remembered per autopilot | Done; queries take 9 to 15 ms on a 28-minute log; checked in a browser on sample data. Plots share the height of the panel (one plot fills it) and each can be dragged taller. Not yet: saving named presets, a value axis fixed by the user, reordering plots |
| Map on the replay page for flights with positions: whole track faint, flown part clear, marker pointing along the logged yaw, Follow and Fit track, click on the track to seek; shown alone, or with the video as large view and corner view that can be swapped | Done; positions and yaw come from `series_get` on the canonical signals at about 4 per second of flight; checked in a browser on sample data and against logs 67 and 78 for the data |
| Mode bands above the scrubber: one stretch per flight mode, named, a colour per mode (first six), click to seek | Done |
| Several videos per flight in the player: the one covering the moment is shown and the player changes over while playing; a chooser keeps one on screen (for two cameras); all extents on the scrubber; "Add another…" | Done; checked in a browser with two copies of a real clip. Two videos at once (side by side) is not built |
| Order of a flight's videos (schema 5, `videos.seq`): a video the camera's clock puts inside the flight is held there, one placed by hand is held there, any other follows the video before it, so clips without a usable time play one after another as attached. ◀ ▶ move a video in the order; Reset goes back in two steps (where it belongs, then the start of the flight); progress of the playback copy shows over the stage in every view | Done. Open: setting the start time of a flight without GPS in the app (today only `zf import --date … --reimport`), which is what lets camera clocks place videos on such flights |


## M4 status (2026-12-01)

| Item | Status |
|---|---|
| `zf-sync`: correlation of two signals at every shift (own FFT, no new dependency), scored on the overlapping part, place between samples, confidence from the best place against its nearest rival and its own strength | Done; 9 tests with known offsets |
| `zf-media`: how much the picture changes (10 a second) and how loud the sound is between 100 and 2000 Hz (50 a second), read from the playback copy | Done |
| `zf-store::sync`: the log's side from the canonical signals (turn rate from attitude; ESC speed, else motor outputs, else throttle), plan / find / record, `sync_method` `audio` or `motion` with `sync_conf`; a camera clock inside the flight limits the search to 5 minutes around it | Done; end-to-end test recovers a known start within 0.1 s by picture and by sound, and leaves an unrelated video alone |
| `zf sync <flight> [--method auto\|audio\|motion] [--always]` | Done |
| App: "Find its place" on the replay page, progress with Cancel, placed only when at least 50% sure, otherwise the best guess is offered | Done; checked in a browser on sample data |
| Tying a picture to the log by hand: hold a picture, move the flight's clock to the moment it shows, confirm. One tie places the video; two, at least 20 s apart in the video, also set `drift_ppm` (refused beyond 2%). Playback, the scrubber and the layout of following videos use the rate. Replaces "Picture is now" | Done (2026-12-02); checked in a browser with a real clip |
| Search on attach, with a setting (on by default); places only on a confident result | Done (2026-12-02) |
| Trying the search on real flight pairs; finding the clock rate automatically (first and last part of a long video searched separately) | Open. The only real pair so far (flight 83 with a 35 s clip at about 1 frame a second) is too little to place: 6% sure, correctly not placed. Real aerial video expected the week of 2026-12-07 |

## M5 status (2026-12-02)

| Item | Status |
|---|---|
| Vehicle matching at import by the flight controller's id | Done since M1 |
| Reassign: a flight can be moved to another vehicle (flight panel); kept when the flight is imported again (`flights.vehicle_by_user`) | Done |
| Merge: one vehicle into another; an alias (`vehicle_aliases`, schema 6) sends later logs from the merged controller to the survivor | Done |
| Vehicles page: name, kind, frame, notes, flights and flight time, new vehicle by hand, remove when empty | Done; checked in a browser on sample data |
| Parts list: import of `vehicle_components.json` (ArduPilot Methodic Configurator), shown one card a part | Done; the layout of the cards is generic, not checked against many real files |
| Config history per vehicle (configs its flights used, by date), parameters changed from the one before, diff of any two, all parameters of one | Done; on the five real logs it shows three configs with the two failsafe and the two compass changes between them |
| Export of a config as `.param` (`NAME,value`, values at 32-bit width, without self-adjusting parameters) | Done. Not yet: the QGroundControl `.params` layout for PX4 |
| Vehicle photos: copies in `vehicles/<vehicle_id>/` (schema 7, `vehicle_photos`), the first shown in the vehicle list, "Make first", remove, enlarge; they follow a merge | Done; no thumbnails are made, the list shows the photo itself scaled down |
| A config's flights: the flight count in the history opens the library filtered to that config (`FlightFilter.config_id`) | Done |
| `zf vehicles`, `zf configs <vehicle>`, `zf diff <config> <config>`, `zf export-params <config> [-o file]`, `zf move <flight> <vehicle>`, `zf merge-vehicles <from> <into>` | Done; tried on the real logs |

## M6 status (2026-12-02)

| Item | Status |
|---|---|
| `zf-render`: layout preset format (JSON: widgets with an anchor and a size; widgets at one anchor stack) and the six widgets: map with track, flown part, position and heading; height; speed; battery; flight mode; captions for warnings, mode changes and markers. Widgets with nothing logged are left out | Done; 3 tests, and `cargo run -p zf-render --example frame` draws a sample frame |
| Text: `fontdue` with DejaVu Sans Bold built in (licence in `crates/zf-render/assets/`); `cosmic-text` was not needed | Done |
| Pipeline: overlay frames as raw RGBA into ffmpeg, laid over the original video (the playback copy when the original is gone), H.264 `veryfast` CRF 20, sound copied, progress and cancel, no half-written file after a cancel or failure | Done; end-to-end test |
| Options: part of the video, size limit, units, privacy (take-off point not marked; metadata of the source left out) | Done |
| `zf export <flight> -o out.mp4 [--video n] [--from s] [--to s] [--privacy] [--units …] [--max-height n] [--layout file.json] [--hardware]` | Done; tried on flights 67 and 83 with the real camera clip |
| App: "Export with telemetry…" on the replay page, with start and end marks, size, privacy, progress and Cancel | Done; checked in a browser on sample data |
| The size a video is shown at (a phone held upright stores its picture turned; pixels need not be square) is what probing reports and what an export keeps; a picture of another shape is fitted in on black, never stretched | Done (found in testing: an upright phone video came out squeezed) |
| All of a flight's videos as one file (`zf export --all`, "All N videos as one"): parts made alike, then joined without encoding again; sound for all, silence where a video has none | Done; end-to-end test |
| Encoder: `libx264` unless asked otherwise. With `--hardware` / "Encode on the graphics card", a graphics card's where ffmpeg has one that works (NVENC, VideoToolbox, Quick Sync, VAAPI, tried in that order with a short trial encode); if it fails on the real export the export is made again on the processor, and for a joined export all parts are | Done. Off by default since the first trial on real hardware (1080 by 1920, VAAPI): 2.4 to 3.4 times real time against 3.2 to 4.1 with `libx264`, because decoding and laying the overlay over the picture stay on the processor and the pictures must then be sent to the card. NVENC, Quick Sync and VideoToolbox are untried |
| Unoptimised builds (`tauri dev`): the crates that work through every sample or pixel are optimised there too (`[profile.dev.package.*]` in `Cargo.toml`); drawing overlay frames was about 5 times slower without | Done; found when an export from the app took twice as long as from the CLI |
| Layout in the app: which of the six read-outs to show, the place of each (six places), their size (small, standard, large), "Standard layout"; kept between runs | Done; checked in a browser on sample data and with `--layout` on the real clip |
| MCAP export (`zf mcap <flight> -o out.mcap [--videos] [--no-log]`, "Export as MCAP…" on the flight panel): every logged message as JSON on `/<autopilot>/<TYPE>` in time order, `/gps`, `/tf` and `/log` in Foxglove's schemas, videos as `foxglove.CompressedVideo` when asked, the original log, parameters and components attached. Own writer (`mcap_file.rs`): the `mcap` crate would have rebuilt DuckDB | Done; end-to-end test; flight 67 (524,036 messages, 50.7 MB with the log, about 1 s) read back with the reference Python reader, checksums included (`tools/check_mcap.py`). Opened and shown correctly in Foxglove (2026-12-02) |
| Speed on real 1080p and 4K footage | Open. Only measured so far: the 1024 by 768 clip at about 1 frame a second, which says nothing about speed |
| Still open in layouts: drawing a layout by dragging on a preview, saving several named ones, widgets beyond the six | Postponed to the beta (2026-12-02) |
| An export from the app takes about twice as long as the same from `zf` (44 s of 1080 by 1920: the bar stands still near 70% and again at 99%; from `zf` only briefly at 99%). Not the unoptimised build: that was fixed and changed nothing | Open, postponed (2026-12-02). To look at first: what the two pauses are (the pipe to ffmpeg filling, or the app's process being held up), with times written per stage |

## M7 status (2026-12-02)

| Item | Status |
|---|---|
| ffmpeg to ship: `tools/build-ffmpeg.sh` builds `ffmpeg` and `ffprobe` from sources pinned by commit (FFmpeg 7.1.6, x264 stable): GPL, static but for the C library, all of ffmpeg's own decoders, demuxers and filters, only the encoders and formats ZipFlight writes. 23 MB each. This closes spike 2 for Linux | Done; all media and store tests pass against it (built on Ubuntu 24.04, glibc 2.39: build on the oldest system to support). No x265 (nothing here encodes HEVC; decoding it is ffmpeg's own), no zlib (so no PNG), no graphics-card encoders |
| The app finds them: `ZF_FFMPEG` / `ZF_FFPROBE`, else `zipflight-ffmpeg` / `zipflight-ffprobe` beside the program, else `ffmpeg` / `ffprobe` on the `PATH`. The names carry the prefix because a `.deb` puts them in `/usr/bin` | Done |
| Bundle: `npm run bundle` in `app/` (notices, then `tauri build` with `tauri.bundle.conf.json`, which adds the two programs, `LICENSE`, `THIRD-PARTY-NOTICES.md`, the GPL text and `FFMPEG-BUILD.txt`). `tauri dev` and plain builds do not need the programs built | `.deb` built in the sandbox: 52 MB, depends on the GStreamer plugins that play H.264. Builds on the workstation too. **The `.deb` is not installed anywhere yet.** The program started straight from the build folder cannot play video: Tauri's GStreamer plugin for `asset:` addresses is put in place by `tauri dev` and by the installers only. AppImage: linuxdeploy's GStreamer step needs `patchelf` installed |
| Third-party notices: `tools/notices.py` writes `THIRD-PARTY-NOTICES.md` from `Cargo.lock` and the app's JavaScript packages, with the licence texts found in their sources; `--check` fails on a licence `deny.toml` does not allow or a stale file, and runs in CI | Done here (479 crates, 31 JavaScript packages, all allowed). The file itself is to be written on the machine that has the repository's `Cargo.lock` and committed |
| First-run library setup | Was done in M2: the app asks for a folder and offers `~/ZipFlight` |
| Pipelines (repository `github.com/zipFlight/zf-cli`): `ci/github-ci.yml` (format, lints, tests, licences and notices, app type check and lints) and `ci/github-release.yml` (a tag `v*` builds `.deb`, AppImage, Windows `.msi` and `zf` for both, with checksums, into a draft release; started by hand it keeps them as artifacts). To be copied into `.github/workflows/` by hand: that folder cannot be written from the assistant's side | First run of CI (2026-12-02) failed on a licence of a build-only dependency and on a lint that the newest stable Rust added; both fixed, and the pipelines now use Rust 1.97.0, the version the code is checked with (`RUSTUP_TOOLCHAIN`), so that a new stable cannot stop them. The release pipeline has not run yet |
| Windows: `tools/build-ffmpeg.sh` runs under MSYS2 MinGW and makes `.exe` files; ffmpeg is started without a console window | Written blind: nothing of it could be compiled or run in the sandbox. Expect fixes after the first run of the release pipeline. Known gap: the asset scope names Linux folders and the home folder only, so a library or video on another drive will not play |
| Release pipeline ran through (2026-12-03): `.deb` and AppImage install and work, the Windows `.msi` installs and the app and `zf` start there. After that run: actions moved to the versions that run on Node 24, the Windows ffmpeg build moved from MINGW64 to UCRT64 | The two changes after the run are untried |
| Windows 11 without the Visual C++ runtime (2026-12-21): the app and `zf` stopped with "VCRUNTIME140.dll / VCRUNTIME140_1.dll / MSVCP140.dll was not found"; they started on a Windows 10 that had the runtime from other programs. Fix: the runtime is linked into the programs (`.cargo/config.toml`, `+crt-static` for Windows; kept as `ci/cargo-config.toml` to copy, because `.cargo/` cannot be written from the assistant's side), and the release pipeline checks what the built programs ask Windows for (`tools/check-windows-programs.py`) | Written blind: nothing of it was built on Windows. The checker itself was tried on other Windows programs |
| Version in one step (2026-12-22): release v0.2.1 was tagged with 0.2.0 still in the source, so its installers are named `_0.2.0_` and the app reports 0.2.0. `tools/set-version.sh <version>` now writes the number everywhere, and the release pipeline stops at once when the tag and the source disagree (`--check`) | Script tried on a copy; the pipeline step has not run |
| Icon: a zip box with wings on a light sky, no letter (a "Z" alone is not to be used as the sign of the app anywhere). Source `app/src-tauri/icons/icon.svg`; the PNG and ICO files are drawn from it | Done |
| One row for window title and app bar: the window has no system title bar (`decorations: false`); the top row drags the window and holds its three buttons | Written and seen in a browser only. **Not tried in the real window on any system**: dragging, resizing by the edges, snapping |
| Sample flight for a first look; diagnostics export; feedback link; contributor agreement text; `cargo deny` run; README brought up to date; asset scope narrowed; trademark check | Open |
| Beta round and fixes | Open |

## Flight analysis status (2026-12-20, branch `feature/flight-analysis`)

After the MVP. Design: [LLD.md](LLD.md) section 14; setting up: [`analysis/README.md`](../analysis/README.md).

| Item | Status |
|---|---|
| Telemetry tools over a flight's files, group digests, derived metrics (`zf-store::analysis`) | Done; checked on eight real BFQ logs and in tests |
| MCP server `zf mcp-serve` for the agents | Done; answered over standard input and output here. **Not run inside its container yet**: `analysis/mcp/build-image.sh` is untried |
| aiSlang project `analysis/`: eight specialists and the Analyzer, prompts with the reply schemas, JSON schemas | Written; `aislang validate` and `aislang plan` pass (aiSlang 0.5.0-dev). **No agent has run yet**: the prompts have not met a model |
| Driver: fan-out, lenient parsing with one repair turn, citation check, previous recommendation, record beside the flight | Done; tested with a stand-in for the agents. The path through `aislang mcp-serve` is written from aiSlang's source and untried |
| `zf analyze` (`--check`, `--requests`, `--stand-in`, `--show`, `--json`) | Done |
| Analysis tab beside the replay: start, stages, report with checked citations that open into plots | Done in a browser on sample data; not tried in the app |
| Batch API | Looked into: not possible through aiSlang today (LLD section 14) |
| First real run: build the image, start the stack, analyse a BFQ flight; then tune prompts and limits from what the agents get wrong | Open |
| A setup script instead of a Makefile (`analysis/stack.sh`): a `Makefile` cannot be written from the assistant's side | Done |

## M0 spikes

Each spike ends with a short written decision in `docs/decisions/`.

1. **Video in the Linux webview.** Does WebKitGTK play the H.264 proxy smoothly with frame-accurate
   seeking on Ubuntu, Fedora and Arch? If not: VP9 proxies or bundled codecs.
2. **ffmpeg build.** The app is AGPL-3.0, so ffmpeg ships as a GPL build with x264 and x265.
   Set up a reproducible build per platform and the source offer the GPL requires.
3. **Log parser crates.** Try existing Rust crates for DataFlash and ULog against the sample logs.
   Keep or write our own.
4. **DuckDB over Parquet.** Measure the downsampling query on a 500 MB log; confirm the binary
   response path from Rust to the webview.
5. **Overlay throughput.** Draw the MVP layout with `tiny-skia` at 1080p and pipe to ffmpeg;
   measure frames per second.

## Work breakdown

### M1 Ingest and store
- `zf-model`: types, time model, errors.
- ArduPilot parser (own code) with scaling, units and validated resync on corrupt data.
- PX4 parser on the `px4-ulog` crate, with nested types.
- Parquet sink with min/max levels for high-rate types, summary sink, canonical signal mapping tables.
- Series index: `series`, `series_fields` with units, `series_instances`.
- Event extraction with stable codes: modes, arm and disarm, failsafes, errors, crash, messages.
- Library layout, DuckDB schema v1, migrations, staging and commit.
- `zf-cli import | list | verify`.
- Golden tests against pymavlink and pyulog; synthetic generators.

### M2 Library UI
- Tauri app shell, typed IPC, job runner with progress and cancel.
- Library screen: table and card views, filters, sort, text search.
- Event badges on rows and cards (failsafe, error, crash, markers, needs sync); filter by event kind and severity.
- Map with all tracks and bounding-box filter.
- Flight edit: title, notes, location, rating, tags.
- Settings: library path, units, copy or link.

### M3 Replay
- `zf-media`: probe, proxy, thumbnail.
- Flight screen layout with resizable panes.
- Playback clock; timeline with mode bands and event ticks; event list panel with seek on click.
- Plot stack with presets, field picker, zoom and pan, `series_get` downsampling.
- Map marker with heading; follow mode.
- Flights without video.

### M4 Sync
- Audio envelope and motor reference; cross-correlation; confidence.
- Motion method for silent DVR video.
- Sync panel: accept, nudge, two-point lock.
- Tests with known offsets.

### M5 Vehicles and configs
- Vehicle matching at import; merge and reassign.
- Component sheet (import `vehicle_components.json` from ArduPilot Methodic Configurator).
- Config history per vehicle; parameter diff view; export `.param`.

### M6 Video export
- Layout preset format and the six MVP widgets.
- Frame renderer and ffmpeg pipeline; encoder selection; progress and cancel.
- Privacy option.
- MCAP export (port of `tools/ap2mcap.py`).

### M7 Packaging and beta
- Installers, sidecar binaries, first-run library setup.
- AGPL licence files, third-party notices, ffmpeg source link, contributor agreement, licence check in CI.
- Sample flight bundled for a first look.
- Diagnostics export; feedback link.
- Beta round and fixes.

## Acceptance criteria for the MVP

1. A new user installs the app, drops a `.bin` and an `.mp4`, and sees a synced replay in under
   60 seconds for a 10-minute flight.
2. Everything works with the network cable unplugged.
3. Importing the same files twice creates nothing new.
4. Parsed values match pymavlink and pyulog on the test corpus.
5. Auto-sync is within 200 ms on at least 80% of the test pairs, and never reports high confidence
   when it is more than 1 s off.
6. A 1080p export with the default overlay runs at real time or faster on a mid-range laptop.
7. The library folder can be read with the DuckDB CLI and any Parquet tool.
8. A flight with a battery failsafe shows a failsafe badge in the library and is returned by the
   failsafe filter; clicking the event on the timeline seeks the video to that moment.

## Test data needed

- 10 or more real ArduPilot copter logs with matching video, including the BFQ quad.
- 5 or more PX4 logs (public Flight Review logs are CC-BY).
- Videos with and without audio, from goggles DVR and an on-board camera.
- One log with corruption and one with several arm cycles.

## Decisions made

| Decision | Outcome | Date |
|---|---|---|
| Product name | ZipFlight | 2026-11-29 |
| Repository name | `zipflight`; `ap2mcap` stays as the name of the converter in `tools/` | 2026-11-30 |
| Domains | `zipflight.eu` and `zipflight.org` registered | 2026-11-30 |
| App licence | AGPL-3.0-or-later, free desktop app; paid features only in the cloud | 2026-11-29 |
| ffmpeg | GPL build with x264, shipped as a sidecar and built by `tools/build-ffmpeg.sh` from pinned sources. x265 left out: nothing encodes HEVC | 2026-11-29, changed 2026-12-02 |

Still to check for the name: trademark availability.

## Decisions to make before M1

| Decision | Options | Needed by |
|---|---|---|
| Copy or link originals by default | Copy (safe) or link (saves disk) | M1 |
| Library on NFS | Support, warn, or block | M1 |
| First non-Linux platform | Windows or macOS | M7 |

## After the MVP

Kept out of scope on purpose, in likely order: live recorder beside the pilot's ground station,
Betaflight and INAV import, full video studio, local MCP server with rule-based health checks,
cloud flight pages, Android shell, learned simulation.
