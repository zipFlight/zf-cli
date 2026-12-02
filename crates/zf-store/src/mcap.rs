// SPDX-License-Identifier: AGPL-3.0-or-later
//! Exporting a flight as an MCAP file, for Foxglove and other tools that read it.
//!
//! This is `tools/ap2mcap.py` done from the library instead of from the log, so it works for
//! every autopilot the library reads. The file holds:
//!
//! - `/<autopilot>/<TYPE>`: every logged message type as JSON, for plots and raw inspection;
//! - `/gps` (`foxglove.LocationFix`), `/tf` (`foxglove.FrameTransform`, map to base_link) and
//!   `/log` (`foxglove.Log`), made from the firmware-neutral signals and events, for the map,
//!   3D and log panels;
//! - `/video/<name>` (`foxglove.CompressedVideo`), when asked for;
//! - attachments: the original log, the parameter file, the vehicle's parts list;
//! - metadata: `flight` (what the library knows about it) and `parameters`.
//!
//! Messages carry the time of day where the flight has one, else time from the start of the
//! log. Telemetry is written in time order across all types, so a player can load a stretch
//! of the flight without reading the rest.

use std::collections::{BTreeMap, BinaryHeap};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use arrow::array::{
    Array, ArrayRef, BooleanArray, Float32Array, Float64Array, Int16Array, Int64Array, ListArray,
    StringArray, UInt64Array,
};
use arrow::datatypes::{DataType, SchemaRef};
use base64::Engine;
use duckdb::params;
use parquet::arrow::arrow_reader::{ParquetRecordBatchReader, ParquetRecordBatchReaderBuilder};
use serde::{Deserialize, Serialize};
use zf_media::{CancelToken, FrameSpec, Tools};

use crate::Library;
use crate::catalog::sql_string;
use crate::error::{Result, StoreError};
use crate::mcap_file::McapWriter;
use crate::parquet_sink::TIME_COLUMN;
use crate::video::VideoRow;

/// What the user chose for an MCAP export. Everything has a default.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct McapOptions {
    /// Put the flight's videos in, encoded anew (at most 1280 wide). Needs ffmpeg, takes time
    /// and makes the file much larger.
    pub videos: bool,
    /// Attach the original log, when it can still be found.
    pub original_log: bool,
}

impl Default for McapOptions {
    fn default() -> Self {
        McapOptions {
            videos: false,
            original_log: true,
        }
    }
}

/// What an MCAP export made.
#[derive(Debug, Clone, Serialize)]
pub struct McapDone {
    pub path: String,
    pub bytes: u64,
    pub messages: u64,
    pub channels: usize,
    pub attachments: usize,
    pub video_frames: u64,
}

/// A message made ahead of writing: for the few typed channels.
struct Ready {
    t_us: i64,
    topic: usize,
    payload: Vec<u8>,
}

/// Everything needed to write a flight's MCAP file. Made by [`Library::plan_mcap`].
pub struct McapPlan {
    /// Topic prefix: the autopilot's name.
    autopilot: String,
    /// Message types with their files.
    telemetry: Vec<(String, PathBuf)>,
    /// Added to log time to get Unix time; 0 when the flight has no time of day.
    to_unix_us: i64,
    first_t_us: i64,
    ready: Vec<Ready>,
    /// Attachments as name, media type and where the bytes are.
    files: Vec<(String, &'static str, PathBuf)>,
    texts: Vec<(String, &'static str, String)>,
    flight: BTreeMap<String, String>,
    parameters: BTreeMap<String, String>,
    videos: Vec<VideoRow>,
}

const TYPED: [(&str, &str, &str); 3] = [
    (
        "/gps",
        "foxglove.LocationFix",
        r#"{"title":"foxglove.LocationFix","type":"object","properties":{"timestamp":{"type":"object","properties":{"sec":{"type":"integer"},"nsec":{"type":"integer"}}},"frame_id":{"type":"string"},"latitude":{"type":"number"},"longitude":{"type":"number"},"altitude":{"type":"number"}}}"#,
    ),
    (
        "/tf",
        "foxglove.FrameTransform",
        r#"{"title":"foxglove.FrameTransform","type":"object","properties":{"timestamp":{"type":"object","properties":{"sec":{"type":"integer"},"nsec":{"type":"integer"}}},"parent_frame_id":{"type":"string"},"child_frame_id":{"type":"string"},"translation":{"type":"object","properties":{"x":{"type":"number"},"y":{"type":"number"},"z":{"type":"number"}}},"rotation":{"type":"object","properties":{"x":{"type":"number"},"y":{"type":"number"},"z":{"type":"number"},"w":{"type":"number"}}}}}"#,
    ),
    (
        "/log",
        "foxglove.Log",
        r#"{"title":"foxglove.Log","type":"object","properties":{"timestamp":{"type":"object","properties":{"sec":{"type":"integer"},"nsec":{"type":"integer"}}},"level":{"type":"integer"},"message":{"type":"string"},"name":{"type":"string"},"file":{"type":"string"},"line":{"type":"integer"}}}"#,
    ),
];

const VIDEO_SCHEMA: &str = r#"{"title":"foxglove.CompressedVideo","type":"object","properties":{"timestamp":{"type":"object","properties":{"sec":{"type":"integer"},"nsec":{"type":"integer"}}},"frame_id":{"type":"string"},"data":{"type":"string","contentEncoding":"base64"},"format":{"type":"string"}}}"#;

/// `{"sec":..,"nsec":..}` for a time in Unix (or log) microseconds.
fn stamp(us: i64) -> String {
    let us = us.max(0);
    format!(
        r#"{{"sec":{},"nsec":{}}}"#,
        us / 1_000_000,
        us % 1_000_000 * 1000
    )
}

/// A column of a telemetry file, ready to be written as JSON values.
enum Column {
    Int(Int64Array),
    Unsigned(UInt64Array),
    F32(Float32Array),
    F64(Float64Array),
    Bool(BooleanArray),
    Text(StringArray),
    Shorts(ListArray),
    /// A kind of column this export does not know: written as null.
    Other,
}

fn column(array: &ArrayRef) -> Column {
    let cast = |to: &DataType| arrow::compute::cast(array, to).ok();
    let take = |a: Option<ArrayRef>| a;
    match array.data_type() {
        DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32 => take(cast(&DataType::Int64))
            .and_then(|a| a.as_any().downcast_ref::<Int64Array>().cloned())
            .map_or(Column::Other, Column::Int),
        DataType::UInt64 => array
            .as_any()
            .downcast_ref::<UInt64Array>()
            .cloned()
            .map_or(Column::Other, Column::Unsigned),
        DataType::Float32 => array
            .as_any()
            .downcast_ref::<Float32Array>()
            .cloned()
            .map_or(Column::Other, Column::F32),
        DataType::Float64 => array
            .as_any()
            .downcast_ref::<Float64Array>()
            .cloned()
            .map_or(Column::Other, Column::F64),
        DataType::Boolean => array
            .as_any()
            .downcast_ref::<BooleanArray>()
            .cloned()
            .map_or(Column::Other, Column::Bool),
        DataType::Utf8 => array
            .as_any()
            .downcast_ref::<StringArray>()
            .cloned()
            .map_or(Column::Other, Column::Text),
        DataType::List(_) => array
            .as_any()
            .downcast_ref::<ListArray>()
            .cloned()
            .map_or(Column::Other, Column::Shorts),
        _ => Column::Other,
    }
}

impl Column {
    fn write(&self, row: usize, out: &mut Vec<u8>) {
        // Writing into a Vec cannot fail.
        match self {
            Column::Int(a) if a.is_valid(row) => write!(out, "{}", a.value(row)).unwrap_or(()),
            Column::Unsigned(a) if a.is_valid(row) => write!(out, "{}", a.value(row)).unwrap_or(()),
            Column::F32(a) if a.is_valid(row) && a.value(row).is_finite() => {
                write!(out, "{}", a.value(row)).unwrap_or(())
            }
            Column::F64(a) if a.is_valid(row) && a.value(row).is_finite() => {
                write!(out, "{}", a.value(row)).unwrap_or(())
            }
            Column::Bool(a) if a.is_valid(row) => {
                out.extend_from_slice(if a.value(row) { b"true" } else { b"false" })
            }
            Column::Text(a) if a.is_valid(row) => {
                let _ = serde_json::to_writer(&mut *out, a.value(row));
            }
            Column::Shorts(a) if a.is_valid(row) => {
                let items = a.value(row);
                out.push(b'[');
                if let Some(values) = items.as_any().downcast_ref::<Int16Array>() {
                    for i in 0..values.len() {
                        if i > 0 {
                            out.push(b',');
                        }
                        if values.is_valid(i) {
                            write!(out, "{}", values.value(i)).unwrap_or(());
                        } else {
                            out.extend_from_slice(b"null");
                        }
                    }
                }
                out.push(b']');
            }
            _ => out.extend_from_slice(b"null"),
        }
    }
}

/// A JSON Schema that says what a message type's fields are.
fn json_schema(name: &str, schema: &SchemaRef) -> String {
    let mut properties = serde_json::Map::new();
    for field in schema.fields() {
        let kind = match field.data_type() {
            DataType::Utf8 => serde_json::json!({"type": "string"}),
            DataType::Boolean => serde_json::json!({"type": ["boolean", "null"]}),
            DataType::List(_) => {
                serde_json::json!({"type": "array", "items": {"type": ["number", "null"]}})
            }
            _ => serde_json::json!({"type": ["number", "null"]}),
        };
        properties.insert(field.name().clone(), kind);
    }
    serde_json::json!({"title": name, "type": "object", "properties": properties}).to_string()
}

/// One message type's file, read a batch at a time, with the next row to write.
struct Stream {
    reader: ParquetRecordBatchReader,
    channel: u16,
    /// `"name":` for every column, as it goes into the JSON.
    keys: Vec<Vec<u8>>,
    times: Option<Int64Array>,
    columns: Vec<Column>,
    row: usize,
    sequence: u32,
}

impl Stream {
    /// Loads the next batch when the current one is used up. False at the end of the file.
    fn fill(&mut self) -> Result<bool> {
        while self.times.as_ref().is_none_or(|t| self.row >= t.len()) {
            let Some(batch) = self.reader.next() else {
                return Ok(false);
            };
            let batch =
                batch.map_err(|err| StoreError::Invalid(format!("unreadable telemetry: {err}")))?;
            let time = batch
                .column_by_name(TIME_COLUMN)
                .and_then(|a| arrow::compute::cast(a, &DataType::Int64).ok())
                .and_then(|a| a.as_any().downcast_ref::<Int64Array>().cloned())
                .ok_or_else(|| StoreError::Invalid("a telemetry file has no time column".into()))?;
            self.columns = batch.columns().iter().map(column).collect();
            self.times = Some(time);
            self.row = 0;
        }
        Ok(true)
    }

    fn time(&self) -> i64 {
        self.times.as_ref().map_or(i64::MAX, |t| t.value(self.row))
    }

    fn write(&mut self, out: &mut Vec<u8>) {
        out.clear();
        out.push(b'{');
        for (i, (key, column)) in self.keys.iter().zip(&self.columns).enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(key);
            column.write(self.row, out);
        }
        out.push(b'}');
        self.row += 1;
        self.sequence = self.sequence.wrapping_add(1);
    }
}

fn invalid(err: impl std::fmt::Display) -> StoreError {
    StoreError::Invalid(format!("the MCAP file could not be written: {err}"))
}

/// Writes the file. `tools` are needed only when videos go in. `progress` gets the fraction
/// done. A failed or cancelled export leaves no file.
pub fn run_mcap(
    plan: McapPlan,
    output: &Path,
    tools: Option<&Tools>,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<McapDone> {
    let result = write_mcap(plan, output, tools, progress, cancel);
    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }
    result
}

fn write_mcap(
    plan: McapPlan,
    output: &Path,
    tools: Option<&Tools>,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<McapDone> {
    let file = BufWriter::with_capacity(1 << 20, std::fs::File::create(output)?);
    let library = format!("zipflight {}", env!("CARGO_PKG_VERSION"));
    let mut writer = McapWriter::new(file, &library)?;
    let ns = |t_us: i64| ((t_us + plan.to_unix_us).max(0) as u64) * 1000;

    // The typed channels, then one channel a message type.
    let mut typed = Vec::new();
    for (n, (topic, name, schema)) in TYPED.iter().enumerate() {
        let used = plan.ready.iter().any(|m| m.topic == n);
        typed.push(used.then(|| {
            let id = writer.add_schema(name, "jsonschema", schema.as_bytes());
            writer.add_channel(id, topic, "json")
        }));
    }
    let unreadable = |path: &Path, err: &dyn std::fmt::Display| {
        StoreError::Invalid(format!("{} is unreadable: {err}", path.display()))
    };
    let mut streams = Vec::new();
    let mut total_rows = plan.ready.len() as u64;
    for (name, path) in &plan.telemetry {
        let builder = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(path)?)
            .map_err(|err| unreadable(path, &err))?;
        total_rows += builder.metadata().file_metadata().num_rows().max(0) as u64;
        let schema = builder.schema().clone();
        let topic = format!("/{}/{name}", plan.autopilot);
        let id = writer.add_schema(name, "jsonschema", json_schema(name, &schema).as_bytes());
        let channel = writer.add_channel(id, &topic, "json");
        let keys = schema
            .fields()
            .iter()
            .map(|f| format!("{}:", serde_json::Value::String(f.name().clone())).into_bytes())
            .collect();
        let reader = builder
            .with_batch_size(8192)
            .build()
            .map_err(|err| unreadable(path, &err))?;
        streams.push(Stream {
            reader,
            channel,
            keys,
            times: None,
            columns: Vec::new(),
            row: 0,
            sequence: 0,
        });
    }

    // All of it in time order: always the stream whose next message is the earliest.
    let telemetry_share = if plan.videos.is_empty() { 0.97 } else { 0.35 };
    let mut heap = BinaryHeap::new();
    for (i, stream) in streams.iter_mut().enumerate() {
        if stream.fill()? {
            heap.push((std::cmp::Reverse(stream.time()), i));
        }
    }
    let mut ready = plan.ready.iter().peekable();
    let mut done = 0u64;
    let mut payload = Vec::with_capacity(1024);
    let mut typed_sequence = 0u32;
    loop {
        let next_stream = heap.peek().map(|(std::cmp::Reverse(t), _)| *t);
        let next_ready = ready.peek().map(|m| m.t_us);
        let from_ready = match (next_stream, next_ready) {
            (None, None) => break,
            (Some(a), Some(b)) => b <= a,
            (None, Some(_)) => true,
            (Some(_), None) => false,
        };
        if from_ready {
            let message = ready.next().expect("peeked");
            if let Some(channel) = typed[message.topic] {
                writer.message(channel, typed_sequence, ns(message.t_us), &message.payload)?;
                typed_sequence = typed_sequence.wrapping_add(1);
            }
        } else {
            let (std::cmp::Reverse(t_us), i) = heap.pop().expect("peeked");
            let stream = &mut streams[i];
            let (channel, sequence) = (stream.channel, stream.sequence);
            stream.write(&mut payload);
            writer.message(channel, sequence, ns(t_us), &payload)?;
            if stream.fill()? {
                heap.push((std::cmp::Reverse(stream.time()), i));
            }
        }
        done += 1;
        if done.is_multiple_of(4096) {
            if cancel.is_cancelled() {
                return Err(zf_media::MediaError::Cancelled.into());
            }
            progress((done as f64 / total_rows.max(1) as f64).min(1.0) * telemetry_share);
        }
    }

    // Videos, each in its own time order after the telemetry.
    let mut video_frames = 0u64;
    if let (false, Some(tools)) = (plan.videos.is_empty(), tools) {
        let schema = writer.add_schema(
            "foxglove.CompressedVideo",
            "jsonschema",
            VIDEO_SCHEMA.as_bytes(),
        );
        let whole: f64 = plan
            .videos
            .iter()
            .map(|v| v.duration_s)
            .sum::<f64>()
            .max(0.001);
        let mut before = 0.0;
        let mut topics: Vec<String> = Vec::new();
        for video in &plan.videos {
            let stem = video
                .name
                .as_deref()
                .and_then(|n| Path::new(n).file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "video".into());
            let clean: String = stem
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let mut topic = format!("/video/{clean}");
            let mut n = 2;
            while topics.contains(&topic) {
                topic = format!("/video/{clean}_{n}");
                n += 1;
            }
            topics.push(topic.clone());
            let channel = writer.add_channel(schema, &topic, "json");
            let fps = if video.fps.is_finite() && video.fps >= 1.0 {
                video.fps.min(60.0)
            } else {
                30.0
            };
            let pace = 1.0 + video.drift_ppm / 1e6;
            let spec = FrameSpec {
                fps,
                max_width: 1280,
                duration_s: video.duration_s,
            };
            let frame_id = topic.trim_start_matches('/').replace('/', "_");
            let mut failure: Option<StoreError> = None;
            let frames = zf_media::h264_frames(
                tools,
                Path::new(&video.proxy_path),
                spec,
                &mut |n, picture| {
                    let t_us = video.offset_us + (n as f64 / fps * pace * 1e6) as i64;
                    let message = format!(
                        r#"{{"timestamp":{},"frame_id":"{frame_id}","data":"{}","format":"h264"}}"#,
                        stamp(t_us + plan.to_unix_us),
                        base64::engine::general_purpose::STANDARD.encode(picture)
                    );
                    writer
                        .message(channel, n as u32, ns(t_us), message.as_bytes())
                        .map_err(|err| {
                            failure = Some(invalid(err));
                            zf_media::MediaError::Cancelled
                        })
                },
                &mut |f| {
                    progress(
                        telemetry_share
                            + (before + f * video.duration_s) / whole * (0.97 - telemetry_share),
                    )
                },
                cancel,
            );
            if let Some(err) = failure {
                return Err(err);
            }
            video_frames += frames?;
            before += video.duration_s;
        }
    }

    // Attachments and metadata.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let log_time = ns(plan.first_t_us);
    for (name, media_type, path) in &plan.files {
        let mut file = std::fs::File::open(path)?;
        let length = file.metadata()?.len();
        writer.attachment(name, media_type, log_time, now, length, &mut file)?;
    }
    for (name, media_type, text) in &plan.texts {
        let mut bytes = text.as_bytes();
        writer.attachment(
            name,
            media_type,
            log_time,
            now,
            text.len() as u64,
            &mut bytes,
        )?;
    }
    for (name, metadata) in [("flight", &plan.flight), ("parameters", &plan.parameters)] {
        if !metadata.is_empty() {
            writer.metadata(name, metadata)?;
        }
    }
    let (file, written) = writer.finish()?;
    drop(file);
    progress(1.0);
    Ok(McapDone {
        path: output.to_string_lossy().into_owned(),
        bytes: std::fs::metadata(output)?.len(),
        messages: written.messages,
        channels: written.channels,
        attachments: written.attachments,
        video_frames,
    })
}

impl Library {
    /// Reads what an MCAP export of a flight needs.
    pub fn plan_mcap(&self, flight_id: &str, options: &McapOptions) -> Result<McapPlan> {
        let detail = self
            .flight(flight_id)?
            .ok_or_else(|| StoreError::Invalid("this flight is no longer in the library".into()))?;
        let conn = self.catalog().connection();
        let flight_dir = self.root().join(&detail.row.dir);
        let to_unix_us: i64 = conn.query_row(
            "SELECT coalesce(utc_offset_us, epoch_us(start_utc) - first_t_us, 0) FROM flights WHERE flight_id = ?",
            params![flight_id],
            |r| r.get(0),
        )?;

        // Every message type that was stored, without the reduced copies made for plotting.
        let mut telemetry = Vec::new();
        if let Ok(entries) = std::fs::read_dir(flight_dir.join("telemetry")) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(kind) = name
                    .strip_suffix(".parquet")
                    .filter(|k| !k.ends_with(".l1"))
                {
                    telemetry.push((kind.to_string(), entry.path()));
                }
            }
        }
        telemetry.sort();
        if telemetry.is_empty() {
            return Err(StoreError::Invalid(
                "this flight's telemetry is not in the library; import its log again".into(),
            ));
        }

        // Position and attitude for the map and 3D panels, from the firmware-neutral signals.
        let mut ready = Vec::new();
        let signals = flight_dir.join("canonical").join("signals.parquet");
        if signals.is_file() {
            let sql = format!(
                "SELECT {TIME_COLUMN}, lat, lon, alt_msl, alt_rel, roll, pitch, yaw
                 FROM read_parquet({}) ORDER BY {TIME_COLUMN}",
                sql_string(&signals.to_string_lossy())
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            // Local east, north, up in metres around the first position.
            let mut origin: Option<(f64, f64, f64)> = None;
            let mut place = (0.0, 0.0, 0.0);
            while let Some(r) = rows.next()? {
                let t_us: i64 = r.get(0)?;
                let value = |n: usize| -> duckdb::Result<Option<f64>> {
                    Ok(r.get::<_, Option<f64>>(n)?.filter(|v| v.is_finite()))
                };
                let (lat, lon, alt_msl, alt_rel) = (value(1)?, value(2)?, value(3)?, value(4)?);
                let at = stamp(t_us + to_unix_us);
                if let (Some(lat), Some(lon)) = (lat, lon)
                    && (lat.abs() > 1e-6 || lon.abs() > 1e-6)
                {
                    let alt = alt_msl.or(alt_rel).unwrap_or(0.0);
                    ready.push(Ready {
                        t_us,
                        topic: 0,
                        payload: format!(
                            r#"{{"timestamp":{at},"frame_id":"gps","latitude":{lat},"longitude":{lon},"altitude":{alt}}}"#
                        )
                        .into_bytes(),
                    });
                    let (lat0, lon0, alt0) = *origin.get_or_insert((lat, lon, alt));
                    const EARTH_M: f64 = 6_378_137.0;
                    place = (
                        (lon - lon0).to_radians() * EARTH_M * lat0.to_radians().cos(),
                        (lat - lat0).to_radians() * EARTH_M,
                        alt_rel.unwrap_or(alt - alt0),
                    );
                }
                if let (Some(roll), Some(pitch), Some(yaw)) = (value(5)?, value(6)?, value(7)?) {
                    // Autopilots give attitude nose-right-down against north-east-down; the
                    // 3D panel wants nose-left-up against east-north-up.
                    let (r, p, y) = (
                        roll.to_radians(),
                        -pitch.to_radians(),
                        (90.0 - yaw).to_radians(),
                    );
                    let ((sr, cr), (sp, cp), (sy, cy)) = (
                        (r / 2.0).sin_cos(),
                        (p / 2.0).sin_cos(),
                        (y / 2.0).sin_cos(),
                    );
                    let (qx, qy, qz, qw) = (
                        sr * cp * cy - cr * sp * sy,
                        cr * sp * cy + sr * cp * sy,
                        cr * cp * sy - sr * sp * cy,
                        cr * cp * cy + sr * sp * sy,
                    );
                    ready.push(Ready {
                        t_us,
                        topic: 1,
                        payload: format!(
                            r#"{{"timestamp":{at},"parent_frame_id":"map","child_frame_id":"base_link","translation":{{"x":{},"y":{},"z":{}}},"rotation":{{"x":{qx},"y":{qy},"z":{qz},"w":{qw}}}}}"#,
                            place.0, place.1, place.2
                        )
                        .into_bytes(),
                    });
                }
            }
        }
        // Events for the log panel.
        for event in self.catalog().events(flight_id, 0)? {
            let t_us = detail.first_t_us + (event.t_s * 1e6) as i64;
            // Foxglove's levels: 2 info, 3 warning, 4 error, 5 fatal.
            let level = match event.severity {
                i if i <= 1 => 2,
                2 => 3,
                3 => 4,
                _ => 5,
            };
            let text = event.text.clone().unwrap_or_else(|| event.kind.clone());
            ready.push(Ready {
                t_us,
                topic: 2,
                payload: format!(
                    r#"{{"timestamp":{},"level":{level},"message":{},"name":{},"file":"","line":0}}"#,
                    stamp(t_us + to_unix_us),
                    serde_json::Value::String(text),
                    serde_json::Value::String(event.kind.clone())
                )
                .into_bytes(),
            });
        }
        ready.sort_by_key(|m| m.t_us);

        // Attachments: the original log, the parameters, the vehicle's parts list.
        let mut files = Vec::new();
        let mut texts = Vec::new();
        if options.original_log {
            let mut stmt = conn.prepare(
                "SELECT rel_path, orig_path, orig_name FROM files WHERE flight_id = ? AND role = 'log'",
            )?;
            let mut rows = stmt.query(params![flight_id])?;
            while let Some(r) = rows.next()? {
                let (rel, orig, name): (Option<String>, Option<String>, Option<String>) =
                    (r.get(0)?, r.get(1)?, r.get(2)?);
                let path = rel
                    .map(|rel| flight_dir.join(rel))
                    .filter(|p| p.is_file())
                    .or(orig.map(PathBuf::from).filter(|p| p.is_file()));
                if let Some(path) = path {
                    let name = name.unwrap_or_else(|| "flight.log".into());
                    files.push((name, "application/octet-stream", path));
                }
            }
        }
        let mut parameters = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(flight_dir.join("params.param")) {
            for line in text.lines().filter(|l| !l.starts_with('#')) {
                if let Some((name, value)) = line.split_once(',') {
                    parameters.insert(name.trim().to_string(), value.trim().to_string());
                }
            }
            texts.push((format!("{flight_id}.param"), "text/plain", text));
        }
        if let Some(vehicle_id) = &detail.row.vehicle_id {
            let parts: Option<String> = conn
                .query_row(
                    "SELECT components FROM vehicles WHERE vehicle_id = ?",
                    params![vehicle_id],
                    |r| r.get(0),
                )
                .unwrap_or(None);
            if let Some(parts) = parts {
                texts.push(("vehicle_components.json".into(), "application/json", parts));
            }
        }

        let mut flight = BTreeMap::new();
        let mut put = |key: &str, value: Option<String>| {
            if let Some(value) = value.filter(|v| !v.is_empty()) {
                flight.insert(key.to_string(), value);
            }
        };
        put("flight_id", Some(flight_id.to_string()));
        put("title", detail.row.title.clone());
        put("vehicle", detail.row.vehicle.clone());
        put("start_utc", detail.row.start_utc.clone());
        put("duration_s", Some(format!("{:.1}", detail.row.duration_s)));
        put("firmware", detail.firmware.clone());
        put("autopilot", detail.autopilot.clone());
        put("location", detail.row.location.clone());
        put("notes", detail.notes.clone());
        put("tags", Some(detail.row.tags.join(", ")));
        put(
            "time",
            Some(
                if to_unix_us != 0 {
                    "UTC"
                } else {
                    "from the start of the log (the flight has no time of day)"
                }
                .into(),
            ),
        );
        put(
            "converter",
            Some(format!("zipflight {}", env!("CARGO_PKG_VERSION"))),
        );

        let autopilot = detail
            .autopilot
            .clone()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "telemetry".into())
            .to_lowercase();
        Ok(McapPlan {
            autopilot,
            telemetry,
            to_unix_us,
            first_t_us: detail.first_t_us,
            ready,
            files,
            texts,
            flight,
            parameters,
            videos: if options.videos {
                self.videos(flight_id)?
            } else {
                Vec::new()
            },
        })
    }

    /// Plans and writes in one call. For the command line and tests.
    pub fn export_mcap(
        &self,
        flight_id: &str,
        options: &McapOptions,
        output: &Path,
        progress: &mut dyn FnMut(f64),
        cancel: &CancelToken,
    ) -> Result<McapDone> {
        let tools = if options.videos {
            Some(Tools::find()?)
        } else {
            None
        };
        let plan = self.plan_mcap(flight_id, options)?;
        run_mcap(plan, output, tools.as_ref(), progress, cancel)
    }
}
