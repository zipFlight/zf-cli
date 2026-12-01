// SPDX-License-Identifier: AGPL-3.0-or-later
// The flight's track on the replay page, with a marker at the playback position that points
// where the nose points.
//
// The background follows the Map setting: off, the track is drawn to scale on a plain surface
// and nothing leaves the computer.
import { useEffect, useMemo, useRef, useState } from "react";
import * as maplibregl from "maplibre-gl";
import type { GeoJSONSource } from "maplibre-gl";
import { api } from "./api";
import { currentUnits } from "./format";
import { STREET_MAP, css, plainStyle } from "./MapView";

/** The track with the time of every point; `yaw` in degrees from north, where it was logged. */
type Track = { t: number[]; lon: number[]; lat: number[]; yaw: (number | null)[] };

/** Index of the last entry of `times` that is not after `t`, or 0. */
function indexAt(times: number[], t: number): number {
  let lo = 0;
  let hi = times.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (times[mid] <= t) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

function line(track: Track, upTo: number): GeoJSON.Feature<GeoJSON.LineString> {
  const coordinates: [number, number][] = [];
  for (let i = 0; i <= upTo && i < track.t.length; i++) coordinates.push([track.lon[i], track.lat[i]]);
  // A line needs two points to be drawn.
  if (coordinates.length === 1) coordinates.push(coordinates[0]);
  return { type: "Feature", properties: {}, geometry: { type: "LineString", coordinates } };
}

/** Position and heading at a time, moving smoothly between logged points. */
function placeAt(track: Track, t: number): { lon: number; lat: number; yaw: number | null; index: number } {
  const i = indexAt(track.t, t);
  const j = Math.min(i + 1, track.t.length - 1);
  const gap = track.t[j] - track.t[i];
  // Across a hole in the log (no position for a while) the marker waits at the last point.
  const f = gap > 0 && gap < 5 ? Math.max(0, Math.min(1, (t - track.t[i]) / gap)) : 0;
  let yaw = track.yaw[i];
  const next = track.yaw[j];
  if (yaw != null && next != null) yaw += ((((next - yaw) % 360) + 540) % 360 - 180) * f; // the short way round
  return {
    lon: track.lon[i] + (track.lon[j] - track.lon[i]) * f,
    lat: track.lat[i] + (track.lat[j] - track.lat[i]) * f,
    yaw,
    index: i,
  };
}

function markerElement(): HTMLDivElement {
  const el = document.createElement("div");
  el.className = "craft-marker";
  el.innerHTML =
    '<svg viewBox="-16 -16 32 32" width="32" height="32" aria-hidden="true">' +
    '<path class="arrow" d="M0 -13 L9 10 L0 5 L-9 10 Z"/><circle class="dot" r="7"/></svg>';
  return el;
}

export default function ReplayMap(props: {
  flightId: string;
  duration: number;
  now: number;
  streetMap: boolean;
  onSeek: (t: number) => void;
}) {
  const { flightId, duration, now, streetMap } = props;
  const holder = useRef<HTMLDivElement>(null);
  const map = useRef<maplibregl.Map | null>(null);
  const marker = useRef<maplibregl.Marker | null>(null);
  const [track, setTrack] = useState<Track | null>(null);
  const [missing, setMissing] = useState(false);
  const [ready, setReady] = useState(false);
  const [offline, setOffline] = useState(false);
  const [follow, setFollow] = useState(() => {
    try {
      return localStorage.getItem("zf.replayFollow") === "1";
    } catch {
      return false;
    }
  });
  const chooseFollow = (on: boolean) => {
    setFollow(on);
    try {
      localStorage.setItem("zf.replayFollow", on ? "1" : "0");
    } catch {
      // The choice then lasts until the page is left.
    }
  };

  // Positions about four times a second of flight, which is as often as most GPS units report.
  useEffect(() => {
    let current = true;
    setTrack(null);
    setMissing(false);
    const buckets = Math.round(Math.max(500, Math.min(6000, duration * 4)));
    const get = (field: string) =>
      api.series(flightId, { msg_type: "Signals", field, instance: null, from_s: 0, to_s: duration + 1, buckets });
    Promise.all([get("lat"), get("lon"), get("yaw").catch(() => null)])
      .then(([lat, lon, yaw]) => {
        if (!current) return;
        const out: Track = { t: [], lon: [], lat: [], yaw: [] };
        const n = Math.min(lat.t_s.length, lon.t_s.length);
        for (let i = 0; i < n; i++) {
          const la = (lat.min[i] + lat.max[i]) / 2;
          const lo = (lon.min[i] + lon.max[i]) / 2;
          // Before the first fix receivers report zeros.
          if (!Number.isFinite(la) || !Number.isFinite(lo) || (Math.abs(la) < 1e-6 && Math.abs(lo) < 1e-6)) continue;
          let heading: number | null = null;
          if (yaw && yaw.t_s.length > 0) {
            const k = indexAt(yaw.t_s, lat.t_s[i]);
            if (Math.abs(yaw.t_s[k] - lat.t_s[i]) < 2) {
              // A bucket that spans north holds both ends of the scale; its middle would point south.
              heading = yaw.max[k] - yaw.min[k] > 180 ? yaw.max[k] : (yaw.min[k] + yaw.max[k]) / 2;
            }
          }
          out.t.push(lat.t_s[i]);
          out.lat.push(la);
          out.lon.push(lo);
          out.yaw.push(heading);
        }
        if (out.t.length < 2) setMissing(true);
        else setTrack(out);
      })
      .catch(() => current && setMissing(true));
    return () => {
      current = false;
    };
  }, [flightId, duration]);

  const bounds = useMemo(() => {
    if (!track) return null;
    const box = new maplibregl.LngLatBounds();
    track.t.forEach((_, i) => box.extend([track.lon[i], track.lat[i]]));
    return box;
  }, [track]);
  // Until the user moves or zooms the map, it keeps showing the whole track, whatever size
  // the pane takes.
  const moved = useRef(false);
  const fit = () => {
    moved.current = false;
    if (bounds) map.current?.fitBounds(bounds, { padding: 40, maxZoom: 18, duration: 0 });
  };

  const latest = useRef({ track, now, onSeek: props.onSeek, follow, chooseFollow, bounds });
  latest.current = { track, now, onSeek: props.onSeek, follow, chooseFollow, bounds };
  const drawn = useRef(-1);

  // Build the map once per background choice.
  useEffect(() => {
    if (!holder.current) return;
    setReady(false);
    setOffline(false);
    const instance = new maplibregl.Map({
      container: holder.current,
      style: streetMap ? STREET_MAP : plainStyle(),
      attributionControl: false,
      dragRotate: false,
      pitchWithRotate: false,
      maxZoom: 20,
    });
    map.current = instance;
    instance.touchZoomRotate.disableRotation();
    instance.addControl(
      new maplibregl.ScaleControl({ unit: currentUnits() === "imperial" ? "imperial" : "metric" }),
      "bottom-left",
    );
    if (streetMap) instance.addControl(new maplibregl.AttributionControl({ compact: true }));

    let loaded = false;
    // Without a connection the street map never arrives: carry on with the plain surface.
    const fallBack = () => {
      if (loaded || !streetMap) return;
      loaded = true;
      setOffline(true);
      instance.setStyle(plainStyle());
    };
    const giveUp = window.setTimeout(fallBack, 6000);
    instance.on("error", (e) => {
      if (!instance.isStyleLoaded() && !loaded) fallBack();
      else console.debug("map:", e.error?.message);
    });
    instance.on("style.load", () => {
      if (instance.getSource("track")) return;
      const series = css("--series");
      const empty: GeoJSON.FeatureCollection = { type: "FeatureCollection", features: [] };
      for (const id of ["track", "flown", "home"]) instance.addSource(id, { type: "geojson", data: empty });
      const round = { "line-join": "round", "line-cap": "round" } as const;
      // The whole track faintly; the part flown so far clearly, on top.
      instance.addLayer({ id: "track", type: "line", source: "track", layout: round, paint: { "line-color": series, "line-width": 2, "line-opacity": 0.45 } });
      instance.addLayer({ id: "flown-edge", type: "line", source: "flown", layout: round, paint: { "line-color": css("--surface"), "line-width": 7 } });
      instance.addLayer({ id: "flown", type: "line", source: "flown", layout: round, paint: { "line-color": series, "line-width": 3.5 } });
      instance.addLayer({
        id: "home", type: "circle", source: "home",
        paint: { "circle-radius": 5, "circle-color": css("--surface"), "circle-stroke-color": series, "circle-stroke-width": 2 },
      });
      loaded = true;
      window.clearTimeout(giveUp);
      drawn.current = -1;
      setReady(true);
    });

    // Moving the map by hand means the user wants to look elsewhere: stop following.
    instance.on("dragstart", () => {
      moved.current = true;
      if (latest.current.follow) latest.current.chooseFollow(false);
    });
    instance.on("zoomstart", (e) => {
      if (e.originalEvent) moved.current = true;
    });
    // A click on or near the track goes to the moment the craft was there.
    instance.on("click", (e) => {
      const { track, now, onSeek } = latest.current;
      if (!track) return;
      let best = -1;
      let bestScore = Infinity;
      for (let i = 0; i < track.t.length; i++) {
        const p = instance.project([track.lon[i], track.lat[i]]);
        const d = Math.hypot(p.x - e.point.x, p.y - e.point.y);
        if (d > 14) continue;
        // Where the track passes a spot more than once, the pass nearest in time wins.
        const score = d + Math.abs(track.t[i] - now) * 0.02;
        if (score < bestScore) [best, bestScore] = [i, score];
      }
      if (best >= 0) onSeek(track.t[best]);
    });
    instance.on("mousemove", (e) => {
      const { track } = latest.current;
      let near = false;
      if (track) {
        for (let i = 0; i < track.t.length && !near; i++) {
          const p = instance.project([track.lon[i], track.lat[i]]);
          near = Math.hypot(p.x - e.point.x, p.y - e.point.y) <= 14;
        }
      }
      instance.getCanvas().style.cursor = near ? "pointer" : "";
    });

    // The pane changes size when the views are swapped or the columns are resized.
    const observer = new ResizeObserver(() => {
      instance.resize();
      const { bounds, follow } = latest.current;
      if (bounds && !moved.current && !follow) instance.fitBounds(bounds, { padding: 40, maxZoom: 18, duration: 0 });
    });
    observer.observe(holder.current);
    return () => {
      window.clearTimeout(giveUp);
      observer.disconnect();
      marker.current?.remove();
      marker.current = null;
      instance.remove();
      map.current = null;
    };
  }, [streetMap]);

  // The track, once both it and the map are there.
  useEffect(() => {
    const instance = map.current;
    if (!instance || !ready || !track || !bounds) return;
    (instance.getSource("track") as GeoJSONSource).setData(line(track, track.t.length - 1));
    (instance.getSource("home") as GeoJSONSource).setData({
      type: "Feature", properties: {}, geometry: { type: "Point", coordinates: [track.lon[0], track.lat[0]] },
    });
    drawn.current = -1;
    moved.current = false;
    instance.fitBounds(bounds, { padding: 40, maxZoom: 18, duration: 0 });
  }, [ready, track, bounds]);

  // The marker and the flown part follow the clock.
  useEffect(() => {
    const instance = map.current;
    if (!instance || !ready || !track) return;
    const place = placeAt(track, now);
    if (!marker.current) {
      marker.current = new maplibregl.Marker({ element: markerElement(), rotationAlignment: "map", pitchAlignment: "map" })
        .setLngLat([place.lon, place.lat])
        .addTo(instance);
    }
    marker.current.setLngLat([place.lon, place.lat]);
    marker.current.getElement().classList.toggle("no-heading", place.yaw == null);
    if (place.yaw != null) marker.current.setRotation(place.yaw);
    if (place.index !== drawn.current) {
      drawn.current = place.index;
      (instance.getSource("flown") as GeoJSONSource | undefined)?.setData(line(track, place.index));
    }
    if (follow) instance.jumpTo({ center: [place.lon, place.lat] });
  }, [ready, track, now, follow]);

  return (
    <div className="replay-map">
      <div className="map-canvas" ref={holder} />
      {track && (
        <div className="map-buttons">
          <button className={follow ? "active" : ""} aria-pressed={follow} onClick={() => chooseFollow(!follow)}
            title="Keep the craft in the middle of the map">Follow</button>
          <button onClick={() => { chooseFollow(false); fit(); }} title="Show the whole track">Fit track</button>
        </div>
      )}
      {missing && <div className="stage-note">No positions were logged for this flight.</div>}
      {offline && <div className="map-offline muted small">Street map not reachable; showing the track only.</div>}
    </div>
  );
}
