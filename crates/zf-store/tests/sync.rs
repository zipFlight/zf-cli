// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finding a video's place from its picture and its sound, end to end: a made-up flight, and
//! a video made from that flight's own data with a known start. Runs the real ffmpeg;
//! skipped, with a note, where there is none.

#[path = "../../zf-ingest/tests/support/ulog_builder.rs"]
mod ulog_builder;

use std::path::{Path, PathBuf};
use std::process::Command;

use ulog_builder::{Fields, START_US, ULog};
use zf_ingest::CancelToken;
use zf_store::{ImportOptions, Library, MediaTools, SYNC_CONFIDENT, SyncMethod};

const FLIGHT_S: usize = 90;
/// Where on the flight the video starts, and how long it is.
const VIDEO_START_S: f64 = 41.37;
const VIDEO_S: usize = 30;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A repeatable signal between about -1 and 1 with no rhythm to it, one value a millisecond,
/// changing over a few tenths of a second.
fn wander(seed: u64) -> Vec<f64> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let length = FLIGHT_S * 1000 + 2000;
    let raw: Vec<f64> = (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        })
        .collect();
    let width = 600;
    let mut sum = 0.0;
    let mut out = Vec::with_capacity(length);
    for i in 0..length {
        sum += raw[i];
        if i >= width {
            sum -= raw[i - width];
        }
        out.push(sum / (width as f64).sqrt() * 2.0);
    }
    out
}

/// The flight: it turns about its vertical axis at `turn` (scaled to degrees a second) and
/// its motors follow `effort`.
fn flight_log(turn: &[f64], effort: &[f64]) -> (Vec<u8>, Vec<f64>) {
    let mut log = ULog::new(START_US);
    log.info_text("sys_name", "PX4");
    log.info_text("ver_hw", "PX4_FMU_V6C");
    log.format("vehicle_attitude", "uint64_t timestamp;float[4] q;");
    log.format("actuator_outputs", "uint64_t timestamp;float[4] output;");
    log.subscribe(0, 0, "vehicle_attitude");
    log.subscribe(1, 0, "actuator_outputs");
    let mut yaw_deg = Vec::with_capacity(FLIGHT_S * 1000);
    let mut yaw = 0.0f64;
    for ms in 0..FLIGHT_S * 1000 {
        yaw += turn[ms] * 80.0 / 1000.0;
        yaw_deg.push(yaw);
        if ms % 20 == 0 {
            let t = START_US + ms as u64 * 1000;
            let half = (yaw.to_radians() / 2.0) as f32;
            log.data(
                0,
                &Fields::at(t)
                    .f32(half.cos())
                    .f32(0.0)
                    .f32(0.0)
                    .f32(half.sin())
                    .0,
            );
            let pwm = (1500.0 + 250.0 * effort[ms]) as f32;
            log.data(
                1,
                &Fields::at(t)
                    .f32(pwm)
                    .f32(pwm + 5.0)
                    .f32(pwm - 5.0)
                    .f32(pwm)
                    .0,
            );
        }
    }
    (log.0, yaw_deg)
}

/// A video of the flight from `VIDEO_START_S` on: the picture pans with the yaw, the sound is
/// a tone as loud as the motors work.
fn video_of(
    tools: &MediaTools,
    dir: &Path,
    yaw_deg: &[f64],
    effort: &[f64],
    sound: bool,
) -> PathBuf {
    const W: usize = 64;
    const H: usize = 36;
    // A wide strip of soft blotches to pan over.
    let strip: Vec<f64> = wander(99)
        .iter()
        .step_by(40)
        .map(|v| 128.0 + 100.0 * v)
        .collect();
    let start_ms = (VIDEO_START_S * 1000.0) as usize;
    let mut frames = Vec::with_capacity(VIDEO_S * 10 * W * H);
    for frame in 0..VIDEO_S * 10 {
        // Half a pixel a degree.
        let shift = yaw_deg[start_ms + frame * 100] * 0.5 + 1000.0;
        for y in 0..H {
            for x in 0..W {
                let at = shift + x as f64 + (y / 6) as f64 * 37.0;
                let (i, part) = (at.floor() as usize % (strip.len() - 1), at.fract());
                let value = strip[i] * (1.0 - part) + strip[i + 1] * part;
                frames.push(value.clamp(0.0, 255.0) as u8);
            }
        }
    }
    let pictures = dir.join("frames.raw");
    std::fs::write(&pictures, frames).unwrap();
    let mut command = Command::new(&tools.ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    command.args([
        "-f", "rawvideo", "-pix_fmt", "gray", "-s", "64x36", "-r", "10", "-i",
    ]);
    command.arg(&pictures);
    if sound {
        let mut samples = Vec::with_capacity(VIDEO_S * 8000 * 2);
        for i in 0..VIDEO_S * 8000 {
            let ms = start_ms + i / 8;
            let loud = 6000.0 + 5000.0 * effort[ms];
            let value = loud * (i as f64 * 2.0 * std::f64::consts::PI * 440.0 / 8000.0).sin();
            samples.extend_from_slice(&(value as i16).to_le_bytes());
        }
        let audio = dir.join("audio.raw");
        std::fs::write(&audio, samples).unwrap();
        command.args(["-f", "s16le", "-ar", "8000", "-ac", "1", "-i"]);
        command.arg(&audio);
        command.args(["-c:a", "aac"]);
    }
    let out = dir.join(if sound { "onboard.mp4" } else { "dvr.mp4" });
    command.args([
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
    ]);
    command.arg(&out);
    assert!(command.status().unwrap().success());
    out
}

#[test]
fn finds_a_video_by_its_picture_and_by_its_sound() {
    let tools = match MediaTools::find() {
        Ok(tools) => tools,
        Err(err) => {
            eprintln!("skipped: {err}");
            return;
        }
    };
    let dir = Scratch(std::env::temp_dir().join(format!("zf-test-sync-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (turn, effort) = (wander(1), wander(2));
    let (log, yaw_deg) = flight_log(&turn, &effort);
    let log_path = dir.0.join("flight.ulg");
    std::fs::write(&log_path, log).unwrap();
    let cancel = CancelToken::new();
    let mut lib = Library::open(&dir.0.join("library")).unwrap();
    let flight = lib
        .import_log(&log_path, &ImportOptions::default(), &cancel)
        .unwrap()
        .flight_id;
    let want_us = START_US as i64 + (VIDEO_START_S * 1e6) as i64;
    let off_by = |offset_us: i64| (offset_us - want_us) as f64 / 1e6;

    // A silent video, as from goggles: found by its picture.
    let dvr = video_of(&tools, &dir.0, &yaw_deg, &effort, false);
    let video = lib
        .attach_video(&flight, &dvr, true, &tools, &mut |_| {}, &cancel)
        .unwrap();
    assert_eq!(
        (video.sync_method.as_str(), video.sync_conf),
        ("none", None)
    );
    assert!(
        lib.plan_sync(&video.file_id, Some(SyncMethod::Audio))
            .is_err(),
        "no sound"
    );
    let mut steps = Vec::new();
    let (found, recorded) = lib
        .sync_video(
            &video.file_id,
            None,
            false,
            &tools,
            &mut |f| steps.push(f),
            &cancel,
        )
        .unwrap();
    assert_eq!(found.method, SyncMethod::Motion);
    assert!(
        off_by(found.offset_us).abs() < 0.1,
        "off by {} s: {found:?}",
        off_by(found.offset_us)
    );
    assert!(recorded && found.confidence >= SYNC_CONFIDENT, "{found:?}");
    assert_eq!(steps.last(), Some(&1.0));
    let placed = lib.video(&video.file_id).unwrap().unwrap();
    assert_eq!(placed.sync_method, "motion");
    assert_eq!(
        (placed.offset_us, placed.sync_conf),
        (found.offset_us, Some(found.confidence))
    );
    // Placing it by hand afterwards forgets how sure the search was.
    let moved = lib.set_video_offset(&video.file_id, want_us).unwrap();
    assert_eq!(
        (moved.sync_method.as_str(), moved.sync_conf),
        ("manual", None)
    );

    // A video with the sound of the motors: found by either, each within a tenth of a second.
    let onboard = video_of(&tools, &dir.0, &yaw_deg, &effort, true);
    let video = lib
        .attach_video(&flight, &onboard, true, &tools, &mut |_| {}, &cancel)
        .unwrap();
    assert!(video.has_audio);
    for method in [SyncMethod::Audio, SyncMethod::Motion] {
        let (found, _) = lib
            .sync_video(
                &video.file_id,
                Some(method),
                false,
                &tools,
                &mut |_| {},
                &cancel,
            )
            .unwrap();
        assert_eq!(found.method, method);
        assert!(
            off_by(found.offset_us).abs() < 0.1 && found.confidence >= SYNC_CONFIDENT,
            "{method:?} off by {} s: {found:?}",
            off_by(found.offset_us)
        );
    }
    let (found, recorded) = lib
        .sync_video(&video.file_id, None, false, &tools, &mut |_| {}, &cancel)
        .unwrap();
    assert!(recorded && off_by(found.offset_us).abs() < 0.1, "{found:?}");
    // The first video is held where it was put; the search for the second did not move it.
    assert_eq!(
        lib.video(&moved.file_id).unwrap().unwrap().offset_us,
        want_us
    );

    // A video that has nothing to do with the flight is not placed.
    let other = dir.0.join("other.mp4");
    let made = Command::new(&tools.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("testsrc2=size=320x240:rate=10:duration=20")
        .args(["-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&other)
        .status()
        .unwrap();
    assert!(made.success());
    let video = lib
        .attach_video(&flight, &other, true, &tools, &mut |_| {}, &cancel)
        .unwrap();
    let before = video.offset_us;
    match lib.sync_video(&video.file_id, None, false, &tools, &mut |_| {}, &cancel) {
        Ok((found, recorded)) => {
            assert!(!recorded && found.confidence < SYNC_CONFIDENT, "{found:?}")
        }
        Err(err) => assert_eq!(err.code(), "store.invalid"),
    }
    assert_eq!(
        lib.video(&video.file_id).unwrap().unwrap().offset_us,
        before
    );
}
