// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the agents answer with, and the check of what they cite.
//!
//! Every statement of an analysis points at the telemetry it rests on. A citation is not
//! taken on trust: ZipFlight reads the cited span itself and records whether the log says
//! what the citation says. The schemas given to the agents are in `analysis/schemas/`.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::data::FlightData;
use super::tools::{clock, parse_time, stats_of};
use crate::error::{Result, StoreError};

/// A number as a model may write it: `25`, `"25"`, `"25 m/s/s"`.
fn loose_number<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let s = s.trim();
            let end = s
                .char_indices()
                .find(|(i, c)| {
                    !(c.is_ascii_digit()
                        || *c == '.'
                        || (*i == 0 && (*c == '-' || *c == '+'))
                        || *c == 'e'
                        || *c == 'E')
                })
                .map_or(s.len(), |(i, _)| i);
            s[..end].parse().ok()
        }
        _ => None,
    })
}

/// A time as a model may write it: seconds, or `5:19`.
fn loose_time<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => parse_time(&s),
        _ => None,
    })
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// What ZipFlight found when it read the cited telemetry itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    pub ok: bool,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// The fragment of the log a statement rests on. `kind` is `metric` (a value over a time
/// span), `event` (a logged event or message) or `param` (a parameter value).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Citation {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<String>,
    #[serde(
        default,
        deserialize_with = "loose_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub min: Option<f64>,
    #[serde(
        default,
        deserialize_with = "loose_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Seconds since the log started: the replay's clock.
    #[serde(
        default,
        alias = "start",
        deserialize_with = "loose_time",
        skip_serializing_if = "Option::is_none"
    )]
    pub start_s: Option<f64>,
    #[serde(
        default,
        alias = "end",
        deserialize_with = "loose_time",
        skip_serializing_if = "Option::is_none"
    )]
    pub end_s: Option<f64>,
    /// For an event: its code or part of its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// For a parameter: its name and value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "loose_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<f64>,
    /// Filled in by ZipFlight, never by an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Statement {
    pub statement: String,
    #[serde(default)]
    pub citations: Vec<Citation>,
    /// `info`, `low`, `medium`, `high` or `critical`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    /// `low`, `medium` or `high`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<String>,
    /// From ZipFlight: true when the statement cites nothing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub uncited: bool,
}

/// A specialist's answer about its group of telemetry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupReport {
    #[serde(default)]
    pub group: String,
    /// `ok`, `anomalies` or `insufficient_data`.
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub findings: Vec<Statement>,
    #[serde(default)]
    pub data_gaps: Vec<String>,
    /// What this specialist would want another group to look at.
    #[serde(default)]
    pub questions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ParamChange {
    pub name: String,
    #[serde(default, deserialize_with = "loose_number")]
    pub from: Option<f64>,
    #[serde(default, deserialize_with = "loose_number")]
    pub to: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Recommendation {
    pub action: String,
    /// `parameter`, `hardware`, `test_flight`, `logging` or `procedure`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default)]
    pub params: Vec<ParamChange>,
    #[serde(default)]
    pub rationale: String,
    /// What should be seen in the next flight's log if it worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    #[serde(default)]
    pub citations: Vec<Citation>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreviousCheck {
    #[serde(default)]
    pub provided: bool,
    /// `resolved`, `partly_resolved`, `not_resolved`, `not_applied`, `cannot_tell` or `none`.
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub statements: Vec<Statement>,
}

/// The Analyzer's answer about the flight.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnalysisReport {
    /// `problem_found`, `no_problem` or `inconclusive`.
    pub verdict: String,
    pub headline: String,
    #[serde(default)]
    pub problem: Vec<Statement>,
    #[serde(default)]
    pub manifestation: Vec<Statement>,
    #[serde(default)]
    pub root_cause: Vec<Statement>,
    #[serde(default)]
    pub previous_recommendation: PreviousCheck,
    #[serde(default)]
    pub recommendations: Vec<Recommendation>,
    #[serde(default)]
    pub other_findings: Vec<Statement>,
    #[serde(default)]
    pub data_gaps: Vec<String>,
}

/// The JSON object in a reply: the whole of it, or what lies between the first `{` and the
/// brace that closes it when the model wrapped it in words or a code fence.
pub fn json_in(reply: &str) -> Result<Value> {
    let trimmed = reply.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && value.is_object()
    {
        return Ok(value);
    }
    let bytes = trimmed.as_bytes();
    let start = trimmed
        .find('{')
        .ok_or_else(|| StoreError::Invalid("the reply holds no JSON object".into()))?;
    let (mut depth, mut in_text, mut escaped) = (0usize, false, false);
    for (i, b) in bytes.iter().enumerate().skip(start) {
        if in_text {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_text = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_text = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&trimmed[start..=i]).map_err(|err| {
                        StoreError::Invalid(format!("the reply's JSON does not parse: {err}"))
                    });
                }
            }
            _ => {}
        }
    }
    Err(StoreError::Invalid(
        "the reply's JSON object is cut off before its end".into(),
    ))
}

/// Reads a reply as `T`, naming what is wrong in words an agent can act on.
pub fn parse<T: serde::de::DeserializeOwned>(reply: &str) -> Result<T> {
    let value = json_in(reply)?;
    serde_json::from_value(value)
        .map_err(|err| StoreError::Invalid(format!("the reply does not fit the schema: {err}")))
}

fn close(claimed: f64, actual: f64, slack: f64) -> bool {
    (claimed - actual).abs() <= slack
}

/// Reads what a citation points at and records whether the log agrees.
pub fn check_citation(flight: &FlightData, citation: &mut Citation) {
    let kind = citation.kind.clone().unwrap_or_else(|| {
        if citation.metric.is_some() {
            "metric"
        } else if citation.name.is_some() {
            "param"
        } else {
            "event"
        }
        .to_string()
    });
    citation.kind = Some(kind.clone());
    let fail = |note: String| Checked {
        ok: false,
        note,
        min: None,
        max: None,
    };
    let checked = match kind.as_str() {
        "param" => {
            let name = citation.name.clone().unwrap_or_default().to_uppercase();
            match flight
                .params()
                .ok()
                .and_then(|all| all.into_iter().find(|p| p.0 == name))
            {
                None => fail(format!("the flight has no parameter {name}")),
                Some((_, actual, _)) => match citation.value {
                    Some(claimed) if !close(claimed, actual, 1e-3 * actual.abs().max(1.0)) => {
                        Checked {
                            ok: false,
                            note: format!("the log has {name} = {actual}"),
                            min: Some(actual),
                            max: Some(actual),
                        }
                    }
                    _ => Checked {
                        ok: true,
                        note: format!("{name} = {actual}"),
                        min: Some(actual),
                        max: Some(actual),
                    },
                },
            }
        }
        "event" => {
            let (from, to) = match (citation.start_s, citation.end_s) {
                (Some(a), Some(b)) => (a.min(b) - 2.0, a.max(b) + 2.0),
                (Some(a), None) | (None, Some(a)) => (a - 2.0, a + 2.0),
                (None, None) => (0.0, flight.context.duration_s),
            };
            let wanted = citation.text.clone().unwrap_or_default().to_lowercase();
            let words: Vec<&str> = wanted
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| w.len() > 2)
                .collect();
            let found = flight.context.events.iter().find(|e| {
                let body = format!(
                    "{} {} {}",
                    e.kind,
                    e.code.as_deref().unwrap_or(""),
                    e.text.as_deref().unwrap_or("")
                )
                .to_lowercase();
                e.t_s >= from
                    && e.t_s <= to
                    && (words.is_empty() || words.iter().any(|w| body.contains(w)))
            });
            match found {
                Some(e) => Checked {
                    ok: true,
                    note: format!(
                        "{} at {}: {}",
                        e.kind,
                        clock(e.t_s),
                        e.text.as_deref().or(e.code.as_deref()).unwrap_or("")
                    ),
                    min: None,
                    max: None,
                },
                None => fail(format!(
                    "no such event between {} and {}",
                    clock(from.max(0.0)),
                    clock(to)
                )),
            }
        }
        _ => match &citation.metric {
            None => fail("the citation names no metric".into()),
            Some(metric) => {
                let from = citation.start_s.unwrap_or(0.0);
                let to = citation
                    .end_s
                    .unwrap_or(flight.context.duration_s)
                    .max(from);
                // A single instant is read with the samples around it.
                let (from, to) = if to - from < 0.5 {
                    (from - 0.5, to + 0.5)
                } else {
                    (from, to)
                };
                match stats_of(flight, metric, from, to) {
                    Err(err) => fail(err.to_string()),
                    Ok(None) => fail(format!(
                        "no samples of {metric} between {} and {}",
                        clock(from),
                        clock(to)
                    )),
                    Ok(Some((stats, _))) => {
                        let slack = 0.1 * (stats.max - stats.min)
                            + 0.03 * stats.max.abs().max(stats.min.abs())
                            + 1e-9;
                        let inside = |c: f64| c >= stats.min - slack && c <= stats.max + slack;
                        let exact = citation.min.is_none_or(|c| close(c, stats.min, slack))
                            && citation.max.is_none_or(|c| close(c, stats.max, slack));
                        let ok = citation.min.is_none_or(inside) && citation.max.is_none_or(inside);
                        let round = |x: f64| super::tools::short(x).as_f64().unwrap_or(x);
                        Checked {
                            ok,
                            note: if exact {
                                "the log agrees".into()
                            } else if ok {
                                format!(
                                    "inside the log's range there, {} to {}",
                                    round(stats.min),
                                    round(stats.max)
                                )
                            } else {
                                format!(
                                    "the log has {} to {} there",
                                    round(stats.min),
                                    round(stats.max)
                                )
                            },
                            min: Some(round(stats.min)),
                            max: Some(round(stats.max)),
                        }
                    }
                }
            }
        },
    };
    citation.checked = Some(checked);
}

/// Checks every citation of some statements. Returns (citations, of which confirmed).
pub fn check_statements(flight: &FlightData, statements: &mut [Statement]) -> (usize, usize) {
    let (mut total, mut ok) = (0, 0);
    for statement in statements {
        statement.uncited = statement.citations.is_empty();
        for citation in &mut statement.citations {
            check_citation(flight, citation);
            total += 1;
            ok += usize::from(citation.checked.as_ref().is_some_and(|c| c.ok));
        }
    }
    (total, ok)
}

impl AnalysisReport {
    /// Checks all citations of the report. Returns (citations, of which confirmed).
    pub fn check(&mut self, flight: &FlightData) -> (usize, usize) {
        let mut sum = (0, 0);
        let mut add = |part: (usize, usize)| sum = (sum.0 + part.0, sum.1 + part.1);
        add(check_statements(flight, &mut self.problem));
        add(check_statements(flight, &mut self.manifestation));
        add(check_statements(flight, &mut self.root_cause));
        add(check_statements(
            flight,
            &mut self.previous_recommendation.statements,
        ));
        add(check_statements(flight, &mut self.other_findings));
        for recommendation in &mut self.recommendations {
            for citation in &mut recommendation.citations {
                check_citation(flight, citation);
                add((
                    1,
                    usize::from(citation.checked.as_ref().is_some_and(|c| c.ok)),
                ));
            }
        }
        sum
    }
}
