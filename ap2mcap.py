#!/usr/bin/env python3
"""
ap2mcap — bundle one ArduPilot flight (DataFlash .bin + optional videos + config files)
into a single MCAP file that Foxglove can open locally or import to the cloud.

What ends up in the MCAP:
  /ardupilot/<TYPE>    every DataFlash message type as JSON (plottable in Plot / Raw Messages)
  /gps                 foxglove.LocationFix          -> Map panel
  /tf                  foxglove.FrameTransform       -> 3D panel (map -> base_link, attitude + ENU position)
  /log                 foxglove.Log                  -> Log panel (MSG / ERR / EV)
  /video/<name>        foxglove.CompressedVideo H.264 -> Image panel
  attachments          original .bin, generated .param, any --attach files (vehicle_components.json, notes…)
  metadata             "flight" (vehicle, firmware, times, your --meta k=v) and "parameters"

Usage:
  ap2mcap.py 00000042.BIN -o flight.mcap \
      --video dvr.mp4 --video-offset 3.2 \
      --attach vehicle_components.json --attach notes.md \
      --meta vehicle=BFQ --meta location="Málaga" --meta battery="2S 21700"

Requires: pip install foxglove-sdk pymavlink av
"""
from __future__ import annotations

import argparse
import datetime as dt
import math
import mimetypes
import os
import sys
import time
from pathlib import Path

import foxglove
from foxglove import Channel
from foxglove.channels import (
    CompressedVideoChannel,
    FrameTransformChannel,
    LocationFixChannel,
    LogChannel,
)
from foxglove.messages import (
    CompressedVideo,
    FrameTransform,
    LocationFix,
    Log,
    LogLevel,
    Quaternion,
    Timestamp,
    Vector3,
)
from pymavlink import DFReader

SKIP_TYPES = {"FMT", "FMTU", "UNIT", "MULT", "PARM"}  # PARM goes to metadata instead
NUMERIC_FMT = set("bBhHiIqQfdcCeEL M")
STRING_FMT = set("nNZ")
ARRAY_FMT = {"a"}


# ----------------------------------------------------------------------------- helpers
def ts(ns: int) -> Timestamp:
    return Timestamp(sec=ns // 1_000_000_000, nsec=ns % 1_000_000_000)


def clean(v):
    """Make a DataFlash value JSON-safe."""
    if isinstance(v, (bytes, bytearray)):
        return v.decode("latin-1").rstrip("\x00")
    if isinstance(v, float) and not math.isfinite(v):
        return None
    if isinstance(v, (list, tuple)):
        return [clean(x) for x in v]
    return v


def json_schema_for(fmt) -> dict:
    props = {}
    for col, ch in zip(fmt.columns, fmt.format):
        if ch in STRING_FMT:
            props[col] = {"type": "string"}
        elif ch in ARRAY_FMT:
            props[col] = {"type": "array", "items": {"type": ["number", "null"]}}
        else:
            props[col] = {"type": ["number", "null"]}
    return {"type": "object", "properties": props}


def euler_to_quat(roll: float, pitch: float, yaw: float) -> Quaternion:
    """ZYX euler (radians) -> quaternion."""
    cr, sr = math.cos(roll / 2), math.sin(roll / 2)
    cp, sp = math.cos(pitch / 2), math.sin(pitch / 2)
    cy, sy = math.cos(yaw / 2), math.sin(yaw / 2)
    return Quaternion(
        x=sr * cp * cy - cr * sp * sy,
        y=cr * sp * cy + sr * cp * sy,
        z=cr * cp * sy - sr * sp * cy,
        w=cr * cp * cy + sr * sp * sy,
    )


class EnuOrigin:
    """Flat-earth lat/lon/alt -> local ENU metres around the first good GPS fix."""

    R = 6_378_137.0

    def __init__(self):
        self.ref = None

    def __call__(self, lat, lon, alt):
        if self.ref is None:
            self.ref = (lat, lon, alt)
        lat0, lon0, alt0 = self.ref
        e = math.radians(lon - lon0) * self.R * math.cos(math.radians(lat0))
        n = math.radians(lat - lat0) * self.R
        return e, n, alt - alt0


# ----------------------------------------------------------------------------- telemetry
def convert_bin(path: Path, writer, include: set[str] | None, exclude: set[str]) -> dict:
    log = DFReader.DFReader_binary(str(path), zero_time_base=False)
    channels: dict[str, Channel] = {}
    gps_ch = LocationFixChannel("/gps")
    tf_ch = FrameTransformChannel("/tf")
    log_ch = LogChannel("/log")
    enu = EnuOrigin()
    last_pos = (0.0, 0.0, 0.0)
    params: dict[str, str] = {}
    info = {"first_ns": None, "last_ns": None, "messages": 0, "firmware": "", "board": ""}

    while True:
        m = log.recv_msg()
        if m is None:
            break
        mtype = m.get_type()
        if mtype == "PARM":
            params[str(clean(m.Name))] = repr(m.Value)
            continue
        if mtype in SKIP_TYPES or mtype in exclude or (include and mtype not in include):
            continue

        t_ns = int(m._timestamp * 1e9)
        if info["first_ns"] is None:
            info["first_ns"] = t_ns
        info["last_ns"] = t_ns
        info["messages"] += 1

        # 1) raw JSON channel per message type (instance-aware, e.g. BAT[0], BAT[1])
        topic = f"/ardupilot/{mtype}"
        ch = channels.get(topic)
        if ch is None:
            ch = Channel(topic, schema=json_schema_for(m.fmt), message_encoding="json")
            channels[topic] = ch
        payload = {k: clean(v) for k, v in m.to_dict().items() if k != "mavpackettype"}
        ch.log(payload, log_time=t_ns)

        # 2) typed channels for Foxglove's built-in panels
        if mtype == "GPS" and getattr(m, "Status", 0) >= 3 and getattr(m, "I", 0) == 0:
            gps_ch.log(
                LocationFix(timestamp=ts(t_ns), frame_id="gps",
                            latitude=m.Lat, longitude=m.Lng, altitude=m.Alt),
                log_time=t_ns,
            )
            last_pos = enu(m.Lat, m.Lng, m.Alt)
        elif mtype == "ATT":
            # ArduPilot attitude is NED/FRD; Foxglove 3D is ENU/FLU.
            q = euler_to_quat(math.radians(m.Roll), -math.radians(m.Pitch),
                              math.radians(90.0 - m.Yaw))
            tf_ch.log(
                FrameTransform(timestamp=ts(t_ns), parent_frame_id="map",
                               child_frame_id="base_link",
                               translation=Vector3(x=last_pos[0], y=last_pos[1], z=last_pos[2]),
                               rotation=q),
                log_time=t_ns,
            )
        elif mtype in ("MSG", "ERR", "EV"):
            if mtype == "MSG":
                text, level = str(clean(m.Message)), LogLevel.Info
                low = text.lower()
                if not info["firmware"] and text.startswith(("ArduCopter", "ArduPlane", "ArduRover", "ArduSub", "Blimp")):
                    info["firmware"] = text
                if not info["board"] and any(b in text for b in ("Matek", "H743", "ChibiOS")):
                    info["board"] = text
                if any(w in low for w in ("fail", "error", "crash", "emergency", "lost")):
                    level = LogLevel.Warning
            elif mtype == "ERR":
                text, level = f"ERR subsys={m.Subsys} code={m.ECode}", LogLevel.Error
            else:
                text, level = f"EV id={m.Id}", LogLevel.Debug
            log_ch.log(Log(timestamp=ts(t_ns), level=level, message=text, name=mtype), log_time=t_ns)

    info["params"] = params
    return info


# ----------------------------------------------------------------------------- video
def convert_video(path: Path, start_ns: int, topic: str, crf: int, max_width: int | None,
                  gop_s: float) -> tuple[int, float]:
    """Re-encode to H.264 Annex B, no B-frames, SPS/PPS on every keyframe (Foxglove requirement)."""
    import av

    ch = CompressedVideoChannel(topic)
    src = av.open(str(path))
    vstream = src.streams.video[0]
    vstream.thread_type = "AUTO"
    fps = float(vstream.average_rate or vstream.guessed_rate or 30)

    w, h = vstream.codec_context.width, vstream.codec_context.height
    if max_width and w > max_width:
        h = int(round(h * max_width / w / 2) * 2)
        w = max_width

    enc = av.CodecContext.create("libx264", "w")
    enc.width, enc.height, enc.pix_fmt = w, h, "yuv420p"
    enc.time_base = vstream.time_base
    enc.framerate = vstream.average_rate
    enc.options = {
        "crf": str(crf),
        "preset": "veryfast",
        "bf": "0",                        # no B-frames
        "g": str(max(1, int(fps * gop_s))),  # keyframe every gop_s -> fast seeking
        "x264-params": "repeat-headers=1:annexb=1",
    }

    frames = 0
    first_pts = None

    def emit(packets):
        nonlocal frames
        for pkt in packets:
            if pkt.pts is None:
                continue
            rel_s = float((pkt.pts - first_pts) * vstream.time_base)
            t_ns = start_ns + int(rel_s * 1e9)
            ch.log(CompressedVideo(timestamp=ts(t_ns), frame_id=topic.strip("/").replace("/", "_"),
                                   data=bytes(pkt), format="h264"),
                   log_time=t_ns)
            frames += 1

    for frame in src.decode(vstream):
        if frame.pts is None:
            continue
        if first_pts is None:
            first_pts = frame.pts
        frame = frame.reformat(width=w, height=h, format="yuv420p")
        emit(enc.encode(frame))
    emit(enc.encode(None))  # flush
    duration = float(vstream.duration * vstream.time_base) if vstream.duration else frames / fps
    src.close()
    return frames, duration


# ----------------------------------------------------------------------------- main
def parse_kv(items):
    out = {}
    for it in items or []:
        if "=" not in it:
            sys.exit(f"--meta expects key=value, got: {it}")
        k, v = it.split("=", 1)
        out[k.strip()] = v.strip()
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("bin", type=Path, help="ArduPilot DataFlash log (.bin)")
    ap.add_argument("-o", "--output", type=Path, help="output .mcap (default: <bin>.mcap)")
    ap.add_argument("--video", type=Path, action="append", default=[],
                    help="video file (repeatable: DVR, action cam…)")
    ap.add_argument("--video-offset", type=float, action="append", default=[],
                    help="seconds after the log's first message at which each video starts "
                         "(one per --video, default 0; negative = video started before the log)")
    ap.add_argument("--video-start-utc", action="append", default=[],
                    help="alternative to --video-offset: absolute ISO time the video started, e.g. 2026-11-27T10:15:03Z")
    ap.add_argument("--crf", type=int, default=23, help="x264 quality (lower = better/bigger, default 23)")
    ap.add_argument("--max-width", type=int, default=1280, help="downscale wider videos (0 = keep)")
    ap.add_argument("--gop", type=float, default=1.0, help="seconds between keyframes (default 1)")
    ap.add_argument("--attach", type=Path, action="append", default=[], help="extra file to embed")
    ap.add_argument("--meta", action="append", default=[], help="flight metadata key=value")
    ap.add_argument("--include", help="comma list of DataFlash types to keep (default all)")
    ap.add_argument("--exclude", default="", help="comma list of DataFlash types to drop, e.g. ISBH,ISBD")
    ap.add_argument("--no-raw-bin", action="store_true", help="don't embed the original .bin")
    args = ap.parse_args()

    out = args.output or args.bin.with_suffix(".mcap")
    include = {s.strip() for s in args.include.split(",")} if args.include else None
    exclude = {s.strip() for s in args.exclude.split(",") if s.strip()}
    t0 = time.time()

    with foxglove.open_mcap(str(out), allow_overwrite=True) as writer:
        print(f"[telemetry] {args.bin}")
        info = convert_bin(args.bin, writer, include, exclude)
        if info["first_ns"] is None:
            sys.exit("no messages found in log")
        dur = (info["last_ns"] - info["first_ns"]) / 1e9
        print(f"  {info['messages']:,} messages, {dur:.1f}s, {len(info['params'])} params")

        videos_meta = {}
        for i, vpath in enumerate(args.video):
            if i < len(args.video_start_utc):
                start = dt.datetime.fromisoformat(args.video_start_utc[i].replace("Z", "+00:00"))
                start_ns = int(start.timestamp() * 1e9)
            else:
                off = args.video_offset[i] if i < len(args.video_offset) else 0.0
                start_ns = info["first_ns"] + int(off * 1e9)
            topic = f"/video/{vpath.stem}"
            print(f"[video] {vpath} -> {topic}")
            n, vdur = convert_video(vpath, start_ns, topic, args.crf, args.max_width or None, args.gop)
            print(f"  {n} frames, {vdur:.1f}s")
            videos_meta[topic] = f"{vpath.name} start={start_ns} frames={n}"

        now_ns = time.time_ns()
        # attachments: raw log, params file, user files
        if not args.no_raw_bin:
            writer.attach(log_time=info["first_ns"], create_time=now_ns, name=args.bin.name,
                          media_type="application/octet-stream", data=args.bin.read_bytes())
        if info["params"]:
            param_txt = "\n".join(f"{k},{v}" for k, v in sorted(info["params"].items())) + "\n"
            writer.attach(log_time=info["first_ns"], create_time=now_ns,
                          name=args.bin.stem + ".param", media_type="text/plain", data=param_txt.encode())
            writer.write_metadata("parameters", dict(sorted(info["params"].items())))
        for f in args.attach:
            mt = mimetypes.guess_type(f.name)[0] or "application/octet-stream"
            writer.attach(log_time=info["first_ns"], create_time=now_ns, name=f.name,
                          media_type=mt, data=f.read_bytes())

        meta = {
            "source_log": args.bin.name,
            "start_utc": dt.datetime.fromtimestamp(info["first_ns"] / 1e9, dt.timezone.utc).isoformat(),
            "duration_s": f"{dur:.1f}",
            "firmware": info["firmware"],
            "board": info["board"],
            "converter": "ap2mcap",
            **{f"video:{k}": v for k, v in videos_meta.items()},
            **parse_kv(args.meta),
        }
        writer.write_metadata("flight", {k: v for k, v in meta.items() if v})

    print(f"[done] {out} ({os.path.getsize(out)/1e6:.1f} MB) in {time.time()-t0:.1f}s")


if __name__ == "__main__":
    main()
