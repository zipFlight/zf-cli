# 0001: Video playback in the Linux webview

Status: **decided 2026-11-30**. Follow-ups are listed at the end.

## Question

Replay uses an HTML `<video>` element as the master clock. On Linux the webview is WebKitGTK, which
plays media through GStreamer. Does it play flight video smoothly, seek quickly and land on the
requested frame? The answer decides the proxy format the importer generates.

## How to run

1. Make test files from one real flight video (`in.mp4` below):

   ```bash
   # H.264 proxy: 720p, keyframe every second, no B-frames
   ffmpeg -i in.mp4 -vf scale=-2:720 -c:v libx264 -preset veryfast -crf 23 -g 30 -bf 0 \
          -pix_fmt yuv420p -c:a aac -movflags +faststart proxy_h264.mp4

   # VP9 proxy: same shape, royalty-free codec
   ffmpeg -i in.mp4 -vf scale=-2:720 -c:v libvpx-vp9 -crf 34 -b:v 0 -g 30 -row-mt 1 -cpu-used 4 \
          -c:a libopus proxy_vp9.webm
   ```

   `-g 30` assumes 30 fps footage; use the frame rate of your video for a one-second interval.

2. `cd app && npm run tauri dev`, open **Video test**, choose a file, enter its frame rate, press
   **Run tests**.
3. Run it for the original camera file, `proxy_h264.mp4` and `proxy_vp9.webm`.
4. Paste each report below.

## What the test measures

| Test | What it does | Good enough for replay |
|---|---|---|
| Random seeks | 20 jumps across the file | Median under 150 ms; shown frame within 50 ms of the target |
| Frame stepping | 30 steps of 1/30 s | Most steps show a new frame; none go backwards |
| Playback | 10 s of normal play | Media-to-wall ratio near 1.0; no dropped frames; steady frame gaps |

The thresholds are proposals, to be adjusted once real numbers exist.

## Results

Machine: Alex's Ubuntu workstation, X11, WebKitGTK via Tauri 2.13.0, files on NFS.
`requestVideoFrameCallback` is available. `canPlayType` answered "probably" for H.264, H.265,
VP9, AV1, AAC and Opus.

**Tauri 2.12.7 could not play local video at all.** Loading failed with media error code 4
although H.264 was reported as supported: WebKitGTK hands `asset://` media URLs to GStreamer,
which has no handler for that scheme. Tauri 2.13 ships a GStreamer plugin for it. The dialog
plugin had to switch to its `xdg-portal` backend, because its default GTK backend does not
resolve against Tauri 2.13.

Measurements on Tauri 2.13.0:

| File | Seek to `seeked` (median / max) | Shown frame vs target (max) | Frame step (median / max) | Playback, 10 s |
|---|---|---|---|---|
| H.264 proxy, 960x720, 2 fps, 1 s keyframes | 8 ms / 35 ms | 0 ms | 8 ms / 11 ms | ratio 1.000, gaps 500 ms steady |
| VP9 proxy, 960x720, 2 fps | 7 ms / 8 ms | 0 ms | 6 ms / 12 ms | ratio 1.000, gaps 500 ms steady |
| Original camera file, 1024x768, 2 fps | 64 ms / 129 ms | 0 ms | 72 ms / 87 ms | ratio 1.000, one gap of 556 ms |
| Synthetic 1920x1080, 30 fps, 1 s keyframes | 45 ms / 75 ms | 0 ms | 41 ms / 72 ms | 29.9 fps, gap median 28 ms, p99 45 ms, max 48 ms |

Every run: 20 of 20 seeks landed on the requested frame, 30 of 30 single-frame steps showed a new
frame, none went backwards, no seek timed out.

Notes:

- The first run reported one seek 104 s off target. That was a fault in the test (it read a frame
  callback belonging to the frame shown before the seek). After the fix, all four files show 0 ms.
- `getVideoPlaybackQuality()` always reports 0 frames in WebKitGTK. Judge dropped frames from the
  frame-callback gaps.
- The proxy seeks about eight times faster than the original file.
- **The webview misreads the original camera file's duration.** It reports 50.04 s; `ffprobe`
  counts 628 frames over 313.8 s, and the recording really lasted a little over five minutes.
  `ffprobe` shows no frame count in the container (`nb_frames=N/A`), which points to a fragmented
  MP4 whose total duration the webview's media pipeline does not work out. The proxy
  (628 frames, 314.5 s, regular MP4 with the index at the front) is read correctly.

## Decision

1. **Keep the design:** replay uses an HTML `<video>` element fed through the asset protocol.
2. **Tauri 2.13 is the minimum version**, with the dialog plugin on its `xdg-portal` backend.
3. **Proxy format: H.264 in MP4, 720p, one keyframe per second, no B-frames.** VP9 works equally
   well and stays available as a fallback, but is not needed.
4. **Replay always plays the proxy, never the original.** Proxies seek faster, and the webview
   showed only the first 50 s of a 314 s original.
5. **Video duration and frame count come from `ffprobe` at import**, never from the webview.

All proposed thresholds were met: seek median under 150 ms, shown frame within 50 ms of the
target, playback ratio near 1.0 with steady frame gaps.

## Limits of this test

- One machine and one desktop setup. Other distributions need the GStreamer H.264 decoder
  installed, which a fresh system may lack.
- The 1080p file is synthetic and easy to decode. Real camera footage at high bitrate, 60 fps and
  4K was not tested; the 720p proxy makes that less important for replay.
- Only `tauri dev` was tested. In packaged builds the GStreamer plugin is bundled differently per
  format (for AppImage it needs `bundleMediaFramework`), to be verified in M7.

## Follow-ups

- Add a fragmented MP4 from the camera to the test data, and check that proxy generation keeps
  every frame and the full duration (M3).
- Repeat the test from a packaged AppImage and `.deb` in M7.

The test screen (`app/src/VideoTest.tsx`) stays in the app until replay exists in M3.
