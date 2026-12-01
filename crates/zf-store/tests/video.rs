// SPDX-License-Identifier: AGPL-3.0-or-later
//! Attaching videos to flights. Runs the real ffmpeg; skipped, with a note, where there is none.

#[path = "../../zf-ingest/tests/support/ulog_builder.rs"]
mod ulog_builder;

use std::path::{Path, PathBuf};
use std::process::Command;

use ulog_builder::{START_US, sample_flight};
use zf_ingest::CancelToken;
use zf_store::{ImportOptions, Library, MediaTools};

fn tools() -> Option<MediaTools> {
    match MediaTools::find() {
        Ok(tools) => Some(tools),
        Err(err) => {
            eprintln!("skipped: {err}");
            None
        }
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("zf-test-video-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// A three-second clip; `created` goes into the file as the camera's clock.
fn clip(tools: &MediaTools, path: &Path, created: Option<&str>, tone: u32) {
    let mut command = Command::new(&tools.ffmpeg);
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
    ]);
    command.arg(format!(
        "testsrc2=size=640x480:rate=10:duration=3,hue=h={tone}"
    ));
    if let Some(created) = created {
        command.args(["-metadata", &format!("creation_time={created}")]);
    }
    command
        .args(["-c:v", "libx264", "-preset", "ultrafast"])
        .arg(path);
    assert!(command.status().unwrap().success());
}

fn library_with_flight(root: &Path) -> (Library, String) {
    let log = root.join("flight.ulg");
    std::fs::write(&log, sample_flight()).unwrap();
    let mut lib = Library::open(&root.join("library")).unwrap();
    let id = lib
        .import_log(&log, &ImportOptions::default(), &CancelToken::new())
        .unwrap()
        .flight_id;
    (lib, id)
}

#[test]
fn attaches_places_and_removes_a_video() {
    let Some(tools) = tools() else { return };
    let dir = scratch("attach");
    let (mut lib, flight) = library_with_flight(&dir.0);
    // The sample flight starts at 14:49:10 UTC; this camera started three seconds later.
    let video = dir.0.join("cam.mp4");
    clip(&tools, &video, Some("2024-03-18T14:49:13.000000Z"), 0);

    let mut steps = Vec::new();
    let cancel = CancelToken::new();
    let v = lib
        .attach_video(
            &flight,
            &video,
            false,
            &tools,
            &mut |f| steps.push(f),
            &cancel,
        )
        .unwrap();
    assert_eq!(steps.last(), Some(&1.0));
    assert_eq!(v.flight_id, flight);
    assert_eq!(v.name.as_deref(), Some("cam.mp4"));
    assert_eq!((v.width, v.height), (640, 480));
    assert!(
        (v.duration_s - 3.0).abs() < 0.2 && (v.fps - 10.0).abs() < 0.5,
        "{} {}",
        v.duration_s,
        v.fps
    );
    assert!(!v.has_audio && v.original_in_library);
    // Placed from the camera's clock against the flight's GPS time.
    assert_eq!(v.sync_method, "metadata");
    assert_eq!(v.offset_us, START_US as i64 + 3_000_000);
    assert!(Path::new(&v.proxy_path).is_file());
    assert!(Path::new(v.thumb_path.as_deref().unwrap()).is_file());

    let detail = lib.flight(&flight).unwrap().unwrap();
    assert_eq!(detail.videos.len(), 1);
    let roles: Vec<&str> = detail.files.iter().map(|f| f.role.as_str()).collect();
    assert_eq!(roles, ["log", "video"]);
    let flight_dir = dir.0.join("library").join(&detail.row.dir);
    assert!(flight_dir.join("source/cam.mp4").is_file());
    assert_eq!(lib.verify(true).unwrap(), Vec::<String>::new());
    assert_eq!(
        std::fs::read_dir(dir.0.join("library/staging"))
            .map(|d| d.count())
            .unwrap_or(0),
        0
    );

    // The same file again is not a second video.
    let again = lib
        .attach_video(&flight, &video, false, &tools, &mut |_| {}, &cancel)
        .unwrap();
    assert_eq!(again.file_id, v.file_id);
    assert_eq!(lib.videos(&flight).unwrap().len(), 1);

    // Placing it by hand.
    let moved = lib
        .set_video_offset(&v.file_id, START_US as i64 + 1_500_000)
        .unwrap();
    assert_eq!(
        (moved.offset_us, moved.sync_method.as_str()),
        (START_US as i64 + 1_500_000, "manual")
    );
    assert!(lib.set_video_offset("nope", 0).is_err());

    // Importing the log again (as after an upgrade) keeps the video and where it was placed.
    let replace = ImportOptions {
        replace: true,
        ..Default::default()
    };
    lib.import_log(&dir.0.join("flight.ulg"), &replace, &cancel)
        .unwrap();
    let kept = lib.videos(&flight).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].offset_us, kept[0].sync_method.as_str()),
        (moved.offset_us, "manual")
    );
    assert!(
        Path::new(&kept[0].proxy_path).is_file() && flight_dir.join("source/cam.mp4").is_file()
    );
    assert_eq!(lib.verify(true).unwrap(), Vec::<String>::new());
    assert!(
        !dir.0
            .join("library")
            .join(format!("kept-videos-{flight}"))
            .exists()
    );

    assert!(lib.remove_video(&v.file_id).unwrap());
    assert!(!lib.remove_video(&v.file_id).unwrap());
    assert!(lib.videos(&flight).unwrap().is_empty());
    assert!(!Path::new(&v.proxy_path).exists() && !flight_dir.join("source/cam.mp4").exists());
    assert!(
        video.is_file(),
        "the file it was attached from is not touched"
    );
    assert_eq!(lib.verify(true).unwrap(), Vec::<String>::new());
}

#[test]
fn linked_videos_and_flight_removal() {
    let Some(tools) = tools() else { return };
    let dir = scratch("link");
    let (mut lib, flight) = library_with_flight(&dir.0);
    let cancel = CancelToken::new();
    // No camera clock: the video is taken to start with the log until someone says otherwise.
    let first = dir.0.join("a.mp4");
    clip(&tools, &first, None, 0);
    let a = lib
        .attach_video(&flight, &first, true, &tools, &mut |_| {}, &cancel)
        .unwrap();
    assert_eq!(
        (a.sync_method.as_str(), a.offset_us),
        ("none", START_US as i64)
    );
    assert!(!a.original_in_library);
    let flight_dir = Path::new(&a.proxy_path)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert!(!flight_dir.join("source/a.mp4").exists());

    // A camera clock that puts the video on another day is not believed.
    let other_day = dir.0.join("other-day.mp4");
    clip(&tools, &other_day, Some("2024-03-26T10:00:00.000000Z"), 45);
    let d = lib
        .attach_video(&flight, &other_day, true, &tools, &mut |_| {}, &cancel)
        .unwrap();
    assert_eq!(
        (d.sync_method.as_str(), d.offset_us),
        ("none", START_US as i64)
    );
    // One that an earlier build did believe is put right when the library is opened.
    lib.catalog()
        .connection()
        .execute(
            "UPDATE videos SET offset_us = 700000000000, sync_method = 'metadata' WHERE file_id = ?",
            [&d.file_id],
        )
        .unwrap();
    drop(lib);
    let mut lib = Library::open(&dir.0.join("library")).unwrap();
    let fixed = lib.video(&d.file_id).unwrap().unwrap();
    assert_eq!(
        (fixed.sync_method.as_str(), fixed.offset_us),
        ("none", START_US as i64)
    );
    assert!(lib.remove_video(&d.file_id).unwrap());

    // The flight list knows about the video and has a picture for it.
    let row = &lib.flights().unwrap()[0];
    assert_eq!(row.videos, 1);
    let thumb = dir
        .0
        .join("library")
        .join(row.video_thumb.as_deref().unwrap());
    assert!(thumb.is_file(), "{}", thumb.display());

    // A second, different video on the same flight.
    let second = dir.0.join("b.mp4");
    clip(&tools, &second, None, 90);
    lib.attach_video(&flight, &second, false, &tools, &mut |_| {}, &cancel)
        .unwrap();
    assert_eq!(lib.videos(&flight).unwrap().len(), 2);

    // Things that are not attachable.
    let text = dir.0.join("notes.mp4");
    std::fs::write(&text, b"not a video").unwrap();
    let err = lib
        .attach_video(&flight, &text, false, &tools, &mut |_| {}, &cancel)
        .unwrap_err();
    assert_eq!(err.code(), "media.not_video");
    assert!(
        lib.attach_video("nope", &first, false, &tools, &mut |_| {}, &cancel)
            .is_err()
    );
    assert!(
        lib.attach_video(&flight, &dir.0, false, &tools, &mut |_| {}, &cancel)
            .is_err()
    );
    let stopped = CancelToken::new();
    stopped.cancel();
    let third = dir.0.join("c.mp4");
    clip(&tools, &third, None, 180);
    let err = lib
        .attach_video(&flight, &third, false, &tools, &mut |_| {}, &stopped)
        .unwrap_err();
    assert_eq!(err.code(), "job.cancelled");
    assert_eq!(lib.videos(&flight).unwrap().len(), 2);
    assert_eq!(
        std::fs::read_dir(dir.0.join("library/staging"))
            .map(|d| d.count())
            .unwrap_or(0),
        0
    );

    // Removing the flight takes its videos along, but not a linked original.
    assert!(lib.remove_flight(&flight).unwrap());
    assert!(!flight_dir.exists());
    assert!(first.is_file());
    let left: i64 = lib
        .catalog()
        .connection()
        .query_row("SELECT count(*) FROM videos", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}
