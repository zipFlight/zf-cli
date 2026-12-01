// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading telemetry for plots. See docs/LLD.md section 7.
//!
//! A plot never needs more than a couple of points per pixel, however long the flight or fast
//! the sensor. So a series is always read reduced to a number of buckets over the visible time
//! range, each with the lowest and highest value in it: drawn as a band from low to high, a
//! reduced series looks the same as the full one would.

use duckdb::params;
use serde::{Deserialize, Serialize};

use crate::Library;
use crate::canonical;
use crate::catalog::{sql_ident, sql_string};
use crate::error::{Result, StoreError};
use crate::parquet_sink::TIME_COLUMN;

/// Name under which the canonical 10 Hz signals are offered alongside the logged message types.
pub const SIGNALS_TYPE: &str = "Signals";
/// Width of a level bucket; see `import.rs`.
const LEVEL_BUCKET_US: i64 = 20_000;

#[derive(Debug, Clone, Serialize)]
pub struct FieldInfo {
    pub name: String,
    pub unit: Option<String>,
    /// False for text and other fields that cannot be plotted.
    pub numeric: bool,
}

/// One message type of a flight and what can be plotted from it.
#[derive(Debug, Clone, Serialize)]
pub struct SeriesInfo {
    pub msg_type: String,
    pub rows: i64,
    pub rate_hz: Option<f64>,
    /// Instance numbers, when the type has several sources (IMU 0 and 1, battery 0 and 1).
    pub instances: Vec<i64>,
    pub fields: Vec<FieldInfo>,
}

/// Which series to read: one field of one message type between `from_s` and `to_s` (seconds
/// since the log started), reduced to at most `buckets` steps. `instance` picks the source for
/// types that have several; without it, the lowest-numbered one is taken.
#[derive(Debug, Clone, Deserialize)]
pub struct SeriesRequest {
    pub msg_type: String,
    pub field: String,
    #[serde(default)]
    pub instance: Option<i64>,
    pub from_s: f64,
    pub to_s: f64,
    pub buckets: u32,
}

/// A series reduced to buckets over a time range. Times are seconds since the log started.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SeriesData {
    /// Time of each bucket (the mean time of its samples).
    pub t_s: Vec<f64>,
    pub min: Vec<f64>,
    pub max: Vec<f64>,
    /// Samples of the full series in the range, before reduction.
    pub samples: i64,
}

fn unit_of_signal(name: &str) -> Option<&'static str> {
    Some(match name {
        "roll" | "pitch" | "yaw" | "lat" | "lon" => "deg",
        "alt_msl" | "alt_rel" => "m",
        "speed" => "m/s",
        "batt_v" => "V",
        "batt_a" => "A",
        "batt_mah" => "mAh",
        n if n.starts_with("rpm") => "rpm",
        n if n.starts_with("vibe") => "m/s/s",
        _ => return None,
    })
}

impl Library {
    /// What can be plotted for a flight: the canonical signals first, then every logged type.
    pub fn series_index(&self, flight_id: &str) -> Result<Vec<SeriesInfo>> {
        let conn = self.catalog().connection();
        let (dir, rows): (String, f64) = {
            let mut stmt =
                conn.prepare("SELECT dir, duration_s FROM flights WHERE flight_id = ?")?;
            let mut found = stmt.query(params![flight_id])?;
            match found.next()? {
                Some(row) => (row.get(0)?, row.get(1)?),
                None => return Err(StoreError::Invalid(format!("no flight {flight_id}"))),
            }
        };
        let mut index = Vec::new();
        if self
            .root()
            .join(&dir)
            .join("canonical")
            .join("signals.parquet")
            .exists()
        {
            index.push(SeriesInfo {
                msg_type: SIGNALS_TYPE.to_string(),
                rows: (rows * 10.0) as i64,
                rate_hz: Some(10.0),
                instances: Vec::new(),
                fields: canonical::SIGNALS
                    .iter()
                    .filter(|name| **name != "mode")
                    .map(|name| FieldInfo {
                        name: (*name).to_string(),
                        unit: unit_of_signal(name).map(str::to_string),
                        numeric: true,
                    })
                    .collect(),
            });
        }
        let mut stmt = conn.prepare(
            "SELECT msg_type, row_count, rate_hz, instance_field FROM series
             WHERE flight_id = ? ORDER BY msg_type",
        )?;
        let types = stmt.query_map(params![flight_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in types {
            let (msg_type, rows, rate_hz, instance_field) = row?;
            let mut fields = conn.prepare(
                "SELECT field, unit, dtype FROM series_fields
                 WHERE flight_id = ? AND msg_type = ? ORDER BY ordinal",
            )?;
            let fields = fields
                .query_map(params![flight_id, msg_type], |r| {
                    let name: String = r.get(0)?;
                    let dtype: String = r.get(2)?;
                    Ok(FieldInfo {
                        name,
                        unit: r.get(1)?,
                        numeric: dtype != "string" && dtype != "i16[]",
                    })
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
                .into_iter()
                // The instance number picks a series; it is not one.
                .filter(|f| Some(&f.name) != instance_field.as_ref())
                .collect();
            let mut instances = conn.prepare(
                "SELECT inst FROM series_instances WHERE flight_id = ? AND msg_type = ? ORDER BY inst",
            )?;
            let instances = instances
                .query_map(params![flight_id, msg_type], |r| r.get::<_, i64>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            index.push(SeriesInfo {
                msg_type,
                rows,
                rate_hz,
                instances,
                fields,
            });
        }
        Ok(index)
    }

    /// Reads the series `request` asks for, reduced to buckets.
    pub fn series_data(&self, flight_id: &str, request: &SeriesRequest) -> Result<SeriesData> {
        let SeriesRequest {
            msg_type,
            field,
            instance,
            from_s,
            to_s,
            buckets,
        } = request;
        let (msg_type, field, instance) = (msg_type.as_str(), field.as_str(), *instance);
        let (from_s, to_s, buckets) = (*from_s, *to_s, *buckets);
        if !(from_s.is_finite() && to_s.is_finite()) || to_s <= from_s {
            return Err(StoreError::Invalid("the time range is empty".into()));
        }
        let conn = self.catalog().connection();
        let (dir, first_t_us): (String, i64) = {
            let mut stmt =
                conn.prepare("SELECT dir, first_t_us FROM flights WHERE flight_id = ?")?;
            let mut found = stmt.query(params![flight_id])?;
            match found.next()? {
                Some(row) => (row.get(0)?, row.get(1)?),
                None => return Err(StoreError::Invalid(format!("no flight {flight_id}"))),
            }
        };
        let flight_dir = self.root().join(&dir);
        let unknown = || StoreError::Invalid(format!("this flight has no {msg_type}.{field}"));
        let buckets = i64::from(buckets.clamp(10, 4000));
        let from_us = first_t_us + (from_s * 1e6).floor() as i64;
        let to_us = first_t_us + (to_s * 1e6).ceil() as i64;
        let span = (to_us - from_us).max(1);

        // Which file, which columns, which rows. Names come from the catalog, never from the
        // caller as they are: the field must be one the flight has.
        let (path, low, high, filter) = if msg_type == SIGNALS_TYPE {
            if field == "mode" || !canonical::SIGNALS.contains(&field) {
                return Err(unknown());
            }
            let path = flight_dir.join("canonical").join("signals.parquet");
            (path, sql_ident(field), sql_ident(field), String::new())
        } else {
            let found: Option<(String, Option<String>, Option<String>)> = {
                let mut stmt = conn.prepare(
                    "SELECT s.rel_path, s.level_path, s.instance_field
                     FROM series s JOIN series_fields f USING (flight_id, msg_type)
                     WHERE s.flight_id = ? AND s.msg_type = ? AND f.field = ?
                       AND f.dtype NOT IN ('string', 'i16[]')",
                )?;
                let mut rows = stmt.query(params![flight_id, msg_type, field])?;
                match rows.next()? {
                    Some(r) => Some((r.get(0)?, r.get(1)?, r.get(2)?)),
                    None => None,
                }
            };
            let (rel_path, level_path, instance_field) = found.ok_or_else(unknown)?;
            if instance_field.as_deref() == Some(field) {
                return Err(unknown());
            }
            let filter = match &instance_field {
                Some(column) => {
                    let wanted = match instance {
                        Some(n) => n,
                        None => conn.query_row(
                            "SELECT coalesce(min(inst), 0) FROM series_instances
                             WHERE flight_id = ? AND msg_type = ?",
                            params![flight_id, msg_type],
                            |r| r.get(0),
                        )?,
                    };
                    format!(" AND {} = {wanted}", sql_ident(column))
                }
                None => String::new(),
            };
            // The reduced copy serves as long as a bucket asked for is wider than its own.
            match level_path.filter(|_| span / buckets >= 2 * LEVEL_BUCKET_US) {
                Some(level) => (
                    flight_dir.join(level),
                    sql_ident(&format!("{field}_min")),
                    sql_ident(&format!("{field}_max")),
                    filter,
                ),
                None => (
                    flight_dir.join(rel_path),
                    sql_ident(field),
                    sql_ident(field),
                    filter,
                ),
            }
        };
        if !path.exists() {
            return Err(StoreError::Invalid(format!(
                "a telemetry file is missing: {}",
                path.display()
            )));
        }
        let sql = format!(
            "SELECT least(CAST(floor(({TIME_COLUMN} - {from_us}) * {buckets} / {span}.0) AS BIGINT), {buckets} - 1) AS b,
                    avg({TIME_COLUMN} - {first_t_us}) / 1e6, min(CAST({low} AS DOUBLE)),
                    max(CAST({high} AS DOUBLE)), count(*)
             FROM read_parquet({})
             WHERE {TIME_COLUMN} BETWEEN {from_us} AND {to_us}{filter}
               AND {low} IS NOT NULL AND isfinite(CAST({low} AS DOUBLE))
             GROUP BY b ORDER BY b",
            sql_string(&path.to_string_lossy()),
        );
        let mut data = SeriesData::default();
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            data.t_s.push(r.get(1)?);
            data.min.push(r.get(2)?);
            data.max.push(r.get(3)?);
            data.samples += r.get::<_, i64>(4)?;
        }
        Ok(data)
    }
}
