// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runs the real ffmpeg and ffprobe. Skipped, with a note, on machines that have neither.

use std::path::{Path, PathBuf};
use std::process::Command;

use zf_media::{CancelToken, Tools, make_proxy, make_thumbnail, probe};

fn tools() -> Option<Tools> {
    match Tools::find() {
        Ok(tools) => Some(tools),
        Err(err) => {
            eprintln!("skipped: {err}");
            None
        }
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zf-media-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A test clip: 1280x960 at 30 fps with a tone, keyframes five seconds apart and B-frames,
/// which is the kind of file a webview seeks badly in.
fn clip(tools: &Tools, dir: &Path, seconds: u32) -> PathBuf {
    let path = dir.join("clip.mkv");
    let status = Command::new(&tools.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg(format!("testsrc2=size=1280x960:rate=30:duration={seconds}"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "150",
            "-bf",
            "2",
            "-c:a",
            "aac",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

#[test]
fn probes_and_makes_a_playback_copy() {
    let Some(tools) = tools() else { return };
    let dir = scratch("proxy");
    let source = clip(&tools, &dir, 4);

    let info = probe(&tools, &source).unwrap();
    assert_eq!((info.width, info.height), (1280, 960));
    assert!((info.duration_s - 4.0).abs() < 0.2, "{}", info.duration_s);
    assert!((info.fps - 30.0).abs() < 0.5, "{}", info.fps);
    assert!(info.has_audio);
    assert_eq!(info.codec, "h264");

    let proxy = dir.join("clip.proxy.mp4");
    let mut steps = Vec::new();
    make_proxy(
        &tools,
        &source,
        &proxy,
        info.duration_s,
        720,
        &mut |f| steps.push(f),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(steps.last(), Some(&1.0));
    assert!(steps.windows(2).all(|w| w[0] <= w[1]), "{steps:?}");
    assert!(!dir.join("clip.proxy.part").exists());

    let copy = probe(&tools, &proxy).unwrap();
    assert_eq!(
        (copy.width, copy.height),
        (960, 720),
        "scaled to 720 high, shape kept"
    );
    assert!((copy.duration_s - 4.0).abs() < 0.2);
    assert!(copy.has_audio);
    // A keyframe every second and no B-frames.
    let frames = Command::new(&tools.ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "frame=pict_type",
        ])
        .args(["-of", "csv=p=0"])
        .arg(&proxy)
        .output()
        .unwrap();
    let kinds = String::from_utf8_lossy(&frames.stdout);
    let count = |kind: &str| {
        kinds
            .lines()
            .filter(|l| l.trim().trim_end_matches(',') == kind)
            .count()
    };
    assert_eq!(count("B"), 0);
    assert!(count("I") >= 4, "{} keyframes", count("I"));

    // Asked to keep the size, or given a limit above it, the picture stays 1280x960.
    for limit in [0, 1080] {
        let full = dir.join(format!("full-{limit}.mp4"));
        make_proxy(
            &tools,
            &source,
            &full,
            info.duration_s,
            limit,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
        let kept = probe(&tools, &full).unwrap();
        assert_eq!((kept.width, kept.height), (1280, 960), "limit {limit}");
    }

    let thumb = dir.join("thumb.jpg");
    make_thumbnail(&tools, &proxy, &thumb, 2.0).unwrap();
    let jpeg = std::fs::read(&thumb).unwrap();
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
    let small = probe(&tools, &thumb).unwrap();
    assert_eq!((small.width, small.height), (480, 360));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn small_videos_are_not_enlarged() {
    let Some(tools) = tools() else { return };
    let dir = scratch("small");
    let source = dir.join("small.mp4");
    let status = Command::new(&tools.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .args([
            "testsrc2=size=321x241:rate=2:duration=6",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv444p",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let proxy = dir.join("small.proxy.mp4");
    make_proxy(
        &tools,
        &source,
        &proxy,
        6.0,
        720,
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap();
    let copy = probe(&tools, &proxy).unwrap();
    // Odd sizes are rounded to even ones; a silent source stays silent.
    assert_eq!(copy.height, 240);
    assert_eq!(copy.width % 2, 0);
    assert!(!copy.has_audio);
    assert!((copy.fps - 2.0).abs() < 0.1, "{}", copy.fps);
    // Twelve frames went in and twelve came out: none repeated to fill a steady rate.
    let counted = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
        .arg(&proxy)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&counted.stdout)
            .trim()
            .trim_end_matches(','),
        "12"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn failures_and_cancellation_leave_no_file() {
    let Some(tools) = tools() else { return };
    let dir = scratch("fail");
    let not_video = dir.join("notes.mp4");
    std::fs::write(&not_video, b"just some text, not a video at all").unwrap();
    assert_eq!(
        probe(&tools, &not_video).unwrap_err().code(),
        "media.not_video"
    );
    let out = dir.join("out.mp4");
    let err = make_proxy(
        &tools,
        &not_video,
        &out,
        1.0,
        720,
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert_eq!(err.code(), "media.failed");
    assert!(!out.exists() && !dir.join("out.part").exists());

    let source = clip(&tools, &dir, 20);
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let err = make_proxy(
        &tools,
        &source,
        &out,
        20.0,
        0,
        &mut |_| stop.cancel(),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(err.code(), "job.cancelled");
    assert!(!out.exists() && !dir.join("out.part").exists());

    let missing = Tools {
        ffmpeg: "/nonexistent/ffmpeg".into(),
        ffprobe: "/nonexistent/ffprobe".into(),
    };
    assert_eq!(
        probe(&missing, &source).unwrap_err().code(),
        "media.tool_missing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
