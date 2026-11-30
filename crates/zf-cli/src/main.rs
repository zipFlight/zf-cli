// SPDX-License-Identifier: AGPL-3.0-or-later
//! `zf`: command-line front end over the ZipFlight core crates.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use zf_ingest::ardupilot::ArduPilotLog;
use zf_ingest::inspect::Inspection;
use zf_ingest::{CancelToken, LogSource, LogSummary};
use zf_model::{EventKind, LogKind};

#[derive(Parser)]
#[command(name = "zf", version, about = "ZipFlight command-line tools")]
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
    }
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
    if kind != LogKind::ArduPilotBin {
        return Err(zf_model::Error::UnsupportedFormat(
            "PX4 logs are not supported yet".into(),
        ));
    }
    let started = std::time::Instant::now();
    let mut log = ArduPilotLog::open(path)?;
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

    println!("\n  {:<6} {:>9} {:>8}  instances", "type", "rows", "Hz");
    let mut types: Vec<_> = inspection.types.iter().collect();
    types.sort_by_key(|t| std::cmp::Reverse(t.1.rows));
    for (name, t) in types.iter().take(20) {
        let span = (t.last_t_us - t.first_t_us) as f64 / 1e6;
        let per_instance = t.rows as f64 / t.instances.len().max(1) as f64;
        let rate = if span > 0.0 { per_instance / span } else { 0.0 };
        let instances: Vec<String> = t.instances.keys().map(u8::to_string).collect();
        println!(
            "  {name:<6} {:>9} {rate:>8.1}  {}",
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
