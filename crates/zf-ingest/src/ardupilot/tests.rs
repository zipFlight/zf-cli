// SPDX-License-Identifier: AGPL-3.0-or-later
use zf_model::{Error, Event, EventKind, MsgSchema, Result, Severity, TimeUs, Value};

use super::ArduPilotLog;
use crate::{CancelToken, LogSource, LogSummary, MessageSink};

/// Builds DataFlash logs byte by byte.
#[derive(Default)]
struct LogBuilder {
    bytes: Vec<u8>,
}

impl LogBuilder {
    /// A log always starts with the FMT record that defines FMT itself.
    fn new() -> Self {
        let mut b = LogBuilder::default();
        b.fmt(0x80, "FMT", 89, "BBnNZ", "Type,Length,Name,Format,Columns");
        b
    }

    /// The standard records that define units.
    fn with_units() -> Self {
        let mut b = LogBuilder::new();
        b.fmt(200, "UNIT", 3 + 8 + 1 + 64, "QbZ", "TimeUS,Id,Label");
        b.fmt(201, "MULT", 3 + 8 + 1 + 8, "Qbd", "TimeUS,Id,Mult");
        b.fmt(
            202,
            "FMTU",
            3 + 8 + 1 + 16 + 16,
            "QBNN",
            "TimeUS,FmtType,UnitIds,MultIds",
        );
        for (id, label) in [
            (b's', "s"),
            (b'v', "V"),
            (b'A', "A"),
            (b'#', "instance"),
            (b'-', ""),
        ] {
            b.msg(200, |p| {
                p.u64(0).u8(id).text(label, 64);
            });
        }
        for (id, mult) in [(b'F', 1e-6), (b'0', 1.0), (b'-', 0.0), (b'B', 0.01)] {
            b.msg(201, |p| {
                p.u64(0).u8(id).f64(mult);
            });
        }
        b
    }

    fn fmt(&mut self, id: u8, name: &str, len: u8, format: &str, columns: &str) -> &mut Self {
        self.msg(0x80, |p| {
            p.u8(id)
                .u8(len)
                .text(name, 4)
                .text(format, 16)
                .text(columns, 64);
        })
    }

    fn fmtu(&mut self, target: u8, units: &str, mults: &str) -> &mut Self {
        self.msg(202, |p| {
            p.u64(0).u8(target).text(units, 16).text(mults, 16);
        })
    }

    fn msg(&mut self, id: u8, fill: impl FnOnce(&mut Payload)) -> &mut Self {
        self.bytes.extend([0xA3, 0x95, id]);
        let mut payload = Payload(&mut self.bytes);
        fill(&mut payload);
        self
    }

    fn parse(&self) -> (Collected, Result<LogSummary>) {
        parse_bytes(self.bytes.clone())
    }
}

struct Payload<'a>(&'a mut Vec<u8>);

impl Payload<'_> {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn i8(&mut self, v: i8) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn i16(&mut self, v: i16) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn i32(&mut self, v: i32) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn i64(&mut self, v: i64) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn f32(&mut self, v: f32) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn f64(&mut self, v: f64) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn text(&mut self, v: &str, width: usize) -> &mut Self {
        let mut field = v.as_bytes().to_vec();
        assert!(field.len() <= width, "text longer than field");
        field.resize(width, 0);
        self.0.extend(field);
        self
    }
}

#[derive(Default)]
struct Collected {
    schemas: Vec<MsgSchema>,
    messages: Vec<(u16, TimeUs, Option<u8>, Vec<Value>)>,
    params: Vec<(String, f64)>,
    events: Vec<Event>,
}

impl Collected {
    fn schema(&self, name: &str) -> &MsgSchema {
        self.schemas
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("no schema {name}"))
    }

    fn of(&self, name: &str) -> Vec<&(u16, TimeUs, Option<u8>, Vec<Value>)> {
        let id = self.schema(name).id;
        self.messages.iter().filter(|m| m.0 == id).collect()
    }
}

impl MessageSink for Collected {
    fn schema(&mut self, schema: &MsgSchema) -> Result<()> {
        self.schemas.push(schema.clone());
        Ok(())
    }
    fn message(&mut self, id: u16, t: TimeUs, inst: Option<u8>, values: &[Value]) -> Result<()> {
        self.messages.push((id, t, inst, values.to_vec()));
        Ok(())
    }
    fn param(&mut self, name: &str, value: f64) -> Result<()> {
        self.params.push((name.to_string(), value));
        Ok(())
    }
    fn event(&mut self, event: &Event) -> Result<()> {
        self.events.push(event.clone());
        Ok(())
    }
}

fn parse_bytes(bytes: Vec<u8>) -> (Collected, Result<LogSummary>) {
    let mut sink = Collected::default();
    let result = ArduPilotLog::from_bytes(bytes).read(&mut sink, &CancelToken::new());
    (sink, result)
}

fn float(v: &Value) -> f64 {
    v.as_f64().expect("numeric value")
}

#[test]
fn decodes_every_field_type() {
    // A format string holds at most 16 characters, so the types are spread over two messages.
    let mut b = LogBuilder::new();
    let len1 = 3 + 8 + 1 + 1 + 2 + 2 + 4 + 4 + 4 + 8 + 2 + 2 + 4 + 4 + 4;
    b.fmt(
        10,
        "TST",
        len1,
        "QbBhHiIfdcCeEL",
        "TimeUS,b,B,h,H,i,I,f,d,c,C,e,E,L",
    );
    let len2 = 3 + 8 + 4 + 16 + 64 + 1 + 8 + 2 + 64;
    b.fmt(11, "TST2", len2, "QnNZMqga", "TimeUS,n,N,Z,M,q,g,a");
    b.msg(10, |p| {
        p.u64(1_500_000)
            .i8(-5)
            .u8(200)
            .i16(-1234)
            .u16(54321)
            .i32(-100_000)
            .u32(4_000_000_000);
        p.f32(1.5)
            .f64(-2.25)
            .i16(-1234)
            .u16(1234)
            .i32(-123_456)
            .u32(123_456)
            .i32(367_213_000);
    });
    b.msg(11, |p| {
        p.u64(1_600_000)
            .text("abcd", 4)
            .text("sixteen", 16)
            .text("a longer text", 64);
        p.u8(9).i64(-9_000_000_000);
        p.u16(0x3E00); // half-precision 1.5
        for i in 0..32i16 {
            p.i16(i - 16);
        }
    });
    let (c, summary) = b.parse();
    let summary = summary.unwrap();
    let rows = c.of("TST");
    assert_eq!(rows.len(), 1);
    let (_, t, inst, v) = rows[0];
    assert_eq!(*t, 1_500_000);
    assert_eq!(*inst, None);
    assert_eq!(v[0], Value::UInt(1_500_000));
    assert_eq!(v[1], Value::Int(-5));
    assert_eq!(v[2], Value::UInt(200));
    assert_eq!(v[3], Value::Int(-1234));
    assert_eq!(v[4], Value::UInt(54321));
    assert_eq!(v[5], Value::Int(-100_000));
    assert_eq!(v[6], Value::UInt(4_000_000_000));
    assert_eq!(v[7], Value::Float(1.5));
    assert_eq!(v[8], Value::Float(-2.25));
    assert_eq!(v[9], Value::Float(-12.34));
    assert_eq!(v[10], Value::Float(12.34));
    assert_eq!(v[11], Value::Float(-1234.56));
    assert_eq!(v[12], Value::Float(1234.56));
    assert!((float(&v[13]) - 36.7213).abs() < 1e-12);

    let v = &c.of("TST2")[0].3;
    assert_eq!(v[1], Value::Str("abcd".into()));
    assert_eq!(v[2], Value::Str("sixteen".into()));
    assert_eq!(v[3], Value::Str("a longer text".into()));
    assert_eq!(v[4], Value::UInt(9));
    assert_eq!(v[5], Value::Int(-9_000_000_000));
    assert_eq!(v[6], Value::Float(1.5));
    assert_eq!(v[7], Value::I16Array((0..32).map(|i| i - 16).collect()));

    // FMT for FMT, two FMT records, two data messages
    assert_eq!(summary.messages, 5);
    assert_eq!(summary.skipped_bytes, 0);
    assert_eq!(
        (summary.first_t_us, summary.last_t_us),
        (1_500_000, 1_600_000)
    );
}

#[test]
fn reads_units_and_instances() {
    let mut b = LogBuilder::with_units();
    b.fmt(
        20,
        "BAT",
        3 + 8 + 1 + 4 + 4 + 2,
        "QBffc",
        "TimeUS,Inst,Volt,Curr,Temp",
    );
    b.fmtu(20, "s#vAv", "F-00B");
    for (t, inst, volt) in [
        (1_000_000u64, 0u8, 8.2f32),
        (1_000_000, 1, 7.9),
        (1_100_000, 0, 8.1),
    ] {
        b.msg(20, |p| {
            p.u64(t).u8(inst).f32(volt).f32(9.5).i16(2500);
        });
    }
    let (c, summary) = b.parse();
    summary.unwrap();
    let schema = c.schema("BAT");
    let units: Vec<Option<&str>> = schema.fields.iter().map(|f| f.unit.as_deref()).collect();
    // TimeUS: seconds with a 1e-6 multiplier reads as microseconds. Temp is a scaled type,
    // so its unit keeps no prefix even though a multiplier is given.
    assert_eq!(
        units,
        [
            Some("µs"),
            Some("instance"),
            Some("V"),
            Some("A"),
            Some("V")
        ]
    );
    assert_eq!(schema.instance_field.as_deref(), Some("Inst"));
    let rows = c.of("BAT");
    let instances: Vec<Option<u8>> = rows.iter().map(|r| r.2).collect();
    assert_eq!(instances, [Some(0), Some(1), Some(0)]);
    assert_eq!(rows[0].3[4], Value::Float(25.0));
}

#[test]
fn units_without_fmtu_are_absent() {
    let mut b = LogBuilder::with_units();
    b.fmt(21, "ATT", 3 + 8 + 4, "Qf", "TimeUS,Roll");
    b.msg(21, |p| {
        p.u64(10).f32(1.0);
    });
    let (c, _) = b.parse();
    let schema = c.schema("ATT");
    assert!(schema.fields.iter().all(|f| f.unit.is_none()));
    assert_eq!(schema.instance_field, None);
}

#[test]
fn messages_without_time_use_the_previous_timestamp() {
    let mut b = LogBuilder::new();
    b.fmt(30, "ATT", 3 + 8 + 4, "Qf", "TimeUS,Roll");
    b.fmt(31, "RAW", 3 + 2, "H", "Value");
    b.msg(30, |p| {
        p.u64(7_000_000).f32(1.0);
    });
    b.msg(31, |p| {
        p.u16(42);
    });
    let (c, _) = b.parse();
    assert_eq!(c.of("RAW")[0].1, 7_000_000);
}

#[test]
fn extracts_parameters_and_events() {
    let mut b = LogBuilder::new();
    b.fmt(
        40,
        "PARM",
        3 + 8 + 16 + 4 + 4,
        "QNff",
        "TimeUS,Name,Value,Default",
    );
    b.fmt(41, "MSG", 3 + 8 + 64, "QZ", "TimeUS,Message");
    b.fmt(
        42,
        "MODE",
        3 + 8 + 1 + 1 + 1,
        "QMBB",
        "TimeUS,Mode,ModeNum,Rsn",
    );
    b.fmt(43, "EV", 3 + 8 + 1, "QB", "TimeUS,Id");
    b.fmt(44, "ERR", 3 + 8 + 1 + 1, "QBB", "TimeUS,Subsys,ECode");
    b.msg(40, |p| {
        p.u64(1).text("BATT_CAPACITY", 16).f32(6000.0).f32(3300.0);
    });
    b.msg(41, |p| {
        p.u64(2).text("ArduCopter V4.7.0 (1511f271)", 64);
    });
    b.msg(42, |p| {
        p.u64(3).u8(2).u8(2).u8(1);
    });
    b.msg(43, |p| {
        p.u64(4).u8(10);
    });
    b.msg(43, |p| {
        p.u64(5).u8(60); // an event id the parser does not map
    });
    b.msg(44, |p| {
        p.u64(6).u8(6).u8(1); // battery failsafe
    });
    b.msg(44, |p| {
        p.u64(7).u8(10).u8(6); // could not enter RTL
    });
    b.msg(42, |p| {
        p.u64(8).u8(9).u8(9).u8(4);
    });
    b.msg(44, |p| {
        p.u64(9).u8(12).u8(1); // crash check
    });
    b.msg(44, |p| {
        p.u64(10).u8(6).u8(0); // battery failsafe cleared
    });
    b.msg(43, |p| {
        p.u64(11).u8(11);
    });
    let (c, summary) = b.parse();
    summary.unwrap();
    assert_eq!(c.params, [("BATT_CAPACITY".to_string(), 6000.0)]);

    let got: Vec<(TimeUs, EventKind, Severity, Option<&str>, &str)> = c
        .events
        .iter()
        .map(|e| {
            (
                e.t_us,
                e.kind,
                e.severity,
                e.code.as_deref(),
                e.text.as_str(),
            )
        })
        .collect();
    use EventKind::*;
    use Severity::{Error as Sev3, Info, Warning};
    assert_eq!(
        got,
        [
            (2, Message, Info, None, "ArduCopter V4.7.0 (1511f271)"),
            (3, Mode, Info, Some("mode.althold"), "AltHold"),
            (4, Arm, Info, Some("arm"), "Armed"),
            (
                6,
                Failsafe,
                Warning,
                Some("failsafe.battery"),
                "Battery failsafe"
            ),
            (
                7,
                Error,
                Warning,
                Some("mode.change_failed"),
                "Flight mode change failed: RTL"
            ),
            (8, Mode, Info, Some("mode.land"), "Land"),
            (9, Crash, Sev3, Some("crash"), "Crash check (code 1)"),
            (
                10,
                Failsafe,
                Info,
                Some("failsafe.battery"),
                "Battery failsafe cleared"
            ),
            (11, Disarm, Info, Some("disarm"), "Disarmed"),
        ]
    );
}

#[test]
fn mode_without_known_vehicle_keeps_the_number() {
    let mut b = LogBuilder::new();
    b.fmt(
        42,
        "MODE",
        3 + 8 + 1 + 1 + 1,
        "QMBB",
        "TimeUS,Mode,ModeNum,Rsn",
    );
    b.msg(42, |p| {
        p.u64(3).u8(5).u8(5).u8(1);
    });
    let (c, _) = b.parse();
    assert_eq!(c.events[0].code.as_deref(), Some("mode.5"));
    assert_eq!(c.events[0].text, "Mode 5");
}

/// Deterministic pseudo-random bytes.
fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut state = seed;
    (0..n)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}

#[test]
fn corrupt_bytes_never_become_values() {
    let mut b = LogBuilder::new();
    b.fmt(50, "ATT", 3 + 8 + 4 + 4, "Qff", "TimeUS,Roll,Pitch");
    let total = 5000u64;
    for i in 0..total {
        b.msg(50, |p| {
            p.u64(1_000_000 + i * 2500)
                .f32((i % 90) as f32)
                .f32(-((i % 45) as f32));
        });
    }
    let clean_len = b.bytes.len();
    let record = 3 + 8 + 4 + 4;
    let start = clean_len - (total as usize) * record;

    // Damage that breaks the framing: random noise over several messages, noise that contains
    // a header with a valid message id, and a few bytes cut out so everything after shifts.
    // (Damage confined to one message's payload cannot be detected: the format has no checksum.)
    let mut bytes = b.bytes.clone();
    for (k, at) in [300usize, 1700, 3100].into_iter().enumerate() {
        let pos = start + at * record + 5;
        let mut junk = noise(k as u64 + 1, 64);
        junk[20..23].copy_from_slice(&[0xA3, 0x95, 50]);
        bytes[pos..pos + 64].copy_from_slice(&junk);
    }
    let cut = start + 4000 * record + 4;
    bytes.drain(cut..cut + 7);

    let (c, summary) = parse_bytes(bytes);
    let summary = summary.unwrap();
    let rows = c.of("ATT");
    // Few messages are lost, and every surviving value is one that was written.
    assert!(
        rows.len() as u64 >= total - 20,
        "lost too many: {}",
        rows.len()
    );
    assert!((rows.len() as u64) < total);
    for (_, t, _, v) in &rows {
        let (roll, pitch) = (float(&v[1]), float(&v[2]));
        assert!(
            (0.0..90.0).contains(&roll) && roll.fract() == 0.0,
            "bad roll {roll}"
        );
        assert!(
            (-45.0..=0.0).contains(&pitch) && pitch.fract() == 0.0,
            "bad pitch {pitch}"
        );
        assert!(
            (1_000_000..1_000_000 + total as i64 * 2500).contains(t),
            "bad time {t}"
        );
    }
    assert!(summary.skipped_bytes > 0);
}

#[test]
fn tolerates_truncation_and_padding() {
    let mut b = LogBuilder::new();
    b.fmt(60, "ATT", 3 + 8 + 4, "Qf", "TimeUS,Roll");
    for i in 0..10u64 {
        b.msg(60, |p| {
            p.u64(i).f32(i as f32);
        });
    }
    // Cut the last message in half.
    let mut truncated = b.bytes.clone();
    truncated.truncate(truncated.len() - 6);
    let (c, summary) = parse_bytes(truncated);
    assert_eq!(c.of("ATT").len(), 9);
    assert_eq!(summary.unwrap().skipped_bytes, 9);

    // Flash padding after the last message.
    for pad in [0x00u8, 0xFF] {
        let mut padded = b.bytes.clone();
        padded.extend(std::iter::repeat_n(pad, 500));
        let (c, summary) = parse_bytes(padded);
        assert_eq!(c.of("ATT").len(), 10);
        assert_eq!(summary.unwrap().skipped_bytes, 500);
    }
}

#[test]
fn rejects_impossible_format_definitions() {
    let mut b = LogBuilder::new();
    // Declared length does not match the format string.
    b.fmt(70, "BAD", 50, "Qf", "TimeUS,Roll");
    // Unknown format character.
    b.fmt(71, "BAD2", 3 + 8 + 1, "Q?", "TimeUS,X");
    b.fmt(72, "OK", 3 + 8, "Q", "TimeUS");
    b.msg(72, |p| {
        p.u64(5);
    });
    let (c, summary) = b.parse();
    summary.unwrap();
    assert!(
        c.schemas
            .iter()
            .all(|s| s.name != "BAD" && s.name != "BAD2")
    );
    assert_eq!(c.of("OK").len(), 1);
}

#[test]
fn rejects_files_that_are_not_dataflash() {
    let (_, result) = parse_bytes(b"ULog\x01\x12\x35 not ours".to_vec());
    assert!(matches!(result, Err(Error::UnsupportedFormat(_))));
}

#[test]
fn stops_when_cancelled() {
    let mut b = LogBuilder::new();
    b.fmt(80, "EV", 3 + 8 + 1, "QB", "TimeUS,Id");
    for i in 0..70_000u64 {
        b.msg(80, |p| {
            p.u64(i).u8(0);
        });
    }
    let cancel = CancelToken::new();
    cancel.cancel();
    let mut sink = Collected::default();
    let result = ArduPilotLog::from_bytes(b.bytes.clone()).read(&mut sink, &cancel);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(sink.messages.len() < 70_000);
}

#[test]
fn names_modes_logged_before_the_firmware_banner() {
    let mut b = LogBuilder::new();
    b.fmt(41, "MSG", 3 + 8 + 64, "QZ", "TimeUS,Message");
    b.fmt(
        42,
        "MODE",
        3 + 8 + 1 + 1 + 1,
        "QMBB",
        "TimeUS,Mode,ModeNum,Rsn",
    );
    b.msg(42, |p| {
        p.u64(1).u8(5).u8(5).u8(1);
    });
    b.msg(41, |p| {
        p.u64(2).text("ArduCopter V4.7.0 (1511f271)", 64);
    });
    let (c, _) = b.parse();
    assert_eq!(c.events[0].text, "Loiter");
}

#[test]
fn units_defined_after_the_data_still_apply() {
    // Real logs write FMTU, UNIT and MULT records after the first data messages.
    let mut b = LogBuilder::new();
    b.fmt(20, "BAT", 3 + 8 + 1 + 4, "QBf", "TimeUS,Inst,Volt");
    b.msg(20, |p| {
        p.u64(1_000_000).u8(1).f32(8.2);
    });
    b.fmt(200, "UNIT", 3 + 8 + 1 + 64, "QbZ", "TimeUS,Id,Label");
    b.fmt(201, "MULT", 3 + 8 + 1 + 8, "Qbd", "TimeUS,Id,Mult");
    b.fmt(
        202,
        "FMTU",
        3 + 8 + 1 + 16 + 16,
        "QBNN",
        "TimeUS,FmtType,UnitIds,MultIds",
    );
    b.fmtu(20, "s#v", "F-0");
    for (id, label) in [(b's', "s"), (b'v', "V"), (b'#', "instance")] {
        b.msg(200, |p| {
            p.u64(0).u8(id).text(label, 64);
        });
    }
    // Multipliers are logged after a round trip through single precision.
    b.msg(201, |p| {
        p.u64(0).u8(b'F').f64(f64::from(1e-6f32));
    });
    b.msg(201, |p| {
        p.u64(0).u8(b'0').f64(1.0);
    });
    let (c, summary) = b.parse();
    summary.unwrap();
    let schema = c.schema("BAT");
    let units: Vec<Option<&str>> = schema.fields.iter().map(|f| f.unit.as_deref()).collect();
    assert_eq!(units, [Some("µs"), Some("instance"), Some("V")]);
    assert_eq!(c.of("BAT")[0].2, Some(1));
}
