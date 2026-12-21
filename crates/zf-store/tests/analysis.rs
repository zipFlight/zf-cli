// SPDX-License-Identifier: AGPL-3.0-or-later
//! The flight analysis without a model: a synthetic log with a known fault is imported, and
//! the telemetry tools, the citation check, the MCP server and the driver are run over it.
//! Also checks that the aiSlang project in `analysis/` names what the code expects.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use serde_json::{Value, json};
use zf_ingest::CancelToken;
use zf_store::analysis::{
    self, AgentRunner, AnalysisOptions, Citation, FlightData, GroupReport, MockRunner, groups, mcp,
    report, tools,
};
use zf_store::{ImportOptions, Library};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("zf-analysis-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- a minimal DataFlash writer ------------------------------------------------------------

struct Log(Vec<u8>);

impl Log {
    fn new() -> Self {
        let mut log = Log(Vec::new());
        log.fmt(0x80, "FMT", 89, "BBnNZ", "Type,Length,Name,Format,Columns");
        log
    }
    fn text(&mut self, s: &str, width: usize) -> &mut Self {
        let mut bytes = s.as_bytes().to_vec();
        bytes.resize(width, 0);
        self.0.extend(bytes);
        self
    }
    fn head(&mut self, id: u8) -> &mut Self {
        self.0.extend([0xA3, 0x95, id]);
        self
    }
    fn put<const N: usize>(&mut self, bytes: [u8; N]) -> &mut Self {
        self.0.extend(bytes);
        self
    }
    fn floats(&mut self, values: &[f32]) -> &mut Self {
        for v in values {
            self.0.extend(v.to_le_bytes());
        }
        self
    }
    fn fmt(&mut self, id: u8, name: &str, len: u8, format: &str, columns: &str) {
        self.head(0x80)
            .put([id, len])
            .text(name, 4)
            .text(format, 16)
            .text(columns, 64);
    }
}

/// Seconds the vibration fault lasts from and to, on the replay clock.
const FAULT: (f64, f64) = (20.0, 30.0);
const LENGTH_S: u64 = 60;

/// A minute at 10 Hz. Armed from 2 s to 58 s. Between 20 s and 30 s the X axis vibrates at
/// 45 m/s/s (12 otherwise) and roll swings 14 degrees around what is asked. `gyro_filter`
/// lets two flights of the same craft differ in their parameters.
fn faulty_flight(gyro_filter: f32) -> Vec<u8> {
    let mut log = Log::new();
    log.fmt(10, "MSG", 3 + 8 + 64, "QZ", "TimeUS,Message");
    log.fmt(11, "PARM", 3 + 8 + 16 + 4, "QNf", "TimeUS,Name,Value");
    log.fmt(
        12,
        "VIBE",
        3 + 8 + 16,
        "Qffff",
        "TimeUS,VibeX,VibeY,VibeZ,Clip",
    );
    log.fmt(
        13,
        "ATT",
        3 + 8 + 16,
        "Qffff",
        "TimeUS,DesRoll,Roll,DesPitch,Pitch",
    );
    log.fmt(14, "CTUN", 3 + 8 + 4, "Qf", "TimeUS,ThO");
    log.fmt(16, "EV", 3 + 8 + 1, "QB", "TimeUS,Id");
    log.fmt(17, "ERR", 3 + 8 + 1 + 1, "QBB", "TimeUS,Subsys,ECode");

    let t0: u64 = 60_000_000;
    for text in [
        "ArduCopter V4.7.0 (1511f271)",
        "MatekH743 001C003B 32335106 35363935",
        "Frame: QUAD/X",
    ] {
        log.head(10).put(t0.to_le_bytes()).text(text, 64);
    }
    for (name, value) in [
        ("INS_GYRO_FILTER", gyro_filter),
        ("INS_HNTCH_ENABLE", 0.0),
        ("FRAME_CLASS", 1.0),
    ] {
        log.head(11)
            .put(t0.to_le_bytes())
            .text(name, 16)
            .put(value.to_le_bytes());
    }
    for tenth in 0..LENGTH_S * 10 {
        let t = t0 + tenth * 100_000;
        let s = tenth as f64 / 10.0;
        if tenth == 20 {
            log.head(16).put(t.to_le_bytes()).put([10]); // armed
        }
        if tenth == 580 {
            log.head(16).put(t.to_le_bytes()).put([11]); // disarmed
        }
        if tenth == 250 {
            log.head(17).put(t.to_le_bytes()).put([16, 2]); // EKF check: bad variance
        }
        let fault = s >= FAULT.0 && s < FAULT.1;
        let wobble = (s * 1.7).sin() as f32;
        let vibe_x = if fault { 45.0 + wobble } else { 12.0 + wobble };
        log.head(12)
            .put(t.to_le_bytes())
            .floats(&[vibe_x, 9.0 + wobble, 14.0 + wobble, 0.0]);
        let roll = if fault {
            14.0 * (s * 6.0).sin() as f32
        } else {
            wobble
        };
        log.head(13)
            .put(t.to_le_bytes())
            .floats(&[0.0, roll, 0.0, wobble * 0.5]);
        log.head(14)
            .put(t.to_le_bytes())
            .floats(&[0.35 + 0.02 * wobble]);
    }
    log.0
}

/// A library with the faulty flight in it, dated so that flights can be put in order.
fn library_with(root: &Path, name: &str, day: i64, gyro_filter: f32) -> (Library, String) {
    let file = root.join(format!("{name}.BIN"));
    std::fs::write(&file, faulty_flight(gyro_filter)).unwrap();
    let mut lib = Library::open(&root.join("library")).unwrap();
    let options = ImportOptions {
        // 2026-12-01 plus `day` days, at noon.
        date_unix_us: Some((1_796_126_400 + day * 86_400) * 1_000_000),
        ..ImportOptions::default()
    };
    let id = lib
        .import_log(&file, &options, &CancelToken::new())
        .unwrap()
        .flight_id;
    (lib, id)
}

fn flight_of(lib: &Library, id: &str) -> FlightData {
    lib.write_analysis_context(id).unwrap();
    FlightData::open(&lib.flight_dir(id).unwrap()).unwrap()
}

fn metric_citation(metric: &str, min: f64, max: f64, start: f64, end: f64) -> Citation {
    serde_json::from_value(json!({"kind": "metric", "metric": metric, "min": min, "max": max, "start_s": start, "end_s": end})).unwrap()
}

#[test]
fn the_tools_find_the_fault() {
    let dir = Scratch::new("tools");
    let (lib, id) = library_with(&dir.0, "a", 0, 20.0);
    let flight = flight_of(&lib, &id);

    assert_eq!(flight.armed(), vec![(2.0, 58.0)]);

    let stats = tools::call(
        &flight,
        "metric_stats",
        &json!({"metrics": ["VIBE.VibeX"], "start_s": 21, "end_s": 29}),
    )
    .unwrap();
    let vibe = &stats["stats"][0];
    assert!(vibe["min"].as_f64().unwrap() >= 44.0, "{stats}");
    assert!(vibe["max"].as_f64().unwrap() <= 46.0, "{stats}");

    let found = tools::call(
        &flight,
        "find_intervals",
        &json!({"metric": "VIBE.VibeX", "above": 30}),
    )
    .unwrap();
    let spans = found["intervals"].as_array().unwrap();
    assert_eq!(spans.len(), 1, "{found}");
    assert!(
        (spans[0]["start_s"].as_f64().unwrap() - FAULT.0).abs() < 0.3,
        "{found}"
    );
    assert!(
        (spans[0]["end_s"].as_f64().unwrap() - FAULT.1).abs() < 0.3,
        "{found}"
    );

    // A derived metric: what is asked minus what is.
    let error = tools::call(
        &flight,
        "metric_stats",
        &json!({"metrics": ["DRV.RollErr"], "start_s": 20, "end_s": 30}),
    )
    .unwrap();
    assert!(error["stats"][0]["max"].as_f64().unwrap() > 12.0, "{error}");

    // The swing of the roll shows as one peak just under 1 Hz (six radians a second).
    let spectrum = tools::call(
        &flight,
        "spectrum",
        &json!({"metric": "ATT.Roll", "start_s": 20, "end_s": 30}),
    )
    .unwrap();
    let peak = spectrum["peaks"][0]["hz"].as_f64().unwrap();
    assert!(
        (peak - 6.0 / std::f64::consts::TAU).abs() < 0.15,
        "{spectrum}"
    );

    let params = tools::call(&flight, "params", &json!({"names": ["INS_GYRO_FILTER"]})).unwrap();
    assert_eq!(params["params"]["INS_GYRO_FILTER"], json!(20.0), "{params}");

    // One unknown metric among several does not cost the answer for the others.
    let mixed = tools::call(
        &flight,
        "metric_stats",
        &json!({"metrics": ["NOPE.X", "VIBE.VibeX"]}),
    )
    .unwrap();
    assert!(mixed["stats"][0]["error"].is_string(), "{mixed}");
    assert!(mixed["stats"][1]["max"].is_number(), "{mixed}");
    assert!(tools::call(&flight, "metric_series", &json!({"metric": "NOPE.X"})).is_err());
    assert!(tools::call(&flight, "no_such_tool", &json!({})).is_err());
}

#[test]
fn a_digest_lists_the_crossed_limit_with_its_span() {
    let dir = Scratch::new("digest");
    let (lib, id) = library_with(&dir.0, "a", 0, 20.0);
    let flight = flight_of(&lib, &id);
    let digest = groups::digest(&flight, groups::find("vibration").unwrap()).unwrap();
    let crossed: Vec<&Value> = digest["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["metric"] == "VIBE.VibeX")
        .collect();
    assert!(!crossed.is_empty(), "{digest}");
    let span = &crossed[0]["longest"][0];
    assert!(
        (span["start_s"].as_f64().unwrap() - FAULT.0).abs() < 0.3,
        "{digest}"
    );
    // What the log does not have is said, so that an agent does not ask for it.
    let missing = digest["not_in_this_flight"].to_string();
    assert!(missing.contains("IMU.AccX"), "{digest}");
    // The digest is what a specialist's context holds: it must stay small.
    assert!(digest.to_string().len() < 40_000);
}

#[test]
fn citations_are_checked_against_the_log() {
    let dir = Scratch::new("cite");
    let (lib, id) = library_with(&dir.0, "a", 0, 20.0);
    let flight = flight_of(&lib, &id);

    let mut right = metric_citation("VIBE.VibeX", 44.0, 46.0, 21.0, 29.0);
    report::check_citation(&flight, &mut right);
    assert!(right.checked.as_ref().unwrap().ok, "{:?}", right.checked);

    // The same claim about a span where nothing happened.
    let mut wrong = metric_citation("VIBE.VibeX", 44.0, 46.0, 40.0, 50.0);
    report::check_citation(&flight, &mut wrong);
    let checked = wrong.checked.unwrap();
    assert!(!checked.ok);
    assert!(checked.max.unwrap() < 14.0, "{checked:?}");

    let mut unknown = metric_citation("VIBE.Nope", 1.0, 2.0, 0.0, 10.0);
    report::check_citation(&flight, &mut unknown);
    assert!(!unknown.checked.unwrap().ok);

    let mut param: Citation =
        serde_json::from_value(json!({"kind": "param", "name": "INS_GYRO_FILTER", "value": 20}))
            .unwrap();
    report::check_citation(&flight, &mut param);
    assert!(param.checked.unwrap().ok);
    let mut param: Citation =
        serde_json::from_value(json!({"kind": "param", "name": "INS_GYRO_FILTER", "value": 80}))
            .unwrap();
    report::check_citation(&flight, &mut param);
    assert!(!param.checked.unwrap().ok);

    // An event is found by its time and a word of its text.
    let events = tools::call(&flight, "events", &json!({"min_severity": 2})).unwrap();
    let event = &events["events"][0];
    let mut cited: Citation = serde_json::from_value(
        json!({"kind": "event", "text": event["text"], "start_s": event["t_s"]}),
    )
    .unwrap();
    report::check_citation(&flight, &mut cited);
    assert!(cited.checked.unwrap().ok, "{events}");
    let mut elsewhere: Citation =
        serde_json::from_value(json!({"kind": "event", "text": event["text"], "start_s": 50}))
            .unwrap();
    report::check_citation(&flight, &mut elsewhere);
    assert!(!elsewhere.checked.unwrap().ok);
}

#[test]
fn a_reply_is_read_leniently_but_must_fit() {
    // Words and a code fence around the object, times as m:ss, numbers as text.
    let reply = "Here is my report:\n```json\n{\"group\": \"vibration\", \"status\": \"anomalies\", \"summary\": \"s\", \"findings\": [{\"statement\": \"x\", \"citations\": [{\"kind\": \"metric\", \"metric\": \"VIBE.VibeX\", \"min\": \"44 m/s/s\", \"max\": 46, \"start\": \"0:21\", \"end\": \"0:29\"}]}]}\n```\nDone.";
    let parsed: GroupReport = report::parse(reply).unwrap();
    let citation = &parsed.findings[0].citations[0];
    assert_eq!(citation.min, Some(44.0));
    assert_eq!(citation.start_s, Some(21.0));
    assert_eq!(citation.end_s, Some(29.0));

    assert!(report::parse::<GroupReport>("I could not analyse this.").is_err());
    // An object that is not a report.
    assert!(report::parse::<GroupReport>("{\"hello\": 1}").is_err());
}

#[test]
fn the_mcp_server_answers_for_a_flight() {
    let dir = Scratch::new("mcp");
    let (lib, id) = library_with(&dir.0, "a", 0, 20.0);
    lib.write_analysis_context(&id).unwrap();
    let root = lib.root().to_path_buf();
    // The server reads files only: it must work while the app holds the catalog.
    let asks = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "metric_stats", "arguments": {"flight_id": id, "metrics": ["VIBE.VibeX"], "start_s": 21, "end_s": 29}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "metric_stats", "arguments": {"flight_id": "../../etc", "metrics": ["VIBE.VibeX"]}}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "no/such"}),
    ];
    let input: String = asks.iter().map(|a| format!("{a}\n")).collect();
    let mut output = Vec::new();
    mcp::serve(&root, Cursor::new(input), &mut output).unwrap();
    let replies: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    // The notification gets no reply.
    assert_eq!(replies.len(), 5);
    let by_id = |n: u64| replies.iter().find(|r| r["id"] == n).unwrap();
    assert_eq!(by_id(1)["result"]["protocolVersion"], "2024-11-05");
    let listed = by_id(2)["result"]["tools"].as_array().unwrap();
    assert_eq!(listed.len(), tools::catalog().len());
    for tool in listed {
        let required = tool["inputSchema"]["required"].to_string();
        assert!(required.contains("flight_id"), "{tool}");
    }
    assert_eq!(by_id(3)["result"]["isError"], false);
    let text = by_id(3)["result"]["content"][0]["text"].as_str().unwrap();
    let stats: Value = serde_json::from_str(text).unwrap();
    assert!(stats["stats"][0]["max"].as_f64().unwrap() > 44.0);
    assert_eq!(by_id(4)["result"]["isError"], true);
    assert_eq!(by_id(5)["error"]["code"], -32601);
}

#[test]
fn an_analysis_is_made_checked_and_stored() {
    let dir = Scratch::new("run");
    let (lib, id) = library_with(&dir.0, "a", 0, 20.0);
    let plan = lib.plan_analysis(&id, &AnalysisOptions::default()).unwrap();
    assert_eq!(plan.groups.len(), groups::GROUPS.len());
    assert!(plan.previous.is_none());
    // The catalog is not needed while the agents run.
    drop(lib);

    let mut stages = Vec::new();
    let record = analysis::run_analysis(
        &plan,
        &MockRunner,
        &mut |p| stages.push((p.stage, p.state)),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(record.status, "complete");
    assert_eq!(record.groups.len(), groups::GROUPS.len());
    let report = record.report.as_ref().unwrap();
    // The stand-in cites the crossed limits; every one of them is in the log.
    assert!(record.citations.total >= 2, "{:?}", record.citations);
    assert_eq!(record.citations.confirmed, record.citations.total);
    let cited: Vec<&Citation> = report
        .manifestation
        .iter()
        .chain(&report.problem)
        .flat_map(|s| &s.citations)
        .collect();
    assert!(
        cited
            .iter()
            .any(|c| c.metric.as_deref() == Some("VIBE.VibeX"))
    );
    assert!(
        cited
            .iter()
            .all(|c| c.checked.as_ref().is_some_and(|k| k.ok))
    );
    // A statement without a citation is marked, not dropped.
    assert!(report.root_cause[0].uncited);
    assert!(stages.contains(&("analyzer".to_string(), "done".to_string())));
    assert!(stages.contains(&("vibration".to_string(), "running".to_string())));

    let stored = analysis::load_record(&plan.flight_dir, None)
        .unwrap()
        .unwrap();
    assert_eq!(stored.id, record.id);
    assert_eq!(
        analysis::record_ids(&plan.flight_dir),
        vec![record.id.clone()]
    );
    assert!(analysis::load_record(&plan.flight_dir, Some("../x")).is_err());
}

#[test]
fn the_next_flight_is_told_what_was_recommended() {
    let dir = Scratch::new("previous");
    let (lib, first) = library_with(&dir.0, "a", 0, 20.0);
    let plan = lib
        .plan_analysis(&first, &AnalysisOptions::default())
        .unwrap();
    analysis::run_analysis(&plan, &MockRunner, &mut |_| {}, &CancelToken::new()).unwrap();
    drop(lib);

    // The same craft a day later, with one parameter changed.
    let (lib, second) = library_with(&dir.0, "b", 1, 60.0);
    assert_ne!(first, second);
    let plan = lib
        .plan_analysis(&second, &AnalysisOptions::default())
        .unwrap();
    let previous = plan
        .previous
        .as_ref()
        .expect("the earlier flight's recommendation");
    assert_eq!(previous["flight_id"], json!(first));
    assert!(!previous["recommendations"].as_array().unwrap().is_empty());
    let changed = previous["parameters_changed_since"].to_string();
    assert!(changed.contains("INS_GYRO_FILTER"), "{previous}");

    // The Analyzer's request carries it, and nothing of the telemetry itself.
    let record =
        analysis::run_analysis(&plan, &MockRunner, &mut |_| {}, &CancelToken::new()).unwrap();
    assert!(record.report.unwrap().previous_recommendation.provided);
    let request = analysis::analyzer_request(&plan, &record.groups);
    assert_eq!(request["task"], "Analyse telemetry of the flight.");
    assert!(request.get("digest").is_none());
    assert_eq!(
        request["group_reports"].as_array().unwrap().len(),
        groups::GROUPS.len()
    );

    // The earlier flight itself has nothing before it.
    assert!(
        lib.plan_analysis(&first, &AnalysisOptions::default())
            .unwrap()
            .previous
            .is_none()
    );
}

/// Answers the first turn of every agent with something that is not a report.
struct Stubborn {
    inner: MockRunner,
    turns: Mutex<std::collections::HashMap<String, usize>>,
    repairs: AtomicUsize,
}

impl AgentRunner for Stubborn {
    fn run(
        &self,
        agent: &str,
        input: &str,
        progress: &mut dyn FnMut(String),
        cancel: &CancelToken,
    ) -> zf_store::Result<String> {
        let turn = {
            let mut turns = self.turns.lock().unwrap();
            let n = turns.entry(agent.to_string()).or_insert(0);
            *n += 1;
            *n
        };
        if turn == 1 {
            return Ok("Let me think about this flight first.".into());
        }
        let request: Value = serde_json::from_str(input).unwrap();
        assert_eq!(request["task"], "repair_reply");
        self.repairs.fetch_add(1, Ordering::Relaxed);
        self.inner.run(
            agent,
            &request["original_request"].to_string(),
            progress,
            cancel,
        )
    }
    fn describe(&self) -> Value {
        json!({"runner": "stubborn"})
    }
}

#[test]
fn a_reply_that_does_not_fit_gets_one_more_turn() {
    let dir = Scratch::new("repair");
    let (lib, id) = library_with(&dir.0, "a", 0, 20.0);
    let options = AnalysisOptions {
        groups: vec!["vibration".into(), "control".into()],
        parallel: 2,
    };
    let plan = lib.plan_analysis(&id, &options).unwrap();
    let runner = Stubborn {
        inner: MockRunner,
        turns: Mutex::default(),
        repairs: AtomicUsize::new(0),
    };
    let record = analysis::run_analysis(&plan, &runner, &mut |_| {}, &CancelToken::new()).unwrap();
    assert_eq!(record.status, "complete");
    assert!(record.groups.iter().all(|g| g.repaired));
    // Two groups and the Analyzer.
    assert_eq!(runner.repairs.load(Ordering::Relaxed), 3);

    assert!(
        lib.plan_analysis(
            &id,
            &AnalysisOptions {
                groups: vec!["weather".into()],
                parallel: 1
            }
        )
        .is_err()
    );
}

/// Never gives a report.
struct Silent;

impl AgentRunner for Silent {
    fn run(
        &self,
        _: &str,
        _: &str,
        _: &mut dyn FnMut(String),
        _: &CancelToken,
    ) -> zf_store::Result<String> {
        Ok("budget exceeded: the day's cap is spent".into())
    }
    fn describe(&self) -> Value {
        json!({"runner": "silent"})
    }
}

#[test]
fn a_run_without_reports_is_stored_as_failed_and_a_cancelled_one_is_not() {
    let dir = Scratch::new("failed");
    let (lib, id) = library_with(&dir.0, "a", 0, 20.0);
    let plan = lib.plan_analysis(&id, &AnalysisOptions::default()).unwrap();
    let record = analysis::run_analysis(&plan, &Silent, &mut |_| {}, &CancelToken::new()).unwrap();
    assert_eq!(record.status, "failed");
    assert!(record.report.is_none());
    assert!(
        record.error.as_ref().unwrap().contains("No group"),
        "{:?}",
        record.error
    );
    assert_eq!(analysis::record_ids(&plan.flight_dir).len(), 1);
    // A failed analysis recommends nothing, so the next flight is told nothing.
    assert!(
        lib.plan_analysis(&id, &AnalysisOptions::default())
            .unwrap()
            .previous
            .is_none()
    );

    let cancel = CancelToken::new();
    cancel.cancel();
    let record = analysis::run_analysis(&plan, &MockRunner, &mut |_| {}, &cancel).unwrap();
    assert_eq!(record.status, "cancelled");
    assert_eq!(analysis::record_ids(&plan.flight_dir).len(), 1);
}

#[test]
fn the_aislang_project_names_what_the_code_expects() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../analysis");
    let source = std::fs::read_to_string(project.join(analysis::aislang::PROJECT_FILE)).unwrap();
    let agents: Vec<&str> = groups::GROUPS
        .iter()
        .map(|g| g.id)
        .chain([analysis::ANALYZER_AGENT])
        .collect();
    for agent in agents {
        assert!(
            source.contains(&format!("agent \"{agent}\"")),
            "no agent {agent} in the project"
        );
        let prompt =
            std::fs::read_to_string(project.join("prompts").join(format!("{agent}.md"))).unwrap();
        // aiSlang reads `{{name}}` in a prompt as a variable.
        assert!(!prompt.contains("{{"), "{agent}.md has a template brace");
        assert!(
            prompt.contains("ONE JSON object"),
            "{agent}.md does not state the reply contract"
        );
        if let Some(group) = groups::find(agent) {
            assert!(
                prompt.contains(group.title),
                "{agent}.md is not this group's prompt"
            );
        }
    }
    assert!(source.contains(&format!("image = \"{}\"", analysis::aislang::MCP_IMAGE)));
    assert!(source.contains(&format!(
        "mount = \"./{}\"",
        analysis::aislang::LIBRARY_LINK
    )));
    // The Analyzer is told the task and not what the problem is.
    let analyzer = std::fs::read_to_string(project.join("prompts/analyzer.md")).unwrap();
    assert!(analyzer.contains("Nobody tells you what the problem is"));
    // Every tool the prompts name exists.
    for (name, _, _) in tools::catalog() {
        assert!(
            analyzer.contains(name) || ["group_digest", "flight_overview"].contains(&name),
            "{name}"
        );
    }
    for schema in ["group_report.schema.json", "analysis_report.schema.json"] {
        let text = std::fs::read_to_string(project.join("schemas").join(schema)).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        // The examples in the schemas are what the agents imitate: they must be valid replies.
        let example = parsed["examples"][0].to_string();
        if schema.starts_with("group") {
            report::parse::<GroupReport>(&example).unwrap();
        } else {
            report::parse::<analysis::AnalysisReport>(&example).unwrap();
        }
    }
}
