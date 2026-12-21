// SPDX-License-Identifier: AGPL-3.0-or-later
//! The questions an analysis may ask of a flight's telemetry, each answered with a small JSON
//! value: statistics, never raw logs. The same functions serve the MCP server (for the agents),
//! the digests the app prepares, and the check of what a report cites.

use serde_json::{Value, json};

use super::data::{DERIVED, FlightData, Series};
use super::groups;
use crate::error::{Result, StoreError};

/// Most numbers of a series that one answer carries.
const MAX_POINTS: usize = 240;
const MAX_INTERVALS: usize = 12;

/// A number short enough to read and exact enough to check: four significant digits.
pub fn short(x: f64) -> Value {
    if !x.is_finite() {
        return Value::Null;
    }
    if x == 0.0 {
        return json!(0.0);
    }
    let digits = 3 - x.abs().log10().floor() as i32;
    let factor = 10f64.powi(digits.clamp(-6, 9));
    json!((x * factor).round() / factor)
}

/// A time in seconds, to a hundredth: fine enough to name one sample of any series.
pub fn secs(t_s: f64) -> Value {
    json!((t_s * 100.0).round() / 100.0)
}

/// The edges of a time span, to a hundredth of a second and never inside the span: whoever
/// reads the span back gets every sample that was in it.
pub fn span(from_s: f64, to_s: f64) -> (Value, Value) {
    (
        json!((from_s * 100.0).floor() / 100.0),
        json!((to_s * 100.0).ceil() / 100.0),
    )
}

/// Seconds as a time on the replay clock, for people: `5:19`.
pub fn clock(t_s: f64) -> String {
    let whole = t_s.max(0.0).round() as i64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub n: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub std: f64,
    pub p05: f64,
    pub p50: f64,
    pub p95: f64,
    pub t_min: f64,
    pub t_max: f64,
    pub first: f64,
    pub last: f64,
}

impl Stats {
    pub fn of(t: &[f64], v: &[f64]) -> Option<Stats> {
        if v.is_empty() {
            return None;
        }
        let n = v.len();
        let mean = v.iter().sum::<f64>() / n as f64;
        let var = v.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / n as f64;
        let (mut i_min, mut i_max) = (0, 0);
        for i in 1..n {
            if v[i] < v[i_min] {
                i_min = i;
            }
            if v[i] > v[i_max] {
                i_max = i;
            }
        }
        let mut sorted = v.to_vec();
        sorted.sort_by(f64::total_cmp);
        let at = |q: f64| sorted[((n - 1) as f64 * q).round() as usize];
        Some(Stats {
            n,
            min: v[i_min],
            max: v[i_max],
            mean,
            std: var.sqrt(),
            p05: at(0.05),
            p50: at(0.5),
            p95: at(0.95),
            t_min: t[i_min],
            t_max: t[i_max],
            first: v[0],
            last: v[n - 1],
        })
    }

    pub fn json(&self) -> Value {
        json!({
            "n": self.n, "min": short(self.min), "max": short(self.max), "mean": short(self.mean),
            "std": short(self.std), "p05": short(self.p05), "p50": short(self.p50), "p95": short(self.p95),
            "t_min_s": secs(self.t_min), "t_max_s": secs(self.t_max),
            "first": short(self.first), "last": short(self.last),
        })
    }
}

fn number(args: &Value, key: &str) -> Option<f64> {
    match args.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => parse_time(s),
        _ => None,
    }
}

/// A time as seconds: a number, or `m:ss` as the replay shows it.
pub fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim();
    if let Ok(seconds) = text.parse::<f64>() {
        return Some(seconds);
    }
    let mut total = 0.0;
    for part in text.split(':') {
        total = total * 60.0 + part.trim().parse::<f64>().ok()?;
    }
    Some(total)
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| StoreError::Invalid(format!("`{key}` is missing: it must be a text")))
}

/// The time range an answer covers: what was asked, cut to the log.
fn range(flight: &FlightData, args: &Value) -> Result<(f64, f64)> {
    let from = number(args, "start_s").unwrap_or(0.0).max(0.0);
    let to = number(args, "end_s")
        .unwrap_or(flight.context.duration_s)
        .min(flight.context.duration_s + 1.0);
    if to < from {
        return Err(StoreError::Invalid(format!(
            "end_s ({to}) is before start_s ({from})"
        )));
    }
    Ok((from, to))
}

/// The statistics of one metric over a time range; `None` when it has no samples there.
pub fn stats_of(
    flight: &FlightData,
    metric: &str,
    from_s: f64,
    to_s: f64,
) -> Result<Option<(Stats, std::rc::Rc<Series>)>> {
    let series = flight.series(metric)?;
    let (t, v) = series.slice(from_s, to_s);
    Ok(Stats::of(t, v).map(|s| (s, series.clone())))
}

/// What the flight is and what it logged: the first thing to ask.
pub fn overview(flight: &FlightData) -> Value {
    let c = &flight.context;
    let types: Vec<Value> = c
        .series
        .iter()
        .filter(|s| s.rows > 1)
        .map(|s| {
            json!({
                "type": s.msg_type,
                "rate_hz": s.rate_hz.map(short),
                "instances": s.instances,
                "fields": s.fields.iter().filter(|f| f.numeric).map(|f| match &f.unit {
                    Some(unit) => format!("{} [{unit}]", f.name),
                    None => f.name.clone(),
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut counts = std::collections::BTreeMap::new();
    for event in &c.events {
        *counts.entry(event.kind.as_str()).or_insert(0u32) += 1;
    }
    json!({
        "flight_id": c.flight_id,
        "title": c.title,
        "start_utc": c.start_utc,
        "duration_s": short(c.duration_s),
        "autopilot": c.autopilot,
        "firmware": c.firmware,
        "vehicle": c.vehicle,
        "armed_spans_s": flight.armed().iter().map(|(a, b)| json!([secs(*a), secs(*b)])).collect::<Vec<_>>(),
        "event_counts": counts,
        "message_types": types,
        "derived_metrics": DERIVED.iter().filter(|d| flight.has(&format!("DRV.{}", d.0)))
            .map(|d| json!({"metric": format!("DRV.{}", d.0), "unit": d.1, "is": d.2})).collect::<Vec<_>>(),
        "notes": [
            "Times are seconds since the log started, the same clock the replay shows.",
            "A metric is TYPE.Field; TYPE[n].Field picks another source (second IMU, second EKF core).",
            "A signal cannot show oscillation faster than half its rate_hz.",
        ],
    })
}

/// Statistics of up to eight metrics over one time range.
pub fn metric_stats(flight: &FlightData, args: &Value) -> Result<Value> {
    let (from, to) = range(flight, args)?;
    let names: Vec<String> = match (args.get("metrics"), args.get("metric")) {
        (Some(Value::Array(list)), _) => list
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        (_, Some(Value::String(one))) => vec![one.clone()],
        _ => return Err(StoreError::Invalid("give `metric` or `metrics`".into())),
    };
    if names.is_empty() || names.len() > 8 {
        return Err(StoreError::Invalid(
            "ask for one to eight metrics at a time".into(),
        ));
    }
    let mut out = Vec::new();
    for name in names {
        out.push(match stats_of(flight, &name, from, to) {
            Ok(Some((stats, series))) => {
                let mut value = stats.json();
                value["metric"] = json!(name);
                value["unit"] = json!(series.unit);
                value["rate_hz"] = json!(series.rate_hz().map(short));
                value
            }
            Ok(None) => json!({"metric": name, "n": 0, "note": "no samples in this time range"}),
            Err(err) => json!({"metric": name, "error": err.to_string()}),
        });
    }
    Ok(json!({"start_s": secs(from), "end_s": secs(to), "stats": out}))
}

/// A metric reduced to at most `points` steps, each with its lowest, mean and highest value.
pub fn metric_series(flight: &FlightData, args: &Value) -> Result<Value> {
    let name = text(args, "metric")?;
    let (from, to) = range(flight, args)?;
    let points = (number(args, "points").unwrap_or(60.0) as usize).clamp(5, MAX_POINTS);
    let series = flight.series(name)?;
    let (t, v) = series.slice(from, to);
    if v.is_empty() {
        return Ok(json!({"metric": name, "n": 0, "note": "no samples in this time range"}));
    }
    let span = (to - from).max(1e-9);
    let (mut times, mut lows, mut means, mut highs) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut start = 0;
    for step in 0..points {
        let edge = from + span * (step + 1) as f64 / points as f64;
        let end = start + t[start..].partition_point(|x| *x <= edge);
        if end > start {
            let part = &v[start..end];
            times.push(secs((t[start] + t[end - 1]) / 2.0));
            lows.push(short(part.iter().copied().fold(f64::MAX, f64::min)));
            highs.push(short(part.iter().copied().fold(f64::MIN, f64::max)));
            means.push(short(part.iter().sum::<f64>() / part.len() as f64));
        }
        start = end;
    }
    Ok(json!({
        "metric": name, "unit": series.unit, "samples": v.len(), "rate_hz": series.rate_hz().map(short),
        "t_s": times, "min": lows, "mean": means, "max": highs,
    }))
}

/// Where a condition holds for a metric. `kind` is `above`, `below` or `abs_above`.
pub fn intervals(
    series: &Series,
    from: f64,
    to: f64,
    kind: &str,
    threshold: f64,
    min_s: f64,
) -> Vec<(f64, f64, Stats)> {
    let (t, v) = series.slice(from, to);
    let holds = |x: f64| match kind {
        "below" => x < threshold,
        "abs_above" => x.abs() > threshold,
        _ => x > threshold,
    };
    // A gap of up to two samples does not end an interval: one sample back in range is noise.
    let gap = series.rate_hz().map_or(0.5, |r| 2.5 / r);
    let mut found: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    for i in 0..v.len() {
        if holds(v[i]) {
            open = Some(match open {
                Some((a, _)) => (a, i),
                None => (i, i),
            });
        } else if let Some((a, b)) = open
            && t[i] - t[b] > gap
        {
            found.push((a, b));
            open = None;
        }
    }
    found.extend(open);
    found
        .into_iter()
        .filter(|(a, b)| t[*b] - t[*a] >= min_s)
        .filter_map(|(a, b)| Stats::of(&t[a..=b], &v[a..=b]).map(|s| (t[a], t[b], s)))
        .collect()
}

pub fn find_intervals(flight: &FlightData, args: &Value) -> Result<Value> {
    let name = text(args, "metric")?;
    let (from, to) = range(flight, args)?;
    let (kind, threshold) = ["above", "below", "abs_above"]
        .iter()
        .find_map(|k| number(args, k).map(|x| (*k, x)))
        .ok_or_else(|| {
            StoreError::Invalid("give one of `above`, `below` or `abs_above` with a number".into())
        })?;
    let min_s = number(args, "min_duration_s").unwrap_or(0.0).max(0.0);
    let series = flight.series(name)?;
    let mut all = intervals(&series, from, to, kind, threshold, min_s);
    let total: f64 = all.iter().map(|(a, b, _)| b - a).sum();
    let count = all.len();
    // The longest tell the most; they are given in time order.
    all.sort_by(|x, y| (y.1 - y.0).total_cmp(&(x.1 - x.0)));
    all.truncate(MAX_INTERVALS);
    all.sort_by(|x, y| x.0.total_cmp(&y.0));
    Ok(json!({
        "metric": name, "unit": series.unit, "condition": format!("{kind} {threshold}"),
        "count": count, "total_s": short(total), "shown": all.len(),
        "intervals": all.iter().map(|(a, b, s)| {
            let (from, to) = span(*a, *b);
            json!({"start_s": from, "end_s": to, "min": short(s.min), "max": short(s.max), "mean": short(s.mean)})
        }).collect::<Vec<_>>(),
    }))
}

/// Evenly spaced samples of a series over a range, for the transforms.
fn even(series: &Series, from: f64, to: f64) -> Option<(Vec<f64>, f64)> {
    let (t, v) = series.slice(from, to);
    let rate = series.rate_hz()?;
    if v.len() < 16 {
        return None;
    }
    let n = (((t[t.len() - 1] - t[0]) * rate).floor() as usize + 1).min(1 << 16);
    let mut out = Vec::with_capacity(n);
    let mut j = 0;
    for i in 0..n {
        let at = t[0] + i as f64 / rate;
        while j + 1 < t.len() && t[j + 1] <= at {
            j += 1;
        }
        let value = if j + 1 < t.len() && t[j + 1] > t[j] {
            v[j] + (v[j + 1] - v[j]) * ((at - t[j]) / (t[j + 1] - t[j])).clamp(0.0, 1.0)
        } else {
            v[j]
        };
        out.push(value);
    }
    Some((out, rate))
}

/// The strongest frequencies in a metric over a time range.
pub fn spectrum(flight: &FlightData, args: &Value) -> Result<Value> {
    let name = text(args, "metric")?;
    let (from, to) = range(flight, args)?;
    let series = flight.series(name)?;
    let Some((signal, rate)) = even(&series, from, to) else {
        return Ok(
            json!({"metric": name, "note": "too few samples in this time range for a spectrum"}),
        );
    };
    let (amplitudes, size) = zf_sync::amplitude_spectrum(&signal);
    let hz = |k: usize| k as f64 * rate / size as f64;
    // Peaks: higher than both neighbours, the five strongest, the slowest drift left out.
    let lowest = (0.2 * size as f64 / rate).ceil() as usize;
    let mut peaks: Vec<(usize, f64)> = (lowest.max(1)..amplitudes.len().saturating_sub(1))
        .filter(|k| amplitudes[*k] > amplitudes[k - 1] && amplitudes[*k] >= amplitudes[k + 1])
        .map(|k| (k, amplitudes[k]))
        .collect();
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    peaks.truncate(5);
    let noise = {
        let mut sorted = amplitudes.clone();
        sorted.sort_by(f64::total_cmp);
        sorted.get(sorted.len() / 2).copied().unwrap_or(0.0)
    };
    Ok(json!({
        "metric": name, "unit": series.unit, "start_s": secs(from), "end_s": secs(to),
        "rate_hz": short(rate), "highest_visible_hz": short(rate / 2.0), "samples": signal.len(),
        "median_amplitude": short(noise),
        "peaks": peaks.iter().map(|(k, a)| json!({"hz": short(hz(*k)), "amplitude": short(*a)})).collect::<Vec<_>>(),
        "note": "Anything faster than highest_visible_hz is not visible at this logging rate and may appear as a false slower peak.",
    }))
}

/// How two metrics move together over a time range: Pearson's r, on a common clock.
pub fn correlate(flight: &FlightData, args: &Value) -> Result<Value> {
    let (a_name, b_name) = (text(args, "a")?, text(args, "b")?);
    let (from, to) = range(flight, args)?;
    let (a, b) = (flight.series(a_name)?, flight.series(b_name)?);
    let (ta, va) = a.slice(from, to);
    let (tb, vb) = b.slice(from, to);
    if va.len() < 8 || vb.len() < 8 {
        return Ok(json!({"a": a_name, "b": b_name, "note": "too few samples in this time range"}));
    }
    // b read at the times of a.
    let mut pairs = Vec::with_capacity(va.len());
    let mut j = 0;
    for (i, t) in ta.iter().enumerate() {
        while j + 1 < tb.len() && tb[j + 1] <= *t {
            j += 1;
        }
        if (tb[j] - t).abs() <= 1.0 {
            pairs.push((va[i], vb[j]));
        }
    }
    let n = pairs.len() as f64;
    if n < 8.0 {
        return Ok(
            json!({"a": a_name, "b": b_name, "note": "the two metrics do not overlap in time"}),
        );
    }
    let (ma, mb) = (
        pairs.iter().map(|p| p.0).sum::<f64>() / n,
        pairs.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for (x, y) in &pairs {
        sab += (x - ma) * (y - mb);
        saa += (x - ma) * (x - ma);
        sbb += (y - mb) * (y - mb);
    }
    let r = if saa > 0.0 && sbb > 0.0 {
        sab / (saa * sbb).sqrt()
    } else {
        0.0
    };
    Ok(json!({
        "a": a_name, "b": b_name, "start_s": secs(from), "end_s": secs(to), "pairs": pairs.len(),
        "r": short(r), "slope_b_per_a": if saa > 0.0 { short(sab / saa) } else { Value::Null },
        "note": "r near +1 or -1: they move together; near 0: no straight-line relation. It says nothing about cause.",
    }))
}

/// Logged events and messages in a time range.
pub fn events(flight: &FlightData, args: &Value) -> Result<Value> {
    let (from, to) = range(flight, args)?;
    let min_severity = number(args, "min_severity").unwrap_or(0.0) as i8;
    let contains = args
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_lowercase);
    let kinds: Option<Vec<&str>> = args
        .get("kinds")
        .and_then(Value::as_array)
        .map(|k| k.iter().filter_map(Value::as_str).collect());
    let mut rows: Vec<Value> = Vec::new();
    let matches = |kind: &str, body: &str| {
        kinds.as_ref().is_none_or(|k| k.contains(&kind))
            && contains
                .as_ref()
                .is_none_or(|c| body.to_lowercase().contains(c))
    };
    if flight.context.from_catalog {
        for e in &flight.context.events {
            let body = format!(
                "{} {}",
                e.code.as_deref().unwrap_or(""),
                e.text.as_deref().unwrap_or("")
            );
            if e.t_s >= from && e.t_s <= to && e.severity >= min_severity && matches(&e.kind, &body)
            {
                rows.push(json!({"t_s": secs(e.t_s), "kind": e.kind, "severity": e.severity, "code": e.code, "text": e.text}));
            }
        }
    } else {
        for (t, message) in flight.texts("MSG", "Message")? {
            if t >= from && t <= to && min_severity <= 0 && matches("message", &message) {
                rows.push(
                    json!({"t_s": secs(t), "kind": "message", "severity": 0, "text": message}),
                );
            }
        }
    }
    let total = rows.len();
    // When there are too many, the plain messages go first: failsafes and errors must stay.
    if rows.len() > 80 {
        rows.retain(|r| r["severity"].as_i64().unwrap_or(0) > 0 || r["kind"] != "message");
    }
    rows.truncate(80);
    Ok(json!({
        "start_s": secs(from), "end_s": secs(to), "total": total, "shown": rows.len(), "events": rows,
        "severity": "0 information, 1 notice, 2 failsafe, 3 error or crash",
    }))
}

/// Parameters by name, by prefix, or all that differ from the firmware's defaults.
pub fn params(flight: &FlightData, args: &Value) -> Result<Value> {
    let all = flight.params()?;
    let names: Vec<String> = args
        .get("names")
        .and_then(Value::as_array)
        .map(|n| {
            n.iter()
                .filter_map(|v| v.as_str().map(str::to_uppercase))
                .collect()
        })
        .unwrap_or_default();
    let prefixes: Vec<String> = match args.get("prefix") {
        Some(Value::String(one)) => vec![one.to_uppercase()],
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|v| v.as_str().map(str::to_uppercase))
            .collect(),
        _ => Vec::new(),
    };
    let changed_only = args
        .get("changed_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if names.is_empty() && prefixes.is_empty() && !changed_only {
        return Err(StoreError::Invalid(
            "give `names`, a `prefix`, or `changed_only: true`".into(),
        ));
    }
    let differs = |value: f64, default: Option<f64>| {
        default.is_some_and(|d| (d - value).abs() > 1e-6 * d.abs().max(1.0))
    };
    let mut out = serde_json::Map::new();
    let mut hidden = 0;
    for (name, value, default) in &all {
        let wanted = names.contains(name)
            || prefixes.iter().any(|p| name.starts_with(p.as_str()))
            || (names.is_empty() && prefixes.is_empty());
        if !wanted || (changed_only && !differs(*value, *default)) {
            continue;
        }
        if out.len() >= 150 {
            hidden += 1;
            continue;
        }
        out.insert(
            name.clone(),
            match default {
                Some(d) if differs(*value, Some(*d)) => {
                    json!({"value": short(*value), "default": short(*d)})
                }
                _ => json!(short(*value)),
            },
        );
    }
    let missing: Vec<&String> = names
        .iter()
        .filter(|n| !all.iter().any(|(have, _, _)| have == *n))
        .collect();
    Ok(
        json!({"params": out, "not_in_this_flight": missing, "not_shown": hidden,
        "note": "A value alone equals the firmware default or the log gives no default; value with default means it was changed."}),
    )
}

/// The prepared statistics of one group of telemetry.
pub fn group_digest(flight: &FlightData, args: &Value) -> Result<Value> {
    let id = text(args, "group")?;
    let group = groups::find(id).ok_or_else(|| {
        StoreError::Invalid(format!(
            "no group `{id}`; there are: {}",
            groups::GROUPS
                .iter()
                .map(|g| g.id)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    groups::digest(flight, group)
}

/// The tools as the MCP server lists them: name, what it is for, and the JSON schema of its
/// arguments. Every tool also takes `flight_id`, which the server adds.
pub fn catalog() -> Vec<(&'static str, &'static str, Value)> {
    let range = json!({
        "start_s": {"type": "number", "description": "Start, seconds since the log started. Default: the start of the log."},
        "end_s": {"type": "number", "description": "End, seconds since the log started. Default: the end of the log."},
    });
    let with = |extra: Value, required: &[&str]| {
        let mut properties = range.as_object().cloned().unwrap_or_default();
        properties.extend(extra.as_object().cloned().unwrap_or_default());
        json!({"type": "object", "properties": properties, "required": required})
    };
    vec![
        (
            "flight_overview",
            "What the flight is and what it logged: duration, armed spans, vehicle, every message type with its rate and fields, derived metrics. Ask this first when you need to know which metrics exist.",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "group_digest",
            "Prepared statistics of one group of telemetry over the armed time: every metric of the group overall and per time window, where its limits were crossed, the parameters that matter, and the notable events.",
            json!({"type": "object", "properties": {"group": {"type": "string", "enum": groups::GROUPS.iter().map(|g| g.id).collect::<Vec<_>>()}}, "required": ["group"]}),
        ),
        (
            "metric_stats",
            "Statistics (count, min, max, mean, std, percentiles, when the extremes happened) of one to eight metrics over one time range. Use it to check a number before you cite it.",
            with(
                json!({"metric": {"type": "string", "description": "One metric, such as VIBE.VibeX or IMU[1].GyrX."},
                "metrics": {"type": "array", "items": {"type": "string"}, "maxItems": 8, "description": "Several metrics at once."}}),
                &[],
            ),
        ),
        (
            "metric_series",
            "The shape of one metric over a time range, reduced to at most `points` steps with min, mean and max each. Use a short range to look at one event closely.",
            with(
                json!({"metric": {"type": "string"}, "points": {"type": "integer", "minimum": 5, "maximum": MAX_POINTS, "default": 60}}),
                &["metric"],
            ),
        ),
        (
            "find_intervals",
            "The time spans in which a metric is above or below a limit, with min, max and mean of each. Give exactly one of above, below, abs_above.",
            with(
                json!({"metric": {"type": "string"}, "above": {"type": "number"}, "below": {"type": "number"}, "abs_above": {"type": "number"},
                "min_duration_s": {"type": "number", "default": 0}}),
                &["metric"],
            ),
        ),
        (
            "spectrum",
            "The strongest frequencies in one metric over a time range, to tell an oscillation from noise. It cannot see faster than half the metric's logging rate.",
            with(json!({"metric": {"type": "string"}}), &["metric"]),
        ),
        (
            "correlate",
            "How two metrics move together over a time range (Pearson's r and slope), for example battery voltage against throttle.",
            with(
                json!({"a": {"type": "string"}, "b": {"type": "string"}}),
                &["a", "b"],
            ),
        ),
        (
            "events",
            "Logged events in a time range: mode changes, arming, failsafes, errors, autopilot messages. Narrow with min_severity, kinds or text.",
            with(
                json!({"min_severity": {"type": "integer", "minimum": 0, "maximum": 3}, "kinds": {"type": "array", "items": {"type": "string"}},
                "text": {"type": "string", "description": "Only events whose code or text contains this."}}),
                &[],
            ),
        ),
        (
            "params",
            "Parameter values the flight flew with: by exact names, by prefix (such as ATC_RAT_), or only those changed from the firmware defaults.",
            json!({"type": "object", "properties": {"names": {"type": "array", "items": {"type": "string"}},
                "prefix": {"type": "string"}, "changed_only": {"type": "boolean"}}}),
        ),
    ]
}

/// Runs one tool by name.
pub fn call(flight: &FlightData, name: &str, args: &Value) -> Result<Value> {
    match name {
        "flight_overview" => Ok(overview(flight)),
        "group_digest" => group_digest(flight, args),
        "metric_stats" => metric_stats(flight, args),
        "metric_series" => metric_series(flight, args),
        "find_intervals" => find_intervals(flight, args),
        "spectrum" => spectrum(flight, args),
        "correlate" => correlate(flight, args),
        "events" => events(flight, args),
        "params" => params(flight, args),
        other => Err(StoreError::Invalid(format!("there is no tool `{other}`"))),
    }
}
