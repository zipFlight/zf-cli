// SPDX-License-Identifier: AGPL-3.0-or-later
//! Draws one overlay frame of a made-up flight over a grey picture and saves it as PNG, to
//! look at a layout without making a video: `cargo run -p zf-render --example frame -- out.png`.

use zf_render::{Caption, FlightData, Layout, Options, Renderer, Units};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "overlay.png".into());
    let n = 3000;
    let t: Vec<f64> = (0..n).map(|i| i as f64 * 0.1).collect();
    let turn = |t: f64| t / 300.0 * std::f64::consts::TAU;
    let data = FlightData {
        lat: t.iter().map(|t| 45.0 + 0.002 * turn(*t).sin()).collect(),
        lon: t
            .iter()
            .map(|t| 7.0 + 0.002 * (2.0 * turn(*t)).sin())
            .collect(),
        yaw: t.iter().map(|t| (t * 1.2) % 360.0).collect(),
        alt: t.iter().map(|t| 40.0 + 25.0 * (t / 40.0).sin()).collect(),
        speed: t.iter().map(|t| 9.0 + 3.0 * (t / 13.0).cos()).collect(),
        volts: t.iter().map(|t| 8.3 - t * 0.004).collect(),
        amps: t.iter().map(|t| 3.0 + (t / 7.0).sin()).collect(),
        mah: t.iter().map(|t| t * 0.9).collect(),
        modes: vec![(0.0, "AltHold".into()), (60.0, "Loiter".into())],
        captions: vec![Caption {
            t: 118.0,
            text: "Battery failsafe: returning to launch".into(),
            severity: 2,
        }],
        t,
    };
    let options = Options {
        width: 1920,
        height: 1080,
        units: Units::Metric,
        privacy: false,
    };
    let mut renderer = Renderer::new(&Layout::standard(), data, options).expect("a valid size");
    let overlay = renderer.draw(120.0);
    // Over mid grey, so that the see-through panels can be judged.
    let mut picture = tiny_skia::Pixmap::new(1920, 1080).expect("a valid size");
    for (out, over) in picture
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(overlay.as_chunks::<4>().0)
    {
        let keep = 255 - u32::from(over[3]);
        for c in 0..3 {
            out[c] = (u32::from(over[c]) + 120 * keep / 255) as u8;
        }
        out[3] = 255;
    }
    picture.save_png(&out).expect("the picture can be written");
    println!("wrote {out}");
}
