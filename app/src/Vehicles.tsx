// SPDX-License-Identifier: AGPL-3.0-or-later
// The vehicles of the library: what each one is, its parts, and the parameter sets it flew
// with over time, with the changes from one to the next.
import { useCallback, useEffect, useMemo, useState } from "react";
import {
  api, errorText, pickImages, pickJson, pickSavePath, useLibraryFileUrl,
  type ConfigRow, type ParamDiff, type ParamRow, type VehicleDetail, type VehicleRow,
} from "./api";
import { duration } from "./format";
import { EditableText } from "./widgets";

const day = (when: string | null) => (when ? when.slice(0, 10) : "no date");
const value = (v: number | null) => (v == null ? "–" : String(Number(v.toPrecision(7))));

/** When a config was in use, as briefly as it can be said. */
function period(c: ConfigRow): string {
  if (!c.first_used) return "flights without a date";
  const [from, to] = [day(c.first_used), day(c.last_used)];
  return from === to ? from : `${from} to ${to}`;
}

type JsonObject = { [key: string]: unknown };
const isObject = (v: unknown): v is JsonObject => typeof v === "object" && v !== null && !Array.isArray(v);
const filled = (v: unknown) => v !== null && v !== undefined && v !== "";

/** The parts list of ArduPilot Methodic Configurator, one card a part. */
function Parts(props: { components: unknown }) {
  const parts = isObject(props.components) && isObject(props.components.Components) ? props.components.Components : {};
  const cards = Object.entries(parts).filter(([, part]) => isObject(part));
  if (cards.length === 0) return <p className="muted small">The file lists no parts.</p>;
  return (
    <div className="parts">
      {cards.map(([name, part]) => {
        const sections = Object.entries(part as JsonObject);
        const product = sections.find(([key]) => key === "Product")?.[1];
        const what = isObject(product) ? [product.Manufacturer, product.Model, product.Version].filter(filled).join(" ") : "";
        const rows: [string, string][] = [];
        for (const [section, content] of sections) {
          if (section === "Product") {
            if (isObject(content) && filled(content.URL)) rows.push(["Link", String(content.URL)]);
          } else if (isObject(content)) {
            for (const [key, v] of Object.entries(content)) {
              if (filled(v) && !isObject(v)) rows.push([`${section}: ${key}`, String(v)]);
            }
          } else if (filled(content)) {
            rows.push([section, String(content)]);
          }
        }
        if (!what && rows.length === 0) return null;
        return (
          <div key={name} className="part">
            <div className="part-name">{name}</div>
            {what && <div>{what}</div>}
            {rows.length > 0 && (
              <dl>
                {rows.map(([key, v]) => (
                  <div key={key}><dt>{key}</dt><dd>{v}</dd></div>
                ))}
              </dl>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** A picture from inside the library; nothing until its address is known. */
function Photo(props: { path: string | null; className?: string; alt: string; onClick?: () => void }) {
  const url = useLibraryFileUrl(props.path);
  if (!url) return <span className={`${props.className ?? ""} photo-empty`} aria-hidden="true" />;
  return <img className={props.className} src={url} alt={props.alt} loading="lazy" onClick={props.onClick} />;
}

/** The parameters that differ between two configs, or all of one config. */
function ParamTable(props: {
  title: string;
  diff?: ParamDiff[];
  all?: ParamRow[];
  onClose: () => void;
}) {
  const [filter, setFilter] = useState("");
  const words = filter.toUpperCase().split(/\s+/).filter(Boolean);
  const keep = (name: string) => words.every((w) => name.toUpperCase().includes(w));
  const diff = props.diff?.filter((d) => keep(d.name));
  const all = props.all?.filter((p) => keep(p.name));
  const total = props.diff?.length ?? props.all?.length ?? 0;
  return (
    <section className="params">
      <div className="row">
        <h3>{props.title}</h3>
        <span className="spacer" />
        <input type="search" placeholder="Find a parameter" value={filter} onChange={(e) => setFilter(e.target.value)} />
        <button onClick={props.onClose} aria-label="Close">×</button>
      </div>
      {total === 0 ? (
        <p className="muted">{props.diff ? "No parameter differs between these two." : "This config has no parameters."}</p>
      ) : (
        <div className="params-scroll">
          <table className="flights params-table">
            <thead>
              {diff ? <tr><th>Parameter</th><th className="num">Before</th><th className="num">After</th><th></th></tr>
                : <tr><th>Parameter</th><th className="num">Value</th></tr>}
            </thead>
            <tbody>
              {diff?.map((d) => (
                <tr key={d.name}>
                  <td>{d.name}</td>
                  <td className="num">{d.before == null && d.after != null ? "" : value(d.before)}</td>
                  <td className="num">{d.after == null && d.before != null ? "" : value(d.after)}</td>
                  <td className="muted small">{d.before == null ? "new" : d.after == null ? "gone" : ""}</td>
                </tr>
              ))}
              {all?.map((p) => <tr key={p.name}><td>{p.name}</td><td className="num">{value(p.value)}</td></tr>)}
            </tbody>
          </table>
        </div>
      )}
      <p className="muted small">
        Values the autopilot adjusts by itself (calibration it learns in flight, statistics) are not part of a
        config, so that they do not make every flight look like a new one.
      </p>
    </section>
  );
}

export default function Vehicles(props: {
  /** Opens the library showing only this vehicle's flights, or only those with one config. */
  onShowFlights: (vehicleId: string, configId?: string) => void;
  onChanged: () => void;
}) {
  const [list, setList] = useState<VehicleRow[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [vehicle, setVehicle] = useState<VehicleDetail | null>(null);
  const [configs, setConfigs] = useState<ConfigRow[]>([]);
  const [failure, setFailure] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [shown, setShown] = useState<{ title: string; diff?: ParamDiff[]; all?: ParamRow[] } | null>(null);
  const [mergeInto, setMergeInto] = useState("");
  const [confirming, setConfirming] = useState<"merge" | "remove" | null>(null);
  const [newName, setNewName] = useState<string | null>(null);

  const fail = (err: unknown) => setFailure(errorText(err));
  const loadList = useCallback(
    () => api.vehicles().then((rows) => {
      setList(rows);
      setSelected((now) => (now && rows.some((v) => v.vehicle_id === now) ? now : rows[0]?.vehicle_id ?? null));
    }).catch(fail),
    [],
  );
  useEffect(() => { loadList(); }, [loadList]);

  const loadVehicle = useCallback((id: string) => {
    return Promise.all([api.vehicle(id), api.vehicleConfigs(id)]).then(([v, c]) => {
      setVehicle(v);
      setConfigs(c);
    }).catch(fail);
  }, []);
  useEffect(() => {
    setVehicle(null);
    setConfigs([]);
    setPicked([]);
    setShown(null);
    setConfirming(null);
    setMergeInto("");
    setNote(null);
    setEnlarged(null);
    if (selected) loadVehicle(selected);
  }, [selected, loadVehicle]);

  const changed = () => {
    loadList();
    props.onChanged();
  };
  const save = (patch: { name?: string; kind?: string; frame?: string; notes?: string }) => {
    if (!vehicle) return;
    setFailure(null);
    api.updateVehicle(vehicle.vehicle_id, patch).then((v) => { setVehicle(v); changed(); }).catch(fail);
  };
  const others = useMemo(() => (list ?? []).filter((v) => v.vehicle_id !== selected), [list, selected]);
  const number = (configId: string) => configs.findIndex((c) => c.config_id === configId) + 1;

  const showDiff = (before: ConfigRow, after: ConfigRow) => {
    setFailure(null);
    api.configDiff(before.config_id, after.config_id)
      .then((diff) => setShown({ title: `Changes from config ${number(before.config_id)} (${period(before)}) to config ${number(after.config_id)} (${period(after)})`, diff }))
      .catch(fail);
  };
  const showAll = (c: ConfigRow) => {
    setFailure(null);
    api.configParams(c.config_id)
      .then((all) => setShown({ title: `Config ${number(c.config_id)} (${period(c)}): all ${all.length} parameters`, all }))
      .catch(fail);
  };
  const exportConfig = async (c: ConfigRow) => {
    if (!vehicle) return;
    setFailure(null);
    const safe = vehicle.name.replace(/[^\w.-]+/g, "_");
    const path = await pickSavePath(`${safe}-config-${number(c.config_id)}-${day(c.first_used)}.param`);
    if (!path) return;
    api.exportConfig(c.config_id, path).then(() => setNote(`Saved ${path}`)).catch(fail);
  };
  const [enlarged, setEnlarged] = useState<string | null>(null);
  const photoAction = (action: Promise<VehicleDetail>) => {
    setFailure(null);
    action.then((v) => { setVehicle(v); changed(); }).catch(fail);
  };
  const addPhotos = async () => {
    if (!vehicle) return;
    const paths = await pickImages();
    if (paths.length > 0) photoAction(api.addVehiclePhotos(vehicle.vehicle_id, paths));
  };
  const importParts = async () => {
    if (!vehicle) return;
    setFailure(null);
    const path = await pickJson();
    if (!path) return;
    api.vehicleComponents(vehicle.vehicle_id, path).then(setVehicle).catch(fail);
  };
  const merge = () => {
    if (!vehicle || !mergeInto) return;
    api.mergeVehicles(vehicle.vehicle_id, mergeInto).then(() => {
      setSelected(mergeInto);
      changed();
    }).catch(fail);
  };
  const remove = () => {
    if (!vehicle) return;
    api.deleteVehicle(vehicle.vehicle_id).then(() => { setSelected(null); changed(); }).catch(fail);
  };
  const create = () => {
    if (!newName?.trim()) return;
    api.createVehicle(newName).then((id) => {
      setNewName(null);
      loadList().then(() => setSelected(id));
      props.onChanged();
    }).catch(fail);
  };
  const toggle = (configId: string) =>
    setPicked((p) => (p.includes(configId) ? p.filter((x) => x !== configId) : [...p.slice(-1), configId]));
  const pickedRows = configs.filter((c) => picked.includes(c.config_id));

  if (list === null) return <p className="muted center">Loading…</p>;
  return (
    <div className="vehicles">
      <aside className="vehicle-list">
        <ul>
          {list.map((v) => (
            <li key={v.vehicle_id}>
              <button className={v.vehicle_id === selected ? "active" : ""} onClick={() => setSelected(v.vehicle_id)}>
                <Photo path={v.photo} className="vehicle-thumb" alt="" />
                <span>
                  <span className="vehicle-name">{v.name}</span>
                  <span className="muted small">
                    {[v.kind, v.frame].filter(Boolean).join(" · ") || "–"} · {v.flights} {v.flights === 1 ? "flight" : "flights"}
                  </span>
                </span>
              </button>
            </li>
          ))}
          {list.length === 0 && <li className="muted small pad">Vehicles appear when flights are imported.</li>}
        </ul>
        {newName === null ? (
          <button onClick={() => setNewName("")} title="For flights the flight controller's id does not tell apart: one controller that moved to another frame">
            + New vehicle
          </button>
        ) : (
          <div className="row">
            <input autoFocus placeholder="Name" value={newName} onChange={(e) => setNewName(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") create(); if (e.key === "Escape") setNewName(null); }} />
            <button className="primary" onClick={create} disabled={!newName.trim()}>Add</button>
          </div>
        )}
        <p className="muted small">
          A vehicle is made the first time a log from its flight controller is imported. To move a flight to
          another vehicle, open the flight in the library and pick the vehicle there.
        </p>
      </aside>

      <div className="vehicle-page">
        {failure && <p className="error banner">{failure}</p>}
        {note && <p className="muted small">{note}</p>}
        {!vehicle ? (
          <p className="muted center">{selected ? "Loading…" : "No vehicle selected."}</p>
        ) : (
          <>
            <EditableText className="title" value={vehicle.name} placeholder="Name" onSave={(name) => save({ name })} />
            <dl className="facts">
              <div><dt>Flights</dt><dd>
                {vehicle.flights}
                {vehicle.flights > 0 && <> · <button className="link" onClick={() => props.onShowFlights(vehicle.vehicle_id)}>show them</button></>}
              </dd></div>
              <div><dt>Flight time</dt><dd>{duration(vehicle.flight_s)}</dd></div>
              <div><dt>Flown</dt><dd>
                {vehicle.first_flight ? (day(vehicle.first_flight) === day(vehicle.last_flight) ? day(vehicle.first_flight) : `${day(vehicle.first_flight)} to ${day(vehicle.last_flight)}`) : "–"}
              </dd></div>
              <div><dt>Flight controller</dt><dd title={vehicle.board_uid ? `Id ${vehicle.board_uid}` : undefined}>{vehicle.board ?? "–"}</dd></div>
              <div><dt>Kind</dt><dd><EditableText value={vehicle.kind} placeholder="copter, plane, rover…" onSave={(kind) => save({ kind })} /></dd></div>
              <div><dt>Frame</dt><dd><EditableText value={vehicle.frame} placeholder="Frame" onSave={(frame) => save({ frame })} /></dd></div>
            </dl>
            <EditableText multiline value={vehicle.notes} placeholder="Notes: motors, props, battery, what was changed and why"
              onSave={(notes) => save({ notes })} />

            <h3>Photos</h3>
            {vehicle.photos.length > 0 && (
              <div className="photos">
                {vehicle.photos.map((photo, i) => (
                  <figure key={photo}>
                    <Photo path={photo} alt={`${vehicle.name}, photo ${i + 1}`} onClick={() => setEnlarged(photo)} />
                    <figcaption>
                      {i === 0 ? <span className="muted small">Shown in the list</span>
                        : <button className="link" onClick={() => photoAction(api.coverVehiclePhoto(vehicle.vehicle_id, photo))}>Make first</button>}
                      <button className="link" onClick={() => photoAction(api.removeVehiclePhoto(vehicle.vehicle_id, photo))}>Remove</button>
                    </figcaption>
                  </figure>
                ))}
              </div>
            )}
            <div className="row">
              <button onClick={addPhotos}>Add photos…</button>
              <span className="muted small">Copies are kept in the library folder.</span>
            </div>
            {enlarged && (
              <div className="lightbox" onClick={() => setEnlarged(null)} role="dialog" aria-label="Photo">
                <Photo path={enlarged} alt={vehicle.name} />
              </div>
            )}

            <h3>Parameter history</h3>
            {configs.length === 0 ? (
              <p className="muted">No flights, so no parameters yet.</p>
            ) : (
              <>
                <table className="flights configs">
                  <thead>
                    <tr><th></th><th>#</th><th>In use</th><th className="num">Flights</th><th>Firmware</th><th className="num">Parameters</th><th>Changed from the one before</th><th></th></tr>
                  </thead>
                  <tbody>
                    {configs.map((c, i) => (
                      <tr key={c.config_id} className={picked.includes(c.config_id) ? "selected" : ""}>
                        <td><input type="checkbox" checked={picked.includes(c.config_id)} onChange={() => toggle(c.config_id)}
                          aria-label={`Pick config ${i + 1} to compare`} /></td>
                        <td>{i + 1}</td>
                        <td>{period(c)}</td>
                        <td className="num">
                          <button className="link" onClick={() => props.onShowFlights(vehicle.vehicle_id, c.config_id)}
                            title="Show the flights flown with this config in the library">{c.flights}</button>
                        </td>
                        <td>{c.firmware ?? "–"}</td>
                        <td className="num"><button className="link" onClick={() => showAll(c)} title="Show all parameters of this config">{c.params}</button></td>
                        <td>
                          {c.changed == null ? <span className="muted">first</span>
                            : c.changed === 0 ? <span className="muted">nothing (firmware only)</span>
                            : <button className="link" onClick={() => showDiff(configs[i - 1], c)}>{c.changed} {c.changed === 1 ? "parameter" : "parameters"}</button>}
                        </td>
                        <td><button className="link" onClick={() => exportConfig(c)} title="Save this config as a parameter file a ground station can load">Export .param</button></td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                <div className="row">
                  <button disabled={pickedRows.length !== 2} onClick={() => showDiff(pickedRows[0], pickedRows[1])}>Compare the two picked</button>
                  <span className="muted small">Tick any two configs to see what differs between them.</span>
                </div>
              </>
            )}
            {shown && <ParamTable title={shown.title} diff={shown.diff} all={shown.all} onClose={() => setShown(null)} />}

            <h3>Parts</h3>
            {vehicle.components ? <Parts components={vehicle.components} /> : (
              <p className="muted">
                No parts list. ArduPilot Methodic Configurator keeps one per vehicle in a
                file named <code>vehicle_components.json</code>; it can be shown here.
              </p>
            )}
            <div className="row">
              <button onClick={importParts}>{vehicle.components ? "Replace with another file…" : "Import vehicle_components.json…"}</button>
              {vehicle.components != null && (
                <button className="link" onClick={() => api.vehicleComponents(vehicle.vehicle_id, null).then(setVehicle).catch(fail)}>Remove the parts list</button>
              )}
            </div>

            <h3>Merge or remove</h3>
            {others.length > 0 && (
              <div className="row">
                <span>Merge this vehicle into</span>
                <select value={mergeInto} onChange={(e) => { setMergeInto(e.target.value); setConfirming(null); }} aria-label="Vehicle to merge into">
                  <option value="">choose…</option>
                  {others.map((v) => <option key={v.vehicle_id} value={v.vehicle_id}>{v.name} ({v.flights})</option>)}
                </select>
                {confirming === "merge" ? (
                  <>
                    <button className="risky" onClick={merge}>Merge: this cannot be undone</button>
                    <button onClick={() => setConfirming(null)}>Cancel</button>
                  </>
                ) : (
                  <button disabled={!mergeInto} onClick={() => setConfirming("merge")}>Merge…</button>
                )}
              </div>
            )}
            <p className="muted small">
              For one aircraft that shows up as two, because its flight controller was replaced. All flights move to
              the other vehicle, this one disappears, and later logs from its controller go there too.
            </p>
            {vehicle.flights === 0 && (
              <div className="row">
                {confirming === "remove" ? (
                  <>
                    <button className="risky" onClick={remove}>Remove this vehicle</button>
                    <button onClick={() => setConfirming(null)}>Cancel</button>
                  </>
                ) : (
                  <button onClick={() => setConfirming("remove")}>Remove…</button>
                )}
                <span className="muted small">It has no flights.</span>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
