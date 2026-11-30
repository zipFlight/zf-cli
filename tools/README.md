# ap2mcap: ArduPilot flight → Foxglove MCAP

Part of [ZipFlight](../README.md). This converter is the reference implementation and test oracle
for the Rust importer, and the basis of the app's "Export flight as MCAP" feature.

Foxglove only imports MCAP (and ROS bags / PX4 ULog). It can't open ArduPilot `.bin` logs or `.mp4` videos.
`ap2mcap.py` packs one flight (telemetry, videos, config files) into **one self-contained `.mcap`** file.

## Install (Linux)

```bash
python3 -m venv ~/.venvs/ap2mcap && source ~/.venvs/ap2mcap/bin/activate
pip install foxglove-sdk pymavlink av
```

## Suggested flight folder layout

```
~/drone/flights/
  2026-11-28_malaga-beach_01/
    00000042.BIN               # from the FC's microSD card
    dvr.mp4                    # goggles DVR and/or action cam (any codec; re-encoded)
    notes.md                   # optional: wind, battery #, what you were testing
  vehicle/
    vehicle_components.json    # from ArduPilot Methodic Configurator
```

## Convert one flight

```bash
cd ~/drone/flights/2026-11-28_malaga-beach_01
python3 ~/zipflight/tools/ap2mcap.py 00000042.BIN -o flight.mcap \
  --video dvr.mp4 --video-offset 4.5 \
  --attach notes.md --attach ../vehicle/vehicle_components.json \
  --meta vehicle=BFQ --meta battery="2S 21700 #3" --meta location="Málaga"
```

Repeat `--video` / `--video-offset` for several cameras.

### Syncing video to telemetry

Videos carry no flight-controller time, so you tell the converter where each video starts:

- `--video-offset S`: the video starts S seconds after the log's first message (negative if it started before).
- `--video-start-utc 2026-11-28T10:15:03.2Z`: use this when you know the absolute start time.

To get the offset, convert once with `0` and open the result in Foxglove. Find a sharp event both sources show
(the arming beep or motor spin-up, a throttle punch). Its time in the video minus its time in the
`/ardupilot/RCOU` plot is how far to shift: add that difference to the offset and re-run.

## What's inside the MCAP

| Topic / item | Type | Use in Foxglove |
|---|---|---|
| `/ardupilot/<TYPE>` | JSON, one topic per DataFlash message type (ATT, BAT, VIBE, RCOU, ESC, GPS…) | Plot, Raw Messages, State Transitions |
| `/gps` | `foxglove.LocationFix` | Map panel (flight track) |
| `/tf` | `foxglove.FrameTransform` map→base_link (attitude + local ENU position) | 3D panel |
| `/log` | `foxglove.Log` (MSG/ERR/EV) | Log panel |
| `/video/<file>` | `foxglove.CompressedVideo` H.264 (Annex B, no B-frames, keyframe every 1 s) | Image panel |
| Attachments | original `.bin`, extracted `.param`, every `--attach` file | Recording → Attachments tab |
| Metadata `flight` | vehicle, firmware, board, start time, duration, video sync, your `--meta` | Recording → Metadata tab |
| Metadata `parameters` | all FC parameters | Recording → Metadata tab |

Multi-instance messages (two batteries, two IMUs) share a topic. Filter them in Plot with a path such as
`/ardupilot/BAT{Inst==0}.Volt` (newer logs name the field `I` or `Inst`).

Useful plots for this quad: `/ardupilot/VIBE.VibeX/Y/Z` plus `.Clip`, `/ardupilot/BAT.Volt` against `.Curr` (sag),
`/ardupilot/RCOU.C1..C4` (motor balance), and `/ardupilot/ESC.RPM` once bidirectional DShot is on.

## Options

| Flag | Default | Notes |
|---|---|---|
| `--crf` | 23 | Video quality. 18 is near-lossless, 28 is small. |
| `--max-width` | 1280 | Downscales 4K/1080p to save space. `0` keeps the original size. |
| `--gop` | 1.0 | Seconds between keyframes. Smaller means smoother scrubbing but a bigger file. |
| `--exclude` | none | e.g. `ISBH,ISBD` drops batch-sampler data to shrink huge logs. |
| `--include` | all | Keep only the listed message types. |
| `--no-raw-bin` | off | Don't embed the original log. |

## Storing in Foxglove

- **Local only:** in Foxglove desktop use *Open local file* (or drag the `.mcap` onto the window). Keep your
  flights folder backed up yourself.
- **Foxglove cloud (Free plan, 10 GB):** on the web app, create a device `BFQ` under *Devices*. Upload each
  `flight.mcap` from the device's page, or from *Recordings*. Recordings then show their attachments and
  metadata, and flights can be searched and compared later.

## Batch-convert every flight folder

```bash
for d in ~/drone/flights/20*/; do
  bin=$(ls "$d"*.BIN 2>/dev/null | head -1); [ -z "$bin" ] && continue
  [ -f "$d/flight.mcap" ] && continue
  args=(); for v in "$d"*.mp4; do [ -f "$v" ] && args+=(--video "$v"); done
  python3 ~/zipflight/tools/ap2mcap.py "$bin" -o "$d/flight.mcap" "${args[@]}" \
     --meta vehicle=BFQ $( [ -f "$d/notes.md" ] && echo --attach "$d/notes.md" )
done
```

(Batch mode uses offset 0 for every video. Re-run single flights with the correct `--video-offset`.)

## Tested

- Synthetic 64 s flight plus a 1080p H.264 test video that had B-frames. Read back: all 600 frames decode,
  every keyframe carries SPS, the output has only I/P frames, and the video offset lands correctly.
- The real ArduPilot log `tests/test.BIN` from pymavlink's test suite (809 params, 48 message types) converts cleanly.
