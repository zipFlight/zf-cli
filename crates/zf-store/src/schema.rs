// SPDX-License-Identifier: AGPL-3.0-or-later
//! Catalog schema. See docs/LLD.md section 3.
//!
//! Foreign keys are documented in comments instead of declared: DuckDB checks them eagerly
//! inside a transaction, which gets in the way of replacing a flight's rows in one go.

/// Version written by this build.
pub const SCHEMA_VERSION: i32 = 3;

/// Every schema step, oldest first. A new library runs them all; an older one runs what it lacks.
pub const MIGRATIONS: &[(i32, &str)] = &[(1, SCHEMA_V1), (2, SCHEMA_V2), (3, SCHEMA_V3)];

/// Version 3: a small height profile per flight, for list thumbnails of flights without a GPS
/// track. Filled in when a flight is imported, and for older flights when the library is opened.
pub const SCHEMA_V3: &str = r#"
ALTER TABLE flights ADD COLUMN alt_preview VARCHAR;    -- JSON array of metres, null where unknown
"#;

/// Version 2: where a flight's start time came from. Flights without GPS time can now carry a
/// date taken from the file's path or given by the user.
pub const SCHEMA_V2: &str = r#"
ALTER TABLE flights ADD COLUMN start_source VARCHAR;   -- gps | user | path
UPDATE flights SET start_source = 'gps' WHERE start_utc IS NOT NULL;
"#;

pub const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL, applied_at TIMESTAMP NOT NULL);

CREATE TABLE vehicles (
  vehicle_id   VARCHAR PRIMARY KEY,
  name         VARCHAR NOT NULL,
  kind         VARCHAR,               -- copter, plane, rover, sub
  board        VARCHAR,
  board_uid    VARCHAR,               -- from the log, used for matching
  frame        VARCHAR,
  components   VARCHAR,               -- vehicle_components.json content
  notes        VARCHAR,
  created_at   TIMESTAMP NOT NULL
);

CREATE TABLE configs (                -- one per distinct parameter set
  config_id    VARCHAR PRIMARY KEY,   -- hash of the sorted name=value pairs
  vehicle_id   VARCHAR,               -- vehicles.vehicle_id
  firmware     VARCHAR,
  autopilot    VARCHAR,               -- ardupilot | px4
  first_seen   TIMESTAMP NOT NULL
);

CREATE TABLE config_params (
  config_id    VARCHAR NOT NULL,      -- configs.config_id
  name         VARCHAR NOT NULL,
  value        DOUBLE,
  PRIMARY KEY (config_id, name)
);

CREATE TABLE flights (
  flight_id     VARCHAR PRIMARY KEY,  -- first 16 hex digits of the log's BLAKE3 hash
  vehicle_id    VARCHAR,
  config_id     VARCHAR,
  title         VARCHAR,
  start_utc     TIMESTAMP,            -- null when the log has no GPS time
  utc_offset_us BIGINT,               -- t_us + offset = Unix microseconds
  first_t_us    BIGINT NOT NULL,
  last_t_us     BIGINT NOT NULL,
  duration_s    DOUBLE NOT NULL,
  armed_s       DOUBLE,
  distance_m    DOUBLE,
  max_alt_m     DOUBLE,
  max_speed_ms  DOUBLE,
  batt_used_mah DOUBLE,
  batt_min_v    DOUBLE,
  home_lat      DOUBLE,
  home_lon      DOUBLE,
  min_lon       DOUBLE,
  min_lat       DOUBLE,
  max_lon       DOUBLE,
  max_lat       DOUBLE,
  track_preview VARCHAR,              -- JSON array of [lat, lon], at most about 200 points
  location      VARCHAR,
  notes         VARCHAR,
  rating        TINYINT,
  messages      BIGINT,
  skipped_bytes BIGINT,
  dir           VARCHAR NOT NULL,     -- flight directory, relative to the library root
  imported_at   TIMESTAMP NOT NULL
);

CREATE TABLE files (
  file_id      VARCHAR PRIMARY KEY,   -- BLAKE3 of the content
  flight_id    VARCHAR NOT NULL,
  role         VARCHAR NOT NULL,      -- log | video | attachment
  rel_path     VARCHAR,               -- inside the flight directory; null when linked
  orig_path    VARCHAR,               -- where the file was imported from
  orig_name    VARCHAR,
  bytes        BIGINT,
  linked       BOOLEAN NOT NULL       -- true when the file was not copied into the library
);

CREATE TABLE series (                 -- one row per telemetry Parquet file
  flight_id      VARCHAR NOT NULL,
  msg_type       VARCHAR NOT NULL,
  row_count      BIGINT NOT NULL,
  rate_hz        DOUBLE,
  first_t_us     BIGINT,
  last_t_us      BIGINT,
  instance_field VARCHAR,             -- column that holds the instance number, if any
  rel_path       VARCHAR NOT NULL,
  level_path     VARCHAR,             -- min/max level for high-rate types
  PRIMARY KEY (flight_id, msg_type)
);

CREATE TABLE series_fields (          -- one row per column of that file
  flight_id    VARCHAR NOT NULL,
  msg_type     VARCHAR NOT NULL,
  field        VARCHAR NOT NULL,
  ordinal      SMALLINT NOT NULL,
  dtype        VARCHAR NOT NULL,
  unit         VARCHAR,
  PRIMARY KEY (flight_id, msg_type, field)
);

CREATE TABLE series_instances (       -- only for multi-instance messages
  flight_id    VARCHAR NOT NULL,
  msg_type     VARCHAR NOT NULL,
  inst         SMALLINT NOT NULL,
  row_count    BIGINT NOT NULL,
  PRIMARY KEY (flight_id, msg_type, inst)
);

CREATE SEQUENCE event_seq;
CREATE TABLE events (
  event_id     BIGINT PRIMARY KEY DEFAULT nextval('event_seq'),
  flight_id    VARCHAR NOT NULL,
  t_us         BIGINT NOT NULL,
  kind         VARCHAR NOT NULL,      -- mode | arm | disarm | failsafe | error | crash | message | marker
  severity     TINYINT NOT NULL,      -- 0 info, 1 notice, 2 warning, 3 error
  code         VARCHAR,
  text         VARCHAR,
  user_made    BOOLEAN NOT NULL DEFAULT FALSE
);
CREATE INDEX events_by_flight ON events (flight_id);

CREATE TABLE tags (tag VARCHAR PRIMARY KEY, color VARCHAR);
CREATE TABLE flight_tags (flight_id VARCHAR NOT NULL, tag VARCHAR NOT NULL, PRIMARY KEY (flight_id, tag));

CREATE VIEW flight_badges AS
SELECT flight_id,
       count(*) FILTER (WHERE kind = 'failsafe' AND severity >= 2) AS failsafes,
       count(*) FILTER (WHERE kind = 'error' AND severity >= 2)    AS errors,
       count(*) FILTER (WHERE kind = 'crash' AND severity >= 2)    AS crashes,
       count(*) FILTER (WHERE user_made)                           AS markers
FROM events
GROUP BY flight_id;
"#;
