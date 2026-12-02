// SPDX-License-Identifier: AGPL-3.0-or-later
//! Vehicles and their parameter sets, on a small library of synthetic PX4 flights from two
//! flight controllers.

#[path = "../../zf-ingest/tests/support/ulog_builder.rs"]
mod ulog_builder;

use std::path::{Path, PathBuf};

use ulog_builder::{Fields, ULog};
use zf_ingest::CancelToken;
use zf_store::{
    FlightFilter, FlightPatch, FlightSort, ImportOptions, Library, ParamDiff, VehiclePatch,
};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 2024-03-18 14:49:10 UTC.
const DAY_US: u64 = 1_710_773_350_000_000;

/// A short flight from the controller `uuid`, `day` days later, with these parameters.
fn flight(uuid: &str, day: u64, params: &[(&str, f32)]) -> Vec<u8> {
    let start = 1_000_000;
    let mut log = ULog::new(start);
    log.info_text("sys_name", "PX4");
    log.info_text("ver_hw", "PX4_FMU_V6C");
    log.info_text("ver_sw_release_str", "v1.15.0");
    log.info_text("sys_uuid", uuid);
    for (name, value) in params {
        log.param_f32(name, *value);
    }
    // Something the autopilot rewrites on every flight: not part of a config.
    log.param_i32("COM_FLIGHT_UUID", day as i32);
    log.format("vehicle_attitude", "uint64_t timestamp;float[4] q;");
    log.format("vehicle_gps_position", "uint64_t timestamp;uint64_t time_utc_usec;int32_t lat;int32_t lon;int32_t alt;uint8_t fix_type;");
    log.subscribe(0, 0, "vehicle_attitude");
    log.subscribe(1, 0, "vehicle_gps_position");
    for i in 0..300u64 {
        let t = start + i * 100_000;
        log.data(0, &Fields::at(t).f32(1.0).f32(0.0).f32(0.0).f32(0.0).0);
        if i % 5 == 0 {
            let utc = DAY_US + day * 86_400_000_000 + i * 100_000;
            let mut gps = Fields::at(t).u64(utc);
            for v in [450_000_000i32, 70_000_000, 100_000] {
                gps.0.extend_from_slice(&v.to_le_bytes());
            }
            log.data(1, &gps.u8(3).0);
        }
    }
    log.0
}

fn import(lib: &mut Library, dir: &Path, name: &str, log: Vec<u8>) -> String {
    let path = dir.join(name);
    std::fs::write(&path, log).unwrap();
    lib.import_log(&path, &ImportOptions::default(), &CancelToken::new())
        .unwrap()
        .flight_id
}

fn reimport(lib: &mut Library, dir: &Path, name: &str) {
    let options = ImportOptions {
        replace: true,
        ..Default::default()
    };
    lib.import_log(&dir.join(name), &options, &CancelToken::new())
        .unwrap();
}

const QUAD: &str = "000200000000393531305104001f0027";
const SPARE: &str = "0002000000003935313051040aaa0001";

#[test]
fn vehicles_configs_and_what_the_user_decides() {
    let dir =
        Scratch(std::env::temp_dir().join(format!("zf-test-vehicles-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let mut lib = Library::open(&dir.0.join("library")).unwrap();
    let base = [
        ("MPC_XY_VEL_MAX", 12.0),
        ("MC_ROLLRATE_P", 0.15),
        ("BAT1_N_CELLS", 2.0),
    ];
    let tuned = [
        ("MPC_XY_VEL_MAX", 12.0),
        ("MC_ROLLRATE_P", 0.18),
        ("EKF2_AID_MASK", 1.0),
    ];
    let a = import(&mut lib, &dir.0, "a.ulg", flight(QUAD, 0, &base));
    let b = import(&mut lib, &dir.0, "b.ulg", flight(QUAD, 1, &base));
    let c = import(&mut lib, &dir.0, "c.ulg", flight(QUAD, 2, &tuned));
    let d = import(&mut lib, &dir.0, "d.ulg", flight(SPARE, 3, &tuned));

    // Two controllers, two vehicles.
    let vehicles = lib.catalog().vehicles().unwrap();
    assert_eq!(vehicles.len(), 2);
    let of =
        |lib: &Library, flight: &str| lib.flight(flight).unwrap().unwrap().row.vehicle_id.unwrap();
    let (quad, spare) = (of(&lib, &a), of(&lib, &d));
    assert_ne!(quad, spare);
    let detail = lib.catalog().vehicle(&quad).unwrap().unwrap();
    assert_eq!((detail.flights, detail.configs), (3, 2));
    assert_eq!(detail.first_flight.as_deref(), Some("2024-03-18 14:49:10"));
    assert_eq!(detail.last_flight.as_deref(), Some("2024-03-20 14:49:10"));
    assert!(detail.flight_s > 80.0, "{}", detail.flight_s);

    // Its history: the first two flights share a config, the third changed three parameters.
    let history = lib.catalog().vehicle_configs(&quad).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(
        (history[0].flights, history[0].changed, history[0].params),
        (2, None, 3)
    );
    assert_eq!((history[1].flights, history[1].changed), (1, Some(3)));
    assert_eq!(
        history[0].firmware.as_deref(),
        history[1].firmware.as_deref()
    );
    let diff = lib
        .catalog()
        .config_diff(&history[0].config_id, &history[1].config_id)
        .unwrap();
    let entry = |name: &str, before: Option<f64>, after: Option<f64>| ParamDiff {
        name: name.into(),
        before,
        after,
    };
    assert_eq!(diff.len(), 3);
    assert_eq!(diff[0], entry("BAT1_N_CELLS", Some(2.0), None));
    assert_eq!(diff[1], entry("EKF2_AID_MASK", None, Some(1.0)));
    assert_eq!(diff[2].name, "MC_ROLLRATE_P");
    assert!(
        (diff[2].before.unwrap() - 0.15).abs() < 1e-6
            && (diff[2].after.unwrap() - 0.18).abs() < 1e-6
    );
    assert!(
        lib.catalog()
            .config_diff(&history[0].config_id, &history[0].config_id)
            .unwrap()
            .is_empty()
    );
    // As a parameter file: the settings, without what the autopilot rewrites.
    let text = lib.catalog().config_text(&history[0].config_id).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert_eq!(lines[0], "BAT1_N_CELLS,2");
    // At the width the autopilot keeps it, not as the log widened it.
    assert_eq!(lines[1], "MC_ROLLRATE_P,0.15");
    assert!(lines[2].starts_with("MPC_XY_VEL_MAX,12"));
    assert!(!text.contains("COM_FLIGHT_UUID") && text.starts_with("# ZipFlight config"));
    assert!(lib.catalog().config_text("nothing").is_err());

    // The flights of one config can be listed.
    let with_config = |lib: &Library, config: &str| {
        let filter = FlightFilter {
            config_id: Some(config.to_string()),
            ..Default::default()
        };
        let mut ids: Vec<String> = lib
            .catalog()
            .query_flights(&filter, FlightSort::default())
            .unwrap()
            .into_iter()
            .map(|f| f.flight_id)
            .collect();
        ids.sort();
        ids
    };
    let mut first_two = vec![a.clone(), b.clone()];
    first_two.sort();
    assert_eq!(with_config(&lib, &history[0].config_id), first_two);
    // The tuned config was also flown by the other controller.
    assert_eq!(with_config(&lib, &history[1].config_id).len(), 2);

    // Photos: copied into the library, in order, the first shown in lists.
    let picture = |name: &str| {
        let path = dir.0.join(name);
        std::fs::write(&path, name.as_bytes()).unwrap();
        path
    };
    let photos = lib
        .add_vehicle_photos(&quad, &[picture("side.jpg"), picture("top view.PNG")])
        .unwrap();
    assert_eq!(
        photos,
        [
            format!("vehicles/{quad}/side.jpg"),
            format!("vehicles/{quad}/top view.PNG")
        ]
    );
    assert!(lib.root().join(&photos[1]).is_file());
    // The same name again gets a number; something that is no picture adds nothing.
    let again = lib
        .add_vehicle_photos(&quad, &[picture("side.jpg")])
        .unwrap();
    assert_eq!(again[2], format!("vehicles/{quad}/side-2.jpg"));
    assert!(
        lib.add_vehicle_photos(&quad, &[picture("more.jpg"), picture("notes.txt")])
            .is_err()
    );
    assert_eq!(lib.catalog().vehicle_photos(&quad).unwrap().len(), 3);
    let covered = lib.set_vehicle_cover(&quad, &again[1]).unwrap();
    assert_eq!(covered[0], again[1]);
    let listed = lib.catalog().vehicles().unwrap();
    let row = listed.iter().find(|v| v.vehicle_id == quad).unwrap();
    assert_eq!(row.photo.as_deref(), Some(covered[0].as_str()));
    let left = lib.remove_vehicle_photo(&quad, &again[2]).unwrap();
    assert_eq!(left.len(), 2);
    assert!(!lib.root().join(&again[2]).exists());
    assert!(
        lib.remove_vehicle_photo(&quad, "vehicles/x/none.jpg")
            .is_err()
    );
    lib.add_vehicle_photos(&spare, &[picture("side.jpg")])
        .unwrap();

    // Naming and describing a vehicle.
    let patch = VehiclePatch {
        name: Some("  Long ranger ".into()),
        frame: Some("LR4".into()),
        notes: Some("2S 21700".into()),
        kind: None,
    };
    lib.catalog().update_vehicle(&quad, &patch).unwrap();
    let detail = lib.catalog().vehicle(&quad).unwrap().unwrap();
    assert_eq!(
        (detail.name.as_str(), detail.frame.as_deref()),
        ("Long ranger", Some("LR4"))
    );
    let unnamed = VehiclePatch {
        name: Some(" ".into()),
        ..Default::default()
    };
    assert!(lib.catalog().update_vehicle(&quad, &unnamed).is_err());

    // A parts list from ArduPilot Methodic Configurator.
    let parts = r#"{"Format version": 1, "Components": {"Flight Controller": {"Product": {"Manufacturer": "Matek", "Model": "H743-Mini"}}}}"#;
    lib.catalog()
        .set_vehicle_components(&quad, Some(parts))
        .unwrap();
    let stored = lib
        .catalog()
        .vehicle(&quad)
        .unwrap()
        .unwrap()
        .components
        .unwrap();
    assert_eq!(
        stored["Components"]["Flight Controller"]["Product"]["Model"],
        "H743-Mini"
    );
    assert!(
        lib.catalog()
            .set_vehicle_components(&quad, Some("{\"a\": 1}"))
            .is_err()
    );
    assert!(
        lib.catalog()
            .set_vehicle_components(&quad, Some("not json"))
            .is_err()
    );

    // The controller moved to a new frame: its last flight belongs to a vehicle of its own.
    let racer = lib.catalog().create_vehicle("Racer").unwrap();
    let moved = FlightPatch {
        vehicle_id: Some(racer.clone()),
        ..Default::default()
    };
    assert!(lib.catalog().update_flight(&c, &moved).unwrap());
    assert_eq!(of(&lib, &c), racer);
    assert_eq!(lib.catalog().vehicle(&quad).unwrap().unwrap().configs, 1);
    let racer_history = lib.catalog().vehicle_configs(&racer).unwrap();
    assert_eq!((racer_history.len(), racer_history[0].changed), (1, None));
    let nowhere = FlightPatch {
        vehicle_id: Some("v-none".into()),
        ..Default::default()
    };
    assert!(lib.catalog().update_flight(&c, &nowhere).is_err());
    // Importing that flight again leaves it where the user put it; one that was not moved
    // goes where its log says.
    reimport(&mut lib, &dir.0, "c.ulg");
    reimport(&mut lib, &dir.0, "a.ulg");
    assert_eq!((of(&lib, &c), of(&lib, &a)), (racer.clone(), quad.clone()));

    // A vehicle with flights cannot be removed; an empty one can.
    assert!(lib.catalog().delete_vehicle(&racer).is_err());
    let empty = lib.catalog().create_vehicle("Mistake").unwrap();
    let its = lib
        .add_vehicle_photos(&empty, &[picture("oops.jpg")])
        .unwrap();
    lib.delete_vehicle(&empty).unwrap();
    assert!(lib.catalog().vehicle(&empty).unwrap().is_none());
    assert!(!lib.root().join(&its[0]).exists());

    // The spare controller turns out to be the same aircraft: merge it in. Its flights come
    // along, and so do later logs from that controller.
    assert!(lib.catalog().merge_vehicles(&quad, &quad).is_err());
    lib.merge_vehicles(&spare, &quad).unwrap();
    assert!(lib.catalog().vehicle(&spare).unwrap().is_none());
    // Its photo came along, after the others, under a name that was free.
    let photos = lib.catalog().vehicle_photos(&quad).unwrap();
    assert_eq!(photos.len(), 3);
    assert_eq!(photos[2], format!("vehicles/{quad}/side-2.jpg"));
    assert!(photos.iter().all(|p| lib.root().join(p).is_file()));
    assert!(!lib.root().join("vehicles").join(&spare).exists());
    assert_eq!(of(&lib, &d), quad);
    let merged = lib.catalog().vehicle(&quad).unwrap().unwrap();
    assert_eq!((merged.flights, merged.name.as_str()), (3, "Long ranger"));
    let e = import(&mut lib, &dir.0, "e.ulg", flight(SPARE, 4, &tuned));
    assert_eq!(of(&lib, &e), quad);
    assert_eq!(lib.catalog().vehicles().unwrap().len(), 2);
    // A second merge carries the alias on.
    lib.merge_vehicles(&quad, &racer).unwrap();
    let f = import(&mut lib, &dir.0, "f.ulg", flight(SPARE, 5, &base));
    let g = import(&mut lib, &dir.0, "g.ulg", flight(QUAD, 6, &base));
    assert_eq!((of(&lib, &f), of(&lib, &g)), (racer.clone(), racer.clone()));
    let all = lib.catalog().vehicle(&racer).unwrap().unwrap();
    assert_eq!((all.flights, all.configs), (7, 2));
    // What the merged-in vehicle knew and the other lacked is kept.
    assert_eq!(all.frame.as_deref(), Some("LR4"));
    assert!(all.components.is_some() && all.board_uid.is_some());
    assert_eq!(all.photos.len(), 3);
    assert!(
        all.photos
            .iter()
            .all(|p| p.starts_with(&format!("vehicles/{racer}/")) && lib.root().join(p).is_file())
    );
    // The history runs by date across what were three vehicles.
    let history = lib.catalog().vehicle_configs(&racer).unwrap();
    assert_eq!(
        history.iter().map(|h| h.flights).collect::<Vec<_>>(),
        [4, 3]
    );
}
