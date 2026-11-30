# 0005: Overlay rendering throughput

Date: 2026-11-30. Code: `spikes/overlay`.

## Decision

Keep the planned pipeline: draw overlay frames in Rust with `tiny-skia`, pipe them as raw RGBA to
ffmpeg, and let ffmpeg composite and encode. Text rendering needs a proper choice in M6; the spike
used `fontdue` with a hand-written glyph blit.

## What was tested

A 1080p overlay with the MVP widgets: mini-map with a 2,000-point track, flown-part highlight,
position and heading marker, altitude, speed and battery read-outs with a bar, flight mode and a
caption. 600 frames (20 s at 30 fps) were drawn and piped into
`ffmpeg -filter_complex overlay=alpha=premultiplied` over a 1080p H.264 test clip, encoding with
libx264.

## Results

| Measurement | Result |
|---|---|
| Drawing only, static parts redrawn each frame | 88 fps |
| Drawing only, static layer cached | 95 fps |
| Full export, x264 `veryfast` | 39.6 fps, 1.32x real time |
| Full export, x264 `medium` | 40.8 fps, 1.36x real time |
| Reference: ffmpeg transcode of the same clip without overlay | about 88 fps |

The exported file was checked: 600 frames, and the overlay is composited correctly with
transparent panels.

## Reading the results

- The acceptance criterion "a 1080p export runs at real time or faster" is met, with little margin,
  on two cores. Drawing and encoding compete for the same cores here.
- Caching the static layer gains little. Most of the drawing time goes into clearing and copying
  the full 8 MB frame, and the pipe carries about 250 MB/s at 30 fps.
- The two x264 presets came out the same, which suggests the encoder was not the limiting step in
  this setup. The test clip is synthetic and easy to encode, so do not read preset behaviour from it.

## Options if more speed is needed

- Pipe only the overlay regions (for example two cropped streams) instead of the full frame.
- Draw at the telemetry rate (10 Hz) and let ffmpeg repeat overlay frames.
- Use a hardware encoder where ffmpeg reports one.

## Follow-up for M6

- Repeat on a laptop with real camera footage, including 4K.
- Choose the text stack (`cosmic-text` as planned, or keep `fontdue`) and bundle a font with a
  licence that allows redistribution.
