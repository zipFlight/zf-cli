# 0003: Log parser crates

Date: 2026-11-30. Code: `spikes/parsers`.

## Decision

- **ArduPilot `.bin`: write our own parser in `zf-ingest`.** Use `ardupilot-binlog` and pymavlink
  as test oracles, not as dependencies.
- **PX4 `.ulg`: depend on the `px4-ulog` crate.** Keep `yule_log` as the fallback.

## What was tested

| Crate | Version | Licence | Notes |
|---|---|---|---|
| `ardupilot-binlog` | 0.2.0 | MIT OR Apache-2.0 | Streaming iterator over any `Read` |
| `rust_dataflash_parser` | 0.2.1 | MIT | Loads the whole file, columnar output, splits instances |
| In-house baseline | n/a | AGPL | About 100 lines, columnar, in `spikes/parsers/src/lib.rs` |
| `px4-ulog` | 0.6.1 | MIT | From the PX4 organisation; streaming callbacks, one dependency |
| `yule_log` | 0.4.0 | MIT | Streaming iterator, owned values |

Not tested: `dflog` 0.2.0 needs Rust 1.98, newer than the installed 1.97. `flightlog-core` 0.3.0
was not evaluated for lack of time; it advertises crash-log recovery and is worth a look in M1.

Test data: a 151 MB synthetic 30-minute log (4.47 million messages, two IMUs at 1 kHz), the same
log with 64 bytes of garbage written every 5 MB (30 places), the real ArduPlane log from
pymavlink's test suite (64 KB), and two PX4 sample logs from pyulog.

## Results: ArduPilot

| Parser | Clean log | Messages | Corrupted log |
|---|---|---|---|
| `ardupilot-binlog` | 1.19 s, 127 MB/s | 4,473,000 | Lost 58 messages; **decoded garbage as data** |
| `rust_dataflash_parser` | 1.40 s, 108 MB/s | 4,473,000 | Lost 58 messages; **decoded garbage as data** |
| In-house baseline | 0.37 s, 406 MB/s | 4,473,000 | Lost 88 messages; no garbage values |

- All three agree with pymavlink on the real log: 1,599 messages in 46 types, and identical sums
  for `BAT.Volt` and `ATT.Roll`.
- On the corrupted log both crates resynchronise on the next header bytes but accept whatever
  follows. The sum of `ATT.Roll` changed from -267.6 to 2.6e14, so at least one bogus message
  reached the output. The baseline checks that a message is followed by another header before
  accepting it. It drops a few more messages and lets none through.
- Neither crate scales latitude and longitude (`L` type); both return the raw integer.
- `rust_dataflash_parser` reads units from `FMTU` records. That could not be checked here because
  neither test log contains them.

## Results: PX4

| Parser | `sample.ulg` (4 MB) | Rows | Matches pyulog |
|---|---|---|---|
| `px4-ulog` | 29 ms, 132 MB/s | 64,542 in 15 topics | Yes |
| `yule_log` | 72 ms, 54 MB/s | 64,542 in 15 topics | Yes |

Both also match pyulog on `sample_px4_events.ulg` (29,480 rows in 69 topics). `px4-ulog` reports
whether a log ended cleanly, was truncated or had a malformed record.

## Why

- Every parser clears the import budget of 10 MB/s by a factor of ten or more, so speed alone
  does not decide this.
- For ArduPilot, the parts that matter to ZipFlight are missing from both crates or differ from
  our design: validation after corruption, scaling of every type, units, instance handling, and
  writing straight into the `MessageSink` without one heap allocation per message. The format is
  simple enough that a purpose-built parser is a few hundred lines.
- For PX4, the format is more involved (nested types, appended data, multi-info), and `px4-ulog`
  is maintained by the PX4 organisation, streams without copying, and has one small dependency.

## Follow-up for M1

- Add the corrupted-log case to the parser tests, with the rule "never emit a value that pymavlink
  would not".
- Find a real log with `FMTU`, `UNIT` and `MULT` records for unit handling.
- Collect real crash and power-loss logs; synthetic corruption is not representative.
