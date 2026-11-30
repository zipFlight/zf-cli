# Decisions from the M0 spikes

Each file records one experiment from [MVP_PLAN.md](../MVP_PLAN.md): what was tested, the numbers,
and the decision. The experiment code is in [`spikes/`](../../spikes/).

| # | Spike | Status | Decision |
|---|---|---|---|
| [0001](0001-video-webview.md) | Video playback in the Linux webview | Done 2026-11-30 | Keep `<video>` with H.264 720p proxies; Tauri 2.13 minimum |
| 0002 | ffmpeg GPL build and source offer | Not run | Open |
| [0003](0003-log-parsers.md) | Log parser crates | Done 2026-11-30 | Own ArduPilot parser; `px4-ulog` crate for PX4 |
| [0004](0004-duckdb-parquet.md) | DuckDB over Parquet | Done 2026-11-30 | Keep the design; add min/max levels and in-memory signals |
| [0005](0005-overlay-rendering.md) | Overlay rendering throughput | Done 2026-11-30 | Keep `tiny-skia` piped to ffmpeg |

All measurements were taken on a 2-core cloud VM with 7 GB of memory (Rust 1.97, release builds).
A current laptop has more cores, so treat the numbers as a lower bound and repeat them on real
hardware before relying on them.
