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
    // It follows the video attached before it.
    let after_a = START_US as i64 + (a.duration_s * 1e6) as i64;
    assert_eq!((d.sync_method.as_str(), d.offset_us), ("none", after_a));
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
        ("none", after_a)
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

#[test]
fn several_videos_keep_an_order() {
    let Some(tools) = tools() else { return };
    let dir = scratch("order");
    let (mut lib, flight) = library_with_flight(&dir.0);
    let cancel = CancelToken::new();
    let start = START_US as i64;
    let attach = |lib: &mut Library, name: &str, created: Option<&str>, tone: u32| {
        let path = dir.0.join(name);
        clip(&tools, &path, created, tone);
        lib.attach_video(&flight, &path, true, &tools, &mut |_| {}, &cancel)
            .unwrap()
    };
    // Three clips without a usable clock (one has none, two are of another year): they play
    // one after another in the order they were attached.
    let a = attach(&mut lib, "a.mp4", None, 0);
    let b = attach(&mut lib, "b.mp4", Some("2019-01-01T00:00:00.000000Z"), 90);
    let c = attach(&mut lib, "c.mp4", Some("2019-01-01T00:10:00.000000Z"), 180);
    let us = |v: &zf_store::VideoRow| (v.duration_s * 1e6) as i64;
    assert_eq!((a.offset_us, a.sync_method.as_str()), (start, "none"));
    assert_eq!(b.offset_us, start + us(&a));
    assert_eq!(c.offset_us, start + us(&a) + us(&b));
    let names = |lib: &Library| -> Vec<(String, i64, String)> {
        lib.videos(&flight)
            .unwrap()
            .into_iter()
            .map(|v| (v.name.unwrap(), v.offset_us - start, v.sync_method))
            .collect()
    };

    // Moving the second by hand takes the third along; the first stays.
    lib.set_video_offset(&b.file_id, start + 10_000_000)
        .unwrap();
    assert_eq!(
        names(&lib),
        [
            ("a.mp4".to_string(), 0, "none".to_string()),
            ("b.mp4".to_string(), 10_000_000, "manual".to_string()),
            ("c.mp4".to_string(), 10_000_000 + us(&b), "none".to_string()),
        ]
    );
    // The first reset closes the gap again; the second puts it at the start of the flight;
    // a third brings it back.
    let reset = lib.reset_video(&b.file_id).unwrap();
    assert_eq!(
        (reset[1].offset_us, reset[1].sync_method.as_str()),
        (start + us(&a), "none")
    );
    let reset = lib.reset_video(&b.file_id).unwrap();
    assert_eq!(
        (reset[1].offset_us, reset[1].sync_method.as_str()),
        (start, "manual")
    );
    assert_eq!(reset[2].offset_us, start + us(&b));
    let reset = lib.reset_video(&b.file_id).unwrap();
    assert_eq!(reset[1].offset_us, start + us(&a));
    // Resetting the first, which is where it belongs and at the start, changes nothing.
    assert_eq!(lib.reset_video(&a.file_id).unwrap()[0].offset_us, start);

    // The third moves to the front; the others close up behind it.
    lib.move_video(&c.file_id, -5).unwrap();
    assert_eq!(
        names(&lib),
        [
            ("c.mp4".to_string(), 0, "none".to_string()),
            ("a.mp4".to_string(), us(&c), "none".to_string()),
            ("b.mp4".to_string(), us(&c) + us(&a), "none".to_string()),
        ]
    );
    // A video placed by hand stays put when others move around it: one moved in front of it
    // ends where it starts, one moved behind it starts where it ends.
    lib.set_video_offset(&a.file_id, start + 20_000_000)
        .unwrap();
    lib.move_video(&b.file_id, -1).unwrap();
    assert_eq!(
        names(&lib),
        [
            ("c.mp4".to_string(), 0, "none".to_string()),
            (
                "b.mp4".to_string(),
                20_000_000 - us(&b),
                "before".to_string()
            ),
            ("a.mp4".to_string(), 20_000_000, "manual".to_string()),
        ]
    );
    lib.move_video(&b.file_id, 1).unwrap();
    assert_eq!(
        names(&lib)[1..],
        [
            ("a.mp4".to_string(), 20_000_000, "manual".to_string()),
            ("b.mp4".to_string(), 20_000_000 + us(&a), "none".to_string()),
        ]
    );

    // A clip whose clock lies in the flight is placed by it, and returns there on reset.
    let d = attach(&mut lib, "d.mp4", Some("2024-03-18T14:49:12.000000Z"), 270);
    assert_eq!(
        (d.offset_us, d.sync_method.as_str()),
        (start + 2_000_000, "metadata")
    );
    lib.set_video_offset(&d.file_id, start + 5_000_000).unwrap();
    let back = lib.reset_video(&d.file_id).unwrap();
    assert_eq!(
        (back[3].offset_us, back[3].sync_method.as_str()),
        (start + 2_000_000, "metadata")
    );
    let zero = lib.reset_video(&d.file_id).unwrap();
    assert_eq!(
        (zero[3].offset_us, zero[3].sync_method.as_str()),
        (start, "manual")
    );

    // Two moments tied to the log give the video's clock a rate; the one that follows starts
    // where it then ends, and a reset forgets the rate.
    let at = start + 20_000_000;
    let synced = lib.set_video_sync(&a.file_id, at, 10_000.0).unwrap();
    assert_eq!(
        (synced.drift_ppm, synced.sync_method.as_str()),
        (10_000.0, "manual")
    );
    assert_eq!(names(&lib)[2].1, 20_000_000 + (us(&a) as f64 * 1.01) as i64);
    assert!(lib.set_video_sync(&a.file_id, at, 50_000.0).is_err());
    lib.reset_video(&a.file_id).unwrap();
    assert_eq!(lib.video(&a.file_id).unwrap().unwrap().drift_ppm, 0.0);
    assert_eq!(names(&lib)[2].1, us(&c) + us(&a));

    // Removing one closes the gap it leaves among those that follow each other.
    lib.remove_video(&a.file_id).unwrap();
    assert_eq!(
        names(&lib)[1],
        ("b.mp4".to_string(), us(&c), "none".to_string())
    );
    // Opening the library again changes nothing.
    let before = names(&lib);
    drop(lib);
    let lib = Library::open(&dir.0.join("library")).unwrap();
    assert_eq!(names(&lib), before);
}

/// One frame of a video as grey values, 160 by 90.
fn grey_frame(tools: &MediaTools, video: &Path, at_s: f64) -> Vec<u8> {
    let out = std::process::Command::new(&tools.ffmpeg)
        .args(["-v", "error", "-ss", &format!("{at_s}"), "-i"])
        .arg(video)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=160:90,format=gray",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.stdout.len(),
        160 * 90,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

#[test]
fn exports_a_video_with_the_telemetry_over_it() {
    let Some(tools) = tools() else { return };
    let dir = scratch("export");
    let (mut lib, flight) = library_with_flight(&dir.0);
    let cancel = CancelToken::new();
    let source = dir.0.join("cam.mp4");
    clip(&tools, &source, None, 0);
    let video = lib
        .attach_video(&flight, &source, false, &tools, &mut |_| {}, &cancel)
        .unwrap();

    // A part of it, scaled down, with what tells of the place left out.
    let options = zf_store::ExportOptions {
        from_s: Some(1.0),
        to_s: Some(3.0),
        privacy: true,
        max_height: 120,
        ..Default::default()
    };
    let out = dir.0.join("out.mp4");
    let mut steps = Vec::new();
    let done = lib
        .export_video(
            &video.file_id,
            &options,
            &out,
            &tools,
            &mut |f| steps.push(f),
            &cancel,
        )
        .unwrap();
    assert_eq!(steps.last(), Some(&1.0));
    let made = zf_media::probe(&tools, &out).unwrap();
    assert_eq!((made.width, made.height), (done.width, done.height));
    assert_eq!(made.height, 120);
    assert!(
        made.width.is_multiple_of(2) && (made.duration_s - 2.0).abs() < 0.3,
        "{made:?}"
    );
    assert_eq!(made.has_audio, video.has_audio);
    assert!(made.creation_time.is_none());

    // The whole of it at its own size: the picture is the source's, with the overlay on it.
    let whole = dir.0.join("whole.mp4");
    let done = lib
        .export_video(
            &video.file_id,
            &Default::default(),
            &whole,
            &tools,
            &mut |_| {},
            &cancel,
        )
        .unwrap();
    assert_eq!(
        (done.width as i32, done.height as i32),
        (video.width, video.height)
    );
    assert!((done.duration_s - video.duration_s).abs() < 0.3);
    let (before, after) = (
        grey_frame(&tools, &source, 2.0),
        grey_frame(&tools, &whole, 2.0),
    );
    let changed = |x: std::ops::Range<usize>, y: std::ops::Range<usize>| {
        let mut n = 0;
        for py in y {
            for px in x.clone() {
                n += usize::from(before[py * 160 + px].abs_diff(after[py * 160 + px]) > 24);
            }
        }
        n
    };
    // Panels sit in the corners; the middle of the picture is untouched.
    assert!(changed(0..160, 0..90) > 150, "{}", changed(0..160, 0..90));
    assert!(
        changed(50..110, 25..65) < 30,
        "{}",
        changed(50..110, 25..65)
    );

    // A phone held upright stores its picture on its side with a note to turn it. The
    // export is upright like the video is shown, not squeezed into the stored shape.
    let upright = dir.0.join("phone.mp4");
    let turned = Command::new(&tools.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-display_rotation:v:0",
            "90",
            "-i",
        ])
        .arg(&source)
        .args(["-c", "copy", "-metadata", "comment=phone"])
        .arg(&upright)
        .status()
        .unwrap();
    assert!(turned.success());
    assert_eq!(
        zf_media::probe(&tools, &upright)
            .map(|i| (i.width, i.height))
            .unwrap(),
        (480, 640)
    );
    let phone = lib
        .attach_video(&flight, &upright, false, &tools, &mut |_| {}, &cancel)
        .unwrap();
    let tall = dir.0.join("tall.mp4");
    let done = lib
        .export_video(
            &phone.file_id,
            &Default::default(),
            &tall,
            &tools,
            &mut |_| {},
            &cancel,
        )
        .unwrap();
    assert_eq!((done.width, done.height), (480, 640));
    let made = zf_media::probe(&tools, &tall).unwrap();
    assert_eq!((made.width, made.height), (480, 640));

    // All of the flight's videos as one file: the size of the first, the others fitted in
    // with their shape kept, one after another; sound for all, silence where a video has none.
    let loud = dir.0.join("loud.mp4");
    let with_sound = Command::new(&tools.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("testsrc2=size=320x240:rate=10:duration=2")
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=2"])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&loud)
        .status()
        .unwrap();
    assert!(with_sound.success());
    lib.attach_video(&flight, &loud, false, &tools, &mut |_| {}, &cancel)
        .unwrap();
    let all = dir.0.join("all.mp4");
    let mut steps = Vec::new();
    let plans = lib
        .plan_export_all(&flight, &Default::default(), &tools)
        .unwrap();
    assert_eq!(plans.len(), 3);
    let done =
        zf_store::run_export_all(plans, &all, &tools, &mut |f| steps.push(f), &cancel).unwrap();
    assert!(
        steps.windows(2).all(|w| w[0] <= w[1]) && steps.last() == Some(&1.0),
        "{steps:?}"
    );
    let made = zf_media::probe(&tools, &all).unwrap();
    assert_eq!(
        (made.width as i32, made.height as i32),
        (video.width, video.height)
    );
    assert!(
        (made.duration_s - 8.0).abs() < 0.5 && (done.duration_s - 8.0).abs() < 0.5,
        "{made:?}"
    );
    assert!(made.has_audio);
    // The upright one sits in the middle of the wider picture with black beside it.
    let frame = grey_frame(&tools, &all, 4.5);
    let column = |x: usize| (20..70).map(|y| u32::from(frame[y * 160 + x])).sum::<u32>() / 50;
    assert!(
        column(8) < 30 && column(150) < 30 && column(80) > 60,
        "{} {} {}",
        column(8),
        column(80),
        column(150)
    );
    // Nothing is left beside the result.
    let left: Vec<String> = std::fs::read_dir(&dir.0)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("parts"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // A part too short to be a video, and a video that is gone, are refused.
    let nothing = zf_store::ExportOptions {
        from_s: Some(2.0),
        to_s: Some(2.05),
        ..Default::default()
    };
    assert!(
        lib.export_video(&video.file_id, &nothing, &out, &tools, &mut |_| {}, &cancel)
            .is_err()
    );
    assert!(
        lib.export_video(
            "gone",
            &Default::default(),
            &out,
            &tools,
            &mut |_| {},
            &cancel
        )
        .is_err()
    );
    // Cancelling leaves no half-written file.
    let stopped = CancelToken::new();
    stopped.cancel();
    let partial = dir.0.join("partial.mp4");
    let result = lib.export_video(
        &video.file_id,
        &Default::default(),
        &partial,
        &tools,
        &mut |_| {},
        &stopped,
    );
    assert!(result.is_err() && !partial.exists());
}
