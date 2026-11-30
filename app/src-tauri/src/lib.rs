// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tauri shell: exposes typed commands over the core crates. See docs/LLD.md section 8.

use std::path::Path;

use serde::Serialize;

#[derive(Serialize)]
struct AppInfo {
    name: &'static str,
    version: &'static str,
    license: &'static str,
}

#[derive(Serialize)]
struct ProbeResult {
    path: String,
    /// `ardupilot`, `px4`, or `None` when the format is not recognised.
    autopilot: Option<&'static str>,
    error: Option<String>,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        name: "ZipFlight",
        version: env!("CARGO_PKG_VERSION"),
        license: env!("CARGO_PKG_LICENSE"),
    }
}

#[tauri::command]
fn probe_files(paths: Vec<String>) -> Vec<ProbeResult> {
    paths
        .into_iter()
        .map(|path| match zf_ingest::probe(Path::new(&path)) {
            Ok(kind) => ProbeResult {
                path,
                autopilot: kind.map(|k| k.autopilot()),
                error: None,
            },
            Err(err) => ProbeResult {
                path,
                autopilot: None,
                error: Some(err.to_string()),
            },
        })
        .collect()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![app_info, probe_files])
        .run(tauri::generate_context!())
        .expect("error while running ZipFlight");
}
