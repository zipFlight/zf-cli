// SPDX-License-Identifier: AGPL-3.0-or-later
//! The DuckDB catalog: one file that indexes every flight in a library.

use std::path::Path;

use duckdb::{Connection, params};
use serde::Serialize;
use zf_model::{Event, EventKind, FieldType, Severity};

use crate::dates::StartSource;
use crate::error::{Result, StoreError};
use crate::parquet_sink::SeriesInfo;
use crate::schema::{MIGRATIONS, SCHEMA_VERSION};
use crate::summary::FlightStats;

/// One row of the flight list.
#[derive(Debug, Clone, Serialize)]
pub struct FlightRow {
    pub flight_id: String,
    pub title: Option<String>,
    pub vehicle: Option<String>,
    pub start_utc: Option<String>,
    /// `gps` when the time comes from the log; `user` or `path` when it is a date supplied from
    /// outside, which is only as exact as that source.
    pub start_source: Option<String>,
    pub duration_s: f64,
    pub armed_s: Option<f64>,
    pub distance_m: Option<f64>,
    pub max_alt_m: Option<f64>,
    pub max_speed_ms: Option<f64>,
    pub batt_used_mah: Option<f64>,
    pub batt_min_v: Option<f64>,
    pub failsafes: i64,
    pub errors: i64,
    pub crashes: i64,
    pub dir: String,
}

/// Everything the catalog records about a new flight.
pub struct NewFlight<'a> {
    pub flight_id: &'a str,
    pub file_id: &'a str,
    pub title: &'a str,
    pub dir: &'a str,
    pub autopilot: &'a str,
    pub source_rel_path: Option<&'a str>,
    pub source_orig_path: &'a str,
    pub source_name: &'a str,
    pub source_bytes: u64,
    pub linked: bool,
    pub messages: u64,
    pub skipped_bytes: u64,
    pub stats: &'a FlightStats,
    /// Start time as Unix microseconds and where it came from.
    pub start: Option<(i64, StartSource)>,
    pub series: &'a [SeriesInfo],
    /// Message types that have a min/max level file, with its relative path.
    pub levels: &'a [(String, String)],
}

/// One telemetry file as the catalog records it.
#[derive(Debug, Clone)]
pub struct SeriesFile {
    pub flight_id: String,
    pub dir: String,
    pub msg_type: String,
    pub rel_path: String,
    pub row_count: i64,
}

pub struct Catalog {
    conn: Connection,
}

impl Catalog {
    /// Opens the catalog file, creating it and its schema when missing.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        let catalog = Catalog { conn };
        catalog.migrate()?;
        Ok(catalog)
    }

    pub fn open_in_memory() -> Result<Self> {
        let catalog = Catalog {
            conn: Connection::open_in_memory()?,
        };
        catalog.migrate()?;
        Ok(catalog)
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version
             (version INTEGER NOT NULL, applied_at TIMESTAMP NOT NULL)",
        )?;
        let current: i32 = self.conn.query_row(
            "SELECT coalesce(max(version), 0) FROM schema_version",
            [],
            |r| r.get(0),
        )?;
        if current > SCHEMA_VERSION {
            return Err(StoreError::Invalid(format!(
                "this library was written by a newer ZipFlight (schema {current}, this build knows {SCHEMA_VERSION})"
            )));
        }
        for (version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > current) {
            self.conn.execute_batch("BEGIN")?;
            let applied = self.conn.execute_batch(sql).and_then(|()| {
                self.conn.execute(
                    "INSERT INTO schema_version VALUES (?, now()::TIMESTAMP)",
                    params![version],
                )
            });
            if let Err(err) = applied {
                let _ = self.conn.execute_batch("ROLLBACK");
                return Err(err.into());
            }
            self.conn.execute_batch("COMMIT")?;
        }
        Ok(())
    }

    /// Deletes every row of a flight and returns its directory, or `None` when there is no such
    /// flight. Vehicles and configs stay: other flights may share them.
    pub fn delete_flight(&self, flight_id: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT dir FROM flights WHERE flight_id = ?")?;
        let mut rows = stmt.query(params![flight_id])?;
        let dir: String = match rows.next()? {
            Some(row) => row.get(0)?,
            None => return Ok(None),
        };
        self.conn.execute_batch("BEGIN")?;
        let tables = [
            "events",
            "series_instances",
            "series_fields",
            "series",
            "files",
            "flight_tags",
            "flights",
        ];
        for table in tables {
            let sql = format!("DELETE FROM {table} WHERE flight_id = ?");
            if let Err(err) = self.conn.execute(&sql, params![flight_id]) {
                let _ = self.conn.execute_batch("ROLLBACK");
                return Err(err.into());
            }
        }
        self.conn.execute_batch("COMMIT")?;
        Ok(Some(dir))
    }

    /// Start time of a flight as `(Unix microseconds, source)`; `None` when it has no date.
    pub fn flight_start(&self, flight_id: &str) -> Result<Option<(i64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT epoch_us(start_utc), start_source FROM flights
             WHERE flight_id = ? AND start_utc IS NOT NULL",
        )?;
        let mut rows = stmt.query(params![flight_id])?;
        Ok(match rows.next()? {
            Some(row) => Some((
                row.get(0)?,
                row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            )),
            None => None,
        })
    }

    /// Sets a flight's start time from a source other than the log.
    pub fn set_flight_start(
        &self,
        flight_id: &str,
        unix_us: i64,
        source: StartSource,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE flights SET start_utc = make_timestamp(CAST(? AS BIGINT)), start_source = ?
             WHERE flight_id = ?",
            params![unix_us, source.as_str(), flight_id],
        )?;
        Ok(())
    }

    /// The flight a file already belongs to, if it was imported before.
    pub fn flight_of_file(&self, file_id: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT flight_id FROM files WHERE file_id = ?")?;
        let mut rows = stmt.query(params![file_id])?;
        Ok(match rows.next()? {
            Some(row) => Some(row.get(0)?),
            None => None,
        })
    }

    /// Writes all rows of a new flight in one transaction.
    pub fn insert_flight(&self, f: &NewFlight) -> Result<()> {
        self.conn.execute_batch("BEGIN")?;
        match self.insert_flight_rows(f) {
            Ok(()) => Ok(self.conn.execute_batch("COMMIT")?),
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    fn insert_flight_rows(&self, f: &NewFlight) -> Result<()> {
        let s = f.stats;
        let vehicle_id = self.upsert_vehicle(s)?;
        let config_id = self.upsert_config(s, &vehicle_id, f.autopilot)?;
        let bbox = s.bbox();
        let home = s.home();

        self.conn.execute(
            "INSERT INTO flights (flight_id, vehicle_id, config_id, title, start_utc, utc_offset_us,
                first_t_us, last_t_us, duration_s, armed_s, distance_m, max_alt_m, max_speed_ms,
                batt_used_mah, batt_min_v, home_lat, home_lon, min_lon, min_lat, max_lon, max_lat,
                track_preview, messages, skipped_bytes, dir, start_source, imported_at)
             VALUES (?, ?, ?, ?, make_timestamp(CAST(? AS BIGINT)), ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                ?, ?, ?, ?, ?, ?, ?, ?, ?, now()::TIMESTAMP)",
            params![
                f.flight_id,
                vehicle_id,
                config_id,
                f.title,
                f.start.map(|(us, _)| us),
                s.utc_offset_us,
                s.first_t_us,
                s.last_t_us,
                s.duration_s(),
                s.armed_us as f64 / 1e6,
                (!s.track.is_empty()).then_some(s.distance_m),
                s.max_alt_m,
                s.max_speed_ms,
                s.batt_used_mah,
                s.batt_min_v,
                home.map(|h| h.lat),
                home.map(|h| h.lon),
                bbox.map(|b| b.0),
                bbox.map(|b| b.1),
                bbox.map(|b| b.2),
                bbox.map(|b| b.3),
                s.track_preview_json(),
                f.messages as i64,
                f.skipped_bytes as i64,
                f.dir,
                f.start.map(|(_, source)| source.as_str()),
            ],
        )?;

        self.conn.execute(
            "INSERT INTO files (file_id, flight_id, role, rel_path, orig_path, orig_name, bytes, linked)
             VALUES (?, ?, 'log', ?, ?, ?, ?, ?)",
            params![
                f.file_id,
                f.flight_id,
                f.source_rel_path,
                f.source_orig_path,
                f.source_name,
                f.source_bytes as i64,
                f.linked
            ],
        )?;

        let mut series = self.conn.prepare(
            "INSERT INTO series (flight_id, msg_type, row_count, rate_hz, first_t_us, last_t_us,
                instance_field, rel_path, level_path) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )?;
        let mut fields = self.conn.prepare(
            "INSERT INTO series_fields (flight_id, msg_type, field, ordinal, dtype, unit)
             VALUES (?, ?, ?, ?, ?, ?)",
        )?;
        let mut instances = self.conn.prepare(
            "INSERT INTO series_instances (flight_id, msg_type, inst, row_count) VALUES (?, ?, ?, ?)",
        )?;
        for info in f.series.iter().filter(|i| i.rows > 0) {
            let level = f
                .levels
                .iter()
                .find(|(t, _)| *t == info.msg_type)
                .map(|(_, p)| p.as_str());
            series.execute(params![
                f.flight_id,
                info.msg_type,
                info.rows as i64,
                Some(info.rate_hz()).filter(|r| *r > 0.0),
                info.first_t_us,
                info.last_t_us,
                info.instance_field,
                format!("telemetry/{}", info.file_name),
                level,
            ])?;
            for (ordinal, field) in info.fields.iter().enumerate() {
                // A log may repeat a column name; the first one wins.
                if info.fields[..ordinal].iter().any(|f| f.name == field.name) {
                    continue;
                }
                fields.execute(params![
                    f.flight_id,
                    info.msg_type,
                    field.name,
                    ordinal as i16,
                    dtype_name(field.dtype),
                    field.unit,
                ])?;
            }
            for (inst, rows) in &info.instances {
                instances.execute(params![
                    f.flight_id,
                    info.msg_type,
                    i16::from(*inst),
                    *rows as i64
                ])?;
            }
        }

        let mut events = self.conn.prepare(
            "INSERT INTO events (flight_id, t_us, kind, severity, code, text, user_made)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )?;
        for e in &s.events {
            events.execute(params![
                f.flight_id,
                e.t_us,
                kind_name(e.kind),
                severity_number(e.severity),
                e.code,
                e.text,
                e.user_made
            ])?;
        }
        Ok(())
    }

    /// Finds the vehicle by board id, or creates it.
    fn upsert_vehicle(&self, s: &FlightStats) -> Result<String> {
        let vehicle_id = match &s.board_uid {
            Some(uid) => format!("v{}", &blake3::hash(uid.as_bytes()).to_hex()[..12]),
            // No board id in the log: flights from the same kind of board share a vehicle.
            None => match &s.board {
                Some(board) => format!(
                    "v{}",
                    &blake3::hash(format!("board:{board}").as_bytes()).to_hex()[..12]
                ),
                None => "v_unknown".to_string(),
            },
        };
        let exists: i64 = self.conn.query_row(
            "SELECT count(*) FROM vehicles WHERE vehicle_id = ?",
            params![vehicle_id],
            |r| r.get(0),
        )?;
        if exists == 0 {
            let name = match (&s.board, &s.board_uid) {
                (Some(board), _) => board.clone(),
                _ => "Unknown vehicle".to_string(),
            };
            self.conn.execute(
                "INSERT INTO vehicles (vehicle_id, name, kind, board, board_uid, frame, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, now()::TIMESTAMP)",
                params![
                    vehicle_id,
                    name,
                    s.vehicle_kind,
                    s.board,
                    s.board_uid,
                    s.frame
                ],
            )?;
        }
        Ok(vehicle_id)
    }

    /// Finds the parameter set by its hash, or stores it. Self-adjusting parameters are ignored.
    fn upsert_config(&self, s: &FlightStats, vehicle_id: &str, autopilot: &str) -> Result<String> {
        let mut hasher = blake3::Hasher::new();
        let settings = || s.params.iter().filter(|(name, _)| !is_learned_param(name));
        for (name, value) in settings() {
            hasher.update(name.as_bytes());
            hasher.update(b"=");
            hasher.update(&value.to_le_bytes());
            hasher.update(b"\n");
        }
        let config_id = format!("c{}", &hasher.finalize().to_hex()[..16]);
        let exists: i64 = self.conn.query_row(
            "SELECT count(*) FROM configs WHERE config_id = ?",
            params![config_id],
            |r| r.get(0),
        )?;
        if exists == 0 {
            self.conn.execute(
                "INSERT INTO configs (config_id, vehicle_id, firmware, autopilot, first_seen)
                 VALUES (?, ?, ?, ?, now()::TIMESTAMP)",
                params![config_id, vehicle_id, s.firmware, autopilot],
            )?;
            let mut appender = self.conn.appender("config_params")?;
            for (name, value) in settings() {
                let value = value.is_finite().then_some(*value);
                appender.append_row(params![config_id, name, value])?;
            }
            appender.flush()?;
        }
        Ok(config_id)
    }

    /// All flights, newest first; flights without a date come last.
    pub fn list_flights(&self) -> Result<Vec<FlightRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.flight_id, f.title, v.name,
                    strftime(f.start_utc, '%Y-%m-%d %H:%M:%S'),
                    f.duration_s, f.armed_s, f.distance_m, f.max_alt_m, f.max_speed_ms,
                    f.batt_used_mah, f.batt_min_v,
                    coalesce(b.failsafes, 0), coalesce(b.errors, 0), coalesce(b.crashes, 0), f.dir,
                    f.start_source
             FROM flights f
             LEFT JOIN vehicles v USING (vehicle_id)
             LEFT JOIN flight_badges b USING (flight_id)
             ORDER BY f.start_utc DESC NULLS LAST, f.title DESC, f.imported_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(FlightRow {
                flight_id: r.get(0)?,
                title: r.get(1)?,
                vehicle: r.get(2)?,
                start_utc: r.get(3)?,
                duration_s: r.get(4)?,
                armed_s: r.get(5)?,
                distance_m: r.get(6)?,
                max_alt_m: r.get(7)?,
                max_speed_ms: r.get(8)?,
                batt_used_mah: r.get(9)?,
                batt_min_v: r.get(10)?,
                failsafes: r.get(11)?,
                errors: r.get(12)?,
                crashes: r.get(13)?,
                dir: r.get(14)?,
                start_source: r.get(15)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Every telemetry file of every flight.
    pub fn series_files(&self) -> Result<Vec<SeriesFile>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.flight_id, f.dir, s.msg_type, s.rel_path, s.row_count
             FROM series s JOIN flights f USING (flight_id) ORDER BY 1, 3",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SeriesFile {
                flight_id: r.get(0)?,
                dir: r.get(1)?,
                msg_type: r.get(2)?,
                rel_path: r.get(3)?,
                row_count: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// `(flight_id, dir, file_id, rel_path)` for every file copied into the library.
    pub fn stored_files(&self) -> Result<Vec<(String, String, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT x.flight_id, f.dir, x.file_id, x.rel_path
             FROM files x JOIN flights f USING (flight_id)
             WHERE NOT x.linked AND x.rel_path IS NOT NULL ORDER BY 1",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Number of rows in a Parquet file, counted by DuckDB.
    pub fn parquet_rows(&self, path: &Path) -> Result<i64> {
        let sql = format!(
            "SELECT count(*) FROM read_parquet({})",
            sql_string(&path.to_string_lossy())
        );
        Ok(self.conn.query_row(&sql, [], |r| r.get(0))?)
    }
}

/// Parameters the autopilot rewrites by itself (counters, ground pressure, gyro calibration,
/// learned hover throttle). They change on every flight, so they are left out of a config;
/// otherwise no two flights would ever share one. The per-flight `params.param` keeps them.
pub fn is_learned_param(name: &str) -> bool {
    // PX4: flight counters.
    if name == "COM_FLIGHT_UUID" || name.starts_with("LND_FLIGHT_T_") {
        return true;
    }
    name.starts_with("STAT_")
        || name.ends_with("_GND_PRESS")
        || name.ends_with("_CALTEMP")
        || (name.starts_with("INS_GYR") && name.contains("OFFS"))
        || name == "MOT_THST_HOVER"
}

/// Quotes a string as a SQL literal.
pub(crate) fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Quotes a name as a SQL identifier.
pub(crate) fn sql_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn dtype_name(dtype: FieldType) -> &'static str {
    match dtype {
        FieldType::I8 => "i8",
        FieldType::U8 => "u8",
        FieldType::I16 => "i16",
        FieldType::U16 => "u16",
        FieldType::I32 => "i32",
        FieldType::U32 => "u32",
        FieldType::I64 => "i64",
        FieldType::U64 => "u64",
        FieldType::F32 => "f32",
        FieldType::F64 => "f64",
        FieldType::Bool => "bool",
        FieldType::Str => "string",
        FieldType::I16Array => "i16[]",
    }
}

fn kind_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::Mode => "mode",
        EventKind::Arm => "arm",
        EventKind::Disarm => "disarm",
        EventKind::Failsafe => "failsafe",
        EventKind::Error => "error",
        EventKind::Crash => "crash",
        EventKind::Message => "message",
        EventKind::Marker => "marker",
    }
}

fn severity_number(severity: Severity) -> i8 {
    severity as i8
}

/// Rows of the `events` table for one flight, in time order. Used by tests and the CLI.
pub fn events_of(catalog: &Catalog, flight_id: &str) -> Result<Vec<Event>> {
    let mut stmt = catalog.conn.prepare(
        "SELECT t_us, kind, severity, code, text, user_made FROM events
         WHERE flight_id = ? ORDER BY t_us, event_id",
    )?;
    let rows = stmt.query_map(params![flight_id], |r| {
        let kind: String = r.get(1)?;
        let severity: i8 = r.get(2)?;
        Ok(Event {
            t_us: r.get(0)?,
            kind: match kind.as_str() {
                "mode" => EventKind::Mode,
                "arm" => EventKind::Arm,
                "disarm" => EventKind::Disarm,
                "failsafe" => EventKind::Failsafe,
                "error" => EventKind::Error,
                "crash" => EventKind::Crash,
                "marker" => EventKind::Marker,
                _ => EventKind::Message,
            },
            severity: match severity {
                0 => Severity::Info,
                1 => Severity::Notice,
                2 => Severity::Warning,
                _ => Severity::Error,
            },
            code: r.get(3)?,
            text: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            user_made: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}
