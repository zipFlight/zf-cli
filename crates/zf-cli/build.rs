// SPDX-License-Identifier: AGPL-3.0-or-later
//! Puts the commit a build was made from into the version it reports, so that a binary can
//! always be told apart from an older one: `zf 0.1.0 (996d3c7)`, with a `+` after the commit
//! when files differed from it.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn main() {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    // Outside a git checkout (a source archive), or without git, the version stands alone.
    let full = match git(&["rev-parse", "--short=7", "HEAD"]).filter(|c| !c.is_empty()) {
        Some(commit) => {
            let changed = git(&["status", "--porcelain", "--untracked-files=no"])
                .is_some_and(|s| !s.is_empty());
            format!("{version} ({commit}{})", if changed { "+" } else { "" })
        }
        None => version,
    };
    println!("cargo:rustc-env=ZF_VERSION={full}");

    // Run again when the commit or the staged files change.
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        for file in ["HEAD", "index", "packed-refs"] {
            println!("cargo:rerun-if-changed={dir}/{file}");
        }
        if let Some(head) = git(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={dir}/{head}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
