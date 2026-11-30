// SPDX-License-Identifier: AGPL-3.0-or-later
//! PX4 ULog (`.ulg`) reader, built on the `px4-ulog` crate (decision 0003).
//!
//! The crate does the format work: nested message definitions, appended crash data, recovery
//! of the readable part of a cut-off log. This module turns its callbacks into the
//! [`MessageSink`] stream and derives events from what PX4 logs.
//!
//! How ULog maps onto the common model:
//!
//! - One message type per topic (`vehicle_attitude`). Several instances of a topic share that
//!   type; the instance number is the added first column `multi_id`.
//! - Fields are flattened: `q[0]`, `esc[1].esc_rpm`. `char` arrays become one text column.
//!   `timestamp` becomes the message time and is not repeated as a column; padding is dropped.
//! - ULog carries no units.
//! - Events: log lines become text events; flight mode, arming and failsafe come from changes
//!   in `vehicle_status`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use px4_ulog::stream_parser::file_reader::LogParser;
use px4_ulog::stream_parser::model::{
    DataMessage, FlattenedFieldType, InfoMessage, LoggedStringMessage, ParameterMessage,
    TaggedLoggedStringMessage,
};
use zf_model::{
    Error, Event, EventKind, FieldSchema, FieldType, LogKind, MsgSchema, Result, Severity, TimeUs,
    Value,
};

use crate::{CancelToken, LogSource, LogSummary, MessageSink};

/// Name of the added column that holds a topic's instance number.
pub const INSTANCE_FIELD: &str = "multi_id";
/// Bytes handed to the parser between two cancellation checks.
const CHUNK: usize = 1 << 20;

/// A PX4 ULog held in memory.
pub struct Px4Log {
    data: Vec<u8>,
}

impl Px4Log {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self::from_bytes(std::fs::read(path)?))
    }

    pub fn from_bytes(data: Vec<u8>) -> Self {
        Px4Log { data }
    }
}

impl LogSource for Px4Log {
    fn kind(&self) -> LogKind {
        LogKind::Px4Ulog
    }

    fn read(&mut self, sink: &mut dyn MessageSink, cancel: &CancelToken) -> Result<LogSummary> {
        if crate::probe_bytes(&self.data) != Some(LogKind::Px4Ulog) {
            return Err(Error::UnsupportedFormat("not a PX4 ULog".into()));
        }
        let state = RefCell::new(State::new(sink));
        let (damaged, logging_start) = {
            let mut on_data = |m: &DataMessage| state.borrow_mut().data(m);
            let mut on_text = |m: &LoggedStringMessage| {
                state
                    .borrow_mut()
                    .text(m.timestamp, m.log_level, m.logged_message);
            };
            let mut on_tagged = |m: &TaggedLoggedStringMessage| {
                state
                    .borrow_mut()
                    .text(m.timestamp, m.log_level, m.logged_message);
            };
            let mut on_param = |m: &ParameterMessage| {
                let (name, value) = match m {
                    ParameterMessage::Float(name, v, _) => (*name, f64::from(*v)),
                    ParameterMessage::Int32(name, v, _) => (*name, f64::from(*v)),
                };
                let mut state = state.borrow_mut();
                let result = state.sink.param(name, value);
                state.keep(result);
            };
            let mut on_info = |m: &InfoMessage| state.borrow_mut().info(m);

            let mut parser = LogParser::default();
            parser.set_data_message_callback(&mut on_data);
            parser.set_logged_string_message_callback(&mut on_text);
            parser.set_tagged_logged_string_message_callback(&mut on_tagged);
            parser.set_parameter_message_callback(&mut on_param);
            parser.set_info_message_callback(&mut on_info);
            let damaged = drive(&mut parser, &self.data, cancel, &state)?;
            (damaged, parser.timestamp() as TimeUs)
        };
        let mut state = state.into_inner();
        if let Some(err) = state.error.take() {
            return Err(err);
        }
        // The log proper begins when logging started. Topics are written with the time of
        // their last update, which for rarely updated ones can be long before that.
        if logging_start > 0 && logging_start <= state.summary.last_t_us {
            state.summary.first_t_us = logging_start;
        }
        state.finish(damaged)?;
        Ok(state.summary)
    }
}

/// Feeds the whole file to the parser: the main section, then any appended sections (PX4
/// appends crash dumps to a finished log). Returns a description when the data section ends
/// in a record that cannot be read; everything before it has been delivered.
fn drive(
    parser: &mut LogParser,
    data: &[u8],
    cancel: &CancelToken,
    state: &RefCell<State>,
) -> Result<Option<String>> {
    let feed = |parser: &mut LogParser, from: usize, to: usize| -> Result<Option<String>> {
        let mut pos = from;
        while pos < to {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if state.borrow().error.is_some() {
                return Ok(None); // the sink failed; the caller reports it
            }
            let end = (pos + CHUNK).min(to);
            if let Err(err) = parser.consume_bytes(&data[pos..end]) {
                return if parser.in_data() {
                    Ok(Some(err.description))
                } else {
                    Err(Error::Corrupt {
                        offset: pos as u64,
                        reason: err.description,
                    })
                };
            }
            pos = end;
        }
        Ok(None)
    };

    // The offsets of appended sections are in the header. Go byte by byte until it is read,
    // so that nothing beyond the main section is taken for main data.
    let mut pos = 0;
    while pos < data.len() && !parser.header_complete() {
        if let Err(err) = parser.consume_bytes(&data[pos..pos + 1]) {
            return Err(Error::Corrupt {
                offset: pos as u64,
                reason: err.description,
            });
        }
        pos += 1;
    }
    let appended: Vec<usize> = parser
        .appended_offsets()
        .iter()
        .filter(|o| **o != 0)
        .map(|o| (*o as usize).min(data.len()))
        .collect();
    let main_end = appended.first().copied().unwrap_or(data.len()).max(pos);
    if let Some(damage) = feed(parser, pos, main_end)? {
        return Ok(Some(damage));
    }
    for (i, start) in appended.iter().enumerate() {
        let end = appended.get(i + 1).copied().unwrap_or(data.len());
        parser.clear_leftover();
        if let Some(damage) = feed(parser, *start, end.max(*start))? {
            return Ok(Some(damage));
        }
    }
    Ok(None)
}

/// How to read one column of a topic from a data message.
enum Column {
    Scalar(FlattenedFieldType, usize),
    /// A `char` array: offset and length.
    Text(usize, usize),
}

/// A topic as announced to the sink.
struct Topic {
    columns: Vec<Column>,
    /// Bytes a message must have for every column to be readable.
    min_len: usize,
    watch: Watch,
}

/// Topics the reader looks into for events and vehicle facts.
#[derive(Clone, Copy, PartialEq)]
enum Watch {
    None,
    /// `vehicle_status`: offsets of the fields of interest, where the log has them.
    Status {
        nav: Option<usize>,
        arming: Option<usize>,
        failsafe: Option<usize>,
        system: Option<usize>,
    },
}

struct State<'a> {
    sink: &'a mut dyn MessageSink,
    /// First error returned by the sink. Callbacks cannot return one, so it is kept here.
    error: Option<Error>,
    summary: LogSummary,
    /// Topic name to schema id; the id indexes `topics`.
    ids: HashMap<String, u16>,
    topics: Vec<Topic>,
    /// ULog message id (one per topic instance) to topic.
    by_msg_id: HashMap<u16, u16>,
    values: Vec<Value>,
    last_t: TimeUs,
    seen_time: bool,
    info: BTreeMap<String, String>,
    nav_state: Option<u8>,
    armed: Option<bool>,
    failsafe: Option<bool>,
    system_type: Option<u8>,
}

impl<'a> State<'a> {
    fn new(sink: &'a mut dyn MessageSink) -> Self {
        State {
            sink,
            error: None,
            summary: LogSummary::default(),
            ids: HashMap::new(),
            topics: Vec::new(),
            by_msg_id: HashMap::new(),
            values: Vec::new(),
            last_t: 0,
            seen_time: false,
            info: BTreeMap::new(),
            nav_state: None,
            armed: None,
            failsafe: None,
            system_type: None,
        }
    }

    fn keep(&mut self, result: Result<()>) {
        if let Err(err) = result
            && self.error.is_none()
        {
            self.error = Some(err);
        }
    }

    fn time(&mut self, t: TimeUs) {
        if !self.seen_time || t < self.summary.first_t_us {
            self.summary.first_t_us = t;
        }
        self.seen_time = true;
        self.summary.last_t_us = self.summary.last_t_us.max(t);
        self.last_t = t;
    }

    /// Announces a topic to the sink the first time one of its messages arrives.
    fn topic_for(&mut self, m: &DataMessage) -> u16 {
        if let Some(id) = self.by_msg_id.get(&m.msg_id) {
            return *id;
        }
        let name = m.flattened_format.message_name();
        let id = match self.ids.get(name) {
            Some(id) => *id,
            None => {
                let id = self.topics.len() as u16;
                let (schema, topic) = describe(id, m);
                let result = self.sink.schema(&schema);
                self.keep(result);
                self.ids.insert(name.to_string(), id);
                self.topics.push(topic);
                id
            }
        };
        self.by_msg_id.insert(m.msg_id, id);
        id
    }

    fn data(&mut self, m: &DataMessage) {
        if self.error.is_some() {
            return;
        }
        let id = self.topic_for(m);
        let topic = &self.topics[usize::from(id)];
        if m.data.len() < topic.min_len {
            self.summary.skipped_bytes += m.data.len() as u64 + 3;
            return;
        }
        // A zero timestamp means "not set" (PX4 logs some topics before their first update);
        // such a message takes the time of the one before it.
        let t = m
            .flattened_format
            .timestamp_field
            .as_ref()
            .map(|f| f.parse_timestamp(m.data) as TimeUs)
            .filter(|t| *t > 0);
        let instance = m.multi_id.value();
        self.values.clear();
        self.values.push(Value::UInt(u64::from(instance)));
        for column in &topic.columns {
            self.values.push(read(column, m.data));
        }
        let watch = topic.watch;
        if let Some(t) = t {
            self.time(t);
        }
        let t_us = self.last_t;
        self.summary.messages += 1;
        let result = self.sink.message(id, t_us, Some(instance), &self.values);
        self.keep(result);
        if let Watch::Status {
            nav,
            arming,
            failsafe,
            system,
        } = watch
            && instance == 0
        {
            let byte = |offset: Option<usize>| offset.map(|o| m.data[o]);
            self.status(t_us, byte(nav), byte(arming), byte(failsafe), byte(system));
        }
    }

    /// Turns changes in `vehicle_status` into events.
    fn status(
        &mut self,
        t_us: TimeUs,
        nav: Option<u8>,
        arming: Option<u8>,
        failsafe: Option<u8>,
        system: Option<u8>,
    ) {
        if self.system_type.is_none() {
            self.system_type = system;
        }
        if let Some(nav) = nav
            && self.nav_state != Some(nav)
        {
            self.nav_state = Some(nav);
            let name = nav_state_name(nav);
            let code = format!("mode.{}", name.to_lowercase().replace(' ', "_"));
            self.emit(
                t_us,
                EventKind::Mode,
                Severity::Info,
                Some(code),
                name.to_string(),
            );
        }
        if let Some(arming) = arming {
            let armed = arming == ARMING_STATE_ARMED;
            if self.armed != Some(armed) {
                // A log that starts disarmed needs no "disarmed" event at its first sample.
                if armed {
                    self.emit(
                        t_us,
                        EventKind::Arm,
                        Severity::Info,
                        Some("arm".into()),
                        "Armed".into(),
                    );
                } else if self.armed.is_some() {
                    self.emit(
                        t_us,
                        EventKind::Disarm,
                        Severity::Info,
                        Some("disarm".into()),
                        "Disarmed".into(),
                    );
                }
                self.armed = Some(armed);
            }
        }
        if let Some(failsafe) = failsafe {
            let active = failsafe != 0;
            if self.failsafe != Some(active) {
                if active {
                    self.emit(
                        t_us,
                        EventKind::Failsafe,
                        Severity::Warning,
                        Some("failsafe".into()),
                        "Failsafe".into(),
                    );
                } else if self.failsafe.is_some() {
                    self.emit(
                        t_us,
                        EventKind::Failsafe,
                        Severity::Info,
                        Some("failsafe".into()),
                        "Failsafe cleared".into(),
                    );
                }
                self.failsafe = Some(active);
            }
        }
    }

    fn emit(
        &mut self,
        t_us: TimeUs,
        kind: EventKind,
        severity: Severity,
        code: Option<String>,
        text: String,
    ) {
        let event = Event {
            t_us,
            kind,
            severity,
            code,
            text,
            user_made: false,
        };
        let result = self.sink.event(&event);
        self.keep(result);
    }

    /// A line PX4 printed to its log. Levels follow syslog: 0 emergency to 7 debug, as digits.
    fn text(&mut self, timestamp: u64, level: u8, text: &str) {
        let severity = match level {
            b'0'..=b'3' => Severity::Error,
            b'4' => Severity::Warning,
            b'5' => Severity::Notice,
            _ => Severity::Info,
        };
        let t_us = timestamp as TimeUs;
        self.time(t_us);
        self.emit(
            t_us,
            EventKind::Message,
            severity,
            None,
            text.trim().to_string(),
        );
    }

    fn info(&mut self, m: &InfoMessage) {
        let value = if m.type_str.starts_with("char[") {
            String::from_utf8_lossy(m.value)
                .trim_end_matches('\0')
                .to_string()
        } else {
            match (m.type_str, m.value) {
                ("uint32_t", [a, b, c, d, ..]) => u32::from_le_bytes([*a, *b, *c, *d]).to_string(),
                ("int32_t", [a, b, c, d, ..]) => i32::from_le_bytes([*a, *b, *c, *d]).to_string(),
                _ => return,
            }
        };
        self.info.insert(m.key.to_string(), value);
    }

    /// Reports what is only known once the whole log has been read.
    fn finish(&mut self, damaged: Option<String>) -> Result<()> {
        let version = self
            .info
            .get("ver_sw_release")
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v != 0);
        let hash = self.info.get("ver_sw").map(|h| &h[..h.len().min(8)]);
        let name = self.info.get("sys_name").map_or("PX4", String::as_str);
        let firmware = match (version, hash) {
            (Some(v), Some(h)) => Some(format!("{name} {} ({h})", release_name(v))),
            (Some(v), None) => Some(format!("{name} {}", release_name(v))),
            (None, Some(h)) => Some(format!("{name} ({h})")),
            (None, None) => None,
        };
        if let Some(firmware) = firmware {
            self.sink.info("firmware", &firmware)?;
        }
        if let Some(board) = self.info.get("ver_hw") {
            self.sink.info("board", board)?;
        }
        if let Some(uid) = self.info.get("sys_uuid") {
            self.sink.info("board_uid", uid)?;
        }
        if let Some((kind, frame)) = self.system_type.and_then(vehicle_of_mav_type) {
            self.sink.info("vehicle_kind", kind)?;
            self.sink.info("frame", frame)?;
        }
        if let Some(reason) = damaged {
            let text = format!(
                "The log ends in a record that cannot be read; later data is missing ({reason})"
            );
            let event = Event {
                t_us: self.summary.last_t_us,
                kind: EventKind::Message,
                severity: Severity::Warning,
                code: Some("log.damaged".into()),
                text,
                user_made: false,
            };
            self.sink.event(&event)?;
        }
        Ok(())
    }
}

/// Builds the schema and the reading plan of a topic from its flattened format.
fn describe(id: u16, m: &DataMessage) -> (MsgSchema, Topic) {
    let format = m.flattened_format;
    let mut fields = vec![FieldSchema {
        name: INSTANCE_FIELD.into(),
        dtype: FieldType::U8,
        unit: None,
    }];
    let mut columns = Vec::new();
    let mut min_len = 0;
    let flat = &format.fields;
    let mut i = 0;
    while i < flat.len() {
        let field = &flat[i];
        let name = field.flattened_field_name.as_str();
        let offset = usize::from(field.offset);
        let width = width_of(&field.field_type);
        i += 1;
        // The last path segment decides: `esc[0]._padding0[1]` is padding too.
        let leaf = name.rsplit('.').next().unwrap_or(name);
        if leaf.starts_with("_padding") || name == "timestamp" {
            continue;
        }
        if field.field_type == FlattenedFieldType::Char
            && let Some(base) = name.strip_suffix("[0]")
        {
            // Gather `text[0]`, `text[1]`, ... into one text column.
            let mut len = 1;
            while i < flat.len()
                && flat[i].field_type == FlattenedFieldType::Char
                && flat[i].flattened_field_name == format!("{base}[{len}]")
                && usize::from(flat[i].offset) == offset + len
            {
                len += 1;
                i += 1;
            }
            fields.push(FieldSchema {
                name: base.to_string(),
                dtype: FieldType::Str,
                unit: None,
            });
            columns.push(Column::Text(offset, len));
            min_len = min_len.max(offset + len);
            continue;
        }
        fields.push(FieldSchema {
            name: name.to_string(),
            dtype: type_of(&field.field_type),
            unit: None,
        });
        columns.push(Column::Scalar(field.field_type.clone(), offset));
        min_len = min_len.max(offset + width);
    }
    if let Some(t) = &format.timestamp_field {
        min_len = min_len.max(usize::from(t.offset) + 8);
    }
    let byte_field = |wanted: &str| {
        flat.iter()
            .find(|f| f.flattened_field_name == wanted && width_of(&f.field_type) == 1)
            .map(|f| usize::from(f.offset))
    };
    let watch = if format.message_name() == "vehicle_status" {
        Watch::Status {
            nav: byte_field("nav_state"),
            arming: byte_field("arming_state"),
            failsafe: byte_field("failsafe"),
            system: byte_field("system_type"),
        }
    } else {
        Watch::None
    };
    let schema = MsgSchema {
        id,
        name: format.message_name().to_string(),
        fields,
        instance_field: Some(INSTANCE_FIELD.into()),
    };
    (
        schema,
        Topic {
            columns,
            min_len,
            watch,
        },
    )
}

fn width_of(t: &FlattenedFieldType) -> usize {
    use FlattenedFieldType::*;
    match t {
        Int8 | UInt8 | Bool | Char => 1,
        Int16 | UInt16 => 2,
        Int32 | UInt32 | Float => 4,
        Int64 | UInt64 | Double => 8,
    }
}

fn type_of(t: &FlattenedFieldType) -> FieldType {
    use FlattenedFieldType::*;
    match t {
        Int8 => FieldType::I8,
        UInt8 => FieldType::U8,
        Int16 => FieldType::I16,
        UInt16 => FieldType::U16,
        Int32 => FieldType::I32,
        UInt32 => FieldType::U32,
        Int64 => FieldType::I64,
        UInt64 => FieldType::U64,
        Float => FieldType::F32,
        Double => FieldType::F64,
        Bool => FieldType::Bool,
        Char => FieldType::Str,
    }
}

fn read(column: &Column, data: &[u8]) -> Value {
    use FlattenedFieldType::*;
    fn bytes<const N: usize>(data: &[u8], offset: usize) -> [u8; N] {
        let mut out = [0u8; N];
        out.copy_from_slice(&data[offset..offset + N]);
        out
    }
    match column {
        Column::Text(offset, len) => {
            let raw = &data[*offset..offset + len];
            let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
            Value::Str(String::from_utf8_lossy(&raw[..end]).into_owned())
        }
        Column::Scalar(t, o) => match t {
            Int8 => Value::Int(i64::from(data[*o] as i8)),
            UInt8 => Value::UInt(u64::from(data[*o])),
            Int16 => Value::Int(i64::from(i16::from_le_bytes(bytes(data, *o)))),
            UInt16 => Value::UInt(u64::from(u16::from_le_bytes(bytes(data, *o)))),
            Int32 => Value::Int(i64::from(i32::from_le_bytes(bytes(data, *o)))),
            UInt32 => Value::UInt(u64::from(u32::from_le_bytes(bytes(data, *o)))),
            Int64 => Value::Int(i64::from_le_bytes(bytes(data, *o))),
            UInt64 => Value::UInt(u64::from_le_bytes(bytes(data, *o))),
            Float => Value::Float(f64::from(f32::from_le_bytes(bytes(data, *o)))),
            Double => Value::Float(f64::from_le_bytes(bytes(data, *o))),
            Bool => Value::Bool(data[*o] != 0),
            Char => Value::Str((data[*o] as char).to_string()),
        },
    }
}

/// `vehicle_status.arming_state` value for "armed", unchanged across PX4 versions.
const ARMING_STATE_ARMED: u8 = 2;

/// Display name of `vehicle_status.nav_state`. The numbers in use are stable across PX4
/// versions; retired ones keep their old meaning for old logs.
fn nav_state_name(state: u8) -> &'static str {
    match state {
        0 => "Manual",
        1 => "Altitude",
        2 => "Position",
        3 => "Mission",
        4 => "Hold",
        5 => "Return",
        6 => "Position Slow",
        8 => "RC Recovery",
        9 => "Return to Groundstation",
        10 => "Acro",
        12 => "Descend",
        13 => "Termination",
        14 => "Offboard",
        15 => "Stabilized",
        16 => "Rattitude",
        17 => "Takeoff",
        18 => "Land",
        19 => "Follow Target",
        20 => "Precision Land",
        21 => "Orbit",
        22 => "VTOL Takeoff",
        23..=30 => "External Mode",
        _ => "Unknown",
    }
}

/// `v1.14.0` from the packed release number; pre-releases get their kind appended.
fn release_name(packed: u32) -> String {
    let [major, minor, patch, kind] = packed.to_be_bytes();
    let suffix = match kind {
        255 => String::new(),
        192..=254 => format!("-rc{}", kind - 192),
        128..=191 => format!("-beta{}", kind - 128),
        64..=127 => format!("-alpha{}", kind - 64),
        _ => "-dev".to_string(),
    };
    format!("v{major}.{minor}.{patch}{suffix}")
}

/// Vehicle kind and frame name for a MAVLink vehicle type number.
fn vehicle_of_mav_type(mav_type: u8) -> Option<(&'static str, &'static str)> {
    Some(match mav_type {
        1 => ("plane", "Fixed wing"),
        2 => ("copter", "Quadrotor"),
        3 => ("copter", "Coaxial"),
        4 => ("copter", "Helicopter"),
        10 => ("rover", "Ground rover"),
        11 => ("rover", "Boat"),
        12 => ("sub", "Submarine"),
        13 => ("copter", "Hexarotor"),
        14 => ("copter", "Octorotor"),
        15 => ("copter", "Tricopter"),
        19..=25 => ("vtol", "VTOL"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_numbers_read_as_versions() {
        assert_eq!(release_name(17498624), "v1.11.2-dev"); // 0x010B0200, from a real log
        assert_eq!(release_name(0x010B02C1), "v1.11.2-rc1");
        assert_eq!(release_name(0x010E00FF), "v1.14.0");
        assert_eq!(release_name(0x010F0080), "v1.15.0-beta0");
        assert_eq!(release_name(0x010F0000), "v1.15.0-dev");
    }

    #[test]
    fn mode_names_and_codes() {
        assert_eq!(nav_state_name(2), "Position");
        assert_eq!(nav_state_name(18), "Land");
        assert_eq!(nav_state_name(200), "Unknown");
    }

    #[test]
    fn rejects_other_files() {
        let mut log = Px4Log::from_bytes(b"not a ulog at all".to_vec());
        let mut sink = crate::inspect::Inspection::default();
        let err = log.read(&mut sink, &CancelToken::new()).unwrap_err();
        assert_eq!(err.code(), "ingest.unsupported_format");
    }
}
