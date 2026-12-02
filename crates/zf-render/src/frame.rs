// SPDX-License-Identifier: AGPL-3.0-or-later
//! Drawing the overlay for a moment of a flight.

use serde::{Deserialize, Serialize};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

use crate::layout::{Anchor, Layout, WidgetKind};
use crate::text::Text;

/// The units read-outs are shown in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    /// Metres, metres a second.
    #[default]
    Metric,
    /// Metres, kilometres an hour.
    MetricKmh,
    /// Feet, miles an hour.
    Imperial,
}

/// Something to tell the viewer at a moment of the flight.
#[derive(Debug, Clone, PartialEq)]
pub struct Caption {
    pub t: f64,
    pub text: String,
    /// 0 for information, 1 and up for warnings and worse.
    pub severity: i8,
}

/// What a flight logged, as the overlay needs it. All columns are as long as `t`; a value
/// that was not logged is not a number.
#[derive(Debug, Clone, Default)]
pub struct FlightData {
    /// Seconds from the start of the flight, rising.
    pub t: Vec<f64>,
    pub lat: Vec<f64>,
    pub lon: Vec<f64>,
    /// Degrees from north.
    pub yaw: Vec<f64>,
    /// Metres above the take-off point.
    pub alt: Vec<f64>,
    /// Metres a second over ground.
    pub speed: Vec<f64>,
    pub volts: Vec<f64>,
    pub amps: Vec<f64>,
    pub mah: Vec<f64>,
    /// Flight modes with the time each begins, in time order.
    pub modes: Vec<(f64, String)>,
    /// In time order.
    pub captions: Vec<Caption>,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub width: u32,
    pub height: u32,
    pub units: Units,
    /// Leaves out what would tell where the flight took place: the take-off point is not
    /// marked. (The map never shows streets or coordinates, only the shape of the track.)
    pub privacy: bool,
}

/// How long a caption stays.
const CAPTION_S: f64 = 4.0;
/// The map's track is thinned to about this many points; more cannot be told apart at its size.
const TRACK_POINTS: usize = 600;

const PANEL: [u8; 4] = [10, 14, 20, 160];
const INK: [u8; 4] = [255, 255, 255, 255];
const LABEL: [u8; 4] = [190, 198, 210, 255];
const TRACK: [u8; 4] = [255, 255, 255, 90];
const FLOWN: [u8; 4] = [51, 140, 237, 255];
const WARNING: [u8; 4] = [251, 179, 21, 255];

#[derive(Debug, Clone, Copy)]
struct Place {
    kind: WidgetKind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    /// Pixels per unit of the standard 1080-line design, times the widget's own size.
    s: f32,
}

/// Draws overlay pictures for one flight at one size. Made once per export.
pub struct Renderer {
    data: FlightData,
    options: Options,
    places: Vec<Place>,
    /// Panels and the whole track: what is the same in every frame.
    fixed: Pixmap,
    frame: Pixmap,
    text: Text,
    /// The thinned track in picture coordinates, with the time of each point.
    track: Vec<(f64, f32, f32)>,
}

fn paint(rgba: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
    p.anti_alias = true;
    p
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn any(column: &[f64]) -> bool {
    column.iter().any(|v| v.is_finite())
}

impl FlightData {
    /// Index of the last sample not after `t`.
    fn index(&self, t: f64) -> usize {
        self.t.partition_point(|x| *x <= t).saturating_sub(1)
    }

    /// The value of a column at `t`, between samples on a straight line. Not a number
    /// outside what was logged by more than a few seconds.
    fn at(&self, column: &[f64], t: f64) -> f64 {
        if self.t.is_empty() || column.len() != self.t.len() {
            return f64::NAN;
        }
        let i = self.index(t);
        let j = (i + 1).min(self.t.len() - 1);
        if t < self.t[0] - 2.0 || t > self.t[self.t.len() - 1] + 2.0 {
            return f64::NAN;
        }
        let (a, b) = (column[i], column[j]);
        let span = self.t[j] - self.t[i];
        match (a.is_finite(), b.is_finite()) {
            (true, true) if span > 0.0 && span < 5.0 => {
                a + (b - a) * ((t - self.t[i]) / span).clamp(0.0, 1.0)
            }
            (true, _) => a,
            (false, true) => b,
            _ => f64::NAN,
        }
    }

    /// Heading at `t`, turning the short way between samples.
    fn heading(&self, t: f64) -> f64 {
        if self.t.is_empty() || self.yaw.len() != self.t.len() {
            return f64::NAN;
        }
        let i = self.index(t);
        let j = (i + 1).min(self.t.len() - 1);
        let (a, b) = (self.yaw[i], self.yaw[j]);
        let span = self.t[j] - self.t[i];
        if a.is_finite() && b.is_finite() && span > 0.0 && span < 5.0 {
            let turn = ((b - a) % 360.0 + 540.0) % 360.0 - 180.0;
            a + turn * ((t - self.t[i]) / span).clamp(0.0, 1.0)
        } else {
            a
        }
    }

    fn mode(&self, t: f64) -> Option<&str> {
        let n = self.modes.partition_point(|(start, _)| *start <= t);
        n.checked_sub(1).map(|i| self.modes[i].1.as_str())
    }

    fn caption(&self, t: f64) -> Option<&Caption> {
        let n = self.captions.partition_point(|c| c.t <= t);
        n.checked_sub(1)
            .map(|i| &self.captions[i])
            .filter(|c| t - c.t < CAPTION_S)
    }
}

impl Renderer {
    /// Fails when the size is not one a picture can have.
    pub fn new(layout: &Layout, data: FlightData, options: Options) -> Result<Self, String> {
        let (fixed, frame) = Pixmap::new(options.width, options.height)
            .zip(Pixmap::new(options.width, options.height))
            .ok_or_else(|| {
                format!(
                    "{} by {} is not a picture size",
                    options.width, options.height
                )
            })?;
        let has_track = data
            .lat
            .iter()
            .zip(&data.lon)
            .filter(|(a, b)| a.is_finite() && b.is_finite())
            .count()
            > 1;
        let base = options.height as f32 / 1080.0;
        let (width, height) = (options.width as f32, options.height as f32);
        let margin = 32.0 * base;
        let gap = 12.0 * base;
        // How far the stack at each anchor has grown from its edge.
        let mut used = [0.0f32; 6];
        let mut places = Vec::new();
        for widget in &layout.widgets {
            let s = base * widget.size.clamp(0.3, 3.0);
            let (w, h) = match widget.kind {
                WidgetKind::Map if has_track => (300.0 * s, 300.0 * s),
                WidgetKind::Altitude if any(&data.alt) => (240.0 * s, 92.0 * s),
                WidgetKind::Speed if any(&data.speed) => (240.0 * s, 92.0 * s),
                WidgetKind::Battery if any(&data.volts) => {
                    let second = any(&data.amps) || any(&data.mah);
                    (240.0 * s, if second { 124.0 } else { 92.0 } * s)
                }
                WidgetKind::Mode if !data.modes.is_empty() => (240.0 * s, 62.0 * s),
                WidgetKind::Captions if !data.captions.is_empty() => {
                    ((width - 2.0 * margin).min(1100.0 * s), 62.0 * s)
                }
                // Nothing logged for it: the widget is left out and takes no room.
                _ => continue,
            };
            let slot = widget.anchor as usize;
            let x = match widget.anchor {
                Anchor::TopLeft | Anchor::BottomLeft => margin,
                Anchor::TopCenter | Anchor::BottomCenter => (width - w) / 2.0,
                Anchor::TopRight | Anchor::BottomRight => width - margin - w,
            };
            let y = match widget.anchor {
                Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => margin + used[slot],
                _ => height - margin - used[slot] - h,
            };
            used[slot] += h + gap;
            places.push(Place {
                kind: widget.kind,
                x,
                y,
                w,
                h,
                s,
            });
        }
        let mut renderer = Renderer {
            data,
            options,
            places,
            fixed,
            frame,
            text: Text::new(),
            track: Vec::new(),
        };
        renderer.draw_fixed();
        Ok(renderer)
    }

    /// Puts the track into the map's rectangle, north up, to scale in both directions.
    fn project_track(&mut self, map: Place) {
        let d = &self.data;
        let points: Vec<(f64, f64, f64)> = (0..d.t.len())
            .filter(|i| d.lat[*i].is_finite() && d.lon[*i].is_finite())
            .map(|i| (d.t[i], d.lon[i], d.lat[i]))
            .collect();
        let step = points.len().div_ceil(TRACK_POINTS).max(1);
        let thin: Vec<(f64, f64, f64)> = points
            .iter()
            .enumerate()
            .filter(|(i, _)| i % step == 0 || *i == points.len() - 1)
            .map(|(_, p)| *p)
            .collect();
        let mid_lat = thin.iter().map(|p| p.2).sum::<f64>() / thin.len() as f64;
        let squeeze = mid_lat.to_radians().cos().max(0.01);
        let xy: Vec<(f64, f64)> = thin.iter().map(|p| (p.1 * squeeze, -p.2)).collect();
        let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for (x, y) in &xy {
            (x0, x1) = (x0.min(*x), x1.max(*x));
            (y0, y1) = (y0.min(*y), y1.max(*y));
        }
        let pad = 26.0 * map.s;
        let room = f64::from(map.w - 2.0 * pad);
        let scale = room / (x1 - x0).max(y1 - y0).max(1e-9);
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (mx, my) = (
            f64::from(map.x + map.w / 2.0),
            f64::from(map.y + map.h / 2.0),
        );
        self.track = thin
            .iter()
            .zip(&xy)
            .map(|(p, (x, y))| {
                (
                    p.0,
                    (mx + (x - cx) * scale) as f32,
                    (my + (y - cy) * scale) as f32,
                )
            })
            .collect();
    }

    fn draw_fixed(&mut self) {
        let places = self.places.clone();
        for place in &places {
            if place.kind == WidgetKind::Captions {
                continue; // drawn only while there is something to say
            }
            if let Some(panel) = rounded(place.x, place.y, place.w, place.h, 10.0 * place.s) {
                self.fixed.fill_path(
                    &panel,
                    &paint(PANEL),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            let label = match place.kind {
                WidgetKind::Altitude => "HEIGHT",
                WidgetKind::Speed => "SPEED",
                WidgetKind::Battery => "BATTERY",
                _ => "",
            };
            if !label.is_empty() {
                let (x, y) = (place.x + 16.0 * place.s, place.y + 30.0 * place.s);
                self.text
                    .draw(&mut self.fixed, label, x, y, 18.0 * place.s, LABEL);
            }
            if place.kind == WidgetKind::Map {
                self.project_track(*place);
                let mut pb = PathBuilder::new();
                for (i, (_, x, y)) in self.track.iter().enumerate() {
                    if i == 0 {
                        pb.move_to(*x, *y);
                    } else {
                        pb.line_to(*x, *y);
                    }
                }
                if let Some(path) = pb.finish() {
                    self.fixed.stroke_path(
                        &path,
                        &paint(TRACK),
                        &stroke(2.5 * place.s),
                        Transform::identity(),
                        None,
                    );
                }
                if let (false, Some((_, x, y))) = (self.options.privacy, self.track.first()) {
                    // Where the flight began.
                    if let Some(ring) = PathBuilder::from_circle(*x, *y, 6.0 * place.s) {
                        self.fixed.stroke_path(
                            &ring,
                            &paint(INK),
                            &stroke(2.0 * place.s),
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
        }
    }

    fn value_text(&self, kind: WidgetKind, t: f64) -> (String, String) {
        let d = &self.data;
        let shown = |v: f64, digits: usize, unit: &str| {
            if v.is_finite() {
                format!("{v:.digits$} {unit}")
            } else {
                "–".to_string()
            }
        };
        match kind {
            WidgetKind::Altitude => {
                let m = d.at(&d.alt, t);
                let text = match self.options.units {
                    Units::Imperial => shown(m * 3.28084, 0, "ft"),
                    _ => shown(m, if m.abs() < 10.0 { 1 } else { 0 }, "m"),
                };
                (text, String::new())
            }
            WidgetKind::Speed => {
                let v = d.at(&d.speed, t);
                let text = match self.options.units {
                    Units::Metric => shown(v, 1, "m/s"),
                    Units::MetricKmh => shown(v * 3.6, 0, "km/h"),
                    Units::Imperial => shown(v * 2.236_94, 0, "mph"),
                };
                (text, String::new())
            }
            WidgetKind::Battery => {
                let mut second = Vec::new();
                let (amps, mah) = (d.at(&d.amps, t), d.at(&d.mah, t));
                if amps.is_finite() {
                    second.push(format!("{amps:.1} A"));
                }
                if mah.is_finite() {
                    second.push(format!("{mah:.0} mAh"));
                }
                (shown(d.at(&d.volts, t), 2, "V"), second.join("  ·  "))
            }
            _ => (String::new(), String::new()),
        }
    }

    /// Draws the overlay for flight time `t` (seconds from the start of the flight) and
    /// returns it as premultiplied RGBA, row by row.
    pub fn draw(&mut self, t: f64) -> &[u8] {
        self.frame.data_mut().copy_from_slice(self.fixed.data());
        let places = self.places.clone();
        for place in &places {
            let s = place.s;
            match place.kind {
                WidgetKind::Map => self.draw_map(*place, t),
                WidgetKind::Altitude | WidgetKind::Speed | WidgetKind::Battery => {
                    let (value, second) = self.value_text(place.kind, t);
                    let x = place.x + 16.0 * s;
                    self.text.draw(
                        &mut self.frame,
                        &value,
                        x,
                        place.y + 74.0 * s,
                        40.0 * s,
                        INK,
                    );
                    if !second.is_empty() {
                        let y = place.y + 106.0 * s;
                        self.text
                            .draw(&mut self.frame, &second, x, y, 20.0 * s, LABEL);
                    }
                }
                WidgetKind::Mode => {
                    if let Some(mode) = self.data.mode(t).map(str::to_string) {
                        let (x, y) = (place.x + 16.0 * s, place.y + 42.0 * s);
                        self.text.draw(&mut self.frame, &mode, x, y, 30.0 * s, INK);
                    }
                }
                WidgetKind::Captions => {
                    let Some(caption) = self.data.caption(t).cloned() else {
                        continue;
                    };
                    let px = 30.0 * s;
                    // Too long for the frame: cut, with a mark that it was.
                    let mut shown = caption.text.clone();
                    while self.text.width(&shown, px) > place.w - 48.0 * s
                        && shown.chars().count() > 4
                    {
                        shown = shown
                            .chars()
                            .take(shown.chars().count() - 2)
                            .collect::<String>()
                            + "…";
                    }
                    let w = self.text.width(&shown, px) + 48.0 * s;
                    let x = place.x + (place.w - w) / 2.0;
                    if let Some(panel) = rounded(x, place.y, w, place.h, 10.0 * s) {
                        let fill = [PANEL[0], PANEL[1], PANEL[2], 200];
                        self.frame.fill_path(
                            &panel,
                            &paint(fill),
                            FillRule::Winding,
                            Transform::identity(),
                            None,
                        );
                    }
                    if caption.severity > 0
                        && let Some(bar) =
                            Rect::from_xywh(x, place.y + 10.0 * s, 6.0 * s, place.h - 20.0 * s)
                    {
                        self.frame
                            .fill_rect(bar, &paint(WARNING), Transform::identity(), None);
                    }
                    let (tx, ty) = (x + 24.0 * s, place.y + 42.0 * s);
                    self.text.draw(&mut self.frame, &shown, tx, ty, px, INK);
                }
            }
        }
        self.frame.data()
    }

    fn draw_map(&mut self, place: Place, t: f64) {
        let s = place.s;
        // The part flown so far, up to the exact place between two track points.
        let n = self.track.partition_point(|p| p.0 <= t);
        let lon = self.data.at(&self.data.lon, t);
        let lat = self.data.at(&self.data.lat, t);
        let here = match (n.checked_sub(1), self.track.get(n)) {
            (Some(i), Some(next)) => {
                let last = self.track[i];
                let part = if next.0 > last.0 && lon.is_finite() && lat.is_finite() {
                    ((t - last.0) / (next.0 - last.0)).clamp(0.0, 1.0) as f32
                } else {
                    0.0
                };
                Some((
                    last.1 + (next.1 - last.1) * part,
                    last.2 + (next.2 - last.2) * part,
                ))
            }
            (Some(i), None) => Some((self.track[i].1, self.track[i].2)),
            (None, _) => self.track.first().map(|p| (p.1, p.2)),
        };
        let Some((x, y)) = here else {
            return;
        };
        let mut pb = PathBuilder::new();
        for (i, (_, px, py)) in self.track[..n].iter().enumerate() {
            if i == 0 {
                pb.move_to(*px, *py);
            } else {
                pb.line_to(*px, *py);
            }
        }
        if n > 0 {
            pb.line_to(x, y);
        }
        if let Some(path) = pb.finish() {
            self.frame.stroke_path(
                &path,
                &paint(FLOWN),
                &stroke(4.0 * s),
                Transform::identity(),
                None,
            );
        }
        // The craft: an arrow that points where its nose points, or a dot when that is unknown.
        let heading = self.data.heading(t);
        let shape = if heading.is_finite() {
            let mut pb = PathBuilder::new();
            pb.move_to(0.0, -13.0);
            pb.line_to(9.0, 10.0);
            pb.line_to(0.0, 5.0);
            pb.line_to(-9.0, 10.0);
            pb.close();
            pb.finish()
        } else {
            PathBuilder::from_circle(0.0, 0.0, 7.0)
        };
        if let Some(shape) = shape {
            let turn = if heading.is_finite() {
                heading as f32
            } else {
                0.0
            };
            let place_it = Transform::from_rotate(turn)
                .post_scale(s * 1.15, s * 1.15)
                .post_translate(x, y);
            self.frame
                .fill_path(&shape, &paint(INK), FillRule::Winding, place_it, None);
            self.frame.stroke_path(
                &shape,
                &paint([10, 14, 20, 255]),
                &stroke(1.6),
                place_it,
                None,
            );
        }
    }

    pub fn width(&self) -> u32 {
        self.options.width
    }

    pub fn height(&self) -> u32 {
        self.options.height
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two minutes around a square, climbing, with the battery running down.
    fn flight() -> FlightData {
        let n = 1200;
        let t: Vec<f64> = (0..n).map(|i| i as f64 * 0.1).collect();
        let side = |i: usize| (i * 4 / n, (i * 4 % n) as f64 / n as f64);
        let corner = [
            (0.0, 0.0),
            (0.0, 0.001),
            (0.001, 0.001),
            (0.001, 0.0),
            (0.0, 0.0),
        ];
        let place = |i: usize| {
            let (k, part) = side(i);
            let (a, b) = (corner[k], corner[k + 1]);
            (
                45.0 + a.0 + (b.0 - a.0) * part,
                7.0 + a.1 + (b.1 - a.1) * part,
            )
        };
        FlightData {
            lat: (0..n).map(|i| place(i).0).collect(),
            lon: (0..n).map(|i| place(i).1).collect(),
            yaw: (0..n)
                .map(|i| [90.0, 0.0, 270.0, 180.0][side(i).0])
                .collect(),
            alt: t.iter().map(|t| t * 0.5).collect(),
            speed: vec![6.0; n],
            volts: t.iter().map(|t| 8.4 - t * 0.01).collect(),
            amps: vec![f64::NAN; n],
            mah: t.iter().map(|t| t * 10.0).collect(),
            modes: vec![(0.0, "Stabilize".into()), (30.0, "Loiter".into())],
            captions: vec![
                Caption {
                    t: 30.0,
                    text: "Mode: Loiter".into(),
                    severity: 0,
                },
                Caption {
                    t: 100.0,
                    text: "Battery low".into(),
                    severity: 2,
                },
            ],
            t,
        }
    }

    fn options(privacy: bool) -> Options {
        Options {
            width: 1280,
            height: 720,
            units: Units::Metric,
            privacy,
        }
    }

    /// How much of a region is drawn on at all, and how much in the colour of the flown track.
    fn ink(
        frame: &[u8],
        width: u32,
        x: std::ops::Range<u32>,
        y: std::ops::Range<u32>,
    ) -> (usize, usize) {
        let (mut any, mut blue) = (0, 0);
        for py in y {
            for px in x.clone() {
                let i = ((py * width + px) * 4) as usize;
                let p = &frame[i..i + 4];
                any += usize::from(p[3] > 0);
                blue += usize::from(p[3] == 255 && p[2] > 200 && p[0] < 90);
            }
        }
        (any, blue)
    }

    #[test]
    fn samples_between_and_beyond_what_was_logged() {
        let d = flight();
        assert!((d.at(&d.alt, 10.05) - 5.025).abs() < 1e-9);
        assert!(d.at(&d.alt, -10.0).is_nan() && d.at(&d.alt, 500.0).is_nan());
        assert!(d.at(&d.amps, 10.0).is_nan());
        assert_eq!(
            (d.mode(10.0), d.mode(31.0), d.mode(-1.0)),
            (Some("Stabilize"), Some("Loiter"), None)
        );
        assert_eq!(
            d.caption(31.0).map(|c| c.text.as_str()),
            Some("Mode: Loiter")
        );
        assert!(d.caption(29.9).is_none() && d.caption(34.1).is_none());
        // Through north the short way: from 350 to 10 degrees is 20, not 340.
        let mut turn = flight();
        turn.yaw = vec![350.0; turn.t.len()];
        turn.yaw[1] = 10.0;
        assert!((turn.heading(0.05) - 360.0).abs() < 1e-9);
    }

    #[test]
    fn draws_what_was_logged_where_the_layout_says() {
        let mut renderer = Renderer::new(&Layout::standard(), flight(), options(false)).unwrap();
        let (w, h) = (renderer.width(), renderer.height());
        let early = renderer.draw(1.0).to_vec();
        assert_eq!(early.len(), (w * h * 4) as usize);
        // Map bottom left, read-outs bottom right, mode top left; the middle stays clear.
        assert!(ink(&early, w, 20..220, 500..700).0 > 20_000);
        assert!(ink(&early, w, 1100..1260, 560..700).0 > 10_000);
        assert!(ink(&early, w, 30..180, 25..60).0 > 2_000);
        assert_eq!(ink(&early, w, 400..900, 100..500).0, 0);
        // No caption yet; one at 31 s, with nothing left of it at 40 s.
        let caption = |frame: &[u8]| ink(frame, w, 500..780, 650..700).0;
        assert_eq!(caption(&early), 0);
        let at_mode_change = renderer.draw(31.0).to_vec();
        assert!(caption(&at_mode_change) > 5_000);
        let later = renderer.draw(40.0).to_vec();
        assert_eq!(caption(&later), 0);
        // The flown part of the track grows.
        let flown = |frame: &[u8]| ink(frame, w, 20..220, 500..700).1;
        let end = renderer.draw(119.0).to_vec();
        assert!(flown(&early) < flown(&at_mode_change) && flown(&at_mode_change) < flown(&end));
        // Read-outs change with the values.
        assert_ne!(early[..], at_mode_change[..]);
    }

    #[test]
    fn leaves_out_what_was_not_logged_and_what_privacy_hides() {
        let mut bare = flight();
        bare.lat = vec![f64::NAN; bare.t.len()];
        bare.speed = vec![f64::NAN; bare.t.len()];
        let mut renderer = Renderer::new(&Layout::standard(), bare, options(false)).unwrap();
        let w = renderer.width();
        let frame = renderer.draw(10.0).to_vec();
        // No map; and with no speed the height read-out sits right above the battery.
        assert_eq!(ink(&frame, w, 20..220, 500..700).0, 0);
        assert_eq!(ink(&frame, w, 1100..1260, 440..470).0, 0);

        // With privacy the take-off point is not marked; nothing else changes.
        let mut open = Renderer::new(&Layout::standard(), flight(), options(false)).unwrap();
        let mut private = Renderer::new(&Layout::standard(), flight(), options(true)).unwrap();
        let (a, b) = (open.draw(60.0).to_vec(), private.draw(60.0).to_vec());
        let differing = a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count();
        assert!(differing > 20 && differing < 400, "{differing}");
        assert!(
            Renderer::new(
                &Layout::standard(),
                flight(),
                Options {
                    width: 0,
                    ..options(false)
                }
            )
            .is_err()
        );
    }
}
