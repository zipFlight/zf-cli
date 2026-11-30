// SPDX-License-Identifier: AGPL-3.0-or-later
// M0 spike 1: does the webview play flight video well enough for replay?
// Temporary screen. It measures seek latency, seek accuracy, frame stepping and
// playback smoothness, and prints a report to paste into docs/decisions/0001.
import { useRef, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

const CODECS: [string, string][] = [
  ["H.264 in MP4", 'video/mp4; codecs="avc1.640028"'],
  ["H.265 in MP4", 'video/mp4; codecs="hvc1.1.6.L120.90"'],
  ["VP9 in WebM", 'video/webm; codecs="vp9"'],
  ["AV1 in MP4", 'video/mp4; codecs="av01.0.08M.08"'],
  ["AAC audio", 'audio/mp4; codecs="mp4a.40.2"'],
  ["Opus audio", 'audio/webm; codecs="opus"'],
];

const hasFrameCallback =
  typeof HTMLVideoElement !== "undefined" &&
  "requestVideoFrameCallback" in HTMLVideoElement.prototype;

function sleep(ms: number) {
  return new Promise<void>((resolve) => setTimeout(resolve, ms));
}

function median(values: number[]) {
  if (values.length === 0) return NaN;
  const s = [...values].sort((a, b) => a - b);
  return s[Math.floor(s.length / 2)];
}

function percentile(values: number[], p: number) {
  if (values.length === 0) return NaN;
  const s = [...values].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))];
}

function once(target: EventTarget, name: string, timeoutMs: number) {
  return new Promise<boolean>((resolve) => {
    const timer = setTimeout(() => {
      target.removeEventListener(name, handler);
      resolve(false);
    }, timeoutMs);
    const handler = () => {
      clearTimeout(timer);
      resolve(true);
    };
    target.addEventListener(name, handler, { once: true });
  });
}

/** Media time of the next presented frame, or null if none arrives in time. */
function nextFrameTime(video: HTMLVideoElement, timeoutMs: number) {
  return new Promise<number | null>((resolve) => {
    if (!hasFrameCallback) {
      resolve(null);
      return;
    }
    const timer = setTimeout(() => resolve(null), timeoutMs);
    video.requestVideoFrameCallback((_now, meta) => {
      clearTimeout(timer);
      resolve(meta.mediaTime);
    });
  });
}

type SeekSample = { target: number; ms: number; shown: number; ok: boolean };

async function seekTo(video: HTMLVideoElement, target: number): Promise<SeekSample> {
  const frame = nextFrameTime(video, 3000);
  const seeked = once(video, "seeked", 5000);
  const t0 = performance.now();
  video.currentTime = target;
  const ok = await seeked;
  const ms = performance.now() - t0;
  const shown = (await Promise.race([frame, sleep(300).then(() => null)])) ?? video.currentTime;
  return { target, ms, shown, ok };
}

export default function VideoTest() {
  const videoRef = useRef<HTMLVideoElement>(null);
  const [path, setPath] = useState<string | null>(null);
  const [status, setStatus] = useState("Choose a video file to begin.");
  const [report, setReport] = useState("");
  const [running, setRunning] = useState(false);
  const [fps, setFps] = useState(30);

  async function pick() {
    const picked = await open({
      multiple: false,
      filters: [{ name: "Video", extensions: ["mp4", "mov", "mkv", "webm", "avi", "ts", "MP4", "MOV"] }],
    });
    if (typeof picked !== "string") return;
    setPath(picked);
    setReport("");
    setStatus("Loading…");
  }

  function onLoaded() {
    const v = videoRef.current;
    if (!v) return;
    setStatus(`Loaded: ${v.videoWidth}x${v.videoHeight}, ${v.duration.toFixed(1)} s. Run the tests.`);
  }

  async function onError() {
    const err = videoRef.current?.error;
    const text = `LOAD FAILED: code ${err?.code ?? "?"} ${err?.message ?? ""}`;
    setStatus(text);
    // Can the page itself read the file through the asset protocol? If yes, the
    // failure is in the media pipeline (GStreamer), not in the protocol or its scope.
    let probe = "";
    if (path) {
      const url = convertFileSrc(path);
      try {
        const res = await fetch(url, { headers: { Range: "bytes=0-1023" } });
        const bytes = (await res.arrayBuffer()).byteLength;
        probe = `asset fetch: HTTP ${res.status}, ${bytes} bytes, type ${res.headers.get("content-type")}`;
      } catch (e) {
        probe = `asset fetch failed: ${String(e)}`;
      }
      probe += `\nurl: ${url}`;
    }
    setReport(header() + text + "\n" + probe + "\n");
  }

  function header() {
    const lines = [
      "ZipFlight video playback test",
      `file: ${path}`,
      `user agent: ${navigator.userAgent}`,
      `requestVideoFrameCallback: ${hasFrameCallback ? "yes" : "no"}`,
      "codec support (canPlayType):",
    ];
    const probe = document.createElement("video");
    for (const [label, mime] of CODECS) {
      lines.push(`  ${label}: ${probe.canPlayType(mime) || "no"}`);
    }
    return lines.join("\n") + "\n";
  }

  async function runAll() {
    const v = videoRef.current;
    if (!v || !Number.isFinite(v.duration)) return;
    setRunning(true);
    const out: string[] = [header()];
    out.push(`video: ${v.videoWidth}x${v.videoHeight}, duration ${v.duration.toFixed(2)} s, frame rate entered ${fps} fps`);
    const frameMs = 1000 / fps;
    v.pause();
    v.muted = true;

    // 1. Random seeks: how long until the frame is ready, and is it the right frame?
    setStatus("Test 1 of 3: random seeks…");
    const seeks: SeekSample[] = [];
    for (let i = 0; i < 20; i++) {
      const target = ((i * 7919) % 1000) / 1000 * Math.max(0, v.duration - 1);
      seeks.push(await seekTo(v, target));
    }
    const seekMs = seeks.map((s) => s.ms);
    const seekErr = seeks.map((s) => Math.abs(s.shown - s.target) * 1000);
    out.push(
      "random seeks (20):",
      `  time to seeked: median ${median(seekMs).toFixed(0)} ms, p90 ${percentile(seekMs, 90).toFixed(0)} ms, max ${Math.max(...seekMs).toFixed(0)} ms`,
      `  shown frame vs target: median ${median(seekErr).toFixed(0)} ms, max ${Math.max(...seekErr).toFixed(0)} ms`,
      `  seeks that timed out: ${seeks.filter((s) => !s.ok).length}`,
    );

    // 2. Frame stepping: 30 steps of one frame, as the timeline's arrow keys would do.
    setStatus("Test 2 of 3: frame stepping…");
    const start = Math.max(0, Math.min(v.duration / 2, v.duration - 31 / fps));
    await seekTo(v, start);
    const steps: SeekSample[] = [];
    for (let i = 1; i <= 30; i++) {
      steps.push(await seekTo(v, start + i / fps));
    }
    const distinct = new Set(steps.map((s) => s.shown.toFixed(3))).size;
    const backwards = steps.filter((s, i) => i > 0 && s.shown < steps[i - 1].shown).length;
    out.push(
      `frame stepping (30 steps of ${frameMs.toFixed(0)} ms):`,
      `  time per step: median ${median(steps.map((s) => s.ms)).toFixed(0)} ms, max ${Math.max(...steps.map((s) => s.ms)).toFixed(0)} ms`,
      `  distinct frames shown: ${distinct} of 30, steps that went backwards: ${backwards}`,
    );

    // 3. Playback: 10 s of normal play; count frames and compare media time with wall time.
    setStatus("Test 3 of 3: 10 s of playback…");
    await seekTo(v, 0);
    let frames = 0;
    let counting = true;
    const gaps: number[] = [];
    let last = 0;
    const count = (now: number) => {
      if (!counting) return;
      frames++;
      if (last) gaps.push(now - last);
      last = now;
      v.requestVideoFrameCallback(count);
    };
    if (hasFrameCallback) v.requestVideoFrameCallback(count);
    const q0 = v.getVideoPlaybackQuality?.();
    const wall0 = performance.now();
    const media0 = v.currentTime;
    let playError = "";
    try {
      await v.play();
      await sleep(Math.min(10000, Math.max(1000, (v.duration - 0.5) * 1000)));
    } catch (e) {
      playError = String(e);
    }
    const wall = (performance.now() - wall0) / 1000;
    const media = v.currentTime - media0;
    counting = false;
    v.pause();
    const q1 = v.getVideoPlaybackQuality?.();
    out.push(
      "playback:",
      `  wall time ${wall.toFixed(2)} s, media time advanced ${media.toFixed(2)} s (ratio ${(media / wall).toFixed(3)})`,
    );
    if (hasFrameCallback) {
      out.push(
        `  frames presented: ${frames} (${(frames / wall).toFixed(1)} fps), frame gap median ${median(gaps).toFixed(1)} ms, p99 ${percentile(gaps, 99).toFixed(1)} ms, max ${gaps.length ? Math.max(...gaps).toFixed(1) : "n/a"} ms`,
      );
    }
    if (q0 && q1) {
      out.push(
        `  decoder: ${q1.totalVideoFrames - q0.totalVideoFrames} frames, ${q1.droppedVideoFrames - q0.droppedVideoFrames} dropped`,
      );
    }
    if (playError) out.push(`  play() failed: ${playError}`);

    setReport(out.join("\n") + "\n");
    setStatus("Done. Copy the report below.");
    setRunning(false);
  }

  return (
    <section>
      <p>
        Temporary test screen for decision 0001. Pick a video, run the tests, and paste the report
        back. Try the original camera file first, then the H.264 and VP9 proxies.
      </p>
      <button onClick={pick} disabled={running}>
        Choose video…
      </button>{" "}
      <button onClick={runAll} disabled={running || !path}>
        Run tests
      </button>{" "}
      <label>
        Video frame rate{" "}
        <input
          type="number"
          min={1}
          max={240}
          value={fps}
          disabled={running}
          onChange={(e) => setFps(Math.max(1, Number(e.target.value) || 30))}
          style={{ width: "4.5rem" }}
        />{" "}
        fps
      </label>
      <p className="muted">{status}</p>
      {path && (
        <video
          key={path}
          ref={videoRef}
          src={convertFileSrc(path)}
          controls
          preload="auto"
          onLoadedMetadata={onLoaded}
          onError={onError}
          style={{ width: "100%", maxHeight: "50vh", background: "#000" }}
        />
      )}
      {report && (
        <textarea
          readOnly
          value={report}
          rows={22}
          onFocus={(e) => e.currentTarget.select()}
          style={{ width: "100%", marginTop: "1rem", fontFamily: "monospace", fontSize: "0.8rem" }}
        />
      )}
    </section>
  );
}
