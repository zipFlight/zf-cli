// SPDX-License-Identifier: AGPL-3.0-or-later
//! ffmpeg and ffprobe wrapper: probe a video, make its playback copy, take a thumbnail.
//! See docs/LLD.md section 10.
//!
//! The two programs are run as separate processes and never linked in. That keeps their
//! licence apart from ours and lets a user point the app at their own build.
//!
//! Why a playback copy ("proxy") at all: cameras write what suits them (fragmented files,
//! long gaps between keyframes, H.265, odd frame rates), and a webview seeks badly or not at
//! all in such files. The proxy is H.264, by default at most 1080 pixels high, with a keyframe every second and no
//! B-frames, which every webview plays and seeks to the frame (decision 0001). Replay always
//! uses the proxy; the original is kept for export.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
pub use zf_model::CancelToken;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error(
        "{0} was not found. Install ffmpeg (for example `sudo apt install ffmpeg`) or set {1} to its path"
    )]
    ToolMissing(&'static str, &'static str),
    #[error("{tool} failed: {message}")]
    Failed { tool: &'static str, message: String },
    #[error("{0} has no video in it")]
    NotVideo(String),
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl MediaError {
    /// Stable machine-readable code for the UI.
    pub fn code(&self) -> &'static str {
        match self {
            MediaError::ToolMissing(..) => "media.tool_missing",
            MediaError::Failed { .. } => "media.failed",
            MediaError::NotVideo(_) => "media.not_video",
            MediaError::Cancelled => "job.cancelled",
            MediaError::Io(_) => "io",
        }
    }
}

pub type Result<T> = std::result::Result<T, MediaError>;

/// Where the two programs are.
#[derive(Debug, Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Tools {
    /// Looks for the programs: `ZF_FFMPEG` and `ZF_FFPROBE` when set; else the ones that came
    /// with the app, which lie beside the running program as `zipflight-ffmpeg` and
    /// `zipflight-ffprobe`; else `ffmpeg` and `ffprobe` on the `PATH`.
    /// Runs each once to make sure it starts.
    pub fn find() -> Result<Self> {
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let runs = |path: &Path| {
            quiet_command(path)
                .arg("-version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let pick = |var: &'static str, name: &'static str| -> Result<PathBuf> {
            // A path that was asked for is used or reported, never quietly replaced.
            if let Some(asked) = std::env::var_os(var) {
                let path = PathBuf::from(asked);
                return if runs(&path) {
                    Ok(path)
                } else {
                    Err(MediaError::ToolMissing(name, var))
                };
            }
            let own = beside
                .as_ref()
                .map(|dir| dir.join(format!("zipflight-{name}{}", std::env::consts::EXE_SUFFIX)));
            own.into_iter()
                .chain([PathBuf::from(name)])
                .find(|path| runs(path))
                .ok_or(MediaError::ToolMissing(name, var))
        };
        Ok(Tools {
            ffmpeg: pick("ZF_FFMPEG", "ffmpeg")?,
            ffprobe: pick("ZF_FFPROBE", "ffprobe")?,
        })
    }
}

/// A command that opens no console window of its own. On Windows a program started from an
/// app without a console gets a new one, which would flash up for every ffmpeg run.
fn quiet_command(program: impl AsRef<OsStr>) -> Command {
    #[cfg_attr(not(windows), expect(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// What a video file contains.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    /// Seconds. Some cameras write files whose stated length is wrong; the playback copy's
    /// length, measured after it is made, is the one to trust.
    pub duration_s: f64,
    pub width: u32,
    pub height: u32,
    /// Average frames per second. Unreliable for files that do not count their frames; the
    /// playback copy does.
    pub fps: f64,
    pub codec: String,
    pub has_audio: bool,
    /// When the camera says the recording was made, as written in the file (RFC 3339, UTC).
    pub creation_time: Option<String>,
}

#[derive(Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    nb_frames: Option<String>,
    /// `"N:D"`: how much wider than tall one stored pixel is shown.
    sample_aspect_ratio: Option<String>,
    #[serde(default)]
    side_data_list: Vec<ProbeSideData>,
    #[serde(default)]
    disposition: std::collections::HashMap<String, i64>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

#[derive(Deserialize)]
struct ProbeSideData {
    /// Degrees the picture is to be turned for showing; phones write this for upright video.
    rotation: Option<f64>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

/// `"30000/1001"` or `"25"` as a number; `None` for `0/0` and nonsense.
fn rate(text: &str) -> Option<f64> {
    let value = match text.split_once('/') {
        Some((n, d)) => n.parse::<f64>().ok()? / d.parse::<f64>().ok()?,
        None => text.parse().ok()?,
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Reads ffprobe's JSON report.
fn parse_probe(json: &str, name: &str) -> Result<VideoInfo> {
    let failed = |message: String| MediaError::Failed {
        tool: "ffprobe",
        message,
    };
    let report: ProbeOutput =
        serde_json::from_str(json).map_err(|err| failed(format!("unreadable report: {err}")))?;
    let is = |s: &ProbeStream, kind: &str| s.codec_type.as_deref() == Some(kind);
    // Cover art counts as a video stream; it is not one.
    let video = report
        .streams
        .iter()
        .find(|s| is(s, "video") && s.disposition.get("attached_pic").copied().unwrap_or(0) == 0)
        .ok_or_else(|| MediaError::NotVideo(name.to_string()))?;
    let seconds = |text: &Option<String>| text.as_deref().and_then(|t| t.parse::<f64>().ok());
    let format_duration = report.format.as_ref().and_then(|f| seconds(&f.duration));
    // Fragmented files often state a stream length that covers only the first fragment.
    let duration_s = [format_duration, seconds(&video.duration)]
        .into_iter()
        .flatten()
        .filter(|d| d.is_finite() && *d > 0.0)
        .fold(0.0, f64::max);
    let frames = video
        .nb_frames
        .as_deref()
        .and_then(|n| n.parse::<f64>().ok());
    let fps = match (frames, duration_s > 0.0) {
        // Counted frames over the real length beat the stated rate for variable-rate files.
        (Some(frames), true) if frames > 1.0 => Some(frames / duration_s),
        _ => None,
    }
    .or_else(|| video.avg_frame_rate.as_deref().and_then(rate))
    .or_else(|| video.r_frame_rate.as_deref().and_then(rate))
    .unwrap_or(0.0);
    let creation_time = video
        .tags
        .get("creation_time")
        .or_else(|| {
            report
                .format
                .as_ref()
                .and_then(|f| f.tags.get("creation_time"))
        })
        .cloned();
    // The size the picture is shown at, which is what players and ffmpeg's filters see: stored
    // pixels need not be square, and a phone held upright stores its picture lying on its side
    // with a note to turn it.
    let (mut width, mut height) = (video.width.unwrap_or(0), video.height.unwrap_or(0));
    let pixel_shape = video
        .sample_aspect_ratio
        .as_deref()
        .and_then(|text| text.split_once(':'))
        .and_then(|(n, d)| Some((n.parse::<f64>().ok()?, d.parse::<f64>().ok()?)))
        .filter(|(n, d)| *n > 0.0 && *d > 0.0);
    if let Some((n, d)) = pixel_shape {
        width = (f64::from(width) * n / d).round() as u32;
    }
    let turned = video
        .side_data_list
        .iter()
        .find_map(|side| side.rotation)
        .or_else(|| video.tags.get("rotate").and_then(|r| r.parse::<f64>().ok()))
        .unwrap_or(0.0);
    if (turned.rem_euclid(180.0) - 90.0).abs() < 1.0 {
        (width, height) = (height, width);
    }
    Ok(VideoInfo {
        duration_s,
        width,
        height,
        fps,
        codec: video.codec_name.clone().unwrap_or_default(),
        has_audio: report.streams.iter().any(|s| is(s, "audio")),
        creation_time,
    })
}

/// Last lines of a program's error output, for an error message.
fn tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let from = lines.len().saturating_sub(3);
    let text = lines[from..].join("; ");
    if text.is_empty() {
        "no error message".to_string()
    } else {
        text
    }
}

fn run(program: &Path, tool: &'static str, var: &'static str, args: &[&OsStr]) -> Result<String> {
    let output = quiet_command(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                MediaError::ToolMissing(tool, var)
            } else {
                MediaError::Io(err)
            }
        })?;
    if !output.status.success() {
        let message = tail(&String::from_utf8_lossy(&output.stderr));
        return Err(MediaError::Failed { tool, message });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Reads what a video file contains.
pub fn probe(tools: &Tools, path: &Path) -> Result<VideoInfo> {
    let args: [&OsStr; 7] = [
        "-v".as_ref(),
        "error".as_ref(),
        "-print_format".as_ref(),
        "json".as_ref(),
        "-show_format".as_ref(),
        "-show_streams".as_ref(),
        path.as_os_str(),
    ];
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    match run(&tools.ffprobe, "ffprobe", "ZF_FFPROBE", &args) {
        Ok(json) => parse_probe(&json, &name),
        // ffprobe's own complaint about a file it cannot read as media.
        Err(MediaError::Failed { message, .. })
            if message.contains("Invalid data") || message.contains("moov atom not found") =>
        {
            Err(MediaError::NotVideo(name.into_owned()))
        }
        Err(err) => Err(err),
    }
}

/// The option that tells this ffmpeg to keep every frame at its own time, neither dropping
/// nor repeating any. It was renamed in ffmpeg 5.1, and the old name is going away.
fn keep_frame_times(ffmpeg: &Path) -> [&'static str; 2] {
    let version = quiet_command(ffmpeg)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if version_at_least(&version, 5, 1) {
        ["-fps_mode", "vfr"]
    } else {
        ["-vsync", "vfr"]
    }
}

/// Reads "ffmpeg version 6.1.1-3ubuntu5 ..." or "ffmpeg version n7.0 ...". Builds that do not
/// state a number (development snapshots) are taken to be new.
fn version_at_least(banner: &str, major: u32, minor: u32) -> bool {
    let Some(text) = banner.split_whitespace().nth(2) else {
        return true;
    };
    let mut numbers = text
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| n.parse::<u32>().ok());
    match (numbers.next().flatten(), numbers.next().flatten()) {
        (Some(have), minor_have) if have < 100 => (have, minor_have.unwrap_or(0)) >= (major, minor),
        _ => true,
    }
}

/// Height the playback copy is scaled down to when nothing else is asked for. Full HD plays
/// and seeks well in the webviews tested (decision 0001); larger pictures are a matter of the
/// machine.
pub const PROXY_DEFAULT_HEIGHT: u32 = 1080;

/// Makes the playback copy of `source` at `dest` (an `.mp4`).
///
/// The picture is scaled down to `max_height` when it is taller, keeping its shape, and never
/// enlarged; `0` keeps its size.
///
/// `progress` is called with the fraction done, 0 to 1, as encoding goes on; it needs
/// `duration_s`, the source's length, to know. The file appears at `dest` only when it is
/// complete: a cancelled or failed run leaves nothing there.
pub fn make_proxy(
    tools: &Tools,
    source: &Path,
    dest: &Path,
    duration_s: f64,
    max_height: u32,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<()> {
    let part = dest.with_extension("part");
    // Even dimensions (H.264 needs them), never enlarged.
    let limit = if max_height == 0 {
        u32::MAX
    } else {
        max_height / 2 * 2
    };
    let scale = format!("scale=-2:'min({limit},trunc(ih/2)*2)'");
    let mut child = quiet_command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-i"])
        .arg(source)
        .args(["-map", "0:v:0", "-map", "0:a:0?", "-vf", &scale])
        // Cameras that record a few frames per second or at an uneven rate keep their frames
        // as they are; the default would pad them out to a steady rate.
        .args(keep_frame_times(&tools.ffmpeg))
        .args([
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p",
        ])
        // A keyframe at least every second, whatever the frame rate, and no B-frames: both
        // are what makes seeking exact.
        .args(["-bf", "0", "-force_key_frames", "expr:gte(t,n_forced*1)"])
        .args(["-c:a", "aac", "-b:a", "96k", "-ac", "2"])
        .args([
            "-movflags",
            "+faststart",
            "-progress",
            "pipe:1",
            "-nostats",
            "-f",
            "mp4",
        ])
        .arg(&part)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                MediaError::ToolMissing("ffmpeg", "ZF_FFMPEG")
            } else {
                MediaError::Io(err)
            }
        })?;
    // Error output is read on the side so that a chatty ffmpeg cannot stall on a full pipe.
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
    let mut cancelled = false;
    for line in stdout.lines() {
        let Ok(line) = line else { break };
        if cancel.is_cancelled() {
            cancelled = true;
            let _ = child.kill();
            break;
        }
        // `out_time_us` in current ffmpeg; older ones call the same number `out_time_ms`.
        let done_us = line
            .strip_prefix("out_time_us=")
            .or_else(|| line.strip_prefix("out_time_ms="))
            .and_then(|v| v.trim().parse::<f64>().ok());
        if let Some(us) = done_us
            && duration_s > 0.0
        {
            progress((us / 1e6 / duration_s).clamp(0.0, 0.99));
        }
    }
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    if cancelled || cancel.is_cancelled() {
        let _ = std::fs::remove_file(&part);
        return Err(MediaError::Cancelled);
    }
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(MediaError::Failed {
            tool: "ffmpeg",
            message: tail(&errors),
        });
    }
    std::fs::rename(&part, dest)?;
    progress(1.0);
    Ok(())
}

/// Saves the frame at `at_s` seconds of `source` as a JPEG at `dest`, at most 480 pixels wide.
pub fn make_thumbnail(tools: &Tools, source: &Path, dest: &Path, at_s: f64) -> Result<()> {
    let at = format!("{:.3}", at_s.max(0.0));
    let args: [&OsStr; 16] = [
        "-hide_banner".as_ref(),
        "-nostdin".as_ref(),
        "-y".as_ref(),
        "-loglevel".as_ref(),
        "error".as_ref(),
        "-ss".as_ref(),
        at.as_ref(),
        "-i".as_ref(),
        source.as_os_str(),
        "-frames:v".as_ref(),
        "1".as_ref(),
        "-vf".as_ref(),
        "scale='min(480,iw)':-2".as_ref(),
        "-f".as_ref(),
        "mjpeg".as_ref(),
        dest.as_os_str(),
    ];
    run(&tools.ffmpeg, "ffmpeg", "ZF_FFMPEG", &args)?;
    if std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = std::fs::remove_file(dest);
        return Err(MediaError::Failed {
            tool: "ffmpeg",
            message: "no frame at that time".into(),
        });
    }
    Ok(())
}

/// Runs ffmpeg writing raw data to its output and hands that on in pieces of `piece` bytes.
/// `expected` is how many pieces should come, for `progress`.
fn read_raw(
    tools: &Tools,
    args: &[&OsStr],
    piece: usize,
    expected: f64,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
    each: &mut dyn FnMut(&[u8]),
) -> Result<()> {
    let mut child = quiet_command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(args)
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                MediaError::ToolMissing("ffmpeg", "ZF_FFMPEG")
            } else {
                MediaError::Io(err)
            }
        })?;
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
    let mut buffer = vec![0u8; piece];
    let mut count = 0usize;
    let mut cancelled = false;
    while stdout.read_exact(&mut buffer).is_ok() {
        if cancel.is_cancelled() {
            cancelled = true;
            let _ = child.kill();
            break;
        }
        each(&buffer);
        count += 1;
        if count.is_multiple_of(64) && expected > 0.0 {
            progress((count as f64 / expected).clamp(0.0, 0.99));
        }
    }
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    if cancelled || cancel.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    if !status.success() {
        return Err(MediaError::Failed {
            tool: "ffmpeg",
            message: tail(&errors),
        });
    }
    progress(1.0);
    Ok(())
}

/// How much the picture changes, `rate_hz` times a second: the mean difference in brightness
/// between each moment and the one before, on a picture shrunk to a thumbnail. Entry `i`
/// belongs to time `i / rate_hz`; the first has nothing before it and is not a number.
/// A camera that turns makes this rise; one that holds still on a still scene leaves it low.
pub fn motion_signal(
    tools: &Tools,
    video: &Path,
    rate_hz: u32,
    duration_s: f64,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<Vec<f64>> {
    const WIDTH: usize = 48;
    const HEIGHT: usize = 27;
    let filter = format!("fps={rate_hz},scale={WIDTH}:{HEIGHT}:flags=area,format=gray");
    let args: Vec<&OsStr> = [
        "-i".as_ref(),
        video.as_os_str(),
        "-map".as_ref(),
        "0:v:0".as_ref(),
        "-vf".as_ref(),
        filter.as_ref(),
        "-f".as_ref(),
        "rawvideo".as_ref(),
    ]
    .to_vec();
    let mut signal = Vec::new();
    let mut previous: Option<Vec<u8>> = None;
    read_raw(
        tools,
        &args,
        WIDTH * HEIGHT,
        duration_s * f64::from(rate_hz),
        progress,
        cancel,
        &mut |frame| {
            signal.push(match &previous {
                Some(before) => {
                    let total: u32 = frame
                        .iter()
                        .zip(before)
                        .map(|(a, b)| u32::from(a.abs_diff(*b)))
                        .sum();
                    f64::from(total) / (WIDTH * HEIGHT) as f64
                }
                None => f64::NAN,
            });
            previous = Some(frame.to_vec());
        },
    )?;
    Ok(signal)
}

/// How loud the video's sound is, `rate_hz` times a second, in the band where motors and
/// propellers are heard (100 to 2000 Hz). Entry `i` covers the time from `i / rate_hz` on.
/// Empty when the file has no sound.
pub fn sound_level(
    tools: &Tools,
    video: &Path,
    rate_hz: u32,
    duration_s: f64,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<Vec<f64>> {
    const SAMPLE_RATE: u32 = 8000;
    let per_entry = (SAMPLE_RATE / rate_hz) as usize;
    let args: Vec<&OsStr> = [
        "-i".as_ref(),
        video.as_os_str(),
        "-map".as_ref(),
        "0:a:0".as_ref(),
        "-af".as_ref(),
        "highpass=f=100,lowpass=f=2000".as_ref(),
        "-ar".as_ref(),
        "8000".as_ref(),
        "-ac".as_ref(),
        "1".as_ref(),
        "-f".as_ref(),
        "s16le".as_ref(),
    ]
    .to_vec();
    let mut signal = Vec::new();
    read_raw(
        tools,
        &args,
        per_entry * 2,
        duration_s * f64::from(rate_hz),
        progress,
        cancel,
        &mut |bytes| {
            let energy: f64 = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f64::from(i16::from_le_bytes(*b)).powi(2))
                .sum();
            signal.push((energy / per_entry as f64).sqrt());
        },
    )?;
    Ok(signal)
}

/// What to make when a video is exported with a picture laid over it.
#[derive(Debug, Clone)]
pub struct OverlayExport {
    pub source: PathBuf,
    pub output: PathBuf,
    /// The part of the source to export, in its own seconds.
    pub start_s: f64,
    pub duration_s: f64,
    /// Size and rate of the result; the overlay pictures have this size.
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Leaves out what the source says about itself (where and when it was filmed, on what).
    pub strip_metadata: bool,
    pub audio: ExportAudio,
    pub encoder: Encoder,
}

/// What turns the pictures of an export into H.264.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoder {
    /// libx264, on the processor. Works everywhere ffmpeg has it.
    #[default]
    Software,
    /// NVIDIA graphics cards.
    Nvenc,
    /// Intel Quick Sync.
    Qsv,
    /// Intel and AMD graphics on Linux.
    Vaapi,
    /// Apple hardware.
    VideoToolbox,
}

impl Encoder {
    /// The name ffmpeg knows it by.
    pub fn codec(self) -> &'static str {
        match self {
            Encoder::Software => "libx264",
            Encoder::Nvenc => "h264_nvenc",
            Encoder::Qsv => "h264_qsv",
            Encoder::Vaapi => "h264_vaapi",
            Encoder::VideoToolbox => "h264_videotoolbox",
        }
    }

    /// Options that come before the inputs.
    fn before_inputs(self) -> &'static [&'static str] {
        match self {
            Encoder::Vaapi => &["-vaapi_device", "/dev/dri/renderD128"],
            _ => &[],
        }
    }

    /// What is added to the end of the filter chain: the pictures in the form it takes.
    fn filter_tail(self) -> &'static str {
        match self {
            Encoder::Vaapi => ",format=nv12,hwupload",
            Encoder::Qsv => ",format=nv12",
            _ => ",format=yuv420p",
        }
    }

    /// Encoder options, for about the same quality from each.
    fn options(self) -> &'static [&'static str] {
        match self {
            Encoder::Software => &["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"],
            Encoder::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                "21",
                "-b:v",
                "0",
            ],
            Encoder::Qsv => &["-c:v", "h264_qsv", "-global_quality", "22"],
            Encoder::Vaapi => &["-c:v", "h264_vaapi", "-qp", "22"],
            Encoder::VideoToolbox => &["-c:v", "h264_videotoolbox", "-q:v", "60"],
        }
    }
}

/// Picks the encoder for an export: a graphics card's when `hardware` is wanted and one is
/// shown to work, else the software one. "Works" means a short trial encode succeeds; that
/// ffmpeg lists an encoder says only that it was built in, not that the machine has the
/// hardware and drivers for it.
pub fn pick_encoder(tools: &Tools, hardware: bool) -> Encoder {
    if !hardware {
        return Encoder::Software;
    }
    // Asked once for each ffmpeg while the program runs: the trials take about half a second.
    static PICKED: OnceLock<Mutex<HashMap<PathBuf, Encoder>>> = OnceLock::new();
    let picked = PICKED.get_or_init(Default::default);
    if let Some(known) = picked
        .lock()
        .ok()
        .and_then(|map| map.get(&tools.ffmpeg).copied())
    {
        return known;
    }
    let found = try_encoders(tools);
    if let Ok(mut map) = picked.lock() {
        map.insert(tools.ffmpeg.clone(), found);
    }
    found
}

fn try_encoders(tools: &Tools) -> Encoder {
    let listed = quiet_command(&tools.ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    [
        Encoder::Nvenc,
        Encoder::VideoToolbox,
        Encoder::Qsv,
        Encoder::Vaapi,
    ]
    .into_iter()
    .filter(|e| listed.contains(e.codec()))
    .find(|e| trial_encode(tools, *e))
    .unwrap_or(Encoder::Software)
}

/// Encodes a fifth of a second of black with an encoder and says whether that worked.
fn trial_encode(tools: &Tools, encoder: Encoder) -> bool {
    let filter = format!("null{}", encoder.filter_tail());
    quiet_command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .args(encoder.before_inputs())
        .args(["-f", "lavfi", "-i", "color=black:s=320x240:r=10:d=0.2"])
        .args(["-vf", &filter])
        .args(encoder.options())
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// What an export does about sound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExportAudio {
    /// Carried over as it is, where there is any.
    #[default]
    Copy,
    /// Encoded anew in one common form (AAC, 48 kHz, stereo), with silence where the source
    /// has no sound: for parts that are to be joined into one file.
    Uniform,
    /// Left out.
    None,
}

/// How many overlay pictures an export of this length needs.
pub fn overlay_frames(duration_s: f64, fps: f64) -> u64 {
    (duration_s * fps).ceil().max(1.0) as u64
}

/// Exports a part of a video with an overlay drawn over every frame. `draw` is asked for the
/// overlay of each output frame in turn (frame `n` is `n / fps` seconds into the part) and
/// writes it as premultiplied RGBA of the export's size. The picture is encoded as H.264;
/// sound is carried over as it is. `progress` gets the fraction done.
pub fn export_with_overlay(
    tools: &Tools,
    export: &OverlayExport,
    draw: &mut dyn FnMut(u64, &mut dyn Write) -> std::io::Result<()>,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<()> {
    let size = format!("{}x{}", export.width, export.height);
    let rate = format!("{:.3}", export.fps);
    // The picture keeps its shape: it is fitted into the export's size and, where the shapes
    // differ, centred on black.
    let (w, h) = (export.width, export.height);
    let filter = format!(
        "[1:v]fps={rate},scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,\
         pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1[video];\
         [video][0:v]overlay=alpha=premultiplied:shortest=1{}[out]",
        export.encoder.filter_tail()
    );
    let length = format!("{:.3}", export.duration_s);
    // For parts to be joined, a source without sound gets silence of the same length.
    let silence = export.audio == ExportAudio::Uniform
        && !probe(tools, &export.source).is_ok_and(|info| info.has_audio);
    let mut command = quiet_command(&tools.ffmpeg);
    command
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
        .args(export.encoder.before_inputs())
        .args([
            "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &size, "-r", &rate,
        ])
        .args(["-i", "pipe:0"])
        .args([
            "-ss",
            &format!("{:.3}", export.start_s.max(0.0)),
            "-t",
            &length,
        ])
        .arg("-i")
        .arg(&export.source);
    if silence {
        command
            .args(["-f", "lavfi", "-t", &length])
            .args(["-i", "anullsrc=channel_layout=stereo:sample_rate=48000"]);
    }
    command
        .args(["-filter_complex", &filter, "-map", "[out]"])
        .args(export.encoder.options())
        .args(["-video_track_timescale", "90000", "-movflags", "+faststart"]);
    match export.audio {
        ExportAudio::Copy => command.args(["-map", "1:a?", "-c:a", "copy"]),
        ExportAudio::Uniform => command
            .args(["-map", if silence { "2:a:0" } else { "1:a:0" }])
            .args([
                "-c:a", "aac", "-b:a", "160k", "-ar", "48000", "-ac", "2", "-t", &length,
            ]),
        ExportAudio::None => command.arg("-an"),
    };
    if export.strip_metadata {
        command.args(["-map_metadata", "-1", "-map_chapters", "-1"]);
    }
    let mut child = command
        .arg(&export.output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                MediaError::ToolMissing("ffmpeg", "ZF_FFMPEG")
            } else {
                MediaError::Io(err)
            }
        })?;
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let mut stdin =
        std::io::BufWriter::with_capacity(1 << 20, child.stdin.take().expect("stdin is piped"));
    // One picture more than the video should need: the video ends the export, not the overlay.
    let total = overlay_frames(export.duration_s, export.fps) + 1;
    let mut cancelled = false;
    for n in 0..total {
        if cancel.is_cancelled() {
            cancelled = true;
            let _ = child.kill();
            break;
        }
        // ffmpeg closes its input once the video has ended; that is the normal way out.
        if draw(n, &mut stdin).is_err() {
            break;
        }
        if n.is_multiple_of(8) {
            progress((n as f64 / total as f64).min(0.99));
        }
    }
    let _ = stdin.flush();
    drop(stdin);
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    if cancelled || cancel.is_cancelled() {
        let _ = std::fs::remove_file(&export.output);
        return Err(MediaError::Cancelled);
    }
    if !status.success() {
        let _ = std::fs::remove_file(&export.output);
        return Err(MediaError::Failed {
            tool: "ffmpeg",
            message: tail(&errors),
        });
    }
    progress(1.0);
    Ok(())
}

/// Joins exported parts, made alike (same size, rate and encoders), into one file without
/// encoding again. The parts are played one after another in the order given.
pub fn join_videos(
    tools: &Tools,
    parts: &[PathBuf],
    output: &Path,
    strip_metadata: bool,
) -> Result<()> {
    let list = output.with_extension("parts.txt");
    let lines: String = parts
        .iter()
        .map(|part| format!("file '{}'\n", part.to_string_lossy().replace('\'', "'\\''")))
        .collect();
    std::fs::write(&list, lines)?;
    let mut args: Vec<&OsStr> = [
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
    ]
    .iter()
    .map(OsStr::new)
    .collect();
    args.push(list.as_os_str());
    args.extend(
        ["-c", "copy", "-movflags", "+faststart"]
            .iter()
            .map(OsStr::new),
    );
    if strip_metadata {
        args.extend(["-map_metadata", "-1"].iter().map(OsStr::new));
    }
    args.push(output.as_os_str());
    let result = run(&tools.ffmpeg, "ffmpeg", "ZF_FFMPEG", &args);
    let _ = std::fs::remove_file(&list);
    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }
    result.map(|_| ())
}

/// Positions in `data` where an H.264 access unit begins: at each access unit delimiter.
fn access_units(data: &[u8]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            let (code, nal) = if data[i + 2] == 1 {
                (3, data[i + 3])
            } else if data[i + 2] == 0 && i + 4 < data.len() && data[i + 3] == 1 {
                (4, data[i + 4])
            } else {
                i += 1;
                continue;
            };
            if nal & 0x1f == 9 {
                starts.push(i);
            }
            i += code;
        } else {
            i += 1;
        }
    }
    starts
}

/// What [`h264_frames`] is to make.
#[derive(Debug, Clone, Copy)]
pub struct FrameSpec {
    /// Pictures a second.
    pub fps: f64,
    /// Wider videos are scaled down to this; 0 keeps the width.
    pub max_width: u32,
    /// How long the video is, for progress.
    pub duration_s: f64,
}

/// Encodes a video anew as H.264 pictures that each stand in a stream of their own, the way
/// message formats such as MCAP carry video: Annex B, no pictures that depend on later ones,
/// a key picture with its headers every second. `each` gets the pictures in order; picture
/// `n` belongs `n / fps` seconds into the video. Returns how many there were.
pub fn h264_frames(
    tools: &Tools,
    video: &Path,
    spec: FrameSpec,
    each: &mut dyn FnMut(u64, &[u8]) -> Result<()>,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<u64> {
    let FrameSpec {
        fps,
        max_width,
        duration_s,
    } = spec;
    let scale = if max_width > 0 {
        format!(",scale='min({max_width},iw)':-2")
    } else {
        ",scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string()
    };
    let filter = format!("fps={fps:.3}{scale}");
    let gop = format!("{}", fps.round().max(1.0) as u32);
    let mut child = quiet_command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i"])
        .arg(video)
        .args(["-map", "0:v:0", "-an", "-vf", &filter])
        .args([
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p",
        ])
        .args([
            "-bf",
            "0",
            "-g",
            &gop,
            "-x264-params",
            "repeat-headers=1:aud=1",
        ])
        .args(["-f", "h264", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                MediaError::ToolMissing("ffmpeg", "ZF_FFMPEG")
            } else {
                MediaError::Io(err)
            }
        })?;
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let expected = (duration_s * fps).max(1.0);
    let mut pending: Vec<u8> = Vec::with_capacity(1 << 20);
    let mut block = vec![0u8; 1 << 16];
    let mut count = 0u64;
    let mut failed: Option<MediaError> = None;
    loop {
        if cancel.is_cancelled() {
            failed = Some(MediaError::Cancelled);
            break;
        }
        let read = stdout.read(&mut block)?;
        if read == 0 {
            break;
        }
        // The last bytes before the new ones may be the beginning of a start code.
        let from = pending.len().saturating_sub(4);
        pending.extend_from_slice(&block[..read]);
        let starts: Vec<usize> = access_units(&pending[from..])
            .into_iter()
            .map(|at| at + from)
            .filter(|at| *at > 0)
            .collect();
        let mut begin = 0;
        for start in starts {
            if let Err(err) = each(count, &pending[begin..start]) {
                failed = Some(err);
                break;
            }
            count += 1;
            begin = start;
        }
        if failed.is_some() {
            break;
        }
        pending.drain(..begin);
        progress((count as f64 / expected).min(0.99));
    }
    if failed.is_some() {
        let _ = child.kill();
    } else if !pending.is_empty() {
        match each(count, &pending) {
            Ok(()) => count += 1,
            Err(err) => failed = Some(err),
        }
    }
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    if let Some(err) = failed {
        return Err(err);
    }
    if !status.success() {
        return Err(MediaError::Failed {
            tool: "ffmpeg",
            message: tail(&errors),
        });
    }
    progress(1.0);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_frame_rates() {
        assert_eq!(rate("25"), Some(25.0));
        assert!((rate("30000/1001").unwrap() - 29.97).abs() < 0.001);
        assert_eq!(rate("0/0"), None);
        assert_eq!(rate("x"), None);
    }

    /// A fragmented camera file: the stream's stated length covers one fragment, the
    /// container's is right, and the stated frame rates are both wrong.
    #[test]
    fn trusts_the_container_over_a_fragmented_stream() {
        let json = r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":1024,"height":768,
            "avg_frame_rate":"16400/14099","r_frame_rate":"47/12","duration":"35.2475","nb_frames":"628",
            "disposition":{"attached_pic":0},"tags":{"creation_time":"2026-11-29T12:59:27.000000Z"}}],
            "format":{"duration":"314.000000","tags":{}}}"#;
        let info = parse_probe(json, "cam.mp4").unwrap();
        assert_eq!(info.duration_s, 314.0);
        assert_eq!(
            (info.width, info.height, info.codec.as_str()),
            (1024, 768, "h264")
        );
        assert!((info.fps - 2.0).abs() < 1e-9);
        assert!(!info.has_audio);
        assert_eq!(
            info.creation_time.as_deref(),
            Some("2026-11-29T12:59:27.000000Z")
        );
    }

    /// A phone held upright stores its picture on its side with a note to turn it; some files
    /// have pixels that are not square. Either way the size reported is the size shown.
    #[test]
    fn reports_the_size_a_picture_is_shown_at() {
        let phone = r#"{"streams":[{"codec_type":"video","codec_name":"hevc","width":1920,"height":1080,
            "avg_frame_rate":"30/1","duration":"10.0","sample_aspect_ratio":"1:1",
            "side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]}],"format":{"duration":"10.0"}}"#;
        let info = parse_probe(phone, "phone.mp4").unwrap();
        assert_eq!((info.width, info.height), (1080, 1920));
        let older = r#"{"streams":[{"codec_type":"video","width":1280,"height":720,"avg_frame_rate":"30/1",
            "tags":{"rotate":"270"}}],"format":{"duration":"10.0"}}"#;
        let info = parse_probe(older, "old.mov").unwrap();
        assert_eq!((info.width, info.height), (720, 1280));
        let upside_down = r#"{"streams":[{"codec_type":"video","width":1280,"height":720,"avg_frame_rate":"30/1",
            "side_data_list":[{"rotation":180}]}],"format":{"duration":"10.0"}}"#;
        let info = parse_probe(upside_down, "flip.mp4").unwrap();
        assert_eq!((info.width, info.height), (1280, 720));
        let wide_pixels = r#"{"streams":[{"codec_type":"video","width":1440,"height":1080,"avg_frame_rate":"25/1",
            "sample_aspect_ratio":"4:3"}],"format":{"duration":"10.0"}}"#;
        let info = parse_probe(wide_pixels, "hdv.mts").unwrap();
        assert_eq!((info.width, info.height), (1920, 1080));
    }

    #[test]
    fn audio_only_and_cover_art_are_not_video() {
        let audio =
            r#"{"streams":[{"codec_type":"audio","codec_name":"aac"}],"format":{"duration":"10"}}"#;
        assert_eq!(
            parse_probe(audio, "a.m4a").unwrap_err().code(),
            "media.not_video"
        );
        let cover = r#"{"streams":[{"codec_type":"audio"},{"codec_type":"video","codec_name":"mjpeg",
            "disposition":{"attached_pic":1}}],"format":{"duration":"10"}}"#;
        assert_eq!(
            parse_probe(cover, "a.mp3").unwrap_err().code(),
            "media.not_video"
        );
        assert_eq!(
            parse_probe("not json", "x").unwrap_err().code(),
            "media.failed"
        );
    }

    #[test]
    fn reads_ffmpeg_versions() {
        let old =
            "ffmpeg version 4.4.2-0ubuntu0.22.04.1 Copyright (c) 2000-2021 the FFmpeg developers";
        assert!(!version_at_least(old, 5, 1));
        assert!(!version_at_least("ffmpeg version 5.0.1 Copyright", 5, 1));
        assert!(version_at_least("ffmpeg version 5.1 Copyright", 5, 1));
        assert!(version_at_least(
            "ffmpeg version 6.1.1-3ubuntu5 Copyright",
            5,
            1
        ));
        assert!(version_at_least("ffmpeg version n7.0.2 Copyright", 5, 1));
        assert!(version_at_least(
            "ffmpeg version N-112345-gabcdef Copyright",
            5,
            1
        ));
        assert!(version_at_least(
            "ffmpeg version 2024-05-01-git-abc Copyright",
            5,
            1
        ));
        assert!(version_at_least("", 5, 1));
    }

    #[test]
    fn error_messages_keep_the_last_lines() {
        assert_eq!(tail("a\n\nb\nc\nd\n"), "b; c; d");
        assert_eq!(tail(""), "no error message");
    }
}
