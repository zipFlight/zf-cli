// SPDX-License-Identifier: AGPL-3.0-or-later
// All tracks of the listed flights on one map.
//
// The background is optional. Off (the default), or when the tile server cannot be reached,
// the tracks are drawn to scale on a plain surface and nothing leaves the computer. On, a
// street map is loaded from OpenFreeMap; the server then sees which area is being looked at.
import { useEffect, useRef, useState } from "react";
import * as maplibregl from "maplibre-gl";
import type { GeoJSONSource, StyleSpecification } from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";
// The map does its heavy work in a worker that lives in a file of its own. The bundler has to be
// told to ship that file (with what it imports) and say where it ended up.
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url";
import type { FlightRow } from "./api";
import { currentUnits, startText } from "./format";

maplibregl.setWorkerUrl(workerUrl);

const STREET_MAP = "https://tiles.openfreemap.org/styles/liberty";
const ATTRIBUTION =
  '<a href="https://openfreemap.org" target="_blank" rel="noreferrer">OpenFreeMap</a> © ' +
  '<a href="https://www.openmaptiles.org/" target="_blank" rel="noreferrer">OpenMapTiles</a> Data from ' +
  '<a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noreferrer">OpenStreetMap</a>';

function css(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** A map with no background: just a surface in the theme's colour. */
function plainStyle(): StyleSpecification {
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
  /** Called with west, south, east, north when the user asks for the flights in view. */
  onUseArea: (bbox: [number, number, number, number]) => void;
}) {
  const holder = useRef<HTMLDivElement>(null);
  const map = useRef<maplibregl.Map | null>(null);
  const latest = useRef(props);
  latest.current = props;
  const [ready, setReady] = useState(false);
  const [offline, setOffline] = useState(false);
  const { flights, selected, streetMap } = props;
  const mapped = flights.filter((f) => f.track_preview && f.track_preview.length > 1).length;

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
      instance.addControl(new maplibregl.AttributionControl({ compact: true, customAttribution: ATTRIBUTION }));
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
      // A surface-coloured edge keeps crossing tracks apart and legible over a street map.
      instance.addLayer({
        id: "tracks-edge", type: "line", source: "tracks",
        layout: { "line-join": "round", "line-cap": "round" },
        paint: { "line-color": css("--surface"), "line-width": 6, "line-opacity": 0.9 },
      });
      instance.addLayer({
        id: "tracks", type: "line", source: "tracks",
        layout: { "line-join": "round", "line-cap": "round" },
        paint: {
          "line-color": series,
          "line-width": ["case", ["boolean", ["feature-state", "selected"], false], 4.5, 2.5],
          "line-opacity": ["case", ["boolean", ["feature-state", "selected"], false], 1, 0.75],
        },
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
          "circle-opacity": ["interpolate", ["linear"], ["zoom"], 11, 1, 13, 0],
          "circle-stroke-opacity": ["interpolate", ["linear"], ["zoom"], 11, 1, 13, 0],
        },
      });
      loaded = true;
      window.clearTimeout(giveUp);
      setReady(true);
    };
    instance.on("style.load", addTracks);

    const tip = new maplibregl.Popup({ closeButton: false, closeOnClick: false, offset: 10, className: "track-tip" });
    for (const layer of ["tracks-hit", "starts"]) {
      instance.on("mousemove", layer, (e) => {
        const p = e.features?.[0]?.properties;
        if (!p) return;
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

  // Mark the selected flight and bring it into view.
  const marked = useRef<string | null>(null);
  useEffect(() => {
    const instance = map.current;
    if (!ready || !instance) return;
    if (marked.current) instance.setFeatureState({ source: "tracks", id: marked.current }, { selected: false });
    marked.current = selected;
    if (!selected) return;
    instance.setFeatureState({ source: "tracks", id: selected }, { selected: true });
    const flight = flights.find((f) => f.flight_id === selected);
    const box = flight && bounds([flight]);
    // Go to it when it is out of view, or in view but too small to make out.
    if (box && (!instance.getBounds().contains(box.getCenter()) || instance.getZoom() < 12)) {
      instance.fitBounds(box, { padding: 80, maxZoom: 17 });
    }
  }, [selected, ready, flights]);

  const fitAll = () => {
    const box = bounds(flights);
    if (box) map.current?.fitBounds(box, { padding: 60, maxZoom: 17 });
  };
  const useArea = () => {
    const b = map.current?.getBounds();
    if (b) props.onUseArea([b.getWest(), b.getSouth(), b.getEast(), b.getNorth()]);
  };

  return (
    <div className="map-view">
      <div ref={holder} className="map" role="application" aria-label="Map of flight tracks" />
      <div className="map-bar">
        <span>
          {mapped} of {flights.length} {flights.length === 1 ? "flight" : "flights"} on the map
          {mapped < flights.length && <span className="muted"> · the others have no GPS track</span>}
        </span>
        {offline && <span className="muted">Street map not reachable; showing tracks only.</span>}
        <span className="spacer" />
        <button onClick={fitAll} disabled={mapped === 0}>Show all</button>
        <button onClick={useArea} disabled={mapped === 0} title="Filter the list to flights that touch the area shown">
          List flights in this area
        </button>
      </div>
      {mapped === 0 && <div className="map-empty muted">None of these flights has a GPS track.</div>}
    </div>
  );
}
