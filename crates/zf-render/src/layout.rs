// SPDX-License-Identifier: AGPL-3.0-or-later
//! What an overlay shows and where: a list of widgets, each tied to a corner or the middle of
//! an edge. Widgets at the same place stack away from the edge in the order they are listed.
//! This is the preset format; it reads and writes as JSON.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    /// The track, the part flown so far, and where the craft is and points.
    Map,
    /// Height above the take-off point.
    Altitude,
    Speed,
    /// Volts, and amps and charge used where they were logged.
    Battery,
    /// The flight mode.
    Mode,
    /// Events as they happen: warnings and worse, mode changes, markers.
    Captions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Widget {
    pub kind: WidgetKind,
    pub anchor: Anchor,
    /// Size against the standard one; 1 when left out.
    #[serde(default = "one")]
    pub size: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub widgets: Vec<Widget>,
}

impl Layout {
    /// The layout used when none is given: map bottom left, read-outs bottom right, mode top
    /// left, captions along the bottom.
    pub fn standard() -> Self {
        let widget = |kind, anchor| Widget {
            kind,
            anchor,
            size: 1.0,
        };
        Layout {
            widgets: vec![
                widget(WidgetKind::Map, Anchor::BottomLeft),
                widget(WidgetKind::Battery, Anchor::BottomRight),
                widget(WidgetKind::Speed, Anchor::BottomRight),
                widget(WidgetKind::Altitude, Anchor::BottomRight),
                widget(WidgetKind::Mode, Anchor::TopLeft),
                widget(WidgetKind::Captions, Anchor::BottomCenter),
            ],
        }
    }
}
