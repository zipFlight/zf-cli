// SPDX-License-Identifier: AGPL-3.0-or-later
//! Writes every message type of a log to its own Parquet file.
//!
//! Layout of each file: `t_us` (log time, BIGINT) first, then the message fields under their
//! own names and types. Multi-instance messages keep their instance column as logged.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arrow::array::{
    ArrayRef, BooleanBuilder, Float32Builder, Float64Builder, Int8Builder, Int16Builder,
    Int32Builder, Int64Builder, ListBuilder, StringBuilder, UInt8Builder, UInt16Builder,
    UInt32Builder, UInt64Builder,
};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use zf_ingest::MessageSink;
use zf_model::{Event, FieldSchema, FieldType, MsgSchema, TimeUs, Value};

use crate::error::{Result, sink_error};

/// Rows per Parquet row group, and per write batch.
const ROW_GROUP: usize = 65_536;
/// Name of the time column added in front of the message fields.
pub const TIME_COLUMN: &str = "t_us";

/// What was written for one message type. Becomes the `series*` catalog rows.
#[derive(Debug, Clone)]
pub struct SeriesInfo {
    pub msg_type: String,
    /// File name inside the telemetry directory.
    pub file_name: String,
    pub rows: u64,
    pub first_t_us: TimeUs,
    pub last_t_us: TimeUs,
    pub fields: Vec<FieldSchema>,
    pub instance_field: Option<String>,
    /// Rows per instance number.
    pub instances: BTreeMap<u8, u64>,
}

impl SeriesInfo {
    /// Messages per second for one instance. Zero when there are too few rows to tell: types
    /// written in one burst (formats, units, a pair of errors) have no meaningful rate.
    pub fn rate_hz(&self) -> f64 {
        let per_instance = self.rows as f64 / self.instances.len().max(1) as f64;
        let span = (self.last_t_us - self.first_t_us) as f64 / 1e6;
        if span < 1.0 || per_instance < 10.0 {
            return 0.0;
        }
        per_instance / span
    }
}

enum Col {
    I8(Int8Builder),
    I16(Int16Builder),
    I32(Int32Builder),
    I64(Int64Builder),
    U8(UInt8Builder),
    U16(UInt16Builder),
    U32(UInt32Builder),
    U64(UInt64Builder),
    F32(Float32Builder),
    F64(Float64Builder),
    Bool(BooleanBuilder),
    Str(StringBuilder),
    Array(ListBuilder<Int16Builder>),
}

impl Col {
    fn new(dtype: FieldType) -> Col {
        match dtype {
            FieldType::I8 => Col::I8(Int8Builder::new()),
            FieldType::I16 => Col::I16(Int16Builder::new()),
            FieldType::I32 => Col::I32(Int32Builder::new()),
            FieldType::I64 => Col::I64(Int64Builder::new()),
            FieldType::U8 => Col::U8(UInt8Builder::new()),
            FieldType::U16 => Col::U16(UInt16Builder::new()),
            FieldType::U32 => Col::U32(UInt32Builder::new()),
            FieldType::U64 => Col::U64(UInt64Builder::new()),
            FieldType::F32 => Col::F32(Float32Builder::new()),
            FieldType::F64 => Col::F64(Float64Builder::new()),
            FieldType::Bool => Col::Bool(BooleanBuilder::new()),
            FieldType::Str => Col::Str(StringBuilder::new()),
            FieldType::I16Array => Col::Array(ListBuilder::new(Int16Builder::new())),
        }
    }

    fn data_type(&self) -> DataType {
        match self {
            Col::I8(_) => DataType::Int8,
            Col::I16(_) => DataType::Int16,
            Col::I32(_) => DataType::Int32,
            Col::I64(_) => DataType::Int64,
            Col::U8(_) => DataType::UInt8,
            Col::U16(_) => DataType::UInt16,
            Col::U32(_) => DataType::UInt32,
            Col::U64(_) => DataType::UInt64,
            Col::F32(_) => DataType::Float32,
            Col::F64(_) => DataType::Float64,
            Col::Bool(_) => DataType::Boolean,
            Col::Str(_) => DataType::Utf8,
            Col::Array(_) => DataType::List(Arc::new(Field::new("item", DataType::Int16, true))),
        }
    }

    /// Appends one value. A value of the wrong kind becomes NULL instead of an error.
    fn push(&mut self, value: &Value) {
        match (self, value) {
            (Col::I8(b), Value::Int(v)) => b.append_value(*v as i8),
            (Col::I16(b), Value::Int(v)) => b.append_value(*v as i16),
            (Col::I32(b), Value::Int(v)) => b.append_value(*v as i32),
            (Col::I64(b), Value::Int(v)) => b.append_value(*v),
            (Col::U8(b), Value::UInt(v)) => b.append_value(*v as u8),
            (Col::U16(b), Value::UInt(v)) => b.append_value(*v as u16),
            (Col::U32(b), Value::UInt(v)) => b.append_value(*v as u32),
            (Col::U64(b), Value::UInt(v)) => b.append_value(*v),
            (Col::F32(b), Value::Float(v)) => b.append_value(*v as f32),
            (Col::F64(b), Value::Float(v)) => b.append_value(*v),
            (Col::Bool(b), Value::Bool(v)) => b.append_value(*v),
            (Col::Str(b), Value::Str(v)) => b.append_value(v),
            (Col::Array(b), Value::I16Array(v)) => {
                b.values().append_slice(v);
                b.append(true);
            }
            (col, _) => col.push_null(),
        }
    }

    fn push_null(&mut self) {
        match self {
            Col::I8(b) => b.append_null(),
            Col::I16(b) => b.append_null(),
            Col::I32(b) => b.append_null(),
            Col::I64(b) => b.append_null(),
            Col::U8(b) => b.append_null(),
            Col::U16(b) => b.append_null(),
            Col::U32(b) => b.append_null(),
            Col::U64(b) => b.append_null(),
            Col::F32(b) => b.append_null(),
            Col::F64(b) => b.append_null(),
            Col::Bool(b) => b.append_null(),
            Col::Str(b) => b.append_null(),
            Col::Array(b) => b.append(false),
        }
    }

    fn finish(&mut self) -> ArrayRef {
        match self {
            Col::I8(b) => Arc::new(b.finish()),
            Col::I16(b) => Arc::new(b.finish()),
            Col::I32(b) => Arc::new(b.finish()),
            Col::I64(b) => Arc::new(b.finish()),
            Col::U8(b) => Arc::new(b.finish()),
            Col::U16(b) => Arc::new(b.finish()),
            Col::U32(b) => Arc::new(b.finish()),
            Col::U64(b) => Arc::new(b.finish()),
            Col::F32(b) => Arc::new(b.finish()),
            Col::F64(b) => Arc::new(b.finish()),
            Col::Bool(b) => Arc::new(b.finish()),
            Col::Str(b) => Arc::new(b.finish()),
            Col::Array(b) => Arc::new(b.finish()),
        }
    }
}

struct Table {
    info: SeriesInfo,
    schema: Arc<Schema>,
    writer: ArrowWriter<File>,
    time: Int64Builder,
    cols: Vec<Col>,
    buffered: usize,
}

impl Table {
    fn flush(&mut self) -> Result<()> {
        if self.buffered == 0 {
            return Ok(());
        }
        let mut arrays: Vec<ArrayRef> = Vec::with_capacity(self.cols.len() + 1);
        arrays.push(Arc::new(self.time.finish()));
        arrays.extend(self.cols.iter_mut().map(Col::finish));
        let batch = RecordBatch::try_new(self.schema.clone(), arrays)?;
        self.writer.write(&batch)?;
        self.buffered = 0;
        Ok(())
    }
}

/// A [`MessageSink`] that writes one Parquet file per message type into `dir`.
pub struct ParquetSink {
    dir: PathBuf,
    tables: Vec<Table>,
    /// Message id to table index; `None` for a redefinition that is ignored.
    by_id: HashMap<u16, Option<usize>>,
}

impl ParquetSink {
    pub fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        Ok(ParquetSink {
            dir: dir.to_path_buf(),
            tables: Vec::new(),
            by_id: HashMap::new(),
        })
    }

    fn open_table(&mut self, schema: &MsgSchema) -> Result<Option<usize>> {
        if let Some(existing) = self
            .tables
            .iter()
            .position(|t| t.info.msg_type == schema.name)
        {
            // The same message defined again: reuse the file only if the layout is unchanged.
            let same = self.tables[existing].info.fields == schema.fields;
            return Ok(same.then_some(existing));
        }
        let cols: Vec<Col> = schema.fields.iter().map(|f| Col::new(f.dtype)).collect();
        let mut fields = vec![Field::new(TIME_COLUMN, DataType::Int64, false)];
        for (field, col) in schema.fields.iter().zip(&cols) {
            fields.push(Field::new(&field.name, col.data_type(), true));
        }
        let arrow_schema = Arc::new(Schema::new(fields));
        let file_name = format!("{}.parquet", safe_file_stem(&schema.name));
        let props = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::try_new(3)?))
            .set_max_row_group_row_count(Some(ROW_GROUP))
            .build();
        let file = File::create(self.dir.join(&file_name))?;
        let writer = ArrowWriter::try_new(file, arrow_schema.clone(), Some(props))?;
        self.tables.push(Table {
            info: SeriesInfo {
                msg_type: schema.name.clone(),
                file_name,
                rows: 0,
                first_t_us: 0,
                last_t_us: 0,
                fields: schema.fields.clone(),
                instance_field: schema.instance_field.clone(),
                instances: BTreeMap::new(),
            },
            schema: arrow_schema,
            writer,
            time: Int64Builder::new(),
            cols,
            buffered: 0,
        });
        Ok(Some(self.tables.len() - 1))
    }

    /// Writes remaining rows, closes all files and reports what was written.
    pub fn finish(mut self) -> Result<Vec<SeriesInfo>> {
        let mut infos = Vec::with_capacity(self.tables.len());
        for mut table in self.tables.drain(..) {
            table.flush()?;
            table.writer.close()?;
            infos.push(table.info);
        }
        Ok(infos)
    }
}

impl MessageSink for ParquetSink {
    fn schema(&mut self, schema: &MsgSchema) -> zf_model::Result<()> {
        let index = self.open_table(schema).map_err(sink_error)?;
        self.by_id.insert(schema.id, index);
        Ok(())
    }

    fn message(
        &mut self,
        msg_id: u16,
        t_us: TimeUs,
        instance: Option<u8>,
        values: &[Value],
    ) -> zf_model::Result<()> {
        let Some(Some(index)) = self.by_id.get(&msg_id) else {
            return Ok(());
        };
        let table = &mut self.tables[*index];
        if values.len() != table.cols.len() {
            return Ok(());
        }
        table.time.append_value(t_us);
        for (col, value) in table.cols.iter_mut().zip(values) {
            col.push(value);
        }
        if table.info.rows == 0 {
            table.info.first_t_us = t_us;
        }
        table.info.last_t_us = t_us;
        table.info.rows += 1;
        if let Some(instance) = instance {
            *table.info.instances.entry(instance).or_default() += 1;
        }
        table.buffered += 1;
        if table.buffered >= ROW_GROUP {
            table.flush().map_err(sink_error)?;
        }
        Ok(())
    }

    fn param(&mut self, _name: &str, _value: f64) -> zf_model::Result<()> {
        Ok(())
    }

    fn event(&mut self, _event: &Event) -> zf_model::Result<()> {
        Ok(())
    }
}

/// Message names become file names; anything unusual is replaced.
fn safe_file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() {
        "_".to_string()
    } else {
        stem
    }
}
