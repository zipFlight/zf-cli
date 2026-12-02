// SPDX-License-Identifier: AGPL-3.0-or-later
//! Exporting a video with the flight's telemetry drawn over it.
//!
//! Three steps, like attaching: a plan made with the library (what the log says, where the
//! video is), the long part without it (drawing and encoding), and nothing to record at the
//! end, since the result is a file outside the library.

use std::path::{Path, PathBuf};

use duckdb::params;
use serde::{Deserialize, Serialize};
use zf_media::{
    CancelToken, Encoder, ExportAudio, MediaError, OverlayExport, Tools, export_with_overlay,
    join_videos, overlay_frames, pick_encoder,
};
use zf_render::{Caption, FlightData, Layout, Options, Renderer, Units};

use crate::Library;
use crate::catalog::sql_string;
use crate::error::{Result, StoreError};
use crate::parquet_sink::TIME_COLUMN;

/// What the user chose for an export. Everything has a default.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ExportOptions {
    /// The part of the video to export, in seconds of the video; the whole when left out.
    pub from_s: Option<f64>,
    pub to_s: Option<f64>,
    /// Leaves out what tells where the flight took place: the take-off point on the map, and
    /// what the source file says about itself (place, time, camera).
    pub privacy: bool,
    pub units: Units,
    /// What is shown and where; the standard layout when left out.
    pub layout: Option<Layout>,
    /// The result is scaled down to this height when the video is taller. 0 keeps its size.
    pub max_height: u32,
    /// Encode on a graphics card where ffmpeg has one that works. Off unless asked for: the
    /// pictures are still decoded and laid over each other on the processor, so the card
    /// seldom makes an export faster, and on some machines makes it slower.
    pub hardware: bool,
}

/// Everything needed to export, read from the library. Made by [`Library::plan_export`].
#[derive(Clone)]
pub struct ExportPlan {
    source: PathBuf,
    start_s: f64,
    duration_s: f64,
    width: u32,
    height: u32,
    fps: f64,
    /// Flight time (seconds from the start of the log) at which the video starts, and how
    /// many seconds of flight a second of video lasts.
    video_at_s: f64,
    pace: f64,
    data: FlightData,
    layout: Layout,
    options: ExportOptions,
    audio: ExportAudio,
    has_audio: bool,
    encoder: Encoder,
}

/// What an export made.
#[derive(Debug, Clone, Serialize)]
pub struct Exported {
    pub path: String,
    pub duration_s: f64,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    /// What encoded it.
    pub encoder: Encoder,
}

impl ExportPlan {
    pub fn duration_s(&self) -> f64 {
        self.duration_s
    }
}

/// The long part: draws the overlay for every frame and has ffmpeg lay it over the video and
/// encode the result to `output`. `progress` gets the fraction done.
///
/// When a graphics card's encoder was planned and fails, the export is done again on the
/// processor: a trial encode says an encoder works, not that it takes every picture size.
pub fn run_export(
    plan: ExportPlan,
    output: &Path,
    tools: &Tools,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<Exported> {
    if plan.encoder == Encoder::Software {
        return encode(plan, output, tools, progress, cancel);
    }
    let again = ExportPlan {
        encoder: Encoder::Software,
        ..plan.clone()
    };
    match encode(plan, output, tools, progress, cancel) {
        Err(StoreError::Media(MediaError::Failed { .. })) => {
            encode(again, output, tools, progress, cancel)
        }
        other => other,
    }
}

fn encode(
    plan: ExportPlan,
    output: &Path,
    tools: &Tools,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<Exported> {
    let options = Options {
        width: plan.width,
        height: plan.height,
        units: plan.options.units,
        privacy: plan.options.privacy,
    };
    let mut renderer =
        Renderer::new(&plan.layout, plan.data, options).map_err(StoreError::Invalid)?;
    let export = OverlayExport {
        source: plan.source,
        output: output.to_path_buf(),
        start_s: plan.start_s,
        duration_s: plan.duration_s,
        width: plan.width,
        height: plan.height,
        fps: plan.fps,
        strip_metadata: plan.options.privacy,
        audio: plan.audio,
        encoder: plan.encoder,
    };
    let (start_s, fps, video_at_s, pace) = (plan.start_s, plan.fps, plan.video_at_s, plan.pace);
    export_with_overlay(
        tools,
        &export,
        &mut |frame, out| {
            let in_video = start_s + frame as f64 / fps;
            out.write_all(renderer.draw(video_at_s + in_video * pace))
        },
        progress,
        cancel,
    )?;
    Ok(Exported {
        path: output.to_string_lossy().into_owned(),
        duration_s: export.duration_s,
        width: export.width,
        height: export.height,
        frames: overlay_frames(export.duration_s, export.fps),
        encoder: export.encoder,
    })
}

/// Exports several videos as one file: each is exported as a part beside `output`, then the
/// parts are joined without encoding again. The plans must come from
/// [`Library::plan_export_all`], which makes them alike.
pub fn run_export_all(
    plans: Vec<ExportPlan>,
    output: &Path,
    tools: &Tools,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<Exported> {
    let total: f64 = plans.iter().map(|p| p.duration_s).sum::<f64>().max(0.001);
    let privacy = plans.first().is_some_and(|p| p.options.privacy);
    let name = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    let work = output.with_file_name(format!(".{name}.parts"));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let hardware = plans.iter().any(|p| p.encoder != Encoder::Software);
    let software: Vec<ExportPlan> = plans
        .iter()
        .filter(|_| hardware)
        .map(|p| ExportPlan {
            encoder: Encoder::Software,
            ..p.clone()
        })
        .collect();
    let mut all = |plans: Vec<ExportPlan>| -> Result<Exported> {
        let mut parts = Vec::with_capacity(plans.len());
        let mut done_s = 0.0;
        let mut made: Option<Exported> = None;
        for (i, plan) in plans.into_iter().enumerate() {
            let part = work.join(format!("part-{i:03}.mp4"));
            let length = plan.duration_s;
            // The last hundredth is the joining.
            let mut share = |f: f64| progress(((done_s + f * length) / total * 0.99).min(0.99));
            let one = encode(plan, &part, tools, &mut share, cancel)?;
            done_s += length;
            made = Some(match made {
                Some(sum) => Exported {
                    duration_s: sum.duration_s + one.duration_s,
                    frames: sum.frames + one.frames,
                    ..sum
                },
                None => one,
            });
            parts.push(part);
        }
        join_videos(tools, &parts, output, privacy)?;
        let made = made.ok_or_else(|| StoreError::Invalid("nothing to export".into()))?;
        Ok(Exported {
            path: output.to_string_lossy().into_owned(),
            ..made
        })
    };
    // Parts can only be joined when one encoder made them all: if the graphics card's fails
    // on any, all are made again on the processor.
    let result = match all(plans) {
        Err(StoreError::Media(MediaError::Failed { .. })) if hardware => all(software),
        other => other,
    };
    let _ = std::fs::remove_dir_all(&work);
    progress(1.0);
    result
}

impl Library {
    /// Reads what an export of a video needs. The original is used where it can still be
    /// found (it is the better picture), else the playback copy.
    pub fn plan_export(
        &self,
        file_id: &str,
        options: &ExportOptions,
        tools: &Tools,
    ) -> Result<ExportPlan> {
        let video = self
            .video(file_id)?
            .ok_or_else(|| StoreError::Invalid("this video is no longer in the library".into()))?;
        let conn = self.catalog().connection();
        let (dir, rel_path, orig_path, first_t_us): (String, Option<String>, Option<String>, i64) =
            conn.query_row(
                "SELECT f.dir, x.rel_path, x.orig_path, f.first_t_us
             FROM files x JOIN flights f USING (flight_id) WHERE x.file_id = ?",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        let flight_dir = self.root().join(&dir);
        let original = rel_path
            .map(|rel| flight_dir.join(rel))
            .or(orig_path.map(PathBuf::from))
            .filter(|path| path.is_file());
        let (source, info) =
            match original.and_then(|path| zf_media::probe(tools, &path).ok().map(|i| (path, i))) {
                Some(found) => found,
                None => {
                    let proxy = PathBuf::from(&video.proxy_path);
                    let info = zf_media::probe(tools, &proxy)?;
                    (proxy, info)
                }
            };

        let length = if info.duration_s > 0.0 {
            info.duration_s
        } else {
            video.duration_s
        };
        let start_s = options.from_s.unwrap_or(0.0).clamp(0.0, length);
        let end_s = options.to_s.unwrap_or(length).clamp(0.0, length);
        if end_s - start_s < 0.2 {
            return Err(StoreError::Invalid(
                "the part to export is shorter than a fifth of a second".into(),
            ));
        }
        // Sizes a video encoder takes: even, and no taller than asked for.
        let (mut width, mut height) = (info.width.max(2), info.height.max(2));
        if options.max_height > 0 && height > options.max_height {
            width = (f64::from(width) * f64::from(options.max_height) / f64::from(height)).round()
                as u32;
            height = options.max_height;
        }
        let (width, height) = (width.max(2) & !1, height.max(2) & !1);
        let fps = if info.fps.is_finite() && info.fps >= 1.0 {
            info.fps.min(60.0)
        } else {
            30.0
        };

        // The log's side: the canonical signals, ten a second.
        let signals = flight_dir.join("canonical").join("signals.parquet");
        if !signals.is_file() {
            return Err(StoreError::Invalid(
                "this flight has no signals to draw; import its log again".into(),
            ));
        }
        let sql = format!(
            "SELECT {TIME_COLUMN}, lat, lon, yaw, alt_rel, speed, batt_v, batt_a, batt_mah
             FROM read_parquet({}) ORDER BY {TIME_COLUMN}",
            sql_string(&signals.to_string_lossy())
        );
        let mut data = FlightData::default();
        {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let t_us: i64 = r.get(0)?;
                let value = |n: usize| -> duckdb::Result<f64> {
                    Ok(r.get::<_, Option<f64>>(n)?.unwrap_or(f64::NAN))
                };
                let (mut lat, mut lon) = (value(1)?, value(2)?);
                // Before the first fix receivers report zeros.
                if lat.abs() < 1e-6 && lon.abs() < 1e-6 {
                    (lat, lon) = (f64::NAN, f64::NAN);
                }
                data.t.push((t_us - first_t_us) as f64 / 1e6);
                data.lat.push(lat);
                data.lon.push(lon);
                data.yaw.push(value(3)?);
                data.alt.push(value(4)?);
                data.speed.push(value(5)?);
                data.volts.push(value(6)?);
                data.amps.push(value(7)?);
                data.mah.push(value(8)?);
            }
        }
        // Events: mode changes say which mode; warnings and worse, and the user's markers,
        // say what they say.
        for event in self.catalog().events(&video.flight_id, 0)? {
            let text = event.text.clone().unwrap_or_else(|| event.kind.clone());
            if event.kind == "mode" {
                data.modes.push((event.t_s, text.clone()));
                data.captions.push(Caption {
                    t: event.t_s,
                    text: format!("Mode: {text}"),
                    severity: 0,
                });
            } else if event.severity >= 2 || event.kind == "marker" {
                data.captions.push(Caption {
                    t: event.t_s,
                    text,
                    severity: i8::from(event.severity >= 2),
                });
            }
        }
        data.captions.sort_by(|a, b| a.t.total_cmp(&b.t));

        Ok(ExportPlan {
            source,
            start_s,
            duration_s: end_s - start_s,
            width,
            height,
            fps,
            video_at_s: (video.offset_us - first_t_us) as f64 / 1e6,
            pace: 1.0 + video.drift_ppm / 1e6,
            data,
            layout: options.layout.clone().unwrap_or_else(Layout::standard),
            options: options.clone(),
            encoder: pick_encoder(tools, options.hardware),
            audio: ExportAudio::Copy,
            has_audio: info.has_audio,
        })
    }

    /// Reads what is needed to export all of a flight's videos as one file: one plan a
    /// video, in the order they come in the flight. The file takes its size and frame rate
    /// from the first; the others are fitted into that, keeping their shape. `from_s` and
    /// `to_s` of the options are not used.
    pub fn plan_export_all(
        &self,
        flight_id: &str,
        options: &ExportOptions,
        tools: &Tools,
    ) -> Result<Vec<ExportPlan>> {
        let mut videos = self.videos(flight_id)?;
        if videos.is_empty() {
            return Err(StoreError::Invalid("this flight has no videos".into()));
        }
        videos.sort_by_key(|v| v.offset_us);
        let whole = ExportOptions {
            from_s: None,
            to_s: None,
            ..options.clone()
        };
        let mut plans = Vec::with_capacity(videos.len());
        for video in &videos {
            plans.push(self.plan_export(&video.file_id, &whole, tools)?);
        }
        let (width, height, fps, encoder) = (
            plans[0].width,
            plans[0].height,
            plans[0].fps,
            plans[0].encoder,
        );
        // Parts can only be joined when all have sound of one kind, or none has any.
        let audio = if plans.iter().any(|p| p.has_audio) {
            ExportAudio::Uniform
        } else {
            ExportAudio::None
        };
        for plan in &mut plans {
            (plan.width, plan.height, plan.fps, plan.audio) = (width, height, fps, audio);
            plan.encoder = encoder;
        }
        Ok(plans)
    }

    /// Plans and runs an export in one call. For the command line and tests.
    pub fn export_video(
        &self,
        file_id: &str,
        options: &ExportOptions,
        output: &Path,
        tools: &Tools,
        progress: &mut dyn FnMut(f64),
        cancel: &CancelToken,
    ) -> Result<Exported> {
        let plan = self.plan_export(file_id, options, tools)?;
        run_export(plan, output, tools, progress, cancel)
    }
}
