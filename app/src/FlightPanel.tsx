// SPDX-License-Identifier: AGPL-3.0-or-later
import { useEffect, useState } from "react";
import {
  api, errorText, onEvent, pickSavePath,
  type EventRow, type FlightDetail, type McapFinished, type McapProgress, type Overview, type VehicleRow,
} from "./api";
import { bytes, clock, distance, duration, fixed, height, lengthIn, speed, speedIn, startText } from "./format";
import { Badges, EditableText, OverviewPlot, Stars, TagEditor, TrackThumb } from "./widgets";

type Plot = { signal: string; title: string; unit: string; digits: number; factor: number };
/** The overview plots, in the units chosen in Settings. */
function plotList(): Plot[] {
  const [perMetre, lengthUnit] = lengthIn(1);
  const [perMs, speedUnit] = speedIn(1);
  return [
    { signal: "alt_rel", title: "Height", unit: lengthUnit, digits: lengthUnit === "ft" ? 0 : 1, factor: perMetre },
    { signal: "batt_v", title: "Battery", unit: "V", digits: 2, factor: 1 },
    { signal: "throttle", title: "Throttle", unit: "", digits: 2, factor: 1 },
    { signal: "speed", title: "Ground speed", unit: speedUnit, digits: 1, factor: perMs },
  ];
}

const EVENT_ICON: Record<EventRow["kind"], string> = {
  mode: "◆", arm: "▶", disarm: "■", failsafe: "▲", error: "●", crash: "✖", message: "·", marker: "⚑",
};

/** Side panel for one flight: what the user wrote, what the log says, how it went. */
export default function FlightPanel(props: {
  flightId: string;
  width: number;
  knownTags: string[];
  vehicles: VehicleRow[];
  onReplay: () => void;
  onClose: () => void;
  onChanged: () => void;
}) {
  const { flightId } = props;
  const [flight, setFlight] = useState<FlightDetail | null>(null);
  const [events, setEvents] = useState<EventRow[]>([]);
  const [overview, setOverview] = useState<Overview | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  // Exporting the flight as an MCAP file: the choices, the export while it runs, what it made.
  const [mcapChoice, setMcapChoice] = useState<{ videos: boolean; log: boolean } | null>(null);
  const [mcap, setMcap] = useState<McapProgress | null>(null);
  const [mcapNote, setMcapNote] = useState<string | null>(null);
  useEffect(() => {
    const subscriptions = [
      onEvent<McapProgress>("mcap://progress", (p) => setMcap((now) => (now && now.flight_id === p.flight_id ? p : now))),
      onEvent<McapFinished>("mcap://done", (done) => {
        setMcap((now) => (now && now.flight_id === done.flight_id ? null : now));
        if (done.error) setFailure(done.error.message);
        if (done.exported) {
          const e = done.exported;
          setMcapNote(`Saved ${e.path}: ${(e.bytes / 1e6).toFixed(1)} MB, ${e.messages.toLocaleString()} messages.`);
        }
      }),
    ];
    return () => subscriptions.forEach((s) => s.then((off) => off()));
  }, []);
  useEffect(() => {
    setMcapChoice(null);
    setMcapNote(null);
  }, [flightId]);
  const [allEvents, setAllEvents] = useState(false);
  const [cursor, setCursor] = useState<number | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const PLOTS = plotList();

  useEffect(() => {
    let current = true;
    setFlight(null);
    setOverview(null);
    setFailure(null);
    setConfirmDelete(false);
    Promise.all([api.flight(flightId), api.events(flightId), api.overview(flightId, PLOTS.map((p) => p.signal), 360)])
      .then(([f, e, o]) => {
        if (!current) return;
        setFlight(f);
        setEvents(e);
        setOverview(o);
      })
      .catch((err) => current && setFailure(errorText(err)));
    return () => {
      current = false;
    };
  }, [flightId]);

  const save = (patch: Parameters<typeof api.updateFlight>[1]) =>
    api.updateFlight(flightId, patch).then((f) => {
      setFlight(f);
      props.onChanged();
    }).catch((err) => setFailure(errorText(err)));

  const remove = () =>
    api.deleteFlight(flightId).then(() => {
      props.onChanged();
      props.onClose();
    }).catch((err) => setFailure(errorText(err)));

  const exportMcap = async () => {
    if (!flight || !mcapChoice) return;
    const choice = mcapChoice;
    const base = (flight.title ?? flight.flight_id).replace(/[^\w.-]+/g, "_");
    const path = await pickSavePath(`${base}.mcap`);
    if (!path) return;
    setFailure(null);
    setMcapNote(null);
    setMcapChoice(null);
    setMcap({ job_id: 0, flight_id: flight.flight_id, fraction: 0 });
    api.exportMcap(flight.flight_id, { videos: choice.videos, original_log: choice.log }, path)
      .then((job_id) => setMcap((now) => (now ? { ...now, job_id } : now)))
      .catch((err) => {
        setMcap(null);
        setFailure(errorText(err));
      });
  };

  if (failure && !flight) {
    return (
      <aside className="panel" style={{ width: props.width }}>
        <button className="close" onClick={props.onClose} aria-label="Close">×</button>
        <p className="error">{failure}</p>
      </aside>
    );
  }
  if (!flight) return <aside className="panel" style={{ width: props.width }}><p className="muted">Loading…</p></aside>;

  const start = startText(flight);
  const shownEvents = allEvents ? events : events.filter((e) => e.kind !== "message" || e.severity >= 2);
  const hidden = events.length - shownEvents.length;
  const plots = PLOTS.filter((p) => overview?.signals[p.signal]?.some((v) => v != null));
  const log = flight.files.find((f) => f.role === "log");

  return (
    <aside className="panel" style={{ width: props.width }}>
      <button className="close" onClick={props.onClose} aria-label="Close">×</button>
      <EditableText wrap className="title" value={flight.title} placeholder="Title" onSave={(title) => save({ title })} />
      <p className="muted">
        {start.text}
        {start.estimated && <span title="The log has no GPS time; this date comes from the folder name or was typed in."> (estimated)</span>}
        {flight.vehicle_id && (
          <>
            {" · "}
            <select className="quiet" value={flight.vehicle_id} onChange={(e) => save({ vehicle_id: e.target.value })} aria-label="Vehicle"
              title="The vehicle this flight belongs to. Change it when the flight controller that wrote the log was on another aircraft; new vehicles are made on the Vehicles page.">
              {!props.vehicles.some((v) => v.vehicle_id === flight.vehicle_id) && <option value={flight.vehicle_id}>{flight.vehicle}</option>}
              {props.vehicles.map((v) => <option key={v.vehicle_id} value={v.vehicle_id}>{v.name}</option>)}
            </select>
          </>
        )}
      </p>
      <div className="row">
        <button className="primary" onClick={props.onReplay} title="Play the flight back: video, plots and events on one clock">
          ▶ Replay{flight.videos > 0 ? " with video" : ""}
        </button>
        <Stars value={flight.rating} onChange={(rating) => save({ rating })} />
        <Badges f={flight} />
        <span className="spacer" />
        <button className="link" disabled={mcap !== null} onClick={() => setMcapChoice(mcapChoice ? null : { videos: false, log: true })}
          title="Save this flight as an MCAP file, for Foxglove and other tools that read it">
          Export as MCAP…
        </button>
      </div>
      <TagEditor tags={flight.tags} known={props.knownTags} onChange={(tags) => save({ tags })} />
      {mcapChoice && (
        <div className="export-choice">
          <div className="row">
            <strong>Export as MCAP</strong>
            <span className="muted small">For Foxglove and other tools that read MCAP: every logged message, the parameters, and position, attitude and events in the forms their panels know.</span>
          </div>
          <div className="row">
            <label className="check">
              <input type="checkbox" checked={mcapChoice.log} onChange={(e) => setMcapChoice({ ...mcapChoice, log: e.target.checked })} />
              Attach the original log
            </label>
            {flight.videos > 0 && (
              <label className="check" title="The videos are encoded anew, at most 1280 wide. This takes time and makes the file much larger.">
                <input type="checkbox" checked={mcapChoice.videos} onChange={(e) => setMcapChoice({ ...mcapChoice, videos: e.target.checked })} />
                Put the {flight.videos === 1 ? "video" : `${flight.videos} videos`} in
              </label>
            )}
            <span className="spacer" />
            <button className="primary" onClick={exportMcap}>Choose a file and export…</button>
            <button onClick={() => setMcapChoice(null)}>Cancel</button>
          </div>
        </div>
      )}
      {mcap && (
        <div className="export-choice export-progress" role="status">
          <strong>Writing MCAP</strong>
          <progress value={mcap.fraction} max={1} />
          <span className="percent">{Math.round(mcap.fraction * 100)}%</span>
          <button onClick={() => api.cancelJob(mcap.job_id)} disabled={mcap.job_id === 0}>Cancel</button>
        </div>
      )}
      {mcapNote && <p className="muted small">{mcapNote} <button className="link" onClick={() => setMcapNote(null)}>Dismiss</button></p>}
      {failure && <p className="error">{failure}</p>}

      <dl className="stats">
        <div><dt>Log time</dt><dd>{duration(flight.duration_s)}</dd></div>
        <div><dt>Armed</dt><dd>{duration(flight.armed_s)}</dd></div>
        <div><dt>Distance</dt><dd>{distance(flight.distance_m)}</dd></div>
        <div><dt>Max height</dt><dd>{height(flight.max_alt_m)}</dd></div>
        <div><dt>Max speed</dt><dd>{speed(flight.max_speed_ms)}</dd></div>
        <div><dt>Battery low</dt><dd>{fixed(flight.batt_min_v, 2, "V")}</dd></div>
      </dl>

      {flight.track_preview && (
        <div className="track-large"><TrackThumb points={flight.track_preview} size={372} wide /></div>
      )}
      {!flight.track_preview && (
        <p className="muted small">This log has no GPS track, so there is no map, distance or ground speed for it.</p>
      )}

      {overview && plots.length > 0 && (
        <section>
          {plots.map((p) => (
            <OverviewPlot key={p.signal} title={p.title} unit={p.unit} digits={p.digits} t={overview.t_s}
              values={overview.signals[p.signal].map((v) => (v == null ? null : v * p.factor))} events={events} cursor={cursor} onCursor={setCursor} />
          ))}
        </section>
      )}

      <section>
        <h3>Notes</h3>
        <EditableText value={flight.location} placeholder="Where was this?" onSave={(location) => save({ location })} />
        <EditableText multiline value={flight.notes} placeholder="What happened, what you changed, what to try next"
          onSave={(notes) => save({ notes })} />
      </section>

      <section>
        <h3>Events</h3>
        <ul className="events">
          {shownEvents.map((e) => (
            <li key={e.event_id} className={`sev${e.severity} ${e.kind}`}>
              <span className="when">{clock(e.t_s)}</span>
              <span className="icon" aria-hidden>{EVENT_ICON[e.kind]}</span>
              <span>{e.text ?? e.kind}</span>
            </li>
          ))}
        </ul>
        {(hidden > 0 || allEvents) && (
          <button className="link" onClick={() => setAllEvents(!allEvents)}>
            {allEvents ? "Hide log messages" : `Show ${hidden} log messages`}
          </button>
        )}
      </section>

      <section>
        <h3>Log</h3>
        <dl className="facts">
          <dt>Firmware</dt><dd>{flight.firmware ?? "–"}</dd>
          <dt>File</dt><dd>{log?.name ?? "–"} ({bytes(log?.bytes)}{log?.linked ? ", not copied" : ""})</dd>
          <dt>Imported from</dt><dd className="path">{log?.orig_path ?? "–"}</dd>
          <dt>Telemetry</dt><dd>{flight.series.length} message types, {(flight.messages ?? 0).toLocaleString()} messages</dd>
          <dt>Flight id</dt><dd className="path">{flight.flight_id}</dd>
        </dl>
      </section>

      <section className="danger">
        {confirmDelete ? (
          <>
            <p>Remove this flight from the library? Its telemetry and the library's copy of the log are deleted.
              {log?.orig_path && " The file you imported from stays where it is."}</p>
            <button className="critical" onClick={remove}>Remove flight</button>{" "}
            <button onClick={() => setConfirmDelete(false)}>Keep it</button>
          </>
        ) : (
          <button className="link" onClick={() => setConfirmDelete(true)}>Remove from library…</button>
        )}
      </section>
    </aside>
  );
}
