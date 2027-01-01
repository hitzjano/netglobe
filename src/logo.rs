//! The logo and the window icon, each with a red dot and for the night vision look with a green one.

use std::collections::HashMap;

use eframe::egui::{ColorImage, Context, IconData, TextureHandle, TextureOptions, Ui, load::SizedTexture, vec2};

use crate::settings::Theme;

/// The pictures in the sizes that were needed so far.
#[derive(Default)]
pub struct Logo {
    ready: HashMap<(bool, usize), TextureHandle>,
}

impl Logo {
    pub fn show(&mut self, ui: &mut Ui, theme: Theme, height: f32) {
        let night = theme == Theme::NightVision;
        let rows = (height * ui.ctx().pixels_per_point()).round().max(1.0) as usize;
        let texture = self.ready.entry((night, rows)).or_insert_with(|| load(ui.ctx(), night, rows));
        let [w, h] = texture.resolution();
        let size = vec2(w as f32, h as f32) / ui.ctx().pixels_per_point();
        ui.image(SizedTexture::new(texture.id(), size)).on_hover_text("netglobe");
    }
}

fn load(ctx: &Context, night: bool, rows: usize) -> TextureHandle {
    let data: &[u8] =
        if night { include_bytes!("../assets/logo-night.png") } else { include_bytes!("../assets/logo.png") };
    ctx.load_texture("logo", shrink(data, rows), TextureOptions::LINEAR)
}

/// Averages all pixels that end up in one. Graphics cards only look at four of them, which makes small text ragged.
fn shrink(png: &[u8], rows: usize) -> ColorImage {
    let image = tiny_skia::Pixmap::decode_png(png).expect("embedded picture is fine");
    let (w, h) = (image.width() as usize, image.height() as usize);
    let rows = rows.min(h);
    let columns = (w * rows / h).max(1);
    let mut out = Vec::with_capacity(columns * rows * 4);
    for y in 0..rows {
        let ys = y * h / rows..((y + 1) * h).div_ceil(rows);
        for x in 0..columns {
            let xs = x * w / columns..((x + 1) * w).div_ceil(columns);
            let mut sum = [0usize; 4];
            for p in ys.clone().flat_map(|y| &image.pixels()[y * w + xs.start..y * w + xs.end]) {
                for (s, v) in sum.iter_mut().zip([p.red(), p.green(), p.blue(), p.alpha()]) {
                    *s += usize::from(v);
                }
            }
            out.extend(sum.map(|s| (s / (xs.len() * ys.len())) as u8));
        }
    }
    ColorImage::from_rgba_premultiplied([columns, rows], &out)
}

pub fn window_icon(theme: Theme) -> IconData {
    let data: &[u8] = match theme {
        Theme::Classic => include_bytes!("../assets/window.png"),
        Theme::NightVision => include_bytes!("../assets/window-night.png"),
    };
    eframe::icon_data::from_png_bytes(data).expect("embedded picture is fine")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_has_the_right_color() {
        let strongest = |data: &[u8], channel: usize| {
            let image = shrink(data, 40);
            assert_eq!(image.height(), 40);
            let other = if channel == 0 { 1 } else { 0 };
            image.pixels().iter().any(|p| p[channel] > 200 && p[other] < 110)
        };
        let (day, night) = (include_bytes!("../assets/logo.png"), include_bytes!("../assets/logo-night.png"));
        assert!(strongest(day, 0) && !strongest(day, 1), "red dot");
        assert!(strongest(night, 1) && !strongest(night, 0), "green dot");
        for theme in [Theme::Classic, Theme::NightVision] {
            assert_eq!(window_icon(theme).width, 128);
        }
    }
}
