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
    /// How `offset_us` was found: `none` (not set; the video is taken to start with the log),
    /// `metadata` (from the camera's clock and the flight's GPS time) or `manual`.
    pub sync_method: String,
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
    /// Flight start in Unix microseconds minus log time, when the flight has GPS time.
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
            "SELECT utc_offset_us, first_t_us, last_t_us FROM flights WHERE flight_id = ?",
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

        // The camera's clock against the flight's GPS time gives a first placement. Camera
        // clocks are often off by seconds, so it is a starting point, not a result. And when
        // it puts the video wholly outside the flight (a clock that was never set, a video of
        // another day), it is no placement at all: the video then starts with the log.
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
                    created_utc, offset_us, drift_ppm, sync_method, proxy_path, thumb_path)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, make_timestamp(CAST(? AS BIGINT)), ?, 0, ?, ?, ?)",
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
                    thumb_rel
                ],
            )?;
            Ok(())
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
                    v.thumb_path, x.linked
             FROM videos v JOIN files x USING (file_id) JOIN flights f ON f.flight_id = v.flight_id
             WHERE {condition} ORDER BY v.offset_us, x.orig_name"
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
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// The videos of a flight, in the order they start.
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

    /// Places a video on its flight's timeline by hand: `offset_us` is the log time at which
    /// the video starts.
    pub fn set_video_offset(&self, file_id: &str, offset_us: i64) -> Result<VideoRow> {
        let changed = self.catalog().connection().execute(
            "UPDATE videos SET offset_us = ?, sync_method = 'manual' WHERE file_id = ?",
            params![offset_us, file_id],
        )?;
        match (changed, self.video(file_id)?) {
            (1.., Some(video)) => Ok(video),
            _ => Err(StoreError::Invalid(
                "this video is no longer in the library".into(),
            )),
        }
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
