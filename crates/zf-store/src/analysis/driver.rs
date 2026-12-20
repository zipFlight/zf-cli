// SPDX-License-Identifier: AGPL-3.0-or-later
//! One analysis of one flight, from request to stored record.
//!
//! ZipFlight is the driver and aiSlang the reasoning. The driver asks one specialist agent
//! per group of telemetry, each with that group's prepared digest; checks what every reply
//! cites against the log; then hands the checked reports to the Analyzer agent, whose context
//! therefore holds summaries only, never telemetry or another agent's working. Its report is
//! checked the same way and stored beside the flight.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zf_model::CancelToken;

use super::data::{ANALYSIS_DIR, FlightData};
use super::groups::{self, Group};
use super::report::{AnalysisReport, GroupReport, check_statements, parse};
use crate::error::{Result, StoreError};

pub const RECORD_SCHEMA: &str = "zipflight.analysis/1";
/// The whole of the Analyzer's task, as the request states it.
pub const ANALYZER_TASK: &str = "Analyse telemetry of the flight.";
pub const ANALYZER_AGENT: &str = "analyzer";

/// Something that can run one agent turn: a label and a request in, the reply out.
pub trait AgentRunner: Sync {
    fn run(
        &self,
        agent: &str,
        input: &str,
        progress: &mut dyn FnMut(String),
        cancel: &CancelToken,
    ) -> Result<String>;
    /// What ran, for the record.
    fn describe(&self) -> Value;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnalysisOptions {
    /// Only these groups; all when empty.
    pub groups: Vec<String>,
    /// How many specialists run at once.
    pub parallel: usize,
}

impl Default for AnalysisOptions {
    fn default() -> Self {
        AnalysisOptions {
            groups: Vec::new(),
            parallel: 3,
        }
    }
}

/// Everything read from the library before the agents run. Made by `Library::plan_analysis`.
#[derive(Debug, Clone)]
pub struct AnalysisPlan {
    pub flight_id: String,
    pub flight_dir: PathBuf,
    /// What every agent is told about the flight.
    pub flight: Value,
    /// The last analysis of an earlier flight of the same vehicle, when there is one with a
    /// recommendation, and what changed in the parameters since.
    pub previous: Option<Value>,
    pub groups: Vec<&'static Group>,
    pub parallel: usize,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Counts {
    pub total: usize,
    pub confirmed: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupOutcome {
    pub group: String,
    pub title: String,
    pub seconds: f64,
    #[serde(default)]
    pub report: Option<GroupReport>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub citations: Counts,
    /// True when the first reply did not fit the schema and a second turn put it right.
    #[serde(default)]
    pub repaired: bool,
}

/// An analysis as it is stored: `<flight>/analysis/<id>.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnalysisRecord {
    pub schema: String,
    pub id: String,
    pub flight_id: String,
    pub created_utc: String,
    /// `complete`, `partial` (some group failed), `failed` or `cancelled`.
    pub status: String,
    pub seconds: f64,
    pub runner: Value,
    pub groups: Vec<GroupOutcome>,
    #[serde(default)]
    pub report: Option<AnalysisReport>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub citations: Counts,
    #[serde(default)]
    pub previous: Option<Value>,
}

/// What a run tells while it works.
#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    /// A group's id, or `analyzer`.
    pub stage: String,
    /// `running`, `note`, `done` or `failed`.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Now, as `(id, text)`: `20261220T184012Z` and `2026-12-20 18:40:12`.
pub fn utc_now() -> (String, String) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rest) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Days since 1970 to a date: the civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, mi, s) = (rest / 3600, rest % 3600 / 60, rest % 60);
    (
        format!("{y:04}{m:02}{d:02}T{h:02}{mi:02}{s:02}Z"),
        format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}"),
    )
}

/// The request a specialist gets: what it answers for, the flight, and its group's digest.
pub fn group_request(plan: &AnalysisPlan, group: &Group, digest: &Value) -> Value {
    json!({
        "task": "analyse_group",
        "group": group.id,
        "title": group.title,
        "covers": group.covers,
        "flight": plan.flight,
        "digest": digest,
        "reply_with": "one GroupReport JSON object and nothing else",
    })
}

/// The request the Analyzer gets: the task, the flight, the checked reports of the groups and
/// the previous recommendation. No telemetry.
pub fn analyzer_request(plan: &AnalysisPlan, outcomes: &[GroupOutcome]) -> Value {
    json!({
        "task": ANALYZER_TASK,
        "flight": plan.flight,
        "group_reports": outcomes.iter().filter_map(|o| o.report.as_ref()).collect::<Vec<_>>(),
        "groups_without_report": outcomes.iter().filter(|o| o.report.is_none())
            .map(|o| json!({"group": o.group, "why": o.error})).collect::<Vec<_>>(),
        "previous_recommendation": plan.previous,
        "reply_with": "one AnalysisReport JSON object and nothing else",
    })
}

/// Runs an agent until its reply fits `T`: the reply itself, or one more turn in which the
/// agent is shown what was wrong. Returns the parsed reply and whether it needed that turn.
fn ask<T: serde::de::DeserializeOwned>(
    runner: &dyn AgentRunner,
    agent: &str,
    request: &Value,
    progress: &mut dyn FnMut(String),
    cancel: &CancelToken,
) -> Result<(T, bool)> {
    let reply = runner.run(agent, &request.to_string(), progress, cancel)?;
    let wrong = match parse::<T>(&reply) {
        Ok(parsed) => return Ok((parsed, false)),
        Err(err) => err.to_string(),
    };
    progress(format!(
        "reply did not fit the schema ({wrong}); asking once more"
    ));
    // Each turn is a fresh session, so the agent is given its own reply back to mend.
    let kept: String = reply.chars().take(24_000).collect();
    let repair = json!({
        "task": "repair_reply",
        "problem": wrong,
        "your_reply": kept,
        "original_request": request,
        "reply_with": "the same content as one JSON object that fits the schema, and nothing else",
    });
    let second = runner.run(agent, &repair.to_string(), progress, cancel)?;
    parse::<T>(&second).map(|parsed| (parsed, true))
}

fn run_group(
    plan: &AnalysisPlan,
    group: &'static Group,
    runner: &dyn AgentRunner,
    progress: &mut dyn FnMut(String),
    cancel: &CancelToken,
) -> GroupOutcome {
    let started = Instant::now();
    let mut outcome = GroupOutcome {
        group: group.id.to_string(),
        title: group.title.to_string(),
        ..GroupOutcome::default()
    };
    let result = (|| -> Result<(GroupReport, bool, Counts)> {
        let flight = FlightData::open(&plan.flight_dir)?;
        let digest = groups::digest(&flight, group)?;
        let (mut report, repaired) = ask::<GroupReport>(
            runner,
            group.id,
            &group_request(plan, group, &digest),
            progress,
            cancel,
        )?;
        report.group = group.id.to_string();
        let (total, confirmed) = check_statements(&flight, &mut report.findings);
        Ok((report, repaired, Counts { total, confirmed }))
    })();
    match result {
        Ok((report, repaired, citations)) => {
            outcome.report = Some(report);
            outcome.repaired = repaired;
            outcome.citations = citations;
        }
        Err(err) => outcome.error = Some(err.to_string()),
    }
    outcome.seconds = started.elapsed().as_secs_f64();
    outcome
}

/// The long part: asks the specialists, several at a time, then the Analyzer, and writes the
/// record beside the flight. Needs no catalog, so the app stays usable meanwhile. Fails only
/// when nothing could be written; what went wrong with the agents is in the record.
pub fn run_analysis(
    plan: &AnalysisPlan,
    runner: &dyn AgentRunner,
    progress: &mut dyn FnMut(Progress),
    cancel: &CancelToken,
) -> Result<AnalysisRecord> {
    let started = Instant::now();
    let (id, created_utc) = utc_now();
    let next = AtomicUsize::new(0);
    let outcomes: Mutex<Vec<Option<GroupOutcome>>> = Mutex::new(vec![None; plan.groups.len()]);
    let (sender, receiver) = mpsc::channel::<Progress>();
    std::thread::scope(|scope| {
        for _ in 0..plan.parallel.clamp(1, 8).min(plan.groups.len().max(1)) {
            let sender = sender.clone();
            let (next, outcomes) = (&next, &outcomes);
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(group) = plan.groups.get(index) else {
                        break;
                    };
                    if cancel.is_cancelled() {
                        break;
                    }
                    let stage = group.id.to_string();
                    let _ = sender.send(Progress {
                        stage: stage.clone(),
                        state: "running".into(),
                        note: None,
                    });
                    let mut note = |text: String| {
                        let _ = sender.send(Progress {
                            stage: stage.clone(),
                            state: "note".into(),
                            note: Some(text),
                        });
                    };
                    let outcome = run_group(plan, group, runner, &mut note, cancel);
                    let _ = sender.send(Progress {
                        stage: stage.clone(),
                        state: if outcome.report.is_some() {
                            "done"
                        } else {
                            "failed"
                        }
                        .into(),
                        note: outcome.error.clone(),
                    });
                    if let Ok(mut all) = outcomes.lock() {
                        all[index] = Some(outcome);
                    }
                }
            });
        }
        drop(sender);
        for event in receiver {
            progress(event);
        }
    });
    let groups: Vec<GroupOutcome> = outcomes
        .into_inner()
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();

    let mut record = AnalysisRecord {
        schema: RECORD_SCHEMA.to_string(),
        id,
        flight_id: plan.flight_id.clone(),
        created_utc,
        runner: runner.describe(),
        previous: plan.previous.clone(),
        ..AnalysisRecord::default()
    };
    let reported = groups.iter().filter(|g| g.report.is_some()).count();
    if cancel.is_cancelled() {
        record.status = "cancelled".into();
    } else if reported == 0 {
        record.status = "failed".into();
        record.error = Some(match groups.first().and_then(|g| g.error.clone()) {
            Some(first) => format!("No group could be analysed. The first reason: {first}"),
            None => "No group could be analysed.".into(),
        });
    } else {
        progress(Progress {
            stage: ANALYZER_AGENT.into(),
            state: "running".into(),
            note: None,
        });
        let asked = {
            let mut note = |text: String| {
                progress(Progress {
                    stage: ANALYZER_AGENT.into(),
                    state: "note".into(),
                    note: Some(text),
                })
            };
            ask::<AnalysisReport>(
                runner,
                ANALYZER_AGENT,
                &analyzer_request(plan, &groups),
                &mut note,
                cancel,
            )
        };
        match asked {
            Ok((mut report, _)) => {
                let flight = FlightData::open(&plan.flight_dir)?;
                let (total, confirmed) = report.check(&flight);
                record.citations = Counts { total, confirmed };
                record.report = Some(report);
                record.status = if reported == plan.groups.len() {
                    "complete"
                } else {
                    "partial"
                }
                .into();
                progress(Progress {
                    stage: ANALYZER_AGENT.into(),
                    state: "done".into(),
                    note: None,
                });
            }
            Err(err) => {
                record.status = if cancel.is_cancelled() {
                    "cancelled"
                } else {
                    "failed"
                }
                .into();
                record.error = Some(format!("The Analyzer gave no usable report: {err}"));
                progress(Progress {
                    stage: ANALYZER_AGENT.into(),
                    state: "failed".into(),
                    note: record.error.clone(),
                });
            }
        }
    }
    record.groups = groups;
    record.seconds = started.elapsed().as_secs_f64();
    if record.status != "cancelled" {
        save(&plan.flight_dir, &record)?;
    }
    Ok(record)
}

fn save(flight_dir: &Path, record: &AnalysisRecord) -> Result<()> {
    let dir = flight_dir.join(ANALYSIS_DIR);
    std::fs::create_dir_all(&dir)?;
    // Written under another name first: a reader never sees half a record.
    let (part, path) = (
        dir.join(format!("{}.json.part", record.id)),
        dir.join(format!("{}.json", record.id)),
    );
    std::fs::write(
        &part,
        serde_json::to_vec_pretty(record).map_err(|e| StoreError::Invalid(e.to_string()))?,
    )?;
    std::fs::rename(part, path)?;
    Ok(())
}

/// The ids of a flight's stored analyses, newest first.
pub fn record_ids(flight_dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(flight_dir.join(ANALYSIS_DIR))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".json").map(str::to_string))
        .filter(|stem| {
            stem.len() == 16 && stem.ends_with('Z') && stem.as_bytes()[0].is_ascii_digit()
        })
        .collect();
    ids.sort_by(|a, b| b.cmp(a));
    ids
}

/// A stored analysis; the newest when no id is given.
pub fn load_record(flight_dir: &Path, id: Option<&str>) -> Result<Option<AnalysisRecord>> {
    let id = match id {
        Some(id) if id.chars().all(|c| c.is_ascii_alphanumeric()) => id.to_string(),
        Some(id) => {
            return Err(StoreError::Invalid(format!(
                "`{id}` is not the id of an analysis"
            )));
        }
        None => match record_ids(flight_dir).into_iter().next() {
            Some(newest) => newest,
            None => return Ok(None),
        },
    };
    let path = flight_dir.join(ANALYSIS_DIR).join(format!("{id}.json"));
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|err| StoreError::Invalid(format!("{}: {err}", path.display()))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Stands in for the agents without any model: it turns each digest's crossed limits into
/// findings and repeats them as the report. For tests, and for trying the app's side of an
/// analysis (requests, checks, storage, the panel) before aiSlang is set up. It reasons about
/// nothing and says so in what it writes.
pub struct MockRunner;

impl AgentRunner for MockRunner {
    fn run(
        &self,
        agent: &str,
        input: &str,
        progress: &mut dyn FnMut(String),
        _cancel: &CancelToken,
    ) -> Result<String> {
        let request: Value =
            serde_json::from_str(input).map_err(|e| StoreError::Invalid(e.to_string()))?;
        progress(format!("stand-in for {agent}"));
        if agent != ANALYZER_AGENT {
            let digest = &request["digest"];
            let mut findings = Vec::new();
            for check in digest["checks"].as_array().into_iter().flatten() {
                let Some(span) = check["longest"].as_array().and_then(|l| l.first()) else {
                    continue;
                };
                findings.push(json!({
                    "statement": format!("{} was {} for {} s in all: {}.", check["metric"].as_str().unwrap_or(""), check["condition"].as_str().unwrap_or(""), check["total_s"], check["means"].as_str().unwrap_or("")),
                    "severity": "medium", "confidence": "low",
                    "citations": [{"kind": "metric", "metric": check["metric"], "min": span["min"], "max": span["max"], "start_s": span["start_s"], "end_s": span["end_s"]}],
                }));
            }
            for event in digest["events"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|e| e["severity"].as_i64().unwrap_or(0) >= 2)
                .take(2)
            {
                findings.push(json!({
                    "statement": format!("The log has: {}.", event["text"].as_str().unwrap_or("an event")),
                    "severity": "high", "confidence": "high",
                    "citations": [{"kind": "event", "text": event["text"], "start_s": event["t_s"]}],
                }));
            }
            return Ok(json!({
                "group": request["group"], "status": if findings.is_empty() { "ok" } else { "anomalies" },
                "summary": "Stand-in report: limits crossed in the digest, listed without reasoning.",
                "findings": findings, "data_gaps": [], "questions": [],
            })
            .to_string());
        }
        let all: Vec<Value> = request["group_reports"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|g| g["findings"].as_array().cloned().unwrap_or_default())
            .collect();
        let (events, metrics): (Vec<Value>, Vec<Value>) = all
            .into_iter()
            .partition(|f| f["citations"][0]["kind"] == "event");
        Ok(json!({
            "verdict": if events.is_empty() && metrics.is_empty() { "no_problem" } else { "inconclusive" },
            "headline": "Stand-in report: no model has looked at this flight.",
            "problem": events.iter().take(3).collect::<Vec<_>>(),
            "manifestation": metrics.iter().take(4).collect::<Vec<_>>(),
            "root_cause": [{"statement": "Not determined: the stand-in does not reason.", "citations": [], "confidence": "low"}],
            "previous_recommendation": {"provided": !request["previous_recommendation"].is_null(), "outcome": if request["previous_recommendation"].is_null() { "none" } else { "cannot_tell" }, "statements": []},
            "recommendations": [{"action": "Run the analysis with aiSlang to get a root cause and a recommendation.", "kind": "procedure", "rationale": "This report was made without a model."}],
            "other_findings": metrics.iter().skip(4).take(6).collect::<Vec<_>>(),
            "data_gaps": [],
        })
        .to_string())
    }

    fn describe(&self) -> Value {
        json!({"runner": "stand-in", "note": "no model was used"})
    }
}
