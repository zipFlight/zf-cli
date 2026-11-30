// SPDX-License-Identifier: AGPL-3.0-or-later
//! A sink that summarises a log: rows, per-field sums, units, instances, parameters, events.
//! Used by `zf inspect` and by the checks against reference parsers.

use std::collections::BTreeMap;

use serde::Serialize;
use zf_model::{Event, MsgSchema, Result, TimeUs, Value};

use crate::MessageSink;

/// Totals for one field of one message type.
#[derive(Debug, Default, Clone, Serialize)]
pub struct FieldStats {
    pub name: String,
    pub unit: Option<String>,
    /// Sum of all finite numeric values; 0 for text fields.
    pub sum: f64,
    /// Number of values that were NaN or infinite.
    pub non_finite: u64,
}

/// Totals for one message type.
#[derive(Debug, Default, Clone, Serialize)]
pub struct TypeStats {
    pub rows: u64,
    pub instance_field: Option<String>,
    /// Rows per instance number, for multi-instance messages.
    pub instances: BTreeMap<u8, u64>,
    pub first_t_us: TimeUs,
    pub last_t_us: TimeUs,
    pub fields: Vec<FieldStats>,
}

/// Everything `zf inspect` reports about a log.
#[derive(Debug, Default, Serialize)]
pub struct Inspection {
    pub types: BTreeMap<String, TypeStats>,
    pub params: BTreeMap<String, f64>,
    pub events: Vec<Event>,
    /// Vehicle facts the log states outright (firmware, board, ...).
    pub info: BTreeMap<String, String>,
    #[serde(skip)]
    names: BTreeMap<u16, String>,
}

impl MessageSink for Inspection {
    fn schema(&mut self, schema: &MsgSchema) -> Result<()> {
        self.names.insert(schema.id, schema.name.clone());
        let stats = self.types.entry(schema.name.clone()).or_default();
        stats.instance_field = schema.instance_field.clone();
        stats.fields = schema
            .fields
            .iter()
            .map(|f| FieldStats {
                name: f.name.clone(),
                unit: f.unit.clone(),
                ..Default::default()
            })
            .collect();
        Ok(())
    }

    fn message(
        &mut self,
        msg_id: u16,
        t_us: TimeUs,
        instance: Option<u8>,
        values: &[Value],
    ) -> Result<()> {
        let Some(stats) = self
            .names
            .get(&msg_id)
            .and_then(|name| self.types.get_mut(name))
        else {
            return Ok(());
        };
        if stats.rows == 0 {
            stats.first_t_us = t_us;
        }
        stats.last_t_us = t_us;
        stats.rows += 1;
        if let Some(instance) = instance {
            *stats.instances.entry(instance).or_default() += 1;
        }
        for (field, value) in stats.fields.iter_mut().zip(values) {
            match value.as_f64() {
                Some(v) if v.is_finite() => field.sum += v,
                Some(_) => field.non_finite += 1,
                None => {}
            }
        }
        Ok(())
    }

    fn param(&mut self, name: &str, value: f64) -> Result<()> {
        self.params.insert(name.to_string(), value);
        Ok(())
    }

    fn event(&mut self, event: &Event) -> Result<()> {
        self.events.push(event.clone());
        Ok(())
    }

    fn info(&mut self, key: &str, value: &str) -> Result<()> {
        self.info.insert(key.to_string(), value.to_string());
        Ok(())
    }
}
