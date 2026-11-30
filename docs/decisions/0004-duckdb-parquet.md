# 0004: DuckDB over Parquet

Date: 2026-11-30. Code: `spikes/store`.

## Decision

Keep the design: one Parquet file per message type, queried in place by DuckDB. Add two things:

1. **Min/max levels for high-rate series.** At import, write a reduced copy (about 50 Hz, min and
   max per bucket) for message types above roughly 200 Hz. Full-range plots read the level;
   zoomed plots read the raw file.
2. **In-memory signals for replay and export.** Do not look up "value at time t" with one SQL
   query per frame. Load the 10 Hz canonical signals for the flight once and interpolate in Rust.

## What was tested

The 151 MB synthetic log (30 minutes, 3.6 million IMU rows, 720,000 attitude rows) was decoded and
written to Parquet (zstd level 3, row groups of 65,536 rows) with the `arrow` and `parquet` crates
(60.2), then queried through the `duckdb` crate (1.20001, bundled build).

## Results

| Measurement | Result | Budget |
|---|---|---|
| Import: parse and write Parquet | 1.79 s, 85 MB/s | at least 10 MB/s |
| Parquet size | 138.5 MB, 92% of the log | none set |
| IMU field, full 30 minutes, 2,000 buckets | 88 ms | 50 ms |
| IMU field, 60 s window | 10 ms | 50 ms |
| IMU field, 2 s window | 8 ms | 50 ms |
| Attitude field, full 30 minutes | 30 ms | 50 ms |
| Attitude field, 60 s window | 6 ms | 50 ms |
| One value at one time (attitude) | 8.4 ms per lookup | none set |
| IMU field, full range, read from a 50 Hz min/max level | 6.4 ms | 50 ms |
| Building that level for one field | 91 ms; 1.6 MB on disk | none set |

The last two rows were measured with the DuckDB Python package (2.0.1), not the Rust crate; the
same raw query took 67 ms there, so the comparison is fair within that run.

## Reading the results

- Import is far inside the budget.
- The only miss is the worst case: a 1 kHz series plotted over the whole flight. A precomputed
  level brings it to a few milliseconds for a small cost in import time and disk space.
- 8.4 ms per point lookup is too slow for a 30 fps playback cursor reading several signals, hence
  decision 2.
- The size figure is pessimistic. The synthetic IMU data is random noise, which does not compress.
  Real logs should do better; measure on real flights in M1.

## Costs found on the way

- **The bundled DuckDB build is slow.** The first release build took about 25 minutes on this
  2-core machine, and a change in the dependency set triggered a second full rebuild. CI needs a
  build cache, and developers should avoid changes that invalidate `libduckdb-sys`. Linking a
  prebuilt DuckDB library is the alternative if this becomes painful.
- **Not tested:** the binary response path from Rust to the webview. It needs the Tauri app
  running on a desktop.

## Follow-up for M1

- Decide the level format (a second Parquet file per message type is the simplest).
- Re-measure the size and query times on real logs and on a laptop.
