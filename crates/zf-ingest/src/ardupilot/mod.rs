// SPDX-License-Identifier: AGPL-3.0-or-later
//! ArduPilot DataFlash (`.bin`) parser.
//!
//! The format is self-describing: `FMT` records define every message type, and `FMTU`, `UNIT`
//! and `MULT` records add units. Values come out as ArduPilot tools show them: scaled types
//! (`c`, `C`, `e`, `E`, `L`) are converted, everything else is as logged.
//!
//! Corruption handling: a message is accepted only when it is followed by another message header
//! or by the end of the file. Bytes that fail this test are skipped one at a time until the
//! stream lines up again. See docs/decisions/0003-log-parsers.md.

mod tables;

use std::collections::HashMap;
use std::path::Path;

use zf_model::{
    Error, Event, EventKind, FieldSchema, FieldType, LogKind, MsgSchema, Result, Severity, TimeUs,
    Value,
};

use crate::{CancelToken, LogSource, LogSummary, MessageSink};
use tables::{ErrClass, Vehicle};

const HEAD1: u8 = 0xA3;
const HEAD2: u8 = 0x95;
const FMT_ID: u8 = 0x80;
const FMT_LEN: usize = 89;
const HEADER_LEN: usize = 3;
/// Check the cancel flag once per this many messages.
const CANCEL_INTERVAL: u64 = 1 << 16;

/// On-disk encoding of one field.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F16,
    F32,
    F64,
    /// Integer stored in hundredths.
    CentiI16,
    CentiU16,
    CentiI32,
    CentiU32,
    /// Latitude or longitude in 1e-7 degrees.
    LatLon,
    Str(usize),
    I16Array,
}

impl Kind {
    fn from_char(c: u8) -> Option<Kind> {
        Some(match c {
            b'b' => Kind::I8,
            b'B' | b'M' => Kind::U8,
            b'h' => Kind::I16,
            b'H' => Kind::U16,
            b'i' => Kind::I32,
            b'I' => Kind::U32,
            b'q' => Kind::I64,
            b'Q' => Kind::U64,
            b'g' => Kind::F16,
            b'f' => Kind::F32,
            b'd' => Kind::F64,
            b'c' => Kind::CentiI16,
            b'C' => Kind::CentiU16,
            b'e' => Kind::CentiI32,
            b'E' => Kind::CentiU32,
            b'L' => Kind::LatLon,
            b'n' => Kind::Str(4),
            b'N' => Kind::Str(16),
            b'Z' => Kind::Str(64),
            b'a' => Kind::I16Array,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Kind::I8 | Kind::U8 => 1,
            Kind::I16 | Kind::U16 | Kind::F16 | Kind::CentiI16 | Kind::CentiU16 => 2,
            Kind::I32 | Kind::U32 | Kind::F32 | Kind::CentiI32 | Kind::CentiU32 | Kind::LatLon => 4,
            Kind::I64 | Kind::U64 | Kind::F64 => 8,
            Kind::Str(n) => n,
            Kind::I16Array => 64,
        }
    }

    fn field_type(self) -> FieldType {
        match self {
            Kind::I8 => FieldType::I8,
            Kind::U8 => FieldType::U8,
            Kind::I16 => FieldType::I16,
            Kind::U16 => FieldType::U16,
            Kind::I32 => FieldType::I32,
            Kind::U32 => FieldType::U32,
            Kind::I64 => FieldType::I64,
            Kind::U64 => FieldType::U64,
            Kind::F16 | Kind::F32 => FieldType::F32,
            Kind::F64
            | Kind::CentiI16
            | Kind::CentiU16
            | Kind::CentiI32
            | Kind::CentiU32
            | Kind::LatLon => FieldType::F64,
            Kind::Str(_) => FieldType::Str,
            Kind::I16Array => FieldType::I16Array,
        }
    }

    /// True when the format character already carries a multiplier (pymavlink then leaves the
    /// unit text alone).
    fn has_own_multiplier(self) -> bool {
        matches!(
            self,
            Kind::CentiI16 | Kind::CentiU16 | Kind::CentiI32 | Kind::CentiU32 | Kind::LatLon
        )
    }

    fn is_integer(self) -> bool {
        matches!(
            self,
            Kind::I8
                | Kind::U8
                | Kind::I16
                | Kind::U16
                | Kind::I32
                | Kind::U32
                | Kind::I64
                | Kind::U64
        )
    }
}

/// How a message carries its timestamp.
#[derive(Debug, Clone, Copy)]
enum TimeCol {
    /// `TimeUS` column at this index.
    Micros(usize),
    /// Legacy `TimeMS` column at this index.
    Millis(usize),
    None,
}

/// Message types the parser itself acts on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Special {
    None,
    Unit,
    Mult,
    Fmtu,
    Parm,
    Msg,
    Mode,
    Ev,
    Err,
}

impl Special {
    fn from_name(name: &str) -> Special {
        match name {
            "UNIT" => Special::Unit,
            "MULT" => Special::Mult,
            "FMTU" => Special::Fmtu,
            "PARM" => Special::Parm,
            "MSG" => Special::Msg,
            "MODE" => Special::Mode,
            "EV" => Special::Ev,
            "ERR" => Special::Err,
            _ => Special::None,
        }
    }
}

#[derive(Debug, Clone)]
struct Format {
    id: u8,
    name: String,
    len: usize,
    kinds: Vec<Kind>,
    labels: Vec<String>,
    unit_ids: Option<Vec<u8>>,
    mult_ids: Option<Vec<u8>>,
    time: TimeCol,
    special: Special,
    /// Set once the schema has gone to the sink.
    emitted: bool,
    /// Index of the instance column, resolved when the schema is emitted.
    instance: Option<usize>,
}

impl Format {
    /// The definition of `FMT` itself, needed before the log's first record can be read.
    fn bootstrap() -> Format {
        Format::new(
            FMT_ID,
            "FMT",
            FMT_LEN,
            b"BBnNZ",
            "Type,Length,Name,Format,Columns",
        )
        .expect("built-in FMT definition is valid")
    }

    fn new(id: u8, name: &str, len: usize, format: &[u8], columns: &str) -> Option<Format> {
        let kinds: Option<Vec<Kind>> = format.iter().map(|&c| Kind::from_char(c)).collect();
        let kinds = kinds?;
        let size: usize = kinds.iter().map(|k| k.size()).sum();
        if kinds.is_empty() || size + HEADER_LEN != len || name.is_empty() {
            return None;
        }
        let mut labels: Vec<String> = columns
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        // Tolerate a label list that is shorter or longer than the format string.
        labels.truncate(kinds.len());
        while labels.len() < kinds.len() {
            labels.push(format!("f{}", labels.len()));
        }
        let time = match labels.first().map(String::as_str) {
            Some("TimeUS") if kinds[0] == Kind::U64 || kinds[0] == Kind::I64 => TimeCol::Micros(0),
            Some("TimeMS") if kinds[0].is_integer() => TimeCol::Millis(0),
            _ => TimeCol::None,
        };
        Some(Format {
            id,
            name: name.to_string(),
            len,
            kinds,
            labels,
            unit_ids: None,
            mult_ids: None,
            time,
            special: Special::from_name(name),
            emitted: false,
            instance: None,
        })
    }

    fn column(&self, label: &str) -> Option<usize> {
        self.labels.iter().position(|l| l == label)
    }
}

/// An ArduPilot DataFlash log held in memory.
pub struct ArduPilotLog {
    data: Vec<u8>,
}

impl ArduPilotLog {
    /// Reads the whole file into memory.
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            data: std::fs::read(path)?,
        })
    }

    pub fn from_bytes(data: Vec<u8>) -> Self {
        Self { data }
    }
}

impl LogSource for ArduPilotLog {
    fn kind(&self) -> LogKind {
        LogKind::ArduPilotBin
    }

    fn read(&mut self, sink: &mut dyn MessageSink, cancel: &CancelToken) -> Result<LogSummary> {
        if crate::probe_bytes(&self.data) != Some(LogKind::ArduPilotBin) {
            return Err(Error::UnsupportedFormat(
                "not an ArduPilot DataFlash log".into(),
            ));
        }
        Reader::new(&self.data).run(sink, cancel)
    }
}

struct Reader<'a> {
    data: &'a [u8],
    formats: Vec<Option<Format>>,
    units: HashMap<u8, String>,
    mults: HashMap<u8, f64>,
    /// Unit and multiplier id strings per message id, from `FMTU` records.
    fmtu: HashMap<u8, (Vec<u8>, Vec<u8>)>,
    /// True while only metadata is collected and nothing goes to the sink.
    metadata_pass: bool,
    vehicle: Option<Vehicle>,
    values: Vec<Value>,
    summary: LogSummary,
    last_t: TimeUs,
    seen_time: bool,
    /// Frames accepted so far in the current pass, for the cancellation check.
    walked: u64,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        let mut formats: Vec<Option<Format>> = (0..256).map(|_| None).collect();
        formats[FMT_ID as usize] = Some(Format::bootstrap());
        Reader {
            data,
            formats,
            units: HashMap::new(),
            mults: HashMap::new(),
            fmtu: HashMap::new(),
            metadata_pass: false,
            vehicle: find_vehicle(data),
            values: Vec::with_capacity(32),
            summary: LogSummary::default(),
            last_t: 0,
            seen_time: false,
            walked: 0,
        }
    }

    /// Units and instance columns are defined by `FMTU`, `UNIT` and `MULT` records, which real
    /// logs write well after the first data messages. A first pass over the framing collects
    /// them, so that the second pass can hand complete schemas to the sink.
    fn run(mut self, sink: &mut dyn MessageSink, cancel: &CancelToken) -> Result<LogSummary> {
        self.metadata_pass = true;
        self.walk(sink, cancel)?;
        self.metadata_pass = false;
        self.formats.iter_mut().for_each(|f| *f = None);
        self.formats[FMT_ID as usize] = Some(Format::bootstrap());
        self.summary = LogSummary::default();
        self.last_t = 0;
        self.seen_time = false;
        self.walk(sink, cancel)?;
        Ok(self.summary)
    }

    fn walk(&mut self, sink: &mut dyn MessageSink, cancel: &CancelToken) -> Result<()> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let data = self.data;
        let mut pos = 0usize;
        while pos + HEADER_LEN <= data.len() {
            if data[pos] != HEAD1 || data[pos + 1] != HEAD2 {
                pos += 1;
                self.summary.skipped_bytes += 1;
                continue;
            }
            let id = data[pos + 2];
            let Some(len) = self.formats[id as usize].as_ref().map(|f| f.len) else {
                pos += 1;
                self.summary.skipped_bytes += 1;
                continue;
            };
            let next = pos + len;
            if next > data.len() {
                // Truncated final message.
                self.summary.skipped_bytes += (data.len() - pos) as u64;
                pos = data.len();
                break;
            }
            // A real message is followed by another header or by the end of the file.
            let at_end = next == data.len();
            let header_follows =
                next + 1 < data.len() && data[next] == HEAD1 && data[next + 1] == HEAD2;
            // A lone trailing byte or padding after the last message is tolerated.
            let padding_follows = !at_end && !header_follows && is_padding(&data[next..]);
            if !(at_end || header_follows || padding_follows) {
                pos += 1;
                self.summary.skipped_bytes += 1;
                continue;
            }

            let body = &data[pos + HEADER_LEN..next];
            if id == FMT_ID && !self.register_format(body) {
                // A FMT record that defines an impossible message is corruption.
                pos += 1;
                self.summary.skipped_bytes += 1;
                continue;
            }
            if self.metadata_pass {
                self.collect_metadata(id, body);
            } else {
                self.handle_message(id, body, sink)?;
            }
            pos = next;

            self.walked += 1;
            if self.walked.is_multiple_of(CANCEL_INTERVAL) && cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
        }
        self.summary.skipped_bytes += (data.len() - pos) as u64;
        Ok(())
    }

    /// First pass: decode only the records that describe units.
    fn collect_metadata(&mut self, id: u8, body: &[u8]) {
        let Some(fmt) = self.formats[id as usize].as_ref() else {
            return;
        };
        let special = fmt.special;
        if !matches!(special, Special::Unit | Special::Mult | Special::Fmtu) {
            return;
        }
        self.values.clear();
        let mut o = 0usize;
        for &kind in &fmt.kinds {
            self.values.push(decode(kind, &body[o..o + kind.size()]));
            o += kind.size();
        }
        match special {
            Special::Unit => self.on_unit(),
            Special::Mult => self.on_mult(),
            Special::Fmtu => self.on_fmtu(),
            _ => {}
        }
    }

    /// Stores the message definition carried by a `FMT` record. Returns false if it is invalid.
    fn register_format(&mut self, body: &[u8]) -> bool {
        let id = body[0];
        let len = body[1] as usize;
        let name = c_string(&body[2..6]);
        let format: Vec<u8> = body[6..22]
            .iter()
            .copied()
            .take_while(|&c| c != 0)
            .collect();
        let columns = c_string(&body[22..86]);
        let Some(mut fmt) = Format::new(id, &name, len, &format, &columns) else {
            return false;
        };
        if let Some(old) = self.formats[id as usize].as_ref() {
            if old.name == fmt.name && old.kinds == fmt.kinds {
                // Logs repeat FMT records; keep the state of the first one.
                return true;
            }
            // Keep units when the same message is redefined with the same layout only.
            fmt.emitted = false;
        }
        self.formats[id as usize] = Some(fmt);
        true
    }

    fn handle_message(&mut self, id: u8, body: &[u8], sink: &mut dyn MessageSink) -> Result<()> {
        // Decode all fields into the reusable buffer.
        {
            let fmt = self.formats[id as usize]
                .as_ref()
                .expect("format checked by caller");
            self.values.clear();
            let mut o = 0usize;
            for &kind in &fmt.kinds {
                self.values.push(decode(kind, &body[o..o + kind.size()]));
                o += kind.size();
            }
        }

        // Timestamp: own column, or the time of the previous message.
        let fmt = self.formats[id as usize]
            .as_ref()
            .expect("format checked by caller");
        let special = fmt.special;
        let own_time = match fmt.time {
            TimeCol::Micros(i) => self.values[i].as_f64().map(|v| v as TimeUs),
            TimeCol::Millis(i) => self.values[i].as_f64().map(|v| (v * 1000.0) as TimeUs),
            TimeCol::None => None,
        };
        if let Some(t) = own_time {
            if !self.seen_time {
                self.summary.first_t_us = t;
                self.seen_time = true;
            }
            self.last_t = t;
            // The largest time seen, not the last: late metadata records may carry time zero.
            self.summary.last_t_us = self.summary.last_t_us.max(t);
        }
        let t_us = self.last_t;

        // Emit the schema the first time a message type carries data.
        if !self.formats[id as usize]
            .as_ref()
            .is_some_and(|f| f.emitted)
        {
            let schema = self.build_schema(id);
            sink.schema(&schema)?;
        }

        let fmt = self.formats[id as usize]
            .as_ref()
            .expect("format checked by caller");
        let instance = fmt.instance.and_then(|i| match self.values[i] {
            Value::UInt(v) if v <= u64::from(u8::MAX) => Some(v as u8),
            Value::Int(v) if (0..=i64::from(u8::MAX)).contains(&v) => Some(v as u8),
            _ => None,
        });
        sink.message(u16::from(id), t_us, instance, &self.values)?;
        self.summary.messages += 1;

        match special {
            Special::Parm => self.on_param(id, sink)?,
            Special::Msg => self.on_text(id, t_us, sink)?,
            Special::Mode => self.on_mode(id, t_us, sink)?,
            Special::Ev => self.on_ev(id, t_us, sink)?,
            Special::Err => self.on_err(id, t_us, sink)?,
            _ => {}
        }
        Ok(())
    }

    fn field(&self, id: u8, label: &str) -> Option<&Value> {
        let fmt = self.formats[id as usize].as_ref()?;
        self.values.get(fmt.column(label)?)
    }

    fn on_unit(&mut self) {
        if let (Some(id), Some(label)) = (self.values.get(1), self.values.get(2))
            && let (Some(id), Some(label)) = (id.as_f64(), label.as_str())
        {
            self.units.insert(id as i64 as u8, label.to_string());
        }
    }

    fn on_mult(&mut self) {
        if let (Some(id), Some(mult)) = (self.values.get(1), self.values.get(2))
            && let (Some(id), Some(mult)) = (id.as_f64(), mult.as_f64())
        {
            self.mults.insert(id as i64 as u8, mult);
        }
    }

    fn on_fmtu(&mut self) {
        let (Some(target), Some(units), Some(mults)) =
            (self.values.get(1), self.values.get(2), self.values.get(3))
        else {
            return;
        };
        if let (Some(target), Some(units), Some(mults)) =
            (target.as_f64(), units.as_str(), mults.as_str())
        {
            self.fmtu.insert(
                target as i64 as u8,
                (units.as_bytes().to_vec(), mults.as_bytes().to_vec()),
            );
        }
    }

    fn build_schema(&mut self, id: u8) -> MsgSchema {
        let units = &self.units;
        let mults = &self.mults;
        let fmt = self.formats[id as usize]
            .as_mut()
            .expect("format checked by caller");
        if let Some((unit_ids, mult_ids)) = self.fmtu.get(&id) {
            fmt.unit_ids = Some(unit_ids.clone());
            fmt.mult_ids = Some(mult_ids.clone());
        }
        let mut instance = None;
        let mut fields = Vec::with_capacity(fmt.kinds.len());
        for (i, (&kind, label)) in fmt.kinds.iter().zip(&fmt.labels).enumerate() {
            let unit_id = fmt.unit_ids.as_ref().and_then(|u| u.get(i)).copied();
            if unit_id == Some(b'#') && instance.is_none() {
                instance = Some(i);
            }
            let mut unit = unit_id
                .and_then(|u| units.get(&u))
                .cloned()
                .filter(|u| !u.is_empty());
            if let (Some(text), false) = (unit.as_mut(), kind.has_own_multiplier()) {
                let mult = fmt
                    .mult_ids
                    .as_ref()
                    .and_then(|m| m.get(i))
                    .and_then(|m| mults.get(m));
                if let Some(&mult) = mult {
                    *text = match tables::mult_prefix(mult) {
                        Some(prefix) => format!("{prefix}{text}"),
                        None => format!("{mult} {text}"),
                    };
                }
            }
            fields.push(FieldSchema {
                name: label.clone(),
                dtype: kind.field_type(),
                unit,
            });
        }
        fmt.instance = instance;
        fmt.emitted = true;
        MsgSchema {
            id: u16::from(fmt.id),
            name: fmt.name.clone(),
            fields,
            instance_field: instance.map(|i| fmt.labels[i].clone()),
        }
    }

    fn on_param(&mut self, id: u8, sink: &mut dyn MessageSink) -> Result<()> {
        let name = self.field(id, "Name").and_then(Value::as_str);
        let value = self.field(id, "Value").and_then(Value::as_f64);
        if let (Some(name), Some(value)) = (name, value) {
            sink.param(name, value)?;
        }
        Ok(())
    }

    fn on_text(&mut self, id: u8, t_us: TimeUs, sink: &mut dyn MessageSink) -> Result<()> {
        let Some(text) = self.field(id, "Message").and_then(Value::as_str) else {
            return Ok(());
        };
        let text = text.to_string();
        if self.vehicle.is_none() {
            self.vehicle = Vehicle::from_banner(&text);
        }
        sink.event(&Event {
            t_us,
            kind: EventKind::Message,
            severity: Severity::Info,
            code: None,
            text,
            user_made: false,
        })
    }

    fn on_mode(&mut self, id: u8, t_us: TimeUs, sink: &mut dyn MessageSink) -> Result<()> {
        // `ModeNum` is the reliable column; very old logs only have `Mode`.
        let number = self
            .field(id, "ModeNum")
            .or_else(|| self.field(id, "Mode"))
            .and_then(Value::as_f64)
            .map(|v| v as u64);
        let Some(number) = number else {
            return Ok(());
        };
        let name = self.vehicle.and_then(|v| tables::mode_name(v, number));
        let (code, text) = match name {
            Some(name) => (format!("mode.{}", name.to_lowercase()), name.to_string()),
            None => (format!("mode.{number}"), format!("Mode {number}")),
        };
        sink.event(&Event {
            t_us,
            kind: EventKind::Mode,
            severity: Severity::Info,
            code: Some(code),
            text,
            user_made: false,
        })
    }

    fn on_ev(&mut self, id: u8, t_us: TimeUs, sink: &mut dyn MessageSink) -> Result<()> {
        let Some(ev) = self
            .field(id, "Id")
            .and_then(Value::as_f64)
            .map(|v| v as u64)
        else {
            return Ok(());
        };
        let (kind, code, text) = match ev {
            tables::EV_ARMED => (EventKind::Arm, "arm", "Armed"),
            tables::EV_DISARMED => (EventKind::Disarm, "disarm", "Disarmed"),
            // Other event ids stay available as raw `EV` messages.
            _ => return Ok(()),
        };
        sink.event(&Event {
            t_us,
            kind,
            severity: Severity::Info,
            code: Some(code.to_string()),
            text: text.to_string(),
            user_made: false,
        })
    }

    fn on_err(&mut self, id: u8, t_us: TimeUs, sink: &mut dyn MessageSink) -> Result<()> {
        let subsys = self
            .field(id, "Subsys")
            .and_then(Value::as_f64)
            .map(|v| v as u64);
        let ecode = self
            .field(id, "ECode")
            .and_then(Value::as_f64)
            .map(|v| v as u64);
        let (Some(subsys), Some(ecode)) = (subsys, ecode) else {
            return Ok(());
        };
        let (code, name, class) = match tables::err_subsystem(subsys) {
            Some(entry) => entry,
            None => ("error.unknown", "Error", ErrClass::Other),
        };
        let cleared = ecode == 0;
        let (kind, severity, text) = match class {
            // For a failed mode change the error code is the mode that was refused.
            ErrClass::ModeChange => {
                let mode = self.vehicle.and_then(|v| tables::mode_name(v, ecode));
                let target = mode.map_or_else(|| format!("mode {ecode}"), str::to_string);
                (
                    EventKind::Error,
                    Severity::Warning,
                    format!("{name}: {target}"),
                )
            }
            ErrClass::Failsafe if cleared => (
                EventKind::Failsafe,
                Severity::Info,
                format!("{name} cleared"),
            ),
            ErrClass::Failsafe => (EventKind::Failsafe, Severity::Warning, name.to_string()),
            ErrClass::Crash if cleared => {
                (EventKind::Crash, Severity::Info, format!("{name} cleared"))
            }
            ErrClass::Crash => (
                EventKind::Crash,
                Severity::Error,
                format!("{name} (code {ecode})"),
            ),
            ErrClass::Other if cleared => (
                EventKind::Error,
                Severity::Info,
                format!("{name} error cleared"),
            ),
            ErrClass::Other => (
                EventKind::Error,
                Severity::Error,
                format!("{name} error (code {ecode})"),
            ),
        };
        let code = if code == "error.unknown" {
            format!("error.{subsys}")
        } else {
            code.to_string()
        };
        sink.event(&Event {
            t_us,
            kind,
            severity,
            code: Some(code),
            text,
            user_made: false,
        })
    }
}

/// Finds the firmware banner near the start of the log. The first `MODE` record is often
/// written before the banner message, and mode names depend on the vehicle type.
fn find_vehicle(data: &[u8]) -> Option<Vehicle> {
    const SCAN_LIMIT: usize = 8 << 20;
    const BANNERS: [(&[u8], Vehicle); 5] = [
        (b"ArduCopter V", Vehicle::Copter),
        (b"ArduPlane V", Vehicle::Plane),
        (b"ArduRover V", Vehicle::Rover),
        (b"APM:Rover V", Vehicle::Rover),
        (b"ArduSub V", Vehicle::Sub),
    ];
    let head = &data[..data.len().min(SCAN_LIMIT)];
    let mut best: Option<(usize, Vehicle)> = None;
    for (needle, vehicle) in BANNERS {
        if let Some(at) = head.windows(needle.len()).position(|w| w == needle)
            && best.is_none_or(|(b, _)| at < b)
        {
            best = Some((at, vehicle));
        }
    }
    best.map(|(_, v)| v)
}

/// True when the rest of the file is flash padding (all zeros or all 0xFF).
fn is_padding(rest: &[u8]) -> bool {
    rest.iter().all(|&b| b == 0x00) || rest.iter().all(|&b| b == 0xFF)
}

fn c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn decode(kind: Kind, b: &[u8]) -> Value {
    match kind {
        Kind::I8 => Value::Int(i64::from(b[0] as i8)),
        Kind::U8 => Value::UInt(u64::from(b[0])),
        Kind::I16 => Value::Int(i64::from(i16::from_le_bytes([b[0], b[1]]))),
        Kind::U16 => Value::UInt(u64::from(u16::from_le_bytes([b[0], b[1]]))),
        Kind::I32 => Value::Int(i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
        Kind::U32 => Value::UInt(u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
        Kind::I64 => Value::Int(i64::from_le_bytes(b.try_into().expect("8 bytes"))),
        Kind::U64 => Value::UInt(u64::from_le_bytes(b.try_into().expect("8 bytes"))),
        Kind::F16 => Value::Float(f64::from(half_to_f32(u16::from_le_bytes([b[0], b[1]])))),
        Kind::F32 => Value::Float(f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
        Kind::F64 => Value::Float(f64::from_le_bytes(b.try_into().expect("8 bytes"))),
        Kind::CentiI16 => Value::Float(f64::from(i16::from_le_bytes([b[0], b[1]])) / 100.0),
        Kind::CentiU16 => Value::Float(f64::from(u16::from_le_bytes([b[0], b[1]])) / 100.0),
        Kind::CentiI32 => {
            Value::Float(f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 100.0)
        }
        Kind::CentiU32 => {
            Value::Float(f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 100.0)
        }
        Kind::LatLon => Value::Float(f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 1e7),
        Kind::Str(_) => Value::Str(c_string(b)),
        Kind::I16Array => Value::I16Array(
            b.as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect(),
        ),
    }
}

/// IEEE 754 half-precision to single-precision.
fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exp = (h >> 10) & 0x1F;
    let frac = f32::from(h & 0x3FF);
    let magnitude = match exp {
        0 => frac * 2f32.powi(-24),
        0x1F => {
            if frac == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => (1.0 + frac / 1024.0) * 2f32.powi(i32::from(exp) - 15),
    };
    sign * magnitude
}

#[cfg(test)]
mod tests;
