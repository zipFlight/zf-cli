// SPDX-License-Identifier: AGPL-3.0-or-later
//! Running the agents of the aiSlang project in `analysis/`.
//!
//! One agent turn is one `aislang mcp-serve --stdio` process: ZipFlight speaks MCP to it,
//! calls its `aislang_run_pipeline` tool with the agent's label and the request, and takes
//! the reply. aiSlang does the rest: the model, its budget, and the agent's own calls to
//! ZipFlight's telemetry server (`zf mcp-serve`, which aiSlang starts in a container).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zf_model::CancelToken;

use super::driver::AgentRunner;
use crate::error::{Result, StoreError};

pub const DEFAULT_LITELLM_URL: &str = "http://localhost:4000";
/// The project file inside the `analysis/` folder.
pub const PROJECT_FILE: &str = "flight_analysis.ais";
/// The library as the project sees it: a link beside the project file, which the
/// `mcp_server` block mounts into the telemetry server's container.
pub const LIBRARY_LINK: &str = "library";
/// The image of the telemetry server, as the project names it.
pub const MCP_IMAGE: &str = "zipflight.local/zf-mcp:local";
const FINAL_MARK: &str = "── final reply ──";
const SOURCE_URL: &str = "github.com/zipFlight/zf-cli";

pub struct AislangRunner {
    /// The `aislang` program.
    pub binary: PathBuf,
    /// The folder that holds `flight_analysis.ais`.
    pub project: PathBuf,
    pub litellm_url: String,
    /// Longest one agent turn may take.
    pub turn_timeout: Duration,
}

/// Whether a file is there and may be run.
fn runnable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Where the `aislang` program is: `ZF_AISLANG`, else the one asked for (the app's setting),
/// else on the `PATH`, else where it is usually installed. An app started from the desktop
/// does not get the `PATH` of a terminal, so `~/.cargo/bin` and `~/.local/bin` are looked
/// into as well. Without a find, the bare name: the message then says that it does not run.
pub fn find_aislang(asked: Option<&Path>) -> PathBuf {
    if let Some(named) = std::env::var_os("ZF_AISLANG").filter(|v| !v.is_empty()) {
        return PathBuf::from(named);
    }
    if let Some(asked) = asked {
        return asked.to_path_buf();
    }
    let name = if cfg!(windows) {
        "aislang.exe"
    } else {
        "aislang"
    };
    let mut folders: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(home) = &home {
        folders.extend([
            home.join(".cargo/bin"),
            home.join(".local/bin"),
            home.join("bin"),
        ]);
    }
    if cfg!(unix) {
        folders.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    }
    folders
        .iter()
        .map(|folder| folder.join(name))
        .find(|candidate| runnable(candidate))
        .unwrap_or_else(|| PathBuf::from("aislang"))
}

impl AislangRunner {
    pub fn new(project: &Path) -> Self {
        // A plain path reads better in messages than one with `..` in it.
        let project = &std::fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
        AislangRunner {
            binary: find_aislang(None),
            project: project.to_path_buf(),
            litellm_url: std::env::var("AISLANG_LITELLM_URL")
                .unwrap_or_else(|_| DEFAULT_LITELLM_URL.to_string()),
            turn_timeout: Duration::from_secs(1200),
        }
    }

    /// Uses the program the user chose, unless `ZF_AISLANG` names one.
    pub fn with_program(mut self, chosen: Option<&Path>) -> Self {
        if chosen.is_some() {
            self.binary = find_aislang(chosen);
        }
        self
    }

    pub fn version(&self) -> Option<String> {
        let out = Command::new(&self.binary)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(if out.stdout.is_empty() {
            &out.stderr
        } else {
            &out.stdout
        })
        .trim()
        .to_string();
        (out.status.success() && !text.is_empty()).then_some(text)
    }

    /// Points the project's `library` link at the library, so that the telemetry server sees
    /// the flights. Replaces a link to another library; refuses to touch anything that is
    /// not a link.
    pub fn link_library(&self, library: &Path) -> Result<()> {
        let link = self.project.join(LIBRARY_LINK);
        let target = std::fs::canonicalize(library)?;
        match std::fs::symlink_metadata(&link) {
            Ok(meta) if meta.file_type().is_symlink() => {
                if std::fs::canonicalize(&link).ok().as_ref() == Some(&target) {
                    return Ok(());
                }
                std::fs::remove_file(&link)?;
            }
            Ok(_) => {
                return Err(StoreError::Invalid(format!(
                    "{} exists and is not a link: remove it so that it can point at the library",
                    link.display()
                )));
            }
            Err(_) => {}
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link)?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            Err(StoreError::Invalid(
                "the analysis needs a link to the library beside the aiSlang project, which this build can only make on Linux and macOS".into(),
            ))
        }
    }

    /// What stands in the way of a run, in words for the person at the screen. Empty when
    /// nothing was found; a run can still fail on what cannot be seen from here (the model
    /// provider's key, for one).
    pub fn preflight(&self, flight: Option<(&Path, &str)>) -> Vec<String> {
        let mut problems = Vec::new();
        let file = self.project.join(PROJECT_FILE);
        if !self.project.is_dir() {
            // An installed app has no source tree beside it: the folder it was built from
            // means nothing here, so it is not named.
            problems.push(format!("The agents are not set up on this computer. They are the `analysis` folder of ZipFlight's source ({SOURCE_URL}): get it, follow its README, then choose that folder here or name it in ZF_ANALYSIS_DIR."));
        } else if !file.is_file() {
            problems.push(format!("There is no {PROJECT_FILE} in {}. Choose the `analysis` folder of ZipFlight's source, or name it in ZF_ANALYSIS_DIR.", self.project.display()));
        }
        if self.version().is_none() {
            if self.binary.components().count() > 1 {
                problems.push(format!(
                    "`{}` does not run. Choose the aislang program, or name it in ZF_AISLANG.",
                    self.binary.display()
                ));
            } else {
                problems.push("The `aislang` program was not found on the PATH, in ~/.cargo/bin or in ~/.local/bin. Install aiSlang, choose its program here, or name it in ZF_AISLANG.".into());
            }
        }
        if !reachable(&self.litellm_url) {
            problems.push(format!(
                "No LiteLLM proxy answers at {}. Start the project's stack: `./stack.sh up` in {} (or set AISLANG_LITELLM_URL).",
                self.litellm_url,
                self.project.display()
            ));
        }
        let image = Command::new("docker")
            .args(["image", "inspect", MCP_IMAGE])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        match image {
            Err(_) => problems.push("`docker` does not run: aiSlang needs it to start the telemetry server for the agents.".into()),
            Ok(out) if !out.status.success() => {
                let said = String::from_utf8_lossy(&out.stderr);
                if said.to_lowercase().contains("no such image") {
                    problems.push(format!("The telemetry server's image {MCP_IMAGE} is not built. Run `./stack.sh image` in {}.", self.project.display()));
                } else {
                    let said: String = said.trim().chars().take(200).collect();
                    problems.push(format!("Docker does not answer ({said}): aiSlang needs it to start the telemetry server for the agents."));
                }
            }
            Ok(_) => {
                if let Some((library, flight_id)) = flight
                    && let Some(problem) = self.probe_server(library, flight_id)
                {
                    problems.push(problem);
                }
            }
        }
        problems
    }

    /// Starts the telemetry server the way aiSlang does and asks it about one flight. Returns
    /// what is wrong, if anything: an agent whose tools fail does not say so, it just reports
    /// less, so this is worth knowing before a run.
    fn probe_server(&self, library: &Path, flight_id: &str) -> Option<String> {
        let rebuild = format!(
            "Run `./stack.sh image` in {} to rebuild it.",
            self.project.display()
        );
        let library = std::fs::canonicalize(library).ok()?;
        let mount = format!("{}:/data:ro", library.display());
        let mut child = Command::new("docker")
            .args(["run", "-i", "--rm", "-v", &mount, MCP_IMAGE, "/data"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        let asks = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "zipflight", "version": "0"}}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": "flight_overview", "arguments": {"flight_id": flight_id}}}),
        ];
        if let Some(mut stdin) = child.stdin.take() {
            for ask in &asks {
                let _ = writeln!(stdin, "{ask}");
            }
        }
        let out = child.wait_with_output().ok()?;
        let answer = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|v| v["id"] == 2);
        match answer {
            Some(v) if v["result"]["isError"] == json!(false) => None,
            Some(v) => {
                let said = v["result"]["content"][0]["text"]
                    .as_str()
                    .or_else(|| v["error"]["message"].as_str())
                    .unwrap_or("no reason given");
                let said: String = said.chars().take(300).collect();
                Some(format!(
                    "The telemetry server's container cannot read this flight from {}: {said}",
                    library.display()
                ))
            }
            None => {
                let said = String::from_utf8_lossy(&out.stderr);
                if said.contains("mount source path") {
                    return Some(unreachable_library(&library));
                }
                let said: String = said.trim().chars().take(300).collect();
                Some(format!(
                    "The telemetry server's image {MCP_IMAGE} does not answer ({said}). {rebuild}"
                ))
            }
        }
    }
}

/// Whether something accepts connections at the host and port of a URL.
fn reachable(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or(rest);
    let address = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    address
        .to_socket_addrs()
        .ok()
        .and_then(|mut all| all.next())
        .is_some_and(|a| TcpStream::connect_timeout(&a, Duration::from_secs(2)).is_ok())
}

/// The folders from the root down to `path`, itself included, that do not let other users
/// pass. Docker's daemon mounts the library as root, and a network share treats root as one
/// of the others.
fn closed_to_others(path: &Path) -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut closed: Vec<PathBuf> = path
            .ancestors()
            .filter(|dir| dir.parent().is_some())
            .filter(|dir| {
                std::fs::metadata(dir)
                    .is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o001 == 0)
            })
            .map(Path::to_path_buf)
            .collect();
        closed.reverse();
        closed
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Vec::new()
    }
}

/// What to tell the user when Docker cannot mount the library into the telemetry server.
fn unreachable_library(library: &Path) -> String {
    let closed = closed_to_others(library);
    let mut text = format!(
        "Docker cannot reach the flight library {}. Its daemon mounts the folder as root, and a network share treats root as any other user.",
        library.display()
    );
    if closed.is_empty() {
        text.push_str(" Keep the library where Docker can read it.");
    } else {
        let list: Vec<String> = closed.iter().map(|d| d.display().to_string()).collect();
        text.push_str(&format!(
            " These folders do not let other users pass: {}. Either open them (`chmod o+x {}`: others may then pass through, not list them), or move the library to a folder Docker can reach.",
            list.join(", "),
            list.join(" ")
        ));
    }
    text
}

/// The reply of the last step in the transcript `aislang_run_pipeline` returns.
pub fn final_reply(transcript: &str) -> &str {
    match transcript.rsplit_once(FINAL_MARK) {
        Some((_, reply)) => reply.trim(),
        None => transcript.trim(),
    }
}

struct Session {
    child: Child,
    lines: mpsc::Receiver<String>,
    errors: Arc<Mutex<VecDeque<String>>>,
}

impl Session {
    fn send(&mut self, message: &Value) -> Result<()> {
        let stdin = self
            .child
            .stdin
            .as_mut()
            .ok_or_else(|| StoreError::Invalid("aislang closed its input".into()))?;
        writeln!(stdin, "{message}")?;
        stdin.flush()?;
        Ok(())
    }

    fn tail(&self) -> String {
        let lines = self
            .errors
            .lock()
            .map(|l| l.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        if lines.is_empty() {
            String::new()
        } else {
            format!(" aislang said: {}", lines.join(" | "))
        }
    }

    /// Waits for the answer to request `id`, passing progress on.
    fn wait(
        &mut self,
        id: u64,
        until: Instant,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(String),
    ) -> Result<Value> {
        loop {
            if cancel.is_cancelled() {
                return Err(StoreError::Invalid("cancelled".into()));
            }
            if Instant::now() > until {
                return Err(StoreError::Invalid(format!(
                    "aislang did not answer in time.{}",
                    self.tail()
                )));
            }
            let line = match self.lines.recv_timeout(Duration::from_millis(250)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(StoreError::Invalid(format!(
                        "aislang ended before it answered.{}",
                        self.tail()
                    )));
                }
            };
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("method").and_then(Value::as_str) == Some("notifications/progress") {
                if let Some(text) = message["params"]["message"].as_str() {
                    progress(text.to_string());
                }
                continue;
            }
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(StoreError::Invalid(format!(
                    "aislang refused: {}",
                    error["message"].as_str().unwrap_or("no reason given")
                )));
            }
            return Ok(message["result"].clone());
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl AgentRunner for AislangRunner {
    fn run(
        &self,
        agent: &str,
        input: &str,
        progress: &mut dyn FnMut(String),
        cancel: &CancelToken,
    ) -> Result<String> {
        let mut child = Command::new(&self.binary)
            .args(["mcp-serve", "--stdio"])
            .current_dir(&self.project)
            .env("AISLANG_LITELLM_URL", &self.litellm_url)
            .env(
                "AISLANG_LITELLM_TIMEOUT_SECS",
                self.turn_timeout.as_secs().to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                StoreError::Invalid(format!(
                    "`{}` could not be started: {err}",
                    self.binary.display()
                ))
            })?;
        let (sender, lines) = mpsc::channel();
        let stdout = child.stdout.take().expect("piped");
        std::thread::spawn(move || {
            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let errors = Arc::new(Mutex::new(VecDeque::new()));
        let stderr = child.stderr.take().expect("piped");
        let kept = errors.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if let Ok(mut tail) = kept.lock() {
                    tail.push_back(line);
                    if tail.len() > 12 {
                        tail.pop_front();
                    }
                }
            }
        });
        let mut session = Session {
            child,
            lines,
            errors,
        };
        let until = Instant::now() + self.turn_timeout;
        session.send(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "zipflight", "version": env!("CARGO_PKG_VERSION")},
            }}),
        )?;
        session.wait(
            1,
            Instant::now() + Duration::from_secs(60),
            cancel,
            progress,
        )?;
        session.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        session.send(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": "aislang_run_pipeline",
                "arguments": {
                    "source_path": self.project.join(PROJECT_FILE).to_string_lossy(),
                    "pattern_label": agent,
                    "user_input": input,
                },
                "_meta": {"progressToken": format!("zf-{agent}")},
            }}),
        )?;
        let result = session.wait(2, until, cancel, progress)?;
        let text = result["content"]
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        if result["isError"].as_bool().unwrap_or(false) {
            return Err(StoreError::Invalid(format!("aislang: {}", text.trim())));
        }
        let reply = final_reply(&text);
        // The runtime reports these as the agent's reply, not as an error.
        let lower = reply.to_lowercase();
        if lower.starts_with("budget exceeded") || lower.starts_with("daily budget exceeded") {
            return Err(StoreError::Invalid(format!(
                "aiSlang stopped the agent: {reply}. Raise the budget in {PROJECT_FILE} or wait until tomorrow."
            )));
        }
        if lower.starts_with("max tool calls exceeded") {
            return Err(StoreError::Invalid(
                "the agent used all its tool calls without answering".into(),
            ));
        }
        Ok(reply.to_string())
    }

    fn describe(&self) -> Value {
        json!({"runner": "aislang", "version": self.version(), "project": self.project.join(PROJECT_FILE), "litellm": self.litellm_url})
    }
}

#[cfg(test)]
mod tests {
    use super::final_reply;

    #[test]
    fn the_last_reply_is_taken_from_a_transcript() {
        let transcript = "▸ power\n{\"a\":1}\n── final reply ──\n{\"a\":1}\n";
        assert_eq!(final_reply(transcript), "{\"a\":1}");
        assert_eq!(final_reply("  {\"b\":2} "), "{\"b\":2}");
    }

    /// A program that speaks as `aislang mcp-serve --stdio` does, as far as the runner goes:
    /// it answers `initialize`, then a tool call with a log line, a progress note and a
    /// transcript. `reply` is the agent's final reply inside that transcript.
    #[cfg(unix)]
    fn fake_aislang(dir: &std::path::Path, reply: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let transcript =
            serde_json::to_string(&format!("▸ power\nworking\n── final reply ──\n{reply}"))
                .unwrap();
        let script = format!(
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "aislang 0.0.0-test"; exit 0; fi
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":"2024-11-05","capabilities":{{}},"serverInfo":{{"name":"fake","version":"0"}}}}}}' ;;
    *'"method":"tools/call"'*)
      printf '%s\n' 'a log line that is not JSON'
      printf '%s\n' '{{"jsonrpc":"2.0","method":"notifications/progress","params":{{"progressToken":"zf-power","progress":1,"message":"calling zipflight__metric_stats"}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"content":[{{"type":"text","text":{transcript}}}],"isError":false}}}}' ;;
  esac
done
"#
        );
        let path = dir.join("aislang");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn the_program_the_user_chose_is_used() {
        use super::{AislangRunner, find_aislang};
        let dir = std::env::temp_dir().join(format!("zf-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = fake_aislang(&dir, "{}");
        // A file that may not be run is no program.
        let plain = dir.join("notes.txt");
        std::fs::write(&plain, "x").unwrap();
        assert!(super::runnable(&program));
        assert!(!super::runnable(&plain));
        assert!(!super::runnable(&dir));
        if std::env::var_os("ZF_AISLANG").is_none() {
            assert_eq!(find_aislang(Some(&program)), program);
            let runner = AislangRunner::new(&dir).with_program(Some(&program));
            assert_eq!(runner.version().as_deref(), Some("aislang 0.0.0-test"));
            // Nothing chosen: whatever the search finds, it is a program or the bare name.
            let found = find_aislang(None);
            assert!(found == std::path::Path::new("aislang") || super::runnable(&found));
        }
        // A folder that is not there is not named in the message; a wrong one is.
        let missing = AislangRunner::new(&dir.join("nowhere")).preflight(None);
        assert!(
            missing[0].contains("not set up on this computer"),
            "{missing:?}"
        );
        assert!(!missing[0].contains("nowhere"), "{missing:?}");
        let wrong = AislangRunner::new(&dir).preflight(None);
        assert!(
            wrong[0].contains("There is no flight_analysis.ais"),
            "{wrong:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn folders_closed_to_others_are_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("zf-closed-{}", std::process::id()));
        let library = dir.join("home/library");
        std::fs::create_dir_all(&library).unwrap();
        let mode = |path: &std::path::Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        mode(&dir, 0o755);
        mode(&library, 0o755);
        mode(&dir.join("home"), 0o750);
        // Only what is under the test's own folder: the temporary folder may be closed itself.
        let inside = |library: &std::path::Path| -> Vec<std::path::PathBuf> {
            super::closed_to_others(library)
                .into_iter()
                .filter(|d| d.starts_with(&dir))
                .collect()
        };
        assert_eq!(inside(&library), vec![dir.join("home")]);
        let text = super::unreachable_library(&library);
        assert!(text.contains("chmod o+x"), "{text}");
        assert!(
            text.contains(&dir.join("home").display().to_string()),
            "{text}"
        );
        mode(&dir.join("home"), 0o751);
        assert!(inside(&library).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_turn_is_one_tool_call_to_aislang() {
        use super::{AislangRunner, PROJECT_FILE};
        use crate::analysis::AgentRunner;
        use zf_model::CancelToken;

        let dir = std::env::temp_dir().join(format!("zf-aislang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(PROJECT_FILE), "").unwrap();

        let mut runner = AislangRunner::new(&dir);
        runner.binary = fake_aislang(&dir, r#"{"group":"power"}"#);
        assert_eq!(runner.version().as_deref(), Some("aislang 0.0.0-test"));
        let mut notes = Vec::new();
        let reply = runner
            .run("power", "{}", &mut |n| notes.push(n), &CancelToken::new())
            .unwrap();
        assert_eq!(reply, r#"{"group":"power"}"#);
        assert!(
            notes.iter().any(|n| n.contains("metric_stats")),
            "{notes:?}"
        );

        // What the runtime says in place of a reply when the budget is spent is an error here.
        runner.binary = fake_aislang(&dir, "budget exceeded: run cap of $2.00 reached");
        let err = runner
            .run("power", "{}", &mut |_| {}, &CancelToken::new())
            .unwrap_err();
        assert!(err.to_string().contains("Raise the budget"), "{err}");

        // The link to the library is made, moved, and never put over a real folder.
        let (first, second) = (dir.join("lib-a"), dir.join("lib-b"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        runner.link_library(&first).unwrap();
        runner.link_library(&second).unwrap();
        let link = dir.join(super::LIBRARY_LINK);
        assert_eq!(
            std::fs::canonicalize(&link).unwrap(),
            std::fs::canonicalize(&second).unwrap()
        );
        std::fs::remove_file(&link).unwrap();
        std::fs::create_dir(&link).unwrap();
        assert!(runner.link_library(&first).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
