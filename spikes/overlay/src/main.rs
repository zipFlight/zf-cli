// SPDX-License-Identifier: AGPL-3.0-or-later
//! M0 spike 5: draw the MVP telemetry overlay with tiny-skia and pipe it to ffmpeg.
//!
//! Usage: spike-overlay <font.ttf> <frames> [source.mp4 out.mp4]
//! Without a source video it only measures drawing speed.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke,
    Transform,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: f32 = 30.0;
const MAP: f32 = 300.0; // mini-map size in pixels
const MARGIN: f32 = 32.0;

struct Text {
    font: fontdue::Font,
}

impl Text {
    /// Draws text by alpha-blending rasterised glyphs into the premultiplied RGBA pixmap.
    fn draw(&self, pm: &mut Pixmap, text: &str, x: f32, y: f32, px: f32, rgb: [u8; 3]) {
        let width = pm.width() as i32;
        let height = pm.height() as i32;
        let data = pm.data_mut();
        let mut pen = x;
        for ch in text.chars() {
            let (m, bitmap) = self.font.rasterize(ch, px);
            let gx = pen as i32 + m.xmin;
            let gy = y as i32 - m.height as i32 - m.ymin;
            for row in 0..m.height as i32 {
                let py = gy + row;
                if py < 0 || py >= height {
                    continue;
                }
                for col in 0..m.width as i32 {
                    let pxl = gx + col;
                    if pxl < 0 || pxl >= width {
                        continue;
                    }
                    let a = bitmap[(row * m.width as i32 + col) as usize] as u32;
                    if a == 0 {
                        continue;
                    }
                    let i = ((py * width + pxl) * 4) as usize;
                    let inv = 255 - a;
                    for c in 0..3 {
                        data[i + c] = ((rgb[c] as u32 * a + data[i + c] as u32 * inv) / 255) as u8;
                    }
                    data[i + 3] = (a + data[i + 3] as u32 * inv / 255) as u8;
                }
            }
            pen += m.advance_width;
        }
    }
}

fn paint(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(r, g, b, a);
    p.anti_alias = true;
    p
}

/// Position on the synthetic track (a figure of eight) at parameter `u` in 0..1.
fn track_point(u: f32) -> (f32, f32) {
    let t = u * std::f32::consts::TAU;
    let x = MARGIN + MAP / 2.0 + (MAP * 0.4) * t.sin();
    let y = H as f32 - MARGIN - MAP / 2.0 + (MAP * 0.4) * (2.0 * t).sin() / 2.0;
    (x, y)
}

/// Parts that never change: panel backgrounds and the full track line.
fn static_layer() -> Pixmap {
    let mut pm = Pixmap::new(W, H).unwrap();
    let panel = paint(10, 14, 20, 150);
    let map_rect = Rect::from_xywh(MARGIN, H as f32 - MARGIN - MAP, MAP, MAP).unwrap();
    pm.fill_rect(map_rect, &panel, Transform::identity(), None);
    let gauge_rect = Rect::from_xywh(
        W as f32 - MARGIN - 420.0,
        H as f32 - MARGIN - 190.0,
        420.0,
        190.0,
    )
    .unwrap();
    pm.fill_rect(gauge_rect, &panel, Transform::identity(), None);
    let mut pb = PathBuilder::new();
    for i in 0..=2000 {
        let (x, y) = track_point(i as f32 / 2000.0);
        if i == 0 {
            pb.move_to(x, y)
        } else {
            pb.line_to(x, y)
        }
    }
    let stroke = Stroke {
        width: 3.0,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    pm.stroke_path(
        &pb.finish().unwrap(),
        &paint(120, 200, 255, 230),
        &stroke,
        Transform::identity(),
        None,
    );
    pm
}

fn draw_frame(pm: &mut Pixmap, layer: Option<&Pixmap>, text: &Text, frame: u32, total: u32) {
    pm.fill(Color::TRANSPARENT);
    match layer {
        Some(l) => pm.draw_pixmap(
            0,
            0,
            l.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        ),
        None => {
            let l = static_layer();
            pm.draw_pixmap(
                0,
                0,
                l.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }
    let t = frame as f32 / FPS;
    let u = frame as f32 / total as f32;

    // mini-map: flown part of the track, position and heading
    let mut pb = PathBuilder::new();
    let steps = (u * 2000.0) as u32;
    for i in 0..=steps {
        let (x, y) = track_point(i as f32 / 2000.0);
        if i == 0 {
            pb.move_to(x, y)
        } else {
            pb.line_to(x, y)
        }
    }
    if steps > 0 {
        let stroke = Stroke {
            width: 4.0,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(
            &pb.finish().unwrap(),
            &paint(255, 190, 60, 255),
            &stroke,
            Transform::identity(),
            None,
        );
    }
    let (x, y) = track_point(u);
    let (x2, y2) = track_point(u + 0.002);
    let heading = (y2 - y).atan2(x2 - x);
    let mut tri = PathBuilder::new();
    tri.move_to(14.0, 0.0);
    tri.line_to(-9.0, 8.0);
    tri.line_to(-9.0, -8.0);
    tri.close();
    let tf = Transform::from_rotate(heading.to_degrees()).post_translate(x, y);
    pm.fill_path(
        &tri.finish().unwrap(),
        &paint(255, 255, 255, 255),
        FillRule::Winding,
        tf,
        None,
    );

    // gauges
    let alt = 30.0 + 12.0 * (t / 7.0).sin();
    let speed = 8.4 + 3.0 * (t / 3.0).cos();
    let volt = 8.3 - 0.004 * t;
    let amps = 9.0 + 2.0 * (t / 2.0).sin();
    let gx = W as f32 - MARGIN - 400.0;
    let gy = H as f32 - MARGIN - 190.0;
    let white = [255, 255, 255];
    let dim = [170, 185, 200];
    text.draw(pm, "ALT", gx, gy + 40.0, 22.0, dim);
    text.draw(
        pm,
        &format!("{alt:5.1} m"),
        gx + 70.0,
        gy + 44.0,
        40.0,
        white,
    );
    text.draw(pm, "SPD", gx, gy + 92.0, 22.0, dim);
    text.draw(
        pm,
        &format!("{speed:5.1} m/s"),
        gx + 70.0,
        gy + 96.0,
        40.0,
        white,
    );
    text.draw(pm, "BAT", gx, gy + 144.0, 22.0, dim);
    text.draw(
        pm,
        &format!("{volt:4.2} V  {amps:4.1} A"),
        gx + 70.0,
        gy + 148.0,
        34.0,
        white,
    );
    let frac = ((volt - 6.4) / (8.4 - 6.4)).clamp(0.0, 1.0);
    let bar = Rect::from_xywh(gx, gy + 162.0, 380.0 * frac, 10.0).unwrap();
    pm.fill_rect(bar, &paint(90, 220, 120, 255), Transform::identity(), None);

    // flight mode and caption
    text.draw(pm, "LOITER", MARGIN, MARGIN + 34.0, 34.0, white);
    if (frame / 90) % 3 == 1 {
        text.draw(
            pm,
            "Battery failsafe",
            W as f32 / 2.0 - 150.0,
            H as f32 - 60.0,
            38.0,
            [255, 210, 80],
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let font = fontdue::Font::from_bytes(
        std::fs::read(&args[1]).unwrap(),
        fontdue::FontSettings::default(),
    )
    .unwrap();
    let text = Text { font };
    let frames: u32 = args[2].parse().unwrap();
    let mut pm = Pixmap::new(W, H).unwrap();

    // 1. drawing only, static parts redrawn every frame
    let t = Instant::now();
    for f in 0..frames.min(120) {
        draw_frame(&mut pm, None, &text, f, frames);
    }
    println!(
        "draw (no cache):     {:.1} fps",
        frames.min(120) as f64 / t.elapsed().as_secs_f64()
    );

    // 2. drawing only, static layer cached
    let layer = static_layer();
    let t = Instant::now();
    for f in 0..frames {
        draw_frame(&mut pm, Some(&layer), &text, f, frames);
    }
    println!(
        "draw (cached layer): {:.1} fps",
        frames as f64 / t.elapsed().as_secs_f64()
    );
    pm.save_png("overlay_frame.png").unwrap();

    // 3. full pipeline: pipe frames to ffmpeg, composite on the source video, encode
    if args.len() >= 5 {
        for (label, preset) in [("x264 veryfast", "veryfast"), ("x264 medium", "medium")] {
            let mut child = Command::new("ffmpeg")
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgba",
                ])
                .args([
                    "-s",
                    &format!("{W}x{H}"),
                    "-r",
                    "30",
                    "-i",
                    "pipe:0",
                    "-i",
                    &args[3],
                ])
                .args([
                    "-filter_complex",
                    "[1:v][0:v]overlay=alpha=premultiplied:shortest=1",
                ])
                .args([
                    "-c:v", "libx264", "-preset", preset, "-crf", "23", "-pix_fmt", "yuv420p",
                    &args[4],
                ])
                .stdin(Stdio::piped())
                .spawn()
                .expect("ffmpeg");
            let mut stdin = child.stdin.take().unwrap();
            let t = Instant::now();
            for f in 0..frames {
                draw_frame(&mut pm, Some(&layer), &text, f, frames);
                stdin.write_all(pm.data()).unwrap();
            }
            drop(stdin);
            child.wait().unwrap();
            let fps = frames as f64 / t.elapsed().as_secs_f64();
            println!(
                "export ({label}): {fps:.1} fps = {:.2}x real time",
                fps / 30.0
            );
        }
    }
}
