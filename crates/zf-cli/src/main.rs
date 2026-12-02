// SPDX-License-Identifier: AGPL-3.0-or-later
//! `zf`: command-line front end over the ZipFlight core crates.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use zf_ingest::inspect::Inspection;
use zf_ingest::{CancelToken, LogSummary};
use zf_model::EventKind;
use zf_store::{ImportOptions, Library};

#[derive(Parser)]
#[command(name = "zf", version = env!("ZF_VERSION"), about = "ZipFlight command-line tools")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Report the log format of each file.
    Probe {
        /// Files to inspect.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Parse a log and summarise its content.
    Inspect {
        /// Flight log (.bin).
        path: PathBuf,
        /// Print the full summary as JSON, including per-field sums.
        #[arg(long)]
        json: bool,
    },
    /// Import flight logs into a library.
    Import {
        /// Library folder; created when missing.
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Record where the originals are instead of copying them into the library.
        #[arg(long)]
        link: bool,
        /// Flight date for logs without GPS time: YYYY-MM-DD, optionally with HH:MM (UTC).
        /// Without it, a date in the file's path (such as a folder named 2026-11-29) is used.
        #[arg(long, value_name = "DATE")]
        date: Option<String>,
        /// Import again logs that are already in the library, replacing what was stored.
        /// Use after an upgrade that adds derived files.
        #[arg(long)]
        reimport: bool,
        /// Flight logs (.bin).
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// List the flights in a library.
    List {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Remove flights from a library, including the copies of their logs kept there.
    Remove {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Flight ids, as shown by `zf list`.
        #[arg(required = true)]
        flights: Vec<String>,
    },
    /// Attach videos to a flight. Makes a playback copy of each; needs ffmpeg.
    Video {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Record where the originals are instead of copying them into the library.
        #[arg(long)]
        link: bool,
        /// Flight id, as shown by `zf list`.
        flight: String,
        /// Video files.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Find where a flight's videos belong on its timeline, from their picture or sound.
    Sync {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// What to compare: `audio` (the sound of the motors), `motion` (how the picture
        /// moves), or `auto` for whichever is surer.
        #[arg(long, default_value = "auto")]
        method: String,
        /// Place the videos even where the result is not a confident one.
        #[arg(long)]
        always: bool,
        /// Flight id, as shown by `zf list`.
        flight: String,
    },
    /// Check a library against its catalog.
    Verify {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Also re-hash the stored originals.
        #[arg(long)]
        hashes: bool,
    },
    /// Export a flight's video with the telemetry drawn over it.
    Export {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Which of the flight's videos, counted from 1 in their order.
        #[arg(long, default_value_t = 1)]
        video: usize,
        /// Export all of the flight's videos as one file, one after another.
        #[arg(long, conflicts_with_all = ["video", "from", "to"])]
        all: bool,
        /// Export only from this second of the video on.
        #[arg(long)]
        from: Option<f64>,
        /// Export only up to this second of the video.
        #[arg(long)]
        to: Option<f64>,
        /// Leave out what tells where the flight took place: the take-off point on the map,
        /// and what the source file says about itself.
        #[arg(long)]
        privacy: bool,
        /// Units of the read-outs: metric, metric_kmh or imperial.
        #[arg(long, default_value = "metric")]
        units: String,
        /// Scale the result down to this height when the video is taller.
        #[arg(long, default_value_t = 0)]
        max_height: u32,
        /// A layout file (JSON) instead of the standard layout.
        #[arg(long)]
        layout: Option<PathBuf>,
        /// Encode on a graphics card where ffmpeg has one that works. Seldom faster: try both.
        #[arg(long)]
        hardware: bool,
        /// The file to write.
        #[arg(long, short)]
        output: PathBuf,
        /// Flight id, as shown by `zf list`.
        flight: String,
    },
    /// Export a flight as an MCAP file, for Foxglove and other tools that read it.
    Mcap {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Put the flight's videos in as well (needs ffmpeg; much larger and slower).
        #[arg(long)]
        videos: bool,
        /// Do not attach the original log.
        #[arg(long)]
        no_log: bool,
        /// The file to write.
        #[arg(long, short)]
        output: PathBuf,
        /// Flight id, as shown by `zf list`.
        flight: String,
    },
    /// List the vehicles of a library.
    Vehicles {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
    },
    /// List the parameter sets a vehicle flew with, oldest first.
    Configs {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Vehicle id, as shown by `zf vehicles`.
        vehicle: String,
    },
    /// Show the parameters that differ between two configs.
    Diff {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Config ids, as shown by `zf configs`.
        before: String,
        after: String,
    },
    /// Write a config as a parameter file (`NAME,value` lines).
    ExportParams {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        /// Where to write it; printed when left out.
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Config id, as shown by `zf configs`.
        config: String,
    },
    /// Move a flight to another vehicle.
    Move {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        flight: String,
        /// Vehicle id, as shown by `zf vehicles`.
        vehicle: String,
    },
    /// Merge one vehicle into another: its flights move over and it disappears.
    MergeVehicles {
        #[arg(long, env = "ZF_LIBRARY")]
        library: PathBuf,
        from: String,
        into: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Probe { paths } => probe(&paths),
        Command::Inspect { path, json } => match inspect(&path, json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{}: {err} [{}]", path.display(), err.code());
                ExitCode::FAILURE
            }
        },
        Command::Import {
            library,
            link,
            date,
            reimport,
            paths,
        } => report(import(
            &library,
            ImportOptions {
                link,
                replace: reimport,
                date_unix_us: None,
            },
            date.as_deref(),
            &paths,
        )),
        Command::Remove { library, flights } => report(remove(&library, &flights)),
        Command::Video {
            library,
            link,
            flight,
            paths,
        } => report(video(&library, link, &flight, &paths)),
        Command::Sync {
            library,
            method,
            always,
            flight,
        } => report(sync(&library, &method, always, &flight)),
        Command::List { library, json } => report(list(&library, json)),
        Command::Verify { library, hashes } => report(verify(&library, hashes)),
        Command::Export {
            library,
            video,
            all,
            from,
            to,
            privacy,
            units,
            max_height,
            layout,
            hardware,
            output,
            flight,
        } => report((|| {
            let units =
                serde_json::from_value(serde_json::Value::String(units.clone())).map_err(|_| {
                    zf_store::StoreError::Invalid(format!(
                        "unknown units {units}; use metric, metric_kmh or imperial"
                    ))
                })?;
            let layout = match &layout {
                Some(path) => Some(
                    serde_json::from_str(&std::fs::read_to_string(path)?).map_err(|err| {
                        zf_store::StoreError::Invalid(format!(
                            "{} is not a layout: {err}",
                            path.display()
                        ))
                    })?,
                ),
                None => None,
            };
            let options = zf_store::ExportOptions {
                from_s: from,
                to_s: to,
                privacy,
                units,
                layout,
                max_height,
                hardware,
            };
            export(
                &library,
                &flight,
                (!all).then_some(video),
                &options,
                &output,
            )
        })()),
        Command::Mcap {
            library,
            videos,
            no_log,
            output,
            flight,
        } => report(mcap(&library, &flight, videos, !no_log, &output)),
        Command::Vehicles { library } => report(vehicles(&library)),
        Command::Configs { library, vehicle } => report(configs(&library, &vehicle)),
        Command::Diff {
            library,
            before,
            after,
        } => report(diff(&library, &before, &after)),
        Command::ExportParams {
            library,
            output,
            config,
        } => report(export_params(&library, &config, output.as_deref())),
        Command::Move {
            library,
            flight,
            vehicle,
        } => report(move_flight(&library, &flight, &vehicle)),
        Command::MergeVehicles {
            library,
            from,
            into,
        } => report(merge_vehicles(&library, &from, &into)),
    }
}

/// Turns a command result into an exit code. `Ok(false)` means "ran, but found problems".
fn report(result: zf_store::Result<bool>) -> ExitCode {
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("error: {err} [{}]", err.code());
            ExitCode::FAILURE
        }
    }
}

fn export(
    library: &Path,
    flight: &str,
    video: Option<usize>,
    options: &zf_store::ExportOptions,
    output: &Path,
) -> zf_store::Result<bool> {
    use std::io::Write;
    let tools = zf_store::MediaTools::find()?;
    let lib = Library::open(library)?;
    let videos = lib.videos(flight)?;
    let chosen = match video {
        Some(n) => Some(
            n.checked_sub(1)
                .and_then(|i| videos.get(i))
                .ok_or_else(|| {
                    zf_store::StoreError::Invalid(format!(
                        "flight {flight} has {} videos; there is no video {n}",
                        videos.len()
                    ))
                })?,
        ),
        None => None,
    };
    let started = std::time::Instant::now();
    let mut shown = -1i32;
    let mut progress = |fraction: f64| {
        let percent = (fraction * 100.0) as i32;
        if percent != shown {
            shown = percent;
            eprint!("\rexporting {percent:3}%");
            let _ = std::io::stderr().flush();
        }
    };
    let cancel = CancelToken::new();
    let done = match chosen {
        Some(chosen) => lib.export_video(
            &chosen.file_id,
            options,
            output,
            &tools,
            &mut progress,
            &cancel,
        ),
        None => lib
            .plan_export_all(flight, options, &tools)
            .and_then(|plans| {
                zf_store::run_export_all(plans, output, &tools, &mut progress, &cancel)
            }),
    };
    eprint!("\r\x1b[K");
    let done = done?;
    let took = started.elapsed().as_secs_f64();
    println!(
        "wrote {}: {:.1} s of video, {} by {}, encoded with {}, in {:.1} s ({:.1} times real time)",
        done.path,
        done.duration_s,
        done.width,
        done.height,
        done.encoder.codec(),
        took,
        done.duration_s / took.max(0.001)
    );
    Ok(true)
}

fn mcap(
    library: &Path,
    flight: &str,
    videos: bool,
    original_log: bool,
    output: &Path,
) -> zf_store::Result<bool> {
    use std::io::Write;
    let lib = Library::open(library)?;
    let options = zf_store::McapOptions {
        videos,
        original_log,
    };
    let started = std::time::Instant::now();
    let mut shown = -1i32;
    let mut progress = |fraction: f64| {
        let percent = (fraction * 100.0) as i32;
        if percent != shown {
            shown = percent;
            eprint!("\rwriting {percent:3}%");
            let _ = std::io::stderr().flush();
        }
    };
    let done = lib.export_mcap(flight, &options, output, &mut progress, &CancelToken::new());
    eprint!("\r\x1b[K");
    let done = done?;
    println!(
        "wrote {}: {:.1} MB, {} messages on {} channels, {} attachments{}, in {:.1} s",
        done.path,
        done.bytes as f64 / 1e6,
        done.messages,
        done.channels,
        done.attachments,
        if videos {
            format!(", {} video pictures", done.video_frames)
        } else {
            String::new()
        },
        started.elapsed().as_secs_f64()
    );
    Ok(true)
}

fn vehicles(library: &Path) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    println!(
        "{:<13}  {:<24} {:<8} {:<10} {:>7} {:>8} {:>7}",
        "vehicle", "name", "kind", "frame", "flights", "hours", "configs"
    );
    for row in lib.catalog().vehicles()? {
        let Some(v) = lib.catalog().vehicle(&row.vehicle_id)? else {
            continue;
        };
        println!(
            "{:<13}  {:<24} {:<8} {:<10} {:>7} {:>8.1} {:>7}",
            v.vehicle_id,
            v.name,
            v.kind.as_deref().unwrap_or("-"),
            v.frame.as_deref().unwrap_or("-"),
            v.flights,
            v.flight_s / 3600.0,
            v.configs
        );
    }
    Ok(true)
}

fn configs(library: &Path, vehicle: &str) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    let history = lib.catalog().vehicle_configs(vehicle)?;
    if history.is_empty() {
        println!("no flights of vehicle {vehicle}");
        return Ok(false);
    }
    println!(
        "{:<17}  {:<19}  {:<19} {:>7} {:>6} {:>7}  firmware",
        "config", "first used (UTC)", "last used (UTC)", "flights", "params", "changed"
    );
    for c in history {
        println!(
            "{:<17}  {:<19}  {:<19} {:>7} {:>6} {:>7}  {}",
            c.config_id,
            c.first_used.as_deref().unwrap_or("-"),
            c.last_used.as_deref().unwrap_or("-"),
            c.flights,
            c.params,
            c.changed.map_or("-".to_string(), |n| n.to_string()),
            c.firmware.as_deref().unwrap_or("-")
        );
    }
    Ok(true)
}

fn diff(library: &Path, before: &str, after: &str) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    for config in [before, after] {
        if lib.catalog().config_params(config)?.is_empty() {
            return Err(zf_store::StoreError::Invalid(format!("no config {config}")));
        }
    }
    let changes = lib.catalog().config_diff(before, after)?;
    let text = |v: Option<f64>| v.map_or("-".to_string(), zf_store::param_text);
    for d in &changes {
        println!(
            "{:<18} {:>14}  ->  {}",
            d.name,
            text(d.before),
            text(d.after)
        );
    }
    println!("{} parameters differ", changes.len());
    Ok(true)
}

fn export_params(library: &Path, config: &str, output: Option<&Path>) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    let text = lib.catalog().config_text(config)?;
    match output {
        Some(path) => {
            std::fs::write(path, &text)?;
            println!(
                "wrote {} parameters to {}",
                text.lines().count() - 2,
                path.display()
            );
        }
        None => print!("{text}"),
    }
    Ok(true)
}

fn move_flight(library: &Path, flight: &str, vehicle: &str) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    let patch = zf_store::FlightPatch {
        vehicle_id: Some(vehicle.to_string()),
        ..Default::default()
    };
    if !lib.catalog().update_flight(flight, &patch)? {
        return Err(zf_store::StoreError::Invalid(format!("no flight {flight}")));
    }
    println!("flight {flight} now belongs to vehicle {vehicle}");
    Ok(true)
}

fn merge_vehicles(library: &Path, from: &str, into: &str) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    lib.merge_vehicles(from, into)?;
    let merged = lib.catalog().vehicle(into)?;
    println!(
        "merged into {into}; it now has {} flights",
        merged.map_or(0, |v| v.flights)
    );
    Ok(true)
}

fn import(
    library: &Path,
    mut options: ImportOptions,
    date: Option<&str>,
    paths: &[PathBuf],
) -> zf_store::Result<bool> {
    let date_unix_us = match date {
        Some(text) => Some(zf_store::parse_user_date(text).ok_or_else(|| {
            zf_store::StoreError::Invalid(format!(
                "cannot read the date '{text}'; write it as 2026-11-29 or 2026-11-29 14:30"
            ))
        })?),
        None => None,
    };
    let mut lib = Library::open(library)?;
    options.date_unix_us = date_unix_us;
    let dated = |source: Option<&str>| match source {
        Some("gps") => "",
        Some("user") => "; date as given",
        Some("path") => "; date taken from the folder name",
        _ => "; no date, as the log has no GPS time and the path has none (use --date)",
    };
    let mut all_ok = true;
    for path in paths {
        match lib.import_log(path, &options, &CancelToken::new()) {
            Ok(o) if o.already_imported => println!(
                "{}: already in the library as {}{}",
                path.display(),
                o.flight_id,
                if o.date_updated {
                    dated(o.start_source)
                } else {
                    ""
                }
            ),
            Ok(o) => println!(
                "{}: imported as {} ({} messages, {:.2} s){}",
                path.display(),
                o.flight_id,
                o.messages,
                o.seconds,
                dated(o.start_source)
            ),
            Err(err) => {
                eprintln!("{}: {err} [{}]", path.display(), err.code());
                all_ok = false;
            }
        }
    }
    Ok(all_ok)
}

fn list(library: &Path, json: bool) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    let flights = lib.flights()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&flights).expect("flights serialise")
        );
        return Ok(true);
    }
    println!(
        "{:<16}  {:<19}  {:<12} {:>7} {:>7} {:>8} {:>6} {:>6} {:>6}  {:<8} title",
        "flight",
        "start (UTC)",
        "vehicle",
        "min",
        "armed",
        "dist m",
        "alt m",
        "m/s",
        "mAh",
        "flags"
    );
    let num =
        |v: Option<f64>, digits: usize| v.map_or("-".to_string(), |v| format!("{v:.digits$}"));
    for f in &flights {
        let mut flags = Vec::new();
        if f.crashes > 0 {
            flags.push("crash");
        }
        if f.failsafes > 0 {
            flags.push("failsafe");
        }
        if f.errors > 0 {
            flags.push("error");
        }
        println!(
            "{:<16}  {:<19}  {:<12} {:>7.1} {:>7} {:>8} {:>6} {:>6} {:>6}  {:<8} {}",
            f.flight_id,
            start_text(f),
            f.vehicle
                .as_deref()
                .map_or("-".to_string(), |v| v.chars().take(12).collect()),
            f.duration_s / 60.0,
            num(f.armed_s.map(|s| s / 60.0), 1),
            num(f.distance_m, 0),
            num(f.max_alt_m, 1),
            num(f.max_speed_ms, 1),
            num(f.batt_used_mah, 0),
            flags.join(","),
            f.title.as_deref().unwrap_or(""),
        );
    }
    println!("{} flights", flights.len());
    Ok(true)
}

fn sync(library: &Path, method: &str, always: bool, flight: &str) -> zf_store::Result<bool> {
    use std::io::Write;
    use zf_store::SyncMethod;
    let method = match method {
        "auto" => None,
        "audio" => Some(SyncMethod::Audio),
        "motion" => Some(SyncMethod::Motion),
        other => {
            return Err(zf_store::StoreError::Invalid(format!(
                "unknown method {other}; use auto, audio or motion"
            )));
        }
    };
    let tools = zf_store::MediaTools::find()?;
    let lib = Library::open(library)?;
    let detail = lib
        .flight(flight)?
        .ok_or_else(|| zf_store::StoreError::Invalid(format!("no flight {flight}")))?;
    let videos = lib.videos(flight)?;
    if videos.is_empty() {
        println!("this flight has no videos");
        return Ok(false);
    }
    let mut all_ok = true;
    for video in videos {
        let name = video.name.clone().unwrap_or_else(|| "video".into());
        let mut shown = -1i32;
        let mut progress = |fraction: f64| {
            let percent = (fraction * 100.0) as i32;
            if percent != shown {
                shown = percent;
                eprint!("\r{name}: comparing with the log {percent:3}%");
                let _ = std::io::stderr().flush();
            }
        };
        let result = lib.sync_video(
            &video.file_id,
            method,
            always,
            &tools,
            &mut progress,
            &CancelToken::new(),
        );
        eprint!("\r\x1b[K");
        match result {
            Ok((found, recorded)) => {
                let at = (found.offset_us - detail.first_t_us) as f64 / 1e6;
                println!(
                    "{name}: by its {}, starts {:.1} s into the flight, {:.0}% sure; {}",
                    match found.method {
                        SyncMethod::Audio => "sound",
                        SyncMethod::Motion => "picture",
                    },
                    at,
                    found.confidence * 100.0,
                    if recorded {
                        "placed there"
                    } else {
                        "not sure enough, left where it was (--always places it anyway)"
                    }
                );
                all_ok &= recorded;
            }
            Err(err) => {
                println!("{name}: {err}");
                all_ok = false;
            }
        }
    }
    Ok(all_ok)
}

fn video(library: &Path, link: bool, flight: &str, paths: &[PathBuf]) -> zf_store::Result<bool> {
    use std::io::Write;
    let tools = zf_store::MediaTools::find()?;
    let mut lib = Library::open(library)?;
    let mut all_ok = true;
    for path in paths {
        let mut shown = -1i32;
        let mut progress = |fraction: f64| {
            let percent = (fraction * 100.0) as i32;
            if percent != shown {
                shown = percent;
                eprint!(
                    "\r{}: making the playback copy {percent:3}%",
                    path.display()
                );
                let _ = std::io::stderr().flush();
            }
        };
        let result = lib.attach_video(
            flight,
            path,
            link,
            &tools,
            &mut progress,
            &CancelToken::new(),
        );
        eprint!("\r\x1b[K");
        match result {
            Ok(v) => println!(
                "{}: attached, {} long, {}x{} at {:.1} fps{}; placed by: {}",
                path.display(),
                clock(v.duration_s),
                v.width,
                v.height,
                v.fps,
                if v.has_audio {
                    ", with sound"
                } else {
                    ", silent"
                },
                match v.sync_method.as_str() {
                    "metadata" => "the camera's clock",
                    "manual" => "hand",
                    "audio" => "its sound",
                    "motion" => "its picture",
                    _ => "nothing yet (starts with the log)",
                }
            ),
            Err(err) => {
                eprintln!("{}: {err} [{}]", path.display(), err.code());
                all_ok = false;
            }
        }
    }
    Ok(all_ok)
}

/// Seconds as m:ss.
fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn remove(library: &Path, flights: &[String]) -> zf_store::Result<bool> {
    let mut lib = Library::open(library)?;
    let mut all_ok = true;
    for id in flights {
        if lib.remove_flight(id)? {
            println!("{id}: removed");
        } else {
            eprintln!("{id}: no such flight");
            all_ok = false;
        }
    }
    Ok(all_ok)
}

/// Start time for the list. A date that did not come from the log is shown without seconds and
/// marked, and without a time when only the day is known.
fn start_text(f: &zf_store::FlightRow) -> String {
    match (&f.start_utc, f.start_source.as_deref()) {
        (None, _) => "no date".to_string(),
        (Some(t), Some("gps") | None) => t.clone(),
        (Some(t), _) if t.ends_with("00:00:00") => format!("{} (est.)", &t[..10]),
        (Some(t), _) => format!("{} (est.)", &t[..16.min(t.len())]),
    }
}

fn verify(library: &Path, hashes: bool) -> zf_store::Result<bool> {
    let lib = Library::open(library)?;
    let problems = lib.verify(hashes)?;
    for p in &problems {
        println!("{p}");
    }
    println!(
        "{} flights checked, {} problems",
        lib.flights()?.len(),
        problems.len()
    );
    Ok(problems.is_empty())
}

fn probe(paths: &[PathBuf]) -> ExitCode {
    let mut failed = false;
    for path in paths {
        match zf_ingest::probe(path) {
            Ok(Some(kind)) => println!("{}\t{}", path.display(), kind.autopilot()),
            Ok(None) => {
                println!("{}\tunknown", path.display());
                failed = true;
            }
            Err(err) => {
                eprintln!("{}: {err} [{}]", path.display(), err.code());
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[derive(serde::Serialize)]
struct InspectReport<'a> {
    file: String,
    bytes: u64,
    autopilot: &'static str,
    parse_seconds: f64,
    summary: &'a LogSummary,
    #[serde(flatten)]
    inspection: &'a Inspection,
}

fn inspect(path: &Path, json: bool) -> zf_model::Result<()> {
    let kind = zf_ingest::probe(path)?
        .ok_or_else(|| zf_model::Error::UnsupportedFormat("unrecognised file".into()))?;
    let started = std::time::Instant::now();
    let mut log = zf_ingest::open_bytes(std::fs::read(path)?)?;
    let mut inspection = Inspection::default();
    let summary = log.read(&mut inspection, &CancelToken::new())?;
    let parse_seconds = started.elapsed().as_secs_f64();
    let bytes = std::fs::metadata(path)?.len();

    if json {
        let report = InspectReport {
            file: path.display().to_string(),
            bytes,
            autopilot: kind.autopilot(),
            parse_seconds,
            summary: &summary,
            inspection: &inspection,
        };
        println!(
            "{}",
            serde_json::to_string(&report).expect("report serialises")
        );
        return Ok(());
    }

    let mb = bytes as f64 / 1_048_576.0;
    let duration = summary.duration_us() as f64 / 1e6;
    println!("{}", path.display());
    println!(
        "  {} log, {mb:.1} MB, parsed in {parse_seconds:.2} s ({:.0} MB/s)",
        kind.autopilot(),
        mb / parse_seconds.max(1e-9)
    );
    println!(
        "  {} messages in {} types, {duration:.1} s of log time, {} parameters",
        summary.messages,
        inspection.types.len(),
        inspection.params.len()
    );
    println!("  {} bytes outside valid messages", summary.skipped_bytes);

    for (key, value) in &inspection.info {
        println!("  {key}: {value}");
    }
    let width = inspection
        .types
        .keys()
        .map(String::len)
        .max()
        .unwrap_or(4)
        .clamp(6, 32);
    println!(
        "\n  {:<width$} {:>9} {:>8}  instances",
        "type", "rows", "Hz"
    );
    let mut types: Vec<_> = inspection.types.iter().collect();
    types.sort_by_key(|t| std::cmp::Reverse(t.1.rows));
    for (name, t) in types.iter().take(20) {
        let span = (t.last_t_us - t.first_t_us) as f64 / 1e6;
        let per_instance = t.rows as f64 / t.instances.len().max(1) as f64;
        let rate = if span > 0.0 { per_instance / span } else { 0.0 };
        let instances: Vec<String> = t.instances.keys().map(u8::to_string).collect();
        println!(
            "  {name:<width$} {:>9} {rate:>8.1}  {}",
            t.rows,
            instances.join(",")
        );
    }
    if types.len() > 20 {
        println!("  … and {} more types", types.len() - 20);
    }

    let messages = inspection
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Message)
        .count();
    println!("\n  events ({messages} text messages not shown):");
    let t0 = summary.first_t_us;
    for e in inspection
        .events
        .iter()
        .filter(|e| e.kind != EventKind::Message)
    {
        println!(
            "  {:>9.1} s  {:<8} {:<8} {}",
            (e.t_us - t0) as f64 / 1e6,
            format!("{:?}", e.kind).to_lowercase(),
            format!("{:?}", e.severity).to_lowercase(),
            e.text
        );
    }
    Ok(())
}
