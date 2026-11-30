// SPDX-License-Identifier: AGPL-3.0-or-later
//! Minimal columnar ArduPilot DataFlash decoder used by the M0 spikes.
//! It shows the speed a purpose-built parser can reach; it is not the M1 parser.

/// One message type decoded into columns.
pub struct Table {
    pub name: String,
    pub len: usize,
    /// DataFlash format characters, one per column.
    pub kinds: Vec<u8>,
    pub labels: Vec<String>,
    /// Column values as f64 (strings and arrays are NaN).
    pub cols: Vec<Vec<f64>>,
}

impl Table {
    pub fn rows(&self) -> usize {
        self.cols.first().map_or(0, Vec::len)
    }
}

/// Decodes a whole log. Returns the tables and the number of bytes skipped while resynchronising.
pub fn decode(data: &[u8]) -> (Vec<Table>, u64) {
    let mut fmts: Vec<Option<Table>> = (0..256).map(|_| None).collect();
    let (mut pos, mut skipped) = (0usize, 0u64);
    let cstr = |b: &[u8]| {
        String::from_utf8_lossy(b)
            .trim_end_matches('\0')
            .to_string()
    };
    while pos + 3 <= data.len() {
        if data[pos] != 0xA3 || data[pos + 1] != 0x95 {
            pos += 1;
            skipped += 1;
            continue;
        }
        let id = data[pos + 2] as usize;
        if id == 0x80 {
            if pos + 89 > data.len() {
                break;
            }
            let p = &data[pos + 3..pos + 89];
            let kinds: Vec<u8> = p[6..22].iter().copied().filter(|&c| c != 0).collect();
            let labels: Vec<String> = cstr(&p[22..86]).split(',').map(str::to_string).collect();
            fmts[p[0] as usize] = Some(Table {
                name: cstr(&p[2..6]),
                len: p[1] as usize,
                cols: vec![Vec::new(); kinds.len()],
                kinds,
                labels,
            });
            pos += 89;
            continue;
        }
        let Some(f) = fmts[id].as_mut() else {
            pos += 1;
            skipped += 1;
            continue;
        };
        if pos + f.len > data.len() {
            break;
        }
        // A valid message is followed by another header (or end of file); otherwise resync.
        let next = pos + f.len;
        if next + 1 < data.len() && (data[next] != 0xA3 || data[next + 1] != 0x95) {
            pos += 1;
            skipped += 1;
            continue;
        }
        let mut o = pos + 3;
        for (i, &k) in f.kinds.iter().enumerate() {
            let b = &data[o..];
            let (v, n) = match k {
                b'b' => (b[0] as i8 as f64, 1),
                b'B' | b'M' => (b[0] as f64, 1),
                b'h' => (i16::from_le_bytes([b[0], b[1]]) as f64, 2),
                b'H' => (u16::from_le_bytes([b[0], b[1]]) as f64, 2),
                b'c' => (i16::from_le_bytes([b[0], b[1]]) as f64 / 100.0, 2),
                b'C' => (u16::from_le_bytes([b[0], b[1]]) as f64 / 100.0, 2),
                b'i' => (i32::from_le_bytes(b[..4].try_into().unwrap()) as f64, 4),
                b'I' => (u32::from_le_bytes(b[..4].try_into().unwrap()) as f64, 4),
                b'e' => (
                    i32::from_le_bytes(b[..4].try_into().unwrap()) as f64 / 100.0,
                    4,
                ),
                b'E' => (
                    u32::from_le_bytes(b[..4].try_into().unwrap()) as f64 / 100.0,
                    4,
                ),
                b'L' => (
                    i32::from_le_bytes(b[..4].try_into().unwrap()) as f64 / 1e7,
                    4,
                ),
                b'f' => (f32::from_le_bytes(b[..4].try_into().unwrap()) as f64, 4),
                b'd' => (f64::from_le_bytes(b[..8].try_into().unwrap()), 8),
                b'q' => (i64::from_le_bytes(b[..8].try_into().unwrap()) as f64, 8),
                b'Q' => (u64::from_le_bytes(b[..8].try_into().unwrap()) as f64, 8),
                b'n' => (f64::NAN, 4),
                b'N' => (f64::NAN, 16),
                b'Z' | b'a' => (f64::NAN, 64),
                _ => (f64::NAN, 0),
            };
            f.cols[i].push(v);
            o += n;
        }
        pos = next;
    }
    (fmts.into_iter().flatten().collect(), skipped)
}
