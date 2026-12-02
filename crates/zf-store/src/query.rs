// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read and edit queries behind the desktop app's screens. See docs/LLD.md sections 7 and 8.

use std::path::Path;

use duckdb::types::Value as Sql;
use duckdb::{params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, sql_string};
use crate::dates::parse_user_date;
use crate::error::{Result, StoreError};
use crate::schema::SCHEMA_VERSION;
use crate::{Library, canonical};

/// One row of the flight list.
#[derive(Debug, Clone, Serialize)]
pub struct FlightRow {
    pub flight_id: String,
    pub title: Option<String>,
    pub vehicle_id: Option<String>,
    pub vehicle: Option<String>,
    /// `YYYY-MM-DD HH:MM:SS`, UTC.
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
    pub markers: i64,
    pub rating: Option<i8>,
    pub location: Option<String>,
    /// `[[lat, lon], ...]`, about 200 points, for a thumbnail of the track.
    pub track_preview: Option<serde_json::Value>,
    pub dir: String,
    /// The user's tags, sorted.
    pub tags: Vec<String>,
    /// Height above the start in metres at evenly spaced times over the flight, null where
    /// unknown. For a thumbnail when there is no track.
    pub alt_preview: Option<serde_json::Value>,
    /// Number of videos attached.
    pub videos: i64,
    /// A frame of the first video, as a path relative to the library folder.
    pub video_thumb: Option<String>,
}

/// Which flights to list. Every condition that is set must hold.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FlightFilter {
    /// Words to find in the title, notes, location or vehicle name; all must match.
    pub text: Option<String>,
    pub vehicle_id: Option<String>,
    /// Only flights flown with this parameter set.
    pub config_id: Option<String>,
    /// First and last day, `YYYY-MM-DD`, both included.
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    /// Only flights with at least one of these: `failsafe`, `error`, `crash`, `marker`.
    pub flags: Vec<String>,
    /// Only flights that carry every one of these tags.
    pub tags: Vec<String>,
    /// Only flights rated at least this (1 to 5).
    pub min_rating: Option<i8>,
    /// Only flights whose track touches this area: west, south, east, north in degrees.
    pub bbox: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    #[default]
    Start,
    Title,
    Duration,
    Distance,
    MaxAlt,
    Imported,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct FlightSort {
    pub by: SortKey,
    pub descending: bool,
}

impl Default for FlightSort {
    fn default() -> Self {
        FlightSort {
            by: SortKey::Start,
            descending: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VehicleRow {
    pub vehicle_id: String,
    pub name: String,
    pub kind: Option<String>,
    pub board: Option<String>,
    pub frame: Option<String>,
    pub flights: i64,
    /// Its first photo, as a path inside the library.
    pub photo: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryInfo {
    pub root: String,
    pub schema_version: i32,
    pub flights: i64,
    pub vehicles: i64,
    /// Sum of the logged time of all flights, seconds.
    pub total_duration_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventRow {
    pub event_id: i64,
    pub t_us: i64,
    /// Seconds since the start of the log.
    pub t_s: f64,
    pub kind: String,
    pub severity: i8,
    pub code: Option<String>,
    pub text: Option<String>,
    pub user_made: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileRow {
    pub role: String,
    pub name: Option<String>,
    pub orig_path: Option<String>,
    pub bytes: Option<i64>,
    pub linked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeriesRow {
    pub msg_type: String,
    pub rows: i64,
    pub rate_hz: Option<f64>,
    pub fields: i64,
}

/// Everything the flight page shows besides plots.
#[derive(Debug, Clone, Serialize)]
pub struct FlightDetail {
    #[serde(flatten)]
    pub row: FlightRow,
    pub notes: Option<String>,
    pub firmware: Option<String>,
    pub autopilot: Option<String>,
    pub config_id: Option<String>,
    pub first_t_us: i64,
    pub last_t_us: i64,
    pub messages: Option<i64>,
    pub skipped_bytes: Option<i64>,
    pub imported_at: String,
    pub files: Vec<FileRow>,
    pub series: Vec<SeriesRow>,
    /// Filled in by [`Library::flight`]; the catalog alone does not know absolute paths.
    #[serde(rename = "video_list")]
    pub videos: Vec<crate::video::VideoRow>,
}

/// Changes to the fields a user edits. A field left out stays as it is; an empty text or a
/// rating of 0 clears the field.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FlightPatch {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub location: Option<String>,
    pub rating: Option<i8>,
    /// The complete new set of tags; an empty list removes them all.
    pub tags: Option<Vec<String>>,
    /// Moves the flight to another vehicle.
    pub vehicle_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TagRow {
    pub tag: String,
    pub flights: i64,
}

/// Longest tag kept, in characters.
const TAG_MAX_CHARS: usize = 40;

/// Tidies tags as typed: trimmed, inner whitespace collapsed, cut to a sane length, empty ones
/// dropped, and no two that differ only in letter case (the first spelling wins).
pub fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    tags.iter()
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .map(|t| {
            t.chars()
                .take(TAG_MAX_CHARS)
                .collect::<String>()
                .trim()
                .to_string()
        })
        .filter(|t| !t.is_empty() && seen.insert(t.to_lowercase()))
        .collect()
}

/// A whole flight reduced to a few hundred points per signal, for the overview plot.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Overview {
    /// Seconds since the start of the log, one per bucket.
    pub t_s: Vec<f64>,
    /// Signal name to one value per bucket (the bucket's mean); null where the log has none.
    pub signals: std::collections::BTreeMap<String, Vec<Option<f64>>>,
}

const FLIGHT_COLUMNS: &str = "f.flight_id, f.title, f.vehicle_id, v.name,
    strftime(f.start_utc, '%Y-%m-%d %H:%M:%S'), f.start_source,
    f.duration_s, f.armed_s, f.distance_m, f.max_alt_m, f.max_speed_ms,
    f.batt_used_mah, f.batt_min_v,
    coalesce(b.failsafes, 0), coalesce(b.errors, 0), coalesce(b.crashes, 0),
    coalesce(b.markers, 0), f.rating, f.location, f.track_preview, f.dir,
    (SELECT string_agg(t.tag, chr(31) ORDER BY lower(t.tag)) FROM flight_tags t
     WHERE t.flight_id = f.flight_id), f.alt_preview,
    (SELECT count(*) FROM videos x WHERE x.flight_id = f.flight_id),
    (SELECT f.dir || '/' || x.thumb_path FROM videos x
     WHERE x.flight_id = f.flight_id AND x.thumb_path IS NOT NULL
     ORDER BY x.offset_us, x.file_id LIMIT 1)";
const FLIGHT_FROM: &str = "FROM flights f
    LEFT JOIN vehicles v USING (vehicle_id)
    LEFT JOIN flight_badges b USING (flight_id)";

fn flight_row(r: &duckdb::Row) -> duckdb::Result<FlightRow> {
    let preview: Option<String> = r.get(19)?;
    Ok(FlightRow {
        flight_id: r.get(0)?,
        title: r.get(1)?,
        vehicle_id: r.get(2)?,
        vehicle: r.get(3)?,
        start_utc: r.get(4)?,
        start_source: r.get(5)?,
        duration_s: r.get(6)?,
        armed_s: r.get(7)?,
        distance_m: r.get(8)?,
        max_alt_m: r.get(9)?,
        max_speed_ms: r.get(10)?,
        batt_used_mah: r.get(11)?,
        batt_min_v: r.get(12)?,
        failsafes: r.get(13)?,
        errors: r.get(14)?,
        crashes: r.get(15)?,
        markers: r.get(16)?,
        rating: r.get(17)?,
        location: r.get(18)?,
        track_preview: preview.and_then(|json| serde_json::from_str(&json).ok()),
        dir: r.get(20)?,
        tags: r
            .get::<_, Option<String>>(21)?
            .map(|joined| joined.split('\u{1f}').map(str::to_string).collect())
            .unwrap_or_default(),
        alt_preview: r
            .get::<_, Option<String>>(22)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .filter(|v: &serde_json::Value| v.as_array().is_some_and(|a| !a.is_empty())),
        videos: r.get(23)?,
        video_thumb: r.get(24)?,
    })
}

fn day(text: &str) -> Result<String> {
    parse_user_date(text)
        .map(|_| text.trim()[..10].to_string())
        .ok_or_else(|| StoreError::Invalid(format!("'{text}' is not a date like 2026-11-29")))
}

impl Catalog {
    /// Flights matching `filter`, in the order given by `sort`. Flights without the sorted
    /// value come last either way.
    pub fn query_flights(&self, filter: &FlightFilter, sort: FlightSort) -> Result<Vec<FlightRow>> {
        let mut conditions: Vec<String> = Vec::new();
        let mut args: Vec<Sql> = Vec::new();
        for word in filter.text.as_deref().unwrap_or("").split_whitespace() {
            let fields = ["f.title", "f.notes", "f.location", "v.name", "f.flight_id"];
            let mut any: Vec<String> = fields
                .iter()
                .map(|f| format!("{f} ILIKE ? ESCAPE '\\'"))
                .collect();
            any.push(
                "EXISTS (SELECT 1 FROM flight_tags t WHERE t.flight_id = f.flight_id \
                 AND t.tag ILIKE ? ESCAPE '\\')"
                    .into(),
            );
            conditions.push(format!("({})", any.join(" OR ")));
            let escaped = word
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            for _ in 0..6 {
                args.push(Sql::Text(format!("%{escaped}%")));
            }
        }
        if let Some(id) = filter.vehicle_id.as_deref().filter(|id| !id.is_empty()) {
            conditions.push("f.vehicle_id = ?".into());
            args.push(Sql::Text(id.to_string()));
        }
        if let Some(from) = filter.date_from.as_deref().filter(|d| !d.is_empty()) {
            conditions.push("f.start_utc >= CAST(? AS TIMESTAMP)".into());
            args.push(Sql::Text(day(from)?));
        }
        if let Some(to) = filter.date_to.as_deref().filter(|d| !d.is_empty()) {
            conditions.push("f.start_utc < CAST(? AS TIMESTAMP) + INTERVAL 1 DAY".into());
            args.push(Sql::Text(day(to)?));
        }
        let flags: Vec<&str> = filter
            .flags
            .iter()
            .filter_map(|flag| match flag.as_str() {
                "failsafe" => Some("coalesce(b.failsafes, 0) > 0"),
                "error" => Some("coalesce(b.errors, 0) > 0"),
                "crash" => Some("coalesce(b.crashes, 0) > 0"),
                "marker" => Some("coalesce(b.markers, 0) > 0"),
                _ => None,
            })
            .collect();
        if !flags.is_empty() {
            conditions.push(format!("({})", flags.join(" OR ")));
        }
        for tag in clean_tags(&filter.tags) {
            conditions.push(
                "EXISTS (SELECT 1 FROM flight_tags t WHERE t.flight_id = f.flight_id \
                 AND lower(t.tag) = lower(?))"
                    .into(),
            );
            args.push(Sql::Text(tag));
        }
        if let Some([west, south, east, north]) = filter.bbox {
            if ![west, south, east, north].iter().all(|v| v.is_finite()) || south > north {
                return Err(StoreError::Invalid(
                    "the map area is not a valid rectangle".into(),
                ));
            }
            conditions.push("f.max_lat >= ? AND f.min_lat <= ?".into());
            args.push(Sql::Double(south));
            args.push(Sql::Double(north));
            // An area wider than the world has no east-west limit; one that crosses the date
            // line (west > east) is two ranges.
            if east - west < 360.0 {
                let wrap = |lon: f64| (lon + 180.0).rem_euclid(360.0) - 180.0;
                let (west, east) = (wrap(west), wrap(east));
                if west <= east {
                    conditions.push("f.max_lon >= ? AND f.min_lon <= ?".into());
                } else {
                    conditions.push("(f.max_lon >= ? OR f.min_lon <= ?)".into());
                }
                args.push(Sql::Double(west));
                args.push(Sql::Double(east));
            }
        }
        if let Some(config) = filter.config_id.as_deref().filter(|c| !c.is_empty()) {
            conditions.push("f.config_id = ?".into());
            args.push(Sql::Text(config.to_string()));
        }
        if let Some(rating) = filter.min_rating.filter(|r| *r > 0) {
            conditions.push("f.rating >= ?".into());
            args.push(Sql::TinyInt(rating));
        }
        let wanted = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };
        let column = match sort.by {
            SortKey::Start => "f.start_utc",
            SortKey::Title => "lower(f.title)",
            SortKey::Duration => "f.duration_s",
            SortKey::Distance => "f.distance_m",
            SortKey::MaxAlt => "f.max_alt_m",
            SortKey::Imported => "f.imported_at",
        };
        let direction = if sort.descending { "DESC" } else { "ASC" };
        let sql = format!(
            "SELECT {FLIGHT_COLUMNS} {FLIGHT_FROM} {wanted}
             ORDER BY {column} {direction} NULLS LAST, f.title {direction}, f.imported_at DESC"
        );
        let mut stmt = self.connection().prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), flight_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn vehicles(&self) -> Result<Vec<VehicleRow>> {
        let mut stmt = self.connection().prepare(
            "SELECT v.vehicle_id, v.name, v.kind, v.board, v.frame, count(f.flight_id),
                    (SELECT 'vehicles/' || p.vehicle_id || '/' || p.file FROM vehicle_photos p
                     WHERE p.vehicle_id = v.vehicle_id ORDER BY p.seq, p.file LIMIT 1)
             FROM vehicles v LEFT JOIN flights f USING (vehicle_id)
             GROUP BY ALL ORDER BY 2",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(VehicleRow {
                vehicle_id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                board: r.get(3)?,
                frame: r.get(4)?,
                flights: r.get(5)?,
                photo: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Events of a flight in time order; `min_severity` 0 lists everything.
    pub fn events(&self, flight_id: &str, min_severity: i8) -> Result<Vec<EventRow>> {
        let mut stmt = self.connection().prepare(
            "SELECT e.event_id, e.t_us, (e.t_us - f.first_t_us) / 1e6, e.kind, e.severity, e.code,
                    e.text, e.user_made
             FROM events e JOIN flights f USING (flight_id)
             WHERE e.flight_id = ? AND e.severity >= ? ORDER BY e.t_us, e.event_id",
        )?;
        let rows = stmt.query_map(params![flight_id, min_severity], |r| {
            Ok(EventRow {
                event_id: r.get(0)?,
                t_us: r.get(1)?,
                t_s: r.get(2)?,
                kind: r.get(3)?,
                severity: r.get(4)?,
                code: r.get(5)?,
                text: r.get(6)?,
                user_made: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn flight_detail(&self, flight_id: &str) -> Result<Option<FlightDetail>> {
        let conn = self.connection();
        let sql = format!(
            "SELECT {FLIGHT_COLUMNS}, f.notes, c.firmware, c.autopilot, f.config_id, f.first_t_us,
                    f.last_t_us, f.messages, f.skipped_bytes,
                    strftime(f.imported_at, '%Y-%m-%d %H:%M:%S')
             {FLIGHT_FROM} LEFT JOIN configs c USING (config_id) WHERE f.flight_id = ?"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params![flight_id])?;
        let Some(r) = rows.next()? else {
            return Ok(None);
        };
        let mut detail = FlightDetail {
            row: flight_row(r)?,
            notes: r.get(25)?,
            firmware: r.get(26)?,
            autopilot: r.get(27)?,
            config_id: r.get(28)?,
            first_t_us: r.get(29)?,
            last_t_us: r.get(30)?,
            messages: r.get(31)?,
            skipped_bytes: r.get(32)?,
            imported_at: r.get(33)?,
            files: Vec::new(),
            series: Vec::new(),
            videos: Vec::new(),
        };
        let mut stmt = conn.prepare(
            "SELECT role, orig_name, orig_path, bytes, linked FROM files WHERE flight_id = ?
             ORDER BY role, orig_name",
        )?;
        let files = stmt.query_map(params![flight_id], |r| {
            Ok(FileRow {
                role: r.get(0)?,
                name: r.get(1)?,
                orig_path: r.get(2)?,
                bytes: r.get(3)?,
                linked: r.get(4)?,
            })
        })?;
        detail.files = files.collect::<std::result::Result<Vec<_>, _>>()?;
        let mut stmt = conn.prepare(
            "SELECT s.msg_type, s.row_count, s.rate_hz,
                    (SELECT count(*) FROM series_fields x
                     WHERE x.flight_id = s.flight_id AND x.msg_type = s.msg_type)
             FROM series s WHERE s.flight_id = ? ORDER BY s.msg_type",
        )?;
        let series = stmt.query_map(params![flight_id], |r| {
            Ok(SeriesRow {
                msg_type: r.get(0)?,
                rows: r.get(1)?,
                rate_hz: r.get(2)?,
                fields: r.get(3)?,
            })
        })?;
        detail.series = series.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Some(detail))
    }

    /// Applies a user's edits. Returns false when there is no such flight.
    pub fn update_flight(&self, flight_id: &str, patch: &FlightPatch) -> Result<bool> {
        let mut sets: Vec<&str> = Vec::new();
        let mut args: Vec<Sql> = Vec::new();
        let text = |value: &str| {
            let value = value.trim();
            if value.is_empty() {
                Sql::Null
            } else {
                Sql::Text(value.to_string())
            }
        };
        if let Some(title) = &patch.title {
            sets.push("title = ?");
            args.push(text(title));
        }
        if let Some(notes) = &patch.notes {
            sets.push("notes = ?");
            args.push(text(notes));
        }
        if let Some(location) = &patch.location {
            sets.push("location = ?");
            args.push(text(location));
        }
        if let Some(rating) = patch.rating {
            if !(0..=5).contains(&rating) {
                return Err(StoreError::Invalid("a rating is between 0 and 5".into()));
            }
            sets.push("rating = ?");
            args.push(if rating == 0 {
                Sql::Null
            } else {
                Sql::TinyInt(rating)
            });
        }
        let exists: i64 = self.connection().query_row(
            "SELECT count(*) FROM flights WHERE flight_id = ?",
            params![flight_id],
            |r| r.get(0),
        )?;
        if exists == 0 {
            return Ok(false);
        }
        if !sets.is_empty() {
            args.push(Sql::Text(flight_id.to_string()));
            let sql = format!("UPDATE flights SET {} WHERE flight_id = ?", sets.join(", "));
            self.connection().execute(&sql, params_from_iter(args))?;
        }
        if let Some(tags) = &patch.tags {
            self.set_flight_tags(flight_id, tags)?;
        }
        if let Some(vehicle_id) = &patch.vehicle_id {
            self.set_flight_vehicle(flight_id, vehicle_id)?;
        }
        Ok(true)
    }

    /// Replaces a flight's tags. A tag that exists in another spelling keeps that spelling, so
    /// "FPV" and "fpv" do not become two tags. Tags no flight carries any more are forgotten.
    fn set_flight_tags(&self, flight_id: &str, tags: &[String]) -> Result<()> {
        let conn = self.connection();
        conn.execute_batch("BEGIN")?;
        let run = || -> Result<()> {
            conn.execute(
                "DELETE FROM flight_tags WHERE flight_id = ?",
                params![flight_id],
            )?;
            for tag in clean_tags(tags) {
                let mut stmt = conn.prepare("SELECT tag FROM tags WHERE lower(tag) = lower(?)")?;
                let mut rows = stmt.query(params![tag])?;
                let known: Option<String> = match rows.next()? {
                    Some(row) => Some(row.get(0)?),
                    None => None,
                };
                let tag = match known {
                    Some(known) => known,
                    None => {
                        conn.execute("INSERT INTO tags (tag) VALUES (?)", params![tag])?;
                        tag
                    }
                };
                conn.execute(
                    "INSERT INTO flight_tags (flight_id, tag) VALUES (?, ?)",
                    params![flight_id, tag],
                )?;
            }
            conn.execute(
                "DELETE FROM tags WHERE tag NOT IN (SELECT tag FROM flight_tags)",
                [],
            )?;
            Ok(())
        };
        match run() {
            Ok(()) => Ok(conn.execute_batch("COMMIT")?),
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    /// Every tag in use with the number of flights that carry it, most used first.
    pub fn tags(&self) -> Result<Vec<TagRow>> {
        let mut stmt = self.connection().prepare(
            "SELECT tag, count(*) FROM flight_tags GROUP BY tag ORDER BY 2 DESC, lower(tag)",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(TagRow {
                tag: r.get(0)?,
                flights: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }
}

impl Library {
    /// Everything about one flight, videos included.
    pub fn flight(&self, flight_id: &str) -> Result<Option<FlightDetail>> {
        let Some(mut detail) = self.catalog().flight_detail(flight_id)? else {
            return Ok(None);
        };
        detail.videos = self.videos(flight_id)?;
        Ok(Some(detail))
    }

    pub fn info(&self) -> Result<LibraryInfo> {
        let (flights, total_duration_s): (i64, f64) = self.catalog().connection().query_row(
            "SELECT count(*), coalesce(sum(duration_s), 0) FROM flights",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let vehicles: i64 =
            self.catalog()
                .connection()
                .query_row("SELECT count(*) FROM vehicles", [], |r| r.get(0))?;
        Ok(LibraryInfo {
            root: self.root().to_string_lossy().into_owned(),
            schema_version: SCHEMA_VERSION,
            flights,
            vehicles,
            total_duration_s,
        })
    }

    /// Computes and stores the height profile shown as a thumbnail. An empty profile is stored
    /// when the flight has no height data, so that it is not tried again.
    pub fn refresh_alt_preview(&self, flight_id: &str) -> Result<()> {
        const POINTS: u32 = 64;
        let overview = self.overview(flight_id, &["alt_rel".to_string()], POINTS)?;
        let values = overview
            .signals
            .get("alt_rel")
            .map(Vec::as_slice)
            .unwrap_or_default();
        let json = if values.iter().filter(|v| v.is_some()).count() >= 2 {
            let rounded: Vec<Option<f64>> = values
                .iter()
                .map(|v| v.map(|m| (m * 10.0).round() / 10.0))
                .collect();
            serde_json::to_string(&rounded).expect("numbers serialise")
        } else {
            "[]".to_string()
        };
        self.catalog().connection().execute(
            "UPDATE flights SET alt_preview = ? WHERE flight_id = ?",
            params![json, flight_id],
        )?;
        Ok(())
    }

    /// Gives flights imported before height profiles existed theirs.
    pub(crate) fn backfill_alt_previews(&self) -> Result<()> {
        let missing: Vec<String> = {
            let mut stmt = self
                .catalog()
                .connection()
                .prepare("SELECT flight_id FROM flights WHERE alt_preview IS NULL")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for flight_id in missing {
            self.refresh_alt_preview(&flight_id)?;
        }
        Ok(())
    }

    /// The named canonical signals of a flight, averaged into at most `buckets` steps over the
    /// whole flight. Unknown names are ignored. Empty when the flight has no signals file.
    pub fn overview(&self, flight_id: &str, signals: &[String], buckets: u32) -> Result<Overview> {
        let conn = self.catalog().connection();
        let mut stmt =
            conn.prepare("SELECT dir, first_t_us, last_t_us FROM flights WHERE flight_id = ?")?;
        let mut rows = stmt.query(params![flight_id])?;
        let Some(row) = rows.next()? else {
            return Err(StoreError::Invalid(format!("no flight {flight_id}")));
        };
        let (dir, first, last): (String, i64, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let path = self
            .root()
            .join(dir)
            .join("canonical")
            .join("signals.parquet");
        let names: Vec<&str> = canonical::SIGNALS
            .iter()
            .copied()
            .filter(|s| *s != "mode" && signals.iter().any(|wanted| wanted == s))
            .collect();
        if !path.exists() || names.is_empty() || last <= first {
            return Ok(Overview::default());
        }
        let buckets = i64::from(buckets.clamp(10, 2000));
        let span = (last - first).max(1);
        let means: Vec<String> = names.iter().map(|n| format!("avg({n})")).collect();
        let sql = format!(
            "SELECT least(CAST(floor((t_us - {first}) * {buckets} / {span}.0) AS BIGINT), {buckets} - 1) AS b,
                    avg(t_us - {first}) / 1e6, {}
             FROM read_parquet({}) WHERE t_us >= {first} GROUP BY b ORDER BY b",
            means.join(", "),
            sql_string(&path.to_string_lossy()),
        );
        let mut overview = Overview::default();
        let mut columns: Vec<Vec<Option<f64>>> = vec![Vec::new(); names.len()];
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            overview.t_s.push(r.get(1)?);
            for (i, column) in columns.iter_mut().enumerate() {
                let value: Option<f64> = r.get(2 + i)?;
                column.push(value.filter(|v| v.is_finite()));
            }
        }
        for (name, column) in names.iter().zip(columns) {
            overview.signals.insert((*name).to_string(), column);
        }
        Ok(overview)
    }
}

/// Flight logs among `paths`: files are taken as given, folders are searched, including their
/// subfolders, for `.bin` and `.ulg` files. Sorted, without duplicates.
pub fn collect_logs(paths: &[impl AsRef<Path>]) -> Vec<std::path::PathBuf> {
    fn is_log(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("bin") || e.eq_ignore_ascii_case("ulg"))
    }
    fn walk(dir: &Path, depth: u32, found: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < 8 {
                    walk(&path, depth + 1, found);
                }
            } else if is_log(&path) {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    for path in paths {
        let path = path.as_ref();
        if path.is_dir() {
            walk(path, 0, &mut found);
        } else {
            found.push(path.to_path_buf());
        }
    }
    found.sort();
    found.dedup();
    found
}
