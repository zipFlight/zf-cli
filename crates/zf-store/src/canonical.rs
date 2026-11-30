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
use zf_model::{EventKind, LogKind};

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
const MOTORS: [&str; 8] = [
    "motor1", "motor2", "motor3", "motor4", "motor5", "motor6", "motor7", "motor8",
];
const RPMS: [&str; 8] = [
    "rpm1", "rpm2", "rpm3", "rpm4", "rpm5", "rpm6", "rpm7", "rpm8",
];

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
    /// `(signal, SQL expression over the source's columns)` pairs.
    columns: Vec<(&'static str, String)>,
}

/// Looks up message types and columns while a mapping is put together.
struct Picker<'a> {
    series: &'a [SeriesInfo],
    sources: Vec<Source>,
}

type Wanted = Vec<(&'static str, Option<String>)>;

impl<'a> Picker<'a> {
    fn find(&self, name: &str) -> Option<&'a SeriesInfo> {
        self.series
            .iter()
            .find(|s| s.msg_type == name && s.rows > 0)
    }

    /// Adds a source with the signals whose expression could be built.
    fn add(&mut self, s: &SeriesInfo, filter: Option<String>, wanted: Wanted) {
        let columns: Vec<_> = wanted
            .into_iter()
            .filter_map(|(signal, expr)| Some((signal, expr?)))
            .collect();
        if !columns.is_empty() {
            self.sources.push(Source {
                file: s.file_name.clone(),
                filter,
                columns,
            });
        }
    }
}

/// The quoted column, when the message type has it.
fn col(s: &SeriesInfo, field: &str) -> Option<String> {
    s.fields
        .iter()
        .any(|f| f.name == field)
        .then(|| sql_ident(field))
}

/// Condition selecting one instance; `None` when the type has no instance column.
fn instance(s: &SeriesInfo, n: u8) -> Option<String> {
    s.instance_field
        .as_ref()
        .map(|field| format!("{} = {n}", sql_ident(field)))
}

fn both(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} AND {b}")),
        (a, b) => a.or(b),
    }
}

/// Picks the sources for an ArduPilot log from the message types it actually contains.
fn ardupilot_sources(series: &[SeriesInfo], params: &BTreeMap<String, f64>) -> Vec<Source> {
    let mut p = Picker {
        series,
        sources: Vec::new(),
    };

    if let Some(s) = p.find("ATT") {
        let wanted = vec![
            ("roll", col(s, "Roll")),
            ("pitch", col(s, "Pitch")),
            ("yaw", col(s, "Yaw")),
        ];
        p.add(s, None, wanted);
    }
    if let Some(s) = p.find("GPS") {
        let fix = col(s, "Status").map(|c| format!("{c} >= 3"));
        let wanted = vec![
            ("lat", col(s, "Lat")),
            ("lon", col(s, "Lng")),
            ("alt_msl", col(s, "Alt")),
            ("speed", col(s, "Spd")),
        ];
        p.add(s, both(instance(s, 0), fix), wanted);
    }
    // Height above home from the position estimate; the barometer when there is none.
    match (
        p.find("POS").filter(|s| col(s, "RelHomeAlt").is_some()),
        p.find("BARO"),
    ) {
        (Some(s), _) => p.add(s, None, vec![("alt_rel", col(s, "RelHomeAlt"))]),
        (None, Some(s)) => p.add(s, instance(s, 0), vec![("alt_rel", col(s, "Alt"))]),
        _ => {}
    }
    if let Some(s) = p.find("BAT") {
        let wanted = vec![
            ("batt_v", col(s, "Volt")),
            ("batt_a", col(s, "Curr")),
            ("batt_mah", col(s, "CurrTot")),
        ];
        p.add(s, instance(s, 0), wanted);
    }
    if let Some(s) = p.find("CTUN") {
        p.add(s, None, vec![("throttle", col(s, "ThO"))]);
    }
    if let Some(s) = p.find("RCOU") {
        let wanted = (1..=8)
            .map(|n| (MOTORS[n - 1], col(s, &format!("C{n}"))))
            .collect();
        p.add(s, None, wanted);
    }
    if let Some(s) = p.find("ESC").filter(|s| s.instance_field.is_some()) {
        for (inst, _) in s.instances.iter().filter(|(inst, _)| **inst < 8) {
            p.add(
                s,
                instance(s, *inst),
                vec![(RPMS[usize::from(*inst)], col(s, "RPM"))],
            );
        }
    }
    if let Some(s) = p.find("VIBE") {
        let wanted = vec![
            ("vibe_x", col(s, "VibeX")),
            ("vibe_y", col(s, "VibeY")),
            ("vibe_z", col(s, "VibeZ")),
        ];
        p.add(s, instance(s, 0), wanted);
    }
    if let Some(s) = p.find("RCIN") {
        // Which input channel carries which stick is a setting.
        let channel = |param: &str, default: u8| {
            let n = params
                .get(param)
                .copied()
                .filter(|v| (1.0..=16.0).contains(v));
            col(s, &format!("C{}", n.map_or(default, |v| v as u8)))
        };
        let wanted = vec![
            ("rc_roll", channel("RCMAP_ROLL", 1)),
            ("rc_pitch", channel("RCMAP_PITCH", 2)),
            ("rc_thr", channel("RCMAP_THROTTLE", 3)),
            ("rc_yaw", channel("RCMAP_YAW", 4)),
        ];
        p.add(s, None, wanted);
    }
    p.sources
}

/// Picks the sources for a PX4 log. Field names changed between PX4 versions; where they did,
/// the newer name is tried first. PX4 logs no vibration figure, so `vibe_*` stay empty.
fn px4_sources(series: &[SeriesInfo], params: &BTreeMap<String, f64>) -> Vec<Source> {
    let mut p = Picker {
        series,
        sources: Vec::new(),
    };
    let first = |s: &SeriesInfo| instance(s, 0);
    let scaled = |s: &SeriesInfo, field: &str, factor: &str| {
        col(s, field).map(|c| format!("{c} * {factor}"))
    };

    if let Some(s) = p.find("vehicle_attitude")
        && let (Some(w), Some(x), Some(y), Some(z)) = (
            col(s, "q[0]"),
            col(s, "q[1]"),
            col(s, "q[2]"),
            col(s, "q[3]"),
        )
    {
        // Quaternion to Euler angles in degrees; yaw as a compass heading, 0 to 360.
        let roll =
            format!("degrees(atan2(2 * ({w} * {x} + {y} * {z}), 1 - 2 * ({x} * {x} + {y} * {y})))");
        let pitch = format!("degrees(asin(greatest(-1, least(1, 2 * ({w} * {y} - {z} * {x})))))");
        let yaw = format!(
            "fmod(degrees(atan2(2 * ({w} * {z} + {x} * {y}), 1 - 2 * ({y} * {y} + {z} * {z}))) + 360, 360)"
        );
        p.add(
            s,
            first(s),
            vec![
                ("roll", Some(roll)),
                ("pitch", Some(pitch)),
                ("yaw", Some(yaw)),
            ],
        );
    }
    if let Some(s) = p.find("vehicle_gps_position") {
        let fix = col(s, "fix_type").map(|c| format!("{c} >= 3"));
        let wanted = vec![
            (
                "lat",
                col(s, "latitude_deg").or_else(|| scaled(s, "lat", "1e-7")),
            ),
            (
                "lon",
                col(s, "longitude_deg").or_else(|| scaled(s, "lon", "1e-7")),
            ),
            (
                "alt_msl",
                col(s, "altitude_msl_m").or_else(|| scaled(s, "alt", "1e-3")),
            ),
            ("speed", col(s, "vel_m_s")),
        ];
        p.add(s, both(first(s), fix), wanted);
    }
    if let Some(s) = p.find("vehicle_local_position") {
        // Position is relative to where the estimator started, z pointing down.
        p.add(s, first(s), vec![("alt_rel", scaled(s, "z", "-1"))]);
    }
    if let Some(s) = p.find("battery_status") {
        let wanted = vec![
            ("batt_v", col(s, "voltage_v")),
            ("batt_a", col(s, "current_a")),
            ("batt_mah", col(s, "discharged_mah")),
        ];
        p.add(s, first(s), wanted);
    }
    // Collective thrust, 0 to 1: the thrust setpoint in current firmware, the fourth actuator
    // control before.
    match (
        p.find("vehicle_thrust_setpoint"),
        p.find("actuator_controls_0"),
    ) {
        (Some(s), _) if col(s, "xyz[2]").is_some() => {
            p.add(s, first(s), vec![("throttle", scaled(s, "xyz[2]", "-1"))]);
        }
        (_, Some(s)) => p.add(s, first(s), vec![("throttle", col(s, "control[3]"))]),
        _ => {}
    }
    if let Some(s) = p.find("actuator_outputs") {
        let wanted = (0..8)
            .map(|n| (MOTORS[n], col(s, &format!("output[{n}]"))))
            .collect();
        p.add(s, first(s), wanted);
    }
    if let Some(s) = p.find("esc_status") {
        let wanted = (0..8)
            .map(|n| (RPMS[n], col(s, &format!("esc[{n}].esc_rpm"))))
            .collect();
        p.add(s, first(s), wanted);
    }
    if let Some(s) = p.find("input_rc") {
        // Raw receiver channels, picked by the RC_MAP_* settings (0 means not assigned).
        let channel = |param: &str| {
            let n = params
                .get(param)
                .copied()
                .filter(|v| (1.0..=18.0).contains(v))?;
            col(s, &format!("values[{}]", n as u8 - 1))
        };
        let wanted = vec![
            ("rc_roll", channel("RC_MAP_ROLL")),
            ("rc_pitch", channel("RC_MAP_PITCH")),
            ("rc_thr", channel("RC_MAP_THROTTLE")),
            ("rc_yaw", channel("RC_MAP_YAW")),
        ];
        p.add(s, first(s), wanted);
    }
    p.sources
}

/// Writes `signals.parquet` for a flight. Returns the number of rows, or `None` when the log is
/// too short to have any.
pub fn write_signals(
    conn: &Connection,
    telemetry: &Path,
    out: &Path,
    series: &[SeriesInfo],
    stats: &FlightStats,
    kind: LogKind,
) -> Result<Option<u64>> {
    let (first_t_us, last_t_us) = (stats.first_t_us, stats.last_t_us);
    if last_t_us <= first_t_us {
        return Ok(None);
    }
    let sources = match kind {
        LogKind::ArduPilotBin => ardupilot_sources(series, &stats.params),
        LogKind::Px4Ulog => px4_sources(series, &stats.params),
    };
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
            .map(|(i, (_, expr))| format!("arg_max(CAST({expr} AS DOUBLE), {TIME_COLUMN}) AS c{i}"))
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
