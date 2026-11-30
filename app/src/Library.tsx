// SPDX-License-Identifier: AGPL-3.0-or-later
import { useCallback, useEffect, useRef, useState } from "react";
import {
  api, errorText, onEvent, onFilesDropped, pickLogs,
  type FlightFilter, type FlightRow, type FlightSort, type JobDone, type JobProgress, type LibraryInfo,
  type SortKey, type VehicleRow,
} from "./api";
import FlightPanel from "./FlightPanel";
import { distance, duration, fixed, startText } from "./format";
import { Badges, Stars, TrackThumb } from "./widgets";

const PANEL_MIN = 340;
const FLAGS = [
  { id: "failsafe", label: "▲ Failsafe" },
  { id: "error", label: "● Error" },
  { id: "crash", label: "✖ Crash" },
];
const COLUMNS: { key: SortKey | null; label: string; numeric?: boolean }[] = [
  { key: null, label: "" },
  { key: "start", label: "Date" },
  { key: "title", label: "Title" },
  { key: null, label: "Vehicle" },
  { key: "duration", label: "Log time", numeric: true },
  { key: "distance", label: "Distance", numeric: true },
  { key: "max_alt", label: "Max height", numeric: true },
  { key: null, label: "Battery low", numeric: true },
  { key: null, label: "" },
];

function name(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

export default function Library(props: { library: LibraryInfo; copyLogs: boolean; onLibraryChanged: () => void }) {
  const [filter, setFilter] = useState<FlightFilter>({});
  const [sort, setSort] = useState<FlightSort>({ by: "start", descending: true });
  const [flights, setFlights] = useState<FlightRow[] | null>(null);
  const [vehicles, setVehicles] = useState<VehicleRow[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [progress, setProgress] = useState<JobProgress | null>(null);
  const [result, setResult] = useState<JobDone | null>(null);
  const [dropping, setDropping] = useState(false);
  const request = useRef(0);
  const [panelWidth, setPanelWidth] = useState(() => {
    try {
      const saved = Number(localStorage.getItem("zf.panelWidth"));
      return saved >= PANEL_MIN ? saved : 420;
    } catch {
      return 420;
    }
  });
  const [dragging, setDragging] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  // The panel may take most of the window but always leaves the list a usable strip.
  const clampWidth = (w: number) => {
    const room = (container.current?.clientWidth ?? 1200) - 320;
    return Math.round(Math.max(PANEL_MIN, Math.min(w, Math.max(PANEL_MIN, room))));
  };
  const resizeTo = (w: number) => {
    const width = clampWidth(w);
    setPanelWidth(width);
    try {
      localStorage.setItem("zf.panelWidth", String(width));
    } catch {
      // The width then lasts until the app is closed.
    }
  };
  const dragTo = (e: React.PointerEvent) => {
    const box = container.current!.getBoundingClientRect();
    resizeTo(box.right - e.clientX);
  };
  const { onLibraryChanged, copyLogs } = props;

  const load = useCallback(() => {
    const mine = ++request.current;
    api.flights(filter, sort)
      .then((rows) => {
        if (mine !== request.current) return; // a newer request is on its way
        setFlights(rows);
        setFailure(null);
      })
      .catch((err) => mine === request.current && setFailure(errorText(err)));
    api.vehicles().then(setVehicles).catch(() => {});
  }, [filter, sort]);

  // Typing in the search box should not send a query per key.
  useEffect(() => {
    const timer = setTimeout(load, 150);
    return () => clearTimeout(timer);
  }, [load]);

  const startImport = useCallback((paths: string[]) => {
    if (paths.length === 0) return;
    setResult(null);
    setProgress({ job_id: 0, done: 0, total: 0, current: null });
    api.importPaths(paths, { link: !copyLogs }).catch((err) => {
      setProgress(null);
      setFailure(errorText(err));
    });
  }, [copyLogs]);

  useEffect(() => {
    const subscriptions = [
      onEvent<JobProgress>("job://progress", setProgress),
      onEvent<JobDone>("job://done", (done) => {
        setProgress(null);
        setResult(done);
      }),
      onEvent("library://changed", () => {
        load();
        onLibraryChanged();
      }),
      onFilesDropped(startImport, setDropping),
    ];
    return () => subscriptions.forEach((s) => s.then((off) => off()));
  }, [load, onLibraryChanged, startImport]);

  const set = (patch: Partial<FlightFilter>) => setFilter((f) => ({ ...f, ...patch }));
  const toggleFlag = (flag: string) => {
    const flags = filter.flags ?? [];
    set({ flags: flags.includes(flag) ? flags.filter((f) => f !== flag) : [...flags, flag] });
  };
  const sortBy = (by: SortKey) =>
    setSort((s) => (s.by === by ? { by, descending: !s.descending } : { by, descending: by !== "title" }));
  const filtered = Object.values(filter).some((v) => (Array.isArray(v) ? v.length > 0 : Boolean(v)));
  const empty = props.library.flights === 0;

  return (
    <div ref={container} className={`library ${selected ? "with-panel" : ""} ${dragging ? "resizing" : ""}`}>
      <div className="main">
        <div className="toolbar">
          <input type="search" placeholder="Search title, notes, place, vehicle" value={filter.text ?? ""}
            onChange={(e) => set({ text: e.target.value })} />
          <select value={filter.vehicle_id ?? ""} onChange={(e) => set({ vehicle_id: e.target.value })} aria-label="Vehicle">
            <option value="">All vehicles</option>
            {vehicles.map((v) => <option key={v.vehicle_id} value={v.vehicle_id}>{v.name} ({v.flights})</option>)}
          </select>
          <label>From <input type="date" value={filter.date_from ?? ""} onChange={(e) => set({ date_from: e.target.value })} /></label>
          <label>to <input type="date" value={filter.date_to ?? ""} onChange={(e) => set({ date_to: e.target.value })} /></label>
          {FLAGS.map((flag) => (
            <button key={flag.id} className={`chip ${filter.flags?.includes(flag.id) ? "active" : ""}`}
              aria-pressed={filter.flags?.includes(flag.id) ?? false} onClick={() => toggleFlag(flag.id)}>
              {flag.label}
            </button>
          ))}
          {filtered && <button className="link" onClick={() => setFilter({})}>Clear</button>}
          <span className="spacer" />
          <button onClick={() => pickLogs(true).then(startImport)}>Import folder…</button>
          <button className="primary" onClick={() => pickLogs(false).then(startImport)}>Import logs…</button>
        </div>

        {failure && <p className="error">{failure}</p>}

        {empty && !progress ? (
          <div className="empty-state">
            <h2>No flights yet</h2>
            <p>Drop flight logs or a folder of them here, or use the buttons above.<br />
              ArduPilot <code>.bin</code> and PX4 <code>.ulg</code> logs are read.</p>
          </div>
        ) : (
          <div className="table-wrap">
            <table className="flights">
              <thead>
                <tr>
                  {COLUMNS.map((c, i) => (
                    <th key={i} className={c.numeric ? "num" : ""} aria-sort={c.key && sort.by === c.key ? (sort.descending ? "descending" : "ascending") : undefined}>
                      {c.key ? (
                        <button className="sort" onClick={() => sortBy(c.key!)}>
                          {c.label}{sort.by === c.key ? (sort.descending ? " ↓" : " ↑") : ""}
                        </button>
                      ) : c.label}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {(flights ?? []).map((f) => {
                  const start = startText(f);
                  return (
                    <tr key={f.flight_id} className={f.flight_id === selected ? "selected" : ""} tabIndex={0}
                      onClick={() => setSelected(f.flight_id)}
                      onKeyDown={(e) => e.key === "Enter" && setSelected(f.flight_id)}>
                      <td className="thumb-cell"><TrackThumb points={f.track_preview} /></td>
                      <td className="nowrap">
                        {start.text}
                        {start.estimated && <span className="muted" title="Estimated: the log has no GPS time"> ~</span>}
                      </td>
                      <td className="title-cell">
                        <div>{f.title ?? "Untitled"} <Stars value={f.rating} /></div>
                        {f.location && <div className="muted small">{f.location}</div>}
                      </td>
                      <td>{f.vehicle ?? "–"}</td>
                      <td className="num">{duration(f.duration_s)}</td>
                      <td className="num">{distance(f.distance_m)}</td>
                      <td className="num">{fixed(f.max_alt_m, 1, "m")}</td>
                      <td className="num">{fixed(f.batt_min_v, 2, "V")}</td>
                      <td className="nowrap"><Badges f={f} compact /></td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {flights && flights.length === 0 && <p className="muted center">No flight matches these filters.</p>}
          </div>
        )}

        {dropping && <div className="drop-overlay">Drop to import</div>}

        {(progress || result) && (
          <div className="job" role="status">
            {progress ? (
              <>
                <div className="job-text">
                  {progress.total === 0 ? "Looking for logs…" : `Importing ${Math.min(progress.done + 1, progress.total)} of ${progress.total}`}
                  {progress.current && <span className="muted"> · {name(progress.current)}</span>}
                </div>
                <progress value={progress.done} max={Math.max(progress.total, 1)} />
                <button onClick={() => api.cancelJob(progress.job_id)} disabled={progress.job_id === 0}>Cancel</button>
              </>
            ) : result && (
              <>
                <div className="job-text">
                  {[
                    `${result.imported} imported`,
                    result.already_there > 0 && `${result.already_there} already in the library`,
                    result.dated > 0 && `${result.dated} got a date`,
                    result.failed.length > 0 && `${result.failed.length} not imported`,
                    result.cancelled && "stopped before the end",
                  ].filter(Boolean).join(" · ")}
                  {result.undated > 0 && (
                    <div className="muted small">
                      {result.undated} without a date: the log has no GPS time and no folder on its path is named by date.
                    </div>
                  )}
                  {result.failed.map((f) => (
                    <div key={f.path} className="small"><span className="error">{name(f.path)}</span>: {f.message}</div>
                  ))}
                </div>
                <button onClick={() => setResult(null)}>Dismiss</button>
              </>
            )}
          </div>
        )}
      </div>
      {selected && (
        <div className={`resizer ${dragging ? "dragging" : ""}`} role="separator" aria-orientation="vertical"
          aria-label="Width of the flight panel" aria-valuenow={panelWidth} tabIndex={0}
          title="Drag to resize; double-click to reset"
          onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); setDragging(true); }}
          onPointerMove={(e) => dragging && dragTo(e)}
          onPointerUp={() => setDragging(false)}
          onPointerCancel={() => setDragging(false)}
          onDoubleClick={() => resizeTo(420)}
          onKeyDown={(e) => {
            if (e.key === "ArrowLeft") resizeTo(panelWidth + 40);
            if (e.key === "ArrowRight") resizeTo(panelWidth - 40);
          }} />
      )}
      {selected && (
        <FlightPanel flightId={selected} width={clampWidth(panelWidth)} onClose={() => setSelected(null)} onChanged={() => { load(); onLibraryChanged(); }} />
      )}
    </div>
  );
}
