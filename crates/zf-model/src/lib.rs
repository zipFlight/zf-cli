// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared types for ZipFlight: time model, log schemas, events and errors.
//!
//! This crate has no I/O and no dependency on Tauri, so every front end
//! (desktop shell, CLI, later an MCP server or mobile shell) can use it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

/// Cooperative cancellation flag shared between a job and the work it runs.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Log time in microseconds, as recorded by the autopilot (time since boot).
/// Every telemetry sample carries one.
pub type TimeUs = i64;

/// Supported flight-log formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogKind {
    /// ArduPilot DataFlash binary log (`.bin`).
    ArduPilotBin,
    /// PX4 ULog (`.ulg`).
    Px4Ulog,
}

impl LogKind {
    /// Short name of the autopilot family, as stored in the catalog.
    pub fn autopilot(self) -> &'static str {
        match self {
            LogKind::ArduPilotBin => "ardupilot",
            LogKind::Px4Ulog => "px4",
        }
    }
}

/// Storage type of one field of a log message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    Bool,
    Str,
    /// Fixed block of 32 signed 16-bit samples (ArduPilot batch sampler).
    I16Array,
}

/// One field (column) of a message type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSchema {
    pub name: String,
    pub dtype: FieldType,
    /// Unit as given by the log (`V`, `A`, `deg/s`), when known.
    pub unit: Option<String>,
}

/// Definition of one message type found in a log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MsgSchema {
    /// Numeric id, unique within one log.
    pub id: u16,
    /// Message name, for example `ATT` or `vehicle_attitude`.
    pub name: String,
    pub fields: Vec<FieldSchema>,
    /// Name of the field that distinguishes sensor instances, when the message has one.
    pub instance_field: Option<String>,
}

/// One decoded field value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    UInt(u64),
    Float(f64),
    Bool(bool),
    Str(String),
    I16Array(Vec<i16>),
}

impl Value {
    /// Numeric view of the value; `None` for strings and arrays.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::UInt(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            Value::Bool(v) => Some(f64::from(u8::from(*v))),
            Value::Str(_) | Value::I16Array(_) => None,
        }
    }

    /// Text view of the value; `None` for anything but strings.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// Category of a point-in-time event. See docs/LLD.md section 3.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Mode,
    Arm,
    Disarm,
    Failsafe,
    Error,
    Crash,
    Message,
    Marker,
}

/// Event severity, ordered from least to most serious.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info = 0,
    Notice = 1,
    Warning = 2,
    Error = 3,
}

/// Something that happened at one moment of a flight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub t_us: TimeUs,
    pub kind: EventKind,
    pub severity: Severity,
    /// Stable identifier such as `failsafe.battery`; `None` for free-text messages and markers.
    pub code: Option<String>,
    pub text: String,
    /// True for markers and comments added by the user.
    pub user_made: bool,
}

/// Errors shared across ZipFlight crates. Codes are stable strings shown to the UI.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported or unrecognised log format: {0}")]
    UnsupportedFormat(String),
    #[error("corrupt log data at byte {offset}: {reason}")]
    Corrupt { offset: u64, reason: String },
    #[error("operation cancelled")]
    Cancelled,
    /// The consumer of the parsed data failed (for example a full disk while writing).
    #[error("could not store parsed data: {0}")]
    Sink(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    /// Stable machine-readable code, for example `ingest.unsupported_format`.
    pub fn code(&self) -> &'static str {
        match self {
            Error::UnsupportedFormat(_) => "ingest.unsupported_format",
            Error::Corrupt { .. } => "ingest.corrupt",
            Error::Cancelled => "job.cancelled",
            Error::Sink(_) => "ingest.sink",
            Error::Io(_) => "io",
        }
    }
}

/// Result alias used across ZipFlight crates.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_is_ordered() {
        assert!(Severity::Error > Severity::Warning);
        assert!(Severity::Warning > Severity::Notice);
        assert!(Severity::Notice > Severity::Info);
    }

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(
            Error::UnsupportedFormat("x".into()).code(),
            "ingest.unsupported_format"
        );
        assert_eq!(Error::Cancelled.code(), "job.cancelled");
    }

    #[test]
    fn log_kind_names() {
        assert_eq!(LogKind::ArduPilotBin.autopilot(), "ardupilot");
        assert_eq!(LogKind::Px4Ulog.autopilot(), "px4");
    }
}
