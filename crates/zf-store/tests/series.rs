// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading telemetry for plots, on the synthetic PX4 flight.

#[path = "../../zf-ingest/tests/support/ulog_builder.rs"]
mod ulog_builder;

use zf_ingest::CancelToken;
use zf_store::{ImportOptions, Library, SeriesData, SeriesRequest};

/// Shorthand for the tests: read one series.
fn read(
    lib: &Library,
    id: &str,
    msg_type: &str,
    field: &str,
    instance: Option<i64>,
    range: (f64, f64),
    buckets: u32,
) -> zf_store::Result<SeriesData> {
    let request = SeriesRequest {
        msg_type: msg_type.into(),
        field: field.into(),
        instance,
        from_s: range.0,
        to_s: range.1,
        buckets,
    };
    lib.series_data(id, &request)
}

fn library(name: &str) -> (std::path::PathBuf, Library, String) {
    let dir = std::env::temp_dir().join(format!("zf-test-series-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("flight.ulg");
    std::fs::write(&log, ulog_builder::sample_flight()).unwrap();
    let mut lib = Library::open(&dir.join("library")).unwrap();
    let id = lib
        .import_log(&log, &ImportOptions::default(), &CancelToken::new())
        .unwrap()
        .flight_id;
    (dir, lib, id)
}

#[test]
fn lists_what_can_be_plotted() {
    let (dir, lib, id) = library("index");
    let index = lib.series_index(&id).unwrap();
    let names: Vec<&str> = index.iter().map(|s| s.msg_type.as_str()).collect();
    assert_eq!(
        names,
        [
            "Signals",
            "battery_status",
            "debug_key_value",
            "vehicle_attitude",
            "vehicle_gps_position",
            "vehicle_local_position",
            "vehicle_status"
        ]
    );
    let signals = &index[0];
    assert!(
        signals
            .fields
            .iter()
            .any(|f| f.name == "alt_rel" && f.unit.as_deref() == Some("m"))
    );
    assert!(signals.fields.iter().all(|f| f.name != "mode" && f.numeric));
    let battery = &index[1];
    assert_eq!(battery.instances, [0, 1]);
    let fields: Vec<&str> = battery.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        fields,
        ["voltage_v", "current_a", "discharged_mah"],
        "the instance column is not a field"
    );
    let debug = &index[2];
    let key = debug.fields.iter().find(|f| f.name == "key").unwrap();
    assert!(!key.numeric, "text cannot be plotted");
    assert!(lib.series_index("nope").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reduces_a_series_to_buckets() {
    let (dir, lib, id) = library("data");
    // Battery 0 sags from 16.8 V to 15.8 V over ten seconds, sampled every 0.2 s.
    let all = read(
        &lib,
        &id,
        "battery_status",
        "voltage_v",
        None,
        (0.0, 10.0),
        1000,
    )
    .unwrap();
    assert_eq!(
        (all.samples, all.t_s.len()),
        (51, 51),
        "fewer samples than buckets: each its own"
    );
    assert!((all.min[0] - 16.8).abs() < 1e-5 && (all.max[50] - 15.8).abs() < 1e-5);
    assert_eq!(all.min, all.max);
    assert!(all.t_s[0].abs() < 1e-9 && (all.t_s[50] - 10.0).abs() < 1e-9);

    // Ten buckets: each holds the range of its five samples, and they join up.
    let few = read(
        &lib,
        &id,
        "battery_status",
        "voltage_v",
        Some(0),
        (0.0, 10.0),
        10,
    )
    .unwrap();
    assert_eq!((few.samples, few.t_s.len()), (51, 10));
    assert!(few.min.iter().zip(&few.max).all(|(lo, hi)| lo < hi));
    assert!((few.max[0] - 16.8).abs() < 1e-5 && (few.min[9] - 15.8).abs() < 1e-5);
    assert!(few.t_s.windows(2).all(|w| w[0] < w[1]));

    // The other battery is another series.
    let second = read(
        &lib,
        &id,
        "battery_status",
        "voltage_v",
        Some(1),
        (0.0, 10.0),
        10,
    )
    .unwrap();
    assert!(second.min.iter().all(|v| (v - 25.2).abs() < 1e-5));

    // A part of the flight only.
    let part = read(
        &lib,
        &id,
        "battery_status",
        "voltage_v",
        None,
        (4.0, 6.0),
        100,
    )
    .unwrap();
    assert_eq!(part.samples, 11);
    assert!(part.t_s.iter().all(|t| (4.0..=6.0).contains(t)));

    // The canonical signals are read the same way.
    let height = read(&lib, &id, "Signals", "alt_rel", None, (0.0, 10.0), 20).unwrap();
    assert_eq!(height.t_s.len(), 20);
    assert!(height.min[0] < 0.5 && height.max[19] > 9.5);

    // The high-rate attitude (100 Hz here, below the level threshold) comes from the full file.
    let attitude = read(&lib, &id, "vehicle_attitude", "q[0]", None, (0.0, 10.0), 50).unwrap();
    assert_eq!((attitude.samples, attitude.t_s.len()), (1001, 50));

    // What cannot be read says so.
    for (msg_type, field) in [
        ("battery_status", "nope"),
        ("nope", "voltage_v"),
        ("debug_key_value", "key"),
        ("battery_status", "multi_id"),
        ("Signals", "mode"),
        ("battery_status", "voltage_v\" FROM x; --"),
    ] {
        let err = read(&lib, &id, msg_type, field, None, (0.0, 10.0), 10).unwrap_err();
        assert_eq!(err.code(), "store.invalid", "{msg_type}.{field}");
    }
    assert!(
        read(
            &lib,
            &id,
            "battery_status",
            "voltage_v",
            None,
            (5.0, 5.0),
            10
        )
        .is_err()
    );
    assert!(
        read(
            &lib,
            "nope",
            "battery_status",
            "voltage_v",
            None,
            (0.0, 1.0),
            10
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(dir);
}
