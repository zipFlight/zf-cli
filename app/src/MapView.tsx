// SPDX-License-Identifier: AGPL-3.0-or-later
// All tracks of the listed flights on one map.
//
// The background is optional. Off (the default), or when the tile server cannot be reached,
// the tracks are drawn to scale on a plain surface and nothing leaves the computer. On, a
// street map is loaded from OpenFreeMap; the server then sees which area is being looked at.
import { useEffect, useMemo, useRef, useState } from "react";
import * as maplibregl from "maplibre-gl";
import type { GeoJSONSource, StyleSpecification } from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";
// The map does its heavy work in a worker that lives in a file of its own. The bundler has to be
// told to ship that file (with what it imports) and say where it ended up.
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url";
import type { FlightRow } from "./api";
import { currentUnits, startText } from "./format";
import MapTimeline, { bucketOf, buildTimeline } from "./MapTimeline";

maplibregl.setWorkerUrl(workerUrl);

export const STREET_MAP = "https://tiles.openfreemap.org/styles/liberty";
export function css(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** A map with no background: just a surface in the theme's colour. */
export function plainStyle(): StyleSpecification {
  return {
    version: 8,
    sources: {},
    layers: [{ id: "surface", type: "background", paint: { "background-color": css("--page") } }],
  };
}

function tracks(flights: FlightRow[]): GeoJSON.FeatureCollection {
  return {
    type: "FeatureCollection",
    features: flights
      .filter((f) => f.track_preview && f.track_preview.length > 1)
      .map((f) => ({
        type: "Feature",
        properties: { flight_id: f.flight_id, title: f.title ?? "Untitled", when: startText(f).text },
        geometry: { type: "LineString", coordinates: f.track_preview!.map(([lat, lon]) => [lon, lat]) },
      })),
  };
}

/** Where each track starts. Shown as dots when zoomed out so far that the tracks vanish. */
function starts(flights: FlightRow[]): GeoJSON.FeatureCollection {
  const all = tracks(flights).features as GeoJSON.Feature<GeoJSON.LineString>[];
  return {
    type: "FeatureCollection",
    features: all.map((f) => ({
      type: "Feature",
      properties: f.properties,
      geometry: { type: "Point", coordinates: f.geometry.coordinates[0] },
    })),
  };
}

function bounds(flights: FlightRow[]): maplibregl.LngLatBounds | null {
  const box = new maplibregl.LngLatBounds();
  flights.forEach((f) => f.track_preview?.forEach(([lat, lon]) => box.extend([lon, lat])));
  return box.isEmpty() ? null : box;
}

export default function MapView(props: {
  flights: FlightRow[];
  selected: string | null;
  streetMap: boolean;
  onSelect: (flightId: string) => void;
  /**
   * Called when the user asks for the flights in view: west, south, east, north, and the chosen
   * period as first and last day (`YYYY-MM-DD`) when it is narrower than all time.
   */
  onUseArea: (bbox: [number, number, number, number], period: [string, string] | null) => void;
}) {
  const holder = useRef<HTMLDivElement>(null);
  const map = useRef<maplibregl.Map | null>(null);
  const latest = useRef(props);
  const [ready, setReady] = useState(false);
  const [offline, setOffline] = useState(false);
  const { selected, streetMap } = props;
  const withTrack = useMemo(
    () => props.flights.filter((f) => f.track_preview && f.track_preview.length > 1),
    [props.flights],
  );

  // The period slider. Its buckets depend on how far apart the flights are.
  const startOf = (f: FlightRow) => (f.start_utc ? new Date(f.start_utc.replace(" ", "T") + "Z") : null);
  const timeline = useMemo(
    () => buildTimeline(withTrack.map(startOf).filter((d): d is Date => d !== null)),
    [withTrack],
  );
  const [period, setPeriod] = useState<[number, number] | null>(null);
  const last = timeline ? timeline.counts.length - 1 : 0;
  // A choice made for another set of flights may no longer fit.
  const [from, to] = period && period[1] <= last ? period : [0, last];
  const flights = useMemo(() => {
    if (!timeline || (from === 0 && to === last)) return withTrack;
    return withTrack.filter((f) => {
      const start = startOf(f);
      if (!start) return false;
      const bucket = bucketOf(timeline.edges, start);
      return bucket >= from && bucket <= to;
    });
  }, [withTrack, timeline, from, to, last]);
  const mapped = flights.length;

  // One track is always drawn clearly: the selected flight, else the newest one shown.
  const focus = useMemo(() => {
    if (selected && flights.some((f) => f.flight_id === selected)) return selected;
    const newest = [...flights].sort((a, b) => (b.start_utc ?? "").localeCompare(a.start_utc ?? ""))[0];
    return newest?.flight_id ?? null;
  }, [flights, selected]);
  latest.current = { ...props, flights };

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
      maxZoom: 19,
    });
    map.current = instance;
    instance.touchZoomRotate.disableRotation();
    instance.addControl(new maplibregl.NavigationControl({ showCompass: false }), "top-right");
    instance.addControl(
      new maplibregl.ScaleControl({ unit: currentUnits() === "imperial" ? "imperial" : "metric" }),
      "bottom-left",
    );
    if (streetMap) {
      // The credits come with the map style.
      instance.addControl(new maplibregl.AttributionControl({ compact: true }));
    }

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

    const addTracks = () => {
      if (instance.getSource("tracks")) return;
      const series = css("--series");
      instance.addSource("tracks", { type: "geojson", data: tracks(latest.current.flights), promoteId: "flight_id" });
      // Every track is drawn faintly, so many flights over one field stay readable; the one
      // under the pointer comes forward. The track in focus is drawn again on top, clearly.
      instance.addLayer({
        id: "tracks", type: "line", source: "tracks",
        layout: { "line-join": "round", "line-cap": "round" },
        paint: {
          "line-color": series,
          "line-width": ["case", ["boolean", ["feature-state", "hover"], false], 3, 2],
          "line-opacity": ["case", ["boolean", ["feature-state", "hover"], false], 0.7, 0.4],
        },
      });
      const none = ["==", ["get", "flight_id"], ""] as maplibregl.FilterSpecification;
      instance.addLayer({
        id: "focus-edge", type: "line", source: "tracks", filter: none,
        layout: { "line-join": "round", "line-cap": "round" },
        paint: { "line-color": css("--surface"), "line-width": 8 },
      });
      instance.addLayer({
        id: "focus", type: "line", source: "tracks", filter: none,
        layout: { "line-join": "round", "line-cap": "round" },
        paint: { "line-color": series, "line-width": 4 },
      });
      // A wide invisible line makes thin tracks easy to hit.
      instance.addLayer({
        id: "tracks-hit", type: "line", source: "tracks",
        paint: { "line-color": series, "line-width": 16, "line-opacity": 0 },
      });
      instance.addSource("starts", { type: "geojson", data: starts(latest.current.flights) });
      instance.addLayer({
        id: "starts", type: "circle", source: "starts", maxzoom: 13,
        paint: {
          "circle-radius": 6, "circle-color": series,
          "circle-stroke-color": css("--surface"), "circle-stroke-width": 2,
          "circle-opacity": ["interpolate", ["linear"], ["zoom"], 11, 0.7, 13, 0],
          "circle-stroke-opacity": ["interpolate", ["linear"], ["zoom"], 11, 0.7, 13, 0],
        },
      });
      loaded = true;
      window.clearTimeout(giveUp);
      setReady(true);
    };
    instance.on("style.load", addTracks);

    const tip = new maplibregl.Popup({ closeButton: false, closeOnClick: false, offset: 10, className: "track-tip" });
    let hovered: string | null = null;
    const hover = (id: string | null) => {
      if (id === hovered || !instance.getSource("tracks")) return;
      if (hovered) instance.setFeatureState({ source: "tracks", id: hovered }, { hover: false });
      hovered = id;
      if (id) instance.setFeatureState({ source: "tracks", id }, { hover: true });
    };
    for (const layer of ["tracks-hit", "starts"]) {
      instance.on("mousemove", layer, (e) => {
        const p = e.features?.[0]?.properties;
        if (!p) return;
        hover(String(p.flight_id));
        instance.getCanvas().style.cursor = "pointer";
        const body = document.createElement("div");
        const title = document.createElement("strong");
        title.textContent = String(p.title);
        const when = document.createElement("div");
        when.textContent = String(p.when);
        body.append(title, when);
        tip.setLngLat(e.lngLat).setDOMContent(body).addTo(instance);
      });
      instance.on("mouseleave", layer, () => {
        hover(null);
        instance.getCanvas().style.cursor = "";
        tip.remove();
      });
      instance.on("click", layer, (e) => {
        const id = e.features?.[0]?.properties?.flight_id;
        if (id) latest.current.onSelect(String(id));
      });
    }

    const box = bounds(latest.current.flights);
    if (box) instance.fitBounds(box, { padding: 60, maxZoom: 17, animate: false });

    // The map must follow its container, which changes when the flight panel opens or is resized.
    const observer = new ResizeObserver(() => instance.resize());
    observer.observe(holder.current);
    return () => {
      window.clearTimeout(giveUp);
      observer.disconnect();
      tip.remove();
      instance.remove();
      map.current = null;
    };
  }, [streetMap]);

  // Keep the drawn tracks in step with the list.
  useEffect(() => {
    if (!ready) return;
    (map.current?.getSource("tracks") as GeoJSONSource | undefined)?.setData(tracks(flights));
    (map.current?.getSource("starts") as GeoJSONSource | undefined)?.setData(starts(flights));
  }, [flights, ready]);

  // Draw the track in focus on top.
  useEffect(() => {
    const instance = map.current;
    if (!ready || !instance) return;
    const only = ["==", ["get", "flight_id"], focus ?? ""] as maplibregl.FilterSpecification;
    instance.setFilter("focus-edge", only);
    instance.setFilter("focus", only);
  }, [focus, ready]);

  // Bring a flight the user selected into view.
  useEffect(() => {
    const instance = map.current;
    if (!ready || !instance || !selected) return;
    const flight = latest.current.flights.find((f) => f.flight_id === selected);
    const box = flight && bounds([flight]);
    // Go to it when it is out of view, or in view but too small to make out.
    if (box && (!instance.getBounds().contains(box.getCenter()) || instance.getZoom() < 12)) {
      instance.fitBounds(box, { padding: 80, maxZoom: 17 });
    }
  }, [selected, ready]);

  const fitAll = () => {
    const box = bounds(flights);
    if (box) map.current?.fitBounds(box, { padding: 60, maxZoom: 17 });
  };
  const useArea = () => {
    const b = map.current?.getBounds();
    if (!b) return;
    const day = (d: Date) =>
      `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
    const narrowed = timeline && !(from === 0 && to === last);
    const days: [string, string] | null = narrowed
      ? [day(timeline.edges[from]), day(new Date(timeline.edges[to + 1].getTime() - 86_400_000))]
      : null;
    props.onUseArea([b.getWest(), b.getSouth(), b.getEast(), b.getNorth()], days);
  };

  return (
    <div className="map-view">
      <div ref={holder} className="map" role="application" aria-label="Map of flight tracks" />
      <div className="map-bar">
        <span>
          {mapped} of {props.flights.length} {props.flights.length === 1 ? "flight" : "flights"} on the map
          {withTrack.length < props.flights.length && (
            <span className="muted"> · {props.flights.length - withTrack.length} without a GPS track</span>
          )}
        </span>
        {offline && <span className="muted">Street map not reachable; showing tracks only.</span>}
        {timeline && <MapTimeline timeline={timeline} from={from} to={to} onChange={(a, b) => setPeriod([a, b])} />}
        <span className="spacer" />
        <button onClick={fitAll} disabled={mapped === 0} title="Zoom to all the tracks shown">Fit all</button>
        <button onClick={useArea} disabled={mapped === 0}
          title="Filter the list to flights that touch the area shown, in the period chosen">
          List flights in this area
        </button>
      </div>
      {mapped === 0 && (
        <div className="map-empty muted">
          {withTrack.length === 0 ? "None of these flights has a GPS track." : "No flight in this period."}
        </div>
      )}
    </div>
  );
}
