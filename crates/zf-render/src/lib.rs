// SPDX-License-Identifier: AGPL-3.0-or-later
//! Overlay frame drawing for video export. See docs/LLD.md section 10.
//!
//! Given what a flight logged and a layout, this crate draws the telemetry overlay for any
//! moment as a transparent picture: a small map with the track, read-outs for height, speed
//! and battery, the flight mode, and captions for events. It knows nothing of video files;
//! `zf-media` lays the pictures over a video and `zf-store` supplies the data.
//!
//! The text is set in DejaVu Sans Bold, which is built in (see `assets/DejaVu-LICENSE.txt`).

pub use zf_model as model;

mod frame;
mod layout;
mod text;

pub use frame::{Caption, FlightData, Options, Renderer, Units};
pub use layout::{Anchor, Layout, Widget, WidgetKind};
