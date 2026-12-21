// SPDX-License-Identifier: AGPL-3.0-or-later
//! One flight's telemetry read straight from its folder, without the catalog.
//!
//! The analysis tools run in a second process while the app has the catalog open (and, for
//! aiSlang agents, inside a container that sees the library read-only), so they must not open
//! `catalog.duckdb`. What they need from it, the app writes beforehand into
//! `<flight>/analysis/context.json`; without that file the folder still answers, with less:
//! no units and no decoded events.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use arrow::array::{Array, ArrayRef, Float64Array, StringArray};
use arrow::datatypes::DataType;
use parquet::arrow::ProjectionMask;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};
use crate::parquet_sink::TIME_COLUMN;

/// Folder inside a flight's folder that holds everything about its analyses.
pub const ANALYSIS_DIR: &str = "analysis";
pub const CONTEXT_FILE: &str = "context.json";
/// Message types that are tables of the log format itself, never telemetry.
const NOT_TELEMETRY: &[&str] = &["FMT", "FMTU", "UNIT", "MULT", "FILE", "PARM"];
/// Fields that number the source of a message, tried in this order when the context is missing.
const INSTANCE_FIELDS: &[&str] = &["I", "Inst", "IMU", "C", "Instance"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FieldMeta {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub numeric: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeriesMeta {
    pub msg_type: String,
    pub rows: i64,
    #[serde(default)]
    pub rate_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_field: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<i64>,
    pub fields: Vec<FieldMeta>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventMeta {
    /// Seconds since the log started.
    pub t_s: f64,
    pub kind: String,
    pub severity: i8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// What the catalog knows about a flight, written beside it for the tools.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Context {
    pub flight_id: String,
    /// Log time of the first message; all times given to and by the tools count from here.
    pub first_t_us: i64,
    pub duration_s: f64,
    #[serde(default)]
    pub start_utc: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub autopilot: Option<String>,
    #[serde(default)]
    pub firmware: Option<String>,
    #[serde(default)]
    pub vehicle: Option<serde_json::Value>,
    #[serde(default)]
    pub series: Vec<SeriesMeta>,
    #[serde(default)]
    pub events: Vec<EventMeta>,
    /// False when the folder had no context file and this was worked out from the files.
    #[serde(default = "yes")]
    pub from_catalog: bool,
}

fn yes() -> bool {
    true
}

/// Samples of one value over time. Times are seconds since the log started.
#[derive(Debug, Clone, Default)]
pub struct Series {
    pub t: Vec<f64>,
    pub v: Vec<f64>,
    pub unit: Option<String>,
}

impl Series {
    /// The part between two times, both included.
    pub fn slice(&self, from_s: f64, to_s: f64) -> (&[f64], &[f64]) {
        let a = self.t.partition_point(|t| *t < from_s);
        let b = self.t.partition_point(|t| *t <= to_s);
        (&self.t[a..b.max(a)], &self.v[a..b.max(a)])
    }

    /// Samples a second, from the middle step between samples.
    pub fn rate_hz(&self) -> Option<f64> {
        if self.t.len() < 3 {
            return None;
        }
        let mut steps: Vec<f64> = self.t.windows(2).map(|w| w[1] - w[0]).collect();
        steps.sort_by(f64::total_cmp);
        let middle = steps[steps.len() / 2];
        (middle > 0.0).then(|| 1.0 / middle)
    }
}

/// A metric as the tools name it: `TYPE.Field`, `TYPE[2].Field` for another source of the same
/// message, or `DRV.Name` for a value worked out from logged ones.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Metric {
    pub msg_type: String,
    pub instance: Option<i64>,
    pub field: String,
}

impl Metric {
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || {
            StoreError::Invalid(format!(
                "`{text}` is not a metric: write TYPE.Field, such as VIBE.VibeX or IMU[1].GyrX"
            ))
        };
        let (head, field) = text.trim().split_once('.').ok_or_else(bad)?;
        let (msg_type, instance) = match head.split_once('[') {
            Some((name, rest)) => {
                let number = rest.strip_suffix(']').ok_or_else(bad)?;
                (name, Some(number.trim().parse::<i64>().map_err(|_| bad())?))
            }
            None => (head, None),
        };
        let plain =
            |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain(msg_type) || !plain(field) {
            return Err(bad());
        }
        Ok(Metric {
            msg_type: msg_type.to_string(),
            instance,
            field: field.to_string(),
        })
    }

    pub fn name(&self) -> String {
        match self.instance {
            Some(i) => format!("{}[{i}].{}", self.msg_type, self.field),
            None => format!("{}.{}", self.msg_type, self.field),
        }
    }
}

/// Values worked out from logged ones, under the made-up message type `DRV`.
pub const DERIVED: &[(&str, &str, &str)] = &[
    ("RollErr", "deg", "ATT.DesRoll minus ATT.Roll"),
    ("PitchErr", "deg", "ATT.DesPitch minus ATT.Pitch"),
    (
        "YawErr",
        "deg",
        "ATT.DesYaw minus ATT.Yaw, kept within plus and minus 180",
    ),
    (
        "MotorAvg",
        "PWM",
        "mean of the four motor outputs RCOU.C1 to C4",
    ),
    ("MotorMax", "PWM", "the highest of the four motor outputs"),
    ("MotorMin", "PWM", "the lowest of the four motor outputs"),
    ("MotorSpread", "PWM", "highest minus lowest motor output"),
    (
        "MotorFB",
        "PWM",
        "front motors minus back motors (quad X: C1 and C3 minus C2 and C4, halved)",
    ),
    (
        "MotorLR",
        "PWM",
        "right motors minus left motors (quad X: C1 and C4 minus C2 and C3, halved)",
    ),
    (
        "MotorYaw",
        "PWM",
        "one diagonal pair minus the other (quad X: C1 and C2 minus C3 and C4, halved)",
    ),
    (
        "MagField",
        "mGauss",
        "length of the compass vector MAG.MagX, MagY, MagZ",
    ),
    (
        "AccLen",
        "m/s/s",
        "length of the acceleration vector IMU.AccX, AccY, AccZ",
    ),
];

/// A flight's folder, opened for reading.
pub struct FlightData {
    dir: PathBuf,
    pub context: Context,
    loaded: RefCell<HashMap<Metric, Rc<Series>>>,
}

impl FlightData {
    /// Opens the folder of one flight. Reads `analysis/context.json` when it is there.
    pub fn open(dir: &Path) -> Result<Self> {
        if !dir.join("telemetry").is_dir() {
            return Err(StoreError::Invalid(format!(
                "{} is not the folder of a flight",
                dir.display()
            )));
        }
        let file = dir.join(ANALYSIS_DIR).join(CONTEXT_FILE);
        let context = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|err| StoreError::Invalid(format!("{}: {err}", file.display())))?,
            Err(_) => context_from_files(dir)?,
        };
        Ok(FlightData {
            dir: dir.to_path_buf(),
            context,
            loaded: RefCell::new(HashMap::new()),
        })
    }

    /// Finds a flight inside a library folder by its id, without the catalog.
    pub fn find(library: &Path, flight_id: &str) -> Result<Self> {
        let plain = !flight_id.is_empty() && flight_id.chars().all(|c| c.is_ascii_alphanumeric());
        if !plain {
            return Err(StoreError::Invalid(format!(
                "`{flight_id}` is not a flight id"
            )));
        }
        let flights = library.join(crate::FLIGHTS_DIR);
        let mut years: Vec<PathBuf> = std::fs::read_dir(&flights)
            .map_err(|err| StoreError::Invalid(format!("{}: {err}", flights.display())))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        years.sort();
        for year in years.into_iter().rev() {
            let dir = year.join(flight_id);
            if dir.is_dir() {
                return Self::open(&dir);
            }
        }
        Err(StoreError::Invalid(format!(
            "the library has no flight {flight_id}"
        )))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn series_meta(&self, msg_type: &str) -> Option<&SeriesMeta> {
        self.context.series.iter().find(|s| s.msg_type == msg_type)
    }

    pub fn has(&self, metric: &str) -> bool {
        let Ok(m) = Metric::parse(metric) else {
            return false;
        };
        if m.msg_type == "DRV" {
            return derived_sources(&m.field)
                .is_some_and(|sources| sources.iter().all(|s| self.has(s)));
        }
        self.series_meta(&m.msg_type)
            .is_some_and(|s| s.fields.iter().any(|f| f.name == m.field && f.numeric))
    }

    /// The samples of a metric over the whole log. Kept after the first read.
    pub fn series(&self, metric: &str) -> Result<Rc<Series>> {
        let metric = Metric::parse(metric)?;
        if let Some(found) = self.loaded.borrow().get(&metric) {
            return Ok(found.clone());
        }
        let series = Rc::new(if metric.msg_type == "DRV" {
            self.derive(&metric.field)?
        } else {
            self.read(&metric)?
        });
        self.loaded.borrow_mut().insert(metric, series.clone());
        Ok(series)
    }

    fn read(&self, metric: &Metric) -> Result<Series> {
        let unknown = || StoreError::Invalid(format!("this flight has no {}", metric.name()));
        let meta = self.series_meta(&metric.msg_type).ok_or_else(unknown)?;
        let field = meta
            .fields
            .iter()
            .find(|f| f.name == metric.field && f.numeric)
            .ok_or_else(unknown)?;
        let path = self
            .dir
            .join("telemetry")
            .join(format!("{}.parquet", metric.msg_type));
        let mut names = vec![TIME_COLUMN, metric.field.as_str()];
        let wanted = match (
            &meta.instance_field,
            meta.instances.len() > 1 || metric.instance.is_some(),
        ) {
            (Some(instance_field), true) => {
                names.push(instance_field.as_str());
                Some(
                    metric
                        .instance
                        .or_else(|| meta.instances.iter().min().copied())
                        .unwrap_or(0) as f64,
                )
            }
            _ => None,
        };
        let columns = read_numbers(&path, &names)?;
        let first = self.context.first_t_us as f64;
        let (mut t, mut v) = (
            Vec::with_capacity(columns[0].len()),
            Vec::with_capacity(columns[0].len()),
        );
        let instance = columns.get(2);
        for (i, (&time, &value)) in columns[0].iter().zip(&columns[1]).enumerate() {
            if wanted.is_some_and(|w| instance.is_some_and(|c| c[i] != w)) || !value.is_finite() {
                continue;
            }
            t.push((time - first) / 1e6);
            v.push(value);
        }
        Ok(Series {
            t,
            v,
            unit: field.unit.clone(),
        })
    }

    fn derive(&self, name: &str) -> Result<Series> {
        let sources = derived_sources(name)
            .ok_or_else(|| StoreError::Invalid(format!("there is no derived value DRV.{name}")))?;
        let unit = DERIVED
            .iter()
            .find(|d| d.0 == name)
            .map(|d| d.1.to_string());
        let parts = sources
            .iter()
            .map(|s| self.series(s))
            .collect::<Result<Vec<_>>>()?;
        // The sources are fields of one message, so they share their times row for row.
        let n = parts.iter().map(|p| p.t.len()).min().unwrap_or(0);
        let at = |k: usize, i: usize| parts[k].v[i];
        let v: Vec<f64> = (0..n)
            .map(|i| match name {
                "RollErr" | "PitchErr" => at(0, i) - at(1, i),
                "YawErr" => {
                    let d = (at(0, i) - at(1, i)) % 360.0;
                    if d > 180.0 {
                        d - 360.0
                    } else if d < -180.0 {
                        d + 360.0
                    } else {
                        d
                    }
                }
                "MotorAvg" => (0..4).map(|k| at(k, i)).sum::<f64>() / 4.0,
                "MotorMax" => (0..4).map(|k| at(k, i)).fold(f64::MIN, f64::max),
                "MotorMin" => (0..4).map(|k| at(k, i)).fold(f64::MAX, f64::min),
                "MotorSpread" => {
                    (0..4).map(|k| at(k, i)).fold(f64::MIN, f64::max)
                        - (0..4).map(|k| at(k, i)).fold(f64::MAX, f64::min)
                }
                "MotorFB" => (at(0, i) + at(2, i) - at(1, i) - at(3, i)) / 2.0,
                "MotorLR" => (at(0, i) + at(3, i) - at(1, i) - at(2, i)) / 2.0,
                "MotorYaw" => (at(0, i) + at(1, i) - at(2, i) - at(3, i)) / 2.0,
                _ => (0..3).map(|k| at(k, i) * at(k, i)).sum::<f64>().sqrt(),
            })
            .collect();
        Ok(Series {
            t: parts.first().map(|p| p.t[..n].to_vec()).unwrap_or_default(),
            v,
            unit,
        })
    }

    /// The text of a column, with the time of each row.
    pub fn texts(&self, msg_type: &str, field: &str) -> Result<Vec<(f64, String)>> {
        let path = self
            .dir
            .join("telemetry")
            .join(format!("{msg_type}.parquet"));
        if !path.exists() {
            return Ok(Vec::new());
        }
        let times = read_numbers(&path, &[TIME_COLUMN])?;
        let texts = read_texts(&path, field)?;
        let first = self.context.first_t_us as f64;
        Ok(times[0]
            .iter()
            .zip(texts)
            .map(|(t, s)| ((t - first) / 1e6, s))
            .collect())
    }

    /// Every parameter the log carries: its value and, where the log tells, its default.
    pub fn params(&self) -> Result<Vec<(String, f64, Option<f64>)>> {
        let path = self.dir.join("telemetry").join("PARM.parquet");
        if path.exists() {
            let names = read_texts(&path, "Name")?;
            let has_default = column_names(&path)?.iter().any(|c| c == "Default");
            let numbers = read_numbers(
                &path,
                if has_default {
                    &["Value", "Default"]
                } else {
                    &["Value"]
                },
            )?;
            // A parameter changed in flight is logged again: the last value stands.
            let mut last: HashMap<String, (f64, Option<f64>)> = HashMap::new();
            for (i, name) in names.into_iter().enumerate() {
                let default = has_default.then(|| numbers[1][i]).filter(|d| d.is_finite());
                last.insert(name, (numbers[0][i], default));
            }
            let mut all: Vec<_> = last.into_iter().map(|(n, (v, d))| (n, v, d)).collect();
            all.sort_by(|a, b| a.0.cmp(&b.0));
            return Ok(all);
        }
        let text = std::fs::read_to_string(self.dir.join("params.param")).unwrap_or_default();
        Ok(text
            .lines()
            .filter_map(|line| line.split_once(','))
            .filter_map(|(n, v)| Some((n.trim().to_string(), v.trim().parse().ok()?, None)))
            .collect())
    }

    /// The spans during which the craft was armed, from the logged events; the whole log when
    /// it does not say.
    pub fn armed(&self) -> Vec<(f64, f64)> {
        let mut spans = Vec::new();
        let mut since: Option<f64> = None;
        for event in &self.context.events {
            match event.kind.as_str() {
                "arm" if since.is_none() => since = Some(event.t_s),
                "disarm" => {
                    if let Some(from) = since.take()
                        && event.t_s - from >= 2.0
                    {
                        spans.push((from, event.t_s));
                    }
                }
                _ => {}
            }
        }
        if let Some(from) = since {
            spans.push((from, self.context.duration_s));
        }
        if spans.is_empty() {
            spans.push((0.0, self.context.duration_s));
        }
        spans
    }
}

fn derived_sources(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "RollErr" => &["ATT.DesRoll", "ATT.Roll"],
        "PitchErr" => &["ATT.DesPitch", "ATT.Pitch"],
        "YawErr" => &["ATT.DesYaw", "ATT.Yaw"],
        "MotorAvg" | "MotorMax" | "MotorMin" | "MotorSpread" | "MotorFB" | "MotorLR"
        | "MotorYaw" => &["RCOU.C1", "RCOU.C2", "RCOU.C3", "RCOU.C4"],
        "MagField" => &["MAG.MagX", "MAG.MagY", "MAG.MagZ"],
        "AccLen" => &["IMU.AccX", "IMU.AccY", "IMU.AccZ"],
        _ => return None,
    })
}

fn unreadable(path: &Path, err: &dyn std::fmt::Display) -> StoreError {
    StoreError::Invalid(format!("{} is unreadable: {err}", path.display()))
}

fn column_names(path: &Path) -> Result<Vec<String>> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(path)?)
        .map_err(|err| unreadable(path, &err))?;
    Ok(builder
        .schema()
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect())
}

/// Reads whole columns as numbers, in the order asked for; what is not a number becomes NaN.
fn read_numbers(path: &Path, names: &[&str]) -> Result<Vec<Vec<f64>>> {
    let arrays = read_columns(path, names, &DataType::Float64)?;
    Ok(arrays
        .into_iter()
        .map(|chunks| {
            let mut out = Vec::new();
            for chunk in chunks {
                let values = chunk
                    .as_any()
                    .downcast_ref::<Float64Array>()
                    .expect("cast to f64");
                out.extend((0..values.len()).map(|i| {
                    if values.is_null(i) {
                        f64::NAN
                    } else {
                        values.value(i)
                    }
                }));
            }
            out
        })
        .collect())
}

fn read_texts(path: &Path, name: &str) -> Result<Vec<String>> {
    let arrays = read_columns(path, &[name], &DataType::Utf8)?;
    let mut out = Vec::new();
    for chunk in &arrays[0] {
        let values = chunk
            .as_any()
            .downcast_ref::<StringArray>()
            .expect("cast to text");
        out.extend((0..values.len()).map(|i| {
            if values.is_null(i) {
                String::new()
            } else {
                values.value(i).to_string()
            }
        }));
    }
    Ok(out)
}

fn read_columns(path: &Path, names: &[&str], to: &DataType) -> Result<Vec<Vec<ArrayRef>>> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(path)?)
        .map_err(|err| unreadable(path, &err))?;
    let schema = builder.schema().clone();
    let mut indices = Vec::new();
    for name in names {
        let index = schema
            .index_of(name)
            .map_err(|_| StoreError::Invalid(format!("{} has no column {name}", path.display())))?;
        indices.push(index);
    }
    let mask = ProjectionMask::roots(builder.parquet_schema(), indices.iter().copied());
    let reader = builder
        .with_projection(mask)
        .with_batch_size(16384)
        .build()
        .map_err(|err| unreadable(path, &err))?;
    let mut out: Vec<Vec<ArrayRef>> = vec![Vec::new(); names.len()];
    for batch in reader {
        let batch = batch?;
        for (k, name) in names.iter().enumerate() {
            let column = batch.column_by_name(name).expect("projected column");
            out[k].push(arrow::compute::cast(column, to)?);
        }
    }
    Ok(out)
}

/// What can be told about a flight from its files alone.
fn context_from_files(dir: &Path) -> Result<Context> {
    let mut series = Vec::new();
    let mut first_t_us = i64::MAX;
    let mut last_t_us = i64::MIN;
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("telemetry"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "parquet"))
        .collect();
    files.sort();
    for path in files {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        // Level files of the plots lie beside the telemetry; they are not messages.
        if name.contains('.') || NOT_TELEMETRY.contains(&name.as_str()) {
            continue;
        }
        let builder = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(&path)?)
            .map_err(|err| unreadable(&path, &err))?;
        let rows = builder.metadata().file_metadata().num_rows();
        let schema = builder.schema().clone();
        if rows == 0 || schema.index_of(TIME_COLUMN).is_err() {
            continue;
        }
        let instance_field = INSTANCE_FIELDS
            .iter()
            .find(|f| schema.index_of(f).is_ok())
            .map(|f| (*f).to_string());
        let mut names = vec![TIME_COLUMN];
        if let Some(f) = &instance_field {
            names.push(f.as_str());
        }
        let columns = read_numbers(&path, &names)?;
        let (from, to) = (
            columns[0][0] as i64,
            columns[0][columns[0].len() - 1] as i64,
        );
        first_t_us = first_t_us.min(from);
        last_t_us = last_t_us.max(to);
        let mut instances: Vec<i64> = columns
            .get(1)
            .map(|c| c.iter().map(|v| *v as i64).collect())
            .unwrap_or_default();
        instances.sort_unstable();
        instances.dedup();
        let sources = instances.len().max(1) as f64;
        let rate_hz = (to > from).then(|| rows as f64 / sources / ((to - from) as f64 / 1e6));
        let fields = schema
            .fields()
            .iter()
            .filter(|f| {
                f.name() != TIME_COLUMN
                    && Some(f.name()) != instance_field.as_ref()
                    && f.name() != "TimeUS"
            })
            .map(|f| FieldMeta {
                name: f.name().clone(),
                unit: None,
                numeric: f.data_type().is_numeric(),
            })
            .collect();
        series.push(SeriesMeta {
            msg_type: name,
            rows,
            rate_hz,
            instance_field,
            instances,
            fields,
        });
    }
    if series.is_empty() {
        return Err(StoreError::Invalid(format!(
            "{} holds no telemetry",
            dir.display()
        )));
    }
    Ok(Context {
        flight_id: dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string(),
        first_t_us,
        duration_s: (last_t_us - first_t_us) as f64 / 1e6,
        series,
        from_catalog: false,
        ..Context::default()
    })
}
