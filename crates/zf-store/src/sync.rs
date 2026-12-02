// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finding where a video belongs on its flight's timeline from what is in both: the sound of
//! the motors against the motor outputs in the log, or how much the picture moves against how
//! fast the craft turns.
//!
//! Like attaching, this has a slow part that needs no catalog (reading the video) between two
//! quick ones (reading the log's side, recording the result), so an app can keep the library
//! usable meanwhile.

use std::path::PathBuf;

use duckdb::params;
use serde::{Deserialize, Serialize};
use zf_media::{CancelToken, Tools};
use zf_sync::{Limits, Match, align, prepare, resample};

use crate::Library;
use crate::canonical::SIGNAL_STEP_US;
use crate::catalog::sql_string;
use crate::error::{Result, StoreError};
use crate::parquet_sink::TIME_COLUMN;
use crate::video::VideoRow;

/// What a video and a log are compared by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncMethod {
    /// The loudness of the video's sound against the motor outputs. For a camera on the craft.
    Audio,
    /// How much the picture changes against how fast the craft turns. Needs no sound.
    Motion,
}

impl SyncMethod {
    pub fn name(self) -> &'static str {
        match self {
            SyncMethod::Audio => "audio",
            SyncMethod::Motion => "motion",
        }
    }
}

/// Results below this are not good enough to act on without a person looking.
pub const SYNC_CONFIDENT: f64 = 0.5;

/// Samples a second the signals are compared at.
const MOTION_HZ: u32 = 10;
const AUDIO_HZ: u32 = 50;
/// With a camera clock that put the video in the flight, only this far around it is searched.
const CLOCK_WINDOW_S: f64 = 300.0;
/// Change slower than this is not what is compared (a battery running down, the light).
const DETREND_S: f64 = 20.0;

/// The log's side of one comparison.
#[derive(Debug, Clone)]
struct Reference {
    method: SyncMethod,
    rate_hz: u32,
    signal: Vec<f64>,
}

/// What is needed to look for a video's place. Made by [`Library::plan_sync`].
#[derive(Debug, Clone)]
pub struct SyncPlan {
    pub file_id: String,
    video: PathBuf,
    duration_s: f64,
    /// Log time of the first sample of every reference.
    t0_us: i64,
    references: Vec<Reference>,
    window_s: Option<(f64, f64)>,
}

/// A place found for a video.
#[derive(Debug, Clone, Serialize)]
pub struct SyncFound {
    pub file_id: String,
    pub method: SyncMethod,
    /// Log time at which the video starts.
    pub offset_us: i64,
    /// 0 to 1; see [`SYNC_CONFIDENT`].
    pub confidence: f64,
    /// Correlation at that place.
    pub score: f64,
}

/// The slow part: reads the video and looks for its place. `progress` gets the fraction done.
/// With several methods planned, the most confident result is returned.
pub fn find_sync(
    plan: &SyncPlan,
    tools: &Tools,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<SyncFound> {
    let limits = Limits {
        window_s: plan.window_s,
    };
    let steps = plan.references.len() as f64;
    let mut best: Option<(SyncMethod, Match)> = None;
    for (step, reference) in plan.references.iter().enumerate() {
        let mut part = |f: f64| progress((step as f64 + f) / steps);
        let rate = f64::from(reference.rate_hz);
        let probe = match reference.method {
            SyncMethod::Motion => {
                let raw = zf_media::motion_signal(
                    tools,
                    &plan.video,
                    reference.rate_hz,
                    plan.duration_s,
                    &mut part,
                    cancel,
                )?;
                // Half a second of averaging: cameras that record a few frames a second
                // change the picture in steps.
                prepare(&raw, rate, 0.5, DETREND_S)
            }
            SyncMethod::Audio => {
                let raw = zf_media::sound_level(
                    tools,
                    &plan.video,
                    reference.rate_hz,
                    plan.duration_s,
                    &mut part,
                    cancel,
                )?;
                prepare(&raw, rate, 0.1, DETREND_S)
            }
        };
        if let Some(found) = align(&reference.signal, &probe, rate, limits)
            && best.is_none_or(|(_, b)| found.confidence > b.confidence)
        {
            best = Some((reference.method, found));
        }
    }
    progress(1.0);
    let (method, found) = best.ok_or_else(|| {
        StoreError::Invalid(
            "the video and the log have too little in common to compare: too short, or nothing in them changes".into(),
        )
    })?;
    Ok(SyncFound {
        file_id: plan.file_id.clone(),
        method,
        offset_us: plan.t0_us + (found.start_s * 1e6).round() as i64,
        confidence: found.confidence,
        score: found.score,
    })
}

impl Library {
    /// Reads the log's side for finding a video's place. With no `method`, every method the
    /// video and the log allow is planned.
    pub fn plan_sync(&self, file_id: &str, method: Option<SyncMethod>) -> Result<SyncPlan> {
        let video = self
            .video(file_id)?
            .ok_or_else(|| StoreError::Invalid("this video is no longer in the library".into()))?;
        let conn = self.catalog().connection();
        let dir: String = conn.query_row(
            "SELECT dir FROM flights WHERE flight_id = ?",
            params![video.flight_id],
            |r| r.get(0),
        )?;
        let signals = self
            .root()
            .join(&dir)
            .join("canonical")
            .join("signals.parquet");
        if !signals.is_file() {
            return Err(StoreError::Invalid(
                "this flight has no signals to compare a video with; import its log again".into(),
            ));
        }
        let motors = |prefix: &str| {
            let list: Vec<String> = (1..=8).map(|n| format!("{prefix}{n}")).collect();
            format!("list_avg([{}])", list.join(", "))
        };
        let sql = format!(
            "SELECT {TIME_COLUMN}, roll, pitch, yaw, throttle, {}, {}
             FROM read_parquet({}) ORDER BY {TIME_COLUMN}",
            motors("motor"),
            motors("rpm"),
            sql_string(&signals.to_string_lossy())
        );
        type Row = (i64, [Option<f64>; 6]);
        let rows: Vec<Row> = {
            let mut stmt = conn.prepare(&sql)?;
            stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    [
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ],
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            return Err(StoreError::Invalid("this flight's log is empty".into()));
        };
        let t0_us = first.0;
        let length = ((last.0 - t0_us) / SIGNAL_STEP_US) as usize + 1;
        // One column of the file on the 10 Hz grid; steps the file lacks stay missing.
        let column = |n: usize| -> Vec<f64> {
            let mut out = vec![f64::NAN; length];
            for (t_us, values) in &rows {
                if let Some(v) = values[n] {
                    out[((t_us - t0_us) / SIGNAL_STEP_US) as usize] = v;
                }
            }
            out
        };
        let known = |signal: &[f64]| signal.iter().filter(|v| v.is_finite()).count();
        let grid_hz = 1e6 / SIGNAL_STEP_US as f64;

        let mut references = Vec::new();
        if method != Some(SyncMethod::Audio) {
            // How fast the craft turns: the change of attitude from one step to the next, in
            // degrees a second. Yaw goes the short way round north.
            let (roll, pitch, yaw) = (column(0), column(1), column(2));
            let mut turning = vec![f64::NAN; length];
            for i in 1..length {
                let d_yaw = ((yaw[i] - yaw[i - 1]) % 360.0 + 540.0) % 360.0 - 180.0;
                let (d_roll, d_pitch) = (roll[i] - roll[i - 1], pitch[i] - pitch[i - 1]);
                turning[i] = (d_roll * d_roll + d_pitch * d_pitch + d_yaw * d_yaw).sqrt() * grid_hz;
            }
            if known(&turning) > length / 2 {
                references.push(Reference {
                    method: SyncMethod::Motion,
                    rate_hz: MOTION_HZ,
                    signal: prepare(&turning, grid_hz, 0.5, DETREND_S),
                });
            }
        }
        if method != Some(SyncMethod::Motion) && video.has_audio {
            // What the motors were told or, better, how fast they turned.
            let effort = [column(5), column(4), column(3)]
                .into_iter()
                .find(|signal| known(signal) > length / 2);
            if let Some(effort) = effort {
                let fine = resample(&effort, grid_hz, f64::from(AUDIO_HZ));
                references.push(Reference {
                    method: SyncMethod::Audio,
                    rate_hz: AUDIO_HZ,
                    signal: prepare(&fine, f64::from(AUDIO_HZ), 0.1, DETREND_S),
                });
            }
        }
        if references.is_empty() {
            return Err(StoreError::Invalid(match method {
                Some(SyncMethod::Audio) if !video.has_audio => "this video has no sound".into(),
                Some(SyncMethod::Audio) => {
                    "this flight's log has no motor outputs or throttle".into()
                }
                _ => "this flight's log has no attitude to compare the picture with".into(),
            }));
        }
        // A camera clock that put the video inside the flight is right to within minutes.
        let window_s = (video.sync_method == "metadata").then(|| {
            let at = (video.offset_us - t0_us) as f64 / 1e6;
            (at - CLOCK_WINDOW_S, at + CLOCK_WINDOW_S)
        });
        Ok(SyncPlan {
            file_id: file_id.to_string(),
            video: PathBuf::from(&video.proxy_path),
            duration_s: video.duration_s,
            t0_us,
            references,
            window_s,
        })
    }

    /// Records a place found for a video. The video is then held there, like one placed by
    /// hand, and videos that follow it move along.
    pub fn commit_sync(&self, found: &SyncFound) -> Result<VideoRow> {
        self.place_video(
            &found.file_id,
            found.offset_us,
            found.method.name(),
            Some(found.confidence),
        )
    }

    /// Plans, finds and, when the result is confident enough or `always`, records in one call.
    /// For the command line and tests. Returns what was found and whether it was recorded.
    pub fn sync_video(
        &self,
        file_id: &str,
        method: Option<SyncMethod>,
        always: bool,
        tools: &Tools,
        progress: &mut dyn FnMut(f64),
        cancel: &CancelToken,
    ) -> Result<(SyncFound, bool)> {
        let plan = self.plan_sync(file_id, method)?;
        let found = find_sync(&plan, tools, progress, cancel)?;
        let record = always || found.confidence >= SYNC_CONFIDENT;
        if record {
            self.commit_sync(&found)?;
        }
        Ok((found, record))
    }
}
