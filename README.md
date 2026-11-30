# ZipFlight

A local-first flight library for people who build and fly open-autopilot drones.
ZipFlight keeps each flight's logs, videos, GPS track and drone configuration together,
replays them in sync, and exports video with telemetry burned in. It works fully offline.

Websites: zipflight.org, zipflight.eu

## Status

Milestone M0 (skeleton and spikes). The workspace builds and the app shell opens, but there is
no importer, library or replay yet. See [docs/MVP_PLAN.md](docs/MVP_PLAN.md).

## Layout

| Path | Content |
|---|---|
| `crates/zf-model` | Shared types: time model, log schemas, events, errors |
| `crates/zf-ingest` | Log parser interface, format detection and the ArduPilot DataFlash parser |
| `crates/zf-store`, `zf-sync`, `zf-media`, `zf-render` | Placeholders for later milestones |
| `crates/zf-cli` | `zf` command-line tool (`zf probe`, `zf inspect`) |
| `app/` | Desktop app: Tauri 2 shell in `app/src-tauri`, React frontend in `app/src` |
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

## Documents

| Document | Content |
|---|---|
| [docs/HLD.md](docs/HLD.md) | Scope, architecture, data stores, technology choices, licence, risks |
| [docs/LLD.md](docs/LLD.md) | Repository layout, catalog schema, parsers, sync, IPC contract, export pipeline |
| [docs/MVP_PLAN.md](docs/MVP_PLAN.md) | Milestones, acceptance criteria, decisions |
| [docs/decisions/](docs/decisions/) | Results of the M0 spikes |

## Licence

[AGPL-3.0-or-later](LICENSE). See [CONTRIBUTING.md](CONTRIBUTING.md).
