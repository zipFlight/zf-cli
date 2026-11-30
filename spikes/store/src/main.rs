// SPDX-License-Identifier: AGPL-3.0-or-later
//! M0 spike 4: import a DataFlash log into per-message Parquet files and time the
//! plot-downsampling queries DuckDB runs over them.
//!
//! Usage: spike-store <log.bin> <out_dir>

use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use arrow::array::{ArrayRef, Float32Array, Float64Array, Int32Array, Int64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use duckdb::Connection;
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;

const ROW_GROUP: usize = 65_536;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (log, out) = (&args[1], Path::new(&args[2]));
    std::fs::create_dir_all(out).unwrap();
    let log_bytes = std::fs::metadata(log).unwrap().len();

    // ---- import: parse, then write one Parquet file per message type
    let t0 = Instant::now();
    let data = std::fs::read(log).unwrap();
    let (tables, _) = spike_parsers::decode(&data);
    let parse_s = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let mut parquet_bytes = 0u64;
    for t in tables.iter().filter(|t| t.rows() > 0) {
        let path = out.join(format!("{}.parquet", t.name));
        write_parquet(t, &path);
        parquet_bytes += std::fs::metadata(&path).unwrap().len();
    }
    let write_s = t1.elapsed().as_secs_f64();
    let mb = log_bytes as f64 / 1048576.0;
    println!(
        "import: log={mb:.1} MB  parse={parse_s:.2}s  parquet write={write_s:.2}s  total={:.2}s  ({:.0} MB/s)",
        parse_s + write_s,
        mb / (parse_s + write_s)
    );
    println!(
        "size: parquet={:.1} MB  ({:.0}% of log)",
        parquet_bytes as f64 / 1048576.0,
        100.0 * parquet_bytes as f64 / log_bytes as f64
    );

    // ---- queries
    let conn = Connection::open_in_memory().unwrap();
    let imu = out.join("IMU.parquet").display().to_string();
    let att = out.join("ATT.parquet").display().to_string();
    let (t_min, t_max): (i64, i64) = conn
        .query_row(
            &format!("SELECT min(TimeUS), max(TimeUS) FROM read_parquet('{imu}')"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    println!("range: {:.1} s of data", (t_max - t_min) as f64 / 1e6);

    let buckets = 2000;
    let downsample = |path: &str, col: &str, filter: &str, a: i64, b: i64| -> String {
        format!(
            "SELECT bucket, min(TimeUS), min(v), max(v) FROM (
               SELECT TimeUS, \"{col}\" AS v,
                      CAST(floor((TimeUS - {a}) * {buckets}.0 / ({b} - {a} + 1)) AS INTEGER) AS bucket
               FROM read_parquet('{path}')
               WHERE TimeUS BETWEEN {a} AND {b} {filter})
             GROUP BY bucket ORDER BY bucket"
        )
    };
    let mid = (t_min + t_max) / 2;
    let cases = [
        (
            "IMU.GyrX inst 0, full 30 min (1.8M rows -> 2000 buckets)",
            downsample(&imu, "GyrX", "AND I = 0", t_min, t_max),
        ),
        (
            "IMU.GyrX inst 0, 60 s window",
            downsample(&imu, "GyrX", "AND I = 0", mid, mid + 60_000_000),
        ),
        (
            "IMU.GyrX inst 0, 2 s window (raw-ish)",
            downsample(&imu, "GyrX", "AND I = 0", mid, mid + 2_000_000),
        ),
        (
            "ATT.Roll, full 30 min (720k rows)",
            downsample(&att, "Roll", "", t_min, t_max),
        ),
        (
            "ATT.Roll, 60 s window",
            downsample(&att, "Roll", "", mid, mid + 60_000_000),
        ),
    ];
    for (name, sql) in &cases {
        let mut times = Vec::new();
        let mut rows = 0;
        for _ in 0..6 {
            let t = Instant::now();
            let mut stmt = conn.prepare(sql).unwrap();
            rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i32>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, f64>(2)?,
                        r.get::<_, f64>(3)?,
                    ))
                })
                .unwrap()
                .count();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let first = times[0];
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "query: {name}: first={first:.1} ms  median={:.1} ms  rows={rows}",
            times[times.len() / 2]
        );
    }

    // ---- value at a time (map marker / overlay lookups)
    let t = Instant::now();
    let n = 200;
    for i in 0..n {
        let at = t_min + (t_max - t_min) / n * i;
        let _: f64 = conn
            .query_row(
                &format!("SELECT Roll FROM read_parquet('{att}') WHERE TimeUS >= {at} ORDER BY TimeUS LIMIT 1"),
                [],
                |r| r.get(0),
            )
            .unwrap();
    }
    println!(
        "query: ATT.Roll at one time: {:.2} ms each",
        t.elapsed().as_secs_f64() * 1000.0 / n as f64
    );
}

fn write_parquet(t: &spike_parsers::Table, path: &Path) {
    let mut fields = Vec::new();
    for (label, &k) in t.labels.iter().zip(&t.kinds) {
        let dt = match k {
            b'f' => DataType::Float32,
            b'q' | b'Q' => DataType::Int64,
            b'b' | b'B' | b'M' | b'h' | b'H' | b'i' => DataType::Int32,
            _ => DataType::Float64,
        };
        fields.push(Field::new(label, dt, false));
    }
    let schema = Arc::new(Schema::new(fields));
    let props = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::try_new(3).unwrap()))
        .set_max_row_group_row_count(Some(ROW_GROUP))
        .build();
    let mut writer =
        ArrowWriter::try_new(File::create(path).unwrap(), schema.clone(), Some(props)).unwrap();
    let rows = t.rows();
    let mut start = 0;
    while start < rows {
        let end = (start + ROW_GROUP).min(rows);
        let arrays: Vec<ArrayRef> = schema
            .fields()
            .iter()
            .zip(&t.cols)
            .map(|(f, col)| -> ArrayRef {
                let s = &col[start..end];
                match f.data_type() {
                    DataType::Float32 => {
                        Arc::new(Float32Array::from_iter_values(s.iter().map(|&v| v as f32)))
                    }
                    DataType::Int64 => {
                        Arc::new(Int64Array::from_iter_values(s.iter().map(|&v| v as i64)))
                    }
                    DataType::Int32 => {
                        Arc::new(Int32Array::from_iter_values(s.iter().map(|&v| v as i32)))
                    }
                    _ => Arc::new(Float64Array::from(s.to_vec())),
                }
            })
            .collect();
        writer
            .write(&RecordBatch::try_new(schema.clone(), arrays).unwrap())
            .unwrap();
        start = end;
    }
    writer.close().unwrap();
}
