// SPDX-License-Identifier: AGPL-3.0-or-later
import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import VideoTest from "./VideoTest";

type AppInfo = { name: string; version: string; license: string };
type ProbeResult = { path: string; autopilot: string | null; error: string | null };

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [results, setResults] = useState<ProbeResult[]>([]);
  const [failure, setFailure] = useState<string | null>(null);
  const [tab, setTab] = useState<"logs" | "video">("logs");

  useEffect(() => {
    invoke<AppInfo>("app_info").then(setInfo).catch((e) => setFailure(String(e)));
  }, []);

  async function pickLogs() {
    setFailure(null);
    try {
      const picked = await open({
        multiple: true,
        filters: [{ name: "Flight logs", extensions: ["bin", "BIN", "ulg"] }],
      });
      if (!picked) return;
      const paths = Array.isArray(picked) ? picked : [picked];
      setResults(await invoke<ProbeResult[]>("probe_files", { paths }));
    } catch (e) {
      setFailure(String(e));
    }
  }

  return (
    <main>
      <h1>ZipFlight</h1>
      <p className="muted">
        {info ? `${info.name} ${info.version} · ${info.license}` : "Starting…"}
      </p>
      <nav>
        <button className={tab === "logs" ? "active" : ""} onClick={() => setTab("logs")}>
          Logs
        </button>{" "}
        <button className={tab === "video" ? "active" : ""} onClick={() => setTab("video")}>
          Video test
        </button>
      </nav>
      {tab === "video" ? (
        <VideoTest />
      ) : (
        <>
          <p>
            Skeleton build. Importing, the library and replay arrive in later milestones. For now you
            can check that the app recognises your flight logs.
          </p>
          <button onClick={pickLogs}>Choose flight logs…</button>
          {failure && <p className="error">{failure}</p>}
          {results.length > 0 && (
            <table>
              <thead>
                <tr>
                  <th>File</th>
                  <th>Format</th>
                </tr>
              </thead>
              <tbody>
                {results.map((r) => (
                  <tr key={r.path}>
                    <td>{r.path}</td>
                    <td>{r.error ?? r.autopilot ?? "not recognised"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </>
      )}
    </main>
  );
}
