# ZipFlight

A local-first flight library for people who build and fly open-autopilot drones.
ZipFlight keeps each flight's logs, videos, GPS track and drone configuration together,
replays them in sync, and exports video with telemetry burned in. It works fully offline.

Websites: zipflight.org, zipflight.eu

## Status

Design phase. No application code yet.

| Document | Content |
|---|---|
| [docs/HLD.md](docs/HLD.md) | Scope, architecture, data stores, technology choices, licence, risks |
| [docs/LLD.md](docs/LLD.md) | Repository layout, catalog schema, parsers, sync, IPC contract, export pipeline |
| [docs/MVP_PLAN.md](docs/MVP_PLAN.md) | Milestones, acceptance criteria, decisions |

## Tools

[tools/ap2mcap.py](tools/README.md) converts one ArduPilot flight (`.bin` log, videos, config files)
into a single MCAP file for Foxglove. It works today and serves as the reference for the Rust importer.

## Licence

AGPL-3.0-or-later. The licence text will be added with the first code milestone.
