// SPDX-License-Identifier: AGPL-3.0-or-later
//! The groups of telemetry an analysis is split into, one specialist agent each, and the
//! digest of a group: its statistics prepared once, so that an agent starts from numbers
//! instead of spending its turns asking for them.
//!
//! The limits below are the commonly documented ArduPilot ones. They only decide which time
//! spans a digest points at; what a span means is for the agent to judge.

use serde_json::{Value, json};

use super::data::FlightData;
use super::tools::{Stats, intervals, secs, short, span};
use crate::error::Result;

#[derive(Debug)]
pub struct Check {
    pub metric: &'static str,
    /// `above`, `below` or `abs_above`.
    pub kind: &'static str,
    pub limit: f64,
    pub min_s: f64,
    pub means: &'static str,
}

#[derive(Debug)]
pub struct Group {
    pub id: &'static str,
    pub title: &'static str,
    /// What the group's specialist answers for.
    pub covers: &'static str,
    pub metrics: &'static [&'static str],
    /// Metrics that only ever count up: what matters is when they rise.
    pub counters: &'static [&'static str],
    pub checks: &'static [Check],
    /// Exact names are always shown; names ending in `_` are prefixes, shown where the value
    /// differs from the firmware default.
    pub params: &'static [&'static str],
    /// Event kinds listed besides those of severity 1 and higher.
    pub event_kinds: &'static [&'static str],
}

const fn check(
    metric: &'static str,
    kind: &'static str,
    limit: f64,
    min_s: f64,
    means: &'static str,
) -> Check {
    Check {
        metric,
        kind,
        limit,
        min_s,
        means,
    }
}

pub const GROUPS: &[Group] = &[
    Group {
        id: "power",
        title: "Battery and power supply",
        covers: "battery voltage and its sag under load, consumed capacity, the board's 5 V supply, thrust lost to low voltage",
        metrics: &[
            "BAT.Volt",
            "BAT.VoltR",
            "BAT.Curr",
            "BAT.CurrTot",
            "BAT.Res",
            "POWR.Vcc",
            "POWR.VServo",
            "MOTB.LiftMax",
            "MOTB.ThLimit",
            "CTUN.ThO",
        ],
        counters: &[],
        checks: &[
            check(
                "POWR.Vcc",
                "below",
                4.7,
                0.2,
                "board supply low: brown-out risk for the flight controller and its sensors",
            ),
            check("POWR.Vcc", "above", 5.5, 0.2, "board supply high"),
            check(
                "MOTB.LiftMax",
                "below",
                0.75,
                1.0,
                "voltage sag has cut the available thrust",
            ),
            check(
                "MOTB.ThLimit",
                "below",
                0.98,
                0.5,
                "throttle is being limited to protect the battery",
            ),
        ],
        params: &[
            "BATT_MONITOR",
            "BATT_CAPACITY",
            "BATT_LOW_VOLT",
            "BATT_CRT_VOLT",
            "BATT_FS_LOW_ACT",
            "BATT_FS_CRT_ACT",
            "BATT_ARM_VOLT",
            "MOT_BAT_VOLT_MAX",
            "MOT_BAT_VOLT_MIN",
            "BATT_",
            "MOT_BAT_",
        ],
        event_kinds: &[],
    },
    Group {
        id: "vibration",
        title: "Vibration and inertial sensors",
        covers: "vibration levels, accelerometer clipping, gyro and accelerometer noise, filter and notch settings",
        metrics: &[
            "VIBE.VibeX",
            "VIBE.VibeY",
            "VIBE.VibeZ",
            "IMU.AccX",
            "IMU.AccY",
            "IMU.AccZ",
            "IMU.GyrX",
            "IMU.GyrY",
            "IMU.GyrZ",
            "DRV.AccLen",
            "IMU.T",
            "CTUN.ThO",
        ],
        counters: &["VIBE.Clip"],
        checks: &[
            check(
                "VIBE.VibeX",
                "above",
                30.0,
                1.0,
                "above the level ArduPilot documents as acceptable",
            ),
            check(
                "VIBE.VibeY",
                "above",
                30.0,
                1.0,
                "above the level ArduPilot documents as acceptable",
            ),
            check(
                "VIBE.VibeZ",
                "above",
                30.0,
                1.0,
                "above the level ArduPilot documents as acceptable",
            ),
            check(
                "VIBE.VibeX",
                "above",
                60.0,
                0.5,
                "level at which altitude and position hold are expected to suffer",
            ),
            check(
                "VIBE.VibeY",
                "above",
                60.0,
                0.5,
                "level at which altitude and position hold are expected to suffer",
            ),
            check(
                "VIBE.VibeZ",
                "above",
                60.0,
                0.5,
                "level at which altitude and position hold are expected to suffer",
            ),
        ],
        params: &[
            "INS_GYRO_FILTER",
            "INS_ACCEL_FILTER",
            "INS_HNTCH_ENABLE",
            "INS_HNTCH_MODE",
            "INS_HNTCH_FREQ",
            "INS_HNTCH_BW",
            "INS_HNTCH_REF",
            "INS_FAST_SAMPLE",
            "INS_GYRO_RATE",
            "INS_LOG_BAT_MASK",
            "INS_HNTCH_",
            "INS_HNTC2_",
            "INS_LOG_BAT_",
        ],
        event_kinds: &[],
    },
    Group {
        id: "motors",
        title: "Motor outputs and thrust",
        covers: "the four motor outputs: saturation at full or lowest output, imbalance between motors and between axes, hover throttle and thrust margin",
        metrics: &[
            "RCOU.C1",
            "RCOU.C2",
            "RCOU.C3",
            "RCOU.C4",
            "DRV.MotorAvg",
            "DRV.MotorMax",
            "DRV.MotorMin",
            "DRV.MotorSpread",
            "DRV.MotorFB",
            "DRV.MotorLR",
            "DRV.MotorYaw",
            "CTUN.ThO",
            "CTUN.ThH",
            "MOTB.ThrAvMx",
        ],
        counters: &[],
        checks: &[
            check(
                "DRV.MotorMax",
                "above",
                1950.0,
                0.3,
                "a motor at full output: no thrust left to control attitude",
            ),
            check(
                "DRV.MotorMin",
                "below",
                1100.0,
                0.5,
                "a motor at its lowest output: no authority left downwards",
            ),
            check(
                "DRV.MotorSpread",
                "above",
                350.0,
                0.5,
                "large difference between motors: a strong correction, an imbalance or a weak motor",
            ),
        ],
        params: &[
            "FRAME_CLASS",
            "FRAME_TYPE",
            "MOT_PWM_MIN",
            "MOT_PWM_MAX",
            "MOT_PWM_TYPE",
            "MOT_SPIN_ARM",
            "MOT_SPIN_MIN",
            "MOT_SPIN_MAX",
            "MOT_THST_EXPO",
            "MOT_THST_HOVER",
            "MOT_HOVER_LEARN",
            "MOT_",
            "SERVO_BLH_",
            "SERVO_DSHOT_",
        ],
        event_kinds: &[],
    },
    Group {
        id: "control",
        title: "Attitude and rate control",
        covers: "how well roll, pitch and yaw follow what is asked, oscillation, the rate controllers' terms and limiters, tuning",
        metrics: &[
            "DRV.RollErr",
            "DRV.PitchErr",
            "DRV.YawErr",
            "ATT.DesRoll",
            "ATT.Roll",
            "ATT.DesPitch",
            "ATT.Pitch",
            "RATE.RDes",
            "RATE.R",
            "RATE.ROut",
            "RATE.PDes",
            "RATE.P",
            "RATE.POut",
            "RATE.YDes",
            "RATE.Y",
            "RATE.YOut",
            "PIDR.Err",
            "PIDR.P",
            "PIDR.I",
            "PIDR.D",
            "PIDR.Dmod",
            "PIDP.Err",
            "PIDP.P",
            "PIDP.I",
            "PIDP.D",
            "PIDP.Dmod",
            "PIDY.Err",
            "PIDY.I",
            "PIDY.Dmod",
        ],
        counters: &[],
        checks: &[
            check(
                "DRV.RollErr",
                "abs_above",
                10.0,
                0.5,
                "roll is more than 10 degrees from what is asked",
            ),
            check(
                "DRV.PitchErr",
                "abs_above",
                10.0,
                0.5,
                "pitch is more than 10 degrees from what is asked",
            ),
            check(
                "DRV.YawErr",
                "abs_above",
                25.0,
                1.0,
                "heading is more than 25 degrees from what is asked",
            ),
            check(
                "PIDR.Dmod",
                "below",
                0.9,
                0.3,
                "the roll slew-rate limiter is cutting gains: the controller saw fast oscillation",
            ),
            check(
                "PIDP.Dmod",
                "below",
                0.9,
                0.3,
                "the pitch slew-rate limiter is cutting gains: the controller saw fast oscillation",
            ),
            check(
                "PIDY.Dmod",
                "below",
                0.9,
                0.3,
                "the yaw slew-rate limiter is cutting gains: the controller saw fast oscillation",
            ),
        ],
        params: &[
            "ATC_RAT_RLL_P",
            "ATC_RAT_RLL_I",
            "ATC_RAT_RLL_D",
            "ATC_RAT_RLL_FLTD",
            "ATC_RAT_RLL_FLTT",
            "ATC_RAT_RLL_SMAX",
            "ATC_RAT_PIT_P",
            "ATC_RAT_PIT_I",
            "ATC_RAT_PIT_D",
            "ATC_RAT_PIT_FLTD",
            "ATC_RAT_PIT_FLTT",
            "ATC_RAT_PIT_SMAX",
            "ATC_RAT_YAW_P",
            "ATC_RAT_YAW_I",
            "ATC_RAT_YAW_D",
            "ATC_RAT_YAW_FLTE",
            "ATC_ANG_RLL_P",
            "ATC_ANG_PIT_P",
            "ATC_ANG_YAW_P",
            "ATC_ACCEL_R_MAX",
            "ATC_ACCEL_P_MAX",
            "ATC_ACCEL_Y_MAX",
            "ATC_INPUT_TC",
            "ATC_THR_MIX_MAN",
            "ATC_THR_MIX_MAX",
            "ANGLE_MAX",
            "ATC_",
            "PSC_",
        ],
        event_kinds: &[],
    },
    Group {
        id: "estimation",
        title: "Position and attitude estimate",
        covers: "the EKF's agreement with GPS, compass and barometer, GPS quality, compass interference, lane switches, EKF and GPS failsafes",
        metrics: &[
            "XKF4.SV",
            "XKF4.SP",
            "XKF4.SH",
            "XKF4.SM",
            "XKF4.SVT",
            "XKF4.errRP",
            "XKF3.IVN",
            "XKF3.IVE",
            "XKF3.IVD",
            "XKF3.IPN",
            "XKF3.IPE",
            "XKF3.IPD",
            "XKF3.IYAW",
            "GPS.NSats",
            "GPS.HDop",
            "GPS.Spd",
            "GPA.HAcc",
            "GPA.VAcc",
            "GPA.SAcc",
            "DRV.MagField",
            "BARO.Alt",
            "CTUN.Alt",
            "CTUN.ThO",
        ],
        counters: &[],
        checks: &[
            check(
                "XKF4.SV",
                "above",
                0.8,
                0.3,
                "the EKF disagrees with GPS velocity; over 1 the measurement is rejected",
            ),
            check(
                "XKF4.SP",
                "above",
                0.8,
                0.3,
                "the EKF disagrees with GPS position; over 1 the measurement is rejected",
            ),
            check(
                "XKF4.SH",
                "above",
                0.8,
                0.3,
                "the EKF disagrees with the height sensor; over 1 the measurement is rejected",
            ),
            check(
                "XKF4.SM",
                "above",
                0.8,
                0.3,
                "the EKF disagrees with the compass; over 1 the measurement is rejected",
            ),
            check("GPS.NSats", "below", 10.0, 1.0, "few satellites"),
            check("GPS.HDop", "above", 1.5, 1.0, "poor satellite geometry"),
            check(
                "GPA.SAcc",
                "above",
                1.0,
                0.5,
                "the GPS reports its own speed as inaccurate",
            ),
        ],
        params: &[
            "AHRS_EKF_TYPE",
            "EK3_ENABLE",
            "EK3_SRC1_POSXY",
            "EK3_SRC1_VELXY",
            "EK3_SRC1_POSZ",
            "EK3_SRC1_VELZ",
            "EK3_SRC1_YAW",
            "EK3_MAG_CAL",
            "EK3_GLITCH_RAD",
            "EK3_IMU_MASK",
            "FS_EKF_THRESH",
            "FS_EKF_ACTION",
            "COMPASS_USE",
            "COMPASS_ENABLE",
            "COMPASS_EXTERNAL",
            "COMPASS_ORIENT",
            "COMPASS_MOTCT",
            "GPS1_TYPE",
            "GPS_TYPE",
            "GPS_GNSS_MODE",
            "EK3_",
            "COMPASS_MOT",
            "GPS_",
            "GPS1_",
            "AHRS_",
        ],
        event_kinds: &[],
    },
    Group {
        id: "pilot",
        title: "Pilot input, radio link and flight modes",
        covers: "what the pilot commanded, the radio link, flight mode changes, arming and disarming, failsafes: whether an event was commanded or happened to the craft",
        metrics: &[
            "RCIN.C1",
            "RCIN.C2",
            "RCIN.C3",
            "RCIN.C4",
            "RSSI.RXRSSI",
            "RSSI.RXLQ",
            "CTUN.ThI",
            "CTUN.ThO",
            "CTUN.DAlt",
            "CTUN.Alt",
            "CTUN.DCRt",
            "CTUN.CRt",
        ],
        counters: &[],
        checks: &[check(
            "RSSI.RXLQ",
            "below",
            60.0,
            1.0,
            "radio link quality low",
        )],
        params: &[
            "FS_THR_ENABLE",
            "FS_THR_VALUE",
            "FS_GCS_ENABLE",
            "FS_OPTIONS",
            "FS_CRASH_CHECK",
            "FS_VIBE_ENABLE",
            "RC_OPTIONS",
            "RC_PROTOCOLS",
            "RSSI_TYPE",
            "FLTMODE1",
            "FLTMODE2",
            "FLTMODE3",
            "FLTMODE4",
            "FLTMODE5",
            "FLTMODE6",
            "PILOT_SPEED_UP",
            "PILOT_THR_BHV",
            "FS_",
            "RC_",
            "PILOT_",
        ],
        event_kinds: &["mode", "arm", "disarm"],
    },
    Group {
        id: "system",
        title: "Flight controller health and logging",
        covers: "processor load and long loops, internal errors, the board's own voltage and temperature, dropped log data, and what the logging rates allow to be seen at all",
        metrics: &[
            "PM.NLon",
            "PM.NL",
            "PM.MaxT",
            "PM.Load",
            "PM.Mem",
            "PM.LR",
            "MCU.MTemp",
            "MCU.MVolt",
            "MCU.MVmin",
            "MCU.MVmax",
            "POWR.Vcc",
            "DSF.FMn",
            "DSF.FAv",
        ],
        counters: &["DSF.Dp", "PM.InE", "PM.ErC"],
        checks: &[
            check(
                "PM.Load",
                "above",
                850.0,
                1.0,
                "processor load above 85 percent",
            ),
            check(
                "POWR.Vcc",
                "below",
                4.7,
                0.2,
                "board supply low: brown-out risk",
            ),
        ],
        params: &[
            "LOG_BITMASK",
            "LOG_BACKEND_TYPE",
            "LOG_DISARMED",
            "LOG_FILE_DSRMROT",
            "SCHED_LOOP_RATE",
            "INS_FAST_SAMPLE",
            "INS_GYRO_RATE",
            "INS_LOG_BAT_MASK",
            "INS_LOG_BAT_OPT",
            "BRD_",
            "SCHED_",
            "LOG_",
        ],
        event_kinds: &[],
    },
    Group {
        id: "config",
        title: "Configuration",
        covers: "the parameters the flight flew with against the firmware defaults and the described hardware: settings that are inconsistent, risky or explain what the other groups see",
        metrics: &[],
        counters: &[],
        checks: &[],
        params: &[""],
        event_kinds: &[],
    },
];

pub fn find(id: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|g| g.id == id)
}

/// Time windows over the armed spans, about ten in all and none shorter than 20 seconds
/// unless its span is.
fn windows(armed: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let total: f64 = armed.iter().map(|(a, b)| b - a).sum();
    let length = (total / 10.0).max(20.0);
    let mut out = Vec::new();
    for (from, to) in armed {
        let parts = (((to - from) / length).ceil() as usize).max(1);
        for k in 0..parts {
            let step = (to - from) / parts as f64;
            out.push((from + step * k as f64, from + step * (k + 1) as f64));
        }
    }
    out.truncate(16);
    out
}

/// The prepared statistics of a group for one flight.
pub fn digest(flight: &FlightData, group: &Group) -> Result<Value> {
    let armed = flight.armed();
    let windows = windows(&armed);
    let mut metrics = Vec::new();
    let mut absent = Vec::new();
    let mut slowest: Option<(f64, &str)> = None;
    for name in group.metrics {
        if !flight.has(name) {
            absent.push(*name);
            continue;
        }
        let series = flight.series(name)?;
        // Overall: every sample taken while armed.
        let (mut t, mut v) = (Vec::new(), Vec::new());
        for (from, to) in &armed {
            let (ts, vs) = series.slice(*from, *to);
            t.extend_from_slice(ts);
            v.extend_from_slice(vs);
        }
        let Some(overall) = Stats::of(&t, &v) else {
            absent.push(*name);
            continue;
        };
        let per = |pick: fn(&Stats) -> f64| -> Vec<Value> {
            windows
                .iter()
                .map(|(from, to)| {
                    let (ts, vs) = series.slice(*from, *to);
                    Stats::of(ts, vs).map_or(Value::Null, |s| short(pick(&s)))
                })
                .collect()
        };
        let rate = series.rate_hz();
        if let Some(r) = rate
            && slowest.is_none_or(|(s, _)| r < s)
        {
            slowest = Some((r, name));
        }
        metrics.push(json!({
            "metric": name, "unit": series.unit, "rate_hz": rate.map(short),
            "armed": overall.json(),
            "by_window": {"min": per(|s| s.min), "mean": per(|s| s.mean), "max": per(|s| s.max)},
        }));
    }

    let mut counters = Vec::new();
    for name in group.counters {
        if !flight.has(name) {
            absent.push(*name);
            continue;
        }
        let series = flight.series(name)?;
        let (Some(first), Some(last)) = (series.v.first(), series.v.last()) else {
            continue;
        };
        let rises: Vec<Value> = series
            .v
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[1] > w[0])
            .take(12)
            .map(|(i, w)| json!({"t_s": secs(series.t[i + 1]), "from": short(w[0]), "to": short(w[1])}))
            .collect();
        counters.push(json!({"metric": name, "at_start": short(*first), "at_end": short(*last), "rose_by": short(last - first), "first_rises": rises}));
    }

    let mut checks = Vec::new();
    for c in group.checks {
        if !flight.has(c.metric) {
            continue;
        }
        let series = flight.series(c.metric)?;
        let mut found = Vec::new();
        for (from, to) in &armed {
            found.extend(intervals(&series, *from, *to, c.kind, c.limit, c.min_s));
        }
        let total: f64 = found.iter().map(|(a, b, _)| b - a).sum();
        let count = found.len();
        found.sort_by(|x, y| (y.1 - y.0).total_cmp(&(x.1 - x.0)));
        found.truncate(6);
        found.sort_by(|x, y| x.0.total_cmp(&y.0));
        checks.push(json!({
            "metric": c.metric, "condition": format!("{} {}", c.kind, c.limit), "means": c.means,
            "count": count, "total_s": short(total),
            "longest": found.iter().map(|(a, b, s)| {
                let (from, to) = span(*a, *b);
                json!({"start_s": from, "end_s": to, "min": short(s.min), "max": short(s.max), "mean": short(s.mean)})
            }).collect::<Vec<_>>(),
        }));
    }

    let all = flight.params()?;
    let differs = |value: f64, default: Option<f64>| {
        default.is_some_and(|d| (d - value).abs() > 1e-6 * d.abs().max(1.0))
    };
    let mut params = serde_json::Map::new();
    let mut hidden = 0;
    let limit = if group.metrics.is_empty() { 220 } else { 70 };
    for (name, value, default) in &all {
        let exact = group.params.contains(&name.as_str());
        let by_prefix = group
            .params
            .iter()
            .any(|p| (p.is_empty() || p.ends_with('_')) && name.starts_with(p));
        if !(exact || by_prefix && differs(*value, *default)) {
            continue;
        }
        if params.len() >= limit {
            hidden += 1;
            continue;
        }
        params.insert(
            name.clone(),
            match default {
                Some(d) if differs(*value, Some(*d)) => {
                    json!({"value": short(*value), "default": short(*d)})
                }
                _ => short(*value),
            },
        );
    }

    let events: Vec<Value> = flight
        .context
        .events
        .iter()
        .filter(|e| e.severity >= 1 || group.event_kinds.contains(&e.kind.as_str()))
        .take(60)
        .map(|e| json!({"t_s": secs(e.t_s), "kind": e.kind, "severity": e.severity, "code": e.code, "text": e.text}))
        .collect();

    let mut notes = vec![
        "Statistics cover the armed time only. Windows split the armed spans in time order."
            .to_string(),
        "A check lists where a common limit was crossed; `longest` shows at most six spans."
            .to_string(),
    ];
    if let Some((rate, name)) = slowest {
        notes.push(format!(
            "Slowest metric here: {name} at {:.1} Hz. Nothing faster than {:.1} Hz can be seen in it.",
            rate,
            rate / 2.0
        ));
    }
    if !flight.context.from_catalog {
        notes.push(
            "This flight has no prepared context: units and decoded events are missing."
                .to_string(),
        );
    }
    Ok(json!({
        "group": group.id, "title": group.title, "covers": group.covers,
        "armed_spans_s": armed.iter().map(|(a, b)| json!([secs(*a), secs(*b)])).collect::<Vec<_>>(),
        "windows_s": windows.iter().map(|(a, b)| json!([secs(*a), secs(*b)])).collect::<Vec<_>>(),
        "metrics": metrics, "counters": counters, "checks": checks,
        "not_in_this_flight": absent,
        "params": params, "params_not_shown": hidden,
        "events": events,
        "notes": notes,
    }))
}

/// The rates the main message types were logged at, for the report's reader and the agents.
pub fn sampling(flight: &FlightData) -> Value {
    const MAIN: &[&str] = &[
        "ATT", "RATE", "PIDR", "IMU", "VIBE", "RCOU", "BAT", "XKF4", "GPS", "ISBH",
    ];
    let rows: Vec<Value> = MAIN
        .iter()
        .filter_map(|name| flight.series_meta(name))
        .map(|s| json!({"type": s.msg_type, "rate_hz": s.rate_hz.map(short)}))
        .collect();
    json!(rows)
}
