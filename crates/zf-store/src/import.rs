// SPDX-License-Identifier: AGPL-3.0-or-later
//! Importing a flight log into a library.
//!
//! Everything is written to a staging directory first and moved into place only after the log
//! has parsed completely, so a failed import leaves no half-written flight behind.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use arrow::array::{ArrayRef, Float64Array, Int64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use zf_ingest::{CancelToken, MessageSink};
use zf_model::{Event, FieldType, LogKind, MsgSchema, TimeUs, Value};

use crate::catalog::{NewFlight, param_text, sql_ident, sql_string};
use crate::dates::{StartSource, date_from_path, year_of_unix};
use crate::error::{Result, StoreError};
use crate::parquet_sink::{ParquetSink, SeriesInfo, TIME_COLUMN};
use crate::query::FlightPatch;
use crate::summary::{FlightStats, SummarySink};
use crate::{FLIGHTS_DIR, Library, STAGING_DIR, canonical};

/// Message types logged faster than this get a min/max level (decision 0004).
const LEVEL_MIN_RATE_HZ: f64 = 200.0;
/// ... if they are also long enough for the level to be worth having.
const LEVEL_MIN_ROWS: u64 = 10_000;
/// Width of one level bucket in microseconds (50 Hz).
const LEVEL_BUCKET_US: i64 = 20_000;

#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Leave the original file where it is and only record its path.
    pub link: bool,
    /// Flight date as Unix microseconds, for logs that carry no GPS time. Without it the
    /// importer looks for a date in the file's path.
    pub date_unix_us: Option<i64>,
    /// Import again a log that is already in the library, replacing what was stored for it.
    /// Use after an upgrade that adds derived files. Title, notes, place, rating and tags are kept.
    pub replace: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ImportOutcome {
    pub flight_id: String,
    /// True when this exact file was imported before; no files were written.
    pub already_imported: bool,
    /// Where the flight's date came from; `None` when it has none.
    pub start_source: Option<&'static str>,
    /// True when a flight already in the library got its date from this import.
    pub date_updated: bool,
    pub messages: u64,
    pub skipped_bytes: u64,
    pub seconds: f64,
}

impl Library {
    /// Imports one flight log. Importing the same file twice is a no-op.
    pub fn import_log(
        &mut self,
        path: &Path,
        options: &ImportOptions,
        cancel: &CancelToken,
    ) -> Result<ImportOutcome> {
        let started = Instant::now();
        let data = std::fs::read(path)?;
        let source_bytes = data.len() as u64;
        let file_id = blake3::hash(&data).to_hex().to_string();
        let known = self.catalog.flight_of_file(&file_id)?;
        if options.replace
            && let Some(flight_id) = &known
        {
            // Keep a date the flight was given by hand unless a new one comes with this import.
            let kept = self
                .catalog
                .flight_start(flight_id)?
                .filter(|(_, s)| s == "user");
            // What the user wrote about the flight is put back afterwards.
            let edits = self.catalog.flight_detail(flight_id)?.map(|d| FlightPatch {
                title: d.row.title,
                notes: d.notes,
                location: d.row.location,
                rating: d.row.rating,
                tags: Some(d.row.tags),
                // Only a vehicle the user chose; otherwise the log decides again.
                vehicle_id: None,
            });
            let vehicle = self.catalog.flight_vehicle_by_user(flight_id)?;
            let vehicles_before = self.catalog.vehicle_ids()?;
            let videos = self.set_videos_aside(flight_id)?;
            self.remove_flight(flight_id)?;
            let mut options = options.clone();
            options.replace = false;
            options.date_unix_us = options.date_unix_us.or(kept.map(|(us, _)| us));
            let outcome = self.import_log(path, &options, cancel);
            // The videos go back whether or not the import worked, if the flight exists.
            if let Some(videos) = videos {
                self.put_videos_back(flight_id, videos)?;
            }
            let outcome = outcome?;
            if let Some(mut edits) = edits {
                edits.vehicle_id = vehicle;
                self.catalog.update_flight(&outcome.flight_id, &edits)?;
                // The log may have brought back a vehicle the user had emptied and removed.
                self.catalog.drop_new_empty_vehicles(&vehicles_before)?;
            }
            return Ok(outcome);
        }
        if let Some(flight_id) = known {
            // The flight is there. If it has no date yet, or the user now gives one for a
            // flight dated from its path, take the date; a GPS time is never replaced.
            let existing = self.catalog.flight_start(&flight_id)?;
            let offered = match &existing {
                None => fallback_start(path, options),
                Some((_, source)) if source == StartSource::Path.as_str() => {
                    options.date_unix_us.map(|us| (us, StartSource::User))
                }
                Some(_) => None,
            };
            if let Some((unix_us, source)) = offered {
                self.catalog.set_flight_start(&flight_id, unix_us, source)?;
            }
            return Ok(ImportOutcome {
                flight_id,
                already_imported: true,
                start_source: offered.map(|(_, source)| source.as_str()),
                date_updated: offered.is_some(),
                messages: 0,
                skipped_bytes: 0,
                seconds: started.elapsed().as_secs_f64(),
            });
        }
        let kind = zf_ingest::probe_bytes(&data).ok_or_else(|| {
            zf_model::Error::UnsupportedFormat(format!(
                "{} is neither an ArduPilot .bin nor a PX4 .ulg log",
                path.display()
            ))
        })?;

        let flight_id = file_id[..16].to_string();
        let staging = self.root.join(STAGING_DIR).join(&flight_id);
        if staging.exists() {
            std::fs::remove_dir_all(&staging)?;
        }
        std::fs::create_dir_all(&staging)?;
        let result = self.import_staged(
            path,
            data,
            kind,
            &file_id,
            &flight_id,
            &staging,
            source_bytes,
            options,
            cancel,
        );
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        let (messages, skipped_bytes, start_source) = result?;
        Ok(ImportOutcome {
            flight_id,
            already_imported: false,
            start_source: start_source.map(StartSource::as_str),
            date_updated: false,
            messages,
            skipped_bytes,
            seconds: started.elapsed().as_secs_f64(),
        })
    }

    /// Before a flight is replaced: moves its videos (playback copies, thumbnails, the library's
    /// copies of the originals) out of its folder and remembers their catalog rows. Returns
    /// where they were put, or `None` when the flight has no videos.
    fn set_videos_aside(&self, flight_id: &str) -> Result<Option<PathBuf>> {
        let conn = self.catalog.connection();
        let (count, dir): (i64, String) = conn.query_row(
            "SELECT (SELECT count(*) FROM videos WHERE flight_id = f.flight_id), f.dir
             FROM flights f WHERE f.flight_id = ?",
            duckdb::params![flight_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count == 0 {
            return Ok(None);
        }
        conn.execute_batch(
            "CREATE OR REPLACE TEMP TABLE kept_videos AS SELECT * FROM videos LIMIT 0;
             CREATE OR REPLACE TEMP TABLE kept_files AS SELECT * FROM files LIMIT 0;",
        )?;
        conn.execute(
            "INSERT INTO kept_videos SELECT * FROM videos WHERE flight_id = ?",
            duckdb::params![flight_id],
        )?;
        conn.execute(
            "INSERT INTO kept_files SELECT * FROM files WHERE flight_id = ? AND role = 'video'",
            duckdb::params![flight_id],
        )?;
        let flight_dir = self.root.join(dir);
        let aside = self.root.join(format!("kept-videos-{flight_id}"));
        if aside.exists() {
            std::fs::remove_dir_all(&aside)?;
        }
        for rel in self.kept_video_paths()? {
            let from = flight_dir.join(&rel);
            if from.exists() {
                let to = aside.join(&rel);
                std::fs::create_dir_all(to.parent().expect("a file inside the folder"))?;
                std::fs::rename(from, to)?;
            }
        }
        Ok(Some(aside))
    }

    /// Paths, relative to the flight folder, of every file the kept videos consist of.
    fn kept_video_paths(&self) -> Result<Vec<String>> {
        let mut stmt = self.catalog.connection().prepare(
            "SELECT proxy_path FROM kept_videos
             UNION ALL SELECT thumb_path FROM kept_videos WHERE thumb_path IS NOT NULL
             UNION ALL SELECT rel_path FROM kept_files WHERE rel_path IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// After a flight was replaced: moves its videos back and records them again. When the
    /// flight is gone (its import failed), the files stay in the folder they were set aside in.
    fn put_videos_back(&self, flight_id: &str, aside: PathBuf) -> Result<()> {
        let conn = self.catalog.connection();
        let dir: Option<String> = {
            let mut stmt = conn.prepare("SELECT dir FROM flights WHERE flight_id = ?")?;
            let mut rows = stmt.query(duckdb::params![flight_id])?;
            match rows.next()? {
                Some(row) => Some(row.get(0)?),
                None => None,
            }
        };
        let Some(dir) = dir else {
            return Ok(());
        };
        let flight_dir = self.root.join(dir);
        for rel in self.kept_video_paths()? {
            let from = aside.join(&rel);
            if from.exists() {
                let to = flight_dir.join(&rel);
                std::fs::create_dir_all(to.parent().expect("a file inside the folder"))?;
                std::fs::rename(from, to)?;
            }
        }
        conn.execute_batch(
            "INSERT INTO files SELECT * FROM kept_files;
             INSERT INTO videos SELECT * FROM kept_videos;
             DROP TABLE kept_files; DROP TABLE kept_videos;",
        )?;
        let _ = std::fs::remove_dir_all(aside);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn import_staged(
        &mut self,
        path: &Path,
        data: Vec<u8>,
        kind: LogKind,
        file_id: &str,
        flight_id: &str,
        staging: &Path,
        source_bytes: u64,
        options: &ImportOptions,
        cancel: &CancelToken,
    ) -> Result<(u64, u64, Option<StartSource>)> {
        // Parse once, feeding the Parquet writer and the summary together.
        let telemetry = staging.join("telemetry");
        let mut parquet = ParquetSink::new(&telemetry)?;
        let mut summary = SummarySink::new();
        let log_summary = {
            let mut tee = Tee(&mut parquet, &mut summary);
            zf_ingest::open_bytes(data)?.read(&mut tee, cancel)?
        };
        let series = parquet.finish()?;
        let stats = summary.finish(&log_summary);

        write_params(&staging.join("params.param"), &stats)?;
        if !stats.track.is_empty() {
            std::fs::create_dir_all(staging.join("canonical"))?;
            write_track(&staging.join("canonical").join("track.parquet"), &stats)?;
        }
        let levels = self.write_levels(&telemetry, &series)?;
        std::fs::create_dir_all(staging.join("canonical"))?;
        canonical::write_signals(
            self.catalog.connection(),
            &telemetry,
            &staging.join("canonical").join("signals.parquet"),
            &series,
            &stats,
            kind,
        )?;

        let source_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "log".into());
        let source_rel_path = if options.link {
            None
        } else {
            std::fs::create_dir_all(staging.join("source"))?;
            std::fs::copy(path, staging.join("source").join(&source_name))?;
            Some(format!("source/{source_name}"))
        };

        // Move into place, then record it. If the catalog write fails, take the folder away
        // again so that folder and catalog never disagree.
        let start = stats
            .start_unix_us()
            .map(|us| (us, StartSource::Gps))
            .or_else(|| fallback_start(path, options));
        let year = match start {
            Some((us, _)) => year_of_unix(us / 1_000_000).to_string(),
            None => "undated".to_string(),
        };
        let rel_dir = format!("{FLIGHTS_DIR}/{year}/{flight_id}");
        let final_dir: PathBuf = self.root.join(&rel_dir);
        if final_dir.exists() {
            // Left over from an import whose catalog entry is gone.
            std::fs::remove_dir_all(&final_dir)?;
        }
        std::fs::create_dir_all(final_dir.parent().expect("flight dir has a parent"))?;
        std::fs::rename(staging, &final_dir)?;

        let title = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let orig_path = path.to_string_lossy();
        let recorded = self.catalog.insert_flight(&NewFlight {
            flight_id,
            file_id,
            title: &title,
            dir: &rel_dir,
            autopilot: kind.autopilot(),
            source_rel_path: source_rel_path.as_deref(),
            source_orig_path: &orig_path,
            source_name: &source_name,
            source_bytes,
            linked: options.link,
            messages: log_summary.messages,
            skipped_bytes: log_summary.skipped_bytes,
            stats: &stats,
            start,
            series: &series,
            levels: &levels,
        });
        if let Err(err) = recorded {
            let _ = std::fs::remove_dir_all(&final_dir);
            return Err(err);
        }
        // A thumbnail is not worth failing an import over; opening the library tries again.
        let _ = self.refresh_alt_preview(flight_id);
        Ok((
            log_summary.messages,
            log_summary.skipped_bytes,
            start.map(|(_, source)| source),
        ))
    }

    /// Writes a reduced copy (minimum and maximum per 20 ms bucket) of every high-rate message
    /// type, so that plots of a whole flight stay fast. Returns `(msg_type, relative path)`.
    fn write_levels(
        &self,
        telemetry: &Path,
        series: &[SeriesInfo],
    ) -> Result<Vec<(String, String)>> {
        let mut levels = Vec::new();
        for info in series
            .iter()
            .filter(|s| s.rate_hz() > LEVEL_MIN_RATE_HZ && s.rows >= LEVEL_MIN_ROWS)
        {
            let numeric: Vec<&str> = info
                .fields
                .iter()
                .filter(|f| {
                    !matches!(
                        f.dtype,
                        FieldType::Str | FieldType::I16Array | FieldType::Bool
                    )
                })
                .filter(|f| Some(&f.name) != info.instance_field.as_ref() && f.name != "TimeUS")
                .map(|f| f.name.as_str())
                .collect();
            if numeric.is_empty() {
                continue;
            }
            let instance = info.instance_field.as_deref().map(sql_ident);
            let mut select = Vec::new();
            if let Some(inst) = &instance {
                select.push(inst.clone());
            }
            select.push(format!(
                "CAST(floor({TIME_COLUMN} / {LEVEL_BUCKET_US}) AS BIGINT) * {LEVEL_BUCKET_US} AS {TIME_COLUMN}"
            ));
            for name in &numeric {
                let col = sql_ident(name);
                select.push(format!(
                    "min({col}) AS {}",
                    sql_ident(&format!("{name}_min"))
                ));
                select.push(format!(
                    "max({col}) AS {}",
                    sql_ident(&format!("{name}_max"))
                ));
            }
            // Group by position: the bucket expression reuses the name of the time column.
            let keys = if instance.is_some() { "1, 2" } else { "1" };
            let stem = info.file_name.trim_end_matches(".parquet");
            let level_name = format!("{stem}.l1.parquet");
            let sql = format!(
                "COPY (SELECT {} FROM read_parquet({}) GROUP BY {keys} ORDER BY {keys})
                 TO {} (FORMAT parquet, COMPRESSION zstd)",
                select.join(", "),
                sql_string(&telemetry.join(&info.file_name).to_string_lossy()),
                sql_string(&telemetry.join(&level_name).to_string_lossy()),
            );
            self.catalog.connection().execute_batch(&sql)?;
            levels.push((info.msg_type.clone(), format!("telemetry/{level_name}")));
        }
        Ok(levels)
    }
}

/// The date for a log without GPS time: the user's, else one found in the path.
fn fallback_start(path: &Path, options: &ImportOptions) -> Option<(i64, StartSource)> {
    options
        .date_unix_us
        .map(|us| (us, StartSource::User))
        .or_else(|| date_from_path(path).map(|us| (us, StartSource::Path)))
}

/// Feeds two sinks from one parse.
struct Tee<'a>(&'a mut dyn MessageSink, &'a mut dyn MessageSink);

impl MessageSink for Tee<'_> {
    fn schema(&mut self, schema: &MsgSchema) -> zf_model::Result<()> {
        self.0.schema(schema)?;
        self.1.schema(schema)
    }
    fn message(
        &mut self,
        id: u16,
        t: TimeUs,
        inst: Option<u8>,
        values: &[Value],
    ) -> zf_model::Result<()> {
        self.0.message(id, t, inst, values)?;
        self.1.message(id, t, inst, values)
    }
    fn param(&mut self, name: &str, value: f64) -> zf_model::Result<()> {
        self.0.param(name, value)?;
        self.1.param(name, value)
    }
    fn event(&mut self, event: &Event) -> zf_model::Result<()> {
        self.0.event(event)?;
        self.1.event(event)
    }
    fn info(&mut self, key: &str, value: &str) -> zf_model::Result<()> {
        self.0.info(key, value)?;
        self.1.info(key, value)
    }
}

/// Parameter snapshot in the `NAME,value` text format ground stations read.
fn write_params(path: &Path, stats: &FlightStats) -> Result<()> {
    let mut text = String::new();
    for (name, value) in &stats.params {
        text.push_str(&format!("{name},{}\n", param_text(*value)));
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// GPS track as its own small Parquet file, for maps and overlays.
fn write_track(path: &Path, stats: &FlightStats) -> Result<()> {
    let schema = Arc::new(Schema::new(vec![
        Field::new(TIME_COLUMN, DataType::Int64, false),
        Field::new("lat", DataType::Float64, false),
        Field::new("lon", DataType::Float64, false),
        Field::new("alt_m", DataType::Float64, false),
        Field::new("speed_ms", DataType::Float64, false),
    ]));
    let t = &stats.track;
    let arrays: Vec<ArrayRef> = vec![
        Arc::new(Int64Array::from_iter_values(t.iter().map(|p| p.t_us))),
        Arc::new(Float64Array::from_iter_values(t.iter().map(|p| p.lat))),
        Arc::new(Float64Array::from_iter_values(t.iter().map(|p| p.lon))),
        Arc::new(Float64Array::from_iter_values(t.iter().map(|p| p.alt_m))),
        Arc::new(Float64Array::from_iter_values(t.iter().map(|p| p.speed_ms))),
    ];
    let props = WriterProperties::builder()
        .set_compression(Compression::ZSTD(
            ZstdLevel::try_new(3).map_err(StoreError::from)?,
        ))
        .build();
    let mut writer = ArrowWriter::try_new(File::create(path)?, schema.clone(), Some(props))?;
    writer.write(&RecordBatch::try_new(schema, arrays)?)?;
    writer.close()?;
    Ok(())
}
