// SPDX-License-Identifier: AGPL-3.0-or-later
//! The queries behind the app's screens, on a small library of synthetic PX4 flights.

#[path = "../../zf-ingest/tests/support/ulog_builder.rs"]
mod ulog_builder;

use std::path::{Path, PathBuf};

use ulog_builder::{START_US, ULog, sample_flight};
use zf_ingest::CancelToken;
use zf_store::query::collect_logs;
use zf_store::{FlightFilter, FlightPatch, FlightSort, ImportOptions, Library, SortKey};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("zf-test-query-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// The sample flight with one more log line, which makes it a different file.
fn variant(note: &str) -> Vec<u8> {
    let mut log = ULog(sample_flight());
    log.text(b'6', START_US + 10_000_000, note);
    log.0
}

/// A library with three flights: "alpha" and "bravo" with GPS time (the same day), and
/// "charlie", renamed and rated by the user.
fn library(root: &Path) -> (Library, Vec<String>) {
    let logs = root.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let mut lib = Library::open(&root.join("library")).unwrap();
    let mut ids = Vec::new();
    for name in ["alpha", "bravo", "charlie"] {
        let path = logs.join(format!("{name}.ulg"));
        std::fs::write(&path, variant(name)).unwrap();
        let outcome = lib
            .import_log(&path, &ImportOptions::default(), &CancelToken::new())
            .unwrap();
        ids.push(outcome.flight_id);
    }
    let patch = FlightPatch {
        title: Some("Evening at the Quarry".into()),
        notes: Some("Windy. Tested the new props.".into()),
        location: Some("Old quarry".into()),
        rating: Some(4),
        tags: None,
        vehicle_id: None,
    };
    assert!(lib.catalog().update_flight(&ids[2], &patch).unwrap());
    (lib, ids)
}

fn titles(lib: &Library, filter: &FlightFilter, sort: FlightSort) -> Vec<String> {
    let rows = lib.catalog().query_flights(filter, sort).unwrap();
    rows.into_iter()
        .map(|f| f.title.unwrap_or_default())
        .collect()
}

#[test]
fn filters_and_sorts_the_flight_list() {
    let dir = scratch("list");
    let (lib, ids) = library(&dir.0);
    let all = FlightFilter::default();
    let by_title = FlightSort {
        by: SortKey::Title,
        descending: false,
    };
    assert_eq!(
        titles(&lib, &all, by_title),
        ["alpha", "bravo", "Evening at the Quarry"]
    );
    let newest_first = FlightSort::default();
    assert_eq!(titles(&lib, &all, newest_first).len(), 3);

    // Text search looks at title, notes, location and vehicle; every word must match.
    let text = |t: &str| FlightFilter {
        text: Some(t.into()),
        ..Default::default()
    };
    assert_eq!(
        titles(&lib, &text("quarry"), by_title),
        ["Evening at the Quarry"]
    );
    assert_eq!(
        titles(&lib, &text("props windy"), by_title),
        ["Evening at the Quarry"]
    );
    assert_eq!(
        titles(&lib, &text("props sunny"), by_title),
        Vec::<String>::new()
    );
    assert_eq!(titles(&lib, &text("fmu_v6c"), by_title).len(), 3);
    assert_eq!(titles(&lib, &text("100%"), by_title), Vec::<String>::new());

    let rated = FlightFilter {
        min_rating: Some(3),
        ..Default::default()
    };
    assert_eq!(titles(&lib, &rated, by_title), ["Evening at the Quarry"]);

    // Every sample flight has a failsafe and none has a crash.
    let flags = |f: &[&str]| FlightFilter {
        flags: f.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    assert_eq!(titles(&lib, &flags(&["failsafe"]), by_title).len(), 3);
    assert_eq!(titles(&lib, &flags(&["crash"]), by_title).len(), 0);
    assert_eq!(
        titles(&lib, &flags(&["crash", "failsafe"]), by_title).len(),
        3
    );

    // All three flew on 2024-03-18.
    let dates = |from: &str, to: &str| FlightFilter {
        date_from: Some(from.into()),
        date_to: Some(to.into()),
        ..Default::default()
    };
    assert_eq!(
        titles(&lib, &dates("2024-03-18", "2024-03-18"), by_title).len(),
        3
    );
    assert_eq!(titles(&lib, &dates("2024-03-19", ""), by_title).len(), 0);
    assert_eq!(titles(&lib, &dates("", "2024-03-17"), by_title).len(), 0);
    assert!(
        lib.catalog()
            .query_flights(&dates("soon", ""), by_title)
            .is_err()
    );

    let vehicles = lib.catalog().vehicles().unwrap();
    assert_eq!(vehicles.len(), 1);
    assert_eq!(
        (vehicles[0].name.as_str(), vehicles[0].flights),
        ("PX4_FMU_V6C", 3)
    );
    let of_vehicle = FlightFilter {
        vehicle_id: Some(vehicles[0].vehicle_id.clone()),
        ..Default::default()
    };
    assert_eq!(titles(&lib, &of_vehicle, by_title).len(), 3);
    let other = FlightFilter {
        vehicle_id: Some("v-none".into()),
        ..Default::default()
    };
    assert_eq!(titles(&lib, &other, by_title).len(), 0);

    let row = &lib.catalog().query_flights(&rated, by_title).unwrap()[0];
    assert_eq!(row.flight_id, ids[2]);
    assert_eq!(
        (row.rating, row.location.as_deref()),
        (Some(4), Some("Old quarry"))
    );
    assert_eq!((row.failsafes, row.markers), (1, 0));
    let preview = row.track_preview.as_ref().unwrap().as_array().unwrap();
    assert!(preview.len() > 10 && preview[0].as_array().unwrap().len() == 2);

    // The sample flights are around 47.3977 N, 8.5456 E. Areas are west, south, east, north.
    let area = |bbox: [f64; 4]| FlightFilter {
        bbox: Some(bbox),
        ..Default::default()
    };
    assert_eq!(
        titles(&lib, &area([8.0, 47.0, 9.0, 48.0]), by_title).len(),
        3
    );
    assert_eq!(
        titles(&lib, &area([8.5455, 47.3976, 8.5457, 47.3978]), by_title).len(),
        3
    );
    assert_eq!(
        titles(&lib, &area([9.0, 47.0, 10.0, 48.0]), by_title).len(),
        0
    );
    assert_eq!(
        titles(&lib, &area([8.0, 48.0, 9.0, 49.0]), by_title).len(),
        0
    );
    assert_eq!(
        titles(&lib, &area([-200.0, -85.0, 200.0, 85.0]), by_title).len(),
        3
    );
    // Across the date line: from 170 E eastwards to 10 E covers Europe; to 170 W does not.
    assert_eq!(
        titles(&lib, &area([170.0, 0.0, 370.0, 60.0]), by_title).len(),
        3
    );
    assert_eq!(
        titles(&lib, &area([170.0, 0.0, 190.0, 60.0]), by_title).len(),
        0
    );
    assert!(
        lib.catalog()
            .query_flights(&area([0.0, 50.0, 1.0, 40.0]), by_title)
            .is_err()
    );

    // A height profile for thumbnails: the sample flight climbs steadily to 10 m.
    let profile = row.alt_preview.as_ref().unwrap().as_array().unwrap();
    assert_eq!(profile.len(), 64);
    assert!(profile[0].as_f64().unwrap() < 0.5 && profile[63].as_f64().unwrap() > 9.5);

    let info = lib.info().unwrap();
    assert_eq!((info.flights, info.vehicles), (3, 1));
    assert!((info.total_duration_s - 30.0).abs() < 1e-6);
}

#[test]
fn shows_and_edits_one_flight() {
    let dir = scratch("detail");
    let (lib, ids) = library(&dir.0);
    let detail = lib.catalog().flight_detail(&ids[2]).unwrap().unwrap();
    assert_eq!(detail.row.title.as_deref(), Some("Evening at the Quarry"));
    assert_eq!(
        detail.notes.as_deref(),
        Some("Windy. Tested the new props.")
    );
    assert_eq!(detail.firmware.as_deref(), Some("PX4 v1.14.0 (abcdef12)"));
    assert_eq!(detail.autopilot.as_deref(), Some("px4"));
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].name.as_deref(), Some("charlie.ulg"));
    assert!(!detail.files[0].linked);
    let battery = detail
        .series
        .iter()
        .find(|s| s.msg_type == "battery_status")
        .unwrap();
    assert_eq!((battery.rows, battery.fields), (102, 4));
    assert!(lib.catalog().flight_detail("nope").unwrap().is_none());

    // Events, all and only the serious ones.
    let events = lib.catalog().events(&ids[0], 0).unwrap();
    assert_eq!(events.len(), 9);
    assert_eq!(events[0].t_s, 0.0);
    let serious = lib.catalog().events(&ids[0], 2).unwrap();
    let kinds: Vec<&str> = serious.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["failsafe", "message"]);
    assert!((serious[0].t_s - 8.0).abs() < 1e-9);

    // An empty text clears a field, a field left out stays, 0 clears the rating.
    let patch = FlightPatch {
        notes: Some("  ".into()),
        rating: Some(0),
        ..Default::default()
    };
    assert!(lib.catalog().update_flight(&ids[2], &patch).unwrap());
    let detail = lib.catalog().flight_detail(&ids[2]).unwrap().unwrap();
    assert_eq!((detail.notes, detail.row.rating), (None, None));
    assert_eq!(detail.row.location.as_deref(), Some("Old quarry"));
    assert!(
        lib.catalog()
            .update_flight(&ids[2], &FlightPatch::default())
            .unwrap()
    );
    assert!(!lib.catalog().update_flight("nope", &patch).unwrap());
    let bad = FlightPatch {
        rating: Some(9),
        ..Default::default()
    };
    assert!(lib.catalog().update_flight(&ids[2], &bad).is_err());
}

#[test]
fn reduces_a_flight_to_an_overview() {
    let dir = scratch("overview");
    let (lib, ids) = library(&dir.0);
    let wanted: Vec<String> = ["alt_rel", "batt_v", "vibe_x", "mode", "no_such"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let overview = lib.overview(&ids[0], &wanted, 20).unwrap();
    assert_eq!(overview.t_s.len(), 20);
    let names: Vec<&str> = overview.signals.keys().map(String::as_str).collect();
    assert_eq!(names, ["alt_rel", "batt_v", "vibe_x"]);
    // The flight climbs 1 m/s for 10 s and the battery sags from 16.8 V to 15.8 V.
    let alt = &overview.signals["alt_rel"];
    assert!(alt[0].unwrap() < 0.5 && alt[19].unwrap() > 9.5, "{alt:?}");
    assert!(alt.windows(2).all(|w| w[0].unwrap() < w[1].unwrap()));
    let volts = &overview.signals["batt_v"];
    assert!((volts[0].unwrap() - 16.8).abs() < 0.05 && (volts[19].unwrap() - 15.8).abs() < 0.05);
    assert!(overview.signals["vibe_x"].iter().all(Option::is_none));
    assert!(overview.t_s[0] < 0.5 && overview.t_s[19] > 9.5);
    assert!(lib.overview("nope", &wanted, 20).is_err());
}

#[test]
fn finds_logs_in_folders() {
    let dir = scratch("collect");
    let root = &dir.0;
    std::fs::create_dir_all(root.join("a/2026-11-29")).unwrap();
    for rel in [
        "a/2026-11-29/00000083.BIN",
        "a/one.ulg",
        "a/notes.txt",
        "a/video.mp4",
        "single.bin",
    ] {
        std::fs::write(root.join(rel), b"x").unwrap();
    }
    let found = collect_logs(&[
        root.join("a"),
        root.join("single.bin"),
        root.join("a/one.ulg"),
    ]);
    let rel: Vec<String> = found
        .iter()
        .map(|p| {
            p.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(
        rel,
        ["a/2026-11-29/00000083.BIN", "a/one.ulg", "single.bin"]
    );
    // A file given by name is passed on as it is; the importer says what is wrong with it.
    assert_eq!(collect_logs(&[root.join("a/notes.txt")]).len(), 1);
}

#[test]
fn tags_flights() {
    let dir = scratch("tags");
    let (mut lib, ids) = library(&dir.0);
    let tag = |list: &[&str]| FlightPatch {
        tags: Some(list.iter().map(|s| s.to_string()).collect()),
        ..Default::default()
    };
    let cat = lib.catalog();
    // Typed loosely: spaces, a repeat in other case, an empty one.
    assert!(
        cat.update_flight(&ids[0], &tag(&["  Long  range ", "FPV", "fpv", ""]))
            .unwrap()
    );
    // The same tag in another spelling joins the existing one.
    assert!(
        cat.update_flight(&ids[1], &tag(&["fpv", "new battery"]))
            .unwrap()
    );
    assert_eq!(
        cat.flight_detail(&ids[0]).unwrap().unwrap().row.tags,
        ["FPV", "Long range"]
    );
    assert_eq!(
        cat.flight_detail(&ids[1]).unwrap().unwrap().row.tags,
        ["FPV", "new battery"]
    );
    assert_eq!(
        cat.flight_detail(&ids[2]).unwrap().unwrap().row.tags,
        Vec::<String>::new()
    );
    let tags: Vec<(String, i64)> = cat
        .tags()
        .unwrap()
        .into_iter()
        .map(|t| (t.tag, t.flights))
        .collect();
    assert_eq!(
        tags,
        [
            ("FPV".into(), 2),
            ("Long range".into(), 1),
            ("new battery".into(), 1)
        ]
    );

    let by_title = FlightSort {
        by: SortKey::Title,
        descending: false,
    };
    let with = |list: &[&str]| FlightFilter {
        tags: list.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    assert_eq!(titles(&lib, &with(&["fpv"]), by_title), ["alpha", "bravo"]);
    assert_eq!(
        titles(&lib, &with(&["FPV", "new battery"]), by_title),
        ["bravo"]
    );
    assert_eq!(
        titles(&lib, &with(&["racing"]), by_title),
        Vec::<String>::new()
    );
    // The search box finds tags too.
    let text = FlightFilter {
        text: Some("long".into()),
        ..Default::default()
    };
    assert_eq!(titles(&lib, &text, by_title), ["alpha"]);

    // Importing a log again keeps what the user wrote about the flight.
    let again = ImportOptions {
        replace: true,
        ..Default::default()
    };
    let path = dir.0.join("logs").join("charlie.ulg");
    let tagged = FlightPatch {
        tags: Some(vec!["keeper".into()]),
        ..Default::default()
    };
    assert!(lib.catalog().update_flight(&ids[2], &tagged).unwrap());
    lib.import_log(&path, &again, &CancelToken::new()).unwrap();
    let kept = lib.catalog().flight_detail(&ids[2]).unwrap().unwrap();
    assert_eq!(kept.row.title.as_deref(), Some("Evening at the Quarry"));
    assert_eq!(kept.notes.as_deref(), Some("Windy. Tested the new props."));
    assert_eq!(
        (kept.row.rating, kept.row.tags),
        (Some(4), vec!["keeper".to_string()])
    );
    assert!(lib.catalog().update_flight(&ids[2], &tag(&[])).unwrap());

    // Other edits leave tags alone; an empty list clears them; unused tags disappear.
    let rate = FlightPatch {
        rating: Some(2),
        ..Default::default()
    };
    assert!(lib.catalog().update_flight(&ids[0], &rate).unwrap());
    assert_eq!(
        lib.catalog()
            .flight_detail(&ids[0])
            .unwrap()
            .unwrap()
            .row
            .tags
            .len(),
        2
    );
    assert!(lib.catalog().update_flight(&ids[0], &tag(&[])).unwrap());
    let left: Vec<String> = lib
        .catalog()
        .tags()
        .unwrap()
        .into_iter()
        .map(|t| t.tag)
        .collect();
    assert_eq!(left, ["FPV", "new battery"]);
    assert!(lib.remove_flight(&ids[1]).unwrap());
    assert!(lib.catalog().tags().unwrap().is_empty());
    assert!(!lib.catalog().update_flight("nope", &tag(&["x"])).unwrap());
}

#[test]
fn older_libraries_get_height_profiles_when_opened() {
    let dir = scratch("backfill");
    let (lib, ids) = library(&dir.0);
    lib.catalog()
        .connection()
        .execute("UPDATE flights SET alt_preview = NULL", [])
        .unwrap();
    drop(lib);
    let lib = Library::open(&dir.0.join("library")).unwrap();
    let row = lib.catalog().flight_detail(&ids[0]).unwrap().unwrap().row;
    assert_eq!(row.alt_preview.unwrap().as_array().unwrap().len(), 64);
}
