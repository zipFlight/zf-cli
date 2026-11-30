#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Generate a large synthetic ArduPilot DataFlash log for the M0 spikes.

Message rates mimic a quad logging fast IMU data: two IMUs at 1 kHz, attitude at 400 Hz,
motor outputs at 50 Hz, battery and vibration at 10 Hz, GPS at 5 Hz.

Usage: gen_bin.py OUT.bin [minutes=30] [--corrupt]
  --corrupt  overwrite 64 bytes with garbage every 5 MB to test parser resynchronisation
"""
import struct
import sys

import numpy as np

HEAD = b"\xa3\x95"
FMT_ID = 128
SIZES = {"b": "i1", "B": "u1", "h": "<i2", "H": "<u2", "i": "<i4", "I": "<u4", "f": "<f4",
         "d": "<f8", "c": "<i2", "C": "<u2", "e": "<i4", "E": "<u4", "L": "<i4", "M": "u1",
         "q": "<i8", "Q": "<u8", "n": "S4", "N": "S16", "Z": "S64"}

DEFS = [  # id, name, format, columns, rate_hz, instances
    (129, "IMU", "QBffffff", "TimeUS,I,GyrX,GyrY,GyrZ,AccX,AccY,AccZ", 1000, 2),
    (130, "ATT", "Qffffff", "TimeUS,DesRoll,Roll,DesPitch,Pitch,DesYaw,Yaw", 400, 1),
    (131, "RCOU", "QHHHH", "TimeUS,C1,C2,C3,C4", 50, 1),
    (132, "BAT", "QBfff", "TimeUS,Inst,Volt,Curr,CurrTot", 10, 1),
    (133, "VIBE", "QBfffI", "TimeUS,IMU,VibeX,VibeY,VibeZ,Clip", 10, 2),
    (134, "GPS", "QBBIHBcLLeff", "TimeUS,I,Status,GMS,GWk,NSats,HDop,Lat,Lng,Alt,Spd,GCrs", 5, 1),
]


def dtype_for(fmt, cols):
    fields = [("h0", "u1"), ("h1", "u1"), ("id", "u1")]
    fields += [(c, SIZES[f]) for f, c in zip(fmt, cols.split(","))]
    return np.dtype(fields)


def fmt_record(mid, name, fmt, cols, length):
    return HEAD + bytes([FMT_ID]) + struct.pack(
        "<BB4s16s64s", mid, length, name.encode(), fmt.encode(), cols.encode())


def second_chunk(mid, name, fmt, cols, rate, instances, sec, rng):
    dt = dtype_for(fmt, cols)
    n = rate * instances
    a = np.zeros(n, dtype=dt)
    a["h0"], a["h1"], a["id"] = 0xA3, 0x95, mid
    k = np.repeat(np.arange(rate), instances)
    t = sec + k / rate
    a["TimeUS"] = ((5.0 + t) * 1e6).astype(np.uint64)
    inst = np.tile(np.arange(instances), rate)
    w = 2 * np.pi * t / 30.0
    if name == "IMU":
        a["I"] = inst
        for i, c in enumerate(("GyrX", "GyrY", "GyrZ")):
            a[c] = 0.2 * np.sin(40 * t + i) + rng.normal(0, 0.05, n)
        for i, c in enumerate(("AccX", "AccY")):
            a[c] = 0.5 * np.sin(3 * t + i) + rng.normal(0, 0.3, n)
        a["AccZ"] = -9.81 + rng.normal(0, 0.4, n)
    elif name == "ATT":
        a["DesRoll"] = 8 * np.sin(w); a["Roll"] = a["DesRoll"] + rng.normal(0, 0.3, n)
        a["DesPitch"] = -5 * np.cos(w); a["Pitch"] = a["DesPitch"] + rng.normal(0, 0.3, n)
        a["DesYaw"] = (np.degrees(w) + 90) % 360; a["Yaw"] = a["DesYaw"]
    elif name == "RCOU":
        for i, c in enumerate(("C1", "C2", "C3", "C4")):
            a[c] = (1500 + 120 * np.sin(w * 7 + i) + rng.normal(0, 8, n)).astype(np.uint16)
    elif name == "BAT":
        curr = 9 + 2 * np.sin(3 * w)
        a["Volt"] = 8.3 - 0.0008 * t - 0.03 * curr; a["Curr"] = curr; a["CurrTot"] = 2.5 * t
    elif name == "VIBE":
        a["IMU"] = inst
        a["VibeX"] = 8 + np.sin(t); a["VibeY"] = 9 + np.cos(t); a["VibeZ"] = 14 + 2 * np.sin(2 * t)
    elif name == "GPS":
        a["Status"], a["NSats"], a["HDop"], a["GWk"] = 3, 16, 70, 2394
        a["GMS"] = (380_000_000 + t * 1000).astype(np.uint32)
        a["Lat"] = ((36.7213 + 40 * np.sin(w) / 111_320) * 1e7).astype(np.int32)
        a["Lng"] = ((-4.4214 + 40 * np.cos(w) / 89_000) * 1e7).astype(np.int32)
        a["Alt"] = ((30 + 0.01 * t) * 100).astype(np.int32)
        a["Spd"] = 8.4; a["GCrs"] = (np.degrees(w) + 90) % 360
    return a.tobytes()


def main():
    out = sys.argv[1]
    minutes = float(sys.argv[2]) if len(sys.argv) > 2 and not sys.argv[2].startswith("--") else 30
    corrupt = "--corrupt" in sys.argv
    rng = np.random.default_rng(42)
    buf = bytearray()
    buf += fmt_record(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns", 89)
    for mid, name, fmt, cols, _, _ in DEFS:
        buf += fmt_record(mid, name, fmt, cols, dtype_for(fmt, cols).itemsize)
    with open(out, "wb") as f:
        for sec in range(int(minutes * 60)):
            for d in DEFS:
                buf += second_chunk(*d, sec, rng)
            if len(buf) > 8 << 20:
                f.write(buf); buf.clear()
        f.write(buf)
    if corrupt:
        with open(out, "r+b") as f:
            size = f.seek(0, 2)
            for pos in range(5 << 20, size, 5 << 20):
                f.seek(pos); f.write(rng.bytes(64))
    counts = {name: int(minutes * 60) * rate * inst for _, name, _, _, rate, inst in DEFS}
    print(counts, sum(counts.values()))


if __name__ == "__main__":
    main()
