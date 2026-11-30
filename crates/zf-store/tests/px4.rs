// SPDX-License-Identifier: AGPL-3.0-or-later
//! Importing a PX4 log end to end, on the synthetic flight from the zf-ingest tests.

#[path = "../../zf-ingest/tests/support/ulog_builder.rs"]
mod ulog_builder;

use zf_ingest::CancelToken;
use zf_store::{ImportOptions, Library};

#[test]
fn imports_a_px4_log() {
    let scratch = std::env::temp_dir().join(format!("zf-test-px4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let log_path = scratch.join("flight.ulg");
    std::fs::write(&log_path, ulog_builder::sample_flight()).unwrap();
    let root = scratch.join("library");
    let mut lib = Library::open(&root).unwrap();
    let outcome = lib
        .import_log(&log_path, &ImportOptions::default(), &CancelToken::new())
        .unwrap();
    assert_eq!(outcome.start_source, Some("gps"));

    let f = &lib.flights().unwrap()[0];
    assert_eq!(f.title.as_deref(), Some("flight"));
    assert_eq!(f.vehicle.as_deref(), Some("PX4_FMU_V6C"));
    assert_eq!(f.start_utc.as_deref(), Some("2024-03-18 14:49:10"));
    assert!((f.duration_s - 10.0).abs() < 1e-6);
    assert!((f.armed_s.unwrap() - 8.5).abs() < 1e-6);
    // Armed from 1.0 s to 9.5 s at 5 m/s; fixes every 0.2 s, so 1.0 to 9.4 s count.
    assert!(
        (f.distance_m.unwrap() - 42.0).abs() < 0.5,
        "{:?}",
        f.distance_m
    );
    assert!((f.max_speed_ms.unwrap() - 5.0).abs() < 1e-6);
    assert!(
        (f.max_alt_m.unwrap() - 10.0).abs() < 1e-3,
        "{:?}",
        f.max_alt_m
    );
    assert!((f.batt_min_v.unwrap() - 15.8).abs() < 1e-3);
    assert!((f.batt_used_mah.unwrap() - 50.0).abs() < 1e-3);
    assert_eq!((f.failsafes, f.errors, f.crashes), (1, 0, 0));
    assert_eq!(f.dir, format!("flights/2024/{}", f.flight_id));

    let conn = lib.catalog().connection();
    let (autopilot, firmware): (String, String) = conn
        .query_row("SELECT autopilot, firmware FROM configs", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(
        (autopilot.as_str(), firmware.as_str()),
        ("px4", "PX4 v1.14.0 (abcdef12)")
    );
    let (kind, frame): (String, String) = conn
        .query_row("SELECT kind, frame FROM vehicles", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((kind.as_str(), frame.as_str()), ("copter", "Quadrotor"));
    // The flight counter is not part of the config.
    let params: Vec<String> = conn
        .prepare("SELECT name FROM config_params ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(params, ["MAV_TYPE", "MPC_XY_VEL_MAX"]);

    // Topics keep their names; instances are told apart by the added column.
    let (rows, instance_field): (i64, String) = conn
        .query_row(
            "SELECT row_count, instance_field FROM series WHERE msg_type = 'battery_status'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((rows, instance_field.as_str()), (102, "multi_id"));
    let instances: i64 = conn
        .query_row(
            "SELECT count(*) FROM series_instances WHERE msg_type = 'battery_status'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(instances, 2);
    let dir = root.join(&f.dir);
    let quoted = |rel: &str| dir.join(rel).to_string_lossy().replace('\'', "''");
    let key: String = conn
        .query_row(
            &format!(
                "SELECT key FROM read_parquet('{}')",
                quoted("telemetry/debug_key_value.parquet")
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(key, "why");

    // Canonical signals at 5.0 s: attitude from the quaternion (level, heading east), position,
    // height from the local position, the first battery, and the mode.
    type Row = (f64, f64, f64, f64, f64, f64, f64, String, Option<f64>);
    let (roll, pitch, yaw, lat, alt_rel, volt, mah, mode, vibe): Row = conn
        .query_row(
            &format!(
                "SELECT roll, pitch, yaw, lat, alt_rel, batt_v, batt_mah, mode, vibe_x
                 FROM read_parquet('{}') WHERE t_us = 105000000",
                quoted("canonical/signals.parquet")
            ),
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .unwrap();
    assert!(roll.abs() < 1e-3 && pitch.abs() < 1e-3, "{roll} {pitch}");
    assert!((yaw - 90.0).abs() < 1e-3, "{yaw}");
    assert!((lat - (47.3977 + 25.0 / 111_195.0)).abs() < 1e-9);
    assert!((alt_rel - 5.0).abs() < 1e-5);
    assert!(
        (volt - 16.3).abs() < 1e-5 && (mah - 25.0).abs() < 1e-4,
        "{volt} {mah}"
    );
    assert_eq!(mode, "Position");
    assert_eq!(vibe, None);
    let returning: i64 = conn
        .query_row(
            &format!(
                "SELECT count(*) FROM read_parquet('{}') WHERE mode = 'Return'",
                quoted("canonical/signals.parquet")
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(returning, 21); // 8.0 s to 10.0 s

    assert_eq!(lib.verify(true).unwrap(), Vec::<String>::new());
    drop(lib);
    let _ = std::fs::remove_dir_all(&scratch);
}
