// SPDX-License-Identifier: AGPL-3.0-or-later
//! End-to-end test of the store: build a synthetic ArduPilot log, import it, and check the
//! library folder and catalog.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use zf_ingest::CancelToken;
use zf_model::{EventKind, Severity};
use zf_store::catalog::events_of;
use zf_store::{ImportOptions, Library};

/// A scratch directory that is removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("zf-test-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- minimal DataFlash writer -------------------------------------------------------------

struct Log(Vec<u8>);

impl Log {
    fn new() -> Self {
        let mut log = Log(Vec::new());
        log.fmt(0x80, "FMT", 89, "BBnNZ", "Type,Length,Name,Format,Columns");
        log
    }
    fn text(&mut self, s: &str, width: usize) -> &mut Self {
        let mut bytes = s.as_bytes().to_vec();
        bytes.resize(width, 0);
        self.0.extend(bytes);
        self
    }
    fn head(&mut self, id: u8) -> &mut Self {
        self.0.extend([0xA3, 0x95, id]);
        self
    }
    fn put<const N: usize>(&mut self, bytes: [u8; N]) -> &mut Self {
        self.0.extend(bytes);
        self
    }
    fn fmt(&mut self, id: u8, name: &str, len: u8, format: &str, columns: &str) {
        self.head(0x80)
            .put([id, len])
            .text(name, 4)
            .text(format, 16)
            .text(columns, 64);
    }
}

const SECONDS: u64 = 5;
const IMU_HZ: u64 = 1000;
/// GPS week and milliseconds for 2025-11-27 09:33:20 GPS time.
const GPS_WEEK: u16 = 2394;
const GPS_MS: u32 = 380_000_000;

fn synthetic_log() -> Vec<u8> {
    synthetic_log_with(true)
}

/// The same flight, with or without a GPS on board.
fn synthetic_log_with(gps: bool) -> Vec<u8> {
    let mut log = Log::new();
    log.fmt(10, "MSG", 3 + 8 + 64, "QZ", "TimeUS,Message");
    log.fmt(11, "PARM", 3 + 8 + 16 + 4, "QNf", "TimeUS,Name,Value");
    log.fmt(
        12,
        "GPS",
        3 + 8 + 1 + 1 + 4 + 2 + 4 + 4 + 4 + 4,
        "QBBIHLLef",
        "TimeUS,I,Status,GMS,GWk,Lat,Lng,Alt,Spd",
    );
    log.fmt(
        13,
        "BAT",
        3 + 8 + 1 + 4 + 4 + 4,
        "QBfff",
        "TimeUS,Inst,Volt,Curr,CurrTot",
    );
    log.fmt(14, "IMU", 3 + 8 + 1 + 4 + 4, "QBff", "TimeUS,I,GyrX,AccZ");
    log.fmt(
        15,
        "MODE",
        3 + 8 + 1 + 1 + 1,
        "QMBB",
        "TimeUS,Mode,ModeNum,Rsn",
    );
    log.fmt(16, "EV", 3 + 8 + 1, "QB", "TimeUS,Id");
    log.fmt(17, "ERR", 3 + 8 + 1 + 1, "QBB", "TimeUS,Subsys,ECode");
    // Units: IMU and BAT have an instance column.
    log.fmt(200, "UNIT", 3 + 8 + 1 + 64, "QbZ", "TimeUS,Id,Label");
    log.fmt(
        202,
        "FMTU",
        3 + 8 + 1 + 16 + 16,
        "QBNN",
        "TimeUS,FmtType,UnitIds,MultIds",
    );

    let t0: u64 = 60_000_000; // the log starts 60 s after boot
    for text in [
        "ArduCopter V4.7.0 (1511f271)",
        "MatekH743 001C003B 32335106 35363935",
        "Frame: QUAD/X",
    ] {
        log.head(10).put(t0.to_le_bytes()).text(text, 64);
    }
    for (name, value) in [
        ("BATT_CAPACITY", 6000.0f32),
        ("FRAME_CLASS", 1.0),
        ("STAT_RUNTIME", 73831.0),
    ] {
        log.head(11)
            .put(t0.to_le_bytes())
            .text(name, 16)
            .put(value.to_le_bytes());
    }
    log.head(15).put(t0.to_le_bytes()).put([5, 5, 1]);
    log.head(16).put(t0.to_le_bytes()).put([10]);

    for ms in 0..SECONDS * 1000 {
        let t = t0 + ms * 1000;
        // Two IMUs at 1 kHz each.
        for inst in 0..2u8 {
            let gyr = ((ms % 20) as f32 - 10.0) * if inst == 0 { 1.0 } else { 2.0 };
            log.head(14)
                .put(t.to_le_bytes())
                .put([inst])
                .put(gyr.to_le_bytes())
                .put((-9.81f32).to_le_bytes());
        }
        if ms % 100 == 0 {
            // Battery: 8.4 V falling to 7.9 V, 100 mAh used over the flight.
            let frac = ms as f32 / (SECONDS * 1000) as f32;
            log.head(13)
                .put(t.to_le_bytes())
                .put([0])
                .put((8.4 - 0.5 * frac).to_le_bytes())
                .put(10.0f32.to_le_bytes())
                .put((250.0 + 100.0 * frac).to_le_bytes());
        }
        if gps && ms % 200 == 0 {
            // Fly due north at 10 m/s from 36.72 N, 4.42 W.
            let north_m = 10.0 * ms as f64 / 1000.0;
            let lat = 36.72 + north_m / 111_195.0;
            log.head(12)
                .put(t.to_le_bytes())
                .put([0, 3])
                .put((GPS_MS + ms as u32).to_le_bytes())
                .put(GPS_WEEK.to_le_bytes())
                .put(((lat * 1e7).round() as i32).to_le_bytes())
                .put(((-4.42f64 * 1e7).round() as i32).to_le_bytes())
                .put((3000i32 + ms as i32 / 10).to_le_bytes()) // 30 m rising to 35 m, centimetres
                .put(10.0f32.to_le_bytes());
        }
    }
    let end = t0 + SECONDS * 1_000_000;
    log.head(17)
        .put((end - 1_000_000).to_le_bytes())
        .put([6, 1]); // battery failsafe
    log.head(16).put(end.to_le_bytes()).put([11]);

    // Unit records come late, as in real logs.
    for (id, label) in [(b's', "s"), (b'#', "instance"), (b'v', "V")] {
        log.head(200)
            .put(0u64.to_le_bytes())
            .put([id])
            .text(label, 64);
    }
    log.head(202)
        .put(0u64.to_le_bytes())
        .put([14])
        .text("s#--", 16)
        .text("F---", 16);
    log.head(202)
        .put(0u64.to_le_bytes())
        .put([13])
        .text("s#v--", 16)
        .text("F----", 16);
    log.0
}

fn write_log(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, synthetic_log()).unwrap();
    path
}

#[test]
fn imports_a_log_into_a_library() {
    let scratch = Scratch::new("import");
    let log_path = write_log(scratch.path(), "00000001.BIN");
    let root = scratch.path().join("library");
    let mut lib = Library::open(&root).unwrap();

    let outcome = lib
        .import_log(&log_path, &ImportOptions::default(), &CancelToken::new())
        .unwrap();
    assert!(!outcome.already_imported);
    assert_eq!(outcome.flight_id.len(), 16);
    assert_eq!(outcome.skipped_bytes, 0);

    // Catalog row with the computed statistics.
    let flights = lib.flights().unwrap();
    assert_eq!(flights.len(), 1);
    let f = &flights[0];
    assert_eq!(f.flight_id, outcome.flight_id);
    assert_eq!(f.title.as_deref(), Some("00000001"));
    assert_eq!(f.vehicle.as_deref(), Some("MatekH743"));
    // GPS time minus 18 leap seconds.
    assert_eq!(f.start_utc.as_deref(), Some("2025-11-27 09:33:02"));
    assert!((f.duration_s - 5.0).abs() < 0.01, "{}", f.duration_s);
    assert!((f.armed_s.unwrap() - 5.0).abs() < 0.01);
    // 10 m/s for 4.8 s between the first and last fix.
    assert!(
        (f.distance_m.unwrap() - 48.0).abs() < 0.5,
        "{:?}",
        f.distance_m
    );
    assert!((f.max_speed_ms.unwrap() - 10.0).abs() < 1e-6);
    assert!(
        (f.batt_used_mah.unwrap() - 98.0).abs() < 0.5,
        "{:?}",
        f.batt_used_mah
    );
    assert!(
        (f.batt_min_v.unwrap() - 7.91).abs() < 0.01,
        "{:?}",
        f.batt_min_v
    );
    assert_eq!((f.failsafes, f.errors, f.crashes), (1, 0, 0));
    assert_eq!(f.dir, format!("flights/2025/{}", f.flight_id));

    // Files on disk.
    let dir = root.join(&f.dir);
    for rel in [
        "source/00000001.BIN",
        "params.param",
        "canonical/track.parquet",
        "canonical/signals.parquet",
        "telemetry/IMU.parquet",
        "telemetry/IMU.l1.parquet",
        "telemetry/BAT.parquet",
        "telemetry/GPS.parquet",
    ] {
        assert!(dir.join(rel).exists(), "missing {rel}");
    }
    assert!(
        !dir.join("telemetry/BAT.l1.parquet").exists(),
        "low-rate types get no level"
    );
    assert!(!root.join("staging").join(&f.flight_id).exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("params.param")).unwrap(),
        "BATT_CAPACITY,6000\nFRAME_CLASS,1\nSTAT_RUNTIME,73831\n"
    );

    // Series index.
    let conn = lib.catalog().connection();
    let (rows, rate, instance_field, level): (i64, f64, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT row_count, rate_hz, instance_field, level_path FROM series WHERE msg_type = 'IMU'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(rows, (SECONDS * IMU_HZ * 2) as i64);
    assert!((rate - 1000.0).abs() < 1.0, "{rate}");
    assert_eq!(instance_field.as_deref(), Some("I"));
    assert_eq!(level.as_deref(), Some("telemetry/IMU.l1.parquet"));
    let unit: Option<String> = conn
        .query_row(
            "SELECT unit FROM series_fields WHERE msg_type = 'BAT' AND field = 'Volt'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unit.as_deref(), Some("V"));
    let instances: i64 = conn
        .query_row(
            "SELECT count(*) FROM series_instances WHERE msg_type = 'IMU'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(instances, 2);

    // Telemetry is readable in place, and the level holds the extremes of each 20 ms bucket.
    let imu = dir
        .join("telemetry/IMU.parquet")
        .to_string_lossy()
        .replace('\'', "''");
    let (n, min, max): (i64, f64, f64) = conn
        .query_row(
            &format!(
                "SELECT count(*), min(GyrX), max(GyrX) FROM read_parquet('{imu}') WHERE I = 1"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((n, min, max), ((SECONDS * IMU_HZ) as i64, -20.0, 18.0));
    let level = dir
        .join("telemetry/IMU.l1.parquet")
        .to_string_lossy()
        .replace('\'', "''");
    let (buckets, lo, hi): (i64, f64, f64) = conn
        .query_row(
            &format!("SELECT count(*), min(GyrX_min), max(GyrX_max) FROM read_parquet('{level}') WHERE I = 0"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((buckets, lo, hi), ((SECONDS * 50) as i64, -10.0, 9.0));

    // Canonical signals: one row per 100 ms, firmware-neutral names, nulls where the log has
    // no source for a signal.
    let signals = dir
        .join("canonical/signals.parquet")
        .to_string_lossy()
        .replace('\'', "''");
    let (rows, step, lat, volts, rolls, modes): (i64, i64, i64, i64, i64, i64) = conn
        .query_row(
            &format!(
                "SELECT count(*), max(t_us) - min(t_us), count(lat), count(batt_v), count(roll),
                        count(*) FILTER (WHERE mode = 'Loiter')
                 FROM read_parquet('{signals}')"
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
                ))
            },
        )
        .unwrap();
    assert_eq!((rows, step), (51, 5_000_000));
    assert_eq!((lat, volts, modes), (51, 51, 51));
    assert_eq!(rolls, 0, "the log has no attitude messages");
    // At 62.0 s: the fix logged at that instant, and the battery sample of the same instant.
    let (lat, speed, volt): (f64, f64, f64) = conn
        .query_row(
            &format!(
                "SELECT lat, speed, batt_v FROM read_parquet('{signals}') WHERE t_us = 62000000"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!((lat - (36.72 + 20.0 / 111_195.0)).abs() < 1e-6, "{lat}");
    assert!((speed - 10.0).abs() < 1e-6);
    assert!((volt - 8.2).abs() < 1e-3, "{volt}");

    // Events.
    let events = events_of(lib.catalog(), &f.flight_id).unwrap();
    let kinds: Vec<EventKind> = events
        .iter()
        .filter(|e| e.kind != EventKind::Message)
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            EventKind::Mode,
            EventKind::Arm,
            EventKind::Failsafe,
            EventKind::Disarm
        ]
    );
    let failsafe = events
        .iter()
        .find(|e| e.kind == EventKind::Failsafe)
        .unwrap();
    assert_eq!(failsafe.severity, Severity::Warning);
    assert_eq!(failsafe.code.as_deref(), Some("failsafe.battery"));
    assert_eq!(
        events
            .iter()
            .find(|e| e.kind == EventKind::Mode)
            .unwrap()
            .text,
        "Loiter"
    );

    // A burst of two records has no rate.
    let burst_rate: Option<f64> = conn
        .query_row(
            "SELECT rate_hz FROM series WHERE msg_type = 'EV'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(burst_rate, None);

    // Parameters are stored once per distinct set, without the self-adjusting ones.
    let params: i64 = conn
        .query_row("SELECT count(*) FROM config_params", [], |r| r.get(0))
        .unwrap();
    assert_eq!(params, 2);

    assert_eq!(lib.verify(true).unwrap(), Vec::<String>::new());
}

#[test]
fn importing_twice_changes_nothing() {
    let scratch = Scratch::new("twice");
    let log_path = write_log(scratch.path(), "a.BIN");
    let copy_path = write_log(scratch.path(), "same-content-other-name.BIN");
    let root = scratch.path().join("library");
    let mut lib = Library::open(&root).unwrap();
    let first = lib
        .import_log(&log_path, &ImportOptions::default(), &CancelToken::new())
        .unwrap();
    let again = lib
        .import_log(&log_path, &ImportOptions::default(), &CancelToken::new())
        .unwrap();
    let renamed = lib
        .import_log(&copy_path, &ImportOptions::default(), &CancelToken::new())
        .unwrap();
    assert!(again.already_imported && renamed.already_imported);
    assert_eq!(again.flight_id, first.flight_id);
    assert_eq!(renamed.flight_id, first.flight_id);
    assert_eq!(lib.flights().unwrap().len(), 1);
    let events: i64 = lib
        .catalog()
        .connection()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(events, 3 + 4); // three text messages, four other events

    // The library survives being closed and reopened.
    drop(lib);
    let lib = Library::open(&root).unwrap();
    assert_eq!(lib.flights().unwrap().len(), 1);
}

#[test]
fn linked_imports_leave_the_original_in_place() {
    let scratch = Scratch::new("link");
    let log_path = write_log(scratch.path(), "linked.BIN");
    let root = scratch.path().join("library");
    let mut lib = Library::open(&root).unwrap();
    lib.import_log(
        &log_path,
        &ImportOptions {
            link: true,
            ..Default::default()
        },
        &CancelToken::new(),
    )
    .unwrap();
    let f = &lib.flights().unwrap()[0];
    assert!(!root.join(&f.dir).join("source").exists());
    let (linked, orig): (bool, String) = lib
        .catalog()
        .connection()
        .query_row("SELECT linked, orig_path FROM files", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert!(linked);
    assert_eq!(orig, log_path.to_string_lossy());
}

#[test]
fn failed_imports_leave_nothing_behind() {
    let scratch = Scratch::new("fail");
    let root = scratch.path().join("library");
    let mut lib = Library::open(&root).unwrap();

    let not_a_log = scratch.path().join("holiday.mp4");
    std::fs::write(&not_a_log, b"\x00\x00\x00\x18ftypmp42 definitely not a log").unwrap();
    let err = lib
        .import_log(&not_a_log, &ImportOptions::default(), &CancelToken::new())
        .unwrap_err();
    assert_eq!(err.code(), "ingest.unsupported_format");

    // A cancelled import: the log is long enough to reach the first cancellation check.
    let log_path = write_log(scratch.path(), "cancelled.BIN");
    let cancel = CancelToken::new();
    cancel.cancel();
    let err = lib
        .import_log(&log_path, &ImportOptions::default(), &cancel)
        .unwrap_err();
    assert_eq!(err.code(), "job.cancelled");

    assert_eq!(lib.flights().unwrap().len(), 0);
    let staged = std::fs::read_dir(root.join("staging"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(staged, 0);
    let flights_on_disk = std::fs::read_dir(root.join("flights")).unwrap().count();
    assert_eq!(flights_on_disk, 0);
}

#[test]
fn verify_reports_damage() {
    let scratch = Scratch::new("verify");
    let log_path = write_log(scratch.path(), "v.BIN");
    let root = scratch.path().join("library");
    let mut lib = Library::open(&root).unwrap();
    lib.import_log(&log_path, &ImportOptions::default(), &CancelToken::new())
        .unwrap();
    let dir = root.join(&lib.flights().unwrap()[0].dir);

    std::fs::remove_file(dir.join("telemetry/BAT.parquet")).unwrap();
    std::fs::write(dir.join("source/v.BIN"), b"tampered").unwrap();
    let problems = lib.verify(true).unwrap();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems
            .iter()
            .any(|p| p.contains("BAT") && p.contains("missing file"))
    );
    assert!(problems.iter().any(|p| p.contains("original changed")));
    // Without hashing, only the missing file is noticed.
    assert_eq!(lib.verify(false).unwrap().len(), 1);
}

#[test]
fn logs_without_gps_take_their_date_from_the_path() {
    let scratch = Scratch::new("dates");
    let dated = scratch.path().join("BFQ").join("2026-11-29");
    let plain = scratch.path().join("plain");
    std::fs::create_dir_all(&dated).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    let no_gps = synthetic_log_with(false);
    std::fs::write(dated.join("00000083.BIN"), &no_gps).unwrap();
    // A second flight (one more byte of trailing padding makes it a different file).
    let mut other = no_gps.clone();
    other.push(0);
    std::fs::write(plain.join("00000084.BIN"), &other).unwrap();

    let root = scratch.path().join("library");
    let mut lib = Library::open(&root).unwrap();
    let cancel = CancelToken::new();
    let from_path = lib
        .import_log(
            &dated.join("00000083.BIN"),
            &ImportOptions::default(),
            &cancel,
        )
        .unwrap();
    assert_eq!(from_path.start_source, Some("path"));
    let undated = lib
        .import_log(
            &plain.join("00000084.BIN"),
            &ImportOptions::default(),
            &cancel,
        )
        .unwrap();
    assert_eq!(undated.start_source, None);

    let flights = lib.flights().unwrap();
    assert_eq!(flights[0].start_utc.as_deref(), Some("2026-11-29 00:00:00"));
    assert_eq!(flights[0].start_source.as_deref(), Some("path"));
    assert_eq!(
        flights[0].dir,
        format!("flights/2026/{}", from_path.flight_id)
    );
    assert_eq!(flights[0].distance_m, None);
    assert_eq!(flights[1].start_utc, None);
    assert_eq!(
        flights[1].dir,
        format!("flights/undated/{}", undated.flight_id)
    );

    // The same file seen again in a dated folder gives the undated flight its date.
    let later = scratch.path().join("2026-11-30 evening");
    std::fs::create_dir_all(&later).unwrap();
    std::fs::write(later.join("00000084.BIN"), &other).unwrap();
    let again = lib
        .import_log(
            &later.join("00000084.BIN"),
            &ImportOptions::default(),
            &cancel,
        )
        .unwrap();
    assert!(again.already_imported && again.date_updated);
    // A date from the user replaces one read from a path, and is used as given.
    let by_user = ImportOptions {
        date_unix_us: zf_store::parse_user_date("2026-11-29 16:10"),
        ..Default::default()
    };
    let fixed = lib
        .import_log(&dated.join("00000083.BIN"), &by_user, &cancel)
        .unwrap();
    assert!(fixed.date_updated);
    assert_eq!(fixed.start_source, Some("user"));
    // Once dated, importing again changes nothing.
    let third = lib
        .import_log(
            &later.join("00000084.BIN"),
            &ImportOptions::default(),
            &cancel,
        )
        .unwrap();
    assert!(!third.date_updated);

    let flights = lib.flights().unwrap();
    assert_eq!(flights[0].start_utc.as_deref(), Some("2026-11-30 00:00:00"));
    assert_eq!(flights[1].start_utc.as_deref(), Some("2026-11-29 16:10:00"));
    assert_eq!(flights[1].start_source.as_deref(), Some("user"));
    assert_eq!(lib.verify(false).unwrap(), Vec::<String>::new());
}

#[test]
fn gps_time_is_never_replaced() {
    let scratch = Scratch::new("gpswins");
    let dated = scratch.path().join("2020-01-01");
    std::fs::create_dir_all(&dated).unwrap();
    let log_path = write_log(&dated, "g.BIN");
    let mut lib = Library::open(&scratch.path().join("library")).unwrap();
    let by_user = ImportOptions {
        date_unix_us: zf_store::parse_user_date("2021-02-03"),
        ..Default::default()
    };
    let first = lib
        .import_log(&log_path, &by_user, &CancelToken::new())
        .unwrap();
    assert_eq!(first.start_source, Some("gps"));
    let again = lib
        .import_log(&log_path, &by_user, &CancelToken::new())
        .unwrap();
    assert!(!again.date_updated);
    assert_eq!(
        lib.flights().unwrap()[0].start_utc.as_deref(),
        Some("2025-11-27 09:33:02")
    );
}

#[test]
fn version_1_libraries_are_upgraded() {
    let scratch = Scratch::new("migrate");
    let root = scratch.path().join("library");
    std::fs::create_dir_all(&root).unwrap();
    {
        let conn = duckdb::Connection::open(root.join("catalog.duckdb")).unwrap();
        conn.execute_batch(zf_store::schema::SCHEMA_V1).unwrap();
        conn.execute_batch(
            "INSERT INTO schema_version VALUES (1, now()::TIMESTAMP);
             INSERT INTO flights (flight_id, title, start_utc, first_t_us, last_t_us, duration_s, dir, imported_at)
             VALUES ('aaaa', 'with gps', TIMESTAMP '2026-11-20 11:43:42', 0, 1, 1.0, 'flights/2026/aaaa', now()::TIMESTAMP),
                    ('bbbb', 'without', NULL, 0, 1, 1.0, 'flights/undated/bbbb', now()::TIMESTAMP);",
        )
        .unwrap();
    }
    let lib = Library::open(&root).unwrap();
    let flights = lib.flights().unwrap();
    assert_eq!(flights[0].start_source.as_deref(), Some("gps"));
    assert_eq!(flights[1].start_source, None);
    let versions: i64 = lib
        .catalog()
        .connection()
        .query_row("SELECT max(version) FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(versions, i64::from(zf_store::schema::SCHEMA_VERSION));
    // Opening again applies nothing twice.
    drop(lib);
    assert_eq!(Library::open(&root).unwrap().flights().unwrap().len(), 2);
}

#[test]
fn reimport_replaces_and_remove_deletes() {
    let scratch = Scratch::new("replace");
    let log_path = write_log(scratch.path(), "r.BIN");
    let root = scratch.path().join("library");
    let mut lib = Library::open(&root).unwrap();
    let cancel = CancelToken::new();
    let first = lib
        .import_log(&log_path, &ImportOptions::default(), &cancel)
        .unwrap();
    let dir = root.join(&lib.flights().unwrap()[0].dir);
    // A derived file is missing, as after an upgrade that introduced it.
    std::fs::remove_file(dir.join("canonical/signals.parquet")).unwrap();

    let replace = ImportOptions {
        replace: true,
        ..Default::default()
    };
    let second = lib.import_log(&log_path, &replace, &cancel).unwrap();
    assert!(!second.already_imported);
    assert_eq!(second.flight_id, first.flight_id);
    assert!(dir.join("canonical/signals.parquet").exists());
    assert_eq!(lib.flights().unwrap().len(), 1);
    let events: i64 = lib
        .catalog()
        .connection()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(events, 3 + 4, "rows are replaced, not added");

    assert!(lib.remove_flight(&first.flight_id).unwrap());
    assert!(!lib.remove_flight(&first.flight_id).unwrap());
    assert!(!dir.exists());
    assert_eq!(lib.flights().unwrap().len(), 0);
    for table in [
        "files",
        "series",
        "series_fields",
        "series_instances",
        "events",
    ] {
        let rows: i64 = lib
            .catalog()
            .connection()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "{table}");
    }
    // And it can come back.
    assert!(
        !lib.import_log(&log_path, &ImportOptions::default(), &cancel)
            .unwrap()
            .already_imported
    );
}
