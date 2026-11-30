// SPDX-License-Identifier: AGPL-3.0-or-later
//! `zf`: command-line front end over the ZipFlight core crates.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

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
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Probe { paths } => probe(&paths),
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
