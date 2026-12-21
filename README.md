# ZipFlight

A local-first flight library for people who build and fly open-autopilot drones.
ZipFlight keeps each flight's logs, videos, GPS track and drone configuration together,
replays them in sync, and exports video with telemetry burned in. It works fully offline.

Websites: zipflight.org, zipflight.eu

## Status

Milestone M2 (library UI), first slice. ArduPilot (`.bin`) and PX4 (`.ulg`) logs import into a library, from the command line or in the desktop app. The app lists,
filters and edits flights, shows them on a map, and replays a flight with its video, plots and
events on one clock. Attaching a video needs `ffmpeg` and `ffprobe` on the `PATH` (or `ZF_FFMPEG`
and `ZF_FFPROBE`). See
[docs/MVP_PLAN.md](docs/MVP_PLAN.md).

```
zf import --library ~/ZipFlight ~/logs/*.BIN   # add --link to leave the originals where they are
zf list   --library ~/ZipFlight
zf verify --library ~/ZipFlight --hashes
zf remove --library ~/ZipFlight <flight id>
zf video  --library ~/ZipFlight <flight id> ~/videos/dvr.mp4
```

A log without GPS time carries no date. `zf import` then uses `--date 2026-11-29` (optionally
with `14:30`, UTC) or, without it, a date in the file's path such as a folder named `2026-11-29`.
`zf import --reimport` replaces flights already in the library, which is how flights imported by
an older build get files that newer builds add.

`ZF_LIBRARY` can replace `--library`. The first build compiles DuckDB and takes a while.

## Layout

| Path | Content |
|---|---|
| `crates/zf-model` | Shared types: time model, log schemas, events, errors |
| `crates/zf-ingest` | Log parser interface, format detection, the ArduPilot DataFlash parser and the PX4 ULog reader |
| `crates/zf-store` | The library: DuckDB catalog, Parquet telemetry, import, verify |
| `crates/zf-media` | ffmpeg and ffprobe wrapper: probe, playback copy, thumbnail |
| `crates/zf-sync`, `zf-render` | Placeholders for later milestones |
| `crates/zf-cli` | `zf` command-line tool (`probe`, `inspect`, `import`, `list`, `verify`, `remove`, `video`) |
| `app/` | Desktop app: Tauri 2 shell in `app/src-tauri`, React frontend in `app/src` |
| `analysis/` | The agents that analyse a flight's telemetry, as an [aiSlang](https://aislang.org) project; see [analysis/README.md](analysis/README.md) |
| `spikes/` | M0 experiments, a separate Cargo workspace |
| `tools/` | [ap2mcap.py](tools/README.md), the ArduPilot-to-MCAP converter |
| `docs/` | Design documents and decisions |

## Build

Core crates and CLI (Rust 1.92 or newer):

```bash
cargo test
cargo run --release -p zf-cli -- inspect path/to/00000042.BIN
```

Desktop app (also needs Node 22 and the
[Tauri system libraries](https://tauri.app/start/prerequisites/)):

```bash
cd app
npm install
npm run tauri dev
```

Installers (`.deb` and AppImage on Linux) carry their own ffmpeg. Build it once, then bundle:

```bash
tools/build-ffmpeg.sh           # 10 to 30 minutes; needs git, a C compiler, make, nasm, pkg-config
cd app && npm run bundle        # writes THIRD-PARTY-NOTICES.md, then target/release/bundle/
```

## Flight analysis

Optional, and one of the two things that use the network (the other is the street map, off by
default; see [PRIVACY.md](PRIVACY.md)): language-model agents read a flight's telemetry
in eight groups and report what went wrong, why, and what to change, with every statement tied to
the part of the log it rests on and checked against it. It needs aiSlang, Docker and a model
provider's key; [analysis/README.md](analysis/README.md) has the steps. In the app it is the
Analysis tab beside the replay; on the command line:

```
zf analyze --library ~/ZipFlight <flight id>             # run and print the report
zf analyze --library ~/ZipFlight <flight id> --check     # what stands in the way of a run
zf analyze --library ~/ZipFlight <flight id> --stand-in  # the whole path without a model
```

## Documents

| Document | Content |
|---|---|
| [docs/HLD.md](docs/HLD.md) | Scope, architecture, data stores, technology choices, licence, risks |
| [docs/LLD.md](docs/LLD.md) | Repository layout, catalog schema, parsers, sync, IPC contract, export pipeline |
| [docs/MVP_PLAN.md](docs/MVP_PLAN.md) | Milestones, acceptance criteria, decisions |
| [docs/decisions/](docs/decisions/) | Results of the M0 spikes |
| [PRIVACY.md](PRIVACY.md) | What the app, the website and the project do with data. The app shows this file under Settings, and the website's page is made from it |

## Licence

[AGPL-3.0-or-later](LICENSE). See [CONTRIBUTING.md](CONTRIBUTING.md).
