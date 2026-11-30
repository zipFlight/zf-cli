// SPDX-License-Identifier: AGPL-3.0-or-later
//! The PX4 reader on a synthetic log. Real logs are checked against pyulog by
//! `tools/check_px4.py`.

#[path = "support/ulog_builder.rs"]
mod ulog_builder;

use ulog_builder::{START_US, sample_flight};
use zf_ingest::inspect::Inspection;
use zf_ingest::px4::Px4Log;
use zf_ingest::{CancelToken, LogSource, open_bytes};
use zf_model::{EventKind, LogKind, Severity};

fn read(data: Vec<u8>) -> (zf_ingest::LogSummary, Inspection) {
    let mut sink = Inspection::default();
    let summary = Px4Log::from_bytes(data)
        .read(&mut sink, &CancelToken::new())
        .unwrap();
    (summary, sink)
}

#[test]
fn reads_topics_instances_and_text_columns() {
    let (summary, log) = read(sample_flight());
    assert_eq!(summary.first_t_us, START_US as i64);
    assert_eq!(summary.last_t_us, (START_US + 10_000_000) as i64);
    assert_eq!(summary.skipped_bytes, 0);
    // 1001 attitude, 101 status, 101 position, 51 per battery, 51 GPS, 1 debug.
    assert_eq!(summary.messages, 1001 + 101 + 101 + 51 * 2 + 51 + 1);

    let battery = &log.types["battery_status"];
    assert_eq!(battery.rows, 102);
    assert_eq!(battery.instance_field.as_deref(), Some("multi_id"));
    assert_eq!(battery.instances.get(&0), Some(&51));
    assert_eq!(battery.instances.get(&1), Some(&51));
    let names: Vec<&str> = battery.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        ["multi_id", "voltage_v", "current_a", "discharged_mah"]
    );
    // Currents: 51 samples of 12 A and 51 of 1 A.
    assert!((battery.fields[2].sum - 51.0 * 13.0).abs() < 1e-6);

    let attitude = &log.types["vehicle_attitude"];
    let names: Vec<&str> = attitude.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["multi_id", "q[0]", "q[1]", "q[2]", "q[3]"]);
    assert_eq!(attitude.rows, 1001);

    // A char array is one text column.
    let debug = &log.types["debug_key_value"];
    let names: Vec<&str> = debug.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["multi_id", "key", "value"]);
    assert!((debug.fields[2].sum - 1.5).abs() < 1e-9);
}

#[test]
fn reports_parameters_and_vehicle_facts() {
    let (_, log) = read(sample_flight());
    assert_eq!(log.params["MPC_XY_VEL_MAX"], 12.0);
    assert_eq!(log.params["MAV_TYPE"], 2.0);
    assert_eq!(log.info["firmware"], "PX4 v1.14.0 (abcdef12)");
    assert_eq!(log.info["board"], "PX4_FMU_V6C");
    assert_eq!(log.info["board_uid"], "000200000000393531305104001f0027");
    assert_eq!(log.info["vehicle_kind"], "copter");
    assert_eq!(log.info["frame"], "Quadrotor");
}

#[test]
fn derives_events_from_vehicle_status_and_log_lines() {
    let (_, log) = read(sample_flight());
    let at = |ms: u64| (START_US + ms * 1000) as i64;
    let seen: Vec<(i64, EventKind, &str)> = log
        .events
        .iter()
        .map(|e| (e.t_us, e.kind, e.text.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            (at(0), EventKind::Message, "[logger] Start file log"),
            (at(0), EventKind::Mode, "Position"),
            (at(1000), EventKind::Arm, "Armed"),
            (at(8000), EventKind::Mode, "Return"),
            (at(8000), EventKind::Failsafe, "Failsafe"),
            (
                at(8000),
                EventKind::Message,
                "Failsafe activated: battery low"
            ),
            (at(9500), EventKind::Disarm, "Disarmed"),
            (at(9500), EventKind::Failsafe, "Failsafe cleared"),
        ]
    );
    let by_text = |text: &str| log.events.iter().find(|e| e.text == text).unwrap();
    assert_eq!(by_text("Position").code.as_deref(), Some("mode.position"));
    assert_eq!(by_text("Failsafe").severity, Severity::Warning);
    assert_eq!(by_text("Failsafe cleared").severity, Severity::Info);
    assert_eq!(
        by_text("Failsafe activated: battery low").severity,
        Severity::Warning
    );
}

#[test]
fn a_cut_off_log_keeps_what_was_written() {
    let whole = sample_flight();
    let mut cut = whole.clone();
    cut.truncate(whole.len() * 3 / 4 + 5);
    let (summary, log) = read(cut);
    assert!(
        summary.messages > 900 && summary.messages < 1357,
        "{}",
        summary.messages
    );
    assert!(log.types["vehicle_attitude"].rows > 600);
    assert!(summary.last_t_us < (START_US + 10_000_000) as i64);
    assert_eq!(log.info["board"], "PX4_FMU_V6C");
}

#[test]
fn a_damaged_record_ends_the_log_with_a_warning() {
    let mut data = sample_flight();
    // Claim a message id nobody subscribed, two thirds into the file.
    let from = data.len() * 2 / 3;
    let at = (from..data.len() - 3)
        .find(|i| data[*i + 2] == b'D' && data[*i] == 22)
        .unwrap();
    data[at + 3] = 0xEE;
    data[at + 4] = 0xEE;
    let (summary, log) = read(data);
    assert!(summary.messages > 800 && summary.messages < 1357);
    let last = log.events.last().unwrap();
    assert_eq!(last.code.as_deref(), Some("log.damaged"));
    assert_eq!(last.severity, Severity::Warning);
}

#[test]
fn a_broken_header_is_an_error() {
    let mut data = sample_flight();
    data.truncate(40);
    data.extend([0xFF; 64]);
    let mut sink = Inspection::default();
    let result = Px4Log::from_bytes(data).read(&mut sink, &CancelToken::new());
    // Nothing usable: either the definitions are rejected or no message is delivered.
    match result {
        Err(err) => assert_eq!(err.code(), "ingest.corrupt"),
        Ok(summary) => assert_eq!(summary.messages, 0),
    }
}

#[test]
fn cancellation_stops_the_read() {
    let cancel = CancelToken::new();
    cancel.cancel();
    let mut sink = Inspection::default();
    let err = Px4Log::from_bytes(sample_flight())
        .read(&mut sink, &cancel)
        .unwrap_err();
    assert_eq!(err.code(), "job.cancelled");
}

#[test]
fn open_bytes_picks_the_parser() {
    assert_eq!(
        open_bytes(sample_flight()).unwrap().kind(),
        LogKind::Px4Ulog
    );
    assert!(open_bytes(b"plain text".to_vec()).is_err());
}
