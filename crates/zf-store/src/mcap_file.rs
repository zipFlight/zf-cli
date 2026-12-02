// SPDX-License-Identifier: AGPL-3.0-or-later
//! A writer for MCAP files (<https://mcap.dev/spec>), as much of the format as an export
//! needs: schemas, channels and messages in compressed chunks, attachments, metadata, and the
//! summary with indexes that lets a reader go straight to a stretch of time.
//!
//! Written here rather than taken from the `mcap` crate because that crate's dependencies
//! change the build of code generators used by the database library, which then compiles
//! again from scratch (about half an hour). The format is small and stable.

use std::collections::BTreeMap;
use std::io::{self, Seek, Write};

const MAGIC: &[u8] = b"\x89MCAP0\r\n";
/// A chunk is closed once it holds about this much.
const CHUNK_BYTES: usize = 4 << 20;

mod op {
    pub const HEADER: u8 = 0x01;
    pub const FOOTER: u8 = 0x02;
    pub const SCHEMA: u8 = 0x03;
    pub const CHANNEL: u8 = 0x04;
    pub const MESSAGE: u8 = 0x05;
    pub const CHUNK: u8 = 0x06;
    pub const MESSAGE_INDEX: u8 = 0x07;
    pub const CHUNK_INDEX: u8 = 0x08;
    pub const ATTACHMENT: u8 = 0x09;
    pub const ATTACHMENT_INDEX: u8 = 0x0A;
    pub const STATISTICS: u8 = 0x0B;
    pub const METADATA: u8 = 0x0C;
    pub const METADATA_INDEX: u8 = 0x0D;
    pub const SUMMARY_OFFSET: u8 = 0x0E;
    pub const DATA_END: u8 = 0x0F;
}

/// The bytes of one record's content, built up field by field.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    fn u16(mut self, v: u16) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(mut self, v: u32) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(mut self, v: u64) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn text(self, v: &str) -> Self {
        self.u32(v.len() as u32).raw(v.as_bytes())
    }
    fn raw(mut self, v: &[u8]) -> Self {
        self.0.extend_from_slice(v);
        self
    }
    /// Something with its length in bytes before it, as maps and arrays are written.
    fn sized(self, inner: Bytes) -> Self {
        self.u32(inner.0.len() as u32).raw(&inner.0)
    }
    fn text_map(self, map: &BTreeMap<String, String>) -> Self {
        let inner = map
            .iter()
            .fold(Bytes::default(), |b, (k, v)| b.text(k).text(v));
        self.sized(inner)
    }
}

fn record(out: &mut Vec<u8>, opcode: u8, content: &Bytes) {
    out.push(opcode);
    out.extend_from_slice(&(content.0.len() as u64).to_le_bytes());
    out.extend_from_slice(&content.0);
}

struct ChunkIndex {
    start: u64,
    end: u64,
    offset: u64,
    length: u64,
    index_offsets: BTreeMap<u16, u64>,
    index_length: u64,
    compressed: u64,
    uncompressed: u64,
}

/// What a finished file holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Written {
    pub messages: u64,
    pub channels: usize,
    pub attachments: usize,
    pub chunks: usize,
}

pub struct McapWriter<W: Write + Seek> {
    out: W,
    /// Schema and channel records, kept to be repeated in the summary.
    schemas: Vec<Vec<u8>>,
    channels: Vec<Vec<u8>>,
    /// The chunk being filled: its records, and where each channel's messages are in it.
    chunk: Vec<u8>,
    chunk_times: Option<(u64, u64)>,
    chunk_index: BTreeMap<u16, Vec<(u64, u64)>>,
    chunk_indexes: Vec<ChunkIndex>,
    attachment_indexes: Vec<Vec<u8>>,
    metadata_indexes: Vec<Vec<u8>>,
    counts: BTreeMap<u16, u64>,
    times: Option<(u64, u64)>,
}

impl<W: Write + Seek> McapWriter<W> {
    pub fn new(mut out: W, library: &str) -> io::Result<Self> {
        out.write_all(MAGIC)?;
        let mut head = Vec::new();
        record(
            &mut head,
            op::HEADER,
            &Bytes::default().text("").text(library),
        );
        out.write_all(&head)?;
        Ok(McapWriter {
            out,
            schemas: Vec::new(),
            channels: Vec::new(),
            chunk: Vec::new(),
            chunk_times: None,
            chunk_index: BTreeMap::new(),
            chunk_indexes: Vec::new(),
            attachment_indexes: Vec::new(),
            metadata_indexes: Vec::new(),
            counts: BTreeMap::new(),
            times: None,
        })
    }

    /// Adds a schema and returns its id, to give to [`Self::add_channel`].
    pub fn add_schema(&mut self, name: &str, encoding: &str, data: &[u8]) -> u16 {
        let id = self.schemas.len() as u16 + 1;
        let content = Bytes::default()
            .u16(id)
            .text(name)
            .text(encoding)
            .u32(data.len() as u32)
            .raw(data);
        let mut bytes = Vec::new();
        record(&mut bytes, op::SCHEMA, &content);
        self.chunk.extend_from_slice(&bytes);
        self.schemas.push(bytes);
        id
    }

    /// Adds a channel and returns its id, to give to [`Self::message`].
    pub fn add_channel(&mut self, schema: u16, topic: &str, message_encoding: &str) -> u16 {
        let id = self.channels.len() as u16;
        let content = Bytes::default()
            .u16(id)
            .u16(schema)
            .text(topic)
            .text(message_encoding)
            .text_map(&BTreeMap::new());
        let mut bytes = Vec::new();
        record(&mut bytes, op::CHANNEL, &content);
        self.chunk.extend_from_slice(&bytes);
        self.channels.push(bytes);
        id
    }

    /// Writes one message; `time_ns` is both when it was logged and when it was published.
    pub fn message(
        &mut self,
        channel: u16,
        sequence: u32,
        time_ns: u64,
        data: &[u8],
    ) -> io::Result<()> {
        let at = self.chunk.len() as u64;
        self.chunk.push(op::MESSAGE);
        self.chunk
            .extend_from_slice(&(22 + data.len() as u64).to_le_bytes());
        self.chunk.extend_from_slice(&channel.to_le_bytes());
        self.chunk.extend_from_slice(&sequence.to_le_bytes());
        self.chunk.extend_from_slice(&time_ns.to_le_bytes());
        self.chunk.extend_from_slice(&time_ns.to_le_bytes());
        self.chunk.extend_from_slice(data);
        self.chunk_index
            .entry(channel)
            .or_default()
            .push((time_ns, at));
        let widen = |times: Option<(u64, u64)>| match times {
            Some((a, b)) => Some((a.min(time_ns), b.max(time_ns))),
            None => Some((time_ns, time_ns)),
        };
        self.chunk_times = widen(self.chunk_times);
        self.times = widen(self.times);
        *self.counts.entry(channel).or_default() += 1;
        if self.chunk.len() >= CHUNK_BYTES {
            self.end_chunk()?;
        }
        Ok(())
    }

    fn end_chunk(&mut self) -> io::Result<()> {
        if self.chunk.is_empty() {
            return Ok(());
        }
        let (start, end) = self.chunk_times.take().unwrap_or((0, 0));
        let packed = zstd::bulk::compress(&self.chunk, 3)?;
        let content = Bytes::default()
            .u64(start)
            .u64(end)
            .u64(self.chunk.len() as u64)
            .u32(crc32fast::hash(&self.chunk))
            .text("zstd")
            .u64(packed.len() as u64)
            .raw(&packed);
        let offset = self.out.stream_position()?;
        let mut bytes = Vec::with_capacity(content.0.len() + 9);
        record(&mut bytes, op::CHUNK, &content);
        self.out.write_all(&bytes)?;
        let length = bytes.len() as u64;
        // After the chunk, where each channel's messages are in it.
        let mut index_offsets = BTreeMap::new();
        let mut index_length = 0u64;
        for (channel, places) in std::mem::take(&mut self.chunk_index) {
            let list = places
                .iter()
                .fold(Bytes::default(), |b, (time, at)| b.u64(*time).u64(*at));
            let mut bytes = Vec::new();
            record(
                &mut bytes,
                op::MESSAGE_INDEX,
                &Bytes::default().u16(channel).sized(list),
            );
            index_offsets.insert(channel, offset + length + index_length);
            index_length += bytes.len() as u64;
            self.out.write_all(&bytes)?;
        }
        self.chunk_indexes.push(ChunkIndex {
            start,
            end,
            offset,
            length,
            index_offsets,
            index_length,
            compressed: packed.len() as u64,
            uncompressed: self.chunk.len() as u64,
        });
        self.chunk.clear();
        Ok(())
    }

    /// Stores a file inside this one. `bytes` yields its content, `length` bytes in all.
    pub fn attachment(
        &mut self,
        name: &str,
        media_type: &str,
        log_time_ns: u64,
        create_time_ns: u64,
        length: u64,
        bytes: &mut dyn io::Read,
    ) -> io::Result<()> {
        self.end_chunk()?;
        let offset = self.out.stream_position()?;
        let head = Bytes::default()
            .u64(log_time_ns)
            .u64(create_time_ns)
            .text(name)
            .text(media_type)
            .u64(length);
        let total = head.0.len() as u64 + length + 4;
        let mut crc = crc32fast::Hasher::new();
        let mut start = vec![op::ATTACHMENT];
        start.extend_from_slice(&total.to_le_bytes());
        start.extend_from_slice(&head.0);
        self.out.write_all(&start)?;
        crc.update(&head.0);
        let mut block = vec![0u8; 1 << 20];
        let mut left = length;
        while left > 0 {
            let want = block.len().min(left as usize);
            let read = bytes.read(&mut block[..want])?;
            if read == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("{name} is shorter than it was said to be"),
                ));
            }
            self.out.write_all(&block[..read])?;
            crc.update(&block[..read]);
            left -= read as u64;
        }
        self.out.write_all(&crc.finalize().to_le_bytes())?;
        let index = Bytes::default()
            .u64(offset)
            .u64(9 + total)
            .u64(log_time_ns)
            .u64(create_time_ns)
            .u64(length)
            .text(name)
            .text(media_type);
        let mut bytes = Vec::new();
        record(&mut bytes, op::ATTACHMENT_INDEX, &index);
        self.attachment_indexes.push(bytes);
        Ok(())
    }

    /// Stores a named set of texts.
    pub fn metadata(&mut self, name: &str, values: &BTreeMap<String, String>) -> io::Result<()> {
        self.end_chunk()?;
        let offset = self.out.stream_position()?;
        let mut bytes = Vec::new();
        record(
            &mut bytes,
            op::METADATA,
            &Bytes::default().text(name).text_map(values),
        );
        self.out.write_all(&bytes)?;
        let index = Bytes::default()
            .u64(offset)
            .u64(bytes.len() as u64)
            .text(name);
        let mut bytes = Vec::new();
        record(&mut bytes, op::METADATA_INDEX, &index);
        self.metadata_indexes.push(bytes);
        Ok(())
    }

    /// Writes the summary and the end of the file.
    pub fn finish(mut self) -> io::Result<(W, Written)> {
        self.end_chunk()?;
        let mut end = Vec::new();
        record(&mut end, op::DATA_END, &Bytes::default().u32(0));
        self.out.write_all(&end)?;

        let summary_start = self.out.stream_position()?;
        let messages: u64 = self.counts.values().sum();
        let (first, last) = self.times.unwrap_or((0, 0));
        let per_channel = self
            .counts
            .iter()
            .fold(Bytes::default(), |b, (channel, n)| b.u16(*channel).u64(*n));
        let statistics = Bytes::default()
            .u64(messages)
            .u16(self.schemas.len() as u16)
            .u32(self.channels.len() as u32)
            .u32(self.attachment_indexes.len() as u32)
            .u32(self.metadata_indexes.len() as u32)
            .u32(self.chunk_indexes.len() as u32)
            .u64(first)
            .u64(last)
            .sized(per_channel);
        let mut statistics_record = Vec::new();
        record(&mut statistics_record, op::STATISTICS, &statistics);
        let chunk_records: Vec<Vec<u8>> = self
            .chunk_indexes
            .iter()
            .map(|c| {
                let offsets = c
                    .index_offsets
                    .iter()
                    .fold(Bytes::default(), |b, (channel, at)| {
                        b.u16(*channel).u64(*at)
                    });
                let content = Bytes::default()
                    .u64(c.start)
                    .u64(c.end)
                    .u64(c.offset)
                    .u64(c.length)
                    .sized(offsets)
                    .u64(c.index_length)
                    .text("zstd")
                    .u64(c.compressed)
                    .u64(c.uncompressed);
                let mut bytes = Vec::new();
                record(&mut bytes, op::CHUNK_INDEX, &content);
                bytes
            })
            .collect();
        // The summary in groups, with a note of where each group is.
        let groups: [(u8, &[Vec<u8>]); 6] = [
            (op::SCHEMA, &self.schemas),
            (op::CHANNEL, &self.channels),
            (op::STATISTICS, std::slice::from_ref(&statistics_record)),
            (op::CHUNK_INDEX, &chunk_records),
            (op::ATTACHMENT_INDEX, &self.attachment_indexes),
            (op::METADATA_INDEX, &self.metadata_indexes),
        ];
        let mut offsets = Vec::new();
        for (opcode, records) in groups {
            if records.is_empty() {
                continue;
            }
            let start = self.out.stream_position()?;
            for bytes in records {
                self.out.write_all(bytes)?;
            }
            let length = self.out.stream_position()? - start;
            record(
                &mut offsets,
                op::SUMMARY_OFFSET,
                &Bytes::default().u8(opcode).u64(start).u64(length),
            );
        }
        let offsets_start = self.out.stream_position()?;
        self.out.write_all(&offsets)?;
        let mut foot = Vec::new();
        record(
            &mut foot,
            op::FOOTER,
            &Bytes::default()
                .u64(summary_start)
                .u64(offsets_start)
                .u32(0),
        );
        self.out.write_all(&foot)?;
        self.out.write_all(MAGIC)?;
        self.out.flush()?;
        let written = Written {
            messages,
            channels: self.channels.len(),
            attachments: self.attachment_indexes.len(),
            chunks: self.chunk_indexes.len(),
        };
        Ok((self.out, written))
    }
}
