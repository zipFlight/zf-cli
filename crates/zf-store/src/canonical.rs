// SPDX-License-Identifier: AGPL-3.0-or-later
//! `canonical/signals.parquet`: the signals every screen needs (attitude, position, battery,
//! throttle, motors, vibration, mode, sticks) on one 10 Hz time grid with firmware-neutral
//! names. The flight list, video overlays and later analysis read this file instead of knowing
//! each autopilot's message types. See docs/LLD.md section 4.
//!
//! DuckDB builds it from the per-message Parquet files: each source is reduced to its latest
//! value per grid step, joined to the grid, and gaps are filled forward for up to two seconds.

use std::collections::BTreeMap;
use std::path::Path;

use duckdb::Connection;
use zf_model::EventKind;

use crate::catalog::{sql_ident, sql_string};
use crate::error::Result;
use crate::parquet_sink::{SeriesInfo, TIME_COLUMN};
use crate::summary::FlightStats;

/// Grid step in microseconds (10 Hz).
pub const SIGNAL_STEP_US: i64 = 100_000;
/// A value older than this is treated as missing, so a sensor that stops does not leave its
/// last reading in the file for the rest of the flight.
const MAX_AGE_US: i64 = 2_000_000;

/// The columns of the file, in order, after `t_us`. All `DOUBLE` except `mode`.
pub const SIGNALS: &[&str] = &[
    "roll", "pitch", "yaw", "lat", "lon", "alt_msl", "alt_rel", "speed", "batt_v", "batt_a",
    "batt_mah", "throttle", "motor1", "motor2", "motor3", "motor4", "motor5", "motor6", "motor7",
    "motor8", "rpm1", "rpm2", "rpm3", "rpm4", "rpm5", "rpm6", "rpm7", "rpm8", "vibe_x", "vibe_y",
    "vibe_z", "rc_roll", "rc_pitch", "rc_thr", "rc_yaw", "mode",
];

/// One message type that feeds some signals.
struct Source {
    file: String,
    /// SQL condition on the source's rows, such as the instance to take.
    filter: Option<String>,
    /// `(signal, source column)` pairs.
    columns: Vec<(&'static str, String)>,
}

/// Picks the sources for an ArduPilot log from the message types it actually contains.
fn ardupilot_sources(series: &[SeriesInfo], params: &BTreeMap<String, f64>) -> Vec<Source> {
    let find = |name: &str| series.iter().find(|s| s.msg_type == name && s.rows > 0);
    let has = |s: &SeriesInfo, field: &str| s.fields.iter().any(|f| f.name == field);
    // Rows of one instance; all rows when the message has no instance column.
    let instance = |s: &SeriesInfo, n: u8| {
        s.instance_field
            .as_ref()
            .map(|field| format!("{} = {n}", sql_ident(field)))
    };
    let mut sources = Vec::new();
    let mut add = |s: &SeriesInfo, filter: Option<String>, wanted: &[(&'static str, &str)]| {
        let columns: Vec<_> = wanted
            .iter()
            .filter(|(_, field)| has(s, field))
            .map(|(signal, field)| (*signal, field.to_string()))
            .collect();
        if !columns.is_empty() {
            sources.push(Source {
                file: s.file_name.clone(),
                filter,
                columns,
            });
        }
    };

    if let Some(s) = find("ATT") {
        add(
            s,
            None,
            &[("roll", "Roll"), ("pitch", "Pitch"), ("yaw", "Yaw")],
        );
    }
    if let Some(s) = find("GPS") {
        let fix = has(s, "Status").then(|| "\"Status\" >= 3".to_string());
        let filter = match (instance(s, 0), fix) {
            (Some(a), Some(b)) => Some(format!("{a} AND {b}")),
            (a, b) => a.or(b),
        };
        add(
            s,
            filter,
            &[
                ("lat", "Lat"),
                ("lon", "Lng"),
                ("alt_msl", "Alt"),
                ("speed", "Spd"),
            ],
        );
    }
    // Height above home from the position estimate; the barometer when there is none.
    match (find("POS").filter(|s| has(s, "RelHomeAlt")), find("BARO")) {
        (Some(s), _) => add(s, None, &[("alt_rel", "RelHomeAlt")]),
        (None, Some(s)) => add(s, instance(s, 0), &[("alt_rel", "Alt")]),
        _ => {}
    }
    if let Some(s) = find("BAT") {
        let wanted = [
            ("batt_v", "Volt"),
            ("batt_a", "Curr"),
            ("batt_mah", "CurrTot"),
        ];
        add(s, instance(s, 0), &wanted);
    }
    if let Some(s) = find("CTUN") {
        add(s, None, &[("throttle", "ThO")]);
    }
    if let Some(s) = find("RCOU") {
        let wanted: Vec<(&'static str, String)> = (1..=8)
            .map(|n| (SIGNALS[11 + n], format!("C{n}")))
            .collect();
        let wanted: Vec<(&'static str, &str)> =
            wanted.iter().map(|(a, b)| (*a, b.as_str())).collect();
        add(s, None, &wanted);
    }
    if let Some(s) = find("ESC").filter(|s| s.instance_field.is_some()) {
        for (inst, _) in s.instances.iter().filter(|(inst, _)| **inst < 8) {
            add(
                s,
                instance(s, *inst),
                &[(SIGNALS[20 + usize::from(*inst)], "RPM")],
            );
        }
    }
    if let Some(s) = find("VIBE") {
        let wanted = [
            ("vibe_x", "VibeX"),
            ("vibe_y", "VibeY"),
            ("vibe_z", "VibeZ"),
        ];
        add(s, instance(s, 0), &wanted);
    }
    if let Some(s) = find("RCIN") {
        // Which input channel carries which stick is a setting.
        let channel = |param: &str, default: u8| {
            let n = params
                .get(param)
                .copied()
                .filter(|v| (1.0..=16.0).contains(v));
            format!("C{}", n.map_or(default, |v| v as u8))
        };
        let (roll, pitch) = (channel("RCMAP_ROLL", 1), channel("RCMAP_PITCH", 2));
        let (thr, yaw) = (channel("RCMAP_THROTTLE", 3), channel("RCMAP_YAW", 4));
        let wanted = [
            ("rc_roll", roll.as_str()),
            ("rc_pitch", pitch.as_str()),
            ("rc_thr", thr.as_str()),
            ("rc_yaw", yaw.as_str()),
        ];
        add(s, None, &wanted);
    }
    sources
}

/// Writes `signals.parquet` for a flight. Returns the number of rows, or `None` when the log is
/// too short to have any.
pub fn write_signals(
    conn: &Connection,
    telemetry: &Path,
    out: &Path,
    series: &[SeriesInfo],
    stats: &FlightStats,
) -> Result<Option<u64>> {
    let (first_t_us, last_t_us) = (stats.first_t_us, stats.last_t_us);
    if last_t_us <= first_t_us {
        return Ok(None);
    }
    let sources = ardupilot_sources(series, &stats.params);
    // Grid point k stands for time k * step. A sample belongs to the first grid point at or
    // after it, so each point sees the latest value at or before its time.
    let step = SIGNAL_STEP_US;
    let (k0, k1) = (first_t_us.div_euclid(step), last_t_us.div_euclid(step));
    let key = format!("greatest(CAST(ceil({TIME_COLUMN} / {step}.0) AS BIGINT), {k0})");

    let mut ctes = vec![format!("g AS (SELECT unnest(range({k0}, {k1} + 1)) AS k)")];
    let mut joins = String::new();
    let mut exprs: BTreeMap<&str, String> = BTreeMap::new();
    for (n, source) in sources.iter().enumerate() {
        let cols: Vec<String> = source
            .columns
            .iter()
            .enumerate()
            .map(|(i, (_, c))| {
                format!(
                    "arg_max(CAST({} AS DOUBLE), {TIME_COLUMN}) AS c{i}",
                    sql_ident(c)
                )
            })
            .collect();
        let filter = source
            .filter
            .as_ref()
            .map_or(String::new(), |f| format!(" WHERE {f}"));
        ctes.push(format!(
            "s{n} AS (SELECT {key} AS k, {} FROM read_parquet({}){filter} GROUP BY 1)",
            cols.join(", "),
            sql_string(&telemetry.join(&source.file).to_string_lossy()),
        ));
        joins.push_str(&format!(" LEFT JOIN s{n} USING (k)"));
        for (i, (signal, _)) in source.columns.iter().enumerate() {
            exprs.insert(
                signal,
                format!("last_value(s{n}.c{i} IGNORE NULLS) OVER recent"),
            );
        }
    }
    // The flight mode changes rarely and holds until the next change, so it has no age limit.
    let modes: Vec<String> = stats
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Mode)
        .map(|e| format!("({}, {})", e.t_us, sql_string(&e.text)))
        .collect();
    if !modes.is_empty() {
        ctes.push(format!(
            "m AS (SELECT {key} AS k, arg_max(name, {TIME_COLUMN}) AS name \
             FROM (VALUES {}) v({TIME_COLUMN}, name) GROUP BY 1)",
            modes.join(", ")
        ));
        joins.push_str(" LEFT JOIN m USING (k)");
        exprs.insert(
            "mode",
            "last_value(m.name IGNORE NULLS) OVER ever".to_string(),
        );
    }

    let select: Vec<String> = SIGNALS
        .iter()
        .map(|signal| {
            let null = if *signal == "mode" {
                "CAST(NULL AS VARCHAR)"
            } else {
                "CAST(NULL AS DOUBLE)"
            };
            format!(
                "{} AS {signal}",
                exprs.get(signal).map_or(null, String::as_str)
            )
        })
        .collect();
    let max_age_steps = MAX_AGE_US / step;
    let sql = format!(
        "COPY (WITH {} SELECT g.k * {step} AS {TIME_COLUMN}, {} FROM g{joins} \
         WINDOW recent AS (ORDER BY g.k ROWS BETWEEN {max_age_steps} PRECEDING AND CURRENT ROW), \
                ever AS (ORDER BY g.k ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) \
         ORDER BY 1) TO {} (FORMAT parquet, COMPRESSION zstd)",
        ctes.join(", "),
        select.join(", "),
        sql_string(&out.to_string_lossy()),
    );
    conn.execute_batch(&sql)?;
    Ok(Some((k1 - k0 + 1) as u64))
}
