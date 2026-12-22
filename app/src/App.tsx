// SPDX-License-Identifier: AGPL-3.0-or-later
import { useCallback, useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, errorText, inDesktopApp, pickFolder, setLibraryRoot, type AppInfo, type FlightFilter, type LibraryInfo } from "./api";
import { UNIT_CHOICES, currentUnits, duration, setUnits, type Units } from "./format";
import Vehicles from "./Vehicles";
import AnalysisSettings from "./AnalysisSetup";
import Library from "./Library";
import Privacy from "./Privacy";
import { applyTheme, storedTheme, type Theme } from "./theme";
import VideoTest from "./VideoTest";

type Screen = "library" | "vehicles" | "settings" | "video" | "privacy";

function useStored(key: string, initial: boolean): [boolean, (v: boolean) => void] {
  const [value, setValue] = useState(() => {
    try {
      const saved = localStorage.getItem(key);
      return saved === null ? initial : saved === "1";
    } catch {
      return initial;
    }
  });
  return [value, (v) => {
    setValue(v);
    try {
      localStorage.setItem(key, v ? "1" : "0");
    } catch {
      // The choice then lasts until the app is closed.
    }
  }];
}

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [library, setLibrary] = useState<LibraryInfo | null | undefined>(undefined);
  const [screen, setScreen] = useState<Screen>("library");
  // Set when the library is opened from a vehicle, to show that vehicle's flights.
  const [startFilter, setStartFilter] = useState<FlightFilter | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [copyLogs, setCopyLogs] = useStored("zf.copyLogs", true);
  const [path, setPath] = useState("");
  const [streetMap, setStreetMap] = useStored("zf.streetMap", false);
  const [findOnAttach, setFindOnAttach] = useStored("zf.findOnAttach", true);
  const [proxyHeight, setProxyHeightState] = useState(() => {
    try {
      const saved = localStorage.getItem("zf.proxyHeight");
      return saved === null ? 1080 : Number(saved) || 0;
    } catch {
      return 1080;
    }
  });
  const setProxyHeight = (height: number) => {
    setProxyHeightState(height);
    try {
      localStorage.setItem("zf.proxyHeight", String(height));
    } catch {
      // The choice then lasts until the app is closed.
    }
  };
  if (library) setLibraryRoot(library.root);
  const [theme, setTheme] = useState<Theme>(storedTheme);
  const [units, setUnitsState] = useState<Units>(currentUnits);
  const chooseUnits = (u: Units) => {
    setUnits(u);
    setUnitsState(u);
  };
  const chooseTheme = (t: Theme) => {
    setTheme(t);
    applyTheme(t);
  };

  const refresh = useCallback(() => {
    api.libraryInfo().then(setLibrary).catch((err) => {
      setLibrary(null);
      setFailure(errorText(err));
    });
  }, []);

  useEffect(() => {
    api.appInfo().then((i) => {
      setInfo(i);
      setPath(i.library_path ?? i.default_library_path ?? "");
    }).catch((err) => setFailure(errorText(err)));
    refresh();
  }, [refresh]);

  // The Analysis tab beside a replay sends here for where the agents and aislang are.
  useEffect(() => {
    const show = () => setScreen("settings");
    window.addEventListener("zf:open-settings", show);
    return () => window.removeEventListener("zf:open-settings", show);
  }, []);

  const open = (target: string) => {
    setFailure(null);
    api.libraryOpen(target).then((lib) => {
      setLibrary(lib);
      setPath(lib.root);
      setScreen("library");
    }).catch((err) => setFailure(errorText(err)));
  };
  const browse = () => pickFolder().then((picked) => picked && setPath(picked));

  const chooser = (
    <div className="chooser">
      <label htmlFor="library-path">Library folder</label>
      <div className="row">
        <input id="library-path" value={path} onChange={(e) => setPath(e.target.value)} spellCheck={false} />
        {inDesktopApp && <button onClick={browse}>Browse…</button>}
        <button className="primary" onClick={() => open(path)} disabled={!path.trim()}>
          {library ? "Open" : "Create or open"}
        </button>
      </div>
      <p className="muted small">
        A plain folder: one catalog file, and per flight the telemetry as Parquet files and a copy of the log.
        An existing library is opened; an empty or new folder becomes one.
      </p>
    </div>
  );

  return (
    <div className="app">
      {/* The window has no title bar of its own: this row is it. Its empty parts drag the
          window (double click: full size), and the buttons at the end stand in for the
          system's. The attribute works only on the element under the pointer, so each
          part that is not a control carries it. */}
      <header data-tauri-drag-region>
        <img className="brand-mark" src={`${import.meta.env.BASE_URL}icon.svg`} alt="" data-tauri-drag-region />
        <span className="brand" data-tauri-drag-region>ZipFlight</span>
        {library && (
          <span className="muted small" data-tauri-drag-region>
            {library.flights} {library.flights === 1 ? "flight" : "flights"} · {duration(library.total_duration_s)} logged · {library.root}
          </span>
        )}
        <span className="spacer" data-tauri-drag-region />
        <nav>
          <button className={screen === "library" ? "tab active" : "tab"} onClick={() => { setStartFilter(null); setScreen("library"); }}>Library</button>
          {library && <button className={screen === "vehicles" ? "tab active" : "tab"} onClick={() => setScreen("vehicles")}>Vehicles</button>}
          <button className={screen === "settings" ? "tab active" : "tab"} onClick={() => setScreen("settings")}>Settings</button>
        </nav>
        {inDesktopApp && (
          <div className="window-buttons">
            <button aria-label="Minimise" title="Minimise" onClick={() => void getCurrentWindow().minimize()}>
              <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M2 6.5h8" /></svg>
            </button>
            <button aria-label="Full size or back" title="Full size or back" onClick={() => void getCurrentWindow().toggleMaximize()}>
              <svg viewBox="0 0 12 12" aria-hidden="true"><rect x="2.5" y="2.5" width="7" height="7" /></svg>
            </button>
            <button className="close" aria-label="Close" title="Close" onClick={() => void getCurrentWindow().close()}>
              <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 2.5l7 7M9.5 2.5l-7 7" /></svg>
            </button>
          </div>
        )}
      </header>

      {failure && <p className="error banner">{failure}</p>}

      {library === undefined ? (
        <p className="muted center">Starting…</p>
      ) : screen === "video" ? (
        <div className="page"><VideoTest /></div>
      ) : screen === "vehicles" && library ? (
        <Vehicles onChanged={refresh} onShowFlights={(vehicle_id, config_id) => { setStartFilter({ vehicle_id, config_id }); setScreen("library"); }} />
      ) : screen === "privacy" ? (
        <Privacy onBack={() => setScreen("settings")} />
      ) : screen === "settings" || library === null ? (
        <div className="page">
          {library === null ? (
            <>
              <h2>Where should your flights live?</h2>
              <p>
                ZipFlight keeps everything in one folder on this computer. Nothing is sent anywhere.{" "}
                <button className="link" onClick={() => setScreen("privacy")}>Privacy</button>
              </p>
            </>
          ) : <h2>Settings</h2>}
          {chooser}
          {library && (
            <>
              <h3>Appearance</h3>
              <div className="segmented" role="group" aria-label="Theme">
                {([["system", "System"], ["light", "Light"], ["dark", "Dark"]] as [Theme, string][]).map(([id, label]) => (
                  <button key={id} className={theme === id ? "active" : ""} aria-pressed={theme === id}
                    onClick={() => chooseTheme(id)}>
                    {label}
                  </button>
                ))}
              </div>
              <h3>Units</h3>
              <select value={units} onChange={(e) => chooseUnits(e.target.value as Units)} aria-label="Units">
                {UNIT_CHOICES.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
              </select>
              <h3>Map</h3>
              <label className="check">
                <input type="checkbox" checked={streetMap} onChange={(e) => setStreetMap(e.target.checked)} />
                Show a street map behind the tracks
              </label>
              <p className="muted small">
                Off: tracks are drawn to scale on a plain surface and ZipFlight makes no network requests.
                On: map pictures are loaded from OpenFreeMap (tiles.openfreemap.org), a free service built on
                OpenStreetMap, as you look around. That server then sees your internet address and which area
                you are viewing; your flights and tracks are not sent. Without a connection the map falls back to
                tracks only.
              </p>
              <h3>Video</h3>
              <label className="check">
                Playback copy
                <select value={proxyHeight} onChange={(e) => setProxyHeight(Number(e.target.value))} aria-label="Size of the playback copy">
                  <option value={720}>up to 720p (smallest, plays anywhere)</option>
                  <option value={1080}>up to 1080p</option>
                  <option value={1440}>up to 1440p</option>
                  <option value={2160}>up to 4K</option>
                  <option value={0}>same size as the video</option>
                </select>
              </label>
              <label className="check">
                <input type="checkbox" checked={findOnAttach} onChange={(e) => setFindOnAttach(e.target.checked)} />
                Look for each video's place on the flight when it is attached
              </label>
              <p className="muted small">
                The video's picture and sound are compared with the log. It is placed only when one place stands
                out clearly; otherwise it stays where it would be anyway, and you can place it by hand. Takes a
                moment longer per video.
              </p>
              <p className="muted small">
                Replay shows a copy of each video that is made when you attach it, because camera files often do
                not seek well. A video is never enlarged. Larger copies take more space and need a faster
                computer to play smoothly. The setting applies to videos attached from now on; to change one that
                is already attached, detach it and attach it again. The original is kept either way.
              </p>
              <h3>Importing</h3>
              <label className="check">
                <input type="checkbox" checked={copyLogs} onChange={(e) => setCopyLogs(e.target.checked)} />
                Copy logs into the library
              </label>
              <p className="muted small">
                On: the library is complete by itself and can be backed up as one folder. Off: the library only
                remembers where each log was, which saves space but breaks if the files move.
              </p>
              <AnalysisSettings />
              <h3>About</h3>
              <p className="muted small">
                {info ? `${info.name} ${info.version} · ${info.license}` : ""} · library format {library.schema_version}
                {" · "}<button className="link" onClick={() => setScreen("privacy")}>Privacy</button>
                {" · "}<button className="link" onClick={() => setScreen("video")}>Video playback test</button>
              </p>
            </>
          )}
        </div>
      ) : (
        <Library library={library} copyLogs={copyLogs} streetMap={streetMap} proxyHeight={proxyHeight} findOnAttach={findOnAttach} startFilter={startFilter} onLibraryChanged={refresh} />
      )}
    </div>
  );
}
