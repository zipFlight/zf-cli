// SPDX-License-Identifier: AGPL-3.0-or-later
//! The ZipFlight library: a plain folder with one DuckDB catalog, per-flight Parquet telemetry
//! and the original files. See docs/LLD.md sections 2 to 4 and 7.

pub mod analysis;
pub mod canonical;
pub mod catalog;
pub mod dates;
pub mod error;
pub mod export;
mod import;
pub mod mcap;
mod mcap_file;
pub mod parquet_sink;
pub mod query;
pub mod schema;
pub mod series;
pub mod summary;
pub mod sync;
pub mod vehicles;
pub mod video;

use std::path::{Path, PathBuf};

pub use catalog::Catalog;
pub use catalog::param_text;
pub use dates::{StartSource, parse_user_date};
pub use error::{Result, StoreError};
pub use export::{ExportOptions, ExportPlan, Exported, run_export, run_export_all};
pub use import::{ImportOptions, ImportOutcome};
pub use mcap::{McapDone, McapOptions, McapPlan, run_mcap};
pub use query::{
    EventRow, FlightDetail, FlightFilter, FlightPatch, FlightRow, FlightSort, LibraryInfo,
    Overview, SortKey, TagRow, VehicleRow,
};
pub use series::{SeriesData, SeriesInfo, SeriesRequest};
pub use sync::{SYNC_CONFIDENT, SyncFound, SyncMethod, SyncPlan, find_sync};
pub use vehicles::{ConfigRow, ParamDiff, ParamRow, VehicleDetail, VehiclePatch};
pub use video::{MAX_DRIFT_PPM, PreparedVideo, VideoPlan, VideoRow, prepare_video};
pub use zf_media::Tools as MediaTools;
pub use zf_model as model;
pub use zf_render::{Layout, Units};

const CATALOG_FILE: &str = "catalog.duckdb";
const LIBRARY_FILE: &str = "library.json";
const FLIGHTS_DIR: &str = "flights";
const STAGING_DIR: &str = "staging";

/// An open library folder.
pub struct Library {
    root: PathBuf,
    catalog: Catalog,
}

impl Library {
    /// Opens the library at `root`, creating the folder, marker file and catalog when missing.
    pub fn open(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root.join(FLIGHTS_DIR))?;
        let marker = root.join(LIBRARY_FILE);
        if !marker.exists() {
            let info = serde_json::json!({
                "format": "zipflight-library",
                "schema_version": schema::SCHEMA_VERSION,
                "created_by": concat!("zipflight ", env!("CARGO_PKG_VERSION")),
            });
            std::fs::write(
                &marker,
                serde_json::to_string_pretty(&info).expect("json") + "\n",
            )?;
        }
        // Imports that did not finish leave their work here; it is safe to discard.
        let staging = root.join(STAGING_DIR);
        if staging.exists() {
            std::fs::remove_dir_all(&staging)?;
        }
        let catalog = Catalog::open(&root.join(CATALOG_FILE))?;
        let library = Library {
            root: root.to_path_buf(),
            catalog,
        };
        library.backfill_alt_previews()?;
        library.drop_impossible_placements()?;
        library.lay_out_all_videos()?;
        Ok(library)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// All flights, newest first.
    pub fn flights(&self) -> Result<Vec<FlightRow>> {
        self.catalog.list_flights()
    }

    /// Removes a flight: its catalog rows and its folder, including the copy of the log kept
    /// there. Returns false when the library has no such flight.
    pub fn remove_flight(&mut self, flight_id: &str) -> Result<bool> {
        let Some(dir) = self.catalog.delete_flight(flight_id)? else {
            return Ok(false);
        };
        let path = self.root.join(dir);
        if path.exists() {
            std::fs::remove_dir_all(path)?;
        }
        Ok(true)
    }

    /// Checks the library against its catalog and returns a description of every problem:
    /// missing telemetry files, row counts that differ, and (with `hashes`) stored originals
    /// whose content no longer matches the hash recorded at import.
    pub fn verify(&self, hashes: bool) -> Result<Vec<String>> {
        let mut problems = Vec::new();
        for file in self.catalog.series_files()? {
            let catalog::SeriesFile {
                flight_id,
                dir,
                msg_type,
                rel_path,
                row_count: expected,
            } = file;
            let path = self.root.join(&dir).join(&rel_path);
            if !path.exists() {
                problems.push(format!(
                    "{flight_id}: {msg_type}: missing file {}",
                    path.display()
                ));
                continue;
            }
            match self.catalog.parquet_rows(&path) {
                Ok(rows) if rows == expected => {}
                Ok(rows) => problems.push(format!(
                    "{flight_id}: {msg_type}: {rows} rows in file, catalog says {expected}"
                )),
                Err(err) => problems.push(format!("{flight_id}: {msg_type}: unreadable: {err}")),
            }
        }
        for (flight_id, dir, file_id, rel_path) in self.catalog.stored_files()? {
            let path = self.root.join(&dir).join(&rel_path);
            if !path.exists() {
                problems.push(format!("{flight_id}: missing original {}", path.display()));
            } else if hashes {
                let actual = blake3::hash(&std::fs::read(&path)?).to_hex().to_string();
                if actual != file_id {
                    problems.push(format!("{flight_id}: original changed: {}", path.display()));
                }
            }
        }
        Ok(problems)
    }
}
