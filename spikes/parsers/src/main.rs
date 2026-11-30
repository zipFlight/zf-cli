// SPDX-License-Identifier: AGPL-3.0-or-later
//! M0 spike 3: compare Rust log-parser crates on speed, message counts and corruption handling.
//!
//! Usage: spike-parsers <binlog|rdp|inhouse|px4ulog|yule> <file>
//! Prints per-type message counts, a checksum of a few fields, and throughput.

use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: spike-parsers <binlog|rdp|inhouse|px4ulog|yule> <file>");
        std::process::exit(2);
    }
    let (which, path) = (args[1].as_str(), args[2].as_str());
    let size_mb = std::fs::metadata(path).expect("file").len() as f64 / (1024.0 * 1024.0);
    let start = Instant::now();
    let report = match which {
        "binlog" => run_binlog(path),
        "rdp" => run_rdp(path),
        "inhouse" => run_inhouse(path),
        "px4ulog" => run_px4ulog(path),
        "yule" => run_yule(path),
        _ => panic!("unknown parser"),
    };
    let secs = start.elapsed().as_secs_f64();
    let total: u64 = report.counts.values().sum();
    println!("parser={which} file={path}");
    println!(
        "  time={secs:.3}s  throughput={:.1} MB/s  messages={total}  types={}",
        size_mb / secs,
        report.counts.len()
    );
    println!("  note={}", report.note);
    for (k, v) in &report.checks {
        println!("  check {k}={v:.6}");
    }
    let shown: Vec<String> = report
        .counts
        .iter()
        .take(12)
        .map(|(k, v)| format!("{k}:{v}"))
        .collect();
    println!("  counts {}", shown.join(" "));
}

#[derive(Default)]
struct Report {
    counts: BTreeMap<String, u64>,
    checks: BTreeMap<String, f64>,
    note: String,
}

// ---------------------------------------------------------------- ardupilot-binlog
fn run_binlog(path: &str) -> Report {
    let mut r = Report::default();
    let file = ardupilot_binlog::File::open(path).expect("open");
    let reader = file.entries().expect("entries");
    let (mut errors, mut volt, mut roll, mut lat) = (0u64, 0.0, 0.0, 0.0);
    for entry in reader {
        match entry {
            Ok(e) => {
                match e.name.as_str() {
                    "BAT" => volt += e.get_f64("Volt").unwrap_or(0.0),
                    "ATT" => roll += e.get_f64("Roll").unwrap_or(0.0),
                    "GPS" => lat += e.get_f64("Lat").unwrap_or(0.0),
                    _ => {}
                }
                *r.counts.entry(e.name).or_default() += 1;
            }
            Err(_) => errors += 1,
        }
    }
    r.checks.insert("sum(BAT.Volt)".into(), volt);
    r.checks.insert("sum(ATT.Roll)".into(), roll);
    r.checks.insert("sum(GPS.Lat)".into(), lat);
    r.note = format!("streaming iterator, one heap entry per message; iterator errors={errors}");
    r
}

// ---------------------------------------------------------------- rust_dataflash_parser
fn run_rdp(path: &str) -> Report {
    use rust_dataflash_parser::{LogSession, Parallelism};
    let mut r = Report::default();
    let mut session = LogSession::open(path).expect("open");
    session.index().expect("index");
    let types = session.available_message_types();
    session
        .load_messages(&types, Parallelism::Sequential)
        .expect("load");
    let parser = session.parser();
    for (name, fields) in parser.messages() {
        let rows = fields.values().map(|a| a.len()).max().unwrap_or(0) as u64;
        r.counts.insert(name.clone(), rows);
    }
    let sum = |name: &str, field: &str| -> f64 {
        parser
            .messages()
            .iter()
            .filter(|(k, _)| k.as_str() == name || k.starts_with(&format!("{name}[")))
            .filter_map(|(_, f)| f.get(field))
            .map(|a| match a {
                rust_dataflash_parser::FieldArray::Numeric(v) => v.iter().sum::<f64>(),
                _ => 0.0,
            })
            .sum()
    };
    r.checks.insert("sum(BAT.Volt)".into(), sum("BAT", "Volt"));
    r.checks.insert("sum(ATT.Roll)".into(), sum("ATT", "Roll"));
    r.checks.insert("sum(GPS.Lat)".into(), sum("GPS", "Lat"));
    let with_units = parser
        .message_types()
        .values()
        .filter(|t| t.units.is_some())
        .count();
    r.note = format!(
        "whole file in memory, columnar output, instances split as NAME[i]; types with units={with_units}"
    );
    r
}

// ---------------------------------------------------------------- in-house baseline
fn run_inhouse(path: &str) -> Report {
    let data = std::fs::read(path).expect("read");
    let (tables, skipped) = spike_parsers::decode(&data);
    let mut r = Report::default();
    for t in &tables {
        if t.rows() > 0 {
            r.counts.insert(t.name.clone(), t.rows() as u64);
        }
        for (name, field) in [("BAT", "Volt"), ("ATT", "Roll"), ("GPS", "Lat")] {
            if t.name == name {
                if let Some(i) = t.labels.iter().position(|l| l == field) {
                    r.checks
                        .insert(format!("sum({name}.{field})"), t.cols[i].iter().sum());
                }
            }
        }
    }
    r.note =
        format!("whole file in memory, columnar f64 output; bytes skipped in resync={skipped}");
    r
}

// ---------------------------------------------------------------- px4-ulog
fn run_px4ulog(path: &str) -> Report {
    use px4_ulog::stream_parser::file_reader::{
        Message, SimpleCallbackResult, read_file_with_simple_callback,
    };
    let mut r = Report::default();
    let (mut params, mut strings) = (0u64, 0u64);
    let done = read_file_with_simple_callback(path, &mut |msg| {
        match msg {
            Message::Data(d) => {
                let key = format!(
                    "{}[{}]",
                    d.flattened_format.message_name(),
                    d.multi_id.value()
                );
                *r.counts.entry(key).or_default() += 1;
            }
            Message::ParameterMessage(_) => params += 1,
            Message::LoggedMessage(_) | Message::TaggedLoggedMessage(_) => strings += 1,
            _ => {}
        }
        SimpleCallbackResult::KeepReading
    })
    .expect("parse");
    r.note = format!(
        "streaming callbacks, zero-copy data; params={params} log strings={strings} end={done:?}"
    );
    r
}

// ---------------------------------------------------------------- yule_log
fn run_yule(path: &str) -> Report {
    use yule_log::builder::ULogParserBuilder;
    use yule_log::model::msg::UlogMessage;
    let mut r = Report::default();
    let reader = std::io::BufReader::new(std::fs::File::open(path).expect("open"));
    let parser = ULogParserBuilder::new(reader).build().expect("build");
    let mut names: BTreeMap<u16, String> = BTreeMap::new();
    let (mut params, mut strings, mut errors) = (0u64, 0u64, 0u64);
    for msg in parser {
        match msg {
            Ok(UlogMessage::AddSubscription(s)) => {
                names.insert(s.msg_id, format!("{}[{}]", s.message_name, s.multi_id));
            }
            Ok(UlogMessage::LoggedData(d)) => {
                let key = names
                    .get(&d.msg_id)
                    .cloned()
                    .unwrap_or_else(|| d.msg_id.to_string());
                *r.counts.entry(key).or_default() += 1;
            }
            Ok(UlogMessage::Parameter(_)) => params += 1,
            Ok(UlogMessage::LoggedString(_)) | Ok(UlogMessage::TaggedLoggedString(_)) => {
                strings += 1
            }
            Ok(_) => {}
            Err(_) => errors += 1,
        }
    }
    r.note = format!(
        "streaming iterator, owned values; params={params} log strings={strings} errors={errors}"
    );
    r
}
