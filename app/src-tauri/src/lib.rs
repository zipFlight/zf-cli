// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tauri shell: typed commands over the core crates. See docs/LLD.md section 8.
//!
//! The shell holds no logic of its own. Each command locks the open library, calls into
//! `zf-store` and returns the result as JSON. Imports run as background jobs that report
//! progress through events.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use zf_ingest::CancelToken;
use zf_store::analysis::{self, AnalysisRecord};
use zf_store::query::{EventRow, collect_logs};
use zf_store::{
    ConfigRow, ExportOptions, Exported, FlightDetail, FlightFilter, FlightPatch, FlightRow,
    FlightSort, ImportOptions, Library, LibraryInfo, McapDone, McapOptions, MediaTools, Overview,
    ParamDiff, ParamRow, SYNC_CONFIDENT, SeriesData, SeriesInfo, SeriesRequest, SyncFound,
    SyncMethod, TagRow, VehicleDetail, VehiclePatch, VehicleRow, VideoRow, find_sync,
    prepare_video, run_export, run_export_all, run_mcap,
};

/// An error as the frontend sees it: a stable code and a sentence for the user.
#[derive(Debug, Clone, Serialize)]
struct ApiError {
    code: String,
    message: String,
}

impl ApiError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        ApiError {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<zf_store::StoreError> for ApiError {
    fn from(err: zf_store::StoreError) -> Self {
        ApiError::new(err.code(), err.to_string())
    }
}

impl From<std::io::Error> for ApiError {
    fn from(err: std::io::Error) -> Self {
        ApiError::new("io", err.to_string())
    }
}

type Api<T> = Result<T, ApiError>;

#[derive(Default)]
struct AppState {
    library: Mutex<Option<Library>>,
    jobs: Mutex<HashMap<u64, CancelToken>>,
    next_job: AtomicU64,
    /// Analyses that are running, by flight: a panel opened meanwhile shows where they stand.
    analyses: Mutex<HashMap<String, RunningAnalysis>>,
}

impl AppState {
    /// Runs `f` on the open library.
    fn with_library<T>(&self, f: impl FnOnce(&mut Library) -> Api<T>) -> Api<T> {
        let mut guard = self
            .library
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.as_mut() {
            Some(library) => f(library),
            None => Err(ApiError::new("library.closed", "No library is open.")),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Settings {
    library_path: Option<String>,
    /// The folder of the aiSlang project that analyses flights, when it is not found by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    analysis_dir: Option<String>,
    /// The `aislang` program, when the user chose it by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aislang: Option<String>,
}

fn settings_file(app: &AppHandle) -> Api<PathBuf> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|err| ApiError::new("settings", err.to_string()))?;
    Ok(dir.join("settings.json"))
}

fn load_settings(app: &AppHandle) -> Settings {
    settings_file(app)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_settings(app: &AppHandle, settings: &Settings) -> Api<()> {
    let path = settings_file(app)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(settings).expect("settings serialise");
    std::fs::write(path, text + "\n")?;
    Ok(())
}

#[derive(Serialize)]
struct AppInfo {
    name: &'static str,
    version: &'static str,
    license: &'static str,
    /// The library used last time, if any.
    library_path: Option<String>,
    /// Where a new library would go when the user has no other wish.
    default_library_path: Option<String>,
}

#[tauri::command]
fn app_info(app: AppHandle) -> AppInfo {
    let default = app
        .path()
        .home_dir()
        .ok()
        .map(|home| home.join("ZipFlight"));
    AppInfo {
        name: "ZipFlight",
        version: env!("ZF_VERSION"),
        license: env!("CARGO_PKG_LICENSE"),
        library_path: load_settings(&app).library_path,
        default_library_path: default.map(|p| p.to_string_lossy().into_owned()),
    }
}

/// Opens the library at `path`, creating it when the folder is new, and remembers the choice.
#[tauri::command(async)]
fn library_open(app: AppHandle, state: State<AppState>, path: String) -> Api<LibraryInfo> {
    let path = path.trim();
    if path.is_empty() {
        return Err(ApiError::new(
            "library.path",
            "Choose a folder for the library.",
        ));
    }
    let library = Library::open(Path::new(path))?;
    let info = library.info()?;
    *state.library.lock().unwrap_or_else(|p| p.into_inner()) = Some(library);
    let mut settings = load_settings(&app);
    settings.library_path = Some(info.root.clone());
    save_settings(&app, &settings)?;
    Ok(info)
}

/// The open library, or `None`. Opens the one from last time on the first call.
#[tauri::command(async)]
fn library_info(app: AppHandle, state: State<AppState>) -> Api<Option<LibraryInfo>> {
    let mut guard = state.library.lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_none()
        && let Some(path) = load_settings(&app).library_path
        && Path::new(&path).join("catalog.duckdb").exists()
    {
        *guard = Some(Library::open(Path::new(&path))?);
    }
    match guard.as_ref() {
        Some(library) => Ok(Some(library.info()?)),
        None => Ok(None),
    }
}

#[tauri::command(async)]
fn flights_list(
    state: State<AppState>,
    filter: Option<FlightFilter>,
    sort: Option<FlightSort>,
) -> Api<Vec<FlightRow>> {
    state.with_library(|lib| {
        Ok(lib
            .catalog()
            .query_flights(&filter.unwrap_or_default(), sort.unwrap_or_default())?)
    })
}

#[tauri::command(async)]
fn vehicles_list(state: State<AppState>) -> Api<Vec<VehicleRow>> {
    state.with_library(|lib| Ok(lib.catalog().vehicles()?))
}

fn vehicle_detail(lib: &Library, vehicle_id: &str) -> Api<VehicleDetail> {
    lib.catalog().vehicle(vehicle_id)?.ok_or_else(|| {
        ApiError::new(
            "vehicle.missing",
            "This vehicle is no longer in the library.",
        )
    })
}

#[tauri::command(async)]
fn vehicle_get(state: State<AppState>, vehicle_id: String) -> Api<VehicleDetail> {
    state.with_library(|lib| vehicle_detail(lib, &vehicle_id))
}

#[tauri::command(async)]
fn vehicle_update(
    state: State<AppState>,
    vehicle_id: String,
    patch: VehiclePatch,
) -> Api<VehicleDetail> {
    state.with_library(|lib| {
        lib.catalog().update_vehicle(&vehicle_id, &patch)?;
        vehicle_detail(lib, &vehicle_id)
    })
}

/// Makes a vehicle by hand and returns its id.
#[tauri::command(async)]
fn vehicle_create(state: State<AppState>, name: String) -> Api<String> {
    state.with_library(|lib| Ok(lib.catalog().create_vehicle(&name)?))
}

/// Merges vehicle `from` into `into`; `from` is gone afterwards.
#[tauri::command(async)]
fn vehicle_merge(state: State<AppState>, from: String, into: String) -> Api<VehicleDetail> {
    state.with_library(|lib| {
        lib.merge_vehicles(&from, &into)?;
        vehicle_detail(lib, &into)
    })
}

/// Removes a vehicle that has no flights.
#[tauri::command(async)]
fn vehicle_delete(state: State<AppState>, vehicle_id: String) -> Api<()> {
    state.with_library(|lib| Ok(lib.delete_vehicle(&vehicle_id)?))
}

/// Copies pictures into the library as photos of a vehicle.
#[tauri::command(async)]
fn vehicle_photos_add(
    state: State<AppState>,
    vehicle_id: String,
    paths: Vec<String>,
) -> Api<VehicleDetail> {
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    state.with_library(|lib| {
        lib.add_vehicle_photos(&vehicle_id, &paths)?;
        vehicle_detail(lib, &vehicle_id)
    })
}

/// Removes a photo (given as its path inside the library) and its file.
#[tauri::command(async)]
fn vehicle_photo_remove(
    state: State<AppState>,
    vehicle_id: String,
    photo: String,
) -> Api<VehicleDetail> {
    state.with_library(|lib| {
        lib.remove_vehicle_photo(&vehicle_id, &photo)?;
        vehicle_detail(lib, &vehicle_id)
    })
}

/// Makes a photo the one lists show.
#[tauri::command(async)]
fn vehicle_photo_cover(
    state: State<AppState>,
    vehicle_id: String,
    photo: String,
) -> Api<VehicleDetail> {
    state.with_library(|lib| {
        lib.set_vehicle_cover(&vehicle_id, &photo)?;
        vehicle_detail(lib, &vehicle_id)
    })
}

/// Reads a parts list (`vehicle_components.json` of ArduPilot Methodic Configurator) from
/// `path` into the vehicle; without a path, removes the one it has.
#[tauri::command(async)]
fn vehicle_components(
    state: State<AppState>,
    vehicle_id: String,
    path: Option<String>,
) -> Api<VehicleDetail> {
    let text =
        match &path {
            Some(path) => Some(std::fs::read_to_string(path).map_err(|err| {
                ApiError::new("io.read", format!("{path} could not be read: {err}"))
            })?),
            None => None,
        };
    state.with_library(|lib| {
        lib.catalog()
            .set_vehicle_components(&vehicle_id, text.as_deref())?;
        vehicle_detail(lib, &vehicle_id)
    })
}

/// The parameter sets a vehicle's flights used, oldest first.
#[tauri::command(async)]
fn vehicle_configs(state: State<AppState>, vehicle_id: String) -> Api<Vec<ConfigRow>> {
    state.with_library(|lib| Ok(lib.catalog().vehicle_configs(&vehicle_id)?))
}

/// The parameters that differ between two configs.
#[tauri::command(async)]
fn config_diff(state: State<AppState>, before: String, after: String) -> Api<Vec<ParamDiff>> {
    state.with_library(|lib| Ok(lib.catalog().config_diff(&before, &after)?))
}

#[tauri::command(async)]
fn config_params(state: State<AppState>, config_id: String) -> Api<Vec<ParamRow>> {
    state.with_library(|lib| Ok(lib.catalog().config_params(&config_id)?))
}

/// Writes a config to `path` as a parameter file (`NAME,value` lines).
#[tauri::command(async)]
fn config_export(state: State<AppState>, config_id: String, path: String) -> Api<()> {
    let text = state.with_library(|lib| Ok(lib.catalog().config_text(&config_id)?))?;
    std::fs::write(&path, text)
        .map_err(|err| ApiError::new("io.write", format!("{path} could not be written: {err}")))
}

#[tauri::command(async)]
fn tags_list(state: State<AppState>) -> Api<Vec<TagRow>> {
    state.with_library(|lib| Ok(lib.catalog().tags()?))
}

fn detail(lib: &Library, flight_id: &str) -> Api<FlightDetail> {
    lib.flight(flight_id)?
        .ok_or_else(|| ApiError::new("flight.missing", "This flight is no longer in the library."))
}

#[tauri::command(async)]
fn flight_get(state: State<AppState>, flight_id: String) -> Api<FlightDetail> {
    state.with_library(|lib| detail(lib, &flight_id))
}

#[tauri::command(async)]
fn events_list(
    state: State<AppState>,
    flight_id: String,
    min_severity: Option<i8>,
) -> Api<Vec<EventRow>> {
    state.with_library(|lib| {
        Ok(lib
            .catalog()
            .events(&flight_id, min_severity.unwrap_or(0))?)
    })
}

#[tauri::command(async)]
fn flight_update(
    state: State<AppState>,
    flight_id: String,
    patch: FlightPatch,
) -> Api<FlightDetail> {
    state.with_library(|lib| {
        lib.catalog().update_flight(&flight_id, &patch)?;
        detail(lib, &flight_id)
    })
}

/// Removes a flight and its folder in the library. Originals outside the library stay.
#[tauri::command(async)]
fn flight_delete(app: AppHandle, state: State<AppState>, flight_id: String) -> Api<()> {
    state.with_library(|lib| Ok(lib.remove_flight(&flight_id).map(|_| ())?))?;
    let _ = app.emit("library://changed", ());
    Ok(())
}

#[tauri::command(async)]
fn flight_overview(
    state: State<AppState>,
    flight_id: String,
    signals: Vec<String>,
    buckets: Option<u32>,
) -> Api<Overview> {
    state.with_library(|lib| Ok(lib.overview(&flight_id, &signals, buckets.unwrap_or(400))?))
}

/// What can be plotted for a flight: the canonical signals and every logged message type.
#[tauri::command(async)]
fn series_index(state: State<AppState>, flight_id: String) -> Api<Vec<SeriesInfo>> {
    state.with_library(|lib| Ok(lib.series_index(&flight_id)?))
}

/// One series over a time range, reduced to buckets with the lowest and highest value in each.
#[tauri::command(async)]
fn series_get(
    state: State<AppState>,
    flight_id: String,
    request: SeriesRequest,
) -> Api<SeriesData> {
    state.with_library(|lib| Ok(lib.series_data(&flight_id, &request)?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ImportRequest {
    /// Leave the originals where they are instead of copying them into the library.
    link: bool,
    /// Date for logs without GPS time, `YYYY-MM-DD` with an optional `HH:MM`.
    date: Option<String>,
    /// Import again what is already in the library.
    reimport: bool,
}

#[derive(Clone, Serialize)]
struct JobProgress {
    job_id: u64,
    done: usize,
    total: usize,
    /// File being worked on.
    current: Option<String>,
}

#[derive(Clone, Serialize)]
struct JobFailure {
    path: String,
    code: String,
    message: String,
}

#[derive(Clone, Serialize)]
struct JobDone {
    job_id: u64,
    imported: usize,
    already_there: usize,
    /// Flights that had no date and got one from this import.
    dated: usize,
    /// Imported flights that still have no date.
    undated: usize,
    failed: Vec<JobFailure>,
    cancelled: bool,
    flight_ids: Vec<String>,
}

/// Starts importing `paths` (files, or folders searched for logs) in the background and
/// returns the job's id. Progress arrives as `job://progress`, the result as `job://done`.
#[tauri::command]
fn import_paths(
    app: AppHandle,
    state: State<AppState>,
    paths: Vec<String>,
    options: Option<ImportRequest>,
) -> Api<u64> {
    let request = options.unwrap_or_default();
    let date_unix_us = match request
        .date
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        Some(text) => Some(zf_store::parse_user_date(text).ok_or_else(|| {
            ApiError::new(
                "import.date",
                format!("'{text}' is not a date like 2026-11-29."),
            )
        })?),
        None => None,
    };
    state.with_library(|_| Ok(()))?;
    let options = ImportOptions {
        link: request.link,
        date_unix_us,
        replace: request.reimport,
    };
    let job_id = state.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let cancel = CancelToken::new();
    state
        .jobs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(job_id, cancel.clone());

    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let files = collect_logs(&paths);
        let mut done = JobDone {
            job_id,
            imported: 0,
            already_there: 0,
            dated: 0,
            undated: 0,
            failed: Vec::new(),
            cancelled: false,
            flight_ids: Vec::new(),
        };
        for (i, file) in files.iter().enumerate() {
            if cancel.is_cancelled() {
                done.cancelled = true;
                break;
            }
            let name = file.to_string_lossy().into_owned();
            let progress = JobProgress {
                job_id,
                done: i,
                total: files.len(),
                current: Some(name.clone()),
            };
            let _ = app.emit("job://progress", progress);
            // The library is locked per file, so the list stays usable during a long import.
            let result = state.with_library(|lib| Ok(lib.import_log(file, &options, &cancel)?));
            match result {
                Ok(outcome) => {
                    if outcome.already_imported {
                        done.already_there += 1;
                        done.dated += usize::from(outcome.date_updated);
                    } else {
                        done.imported += 1;
                        done.undated += usize::from(outcome.start_source.is_none());
                    }
                    done.flight_ids.push(outcome.flight_id);
                }
                Err(err) if err.code == "job.cancelled" => {
                    done.cancelled = true;
                    break;
                }
                Err(err) => {
                    done.failed.push(JobFailure {
                        path: name,
                        code: err.code,
                        message: err.message,
                    });
                }
            }
        }
        state
            .jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&job_id);
        let total = files.len();
        let _ = app.emit(
            "job://progress",
            JobProgress {
                job_id,
                done: total,
                total,
                current: None,
            },
        );
        let _ = app.emit("library://changed", ());
        let _ = app.emit("job://done", done);
    });
    Ok(job_id)
}

#[derive(Clone, Serialize)]
struct VideoProgress {
    job_id: u64,
    flight_id: String,
    done: usize,
    total: usize,
    /// File being worked on, and how far the current stage of it has got (0 to 1).
    current: Option<String>,
    fraction: f64,
    /// `copy` while the playback copy is made, `compare` while the video's place is looked for.
    stage: &'static str,
}

#[derive(Clone, Serialize)]
struct VideoDone {
    job_id: u64,
    flight_id: String,
    attached: Vec<VideoRow>,
    failed: Vec<JobFailure>,
    cancelled: bool,
}

/// Starts attaching video files to a flight in the background and returns the job's id.
/// Progress arrives as `video://progress`, the result as `video://done`. The library is held
/// only at the start and end of each file, not while its playback copy is encoded.
///
/// With `find_place`, each video's place on the flight is then looked for from its picture
/// and sound, and taken when the result is a confident one. A search that finds nothing, or
/// fails, leaves the video attached where the usual rules put it.
#[tauri::command]
fn video_attach(
    app: AppHandle,
    state: State<AppState>,
    flight_id: String,
    paths: Vec<String>,
    link: Option<bool>,
    max_height: Option<u32>,
    find_place: Option<bool>,
) -> Api<u64> {
    let tools = MediaTools::find().map_err(|err| ApiError::new(err.code(), err.to_string()))?;
    state.with_library(|_| Ok(()))?;
    let link = link.unwrap_or(false);
    let job_id = state.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let cancel = CancelToken::new();
    state
        .jobs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(job_id, cancel.clone());

    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let total = paths.len();
        let mut done = VideoDone {
            job_id,
            flight_id: flight_id.clone(),
            attached: Vec::new(),
            failed: Vec::new(),
            cancelled: false,
        };
        for (i, path) in paths.iter().enumerate() {
            if cancel.is_cancelled() {
                done.cancelled = true;
                break;
            }
            let stage = std::cell::Cell::new("copy");
            let report = |fraction: f64| {
                let progress = VideoProgress {
                    job_id,
                    flight_id: flight_id.clone(),
                    done: i,
                    total,
                    current: Some(path.clone()),
                    fraction,
                    stage: stage.get(),
                };
                let _ = app.emit("video://progress", progress);
            };
            report(0.0);
            let last = std::cell::Cell::new(0.0);
            // Not every step of the encoder needs to reach the window.
            let mut progress = |fraction: f64| {
                if fraction - last.get() >= 0.01 || fraction >= 1.0 {
                    last.set(fraction);
                    report(fraction);
                }
            };
            let result = state
                .with_library(|lib| {
                    let mut plan = lib.plan_video(&flight_id, Path::new(path), link)?;
                    // Height of the playback copy; 0 keeps the video's own size.
                    if let Some(height) = max_height {
                        plan.max_height = height;
                    }
                    Ok(plan)
                })
                .and_then(|plan| Ok(prepare_video(plan, &tools, &mut progress, &cancel)?))
                .and_then(|prepared| state.with_library(|lib| Ok(lib.commit_video(prepared)?)));
            match result {
                Ok(mut video) => {
                    if find_place.unwrap_or(false) {
                        stage.set("compare");
                        last.set(0.0);
                        report(0.0);
                        let found = state
                            .with_library(|lib| Ok(lib.plan_sync(&video.file_id, None)?))
                            .and_then(|plan| Ok(find_sync(&plan, &tools, &mut progress, &cancel)?));
                        match found {
                            Ok(found) if found.confidence >= SYNC_CONFIDENT => {
                                if let Ok(placed) =
                                    state.with_library(|lib| Ok(lib.commit_sync(&found)?))
                                {
                                    video = placed;
                                }
                            }
                            Err(err) if err.code == "job.cancelled" => done.cancelled = true,
                            // Nothing clear enough, or nothing to compare: it stays as attached.
                            _ => {}
                        }
                    }
                    done.attached.push(video);
                    if done.cancelled {
                        break;
                    }
                }
                Err(err) if err.code == "job.cancelled" => {
                    done.cancelled = true;
                    break;
                }
                Err(err) => done.failed.push(JobFailure {
                    path: path.clone(),
                    code: err.code,
                    message: err.message,
                }),
            }
        }
        state
            .jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&job_id);
        let _ = app.emit("video://done", done);
    });
    Ok(job_id)
}

#[derive(Debug, Clone, Serialize)]
struct SyncProgress {
    job_id: u64,
    file_id: String,
    fraction: f64,
}

/// How a search for a video's place ended.
#[derive(Debug, Clone, Serialize)]
struct SyncDone {
    job_id: u64,
    file_id: String,
    /// What was found, if anything could be compared.
    found: Option<SyncFound>,
    /// Whether the video was placed there: only when the result is a confident one.
    placed: bool,
    cancelled: bool,
    error: Option<ApiError>,
}

/// Starts looking for where a video belongs on its flight, from its sound or its picture
/// (`method`; both are tried and the surer taken when it is left out), and returns the job's
/// id. Progress arrives as `sync://progress`, the result as `sync://done`. A confident result
/// places the video; any other is only reported.
#[tauri::command]
fn video_sync(
    app: AppHandle,
    state: State<AppState>,
    file_id: String,
    method: Option<SyncMethod>,
) -> Api<u64> {
    let tools = MediaTools::find().map_err(|err| ApiError::new(err.code(), err.to_string()))?;
    let plan = state.with_library(|lib| Ok(lib.plan_sync(&file_id, method)?))?;
    let job_id = state.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let cancel = CancelToken::new();
    state
        .jobs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(job_id, cancel.clone());

    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let mut last = -1.0;
        let mut progress = |fraction: f64| {
            if fraction - last >= 0.01 || fraction >= 1.0 {
                last = fraction;
                let progress = SyncProgress {
                    job_id,
                    file_id: file_id.clone(),
                    fraction,
                };
                let _ = app.emit("sync://progress", progress);
            }
        };
        progress(0.0);
        let mut done = SyncDone {
            job_id,
            file_id: file_id.clone(),
            found: None,
            placed: false,
            cancelled: false,
            error: None,
        };
        let found: Api<SyncFound> =
            find_sync(&plan, &tools, &mut progress, &cancel).map_err(Into::into);
        match found {
            Ok(found) => {
                if found.confidence >= SYNC_CONFIDENT {
                    match state.with_library(|lib| Ok(lib.commit_sync(&found)?)) {
                        Ok(_) => done.placed = true,
                        Err(err) => done.error = Some(err),
                    }
                }
                done.found = Some(found);
            }
            Err(err) if err.code == "job.cancelled" => done.cancelled = true,
            Err(err) => done.error = Some(err),
        }
        state
            .jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&job_id);
        let _ = app.emit("sync://done", done);
    });
    Ok(job_id)
}

#[derive(Debug, Clone, Serialize)]
struct McapProgress {
    job_id: u64,
    flight_id: String,
    fraction: f64,
}

/// How an MCAP export ended.
#[derive(Debug, Clone, Serialize)]
struct McapFinished {
    job_id: u64,
    flight_id: String,
    exported: Option<McapDone>,
    cancelled: bool,
    error: Option<ApiError>,
}

/// Starts writing a flight as an MCAP file to `path` and returns the job's id. Progress
/// arrives as `mcap://progress`, the result as `mcap://done`.
#[tauri::command(async)]
fn flight_export_mcap(
    app: AppHandle,
    state: State<AppState>,
    flight_id: String,
    options: McapOptions,
    path: String,
) -> Api<u64> {
    // Only videos need ffmpeg.
    let tools = if options.videos {
        Some(MediaTools::find().map_err(|err| ApiError::new(err.code(), err.to_string()))?)
    } else {
        None
    };
    let plan = state.with_library(|lib| Ok(lib.plan_mcap(&flight_id, &options)?))?;
    let job_id = state.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let cancel = CancelToken::new();
    state
        .jobs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(job_id, cancel.clone());

    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let mut last = -1.0;
        let mut progress = |fraction: f64| {
            if fraction - last >= 0.005 || fraction >= 1.0 {
                last = fraction;
                let progress = McapProgress {
                    job_id,
                    flight_id: flight_id.clone(),
                    fraction,
                };
                let _ = app.emit("mcap://progress", progress);
            }
        };
        progress(0.0);
        let mut done = McapFinished {
            job_id,
            flight_id: flight_id.clone(),
            exported: None,
            cancelled: false,
            error: None,
        };
        let result: Api<McapDone> = run_mcap(
            plan,
            Path::new(&path),
            tools.as_ref(),
            &mut progress,
            &cancel,
        )
        .map_err(Into::into);
        match result {
            Ok(exported) => done.exported = Some(exported),
            Err(err) if err.code == "job.cancelled" => done.cancelled = true,
            Err(err) => done.error = Some(err),
        }
        state
            .jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&job_id);
        let _ = app.emit("mcap://done", done);
    });
    Ok(job_id)
}

#[derive(Debug, Clone, Serialize)]
struct ExportProgress {
    job_id: u64,
    file_id: String,
    fraction: f64,
}

/// How an export ended.
#[derive(Debug, Clone, Serialize)]
struct ExportDone {
    job_id: u64,
    file_id: String,
    exported: Option<Exported>,
    cancelled: bool,
    error: Option<ApiError>,
}

/// Starts exporting a video with the flight's telemetry drawn over it to `path`, and returns
/// the job's id. Progress arrives as `export://progress`, the result as `export://done`. The
/// library stays usable meanwhile.
///
/// With `whole_flight`, all videos of the flight this video belongs to are exported as one
/// file, one after another in the order they come in the flight.
#[tauri::command(async)]
fn video_export(
    app: AppHandle,
    state: State<AppState>,
    file_id: String,
    options: ExportOptions,
    path: String,
    whole_flight: Option<bool>,
) -> Api<u64> {
    let tools = MediaTools::find().map_err(|err| ApiError::new(err.code(), err.to_string()))?;
    let plans = state.with_library(|lib| {
        if whole_flight.unwrap_or(false) {
            let video = lib.video(&file_id)?.ok_or_else(|| {
                ApiError::new("video.missing", "This video is no longer in the library.")
            })?;
            Ok(lib.plan_export_all(&video.flight_id, &options, &tools)?)
        } else {
            Ok(vec![lib.plan_export(&file_id, &options, &tools)?])
        }
    })?;
    let job_id = state.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let cancel = CancelToken::new();
    state
        .jobs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(job_id, cancel.clone());

    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let mut last = -1.0;
        let mut progress = |fraction: f64| {
            if fraction - last >= 0.005 || fraction >= 1.0 {
                last = fraction;
                let progress = ExportProgress {
                    job_id,
                    file_id: file_id.clone(),
                    fraction,
                };
                let _ = app.emit("export://progress", progress);
            }
        };
        progress(0.0);
        let mut done = ExportDone {
            job_id,
            file_id: file_id.clone(),
            exported: None,
            cancelled: false,
            error: None,
        };
        let mut plans = plans;
        let result: Api<Exported> = if plans.len() == 1 {
            let plan = plans.remove(0);
            run_export(plan, Path::new(&path), &tools, &mut progress, &cancel)
        } else {
            run_export_all(plans, Path::new(&path), &tools, &mut progress, &cancel)
        }
        .map_err(Into::into);
        match result {
            Ok(exported) => done.exported = Some(exported),
            Err(err) if err.code == "job.cancelled" => done.cancelled = true,
            Err(err) => done.error = Some(err),
        }
        state
            .jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&job_id);
        let _ = app.emit("export://done", done);
    });
    Ok(job_id)
}

/// Places a video on its flight's timeline: `offset_us` is the log time at which it starts.
/// With `drift_ppm`, also sets how its clock runs against the log's (a two-point lock): a
/// second of video lasts `1 + drift_ppm / 1e6` seconds of flight. Without, that is kept.
#[tauri::command(async)]
fn video_set_offset(
    state: State<AppState>,
    file_id: String,
    offset_us: i64,
    drift_ppm: Option<f64>,
) -> Api<VideoRow> {
    state.with_library(|lib| {
        Ok(match drift_ppm {
            Some(drift_ppm) => lib.set_video_sync(&file_id, offset_us, drift_ppm)?,
            None => lib.set_video_offset(&file_id, offset_us)?,
        })
    })
}

/// Takes back a video's placement: first to where it would be without the user (the camera's
/// time, or right after the video before it), then to the start of the flight. Returns the
/// flight's videos, since others may move along.
#[tauri::command(async)]
fn video_reset(state: State<AppState>, file_id: String) -> Api<Vec<VideoRow>> {
    state.with_library(|lib| Ok(lib.reset_video(&file_id)?))
}

/// Moves a video earlier (`by` below zero) or later in the order of its flight's videos.
#[tauri::command(async)]
fn video_move(state: State<AppState>, file_id: String, by: i32) -> Api<Vec<VideoRow>> {
    state.with_library(|lib| Ok(lib.move_video(&file_id, by)?))
}

/// Detaches a video from its flight. An original outside the library stays.
#[tauri::command(async)]
fn video_remove(state: State<AppState>, file_id: String) -> Api<()> {
    state.with_library(|lib| Ok(lib.remove_video(&file_id).map(|_| ())?))
}

/// One step of a running analysis, as the panel shows it.
#[derive(Debug, Clone, Serialize)]
struct AnalysisStage {
    /// A group's id, or `analyzer`.
    stage: String,
    title: String,
    /// `waiting`, `running`, `done` or `failed`.
    state: String,
    note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RunningAnalysis {
    job_id: u64,
    flight_id: String,
    stages: Vec<AnalysisStage>,
}

#[derive(Debug, Clone, Serialize)]
struct AnalysisDone {
    job_id: u64,
    flight_id: String,
    record: Option<AnalysisRecord>,
    cancelled: bool,
    error: Option<ApiError>,
}

/// What the panel needs about one flight: the stored analyses and a running one.
#[derive(Debug, Serialize)]
struct AnalysisState {
    /// Ids of the stored analyses, newest first.
    ids: Vec<String>,
    record: Option<AnalysisRecord>,
    running: Option<RunningAnalysis>,
}

/// Whether an analysis can run here, and if not, why.
#[derive(Debug, Serialize)]
struct AnalysisSetup {
    /// The agents' folder in use, when there is one: an installed app has none until it is chosen.
    project: Option<String>,
    /// Where the folder comes from: `environment` (ZF_ANALYSIS_DIR, which a choice in the
    /// settings cannot change), `chosen`, or `source` (the tree this program was built from).
    project_from: &'static str,
    /// The `aislang` program in use, as a path when one was found.
    aislang: String,
    /// `environment` (ZF_AISLANG), `chosen`, or `found`.
    aislang_from: &'static str,
    /// Each thing an analysis needs, with what was found.
    checks: Vec<analysis::Check>,
    /// The details of the checks that failed.
    problems: Vec<String>,
}

/// The folder of the aiSlang project: the environment's, the settings', or the one in the
/// source tree this program was built from.
fn analysis_project(app: &AppHandle) -> PathBuf {
    if let Some(dir) = std::env::var_os("ZF_ANALYSIS_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = load_settings(app).analysis_dir {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../analysis")
}

/// The runner for the agents, with the `aislang` program the user chose, if any.
fn analysis_runner(app: &AppHandle, project: &Path) -> analysis::AislangRunner {
    let chosen = load_settings(app).aislang.map(PathBuf::from);
    analysis::AislangRunner::new(project).with_program(chosen.as_deref())
}

/// Remembers which program is `aislang`, after seeing that it answers; `None` forgets it and
/// the program is looked for again. Returns what the program in use says its version is.
#[tauri::command(async)]
fn analysis_set_aislang(app: AppHandle, path: Option<String>) -> Api<Option<String>> {
    let project = analysis_project(&app);
    if let Some(path) = &path {
        let runner = analysis::AislangRunner::new(&project).with_program(Some(Path::new(path)));
        if runner.version().is_none() {
            return Err(ApiError::new(
                "analysis.aislang",
                "That program does not answer `--version` as aislang does.",
            ));
        }
    }
    let mut settings = load_settings(&app);
    settings.aislang = path;
    save_settings(&app, &settings)?;
    Ok(analysis_runner(&app, &project).version())
}

/// Remembers where the aiSlang project is; `None` forgets it.
#[tauri::command]
fn analysis_set_project(app: AppHandle, path: Option<String>) -> Api<String> {
    if let Some(path) = &path
        && !Path::new(path)
            .join(analysis::aislang::PROJECT_FILE)
            .is_file()
    {
        return Err(ApiError::new(
            "analysis.project",
            format!(
                "There is no {} in that folder.",
                analysis::aislang::PROJECT_FILE
            ),
        ));
    }
    let mut settings = load_settings(&app);
    settings.analysis_dir = path;
    save_settings(&app, &settings)?;
    Ok(analysis_project(&app).display().to_string())
}

/// A flight's stored analysis (the newest unless `id` names one) and what is running for it.
#[tauri::command(async)]
fn flight_analysis(
    state: State<AppState>,
    flight_id: String,
    id: Option<String>,
) -> Api<AnalysisState> {
    let dir = state.with_library(|lib| Ok(lib.flight_dir(&flight_id)?))?;
    let running = state
        .analyses
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&flight_id)
        .cloned();
    Ok(AnalysisState {
        ids: analysis::record_ids(&dir),
        record: analysis::load_record(&dir, id.as_deref())?,
        running,
    })
}

/// Looks at what an analysis needs: the agents' folder, the `aislang` program and what it can
/// do, the model proxy, the telemetry server's image and, for a flight, whether Docker can
/// read the library. Without a flight it is the check the settings page shows. Takes a few
/// seconds.
#[tauri::command(async)]
fn analysis_check(
    app: AppHandle,
    state: State<AppState>,
    flight_id: Option<String>,
) -> Api<AnalysisSetup> {
    let settings = load_settings(&app);
    let project = analysis_project(&app);
    let runner = analysis_runner(&app, &project);
    // With a flight, its context file lets the telemetry server answer for it. Without an
    // open library the checks that need one are left out.
    let root = state
        .with_library(|lib| {
            if let Some(flight_id) = &flight_id {
                lib.write_analysis_context(flight_id)?;
            }
            Ok(lib.root().to_path_buf())
        })
        .ok();
    let checks = runner.checks(root.as_deref(), flight_id.as_deref());
    Ok(AnalysisSetup {
        project: runner
            .project
            .is_dir()
            .then(|| runner.project.display().to_string()),
        project_from: if std::env::var_os("ZF_ANALYSIS_DIR").is_some() {
            "environment"
        } else if settings.analysis_dir.is_some() {
            "chosen"
        } else {
            "source"
        },
        aislang: runner.binary.display().to_string(),
        aislang_from: if std::env::var_os("ZF_AISLANG").is_some_and(|v| !v.is_empty()) {
            "environment"
        } else if settings.aislang.is_some() {
            "chosen"
        } else {
            "found"
        },
        problems: checks
            .iter()
            .filter(|c| !c.ok)
            .map(|c| c.detail.clone())
            .collect(),
        checks,
    })
}

/// A metric around a cited span, for the small plot under a citation. Derived metrics and
/// second instances are read the way the agents' tools read them.
#[tauri::command(async)]
fn analysis_series(
    state: State<AppState>,
    flight_id: String,
    metric: String,
    start_s: f64,
    end_s: f64,
) -> Api<serde_json::Value> {
    let dir = state.with_library(|lib| Ok(lib.flight_dir(&flight_id)?))?;
    let flight = analysis::FlightData::open(&dir)?;
    let args =
        serde_json::json!({"metric": metric, "start_s": start_s, "end_s": end_s, "points": 160});
    Ok(analysis::tools::metric_series(&flight, &args)?)
}

/// Starts an analysis of a flight and returns the job's id. Progress arrives as
/// `analysis://progress` (the whole list of stages each time), the result as `analysis://done`.
/// The library stays usable meanwhile.
#[tauri::command(async)]
fn flight_analyze(app: AppHandle, state: State<AppState>, flight_id: String) -> Api<u64> {
    if state
        .analyses
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains_key(&flight_id)
    {
        return Err(ApiError::new(
            "analysis.running",
            "This flight is being analysed already.",
        ));
    }
    let project = analysis_project(&app);
    let runner = analysis_runner(&app, &project);
    let (plan, root) = state.with_library(|lib| {
        let plan = lib.plan_analysis(&flight_id, &analysis::AnalysisOptions::default())?;
        Ok((plan, lib.root().to_path_buf()))
    })?;
    let problems = runner.preflight(Some((&root, &flight_id)));
    if !problems.is_empty() {
        return Err(ApiError::new("analysis.setup", problems.join("\n")));
    }
    runner.link_library(&root)?;

    let job_id = state.next_job.fetch_add(1, Ordering::Relaxed) + 1;
    let cancel = CancelToken::new();
    state
        .jobs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(job_id, cancel.clone());
    let mut stages: Vec<AnalysisStage> = plan
        .groups
        .iter()
        .map(|g| AnalysisStage {
            stage: g.id.into(),
            title: g.title.into(),
            state: "waiting".into(),
            note: None,
        })
        .collect();
    stages.push(AnalysisStage {
        stage: analysis::ANALYZER_AGENT.into(),
        title: "Analyzer".into(),
        state: "waiting".into(),
        note: None,
    });
    let running = RunningAnalysis {
        job_id,
        flight_id: flight_id.clone(),
        stages,
    };
    state
        .analyses
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(flight_id.clone(), running.clone());
    let _ = app.emit("analysis://progress", &running);

    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let mut running = running;
        let mut progress = |p: analysis::Progress| {
            if let Some(stage) = running.stages.iter_mut().find(|s| s.stage == p.stage) {
                if p.state != "note" {
                    stage.state = p.state;
                }
                if p.note.is_some() {
                    stage.note = p.note;
                }
            }
            state
                .analyses
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(running.flight_id.clone(), running.clone());
            let _ = app.emit("analysis://progress", &running);
        };
        let result: Api<AnalysisRecord> =
            analysis::run_analysis(&plan, &runner, &mut progress, &cancel).map_err(Into::into);
        let mut done = AnalysisDone {
            job_id,
            flight_id: flight_id.clone(),
            record: None,
            cancelled: false,
            error: None,
        };
        match result {
            Ok(record) if record.status == "cancelled" => done.cancelled = true,
            Ok(record) => done.record = Some(record),
            Err(err) if err.code == "job.cancelled" => done.cancelled = true,
            Err(err) => done.error = Some(err),
        }
        state
            .jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&job_id);
        state
            .analyses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&flight_id);
        let _ = app.emit("analysis://done", done);
    });
    Ok(job_id)
}

#[tauri::command]
fn job_cancel(state: State<AppState>, job_id: u64) {
    if let Some(cancel) = state
        .jobs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&job_id)
    {
        cancel.cancel();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            app_info,
            library_open,
            library_info,
            flights_list,
            vehicles_list,
            vehicle_get,
            vehicle_update,
            vehicle_create,
            vehicle_merge,
            vehicle_delete,
            vehicle_components,
            vehicle_photos_add,
            vehicle_photo_remove,
            vehicle_photo_cover,
            vehicle_configs,
            config_diff,
            config_params,
            config_export,
            tags_list,
            flight_get,
            events_list,
            flight_update,
            flight_delete,
            flight_overview,
            series_index,
            series_get,
            import_paths,
            video_attach,
            video_sync,
            video_export,
            flight_export_mcap,
            video_set_offset,
            video_reset,
            video_move,
            video_remove,
            flight_analysis,
            flight_analyze,
            analysis_check,
            analysis_series,
            analysis_set_project,
            analysis_set_aislang,
            job_cancel,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ZipFlight");
}
