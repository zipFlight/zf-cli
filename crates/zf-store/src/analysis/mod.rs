// SPDX-License-Identifier: AGPL-3.0-or-later
//! Analysis of a flight's telemetry by AI agents.
//!
//! The parts: `data` reads one flight's folder without the catalog; `tools` answers questions
//! about its telemetry with small statistics; `groups` splits the telemetry into groups and
//! prepares a digest of each; `mcp` serves the tools to agents; `aislang` runs the agents of
//! the aiSlang project in `analysis/`; `driver` runs one analysis; `report` holds what the
//! agents answer with and checks what they cite.

pub mod aislang;
pub mod data;
mod driver;
pub mod groups;
pub mod mcp;
pub mod report;
pub mod tools;

use duckdb::params;
use serde_json::{Value, json};

pub use aislang::{AislangRunner, Check};
pub use data::{ANALYSIS_DIR, CONTEXT_FILE, Context, EventMeta, FieldMeta, FlightData, SeriesMeta};
pub use driver::{
    ANALYZER_AGENT, AgentRunner, AnalysisOptions, AnalysisPlan, AnalysisRecord, Counts,
    GroupOutcome, MockRunner, Progress, analyzer_request, group_request, load_record, record_ids,
    run_analysis,
};
pub use report::{AnalysisReport, Citation, GroupReport, Statement};

use crate::Library;
use crate::error::{Result, StoreError};
use crate::series::SIGNALS_TYPE;

impl Library {
    /// Writes what the catalog knows about a flight beside it, for the telemetry tools, and
    /// returns it.
    pub fn write_analysis_context(&self, flight_id: &str) -> Result<Context> {
        let detail = self
            .flight(flight_id)?
            .ok_or_else(|| StoreError::Invalid(format!("no flight {flight_id}")))?;
        let conn = self.catalog().connection();
        let mut series = Vec::new();
        for info in self.series_index(flight_id)? {
            if info.msg_type == SIGNALS_TYPE {
                continue;
            }
            let instance_field: Option<String> = conn.query_row(
                "SELECT instance_field FROM series WHERE flight_id = ? AND msg_type = ?",
                params![flight_id, info.msg_type],
                |r| r.get(0),
            )?;
            series.push(SeriesMeta {
                msg_type: info.msg_type,
                rows: info.rows,
                rate_hz: info.rate_hz,
                instance_field,
                instances: info.instances,
                fields: info
                    .fields
                    .into_iter()
                    .map(|f| FieldMeta {
                        name: f.name,
                        unit: f.unit,
                        numeric: f.numeric,
                    })
                    .collect(),
            });
        }
        let events = self
            .catalog()
            .events(flight_id, 0)?
            .into_iter()
            .map(|e| EventMeta {
                t_s: e.t_s,
                kind: e.kind,
                severity: e.severity,
                code: e.code,
                text: e.text,
            })
            .collect();
        let vehicle = match &detail.row.vehicle_id {
            Some(id) => self.catalog().vehicle(id)?.map(|v| {
                json!({"name": v.name, "kind": v.kind, "board": v.board, "frame": v.frame, "notes": v.notes, "components": v.components})
            }),
            None => None,
        };
        let context = Context {
            flight_id: flight_id.to_string(),
            first_t_us: detail.first_t_us,
            duration_s: detail.row.duration_s,
            start_utc: detail.row.start_utc.clone(),
            title: detail.row.title.clone(),
            autopilot: detail.autopilot.clone(),
            firmware: detail.firmware.clone(),
            vehicle,
            series,
            events,
            from_catalog: true,
        };
        let dir = self.root().join(&detail.row.dir).join(ANALYSIS_DIR);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join(CONTEXT_FILE),
            serde_json::to_vec(&context).map_err(|e| StoreError::Invalid(e.to_string()))?,
        )?;
        Ok(context)
    }

    /// Reads everything an analysis of a flight needs from the library. Quick; the agents run
    /// afterwards, in [`run_analysis`], without the catalog.
    pub fn plan_analysis(
        &self,
        flight_id: &str,
        options: &AnalysisOptions,
    ) -> Result<AnalysisPlan> {
        let context = self.write_analysis_context(flight_id)?;
        let detail = self
            .flight(flight_id)?
            .expect("the context was just written for it");
        let flight_dir = self.root().join(&detail.row.dir);
        let flight = FlightData::open(&flight_dir)?;
        let mut picked = Vec::new();
        for group in groups::GROUPS {
            if options.groups.is_empty() || options.groups.iter().any(|g| g == group.id) {
                picked.push(group);
            }
        }
        if let Some(unknown) = options.groups.iter().find(|g| groups::find(g).is_none()) {
            return Err(StoreError::Invalid(format!(
                "no group `{unknown}`; there are: {}",
                groups::GROUPS
                    .iter()
                    .map(|g| g.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let about = json!({
            "flight_id": flight_id,
            "title": context.title,
            "start_utc": context.start_utc,
            "duration_s": tools::short(context.duration_s),
            "armed_spans_s": flight.armed().iter().map(|(a, b)| json!([tools::secs(*a), tools::secs(*b)])).collect::<Vec<_>>(),
            "autopilot": context.autopilot,
            "firmware": context.firmware,
            "vehicle": context.vehicle,
            "logging_rates": groups::sampling(&flight),
            "summary": {
                "distance_m": detail.row.distance_m, "max_alt_m": detail.row.max_alt_m, "max_speed_ms": detail.row.max_speed_ms,
                "battery_min_v": detail.row.batt_min_v, "failsafes": detail.row.failsafes, "errors": detail.row.errors, "crashes": detail.row.crashes,
            },
            "pilot_notes": detail.notes,
            "clock": "All times are seconds since the log started.",
        });
        Ok(AnalysisPlan {
            flight_id: flight_id.to_string(),
            flight_dir,
            flight: about,
            previous: self.previous_recommendation(&detail)?,
            groups: picked,
            parallel: options.parallel,
        })
    }

    /// The newest analysis with a recommendation among the earlier flights of the same
    /// vehicle, with the parameters that changed between that flight and this one.
    fn previous_recommendation(&self, detail: &crate::FlightDetail) -> Result<Option<Value>> {
        let (Some(vehicle), Some(start)) = (&detail.row.vehicle_id, &detail.row.start_utc) else {
            return Ok(None);
        };
        // Newest first: the first earlier flight with a usable record is the one.
        for earlier in self.flights()? {
            if earlier.vehicle_id.as_ref() != Some(vehicle)
                || earlier.flight_id == detail.row.flight_id
            {
                continue;
            }
            if earlier.start_utc.as_ref().is_none_or(|s| s >= start) {
                continue;
            }
            let dir = self.root().join(&earlier.dir);
            let found = record_ids(&dir).into_iter().find_map(|id| {
                load_record(&dir, Some(&id)).ok().flatten().filter(|r| {
                    r.report
                        .as_ref()
                        .is_some_and(|rep| !rep.recommendations.is_empty())
                })
            });
            let Some(record) = found else {
                continue;
            };
            let report = record.report.expect("filtered on it");
            let before = self.flight(&earlier.flight_id)?.and_then(|d| d.config_id);
            let changed = match (before, &detail.config_id) {
                (Some(a), Some(b)) if &a != b => self
                    .catalog()
                    .config_diff(&a, b)?
                    .into_iter()
                    .take(80)
                    .map(|d| json!({"name": d.name, "before": d.before, "now": d.after}))
                    .collect(),
                _ => Vec::new(),
            };
            return Ok(Some(json!({
                "flight_id": earlier.flight_id,
                "flight_start_utc": earlier.start_utc,
                "analysed_utc": record.created_utc,
                "headline": report.headline,
                "root_cause": report.root_cause.iter().map(|s| s.statement.clone()).collect::<Vec<_>>(),
                "recommendations": report.recommendations.iter().map(|r| json!({"action": r.action, "kind": r.kind, "params": r.params, "verify": r.verify})).collect::<Vec<_>>(),
                "parameters_changed_since": changed,
            })));
        }
        Ok(None)
    }

    /// The folder of a flight.
    pub fn flight_dir(&self, flight_id: &str) -> Result<std::path::PathBuf> {
        let dir: Option<String> = {
            let mut stmt = self
                .catalog()
                .connection()
                .prepare("SELECT dir FROM flights WHERE flight_id = ?")?;
            let mut rows = stmt.query(params![flight_id])?;
            match rows.next()? {
                Some(row) => Some(row.get(0)?),
                None => None,
            }
        };
        dir.map(|d| self.root().join(d))
            .ok_or_else(|| StoreError::Invalid(format!("no flight {flight_id}")))
    }
}
