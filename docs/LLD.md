# ZipFlight MVP: Low-Level Design

Status: draft 2, 2026-11-29
Read [HLD.md](HLD.md) first. Names such as `zf-store` refer to components defined there.

## 1. Repository layout

```
zipflight/
  Cargo.toml                 # workspace
  crates/
    zf-model/                # types, canonical signals, errors
    zf-ingest/               # ardupilot.rs, px4.rs, mapping/
    zf-store/                # layout.rs, schema/, parquet.rs, query.rs
    zf-sync/                 # audio.rs, xcorr.rs
    zf-media/                # ffprobe.rs, proxy.rs, encode.rs
    zf-render/               # widgets/, layout.rs, frame.rs
    zf-cli/                  # import, list, export, verify, analyze, mcp-serve
  app/
    src-tauri/               # tauri.conf.json, capabilities/, src/commands/*.rs, src/jobs.rs
    src/                     # React app: routes/, components/, state/, ipc/
  analysis/                  # aiSlang project: the agents that analyse a flight (section 14)
  tools/
    ap2mcap.py               # existing converter, kept as reference and test oracle
    check_mcap.py            # reads an exported MCAP back with the reference Python reader
    README.md                # converter usage
  tests/
    data/                    # small sample logs and videos
    make_synthetic.py        # existing generator
  docs/
```

## 2. Library folder layout

```
<library>/
  catalog.duckdb
  library.json                       # library id, schema version, created by
  flights/
    <yyyy>/<flight_id>/
      source/00000042.BIN            # original, read-only
      source/dvr.mp4                 # copied, or a reference when "link, don't copy" is on
      telemetry/ATT.parquet
      telemetry/BAT.parquet
      telemetry/...                  # one file per message type
      telemetry/IMU.l1.parquet       # min/max level for high-rate types (decision 0004)
      canonical/track.parquet        # GPS fixes as logged: t_us, lat, lon, alt_m, speed_ms
      canonical/signals.parquet      # 10 Hz merged canonical signals
      media/dvr.proxy.mp4            # 720p, H.264, 1 s keyframes, no B-frames; replay always uses it
      media/dvr.thumb.jpg
      media/dvr.audio.wav            # 8 kHz mono, used by sync, deletable
      params.param                   # parameter snapshot as text
  vehicles/<vehicle_id>/             # photos, vehicle_components.json
  cache/tiles/                       # optional map tiles
  staging/                           # in-flight imports, cleared at start-up
```

`flight_id` is the first 16 hex digits of the log's BLAKE3 hash, so the same log gets the same id
in every library and importing it twice is a no-op.

A log without GPS has no usable time: the flight controller has no clock, and the file time on
the card is 1980. Such a flight takes its date from `--date` when given, else from a date in the
file's path (`.../2026-11-29/00000083.BIN`, nearest name first). `flights.start_source` records
which (`gps`, `user`, `path`); only `gps` is exact. Importing an undated flight again from a
dated folder gives it the date; a GPS time is never replaced. Flights with no date at all go
under `flights/undated/`. Paths stored in the catalog are relative to the library root.

An import writes everything under `staging/<flight_id>/`, moves the folder into place with one
rename once the log has parsed completely, and then writes the catalog rows in one transaction.
If that transaction fails the folder is removed again, so folder and catalog never disagree.

## 3. Catalog schema (DuckDB)

**As built (M1).** The schema the code creates is `crates/zf-store/src/schema.rs` (version 1); it
is the reference where it differs from the draft below. The differences:

- No `REFERENCES` constraints. DuckDB checks them eagerly inside a transaction, which gets in the
  way of replacing a flight's rows in one go. Primary keys stay.
- `flights` has four `DOUBLE` columns (`min_lon, min_lat, max_lon, max_lat`) instead of `bbox`,
  and `track_preview` (JSON array of `[lat, lon]`, about 200 points) instead of a BLOB polyline.
  It also records `utc_offset_us` (`t_us` + offset = Unix microseconds), `first_t_us`,
  `last_t_us`, `messages`, `skipped_bytes` and `dir`.
- `series` has `instance_field` (the column that holds the instance number, under the name the
  log gave it, such as `I`, `Inst` or `C`) and `level_path`. There is no separate `inst` column in
  the Parquet files.
- A config is the hash of the parameter set **without** the parameters the autopilot rewrites
  itself (`STAT_*`, `*_GND_PRESS`, `*_CALTEMP`, gyro offsets, `MOT_THST_HOVER`). With them, no two
  flights would share a config. The per-flight `params.param` keeps every parameter.
- Vehicles are matched by the board id in the log's boot messages.
- `videos` exists since schema version 4 as below, plus `flight_id` and `created_utc` (the
  camera's clock). `offset_us` is the log time at which the video starts; `sync_method` is
  `none`, `metadata` or `manual` until M4 adds `audio` and `motion`. There is no `jobs` table:
  jobs live in the app's memory only.
- Schema changes are numbered steps in `schema.rs` (`MIGRATIONS`). Opening a library applies the
  steps it lacks, each in its own transaction; a library from a newer build is refused.
  Version 2 added `flights.start_source`; version 3 added `flights.alt_preview` (64 mean heights
  over the flight as JSON, for thumbnails of flights without a track).
- Distance and top speed count only while armed, so GPS wander on the ground is left out.

```sql
CREATE TABLE schema_version (version INTEGER, applied_at TIMESTAMP);

CREATE TABLE vehicles (
  vehicle_id   VARCHAR PRIMARY KEY,
  name         VARCHAR NOT NULL,
  kind         VARCHAR,               -- copter, plane, rover, vtol
  board_uid    VARCHAR,               -- from the log, used for matching
  components   JSON,                  -- vehicle_components.json content
  notes        VARCHAR,
  created_at   TIMESTAMP
);

CREATE TABLE configs (                -- one per distinct parameter set
  config_id    VARCHAR PRIMARY KEY,   -- hash of sorted name=value pairs
  vehicle_id   VARCHAR REFERENCES vehicles,
  firmware     VARCHAR,               -- "ArduCopter V4.6.3 (abcdef12)"
  autopilot    VARCHAR,               -- ardupilot | px4
  board        VARCHAR,
  first_seen   TIMESTAMP
);

CREATE TABLE config_params (
  config_id    VARCHAR REFERENCES configs,
  name         VARCHAR,
  value        DOUBLE,
  PRIMARY KEY (config_id, name)
);

CREATE TABLE flights (
  flight_id    VARCHAR PRIMARY KEY,
  vehicle_id   VARCHAR REFERENCES vehicles,
  config_id    VARCHAR REFERENCES configs,
  title        VARCHAR,
  start_utc    TIMESTAMP,             -- null when the log has no GPS time
  utc_offset_us BIGINT,               -- t_us + offset = UTC microseconds
  duration_s   DOUBLE,
  armed_s      DOUBLE,
  distance_m   DOUBLE,
  max_alt_m    DOUBLE,
  max_speed_ms DOUBLE,
  batt_used_mah DOUBLE,
  batt_min_v   DOUBLE,
  home_lat     DOUBLE, home_lon DOUBLE,
  bbox         DOUBLE[4],             -- min_lon, min_lat, max_lon, max_lat
  track_simplified BLOB,              -- encoded polyline for list and map previews
  location     VARCHAR,               -- user text
  notes        VARCHAR,
  rating       TINYINT,
  dir          VARCHAR NOT NULL,      -- relative flight directory
  imported_at  TIMESTAMP
);

CREATE TABLE files (
  file_id      VARCHAR PRIMARY KEY,   -- BLAKE3 of content
  flight_id    VARCHAR REFERENCES flights,
  role         VARCHAR,               -- log | video | attachment
  rel_path     VARCHAR,
  orig_name    VARCHAR,
  bytes        BIGINT,
  linked       BOOLEAN                -- true when not copied into the library
);

CREATE TABLE videos (
  file_id      VARCHAR PRIMARY KEY REFERENCES files,
  duration_s   DOUBLE, width INTEGER, height INTEGER, fps DOUBLE, codec VARCHAR,
  has_audio    BOOLEAN,
  offset_us    BIGINT,                -- video t=0 on the flight timeline
  drift_ppm    DOUBLE DEFAULT 0,
  sync_method  VARCHAR,               -- audio | motion | metadata | manual
  sync_conf    DOUBLE,                -- 0..1
  proxy_path   VARCHAR, thumb_path VARCHAR
);

CREATE TABLE series (                 -- one row per telemetry Parquet file
  flight_id    VARCHAR REFERENCES flights,
  msg_type     VARCHAR,               -- ATT, BAT, vehicle_attitude, ...
  row_count    BIGINT,                -- messages of this type in the log
  rate_hz      DOUBLE,                -- row_count / duration / number of instances
  rel_path     VARCHAR,
  PRIMARY KEY (flight_id, msg_type)
);

CREATE TABLE series_fields (          -- one row per column of that file
  flight_id    VARCHAR,
  msg_type     VARCHAR,
  field        VARCHAR,               -- Volt, Curr, GyrX, ...
  ordinal      SMALLINT,              -- column order in the log
  dtype        VARCHAR,               -- f32, f64, i32, u16, string, ...
  unit         VARCHAR,               -- V, A, deg/s, m; null when unknown
  PRIMARY KEY (flight_id, msg_type, field)
);

CREATE TABLE series_instances (       -- only for multi-instance messages
  flight_id    VARCHAR,
  msg_type     VARCHAR,
  inst         SMALLINT,              -- battery 0/1, IMU 0/1/2, motor 0..7
  row_count    BIGINT,
  PRIMARY KEY (flight_id, msg_type, inst)
);

CREATE TABLE events (
  event_id     BIGINT PRIMARY KEY,
  flight_id    VARCHAR REFERENCES flights,
  t_us         BIGINT,
  kind         VARCHAR,               -- mode | arm | disarm | failsafe | error | crash | message | marker
  severity     TINYINT,               -- 0 info, 1 notice, 2 warning, 3 error
  code         VARCHAR,               -- stable id: failsafe.battery, ekf.variance, mode.rtl
  text         VARCHAR,
  user_made    BOOLEAN DEFAULT FALSE  -- markers and comments
);
CREATE INDEX events_by_kind ON events (kind, severity);

CREATE VIEW flight_badges AS
SELECT flight_id,
       count(*) FILTER (WHERE severity = 2)  AS warnings,
       count(*) FILTER (WHERE severity >= 3) AS errors,
       count(*) FILTER (WHERE user_made)     AS markers,
       list(DISTINCT kind) FILTER (WHERE kind IN ('failsafe', 'error', 'crash')) AS badge_kinds
FROM events
GROUP BY flight_id;

CREATE TABLE tags (tag VARCHAR PRIMARY KEY, color VARCHAR);
CREATE TABLE flight_tags (flight_id VARCHAR, tag VARCHAR, PRIMARY KEY (flight_id, tag));

CREATE TABLE jobs (
  job_id VARCHAR PRIMARY KEY, kind VARCHAR, state VARCHAR, progress DOUBLE,
  payload JSON, error JSON, created_at TIMESTAMP, finished_at TIMESTAMP
);
```

Search uses plain SQL over `flights`, `events` and `flight_tags`. Full-text search over notes can use
the DuckDB `fts` extension later.

### 3.1 Series index: example

The three `series*` tables are a table of contents for the telemetry files, so the app knows what a
flight contains without opening any Parquet file. They are a cache of facts that the Parquet
footers also hold, and can be rebuilt with `zf-cli verify --reindex`.

For one 10-minute flight with one battery and two IMUs:

`series`

| msg_type | row_count | rate_hz | rel_path |
|---|---|---|---|
| `BAT` | 6000 | 10 | `telemetry/BAT.parquet` |
| `IMU` | 60000 | 50 | `telemetry/IMU.parquet` |

`series_fields`

| msg_type | field | ordinal | dtype | unit |
|---|---|---|---|---|
| `BAT` | `Volt` | 1 | f32 | V |
| `BAT` | `Curr` | 2 | f32 | A |
| `BAT` | `CurrTot` | 3 | f32 | mAh |
| `IMU` | `GyrX` | 1 | f32 | rad/s |
| `IMU` | `AccZ` | 6 | f32 | m/s/s |

`series_instances`

| msg_type | inst | row_count |
|---|---|---|
| `IMU` | 0 | 30000 |
| `IMU` | 1 | 30000 |

`BAT` has a single instance, so it has no `series_instances` rows.

Uses:

- the plot field picker lists message types and fields with units;
- an instance selector appears only when `series_instances` has rows for that message;
- `row_count` decides between raw points and min/max buckets;
- cross-flight search, for example flights that logged ESC telemetry:
  `SELECT DISTINCT flight_id FROM series WHERE msg_type = 'ESC'`.

Units come from the log itself: `FMTU` and `UNIT` records in ArduPilot, field metadata in PX4.

### 3.2 Events, badges and filters

An event is something that happens at one moment. `zf-ingest` extracts events in the same pass as
the telemetry, using mapping tables in `zf-ingest/mapping/events_*.toml`:

| Source | kind | severity | Example code |
|---|---|---|---|
| ArduPilot `MODE`, PX4 `vehicle_status.nav_state` | mode | info | `mode.loiter` |
| ArduPilot `EV` arm and disarm, PX4 arming state | arm, disarm | info | `arm`, `disarm` |
| ArduPilot `ERR` failsafe subsystems, PX4 failsafe flags | failsafe | warning | `failsafe.battery`, `failsafe.radio` |
| ArduPilot `ERR` other subsystems | error | error | `ekf.variance`, `gps.glitch` |
| ArduPilot crash check | crash | error | `crash` |
| ArduPilot `MSG`, PX4 logged messages | message | by log level | none |
| User | marker | info | none |

Example rows for one flight:

| t_us | kind | severity | code | text |
|---|---|---|---|---|
| 12400000 | arm | 0 | `arm` | Armed |
| 14000000 | mode | 0 | `mode.loiter` | Loiter |
| 301700000 | failsafe | 2 | `failsafe.battery` | Battery failsafe |
| 302100000 | mode | 0 | `mode.rtl` | RTL |
| 188000000 | marker | 0 | | Nice pass over the ridge |
| 355900000 | disarm | 0 | `disarm` | Disarmed |

Where events are used in the MVP:

| Feature | How |
|---|---|
| Library badges | Each flight row and card shows icons from `flight_badges`: failsafe, error, crash, and a marker count. "Needs sync" and "no video" badges come from `videos`. |
| Library filter | Filter chips for event kind and minimum severity (see the query below). |
| Timeline | Mode events draw coloured bands; other events draw ticks. Clicking one seeks the video. |
| Event list | Side panel on the flight screen, filterable by kind. |
| Statistics | `armed_s` is the sum of arm-to-disarm intervals. |
| Video export | Events at warning level or above, mode changes and markers become captions. |
| Notes | A marker attaches a comment to a moment. |

Library filter query:

```sql
SELECT f.*, b.warnings, b.errors, b.markers, b.badge_kinds
FROM flights f
LEFT JOIN flight_badges b USING (flight_id)
WHERE ($kinds IS NULL OR EXISTS (
        SELECT 1 FROM events e
        WHERE e.flight_id = f.flight_id
          AND list_contains($kinds, e.kind)
          AND e.severity >= $min_severity))
ORDER BY f.start_utc DESC;
```

Later phases add to the same table: rule-based health checks write events such as
`vibration.high`, and YouTube chapters are generated from mode events.

## 4. Telemetry files

- One Parquet file per message type, zstd level 3, row groups of about 64k rows.
- Columns: `t_us BIGINT` first, then the message fields with their native types and logged
  names. Strings stay strings. For multi-instance messages the instance number is one of those
  fields; `series.instance_field` says which.
- Message types logged above 200 Hz (and with at least 10,000 rows) also get
  `<TYPE>.l1.parquet`: per 20 ms bucket and instance, `<field>_min` and `<field>_max` for every
  numeric field. DuckDB writes it from the full file during import.
- `canonical/signals.parquet` holds firmware-neutral signals at 10 Hz for the list view, overlays
  and later AI use. It always has the same columns (`zf_store::canonical::SIGNALS`); a signal the
  log has no source for is null. Each row holds the latest value at or before its time, and a
  value older than 2 s counts as missing, except `mode`, which holds until the next change.
  `alt_rel` falls back to the barometer when the log has no position estimate, and the `rc_*`
  channels follow the `RCMAP_*` parameters. DuckDB builds the file during import
  (`zf-store/src/canonical.rs`):

| Signal | ArduPilot source | PX4 source |
|---|---|---|
| `roll, pitch, yaw` (deg) | `ATT` | `vehicle_attitude` (quaternion to Euler) |
| `lat, lon, alt_msl` | `GPS` (or `POS`) | `vehicle_gps_position` |
| `alt_rel` | `POS.RelHomeAlt` | `vehicle_local_position.z` |
| `speed` | `GPS.Spd` | `vehicle_local_position` vx, vy |
| `batt_v, batt_a, batt_mah` | `BAT` | `battery_status` |
| `throttle` | `CTUN.ThO` | `actuator_controls` or thrust setpoint |
| `motor[1..8]` | `RCOU.C1..C8` | `actuator_outputs` |
| `rpm[1..8]` | `ESC.RPM` | `esc_status` |
| `vibe_x, vibe_y, vibe_z` | `VIBE` | derived from `sensor_combined` |
| `mode` | `MODE` | `vehicle_status.nav_state` |
| `rc_roll, rc_pitch, rc_thr, rc_yaw` | `RCIN` | `input_rc` |

Both mappings are in code (`ardupilot_sources`, `px4_sources`). The PX4 one needs expressions,
not only column names (quaternion to Euler angles, `-z`, old integer coordinates times 1e-7) and
tries newer field names before older ones, so a plain TOML table of names would not carry it.
The table above is the intent; these functions are the reference. For PX4, `throttle` is the
thrust setpoint (or `actuator_controls_0.control[3]` in old logs), the `rc_*` signals are raw
`input_rc` channels picked by `RC_MAP_*`, and `vibe_*` stay empty.

## 5. Ingest

```rust
pub trait LogSource {
    fn kind(&self) -> LogKind;
    fn read(&mut self, sink: &mut dyn MessageSink, cancel: &CancelToken) -> Result<LogSummary>;
}

pub trait MessageSink {
    fn schema(&mut self, msg: &MsgSchema) -> Result<()>;          // name, fields, types, units
    fn message(&mut self, msg_id: u16, t_us: i64, inst: Option<u8>, values: &[Value]) -> Result<()>;
    fn param(&mut self, name: &str, value: f64) -> Result<()>;
    fn event(&mut self, event: &Event) -> Result<()>;            // modes, arming, failsafes, text
}
```

- **ArduPilot `.bin`** (implemented in `zf-ingest/src/ardupilot`, decision 0003). Self-describing:
  `FMT` records define each message; `FMTU`, `UNIT` and `MULT` give units and mark the instance
  column.
  - Two passes over the file. Real logs write the unit records well after the first data
    messages, so a first pass over the framing collects them and the second pass hands
    complete schemas to the sink.
  - A message is accepted only when another header, the end of the file or flash padding
    follows it. Anything else is skipped one byte at a time.
  - Values match pymavlink: scaled types (`c`, `C`, `e`, `E`, `L`) are converted, everything
    else is as logged. Unit text carries the SI prefix (`µs`).
  - Timestamps are `TimeUS` as logged (microseconds since boot). Messages without a time
    column take the time of the previous message.
  - The vehicle type is read from the firmware banner before parsing, because the first `MODE`
    record precedes the banner message.
  - Limit: the format has no checksum. Damage inside one message that leaves the framing intact
    cannot be detected, by this parser or any other.
  - The whole file is read into memory. Acceptable for logs of a few hundred MB.
- **PX4 `.ulg`.** Built on the `px4-ulog` crate (decision 0003), which handles nested types,
  appended crash data and cut-off logs; `zf-ingest/src/px4.rs` turns its callbacks into the
  `MessageSink` stream.
  - One message type per topic. Instances of a topic share it and are told apart by an added
    first column `multi_id`, which is the type's `instance_field`.
  - Nested types are flattened to `a.b` and arrays to `name[i]`; a `char` array becomes one text
    column. `timestamp` is the message time and is not repeated as a column; padding is dropped.
    A zero timestamp means "not set" and takes the time of the message before.
  - ULog has no units.
  - The log's first time is the logging start from the header, as in pyulog: topics are written
    with the time of their last update, which can be long before that.
  - Events: log lines become text events with their syslog level; flight mode, arming and
    failsafe come from changes in `vehicle_status`. A data section that ends in an unreadable
    record yields a `log.damaged` warning; what came before is kept.
  - Firmware, board, board id, vehicle kind and frame reach the sink through
    `MessageSink::info`, a method added for facts a log states outside its messages.
- **Sinks.** `ParquetSink` buffers columns per message type and flushes row groups.
  `SummarySink` computes flight statistics and collects events in the same pass; a tee runs
  both. The min/max levels and the canonical signals are written by DuckDB afterwards, from the
  Parquet files.

Import steps and their failure behaviour:

| Step | Output | On failure |
|---|---|---|
| Hash and deduplicate | `file_id` | Skip the file, report "already imported" |
| Parse to staging | Parquet, summary | Delete staging directory, mark job failed |
| Probe video | `videos` row draft | Import the flight without that video |
| Proxy and thumbnail | media files | Keep the flight; replay falls back to the original |
| Sync | `offset_us`, confidence | Offset 0, method `manual`, flag "needs sync" |
| Commit | rename staging, one catalog transaction | Roll back, delete the directory |

## 6. Video sync (`zf-sync`)

Goal: find `offset_us` such that `t_flight = t_video + offset_us`.

1. **Audio method** (camera on the airframe).
   - Extract 8 kHz mono audio. Compute a 50 Hz envelope of energy in the 100 to 2000 Hz band.
   - Build the reference from the log at 50 Hz: mean of motor outputs, or mean ESC RPM when present.
   - Remove the mean, normalise, and cross-correlate over lags of plus or minus the log duration.
   - Confidence = 1 - (second peak / first peak), with peaks at least 2 s apart.
2. **Motion method** (no audio, typical for goggles DVR).
   - Decode the proxy at 10 fps, compute mean absolute frame difference.
   - Reference: gyro magnitude from the log at 10 Hz. Cross-correlate as above.
3. **Metadata method.** Use the video's `creation_time` against the flight's UTC start when both exist.
   Camera clocks are unreliable, so this only seeds the search window.
4. **Manual.** The UI lets the user scrub video and plot independently, then lock them.
   A two-point lock also sets `drift_ppm`.

Auto results below confidence 0.5 are shown as "check sync".

## 7. Queries (`zf-store::query`)

Plot data is downsampled in SQL so the frontend never receives more than about two points per pixel:

```sql
SELECT bucket,
       min(t_us) AS t0, min(v) AS vmin, max(v) AS vmax,
       arg_min(v, t_us) AS vfirst, arg_max(v, t_us) AS vlast
FROM (
  SELECT t_us, "Volt" AS v,
         floor((t_us - $t_start) * $buckets / ($t_end - $t_start)) AS bucket
  FROM read_parquet($path)
  WHERE t_us BETWEEN $t_start AND $t_end AND inst = $inst
)
GROUP BY bucket ORDER BY bucket;
```

Two additions from the M0 measurements (decision 0004):

- **Min/max levels.** A 1 kHz series plotted over a whole 30-minute flight took 88 ms, above the
  50 ms budget. For message types above about 200 Hz the importer also writes a reduced copy at
  about 50 Hz (`telemetry/<TYPE>.l1.parquet`, min and max per bucket). Full-range plots read the
  level (6 ms in the test); zoomed plots read the raw file.
- **No per-frame SQL.** A single "value at time t" query took 8 ms. Replay and export load
  `canonical/signals.parquet` into memory once per flight and interpolate in Rust; `signals_at`
  reads from that cache.

Other queries: flight list with filters and sort, flights inside a map bounding box, parameter diff
between two configs, events for a flight, value of canonical signals at a time.

## 8. IPC contract (Tauri commands)

Types are defined once in Rust and exported to TypeScript with `specta` and `tauri-specta`.
(As built in M2: the TypeScript types are written by hand in `app/src/api.ts`, next to the one
function per command that the screens call. The commands marked "built" below exist.)

Built in M2: `app_info`, `library_open`, `library_info`, `flights_list` (filter `text`,
`vehicle_id`, `date_from`, `date_to`, `flags`, `tags`, `min_rating`, `bbox` as west, south, east, north; sort `by`, `descending`; no paging
yet), `vehicles_list`, `vehicle_get`, `vehicle_update` (`patch` = name, kind, frame, notes), `vehicle_create` (`name`),
`vehicle_merge` (`from`, `into`), `vehicle_delete` (only without flights), `vehicle_components` (`vehicle_id`, `path?`; reads a
`vehicle_components.json`, or removes the parts list), `vehicle_photos_add` (`vehicle_id`, `paths[]`), `vehicle_photo_remove` and `vehicle_photo_cover` (`vehicle_id`, `photo` as its path inside the library), `vehicle_configs`, `config_diff` (`before`, `after`), `config_params`,
`config_export` (`config_id`, `path`), `tags_list`, `flight_get`, `events_list` (`min_severity`), `flight_update` (title,
notes, location, rating, tags as the complete new set, `vehicle_id` to move the flight to another vehicle), `flight_delete`, `flight_overview` (canonical signals averaged into N
buckets over the flight, as JSON), `import_paths` (files or folders; options `link`, `date`,
`reimport`), `job_cancel`, and since M3 `series_index` (per message type of a flight: rows, rate, instances, fields with
units and whether numeric; the canonical signals appear first as type `Signals`), `series_get` (`flight_id`, `request` =
`msg_type`, `field`, `instance`, `from_s`, `to_s`, `buckets`; returns `t_s[]`, `min[]`, `max[]` and the sample count, read
from the min/max level file when a bucket is 40 ms or wider), `video_attach` (`flight_id`, `paths[]`, `link`, `max_height?`, `find_place?`; progress carries `stage` = `copy` | `compare`; events
`video://progress {job_id, flight_id, done, total, current, fraction}` and `video://done`),
`video_sync` (`file_id`, `method?` = `audio` | `motion`; returns a job id; events `sync://progress {job_id, file_id, fraction}`
and `sync://done {job_id, file_id, found?, placed, cancelled, error?}` with `found` = `{method, offset_us, confidence, score}`;
the video is placed only when `confidence` is at least 0.5), `video_export` (`file_id`, `options` = `from_s?`, `to_s?`, `privacy`, `units`,
`max_height`, `layout?` = `{widgets: [{kind, anchor, size?}]}`, `hardware?`; `path`, `whole_flight?`; returns a job id; events `export://progress {job_id, file_id, fraction}` and
`export://done {job_id, file_id, exported?, cancelled, error?}`; `exported.encoder` says what encoded it: `software`, `nvenc`, `qsv`, `vaapi` or `video_toolbox`),
`flight_export_mcap` (`flight_id`, `options` = `videos`, `original_log`; `path`; returns a job id; events `mcap://progress {job_id, flight_id, fraction}` and
`mcap://done {job_id, flight_id, exported?, cancelled, error?}` with `exported` = `{path, bytes, messages, channels, attachments, video_frames}`; the CLI has the same as `zf mcap`), `video_set_offset` (`file_id`, `offset_us`, `drift_ppm?`; with
`drift_ppm` it is a two-point lock: a second of video lasts `1 + drift_ppm / 1e6` seconds of flight), `video_reset` (`file_id`; one step back per call, returns the flight's
videos), `video_move` (`file_id`, `by`; returns the flight's videos), `video_remove`. `videos.sync_method` says what holds a
video in place: `metadata`, `manual`, or nothing: `none` (starts where the video before it in `seq` ends) or `before` (ends
where the fixed video after it starts); the loose ones are laid out again after every change and the result kept in `offset_us`. `flight_get` includes `videos[]`
with absolute paths of the playback copy and thumbnail for the asset protocol. Events: `job://progress {job_id, done, total, current}`,
`job://done {job_id, imported, already_there, dated, undated, failed[], cancelled, flight_ids}`,
`library://changed`. Errors are `{code, message}`.

**Network.** The app makes no network requests unless the user turns on "Show a street map behind
the tracks". Then MapLibre GL loads style, glyphs and vector tiles from
`https://tiles.openfreemap.org` (the only host the content security policy allows). That server
sees the client's address and the area viewed; no flight data is sent. Offline, or with the
switch off, the map is the tracks on a plain surface.

Outside the desktop shell (`npm run dev` in a browser) `api.ts` answers from `mock.ts`, so the
screens can be worked on and screenshotted without building the app.

| Command | Arguments | Returns |
|---|---|---|
| `library_open` | `path` | `LibraryInfo` |
| `import_paths` | `paths[]`, `options {copy, vehicle_id?}` | `job_id` |
| `job_cancel` | `job_id` | none |
| `flights_list` | `filter {text, tags, vehicle, date_from, date_to, bbox, event_kinds, min_severity, has_video}`, `sort`, `page` | `FlightSummary[]` with badges, `total` |
| `flight_get` | `flight_id` | `FlightDetail` (videos, series index with fields and instances, config) |
| `events_list` | `flight_id`, `kinds?`, `min_severity?` | `Event[]` |
| `flight_update` | `flight_id`, `patch {title, notes, location, rating, tags, vehicle_id}` | `FlightDetail` |
| `flight_delete` | `flight_id`, `keep_files` | none |
| `series_get` | `flight_id`, `msg_type`, `field`, `inst?`, `t_start`, `t_end`, `buckets` | `SeriesChunk` (binary) |
| `track_get` | `flight_id` | `TrackPoints` (binary) |
| `signals_at` | `flight_id`, `t_us` | `SignalSnapshot` |
| `event_add` / `event_delete` | marker fields | `Event` |
| `video_set_sync` | `file_id`, `offset_us`, `drift_ppm?` | `Video` |
| `video_resync` | `file_id`, `method` | `job_id` |
| `vehicles_list` / `vehicle_upsert` | fields | `Vehicle[]` / `Vehicle` |
| `config_diff` | `config_a`, `config_b` | `ParamDiff[]` |
| `export_video` | `flight_id`, `file_id`, `range`, `layout`, `quality`, `out_path` | `job_id` |
| `export_mcap` | `flight_id`, `out_path` | `job_id` |

| `flight_analysis` | `flight_id`, `id?` | `{ids, record, running}`: the stored analyses, one of them, a running one |
| `flight_analyze` | `flight_id` | `job_id`; progress as `analysis://progress` (all stages each time), result as `analysis://done` |
| `analysis_check` | `flight_id` | `{project, aislang, problems[]}`: what stands in the way of a run |
| `analysis_series` | `flight_id`, `metric`, `start_s`, `end_s` | a metric in steps (min, mean, max), for the plot under a citation |
| `analysis_set_project` | `path?` | the folder of the aiSlang project in use |

Events from backend to frontend: `job://progress {job_id, stage, fraction, message}`,
`job://done {job_id, result}`, `job://failed {job_id, error}`, `library://changed {flight_ids}`.

Large numeric payloads (`series_get`, `track_get`) return raw little-endian `Float64Array` buffers
through Tauri's binary response path, not JSON. Video files are served to the webview through the
asset protocol, scoped to the library root.

## 9. Frontend

| Screen | Content |
|---|---|
| Library | Flight table or cards with event badges, filter bar including event kind and severity, map of all tracks, drop zone, job tray |
| Flight | Video player, map with track and marker, plot stack, timeline with mode bands and event ticks, event list, notes, sync control |
| Vehicles | Vehicle list, component sheet, config history, parameter diff |
| Settings | Library path, units, copy-or-link default, ffmpeg path, tile source |

- State: TanStack Query for server data, Zustand for the playback clock and UI state.
- Playback clock: `t_us = video.currentTime * 1e6 * (1 + drift_ppm / 1e6) + offset_us`. A
  `requestVideoFrameCallback` loop updates the marker and cursors; plots only redraw their cursor line.
- Plot presets: Attitude, Battery, Vibration, Motors, Altitude and speed, RC input. A field picker
  adds any raw series, listed from `series_fields` with units.
- Units are converted in the frontend from SI.

## 10. Video export (`zf-render` and `zf-media`)

```
signals.parquet --> frame state at output fps --> tiny-skia RGBA frames --+
                                                                          | stdin (rawvideo)
source video ---------------------------------------------> ffmpeg -filter_complex overlay --> output.mp4
```

- Layout presets are JSON: a list of widgets with anchor, size and options. MVP widgets: mini-map
  (track, position, heading), altitude, speed, battery (volts, amps, mAh), flight mode, captions.
- The mini-map draws the track on a plain background by default. Cached tiles are used when present.
- Overlay frames are drawn at the output resolution; widgets cache static layers and redraw only
  what changes.
- Encoder choice at run time: hardware encoder if ffmpeg reports one (VAAPI, NVENC, VideoToolbox),
  else the software encoder of the bundled build. Audio is copied from the source.
- A privacy option replaces coordinates with a track-relative view and hides the home point.
- Expected speed: at least real time for 1080p on a recent laptop.

## 11. Configuration, errors, logging

- App config: `~/.config/zipflight/config.toml` (library path, units, ffmpeg path, last window state).
- Errors: `thiserror` enums per crate, wrapped in `AppError {code, message, detail}`. Codes are stable
  strings such as `ingest.unsupported_format`, `store.locked`, `media.ffmpeg_missing`.
- Logs: `tracing` with a daily rotating file; a "Copy diagnostics" button collects version, OS and the
  last log lines.

## 12. Testing

| Level | What | How |
|---|---|---|
| Parser correctness | Rust output equals pymavlink and pyulog output | Golden tests: `tools/` scripts dump reference values, tests compare every field |
| Synthetic data | Known tracks, offsets and events | `tests/make_synthetic.py`, extended with PX4 and an audio track |
| Sync | Recovers a known offset within 100 ms | Synthetic video with motor tone; a small set of real flight pairs |
| Store | Migrations, idempotent import, rollback | Temp libraries; import twice; kill mid-import |
| Queries | Downsampling keeps extremes | Property tests against naive computation |
| IPC | Commands and types | Rust integration tests on the command layer without a window |
| End to end | Import, replay, export | WebDriver via `tauri-driver` on Linux CI |
| Performance | Import and query budgets | Criterion benchmarks on a 500 MB log, tracked in CI |

Budgets: import at least 10 MB/s of log; `series_get` under 50 ms for 2,000 buckets; flight list
under 100 ms for 5,000 flights.

## 13. Packaging

- Linux: AppImage and `.deb`. Windows: MSI. macOS: signed DMG (later).
- ffmpeg and ffprobe ship as Tauri sidecars, with a setting to use the system binaries instead.
- CI: GitHub Actions matrix; `cargo fmt`, `clippy`, tests, benchmarks on Linux; release builds on tags.
- Auto-update is out of scope for the MVP.

## 14. Flight analysis (`zf-store::analysis`, `analysis/`)

An analysis says what is wrong in a flight, how it shows, why, whether the previous recommendation
worked, and what to do. It is made by language-model agents, defined as an aiSlang project in
`analysis/`. ZipFlight is the driver; aiSlang runs the agents. Besides the optional street map,
nothing else in ZipFlight uses the network (see `PRIVACY.md`).

**Why agents in groups.** A log does not fit a model's context, and a model that has spent its
context on raw numbers reasons poorly. So eight specialists each see one group of telemetry, and
the Analyzer sees their reports only.

| Group (agent label) | Covers |
|---|---|
| `power` | battery voltage and sag, the board's supply, thrust lost to low voltage |
| `vibration` | vibration levels, clipping, IMU noise, filters |
| `motors` | motor outputs: saturation, imbalance, hover throttle |
| `control` | wanted against actual attitude and rates, PID terms, oscillation |
| `estimation` | EKF innovations, compass, GPS, barometer, lane switches |
| `pilot` | sticks, radio link, modes, arming, failsafes: commanded or not |
| `system` | loop time, load, internal errors, dropped log data, what the logging rates can show |
| `config` | parameters against the defaults and the described hardware |

The groups, their metrics, limits and parameters are one table in `analysis/groups.rs`.

**The run** (`driver.rs`, `run_analysis`):

1. `Library::plan_analysis` reads what is needed from the catalog and writes
   `<flight>/analysis/context.json` (first time stamp, events, series index, vehicle). From here on
   the catalog is not used: the app keeps it open, and the tools below read files only.
2. Per group a **digest** is computed (`groups::digest`): statistics over the armed time, minimum,
   mean and maximum per window, where common limits were crossed and for how long, counters,
   parameters with their defaults, events. 9 to 24 kB per group for a 20 minute flight. The
   specialist gets it in its request, so most turns need no tool call.
3. Specialists run three at a time. One agent turn is one `aislang mcp-serve --stdio` process and
   one `aislang_run_pipeline` call with the agent's label (`aislang.rs`). aiSlang has no fan-out
   and no agent-as-tool, so the fan-out is the driver's.
4. A reply must be one JSON object (`GroupReport`). aiSlang enforces no reply schema, so the
   prompts carry it, the driver parses leniently (code fences, `m:ss` times, numbers with units)
   and asks once more when a reply does not fit.
5. **Every citation is checked** (`report::check_citation`): the cited span, event or parameter is
   read from the log again, and `checked {ok, note, min, max}` is written into the citation. A
   metric citation holds when its lowest and highest value lie within what the log has in that
   span, with a small tolerance.
6. The Analyzer gets the task "Analyse telemetry of the flight.", the flight's description, the
   checked group reports, and the previous recommendation; no telemetry and no hint at the problem.
   Its `AnalysisReport` is checked the same way.
7. The record is stored as `<flight>/analysis/<YYYYMMDDTHHMMSSZ>.json` (`AnalysisRecord`, schema
   `zipflight.analysis/1`): status, the report, every group's report, citation counts, what ran.
   No catalog table: a record is found by its flight's folder.

**Statements and citations.** One statement, many citations:

```json
{"statement": "Vibration on the X axis exceeds the normal level between 5:19 and 5:29.",
 "citations": [{"kind": "metric", "metric": "VIBE.VibeX", "min": 31, "max": 44, "unit": "m/s/s",
                "start_s": 319, "end_s": 329,
                "checked": {"ok": true, "note": "the log agrees", "min": 31.2, "max": 43.8}}]}
```

Kinds: `metric` (span, lowest and highest value), `event` (time and part of its text), `param`
(name and value). Times are seconds since the log started, the replay's clock. The schemas the
agents are given are `analysis/schemas/*.schema.json`; the Rust types are in `report.rs`.

**The previous recommendation** is the newest stored analysis with a recommendation among earlier
flights of the same vehicle, with the parameters that differ between that flight and this one
(`Library::previous_recommendation`). Each recommendation carries `verify`: what the next log must
show if it worked.

**Telemetry tools and the MCP server.** `tools.rs` has nine read-only tools over a flight's Parquet
files: `flight_overview`, `group_digest`, `metric_stats`, `metric_series`, `find_intervals`,
`spectrum`, `correlate`, `events`, `params`. Metrics are named `TYPE.Field`, `TYPE[n].Field` for
another instance, and `DRV.Name` for derived ones (attitude errors, motor spread and balance for
quad X, compass field length, acceleration length). `zf mcp-serve <library>` serves them as an MCP
server over standard input and output (`mcp.rs`, JSON-RPC written by hand, no dependency). aiSlang
starts MCP servers as container images only, so `analysis/mcp/build-image.sh` packs the local `zf`
into `zipflight.local/zf-mcp:local`; the project mounts `analysis/library`, a link the driver points
at the open library before each run.

**In the app.** The column beside the replay has two tabs, Plots and Analysis. The panel shows
the stages while a run lasts, then the report: verdict, the five parts, other findings, what could
not be judged, and each group's report. A citation shows whether the log confirmed it, takes the
replay to its time, and opens into a small plot of that metric around the span with the cited
lowest and highest value drawn in.

**CLI.** `zf analyze --library L <flight>` runs and prints; `--show` prints the stored report,
`--json` the record, `--requests` what each agent would be sent, `--check` what stands in the way,
`--groups a,b` and `--parallel N` narrow a run, `--stand-in` runs the whole path with a stand-in
for the agents that turns crossed limits into findings without any model (for tests and for
trying the app's side).

**Settings.** Settings → Flight analysis shows the agents' folder and the `aislang` program in
use, lets the user choose either (`analysis_set_project`, `analysis_set_aislang`; kept in the
app's settings file), and lists what `analysis_check` finds, item by item: the agents (all nine
labels in `flight_analysis.ais`, and `aislang validate` accepts it), the program (it runs, and its
MCP server has a tool that runs one agent), the model proxy (it answers and serves this project's
model names, so a stack of another aiSlang project on the same port is told apart), the telemetry
server's image, and, for a flight, whether Docker can read the library. The Analysis tab only
points there. The same checks run before every analysis and in `zf analyze --check`.
Order of places: `ZF_ANALYSIS_DIR`, else the chosen folder, else `analysis/` of the source tree the
program was built from (an installed app has none); `ZF_AISLANG`, else the chosen program, else
the `PATH`, `~/.cargo/bin`, `~/.local/bin` (an app started from the desktop does not get a
terminal's `PATH`). `AISLANG_LITELLM_URL` names the proxy, default `http://localhost:4000`.

**Which aiSlang.** One agent turn is a call of `aislang_run_pipeline`, or of `aislang_chat_turn`
where the installed aiSlang does not have the former yet; the runner asks `tools/list` once and
takes what is there. A program with neither is reported by the checks, not by a failed run.

**Limits of aiSlang that shape this** (version 0.5.0-dev): no fan-out or agent-as-tool; no reply
schema enforcement; no `max_tokens` on requests (`analysis/tools/litellm_max_tokens.py` sets it in
the generated LiteLLM configuration); at most 8 tool rounds per turn; MCP servers as images only;
the LiteLLM proxy takes host port 4000, so one project's stack at a time.

**Batch API.** Anthropic's Message Batches API halves the price for requests that can wait. It
cannot be used through aiSlang: its runtime calls LiteLLM's chat endpoint one request at a time.
A tool-using turn would also need one batch per tool round. It would fit a variant where the
specialists get the digest and no tools: one batch of eight requests, then one for the Analyzer,
through a direct client or batch support in aiSlang. Not built.

**Tests.** `crates/zf-store/tests/analysis.rs`: a synthetic log with a known fault; the tools find
it, the digest lists it, citations about it are confirmed and wrong ones are not, the MCP server
answers, the driver stores a checked record, repairs a reply, tells the next flight what was
recommended, and the aiSlang project names every group. No test calls a model.
