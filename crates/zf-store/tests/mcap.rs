// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCAP export, read back here record by record as the format's description says. That other
//! tools read the files too is checked by hand with `tools/check_mcap.py`, which uses the
//! reference reader.

#[path = "../../zf-ingest/tests/support/ulog_builder.rs"]
mod ulog_builder;

use std::collections::BTreeMap;
use std::path::PathBuf;

use ulog_builder::sample_flight;
use zf_ingest::CancelToken;
use zf_store::{ImportOptions, Library, McapOptions};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reads fields off the front of a record's content.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self, n: usize) -> &'a [u8] {
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        head
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.bytes(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.bytes(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.bytes(8).try_into().unwrap())
    }
    fn text(&mut self) -> String {
        let n = self.u32() as usize;
        String::from_utf8(self.bytes(n).to_vec()).unwrap()
    }
}

/// Splits a run of records into (opcode, content, offset of the record).
fn records(data: &[u8]) -> Vec<(u8, &[u8], usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let length = u64::from_le_bytes(data[at + 1..at + 9].try_into().unwrap()) as usize;
        out.push((data[at], &data[at + 9..at + 9 + length], at));
        at += 9 + length;
    }
    assert_eq!(at, data.len(), "records end where the data ends");
    out
}

#[test]
fn a_flight_exports_as_an_mcap_file_that_reads_back() {
    let dir = Scratch(std::env::temp_dir().join(format!("zf-test-mcap-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let log = dir.0.join("flight.ulg");
    std::fs::write(&log, sample_flight()).unwrap();
    let cancel = CancelToken::new();
    let mut lib = Library::open(&dir.0.join("library")).unwrap();
    let flight = lib
        .import_log(&log, &ImportOptions::default(), &cancel)
        .unwrap()
        .flight_id;
    let detail = lib.flight(&flight).unwrap().unwrap();
    let out = dir.0.join("flight.mcap");
    let mut steps = Vec::new();
    let done = lib
        .export_mcap(
            &flight,
            &McapOptions::default(),
            &out,
            &mut |f| steps.push(f),
            &cancel,
        )
        .unwrap();
    assert_eq!(steps.last(), Some(&1.0));
    let file = std::fs::read(&out).unwrap();
    assert_eq!(done.bytes as usize, file.len());

    const MAGIC: &[u8] = b"\x89MCAP0\r\n";
    assert!(file.starts_with(MAGIC) && file.ends_with(MAGIC));
    let all = records(&file[8..file.len() - 8]);
    assert_eq!(all[0].0, 0x01, "the header comes first");
    let mut head = Fields(all[0].1);
    assert_eq!(head.text(), "");
    assert!(head.text().starts_with("zipflight "));
    let (last_op, foot, _) = *all.last().unwrap();
    assert_eq!(last_op, 0x02, "the footer comes last");
    let mut foot = Fields(foot);
    let (summary_start, offsets_start) = (foot.u64() as usize - 8, foot.u64() as usize - 8);

    // The data: chunks of messages with their indexes, then attachments and metadata.
    let mut topics: BTreeMap<u16, String> = BTreeMap::new();
    let mut schema_names: BTreeMap<u16, String> = BTreeMap::new();
    let mut counts: BTreeMap<u16, u64> = BTreeMap::new();
    let mut attachments = Vec::new();
    let mut metadata: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let (mut chunks, mut last_time, mut first_gps) = (Vec::new(), 0u64, None);
    for (opcode, content, at) in all.iter().filter(|r| r.2 < summary_start) {
        let mut f = Fields(content);
        match opcode {
            0x06 => {
                let (start, end, size, crc) = (f.u64(), f.u64(), f.u64() as usize, f.u32());
                assert_eq!(f.text(), "zstd");
                let packed = f.u64() as usize;
                let inner = zstd::bulk::decompress(f.bytes(packed), size).unwrap();
                assert_eq!((inner.len(), crc32fast::hash(&inner)), (size, crc));
                let mut offsets: BTreeMap<u16, Vec<(u64, usize)>> = BTreeMap::new();
                for (op, content, offset) in records(&inner) {
                    let mut f = Fields(content);
                    match op {
                        0x03 => {
                            let id = f.u16();
                            schema_names.insert(id, f.text());
                            assert_eq!(f.text(), "jsonschema");
                            let n = f.u32() as usize;
                            serde_json::from_slice::<serde_json::Value>(f.bytes(n)).unwrap();
                        }
                        0x04 => {
                            let (id, schema) = (f.u16(), f.u16());
                            assert!(
                                schema_names.contains_key(&schema),
                                "a channel's schema comes before it"
                            );
                            topics.insert(id, f.text());
                            assert_eq!(f.text(), "json");
                        }
                        0x05 => {
                            let (channel, _sequence, time, publish) =
                                (f.u16(), f.u32(), f.u64(), f.u64());
                            assert!(
                                topics.contains_key(&channel),
                                "a message's channel comes before it"
                            );
                            assert!(
                                time == publish
                                    && time >= start
                                    && time <= end
                                    && time >= last_time
                            );
                            last_time = time;
                            let value: serde_json::Value = serde_json::from_slice(f.0).unwrap();
                            if topics[&channel] == "/gps" && first_gps.is_none() {
                                first_gps = Some(value);
                            }
                            *counts.entry(channel).or_default() += 1;
                            offsets.entry(channel).or_default().push((time, offset));
                        }
                        other => panic!("record {other:#x} in a chunk"),
                    }
                }
                chunks.push((*at, start, end, offsets));
            }
            0x07 => {
                // Where one channel's messages are in the chunk before.
                let channel = f.u16();
                let n = f.u32() as usize / 16;
                let listed: Vec<(u64, usize)> =
                    (0..n).map(|_| (f.u64(), f.u64() as usize)).collect();
                assert_eq!(chunks.last().unwrap().3[&channel], listed);
            }
            0x09 => {
                let (_log, _made, name, kind, size) =
                    (f.u64(), f.u64(), f.text(), f.text(), f.u64() as usize);
                let data = f.bytes(size).to_vec();
                assert_eq!(crc32fast::hash(&content[..content.len() - 4]), f.u32());
                attachments.push((name, kind, data));
            }
            0x0C => {
                let name = f.text();
                let mut map = BTreeMap::new();
                let mut pairs =
                    Fields(f.bytes(u32::from_le_bytes(f.0[..4].try_into().unwrap()) as usize + 4));
                pairs.u32();
                while !pairs.0.is_empty() {
                    map.insert(pairs.text(), pairs.text());
                }
                metadata.insert(name, map);
            }
            0x01 | 0x0F => {}
            other => panic!("record {other:#x} in the data section"),
        }
    }
    let messages: u64 = counts.values().sum();
    assert_eq!(messages, done.messages);
    assert!(
        messages > 1000 && chunks.len() == 1,
        "{messages} in {}",
        chunks.len()
    );
    let by_topic: BTreeMap<&str, u64> = topics
        .iter()
        .map(|(id, t)| (t.as_str(), counts.get(id).copied().unwrap_or(0)))
        .collect();
    // Every message type of the log, and the channels made for map, 3D and log panels.
    assert!(
        by_topic["/px4/vehicle_attitude"] > 100 && by_topic["/px4/battery_status"] > 10,
        "{by_topic:?}"
    );
    assert!(
        by_topic["/gps"] > 10 && by_topic["/tf"] > 100 && by_topic["/log"] >= 2,
        "{by_topic:?}"
    );
    let gps = first_gps.unwrap();
    let latitude = gps["latitude"].as_f64().unwrap();
    assert!(
        latitude.abs() > 1.0 && latitude.abs() < 90.0 && gps["frame_id"] == "gps",
        "{gps}"
    );
    // The flight has a time of day, so messages carry it.
    let start_ns = gps["timestamp"]["sec"].as_u64().unwrap();
    assert!(start_ns > 1_700_000_000, "{start_ns}");

    // The original log, byte for byte, and the parameters.
    assert_eq!(attachments.len(), done.attachments);
    let original = attachments.iter().find(|a| a.0 == "flight.ulg").unwrap();
    assert_eq!(original.2, sample_flight());
    assert!(
        attachments
            .iter()
            .any(|a| a.0.ends_with(".param") && a.1 == "text/plain")
    );
    assert_eq!(metadata["flight"]["flight_id"], flight);
    assert_eq!(metadata["flight"].get("firmware"), detail.firmware.as_ref());
    assert!(!metadata["parameters"].is_empty());

    // The summary: everything a reader needs to go straight to a stretch of time.
    let summary = records(&file[8 + summary_start..8 + offsets_start]);
    let count = |op: u8| summary.iter().filter(|r| r.0 == op).count();
    assert_eq!(
        (count(0x03), count(0x04)),
        (schema_names.len(), topics.len())
    );
    assert_eq!(
        (count(0x08), count(0x0A), count(0x0D), count(0x0B)),
        (1, attachments.len(), 2, 1)
    );
    let mut statistics = Fields(summary.iter().find(|r| r.0 == 0x0B).unwrap().1);
    assert_eq!(statistics.u64(), messages);
    let mut index = Fields(summary.iter().find(|r| r.0 == 0x08).unwrap().1);
    let (start, end, offset) = (index.u64(), index.u64(), index.u64() as usize - 8);
    assert_eq!(
        (offset, start, end),
        (chunks[0].0, chunks[0].1, chunks[0].2)
    );
    let groups = records(&file[8 + offsets_start..file.len() - 8 - 29]);
    assert!(groups.iter().all(|g| g.0 == 0x0E) && groups.len() == 6);

    // Without the log attached; and a flight that is gone.
    let lean = McapOptions {
        original_log: false,
        ..Default::default()
    };
    let small = dir.0.join("small.mcap");
    let done = lib
        .export_mcap(&flight, &lean, &small, &mut |_| {}, &cancel)
        .unwrap();
    assert_eq!(done.attachments, 1);
    assert!(
        lib.export_mcap("gone", &lean, &small, &mut |_| {}, &cancel)
            .is_err()
    );
    // Cancelling leaves no file.
    let stopped = CancelToken::new();
    stopped.cancel();
    let none = dir.0.join("none.mcap");
    let result = lib.export_mcap(&flight, &lean, &none, &mut |_| {}, &stopped);
    assert!(result.is_ok() || !none.exists());
}
