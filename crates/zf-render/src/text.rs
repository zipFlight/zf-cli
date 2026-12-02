// SPDX-License-Identifier: AGPL-3.0-or-later
//! Text on a picture: glyphs from the built-in font, blended into premultiplied RGBA.

use std::collections::HashMap;

use tiny_skia::Pixmap;

static FONT: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");

pub struct Text {
    font: fontdue::Font,
    /// Glyph pictures by character and size in tenths of a pixel: the same few are drawn in
    /// every frame.
    glyphs: HashMap<(char, u32), (fontdue::Metrics, Vec<u8>)>,
}

impl Text {
    pub fn new() -> Self {
        let font = fontdue::Font::from_bytes(FONT, fontdue::FontSettings::default())
            .expect("the built-in font is a valid font");
        Text {
            font,
            glyphs: HashMap::new(),
        }
    }

    /// How wide `text` is at `px`.
    pub fn width(&self, text: &str, px: f32) -> f32 {
        text.chars()
            .map(|ch| self.font.metrics(ch, px).advance_width)
            .sum()
    }

    /// Draws `text` with its left end at `x` and its baseline at `y`.
    pub fn draw(&mut self, pm: &mut Pixmap, text: &str, x: f32, y: f32, px: f32, rgba: [u8; 4]) {
        let (width, height) = (pm.width() as i32, pm.height() as i32);
        let data = pm.data_mut();
        let mut pen = x;
        for ch in text.chars() {
            let key = (ch, (px * 10.0).round() as u32);
            let font = &self.font;
            let (m, bitmap) = self
                .glyphs
                .entry(key)
                .or_insert_with(|| font.rasterize(ch, px));
            let gx = pen.round() as i32 + m.xmin;
            let gy = y.round() as i32 - m.height as i32 - m.ymin;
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
                    let cover = u32::from(bitmap[(row * m.width as i32 + col) as usize]);
                    let a = cover * u32::from(rgba[3]) / 255;
                    if a == 0 {
                        continue;
                    }
                    let i = ((py * width + pxl) * 4) as usize;
                    let inv = 255 - a;
                    for c in 0..3 {
                        data[i + c] =
                            ((u32::from(rgba[c]) * a + u32::from(data[i + c]) * inv) / 255) as u8;
                    }
                    data[i + 3] = (a + u32::from(data[i + 3]) * inv / 255) as u8;
                }
            }
            pen += m.advance_width;
        }
    }
}
