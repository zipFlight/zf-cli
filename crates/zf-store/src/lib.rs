// SPDX-License-Identifier: AGPL-3.0-or-later
//! The ZipFlight library: a plain folder with one DuckDB catalog, per-flight Parquet telemetry
//! and the original files. See docs/LLD.md sections 2 to 4 and 7.

pub mod catalog;
pub mod error;
mod import;
pub mod parquet_sink;
pub mod schema;
pub mod summary;

use std::path::{Path, PathBuf};

pub use catalog::{Catalog, FlightRow};
pub use error::{Result, StoreError};
pub use import::{ImportOptions, ImportOutcome};
pub use zf_model as model;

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
        Ok(Library {
            root: root.to_path_buf(),
            catalog,
        })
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

/// Calendar year of a Unix timestamp in seconds (proleptic Gregorian, UTC).
pub(crate) fn year_of_unix(seconds: i64) -> i64 {
    // Days-to-civil conversion after Howard Hinnant's algorithm.
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(month <= 2)
}

#[cfg(test)]
mod tests {
    use super::year_of_unix;

    #[test]
    fn year_from_unix_time() {
        assert_eq!(year_of_unix(0), 1970);
        assert_eq!(year_of_unix(1_764_235_982), 2025); // 2025-11-27
        assert_eq!(year_of_unix(1_735_689_599), 2024); // 2024-12-31 23:59:59
        assert_eq!(year_of_unix(1_735_689_600), 2025); // 2025-01-01 00:00:00
        assert_eq!(year_of_unix(951_782_400), 2000); // 2000-02-29
    }
}
