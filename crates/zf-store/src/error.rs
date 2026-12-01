// SPDX-License-Identifier: AGPL-3.0-or-later
//! Errors of the store crate.

/// Anything that can go wrong while importing into or reading from a library.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("catalog error: {0}")]
    Catalog(#[from] duckdb::Error),
    #[error("parquet error: {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    #[error(transparent)]
    Log(#[from] zf_model::Error),
    #[error(transparent)]
    Media(zf_media::MediaError),
    #[error("{0}")]
    Invalid(String),
}

impl StoreError {
    /// Stable machine-readable code for the UI.
    pub fn code(&self) -> &'static str {
        match self {
            StoreError::Io(_) => "io",
            StoreError::Catalog(_) => "store.catalog",
            StoreError::Parquet(_) | StoreError::Arrow(_) => "store.parquet",
            StoreError::Log(e) => e.code(),
            StoreError::Media(e) => e.code(),
            StoreError::Invalid(_) => "store.invalid",
        }
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Converts a store-side failure into the error type a `MessageSink` must return.
pub(crate) fn sink_error(err: impl std::fmt::Display) -> zf_model::Error {
    zf_model::Error::Sink(err.to_string())
}
