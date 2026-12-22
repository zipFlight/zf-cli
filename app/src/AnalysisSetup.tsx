// SPDX-License-Identifier: AGPL-3.0-or-later
// Settings for the flight analysis: where the agents and the aislang program are, and
// whether everything an analysis needs is in place.

import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, pickFolder, pickProgram, type AnalysisSetup } from "./api";

/** Asked for from the Analysis tab: the settings page then scrolls to this section. */
let wanted = false;

/** Shows the settings page at the analysis section. */
export function openAnalysisSettings() {
  wanted = true;
  window.dispatchEvent(new CustomEvent("zf:open-settings"));
}

export default function AnalysisSettings() {
  const [setup, setSetup] = useState<AnalysisSetup | null>(null);
  const [checking, setChecking] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const section = useRef<HTMLDivElement>(null);

  const check = useCallback(() => {
    setChecking(true);
    api.analysisCheck()
      .then((s) => { setSetup(s); setFailure(null); })
      .catch((err) => setFailure(errorText(err)))
      .finally(() => setChecking(false));
  }, []);

  useEffect(() => {
    check();
    if (wanted) {
      wanted = false;
      section.current?.scrollIntoView({ block: "start" });
    }
  }, [check]);

  // Each change is checked at once, so that a wrong folder or program shows as such here.
  const change = (work: Promise<unknown>) => {
    setFailure(null);
    work.then(check).catch((err) => setFailure(errorText(err)));
  };
  const chooseFolder = async () => {
    const folder = await pickFolder();
    if (folder) change(api.setAnalysisProject(folder));
  };
  const chooseProgram = async () => {
    const program = await pickProgram();
    if (program) change(api.setAislang(program));
  };

  const ready = setup !== null && setup.checks.every((c) => c.ok);
  return (
    <div ref={section} className="analysis-settings">
      <h3>Flight analysis</h3>
      <p className="muted small">
        Optional. Language-model agents read a flight's telemetry and report what went wrong, why, and what to
        change. They are an aiSlang project, the <code>analysis</code> folder of ZipFlight's source
        (github.com/zipFlight/zf-cli); its README has the steps to set it up. Starting an analysis sends that
        flight's statistics to the model provider you set up there.
      </p>
      {failure && <p className="error">{failure}</p>}
      <dl className="setup-places">
        <dt>Agents' folder</dt>
        <dd>
          <code>{setup?.project ?? (setup ? "not chosen" : "…")}</code>
          {setup?.project_from === "environment" ? (
            <span className="muted small"> set by ZF_ANALYSIS_DIR</span>
          ) : (
            <span className="setup-actions">
              <button onClick={chooseFolder}>Choose…</button>
              {setup?.project_from === "chosen" && (
                <button className="link" onClick={() => change(api.setAnalysisProject(null))}>Forget this choice</button>
              )}
            </span>
          )}
        </dd>
        <dt>aislang program</dt>
        <dd>
          <code>{setup?.aislang ?? "…"}</code>
          {setup?.aislang_from === "environment" ? (
            <span className="muted small"> set by ZF_AISLANG</span>
          ) : (
            <span className="setup-actions">
              <button onClick={chooseProgram}>Choose…</button>
              {setup?.aislang_from === "chosen" && (
                <button className="link" onClick={() => change(api.setAislang(null))}>Find it automatically</button>
              )}
            </span>
          )}
        </dd>
      </dl>
      {setup && (
        <ul className="setup-checks" aria-label="What an analysis needs">
          {setup.checks.map((c) => (
            <li key={c.id} className={c.ok ? "ok" : "off"}>
              <span className="setup-mark" aria-hidden>{c.ok ? "✓" : "✗"}</span>
              <span className="setup-title">{c.title}<span className="visually-hidden">{c.ok ? ": in place" : ": missing"}</span></span>
              <span className="setup-detail">{c.detail}</span>
            </li>
          ))}
        </ul>
      )}
      <p className="setup-actions">
        <button onClick={check} disabled={checking}>{checking ? "Checking…" : "Check again"}</button>
        {setup && !checking && (
          <span className={ready ? "muted" : ""}>
            {ready ? "Everything an analysis needs is in place." : "An analysis cannot start until the items marked ✗ are in place."}
          </span>
        )}
      </p>
    </div>
  );
}
