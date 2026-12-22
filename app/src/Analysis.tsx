// SPDX-License-Identifier: AGPL-3.0-or-later
// The analysis of a flight's telemetry, beside the replay: what is wrong, how it shows, why,
// whether the last recommendation worked, and what to do. Every statement lists the fragments
// of the log it rests on; each can be opened as a small plot and takes the replay there.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  api,
  errorText,
  onEvent,
  pickFolder,
  pickProgram as pickProgram_,
  type AnalysisDone,
  type AnalysisRecord,
  type AnalysisReport,
  type AnalysisSeries,
  type AnalysisStage,
  type ApiError,
  type Citation,
  type GroupOutcome,
  type Recommendation,
  type RunningAnalysis,
  type Statement,
} from "./api";
import { clock } from "./format";

/** A number as the log's digests give it: four significant digits, no trailing zeros. */
function num(value: number | undefined | null): string {
  if (value == null || !Number.isFinite(value)) return "–";
  if (value === 0) return "0";
  const rounded = Number(value.toPrecision(4));
  return Math.abs(rounded) >= 1e6 || Math.abs(rounded) < 1e-3 ? rounded.toExponential(2) : String(rounded);
}

function spanText(c: Citation): string | null {
  if (c.start_s == null) return null;
  if (c.end_s == null || c.end_s - c.start_s < 1) return clock(c.start_s);
  return `${clock(c.start_s)}–${clock(c.end_s)}`;
}

/** When an analysis was made, in the computer's time zone. */
function whenText(utc: string): string {
  const date = new Date(utc.replace(" ", "T") + "Z");
  return Number.isNaN(date.getTime()) ? utc : new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(date);
}

function tookText(seconds: number): string {
  return seconds < 90 ? `${Math.round(seconds)} s` : `${Math.round(seconds / 60)} min`;
}

const VERDICT: Record<AnalysisReport["verdict"], string> = {
  problem_found: "Problem found",
  no_problem: "No problem found",
  inconclusive: "Inconclusive",
};
const OUTCOME: Record<AnalysisReport["previous_recommendation"]["outcome"], string> = {
  resolved: "It resolved the problem",
  partly_resolved: "It resolved the problem in part",
  not_resolved: "It did not resolve the problem",
  not_applied: "It was not applied",
  cannot_tell: "This flight cannot tell whether it worked",
  none: "No earlier analysis of this vehicle made a recommendation",
};
const KIND: Record<NonNullable<Recommendation["kind"]>, string> = {
  parameter: "Parameter",
  hardware: "Hardware",
  test_flight: "Test flight",
  logging: "Logging",
  procedure: "Procedure",
};
const GROUP_STATUS: Record<string, string> = {
  ok: "nothing unusual",
  anomalies: "anomalies",
  insufficient_data: "not enough data",
};

/** The cited metric around the cited span: the range per step, the mean, and what was claimed. */
function CitePlot(props: { flightId: string; citation: Citation; duration: number; now: number; onSeek: (t: number) => void }) {
  const { flightId, citation, duration, now } = props;
  const start = citation.start_s ?? 0;
  const end = Math.max(citation.end_s ?? start, start);
  // Enough of what comes before and after to see the span stand out, or not.
  const pad = Math.max(8, (end - start) * 0.6);
  const from = Math.max(0, start - pad);
  const to = Math.min(Math.max(duration, end), end + pad);
  const [data, setData] = useState<AnalysisSeries | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [hover, setHover] = useState<number | null>(null);
  const frame = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(320);

  useEffect(() => {
    let current = true;
    setData(null);
    setFailure(null);
    api.analysisSeries(flightId, citation.metric ?? "", from, to)
      .then((d) => current && setData(d))
      .catch((err) => current && setFailure(errorText(err)));
    return () => { current = false; };
  }, [flightId, citation.metric, from, to]);

  useLayoutEffect(() => {
    const el = frame.current;
    if (!el) return;
    const measure = () => setWidth(Math.max(200, Math.round(el.clientWidth)));
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const t = data?.t_s ?? [];
  const lows = data?.min ?? [];
  const means = data?.mean ?? [];
  const highs = data?.max ?? [];
  const height = 96;
  const pads = { left: 44, right: 8, top: 8, bottom: 18 };
  let body = <div className="cite-plot-note muted small">Reading the log…</div>;
  if (failure) body = <div className="cite-plot-note error small">{failure}</div>;
  else if (data && t.length === 0) body = <div className="cite-plot-note muted small">The log has no samples of {citation.metric} here.</div>;
  else if (data) {
    const claimed = [citation.min, citation.max].filter((v): v is number => v != null);
    let low = Math.min(...lows, ...claimed);
    let high = Math.max(...highs, ...claimed);
    if (high - low < 1e-9) { low -= 1; high += 1; }
    const room = (high - low) * 0.08;
    low -= room;
    high += room;
    const x = (time: number) => pads.left + ((time - from) / Math.max(to - from, 1e-9)) * (width - pads.left - pads.right);
    const y = (value: number) => pads.top + (1 - (value - low) / (high - low)) * (height - pads.top - pads.bottom);
    const band = `${t.map((time, i) => `${x(time).toFixed(1)},${y(highs[i]).toFixed(1)}`).join(" ")} ${t.map((_, i) => { const j = t.length - 1 - i; return `${x(t[j]).toFixed(1)},${y(lows[j]).toFixed(1)}`; }).join(" ")}`;
    const line = t.map((time, i) => `${x(time).toFixed(1)},${y(means[i]).toFixed(1)}`).join(" ");
    const at = hover == null ? null : t.reduce((best, time, i) => (Math.abs(time - hover) < Math.abs(t[best] - hover) ? i : best), 0);
    const timeAt = (clientX: number, box: DOMRect) => from + ((clientX - box.left - pads.left) / Math.max(box.width - pads.left - pads.right, 1)) * (to - from);
    const unit = data.unit ?? citation.unit ?? "";
    body = (
      <>
        <svg width={width} height={height} role="img"
          aria-label={`${citation.metric} from ${clock(from)} to ${clock(to)}; the cited span is ${spanText(citation)}`}
          onPointerMove={(e) => setHover(Math.min(to, Math.max(from, timeAt(e.clientX, e.currentTarget.getBoundingClientRect()))))}
          onPointerLeave={() => setHover(null)}
          onClick={(e) => props.onSeek(Math.min(to, Math.max(from, timeAt(e.clientX, e.currentTarget.getBoundingClientRect()))))}>
          <rect className="cite-span" x={x(start)} y={pads.top} width={Math.max(2, x(end) - x(start))} height={height - pads.top - pads.bottom} />
          <line className="cite-axis" x1={pads.left} x2={width - pads.right} y1={height - pads.bottom} y2={height - pads.bottom} />
          <polygon className="cite-band" points={band} />
          <polyline className="cite-line" points={line} />
          {claimed.map((value, i) => (
            <line key={i} className="cite-claim" x1={x(start)} x2={Math.max(x(end), x(start) + 2)} y1={y(value)} y2={y(value)} />
          ))}
          {now >= from && now <= to && <line className="cite-now" x1={x(now)} x2={x(now)} y1={pads.top} y2={height - pads.bottom} />}
          {at != null && (
            <>
              <line className="cite-cross" x1={x(t[at])} x2={x(t[at])} y1={pads.top} y2={height - pads.bottom} />
              <circle className="cite-dot" cx={x(t[at])} cy={y(means[at])} r={4} />
            </>
          )}
          <text className="cite-tick" x={pads.left - 5} y={y(high - room) + 3} textAnchor="end">{num(high - room)}</text>
          <text className="cite-tick" x={pads.left - 5} y={y(low + room) + 3} textAnchor="end">{num(low + room)}</text>
          <text className="cite-tick" x={pads.left} y={height - 4}>{clock(from)}</text>
          <text className="cite-tick" x={width - pads.right} y={height - 4} textAnchor="end">{clock(to)}</text>
        </svg>
        <div className="cite-plot-read small" aria-live="off">
          {at != null
            ? <span>{clock(t[at])} · {num(means[at])}{unit ? ` ${unit}` : ""} <span className="muted">(from {num(lows[at])} to {num(highs[at])})</span></span>
            : <span className="muted">Shaded: the cited span. Dashed: the cited lowest and highest value. Click to go there.</span>}
        </div>
      </>
    );
  }
  return <div className="cite-plot" ref={frame}>{body}</div>;
}

function CitationRow(props: { flightId: string; citation: Citation; duration: number; now: number; onSeek: (t: number) => void }) {
  const { citation: c } = props;
  const [open, setOpen] = useState(false);
  const check = c.checked;
  const state = check == null ? "unchecked" : check.ok ? "ok" : "off";
  const mark = check == null ? "?" : check.ok ? "✓" : "✗";
  const markTitle = check == null ? "Not checked against the log" : check.ok ? "The log agrees" : "The log does not say this";
  const span = spanText(c);
  const kind = c.kind ?? (c.metric ? "metric" : c.name ? "param" : "event");
  let what: React.ReactNode;
  if (kind === "metric") {
    what = (
      <>
        <span className="cite-name">{c.metric}</span>
        {(c.min != null || c.max != null) && (
          <span className="cite-value">
            {c.min != null && c.max != null && c.min !== c.max ? `${num(c.min)} to ${num(c.max)}` : num(c.max ?? c.min)}
            {c.unit ? ` ${c.unit}` : ""}
          </span>
        )}
      </>
    );
  } else if (kind === "param") {
    what = (
      <>
        <span className="cite-name">{c.name}</span>
        <span className="cite-value">= {num(c.value)}</span>
      </>
    );
  } else {
    what = <span className="cite-event">“{c.text ?? "event"}”</span>;
  }
  const plottable = kind === "metric" && c.metric != null && c.start_s != null;
  return (
    <li className={`cite ${state}`}>
      <span className="cite-mark" title={markTitle} aria-label={markTitle}>{mark}</span>
      <span className="cite-what">
        {plottable ? (
          <button className="cite-open" onClick={() => setOpen(!open)} aria-expanded={open}
            title={open ? "Hide the plot" : "Show this part of the log"}>
            {what}
            <span className="cite-caret" aria-hidden>{open ? "▾" : "▸"}</span>
          </button>
        ) : what}
        {span && c.start_s != null && (
          <button className="link cite-when" onClick={() => props.onSeek(c.start_s ?? 0)} title="Go to this moment">{span}</button>
        )}
      </span>
      {check && !check.ok && <span className="cite-note">Not confirmed: {check.note}</span>}
      {open && plottable && <CitePlot flightId={props.flightId} citation={c} duration={props.duration} now={props.now} onSeek={props.onSeek} />}
    </li>
  );
}

type Shared = { flightId: string; duration: number; now: number; onSeek: (t: number) => void };

function Citations(props: Shared & { citations: Citation[] }) {
  if (props.citations.length === 0) return <div className="cite-none small">No citation was given for this.</div>;
  return (
    <ul className="cites">
      {props.citations.map((c, i) => <CitationRow key={i} citation={c} flightId={props.flightId} duration={props.duration} now={props.now} onSeek={props.onSeek} />)}
    </ul>
  );
}

function Statements(props: Shared & { list: Statement[]; empty?: string }) {
  if (props.list.length === 0) return props.empty ? <p className="muted">{props.empty}</p> : null;
  return (
    <ul className="statements">
      {props.list.map((s, i) => (
        <li key={i}>
          <p className="statement">{s.statement}</p>
          {((s.severity && s.severity !== "info") || s.confidence) && (
            <p className="statement-tags small">
              {s.severity && s.severity !== "info" && <span className={`severity ${s.severity}`}>{s.severity} severity</span>}
              {s.confidence && <span className="confidence">{s.confidence} confidence</span>}
            </p>
          )}
          <Citations {...props} citations={s.citations} />
        </li>
      ))}
    </ul>
  );
}

function Recommendations(props: Shared & { list: Recommendation[] }) {
  return (
    <ol className="recommendations">
      {props.list.map((r, i) => (
        <li key={i}>
          <p className="action">{r.action}{r.kind && <span className="rec-kind">{KIND[r.kind] ?? r.kind}</span>}</p>
          {r.params.length > 0 && (
            <table className="rec-params">
              <thead><tr><th>Parameter</th><th>Now</th><th>Set to</th></tr></thead>
              <tbody>
                {r.params.map((p) => (
                  <tr key={p.name}><td>{p.name}</td><td>{num(p.from)}</td><td>{num(p.to)}</td></tr>
                ))}
              </tbody>
            </table>
          )}
          <p>{r.rationale}</p>
          {r.verify && <p className="verify"><span className="muted">It worked if: </span>{r.verify}</p>}
          {r.citations.length > 0 && <Citations {...props} citations={r.citations} />}
        </li>
      ))}
    </ol>
  );
}

function GroupReports(props: Shared & { groups: GroupOutcome[] }) {
  return (
    <div className="group-reports">
      {props.groups.map((g) => (
        <details key={g.group}>
          <summary>
            <span className="group-title">{g.title}</span>
            <span className="muted small">
              {g.report
                ? `${GROUP_STATUS[g.report.status] ?? g.report.status} · ${g.report.findings.length} finding${g.report.findings.length === 1 ? "" : "s"} · ${g.citations.confirmed} of ${g.citations.total} citation${g.citations.total === 1 ? "" : "s"} confirmed`
                : "no report"}
            </span>
          </summary>
          {g.report ? (
            <>
              <p>{g.report.summary}</p>
              <Statements {...props} list={g.report.findings} />
              {g.report.data_gaps.length > 0 && (
                <>
                  <h4>Could not be judged</h4>
                  <ul className="plain">{g.report.data_gaps.map((d, i) => <li key={i}>{d}</li>)}</ul>
                </>
              )}
              {g.report.questions.length > 0 && (
                <>
                  <h4>Asked of other groups</h4>
                  <ul className="plain">{g.report.questions.map((d, i) => <li key={i}>{d}</li>)}</ul>
                </>
              )}
            </>
          ) : <p className="error">{g.error ?? "This group gave no report."}</p>}
        </details>
      ))}
    </div>
  );
}

function Report(props: Shared & { record: AnalysisRecord }) {
  const { record } = props;
  const report = record.report;
  const shared: Shared = { flightId: props.flightId, duration: props.duration, now: props.now, onSeek: props.onSeek };
  if (!report) {
    return (
      <>
        <p className="error">{record.error ?? "This analysis did not produce a report."}</p>
        {record.groups.length > 0 && (
          <section>
            <h3>What each group found</h3>
            <GroupReports {...shared} groups={record.groups} />
          </section>
        )}
      </>
    );
  }
  const previous = report.previous_recommendation;
  const failedGroups = record.groups.filter((g) => !g.report);
  return (
    <>
      <p className={`verdict ${report.verdict}`}>
        <span className="verdict-label">{VERDICT[report.verdict] ?? report.verdict}</span>
        {report.headline}
      </p>
      {record.runner.runner === "stand-in" && (
        <p className="banner guess">A stand-in wrote this report from the crossed limits alone. No model reasoned about the flight.</p>
      )}
      {failedGroups.length > 0 && (
        <p className="banner guess">
          Not looked at: {failedGroups.map((g) => g.title).join(", ")}. The analysis is made without {failedGroups.length === 1 ? "that group" : "those groups"}.
        </p>
      )}
      <section>
        <h3><span className="step">1</span>The problem</h3>
        <Statements {...shared} list={report.problem} empty="Nothing in this flight's telemetry stands out as a problem." />
      </section>
      <section>
        <h3><span className="step">2</span>How it shows</h3>
        <Statements {...shared} list={report.manifestation} empty="Nothing to show." />
      </section>
      <section>
        <h3><span className="step">3</span>Root cause</h3>
        <Statements {...shared} list={report.root_cause} empty="No cause to name." />
      </section>
      <section>
        <h3><span className="step">4</span>The previous recommendation</h3>
        <p className={previous.provided ? "outcome" : "muted"}>{OUTCOME[previous.outcome] ?? previous.outcome}.</p>
        {previous.provided && record.previous && (
          <p className="muted small">It was: {record.previous.headline}</p>
        )}
        <Statements {...shared} list={previous.statements} />
      </section>
      <section>
        <h3><span className="step">5</span>What to do</h3>
        {report.recommendations.length > 0
          ? <Recommendations {...shared} list={report.recommendations} />
          : <p className="muted">Nothing needs doing.</p>}
      </section>
      {report.other_findings.length > 0 && (
        <section>
          <h3>Also noticed</h3>
          <Statements {...shared} list={report.other_findings} />
        </section>
      )}
      {report.data_gaps.length > 0 && (
        <section>
          <h3>What could not be judged</h3>
          <ul className="plain">{report.data_gaps.map((d, i) => <li key={i}>{d}</li>)}</ul>
        </section>
      )}
      <section>
        <h3>What each group found</h3>
        <GroupReports {...shared} groups={record.groups} />
      </section>
    </>
  );
}

const STAGE_MARK: Record<AnalysisStage["state"], string> = { waiting: "·", running: "", done: "✓", failed: "✗" };
const STAGE_TEXT: Record<AnalysisStage["state"], string> = { waiting: "waiting", running: "working", done: "done", failed: "failed" };

function Running(props: { running: RunningAnalysis; onCancel: () => void }) {
  const done = props.running.stages.filter((s) => s.state === "done" || s.state === "failed").length;
  return (
    <div className="analysis-running" role="status">
      <p>
        Analysing: {done} of {props.running.stages.length} steps done. This takes a few minutes; you can keep using the replay.{" "}
        <button className="link" onClick={props.onCancel}>Cancel</button>
      </p>
      <ul className="stages">
        {props.running.stages.map((s) => (
          <li key={s.stage} className={s.state}>
            <span className="stage-mark" aria-hidden>{s.state === "running" ? <span className="spinner" /> : STAGE_MARK[s.state]}</span>
            <span className="stage-title">{s.title}</span>
            <span className="muted small">{s.state === "failed" || s.state === "running" ? (s.note ?? STAGE_TEXT[s.state]) : STAGE_TEXT[s.state]}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** What stands in the way of a run, and where the project is looked for. */
function Setup(props: { problems: string[]; project: string | null; busy: boolean; onRetry: () => void; onPickProject: () => void; onPickProgram: () => void }) {
  return (
    <div className="analysis-setup">
      <p><strong>An analysis cannot start yet.</strong></p>
      <ul className="plain">{props.problems.map((p, i) => <li key={i}>{p}</li>)}</ul>
      {props.project && (
        <p className="small muted">
          The agents are the aiSlang project in <code>{props.project}</code>; its README says how to set it up.
        </p>
      )}
      <p className="setup-actions">
        <button onClick={props.onRetry} disabled={props.busy}>{props.busy ? "Checking…" : "Check again"}</button>
        <button className="link" onClick={props.onPickProject}>Choose the agents' folder…</button>
        <button className="link" onClick={props.onPickProgram}>Choose the aislang program…</button>
      </p>
    </div>
  );
}

export default function AnalysisPanel(props: { flightId: string; duration: number; now: number; onSeek: (t: number) => void }) {
  const { flightId } = props;
  const [ids, setIds] = useState<string[]>([]);
  const [record, setRecord] = useState<AnalysisRecord | null>(null);
  const [running, setRunning] = useState<RunningAnalysis | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [setup, setSetup] = useState<{ problems: string[]; project: string | null } | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback((id?: string) => {
    api.analysis(flightId, id)
      .then((state) => {
        setIds(state.ids);
        setRecord(state.record);
        setRunning(state.running);
        setLoaded(true);
      })
      .catch((err) => { setFailure(errorText(err)); setLoaded(true); });
  }, [flightId]);

  useEffect(() => {
    setLoaded(false);
    setRecord(null);
    setRunning(null);
    setSetup(null);
    setFailure(null);
    load();
  }, [load]);

  useEffect(() => {
    const ends: (() => void)[] = [];
    let gone = false;
    const keep = (end: () => void) => (gone ? end() : ends.push(end));
    onEvent<RunningAnalysis>("analysis://progress", (p) => { if (p.flight_id === flightId) setRunning(p); }).then(keep);
    onEvent<AnalysisDone>("analysis://done", (d) => {
      if (d.flight_id !== flightId) return;
      setRunning(null);
      if (d.error) setFailure(d.error.message);
      // A failed run is stored too, with what the groups found: show whatever is newest.
      if (!d.cancelled) load();
    }).then(keep);
    return () => { gone = true; ends.forEach((end) => end()); };
  }, [flightId, load]);

  const start = () => {
    setBusy(true);
    setFailure(null);
    api.analyze(flightId)
      .then(() => setSetup(null))
      .catch((err: ApiError) => {
        if (err?.code === "analysis.setup") {
          const problems = err.message.split("\n").filter(Boolean);
          setSetup({ problems, project: setup?.project ?? null });
          // The check also says where the project is looked for.
          api.analysisCheck(flightId).then((s) => setSetup({ problems: s.problems.length > 0 ? s.problems : problems, project: s.project })).catch(() => {});
        } else {
          setFailure(errorText(err));
        }
      })
      .finally(() => setBusy(false));
  };

  const pickProject = async () => {
    const folder = await pickFolder();
    if (!folder) return;
    try {
      await api.setAnalysisProject(folder);
      start();
    } catch (err) {
      setFailure(errorText(err));
    }
  };

  const pickProgram = async () => {
    const program = await pickProgram_();
    if (!program) return;
    try {
      await api.setAislang(program);
      start();
    } catch (err) {
      setFailure(errorText(err));
    }
  };

  const cancel = () => { if (running) void api.cancelJob(running.job_id); };
  const shared: Shared = { flightId, duration: props.duration, now: props.now, onSeek: props.onSeek };

  if (!loaded) return <div className="analysis"><p className="muted">Loading…</p></div>;
  return (
    <div className="analysis">
      {failure && <p className="error">{failure}</p>}
      {running && <Running running={running} onCancel={cancel} />}
      {!running && setup && <Setup problems={setup.problems} project={setup.project} busy={busy} onRetry={start} onPickProject={pickProject} onPickProgram={pickProgram} />}
      {!running && !record && !setup && (
        <div className="analysis-empty">
          <p><strong>This flight has not been analysed.</strong></p>
          <p>
            An analysis reads the whole log in eight groups (power, vibration, motors, attitude control, navigation
            sensors, pilot input, the flight controller, and the configuration) and reports what went wrong, why, and
            what to change. Every statement points at the part of the log it rests on.
          </p>
          <p className="muted small">
            This uses the internet: statistics of this flight's telemetry, and what the agents ask for while they
            work, go to the model provider set up in the aiSlang project. A run takes a few minutes and costs a
            fraction of a dollar there.
          </p>
          <p><button className="primary" onClick={start} disabled={busy}>{busy ? "Starting…" : "Analyse this flight"}</button></p>
        </div>
      )}
      {record && (
        <>
          <div className="analysis-meta small">
            <span>
            {ids.length > 1 ? (
              <label>
                <span className="muted">Analysed </span>
                <select value={record.id} onChange={(e) => load(e.target.value)} aria-label="Which analysis to show">
                  {ids.map((id) => <option key={id} value={id}>{id === record.id ? whenText(record.created_utc) : whenText(`${id.slice(0, 4)}-${id.slice(4, 6)}-${id.slice(6, 8)} ${id.slice(9, 11)}:${id.slice(11, 13)}:${id.slice(13, 15)}`)}</option>)}
                </select>
              </label>
            ) : <span className="muted">Analysed {whenText(record.created_utc)}</span>}
            <span className="muted"> · took {tookText(record.seconds)}</span>
            {record.report && (
              <span className={`citation-count ${record.citations.confirmed === record.citations.total ? "muted" : "cite-count-off"}`}
                title="ZipFlight reads every cited part of the log again and compares it with what the report says.">
                {record.citations.confirmed} of {record.citations.total} citation{record.citations.total === 1 ? "" : "s"} confirmed by the log
              </span>
            )}
            </span>
            {!running && <button onClick={start} disabled={busy}>{busy ? "Starting…" : "Analyse again"}</button>}
          </div>
          <Report {...shared} record={record} />
        </>
      )}
    </div>
  );
}
