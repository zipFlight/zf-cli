// SPDX-License-Identifier: AGPL-3.0-or-later
//! Log parsers behind one streaming interface. See docs/LLD.md section 5.
//!
//! Two formats: ArduPilot DataFlash (own parser) and PX4 ULog (on the `px4-ulog` crate).

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub mod ardupilot;
pub mod inspect;
pub mod px4;

pub use zf_model as model;
use zf_model::{Event, LogKind, MsgSchema, Result, TimeUs, Value};

/// ArduPilot DataFlash: every message starts with these two bytes.
const DATAFLASH_HEAD: [u8; 2] = [0xA3, 0x95];
/// ArduPilot DataFlash: message id of the format-definition record that opens a log.
const DATAFLASH_FMT_ID: u8 = 0x80;
/// PX4 ULog: file magic, followed by one version byte.
const ULOG_MAGIC: [u8; 7] = [b'U', b'L', b'o', b'g', 0x01, 0x12, 0x35];

/// Cooperative cancellation flag shared between a job and its parser.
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

/// Totals a parser reports when it reaches the end of a log.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct LogSummary {
    pub messages: u64,
    /// Log time of the first and last timestamped message.
    pub first_t_us: TimeUs,
    pub last_t_us: TimeUs,
    /// Bytes that did not belong to any valid message (corruption, padding at the end).
    pub skipped_bytes: u64,
}

impl LogSummary {
    pub fn duration_us(&self) -> TimeUs {
        self.last_t_us - self.first_t_us
    }
}

/// Receives the content of a log as the parser streams through it.
pub trait MessageSink {
    /// Called once per message type, before its first message.
    fn schema(&mut self, schema: &MsgSchema) -> Result<()>;
    /// One decoded message. `values` are in the order of `schema.fields`.
    fn message(
        &mut self,
        msg_id: u16,
        t_us: TimeUs,
        instance: Option<u8>,
        values: &[Value],
    ) -> Result<()>;
    /// One parameter and its value.
    fn param(&mut self, name: &str, value: f64) -> Result<()>;
    /// A point-in-time event extracted from the log.
    fn event(&mut self, event: &Event) -> Result<()>;
    /// A fact about the vehicle that the log states outright rather than in a message:
    /// `firmware`, `board`, `board_uid`, `vehicle_kind`, `frame`. May arrive at any time,
    /// including after the last message. Sinks that do not need it ignore it.
    fn info(&mut self, _key: &str, _value: &str) -> Result<()> {
        Ok(())
    }
}

/// Opens a log held in memory with the parser for its format.
pub fn open_bytes(data: Vec<u8>) -> Result<Box<dyn LogSource>> {
    match probe_bytes(&data) {
        Some(LogKind::ArduPilotBin) => Ok(Box::new(ardupilot::ArduPilotLog::from_bytes(data))),
        Some(LogKind::Px4Ulog) => Ok(Box::new(px4::Px4Log::from_bytes(data))),
        None => Err(zf_model::Error::UnsupportedFormat(
            "neither an ArduPilot .bin nor a PX4 .ulg log".into(),
        )),
    }
}

/// A flight log that can be streamed into a [`MessageSink`].
pub trait LogSource {
    fn kind(&self) -> LogKind;
    fn read(&mut self, sink: &mut dyn MessageSink, cancel: &CancelToken) -> Result<LogSummary>;
}

/// Detects the log format from the first bytes of `header`.
pub fn probe_bytes(header: &[u8]) -> Option<LogKind> {
    if header.len() >= ULOG_MAGIC.len() && header[..ULOG_MAGIC.len()] == ULOG_MAGIC {
        return Some(LogKind::Px4Ulog);
    }
    if header.len() >= 3 && header[..2] == DATAFLASH_HEAD && header[2] == DATAFLASH_FMT_ID {
        return Some(LogKind::ArduPilotBin);
    }
    None
}

/// Detects the log format of a file by reading its first bytes.
pub fn probe(path: &Path) -> Result<Option<LogKind>> {
    let mut header = [0u8; 16];
    let mut file = File::open(path)?;
    let mut filled = 0;
    while filled < header.len() {
        let n = file.read(&mut header[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(probe_bytes(&header[..filled]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_dataflash() {
        let header = [0xA3, 0x95, 0x80, 0x80, 0x59, b'F', b'M', b'T'];
        assert_eq!(probe_bytes(&header), Some(LogKind::ArduPilotBin));
    }

    #[test]
    fn detects_ulog() {
        let header = [b'U', b'L', b'o', b'g', 0x01, 0x12, 0x35, 0x01, 0, 0, 0, 0];
        assert_eq!(probe_bytes(&header), Some(LogKind::Px4Ulog));
    }

    #[test]
    fn rejects_other_data() {
        assert_eq!(probe_bytes(b"\x00\x00\x00\x18ftypmp42"), None);
        assert_eq!(probe_bytes(&[0xA3, 0x95]), None);
        assert_eq!(probe_bytes(&[]), None);
    }

    #[test]
    fn cancel_token_is_shared() {
        let token = CancelToken::new();
        let clone = token.clone();
        assert!(!clone.is_cancelled());
        token.cancel();
        assert!(clone.is_cancelled());
    }
}
