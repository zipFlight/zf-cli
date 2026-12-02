// SPDX-License-Identifier: AGPL-3.0-or-later
//! Videos attached to flights.
//!
//! Attaching has a slow part and a quick part. The slow part (hashing, probing, encoding the
//! playback copy) needs no catalog and runs on a plan, so an app can keep the library usable
//! meanwhile. The quick part moves the finished files into the flight's folder and records
//! them.
//!
//! Where a video sits on the flight's timeline is its `offset_us`: the log time (`t_us`) at
//! which the video starts. The log time shown at a moment of playback is
//! `offset_us + position * (1 + drift_ppm / 1e6)`.
//!
//! A flight's videos have an order (`seq`), and `sync_method` says what holds a video in place:
//!
//! - `metadata`: the camera's clock, when it puts the video inside the flight;
//! - `manual`: the user;
//! - `none`: nothing, so it starts where the video before it ends (the first at the start of
//!   the log). Videos that carry no usable time therefore play one after another in the order
//!   they were attached;
//! - `before`: nothing either, but it ends where the video after it starts. A video gets this
//!   when it is moved in front of one that is held in place.
//!
//! The first two are fixed; the others are laid out again whenever anything changes
//! ([`lay_out`]), and the result is stored in `offset_us` so that readers need not know.

use std::path::{Path, PathBuf};

use duckdb::params;
use serde::Serialize;
use zf_media::{CancelToken, MediaError, Tools, VideoInfo};

use crate::Library;
use crate::dates::parse_rfc3339_utc;
use crate::error::{Result, StoreError};

/// A video as the catalog knows it.
#[derive(Debug, Clone, Serialize)]
pub struct VideoRow {
    pub file_id: String,
    pub flight_id: String,
    pub name: Option<String>,
    pub duration_s: f64,
    pub width: i32,
    pub height: i32,
    pub fps: f64,
    pub codec: Option<String>,
    pub has_audio: bool,
    /// Log time at which the video starts, microseconds.
    pub offset_us: i64,
    pub drift_ppm: f64,
    /// What holds the video at `offset_us`: `metadata` (the camera's clock), `manual` (the
    /// user), or nothing: `none` (it follows the video before it) or `before` (it ends where
    /// the video after it starts). `audio` and `motion` are places found by comparing the
    /// video with the log; they hold the video like `manual` does.
    pub sync_method: String,
    /// How sure a found place is, 0 to 1; only with `audio` and `motion`.
    pub sync_conf: Option<f64>,
    /// The playback copy and the thumbnail, as absolute paths.
    pub proxy_path: String,
    pub thumb_path: Option<String>,
    /// False when the original was left where it was and only its path recorded.
    pub original_in_library: bool,
}

/// What is needed to prepare a video for a flight. Made by [`Library::plan_video`].
#[derive(Debug, Clone)]
pub struct VideoPlan {
    pub flight_id: String,
    pub source: PathBuf,
    pub link: bool,
    /// Height the playback copy is scaled down to; `0` keeps the video's size.
    pub max_height: u32,
    staging: PathBuf,
    /// Unix microseconds minus log time, when the flight's time of day is known: from GPS, or
    /// from a start time given by the user.
    utc_offset_us: Option<i64>,
    first_t_us: i64,
    last_t_us: i64,
}

/// A video whose files are ready in the staging area. Made by [`prepare_video`].
#[derive(Debug)]
pub struct PreparedVideo {
    plan: VideoPlan,
    file_id: String,
    bytes: u64,
    info: VideoInfo,
    /// Length of the playback copy, which is the length replay uses.
    proxy_duration_s: f64,
    has_thumb: bool,
}

/// The most a video's clock is taken to run fast or slow against the log's.
pub const MAX_DRIFT_PPM: f64 = 20_000.0;

/// One video as the layout sees it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Slot {
    pub method: String,
    pub offset_us: i64,
    pub duration_us: i64,
}

impl Slot {
    /// Held in place by a clock or by the user.
    fn fixed(&self) -> bool {
        !matches!(self.method.as_str(), "none" | "before")
    }
}

/// Where each video of a flight starts, given their order. Fixed videos stay; the others are
/// glued to a neighbour as their method says.
pub(crate) fn lay_out(first_t_us: i64, slots: &[Slot]) -> Vec<i64> {
    let mut starts: Vec<i64> = Vec::with_capacity(slots.len());
    for (i, slot) in slots.iter().enumerate() {
        let after_previous = match i.checked_sub(1) {
            Some(p) => starts[p] + slots[p].duration_us,
            None => first_t_us,
        };
        let start = if slot.fixed() {
            slot.offset_us
        } else if slot.method == "before" {
            // Only a fixed video can be leaned on, and not into the time before the log.
            match slots.get(i + 1) {
                Some(next) if next.fixed() && next.offset_us - slot.duration_us >= first_t_us => {
                    next.offset_us - slot.duration_us
                }
                _ => after_previous,
            }
        } else {
            after_previous
        };
        starts.push(start);
    }
    starts
}

impl From<MediaError> for StoreError {
    fn from(err: MediaError) -> Self {
        StoreError::Media(err)
    }
}

/// BLAKE3 of a file, read in pieces: videos can be larger than memory.
fn hash_file(path: &Path, cancel: &CancelToken) -> Result<(String, u64)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(MediaError::Cancelled.into());
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        total += n as u64;
    }
    Ok((hasher.finalize().to_hex().to_string(), total))
}

/// The slow part of attaching a video: makes the playback copy and thumbnail in the staging
/// area. `progress` gets the fraction done, 0 to 1. Touches no catalog.
pub fn prepare_video(
    plan: VideoPlan,
    tools: &Tools,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<PreparedVideo> {
    let mut work = || -> Result<PreparedVideo> {
        let (file_id, bytes) = hash_file(&plan.source, cancel)?;
        let info = zf_media::probe(tools, &plan.source)?;
        std::fs::create_dir_all(&plan.staging)?;
        let proxy = plan.staging.join("proxy.mp4");
        zf_media::make_proxy(
            tools,
            &plan.source,
            &proxy,
            info.duration_s,
            plan.max_height,
            progress,
            cancel,
        )?;
        // The copy counts its frames and states its true length, which camera files often
        // do not; what replay needs to know is taken from it.
        let copy = zf_media::probe(tools, &proxy)?;
        let (proxy_duration_s, fps) = (copy.duration_s, copy.fps);
        let info = VideoInfo { fps, ..info };
        // A frame a little way in: the very first is often black or the bench.
        let at = (proxy_duration_s * 0.1).min(5.0);
        let has_thumb =
            zf_media::make_thumbnail(tools, &proxy, &plan.staging.join("thumb.jpg"), at).is_ok();
        if !plan.link {
            std::fs::copy(&plan.source, plan.staging.join("original"))?;
        }
        Ok(PreparedVideo {
            plan: plan.clone(),
            file_id,
            bytes,
            info,
            proxy_duration_s,
            has_thumb,
        })
    };
    let result = work();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&plan.staging);
    }
    result
}

impl Library {
    /// Checks that a video can be attached to a flight and says where to prepare it.
    pub fn plan_video(&self, flight_id: &str, source: &Path, link: bool) -> Result<VideoPlan> {
        if !source.is_file() {
            return Err(StoreError::Invalid(format!(
                "{} is not a file",
                source.display()
            )));
        }
        let conn = self.catalog().connection();
        let mut stmt = conn.prepare(
            "SELECT COALESCE(utc_offset_us, CASE WHEN start_source = 'user' THEN epoch_us(start_utc) - first_t_us END),
                    first_t_us, last_t_us
             FROM flights WHERE flight_id = ?",
        )?;
        let mut rows = stmt.query(params![flight_id])?;
        let Some(row) = rows.next()? else {
            return Err(StoreError::Invalid(format!("no flight {flight_id}")));
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(VideoPlan {
            flight_id: flight_id.to_string(),
            source: source.to_path_buf(),
            link,
            staging: self
                .root()
                .join(crate::STAGING_DIR)
                .join(format!("video-{}-{n}", std::process::id())),
            max_height: zf_media::PROXY_DEFAULT_HEIGHT,
            utc_offset_us: row.get(0)?,
            first_t_us: row.get(1)?,
            last_t_us: row.get(2)?,
        })
    }

    /// The quick part: moves a prepared video into its flight's folder and records it.
    /// Attaching a file a second time changes nothing and returns the existing video.
    pub fn commit_video(&mut self, video: PreparedVideo) -> Result<VideoRow> {
        let staging = video.plan.staging.clone();
        let result = self.commit_video_inner(video);
        let _ = std::fs::remove_dir_all(staging);
        result
    }

    fn commit_video_inner(&mut self, video: PreparedVideo) -> Result<VideoRow> {
        let PreparedVideo {
            plan,
            file_id,
            bytes,
            info,
            proxy_duration_s,
            has_thumb,
        } = video;
        let conn = self.catalog().connection();
        let owner: Option<String> = {
            let mut stmt = conn.prepare("SELECT flight_id FROM files WHERE file_id = ?")?;
            let mut rows = stmt.query(params![file_id])?;
            match rows.next()? {
                Some(row) => Some(row.get(0)?),
                None => None,
            }
        };
        match owner {
            Some(flight) if flight == plan.flight_id => {
                return self.video(&file_id)?.ok_or_else(|| {
                    StoreError::Invalid(
                        "this file is already part of the flight, but not as a video".into(),
                    )
                });
            }
            Some(flight) => {
                return Err(StoreError::Invalid(format!(
                    "this video is already attached to flight {flight}"
                )));
            }
            None => {}
        }
        let dir: String = conn.query_row(
            "SELECT dir FROM flights WHERE flight_id = ?",
            params![plan.flight_id],
            |r| r.get(0),
        )?;
        let flight_dir = self.root().join(&dir);
        let short = &file_id[..16];
        let name = plan
            .source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "video".into());

        std::fs::create_dir_all(flight_dir.join("media"))?;
        let proxy_rel = format!("media/{short}.proxy.mp4");
        std::fs::rename(plan.staging.join("proxy.mp4"), flight_dir.join(&proxy_rel))?;
        let thumb_rel = has_thumb.then(|| format!("media/{short}.thumb.jpg"));
        if let Some(rel) = &thumb_rel {
            std::fs::rename(plan.staging.join("thumb.jpg"), flight_dir.join(rel))?;
        }
        let source_rel = if plan.link {
            None
        } else {
            std::fs::create_dir_all(flight_dir.join("source"))?;
            // Two cameras can both call their file DJI_0001.MP4.
            let mut rel = format!("source/{name}");
            if flight_dir.join(&rel).exists() {
                rel = format!("source/{short}-{name}");
            }
            std::fs::rename(plan.staging.join("original"), flight_dir.join(&rel))?;
            Some(rel)
        };

        // The camera's clock against the flight's time gives a first placement. Camera clocks
        // are often off by seconds, so it is a starting point, not a result. And when it puts
        // the video wholly outside the flight (a clock that was never set, a video of another
        // day), it is no placement at all: the video then follows the ones attached before it.
        let created = info.creation_time.as_deref().and_then(parse_rfc3339_utc);
        let by_clock = match (created, plan.utc_offset_us) {
            (Some(created), Some(utc_offset)) => Some(created - utc_offset),
            _ => None,
        }
        .filter(|start| {
            let end = start + (proxy_duration_s * 1e6) as i64;
            *start <= plan.last_t_us && end >= plan.first_t_us
        });
        let (offset_us, method) = match by_clock {
            Some(start) => (start, "metadata"),
            None => (plan.first_t_us, "none"),
        };

        let conn = self.catalog().connection();
        conn.execute_batch("BEGIN")?;
        let write = || -> Result<()> {
            conn.execute(
                "INSERT INTO files (file_id, flight_id, role, rel_path, orig_path, orig_name, bytes, linked)
                 VALUES (?, ?, 'video', ?, ?, ?, ?, ?)",
                params![
                    file_id,
                    plan.flight_id,
                    source_rel,
                    plan.source.to_string_lossy(),
                    name,
                    bytes as i64,
                    plan.link
                ],
            )?;
            conn.execute(
                "INSERT INTO videos (file_id, flight_id, duration_s, width, height, fps, codec, has_audio,
                    created_utc, offset_us, drift_ppm, sync_method, proxy_path, thumb_path, seq)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, make_timestamp(CAST(? AS BIGINT)), ?, 0, ?, ?, ?,
                         (SELECT COALESCE(max(seq), -1) + 1 FROM videos WHERE flight_id = ?))",
                params![
                    file_id,
                    plan.flight_id,
                    proxy_duration_s,
                    info.width as i32,
                    info.height as i32,
                    info.fps,
                    info.codec,
                    info.has_audio,
                    created,
                    offset_us,
                    method,
                    proxy_rel,
                    thumb_rel,
                    plan.flight_id
                ],
            )?;
            self.lay_out_videos(&plan.flight_id)
        };
        if let Err(err) = write() {
            let _ = conn.execute_batch("ROLLBACK");
            let _ = std::fs::remove_file(flight_dir.join(&proxy_rel));
            if let Some(rel) = &thumb_rel {
                let _ = std::fs::remove_file(flight_dir.join(rel));
            }
            if let Some(rel) = &source_rel {
                let _ = std::fs::remove_file(flight_dir.join(rel));
            }
            return Err(err);
        }
        conn.execute_batch("COMMIT")?;
        self.video(&file_id)?
            .ok_or_else(|| StoreError::Invalid("the video was not recorded".into()))
    }

    /// Plans, prepares and commits in one call. For the command line and tests; an app runs
    /// the three steps itself so that the library is not held during the encode.
    pub fn attach_video(
        &mut self,
        flight_id: &str,
        source: &Path,
        link: bool,
        tools: &Tools,
        progress: &mut dyn FnMut(f64),
        cancel: &CancelToken,
    ) -> Result<VideoRow> {
        let plan = self.plan_video(flight_id, source, link)?;
        let prepared = prepare_video(plan, tools, progress, cancel)?;
        self.commit_video(prepared)
    }

    fn video_rows(&self, condition: &str, key: &str) -> Result<Vec<VideoRow>> {
        let sql = format!(
            "SELECT v.file_id, v.flight_id, x.orig_name, v.duration_s, v.width, v.height, v.fps, v.codec,
                    v.has_audio, v.offset_us, v.drift_ppm, v.sync_method, f.dir, v.proxy_path,
                    v.thumb_path, x.linked, v.sync_conf
             FROM videos v JOIN files x USING (file_id) JOIN flights f ON f.flight_id = v.flight_id
             WHERE {condition} ORDER BY v.seq NULLS LAST, v.offset_us, v.file_id"
        );
        let root = self.root().to_path_buf();
        let mut stmt = self.catalog().connection().prepare(&sql)?;
        let rows = stmt.query_map(params![key], |r| {
            let dir: String = r.get(12)?;
            let absolute = |rel: String| root.join(&dir).join(rel).to_string_lossy().into_owned();
            Ok(VideoRow {
                file_id: r.get(0)?,
                flight_id: r.get(1)?,
                name: r.get(2)?,
                duration_s: r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                width: r.get::<_, Option<i32>>(4)?.unwrap_or(0),
                height: r.get::<_, Option<i32>>(5)?.unwrap_or(0),
                fps: r.get::<_, Option<f64>>(6)?.unwrap_or(0.0),
                codec: r.get(7)?,
                has_audio: r.get::<_, Option<bool>>(8)?.unwrap_or(false),
                offset_us: r.get(9)?,
                drift_ppm: r.get::<_, Option<f64>>(10)?.unwrap_or(0.0),
                sync_method: r
                    .get::<_, Option<String>>(11)?
                    .unwrap_or_else(|| "none".into()),
                proxy_path: absolute(r.get(13)?),
                thumb_path: r.get::<_, Option<String>>(14)?.map(absolute),
                original_in_library: !r.get::<_, bool>(15)?,
                sync_conf: r.get(16)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// The videos of a flight, in their order.
    pub fn videos(&self, flight_id: &str) -> Result<Vec<VideoRow>> {
        self.video_rows("v.flight_id = ?", flight_id)
    }

    pub fn video(&self, file_id: &str) -> Result<Option<VideoRow>> {
        Ok(self
            .video_rows("v.file_id = ?", file_id)?
            .into_iter()
            .next())
    }

    /// Undoes placements from a camera's clock that put a video wholly outside its flight.
    /// Earlier builds accepted those; a video of another day then sat days off the timeline.
    pub(crate) fn drop_impossible_placements(&self) -> Result<()> {
        self.catalog().connection().execute(
            "UPDATE videos SET offset_us = f.first_t_us, sync_method = 'none'
             FROM flights f
             WHERE f.flight_id = videos.flight_id AND videos.sync_method = 'metadata'
               AND (videos.offset_us > f.last_t_us
                    OR videos.offset_us + CAST(videos.duration_s * 1e6 AS BIGINT) < f.first_t_us)",
            [],
        )?;
        Ok(())
    }

    /// Gives the videos of a flight their positions and lays out the ones that are not fixed.
    fn lay_out_videos(&self, flight_id: &str) -> Result<()> {
        let conn = self.catalog().connection();
        let first_t_us: i64 = conn.query_row(
            "SELECT first_t_us FROM flights WHERE flight_id = ?",
            params![flight_id],
            |r| r.get(0),
        )?;
        let mut stmt = conn.prepare(
            "SELECT file_id, sync_method, offset_us,
                    CAST(COALESCE(duration_s, 0) * (1e6 + COALESCE(drift_ppm, 0)) AS BIGINT)
             FROM videos WHERE flight_id = ? ORDER BY seq NULLS LAST, offset_us, file_id",
        )?;
        let rows = stmt
            .query_map(params![flight_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Slot {
                        method: r.get(1)?,
                        offset_us: r.get(2)?,
                        duration_us: r.get(3)?,
                    },
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let slots: Vec<Slot> = rows.iter().map(|(_, slot)| slot.clone()).collect();
        let starts = lay_out(first_t_us, &slots);
        for (seq, ((file_id, _), start)) in rows.iter().zip(starts).enumerate() {
            conn.execute(
                "UPDATE videos SET seq = ?, offset_us = ? WHERE file_id = ?",
                params![seq as i32, start, file_id],
            )?;
        }
        Ok(())
    }

    /// Lays out the videos of every flight. Run when a library is opened: libraries from
    /// before videos had an order get one here.
    pub(crate) fn lay_out_all_videos(&self) -> Result<()> {
        let flights: Vec<String> = {
            let mut stmt = self
                .catalog()
                .connection()
                .prepare("SELECT DISTINCT flight_id FROM videos")?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        for flight_id in flights {
            self.lay_out_videos(&flight_id)?;
        }
        Ok(())
    }

    fn flight_of_video(&self, file_id: &str) -> Result<String> {
        let mut stmt = self
            .catalog()
            .connection()
            .prepare("SELECT flight_id FROM videos WHERE file_id = ?")?;
        let mut rows = stmt.query(params![file_id])?;
        match rows.next()? {
            Some(row) => Ok(row.get(0)?),
            None => Err(StoreError::Invalid(
                "this video is no longer in the library".into(),
            )),
        }
    }

    /// Places a video on its flight's timeline by hand: `offset_us` is the log time at which
    /// the video starts. Videos that follow it move along.
    pub fn set_video_offset(&self, file_id: &str, offset_us: i64) -> Result<VideoRow> {
        self.place_video(file_id, offset_us, "manual", None)
    }

    /// Places a video by hand and says how its clock runs against the log's: a second of
    /// video lasts `1 + drift_ppm / 1e6` seconds of flight. This is what two moments tied
    /// to the log give (a two-point lock). Drifts beyond two percent are refused: no camera
    /// is that far out, so the two moments must be wrong.
    pub fn set_video_sync(
        &self,
        file_id: &str,
        offset_us: i64,
        drift_ppm: f64,
    ) -> Result<VideoRow> {
        if !drift_ppm.is_finite() || drift_ppm.abs() > MAX_DRIFT_PPM {
            return Err(StoreError::Invalid(format!(
                "a video clock cannot be {:.1}% off; check the two moments",
                drift_ppm / 1e4
            )));
        }
        self.catalog().connection().execute(
            "UPDATE videos SET drift_ppm = ? WHERE file_id = ?",
            params![drift_ppm, file_id],
        )?;
        self.place_video(file_id, offset_us, "manual", None)
    }

    /// Holds a video at `offset_us`, recording what put it there.
    pub(crate) fn place_video(
        &self,
        file_id: &str,
        offset_us: i64,
        method: &str,
        confidence: Option<f64>,
    ) -> Result<VideoRow> {
        let flight_id = self.flight_of_video(file_id)?;
        self.catalog().connection().execute(
            "UPDATE videos SET offset_us = ?, sync_method = ?, sync_conf = ? WHERE file_id = ?",
            params![offset_us, method, confidence, file_id],
        )?;
        self.lay_out_videos(&flight_id)?;
        self.video(file_id)?
            .ok_or_else(|| StoreError::Invalid("this video is no longer in the library".into()))
    }

    /// Takes back a placement, in two steps. The first returns the video to where it would be
    /// without the user: at the camera's time when that lies in the flight, else right after
    /// the video before it. The second, from there, puts it at the start of the flight.
    /// Returns the flight's videos, since others may have moved along.
    pub fn reset_video(&self, file_id: &str) -> Result<Vec<VideoRow>> {
        let flight_id = self.flight_of_video(file_id)?;
        let conn = self.catalog().connection();
        let (method, offset_us, by_clock, first_t_us): (String, i64, Option<i64>, i64) = conn
            .query_row(
                "SELECT v.sync_method, v.offset_us,
                        CASE WHEN c.start <= f.last_t_us
                              AND c.start + CAST(COALESCE(v.duration_s, 0) * 1e6 AS BIGINT) >= f.first_t_us
                             THEN c.start END,
                        f.first_t_us
                 FROM videos v JOIN flights f USING (flight_id),
                      LATERAL (SELECT epoch_us(v.created_utc) - COALESCE(f.utc_offset_us,
                          CASE WHEN f.start_source = 'user' THEN epoch_us(f.start_utc) - f.first_t_us END) AS start) c
                 WHERE v.file_id = ?",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        let at_home = match by_clock {
            Some(start) => method == "metadata" && offset_us == start,
            None => method == "none",
        };
        if !at_home {
            match by_clock {
                Some(start) => conn.execute(
                    "UPDATE videos SET offset_us = ?, sync_method = 'metadata', sync_conf = NULL, drift_ppm = 0 WHERE file_id = ?",
                    params![start, file_id],
                )?,
                None => conn.execute(
                    "UPDATE videos SET sync_method = 'none', sync_conf = NULL, drift_ppm = 0 WHERE file_id = ?",
                    params![file_id],
                )?,
            };
        } else if offset_us != first_t_us {
            conn.execute(
                "UPDATE videos SET offset_us = ?, sync_method = 'manual', sync_conf = NULL, drift_ppm = 0 WHERE file_id = ?",
                params![first_t_us, file_id],
            )?;
        }
        self.lay_out_videos(&flight_id)?;
        self.videos(&flight_id)
    }

    /// Moves a video one or more places earlier (`by` below zero) or later in the flight's
    /// order. It lets go of where it was placed and is glued to its new neighbours: its end to
    /// the start of the next video when that one is fixed, else its start to the end of the
    /// one before. Fixed videos stay where they are. Returns the flight's videos.
    pub fn move_video(&self, file_id: &str, by: i32) -> Result<Vec<VideoRow>> {
        let flight_id = self.flight_of_video(file_id)?;
        self.lay_out_videos(&flight_id)?;
        let mut order = self.videos(&flight_id)?;
        let from = order.iter().position(|v| v.file_id == file_id).unwrap_or(0);
        let to = (from as i64 + by as i64).clamp(0, order.len() as i64 - 1) as usize;
        if to == from {
            return Ok(order);
        }
        let moved = order.remove(from);
        let first_t_us: i64 = self.catalog().connection().query_row(
            "SELECT first_t_us FROM flights WHERE flight_id = ?",
            params![flight_id],
            |r| r.get(0),
        )?;
        let length_us = (moved.duration_s * 1e6) as i64;
        let method = match order.get(to) {
            Some(next)
                if !matches!(next.sync_method.as_str(), "none" | "before")
                    && next.offset_us - length_us >= first_t_us =>
            {
                "before"
            }
            _ => "none",
        };
        order.insert(to, moved);
        let conn = self.catalog().connection();
        for (seq, video) in order.iter().enumerate() {
            conn.execute(
                "UPDATE videos SET seq = ? WHERE file_id = ?",
                params![seq as i32, video.file_id],
            )?;
        }
        conn.execute(
            "UPDATE videos SET sync_method = ?, sync_conf = NULL WHERE file_id = ?",
            params![method, file_id],
        )?;
        self.lay_out_videos(&flight_id)?;
        self.videos(&flight_id)
    }

    /// Detaches a video: its catalog rows, its playback copy and thumbnail, and the library's
    /// copy of the original. A linked original stays where it is. False when there is none.
    pub fn remove_video(&mut self, file_id: &str) -> Result<bool> {
        let Some(video) = self.video(file_id)? else {
            return Ok(false);
        };
        let conn = self.catalog().connection();
        let (dir, source_rel): (String, Option<String>) = conn.query_row(
            "SELECT f.dir, x.rel_path FROM files x JOIN flights f USING (flight_id) WHERE x.file_id = ?",
            params![file_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        conn.execute_batch("BEGIN")?;
        let delete = conn
            .execute("DELETE FROM videos WHERE file_id = ?", params![file_id])
            .and_then(|_| conn.execute("DELETE FROM files WHERE file_id = ?", params![file_id]));
        if let Err(err) = delete {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(err.into());
        }
        conn.execute_batch("COMMIT")?;
        self.lay_out_videos(&video.flight_id)?;
        let _ = std::fs::remove_file(&video.proxy_path);
        if let Some(thumb) = &video.thumb_path {
            let _ = std::fs::remove_file(thumb);
        }
        if let Some(rel) = source_rel {
            let _ = std::fs::remove_file(self.root().join(dir).join(rel));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::{Slot, lay_out};

    fn slot(method: &str, offset_s: i64, length_s: i64) -> Slot {
        Slot {
            method: method.into(),
            offset_us: offset_s * 1_000_000,
            duration_us: length_s * 1_000_000,
        }
    }

    fn seconds(first: i64, slots: &[Slot]) -> Vec<i64> {
        lay_out(first * 1_000_000, slots)
            .into_iter()
            .map(|us| us / 1_000_000)
            .collect()
    }

    #[test]
    fn unplaced_videos_follow_each_other() {
        // Whatever was stored for them, they start with the log and play one after another.
        let slots = [
            slot("none", 99, 30),
            slot("none", 0, 20),
            slot("none", 5, 10),
        ];
        assert_eq!(seconds(100, &slots), [100, 130, 150]);
    }

    #[test]
    fn fixed_videos_stay_and_others_glue_to_them() {
        let slots = [
            slot("none", 0, 30),
            slot("manual", 200, 20),
            slot("none", 0, 10),
            slot("metadata", 400, 5),
            slot("none", 0, 10),
        ];
        assert_eq!(seconds(0, &slots), [0, 200, 220, 400, 405]);
    }

    #[test]
    fn a_video_can_lean_on_the_fixed_one_after_it() {
        let slots = [
            slot("none", 0, 30),
            slot("before", 0, 20),
            slot("manual", 200, 10),
        ];
        assert_eq!(seconds(0, &slots), [0, 180, 200]);
        // Not when that would start before the log, and not on a video that is itself loose.
        let early = [slot("before", 0, 20), slot("manual", 10, 10)];
        assert_eq!(seconds(0, &early), [0, 10]);
        let loose = [
            slot("none", 0, 30),
            slot("before", 0, 20),
            slot("none", 0, 10),
        ];
        assert_eq!(seconds(0, &loose), [0, 30, 50]);
    }
}
