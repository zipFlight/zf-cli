#!/usr/bin/env python3
"""Generate a small synthetic ArduPilot DataFlash .bin (60 s hover-and-circle) for testing ap2mcap."""
import math
import struct
import sys

HEAD = b"\xa3\x95"
FMT_ID = 128
TYPES = {"b": "b", "B": "B", "h": "h", "H": "H", "i": "i", "I": "I", "f": "f", "d": "d",
         "n": "4s", "N": "16s", "Z": "64s", "c": "h", "C": "H", "e": "i", "E": "I",
         "L": "i", "M": "B", "q": "q", "Q": "Q"}

out = bytearray()
defs = {}


def define(mid, name, fmt, cols):
    st = "<" + "".join(TYPES[c] for c in fmt)
    length = 3 + struct.calcsize(st)
    defs[name] = (mid, st)
    out.extend(HEAD + bytes([FMT_ID]) + struct.pack("<BB4s16s64s", mid, length, name.encode(),
                                                     fmt.encode(), cols.encode()))


def emit(name, *vals):
    mid, st = defs[name]
    vals = [v.encode() if isinstance(v, str) else v for v in vals]
    out.extend(HEAD + bytes([mid]) + struct.pack(st, *vals))


define(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns")
define(129, "PARM", "QNf", "TimeUS,Name,Value")
define(130, "MSG", "QZ", "TimeUS,Message")
define(131, "GPS", "QBBIHBcLLeff", "TimeUS,I,Status,GMS,GWk,NSats,HDop,Lat,Lng,Alt,Spd,GCrs")
define(132, "ATT", "Qffffff", "TimeUS,DesRoll,Roll,DesPitch,Pitch,DesYaw,Yaw")
define(133, "BAT", "QBfff", "TimeUS,Inst,Volt,Curr,CurrTot")
define(134, "VIBE", "QBfffI", "TimeUS,IMU,VibeX,VibeY,VibeZ,Clip")
define(135, "RCIN", "QHHHH", "TimeUS,C1,C2,C3,C4")

for n, v in [("FRAME_CLASS", 1), ("FRAME_TYPE", 1), ("INS_HNTCH_MODE", 3), ("SERVO_DSHOT_ESC", 2),
             ("BATT_CAPACITY", 6000), ("MOT_PWM_TYPE", 6)]:
    emit("PARM", 1000, n, float(v))
emit("MSG", 2000, "ArduCopter V4.6.3 (abcdef12)")
emit("MSG", 3000, "MatekH743 0045003A 3131510A 30373538")

lat0, lon0 = 45.0, 7.0  # an arbitrary point
gwk, gms0 = 2394, 380_000_000  # some GPS week / ms
mah = 0.0
for i in range(0, 60_000):  # 1 kHz loop, 60 s
    t_us = 5_000_000 + i * 1000
    s = i / 1000.0
    ang = 2 * math.pi * s / 30.0
    if i % 400 == 0:  # ATT 2.5 Hz... keep file small
        pass
    if i % 100 == 0:  # 10 Hz
        roll = 8 * math.sin(ang)
        pitch = -5 * math.cos(ang)
        yaw = (math.degrees(ang) + 90) % 360
        emit("ATT", t_us, roll, roll + 0.3, pitch, pitch - 0.2, yaw, yaw)
        curr = 9 + 2 * math.sin(3 * ang)
        mah += curr * 0.1 / 3.6
        emit("BAT", t_us, 0, 8.3 - 0.02 * s - 0.03 * curr, curr, mah)
        emit("VIBE", t_us, 0, 8 + math.sin(s), 9 + math.cos(s), 14 + 2 * math.sin(2 * s), 0)
        emit("RCIN", t_us, 1500, 1500, 1550, 1500)
    if i % 200 == 0:  # 5 Hz
        r = 40.0
        lat = lat0 + (r * math.sin(ang)) / 111_320
        lon = lon0 + (r * math.cos(ang)) / (111_320 * math.cos(math.radians(lat0)))
        emit("GPS", t_us, 0, 3, gms0 + i, gwk, 16, 70, int(lat * 1e7), int(lon * 1e7),
             int((30 + 0.1 * s) * 100), 8.4, (math.degrees(ang) + 90) % 360)
emit("MSG", 64_000_000, "Disarming motors")

open(sys.argv[1] if len(sys.argv) > 1 else "synthetic.bin", "wb").write(out)
print(f"wrote {len(out)/1e6:.2f} MB")
