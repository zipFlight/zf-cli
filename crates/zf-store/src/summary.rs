// SPDX-License-Identifier: AGPL-3.0-or-later
//! Computes the per-flight summary while a log streams by: track, distance, altitude, speed,
//! battery use, firmware, board, parameters and events.
//!
//! Message and field names are ArduPilot's. PX4 logs will feed the same structure through a
//! mapping layer.

use std::collections::BTreeMap;

use zf_ingest::{LogSummary, MessageSink};
use zf_model::{Event, EventKind, MsgSchema, TimeUs, Value};

/// GPS epoch (1980-01-06) as a Unix timestamp.
const GPS_EPOCH_UNIX_S: i64 = 315_964_800;
/// GPS time is ahead of UTC by this many leap seconds (unchanged since 2017).
const GPS_UTC_LEAP_S: i64 = 18;
const SECONDS_PER_WEEK: i64 = 604_800;
/// Earth radius for distance sums, metres.
const EARTH_RADIUS_M: f64 = 6_371_000.0;
/// Position jumps faster than this are GPS glitches and are left out of the distance.
const MAX_PLAUSIBLE_SPEED_MS: f64 = 150.0;
/// Number of points kept in the track preview.
const PREVIEW_POINTS: usize = 200;

/// One good GPS fix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackPoint {
    pub t_us: TimeUs,
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f64,
    pub speed_ms: f64,
}

/// Everything known about a flight after one pass over its log.
#[derive(Debug, Default, Clone)]
pub struct FlightStats {
    pub firmware: Option<String>,
    pub board: Option<String>,
    pub board_uid: Option<String>,
    pub frame: Option<String>,
    /// `copter`, `plane`, `rover`, `sub`; from the firmware banner.
    pub vehicle_kind: Option<String>,
    /// Add to a log time to get Unix microseconds (UTC). `None` without a GPS fix.
    pub utc_offset_us: Option<i64>,
    pub first_t_us: TimeUs,
    pub last_t_us: TimeUs,
    pub armed_us: i64,
    pub distance_m: f64,
    pub max_alt_m: Option<f64>,
    pub max_speed_ms: Option<f64>,
    pub batt_min_v: Option<f64>,
    pub batt_used_mah: Option<f64>,
    pub track: Vec<TrackPoint>,
    pub params: BTreeMap<String, f64>,
    pub events: Vec<Event>,
}

impl FlightStats {
    pub fn duration_s(&self) -> f64 {
        (self.last_t_us - self.first_t_us) as f64 / 1e6
    }

    /// Start of the log as Unix microseconds, when GPS time is known.
    pub fn start_unix_us(&self) -> Option<i64> {
        self.utc_offset_us.map(|offset| self.first_t_us + offset)
    }

    pub fn home(&self) -> Option<&TrackPoint> {
        self.track.first()
    }

    /// `(min_lon, min_lat, max_lon, max_lat)` of the track.
    pub fn bbox(&self) -> Option<(f64, f64, f64, f64)> {
        let first = self.track.first()?;
        let mut b = (first.lon, first.lat, first.lon, first.lat);
        for p in &self.track {
            b = (
                b.0.min(p.lon),
                b.1.min(p.lat),
                b.2.max(p.lon),
                b.3.max(p.lat),
            );
        }
        Some(b)
    }

    /// The track thinned to at most 200 points, as a JSON array of `[lat, lon]` pairs.
    pub fn track_preview_json(&self) -> Option<String> {
        if self.track.is_empty() {
            return None;
        }
        let step = self.track.len().div_ceil(PREVIEW_POINTS).max(1);
        let mut points: Vec<[f64; 2]> = self
            .track
            .iter()
            .step_by(step)
            .map(|p| [round6(p.lat), round6(p.lon)])
            .collect();
        if let Some(last) = self.track.last() {
            let last = [round6(last.lat), round6(last.lon)];
            if points.last() != Some(&last) {
                points.push(last);
            }
        }
        Some(serde_json::to_string(&points).expect("numbers serialise"))
    }
}

fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// Column positions inside one message type, looked up once when its schema arrives.
#[derive(Debug, Default, Clone)]
struct Columns {
    by_name: BTreeMap<String, usize>,
}

impl Columns {
    fn from_schema(schema: &MsgSchema) -> Self {
        Columns {
            by_name: schema
                .fields
                .iter()
                .enumerate()
                .map(|(i, f)| (f.name.clone(), i))
                .collect(),
        }
    }

    fn get(&self, values: &[Value], name: &str) -> Option<f64> {
        values.get(*self.by_name.get(name)?)?.as_f64()
    }
}

/// A [`MessageSink`] that builds [`FlightStats`].
#[derive(Default)]
pub struct SummarySink {
    stats: FlightStats,
    gps: Option<(u16, Columns)>,
    bat: Option<(u16, Columns)>,
    pos: Option<(u16, Columns)>,
    baro: Option<(u16, Columns)>,
    batt_first_mah: Option<f64>,
    batt_last_mah: Option<f64>,
    baro_max: Option<f64>,
    pos_max: Option<f64>,
}

impl SummarySink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Completes the statistics once the parser has reported the log's time range.
    pub fn finish(mut self, summary: &LogSummary) -> FlightStats {
        self.stats.first_t_us = summary.first_t_us;
        self.stats.last_t_us = summary.last_t_us;
        // Height above home is the better figure when the log has it; barometer otherwise.
        self.stats.max_alt_m = self.pos_max.or(self.baro_max);
        self.stats.batt_used_mah = match (self.batt_first_mah, self.batt_last_mah) {
            (Some(first), Some(last)) => Some((last - first).max(0.0)),
            _ => None,
        };
        let armed = armed_intervals(&self.stats.events, summary.first_t_us, summary.last_t_us);
        self.stats.armed_us = armed.iter().map(|(from, to)| to - from).sum();
        // Distance and top speed count only while armed: a quad waiting on the ground collects
        // metres of GPS wander. A log without any arm or disarm record is counted whole.
        let has_arming = self
            .stats
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Arm | EventKind::Disarm));
        let counted =
            |t: TimeUs| !has_arming || armed.iter().any(|(from, to)| (*from..=*to).contains(&t));
        for pair in self.stats.track.windows(2) {
            let (prev, point) = (&pair[0], &pair[1]);
            if !counted(prev.t_us) || !counted(point.t_us) {
                continue;
            }
            let metres = haversine_m(prev.lat, prev.lon, point.lat, point.lon);
            let seconds = (point.t_us - prev.t_us) as f64 / 1e6;
            if seconds > 0.0 && metres / seconds <= MAX_PLAUSIBLE_SPEED_MS {
                self.stats.distance_m += metres;
            }
        }
        self.stats.max_speed_ms = self
            .stats
            .track
            .iter()
            .filter(|p| counted(p.t_us) && p.speed_ms.is_finite())
            .map(|p| p.speed_ms)
            .reduce(f64::max);
        self.stats
    }

    fn on_gps(&mut self, cols: &Columns, t_us: TimeUs, values: &[Value]) {
        // ArduPilot names first, then PX4's: degrees in newer firmware, 1e-7 degrees and
        // millimetres before.
        let get = |name: &str| cols.get(values, name);
        let scaled = |name: &str, factor: f64| get(name).map(|v| v * factor);
        let status = get("Status").or_else(|| get("fix_type")).unwrap_or(0.0);
        let lat = get("Lat")
            .or_else(|| get("latitude_deg"))
            .or_else(|| scaled("lat", 1e-7));
        let lon = get("Lng")
            .or_else(|| get("longitude_deg"))
            .or_else(|| scaled("lon", 1e-7));
        let (Some(lat), Some(lon)) = (lat, lon) else {
            return;
        };
        if status < 3.0 || (lat == 0.0 && lon == 0.0) || !lat.is_finite() || !lon.is_finite() {
            return;
        }
        let point = TrackPoint {
            t_us,
            lat,
            lon,
            alt_m: get("Alt")
                .or_else(|| get("altitude_msl_m"))
                .or_else(|| scaled("alt", 1e-3))
                .unwrap_or(0.0),
            speed_ms: get("Spd").or_else(|| get("vel_m_s")).unwrap_or(0.0),
        };
        if self.stats.utc_offset_us.is_none()
            && let Some(utc_us) = get("time_utc_usec")
            && utc_us > 0.0
        {
            self.stats.utc_offset_us = Some(utc_us as i64 - t_us);
        }
        if self.stats.utc_offset_us.is_none()
            && let (Some(week), Some(ms)) = (cols.get(values, "GWk"), cols.get(values, "GMS"))
            && week > 0.0
        {
            let gps_s = week as i64 * SECONDS_PER_WEEK;
            let unix_us =
                (GPS_EPOCH_UNIX_S + gps_s - GPS_UTC_LEAP_S) * 1_000_000 + (ms as i64) * 1000;
            self.stats.utc_offset_us = Some(unix_us - t_us);
        }
        self.stats.track.push(point);
    }

    fn on_bat(&mut self, cols: &Columns, values: &[Value]) {
        let get = |name: &str| cols.get(values, name);
        if let Some(volt) = get("Volt").or_else(|| get("voltage_v"))
            && volt.is_finite()
            && volt > 0.0
        {
            let min = self.stats.batt_min_v.unwrap_or(f64::INFINITY);
            self.stats.batt_min_v = Some(min.min(volt));
        }
        if let Some(mah) = get("CurrTot").or_else(|| get("discharged_mah"))
            && mah.is_finite()
        {
            self.batt_first_mah.get_or_insert(mah);
            self.batt_last_mah = Some(mah);
        }
    }

    fn on_text(&mut self, text: &str) {
        let mut words = text.split_whitespace();
        let first = words.next().unwrap_or("");
        if self.stats.firmware.is_none() && first.starts_with("Ardu") && text.contains(" V") {
            self.stats.firmware = Some(text.to_string());
            self.stats.vehicle_kind = match first {
                "ArduCopter" => Some("copter".into()),
                "ArduPlane" => Some("plane".into()),
                "ArduRover" => Some("rover".into()),
                "ArduSub" => Some("sub".into()),
                _ => None,
            };
            return;
        }
        if let Some(frame) = text.strip_prefix("Frame: ") {
            self.stats.frame = Some(frame.trim().to_string());
            return;
        }
        // Board line: a name followed by three 8-digit hex words, e.g.
        // "MatekH743 001C003B 32335106 35363935".
        let rest: Vec<&str> = words.collect();
        let is_hex8 = |w: &&str| w.len() == 8 && w.chars().all(|c| c.is_ascii_hexdigit());
        if self.stats.board.is_none()
            && !first.is_empty()
            && rest.len() == 3
            && rest.iter().all(is_hex8)
        {
            self.stats.board = Some(first.to_string());
            self.stats.board_uid = Some(rest.join(""));
        }
    }
}

impl MessageSink for SummarySink {
    fn schema(&mut self, schema: &MsgSchema) -> zf_model::Result<()> {
        let entry = Some((schema.id, Columns::from_schema(schema)));
        match schema.name.as_str() {
            "GPS" | "vehicle_gps_position" => self.gps = entry,
            "BAT" | "battery_status" => self.bat = entry,
            "POS" | "vehicle_local_position" => self.pos = entry,
            "BARO" => self.baro = entry,
            _ => {}
        }
        Ok(())
    }

    fn message(
        &mut self,
        msg_id: u16,
        t_us: TimeUs,
        instance: Option<u8>,
        values: &[Value],
    ) -> zf_model::Result<()> {
        // Statistics use the first sensor of each kind.
        if instance.unwrap_or(0) != 0 {
            return Ok(());
        }
        if let Some((id, cols)) = &self.gps
            && *id == msg_id
        {
            let cols = cols.clone();
            self.on_gps(&cols, t_us, values);
        } else if let Some((id, cols)) = &self.bat
            && *id == msg_id
        {
            let cols = cols.clone();
            self.on_bat(&cols, values);
        } else if let Some((id, cols)) = &self.pos
            && *id == msg_id
        {
            // PX4 gives the position relative to where the estimator started, z pointing down.
            let alt = cols
                .get(values, "RelHomeAlt")
                .or_else(|| cols.get(values, "z").map(|z| -z));
            if let Some(alt) = alt.filter(|a| a.is_finite()) {
                self.pos_max = Some(self.pos_max.unwrap_or(f64::NEG_INFINITY).max(alt));
            }
        } else if let Some((id, cols)) = &self.baro
            && *id == msg_id
            && let Some(alt) = cols.get(values, "Alt").filter(|a| a.is_finite())
        {
            self.baro_max = Some(self.baro_max.unwrap_or(f64::NEG_INFINITY).max(alt));
        }
        Ok(())
    }

    fn param(&mut self, name: &str, value: f64) -> zf_model::Result<()> {
        self.stats.params.insert(name.to_string(), value);
        Ok(())
    }

    fn info(&mut self, key: &str, value: &str) -> zf_model::Result<()> {
        let value = Some(value.to_string());
        match key {
            "firmware" => self.stats.firmware = value,
            "board" => self.stats.board = value,
            "board_uid" => self.stats.board_uid = value,
            "vehicle_kind" => self.stats.vehicle_kind = value,
            "frame" => self.stats.frame = value,
            _ => {}
        }
        Ok(())
    }

    fn event(&mut self, event: &Event) -> zf_model::Result<()> {
        if event.kind == EventKind::Message {
            self.on_text(&event.text);
        }
        self.stats.events.push(event.clone());
        Ok(())
    }
}

/// The periods the vehicle was armed. A log that starts with a disarm (logging began at arming,
/// so the first arming was never recorded) counts as armed from its first message.
fn armed_intervals(events: &[Event], first_t: TimeUs, last_t: TimeUs) -> Vec<(TimeUs, TimeUs)> {
    let mut intervals = Vec::new();
    let mut armed_since: Option<TimeUs> = None;
    let mut seen_any = false;
    for e in events {
        match e.kind {
            EventKind::Arm => {
                armed_since.get_or_insert(e.t_us);
                seen_any = true;
            }
            EventKind::Disarm => {
                let since = armed_since.take().or((!seen_any).then_some(first_t));
                if let Some(since) = since
                    && e.t_us > since
                {
                    intervals.push((since, e.t_us));
                }
                seen_any = true;
            }
            _ => {}
        }
    }
    if let Some(since) = armed_since
        && last_t > since
    {
        intervals.push((since, last_t));
    }
    intervals
}

#[cfg(test)]
fn armed_time(events: &[Event], first_t: TimeUs, last_t: TimeUs) -> i64 {
    armed_intervals(events, first_t, last_t)
        .iter()
        .map(|(from, to)| to - from)
        .sum()
}

fn haversine_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * a.sqrt().asin()
}

#[cfg(test)]
mod tests {
    use zf_model::Severity;

    use super::*;

    fn ev(t_us: TimeUs, kind: EventKind) -> Event {
        Event {
            t_us,
            kind,
            severity: Severity::Info,
            code: None,
            text: String::new(),
            user_made: false,
        }
    }

    #[test]
    fn armed_time_handles_logs_that_start_armed() {
        // Starts armed (no arm event), disarms at 10 s, flies again from 20 s to 35 s.
        let events = [
            ev(10, EventKind::Disarm),
            ev(20, EventKind::Arm),
            ev(35, EventKind::Disarm),
        ];
        assert_eq!(armed_time(&events, 0, 40), 10 + 15);
        // Still armed when the log ends.
        let events = [ev(5, EventKind::Arm)];
        assert_eq!(armed_time(&events, 0, 40), 35);
        // No arming information at all.
        assert_eq!(armed_time(&[], 0, 40), 0);
    }

    #[test]
    fn haversine_matches_a_known_distance() {
        // One degree of latitude is about 111.2 km.
        let d = haversine_m(36.0, -4.0, 37.0, -4.0);
        assert!((d - 111_195.0).abs() < 100.0, "{d}");
    }

    #[test]
    fn reads_board_and_firmware_from_text() {
        let mut sink = SummarySink::new();
        for text in [
            "ArduCopter V4.7.0 (1511f271)",
            "ChibiOS: 4f34e217",
            "MatekH743 001C003B 32335106 35363935",
            "Frame: QUAD/X",
        ] {
            sink.on_text(text);
        }
        assert_eq!(
            sink.stats.firmware.as_deref(),
            Some("ArduCopter V4.7.0 (1511f271)")
        );
        assert_eq!(sink.stats.vehicle_kind.as_deref(), Some("copter"));
        assert_eq!(sink.stats.board.as_deref(), Some("MatekH743"));
        assert_eq!(
            sink.stats.board_uid.as_deref(),
            Some("001C003B3233510635363935")
        );
        assert_eq!(sink.stats.frame.as_deref(), Some("QUAD/X"));
    }

    #[test]
    fn gps_time_converts_to_utc() {
        // GPS week 2394, 380,000 s into the week = 2025-11-27 09:33:02 UTC (18 leap seconds).
        let week = 2394i64;
        let unix = GPS_EPOCH_UNIX_S + week * SECONDS_PER_WEEK + 380_000 - GPS_UTC_LEAP_S;
        assert_eq!(unix, 1_764_235_982);
    }

    #[test]
    fn preview_keeps_first_and_last_points() {
        let mut stats = FlightStats::default();
        for i in 0..1000 {
            stats.track.push(TrackPoint {
                t_us: i,
                lat: 36.0 + i as f64 * 1e-5,
                lon: -4.0,
                alt_m: 0.0,
                speed_ms: 0.0,
            });
        }
        let json = stats.track_preview_json().unwrap();
        let points: Vec<[f64; 2]> = serde_json::from_str(&json).unwrap();
        assert!(points.len() <= PREVIEW_POINTS + 1);
        assert_eq!(points[0], [36.0, -4.0]);
        assert_eq!(points.last().unwrap()[0], 36.00999);
    }
}
