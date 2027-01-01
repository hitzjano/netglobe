//! Pictures of the globe, and of the flat map in the night vision look. Each pixel is computed on the processor, spread
//! over several threads. This happens only while the view moves and once more when it rests.

use eframe::egui::{Color32, ColorImage, Pos2, Rect, Vec2, vec2};

use crate::map::{BORDER, LAND, OCEAN, Polygon};
use crate::projection::{Axes, Camera, unproject};

/// Size of assets/relief.png, the whole world with the same distance between all degrees.
const RELIEF: [usize; 2] = [2048, 1024];
/// Pixels of a picture while the view moves.
const ROUGH: f32 = 350_000.0;

pub struct Scene<'a> {
    pub polygons: &'a [Polygon],
    /// Brightness of the ground, for the night vision look.
    pub relief: Option<&'a [u8]>,
    pub camera: Camera,
    pub rect: Rect,
    pub pixels_per_point: f32,
    pub fine: bool,
}

/// Brightness of NASA's Blue Marble, one byte per pixel.
pub fn load_relief() -> Vec<u8> {
    let image =
        tiny_skia::Pixmap::decode_png(include_bytes!("../assets/relief.png")).expect("embedded picture is fine");
    assert_eq!([image.width() as usize, image.height() as usize], RELIEF);
    image.pixels().iter().map(|p| p.red()).collect()
}

pub fn render(scene: &Scene) -> ColorImage {
    let points = scene.rect.size();
    let rough = (ROUGH / points.x.max(1.0) / points.y.max(1.0)).sqrt();
    let scale = if scene.fine { scene.pixels_per_point } else { rough.min(scene.pixels_per_point) };
    let [w, h] = [points.x, points.y].map(|s| (s * scale).round().max(1.0) as usize);
    let ground = ground(scene, scale, w, h);
    let mut pixels = vec![Color32::BLACK; w * h];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let rows = h.div_ceil(threads);
    std::thread::scope(|s| {
        for (part, (out, ground)) in pixels.chunks_mut(rows * w).zip(ground.chunks(rows * w)).enumerate() {
            s.spawn(move || {
                let painter = Painter::new(scene, scale);
                for (i, (pixel, ground)) in out.iter_mut().zip(ground).enumerate() {
                    *pixel = painter.pixel(i % w, part * rows + i / w, *ground);
                }
            });
        }
    });
    ColorImage::new([w, h], pixels)
}

/// How much of each pixel is land, and how much is a border line.
fn ground(scene: &Scene, scale: f32, w: usize, h: usize) -> Vec<[f32; 2]> {
    let (mut land, mut lines) = (tiny_skia::PathBuilder::new(), tiny_skia::PathBuilder::new());
    let globe = match scene.camera {
        Camera::Flat(_) => None,
        Camera::Globe(globe) => Some((globe.axes(), globe.radius(scene.rect))),
    };
    let to_pixel = |p: Pos2| ((p - scene.rect.min) * scale).to_pos2();
    let canvas = Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32));
    let mut at: Vec<Pos2> = Vec::new();
    for p in scene.polygons {
        at.clear();
        let mut around = false;
        match (globe, scene.camera) {
            (Some((axes, radius)), _) => {
                let mut visible = false;
                at.extend(p.units.iter().map(|u| {
                    let v = axes.to_view(*u);
                    visible |= v[2] > 0.0;
                    to_pixel(scene.rect.center() + unfold(v) * radius)
                }));
                if !visible {
                    continue;
                }
                around = contains(p, opposite(axes));
            }
            (None, Camera::Flat(view)) => {
                at.extend(p.points.iter().map(|w| to_pixel(view.to_screen(scene.rect, *w))));
            }
            _ => {}
        }
        if !around && !Rect::from_points(&at).intersects(canvas) {
            continue;
        }
        let mut start = 0;
        for end in &p.ring_ends {
            let (ring, places) = (&at[start..*end], &p.places[start..*end]);
            let mut pen_down = false;
            for (i, a) in ring.iter().enumerate() {
                if i == 0 {
                    land.move_to(a.x, a.y)
                } else {
                    land.line_to(a.x, a.y)
                }
                let next = (i + 1) % ring.len();
                if is_cut(places[i], places[next]) {
                    pen_down = false;
                } else {
                    if !pen_down {
                        lines.move_to(a.x, a.y);
                    }
                    lines.line_to(ring[next].x, ring[next].y);
                    pen_down = true;
                }
            }
            land.close();
            start = *end;
        }
        if around && let Some((_, radius)) = globe {
            // The far end lies inside this country, so on the screen the country is everything outside of its outline.
            let (c, r) = (to_pixel(scene.rect.center()), radius * scale * 2.5);
            if let Some(all) = tiny_skia::Rect::from_ltrb(c.x - r, c.y - r, c.x + r, c.y + r) {
                land.push_rect(all);
            }
        }
    }
    let Some(mut canvas) = tiny_skia::Pixmap::new(w as u32, h as u32) else { return vec![[0.0; 2]; w * h] };
    canvas.fill(tiny_skia::Color::BLACK);
    let same = tiny_skia::Transform::identity();
    let mut paint = tiny_skia::Paint::default();
    if let Some(path) = land.finish() {
        paint.set_color_rgba8(255, 0, 0, 255);
        canvas.fill_path(&path, &paint, tiny_skia::FillRule::EvenOdd, same, None);
    }
    if let Some(path) = lines.finish() {
        paint.set_color_rgba8(0, 255, 0, 255);
        paint.blend_mode = tiny_skia::BlendMode::Plus;
        let width = (scale / scene.pixels_per_point).max(0.6);
        canvas.stroke_path(&path, &paint, &tiny_skia::Stroke { width, ..Default::default() }, same, None);
    }
    canvas.pixels().iter().map(|p| [f32::from(p.red()) / 255.0, f32::from(p.green()) / 255.0]).collect()
}

/// Flattens the globe. The front becomes the disc that one sees. The back is unfolded into a ring around it, so that
/// countries on the horizon stay whole and nothing of the back gets into the disc.
fn unfold([x, y, z]: [f32; 3]) -> Vec2 {
    let r = x.hypot(y);
    let stretch = if z >= 0.0 { 1.0 } else { (2.0 - r) / r.max(1e-6) };
    vec2(x, -y) * stretch
}

/// Longitude and latitude of the point that is exactly behind the globe.
fn opposite(Axes([_, _, front]): Axes) -> [f32; 2] {
    [(-front[1]).atan2(-front[0]).to_degrees(), (-front[2]).clamp(-1.0, 1.0).asin().to_degrees()]
}

fn contains(p: &Polygon, [lon, lat]: [f32; 2]) -> bool {
    let (mut inside, mut start) = (false, 0);
    for end in &p.ring_ends {
        let ring = &p.places[start..*end];
        for (i, a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            if (a[1] > lat) != (b[1] > lat) && lon < (b[0] - a[0]) * (lat - a[1]) / (b[1] - a[1]) + a[0] {
                inside = !inside;
            }
        }
        start = *end;
    }
    inside
}

/// The map data is cut at the date line and at the south pole. These cuts are no borders.
fn is_cut(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0].abs() > 179.99 && b[0].abs() > 179.99) || (a[1] < -89.9 && b[1] < -89.9)
}

struct Painter<'a> {
    scene: &'a Scene<'a>,
    scale: f32,
    globe: Option<(Axes, f32)>,
}

impl<'a> Painter<'a> {
    fn new(scene: &'a Scene<'a>, scale: f32) -> Self {
        let globe = match scene.camera {
            Camera::Flat(_) => None,
            Camera::Globe(globe) => Some((globe.axes(), globe.radius(scene.rect))),
        };
        Self { scene, scale, globe }
    }

    fn pixel(&self, x: usize, y: usize, [land, line]: [f32; 2]) -> Color32 {
        let rect = self.scene.rect;
        let at = rect.min + vec2(x as f32 + 0.5, y as f32 + 0.5) / self.scale;
        let Some((axes, radius)) = self.globe else {
            let Camera::Flat(view) = self.scene.camera else { return OCEAN };
            let (lon, lat) = unproject(view.to_world(rect, at));
            let light = self.night_ground(lon as f32, lat as f32, land, line);
            return self.night(light, x, y, at);
        };
        let d = (at - rect.center()) / radius;
        let r = d.length();
        // 1 on the globe, 0 in space, in between on the edge.
        let cover = ((1.0 - r) * radius * self.scale + 0.5).clamp(0.0, 1.0);
        let depth = (1.0 - r * r).max(0.0).sqrt();
        let haze = (-(r - 1.0).max(0.0) * 16.0).exp();
        if self.scene.relief.is_some() {
            let star = if noise(x / 2, y / 2) > 0.9985 { 0.22 } else { 0.03 };
            let space = star + 0.16 * haze * haze;
            let mut light = space;
            if cover > 0.0 {
                let [vx, vy, vz] = axes.place_of([d.x, -d.y, depth]);
                let (lon, lat) = (vy.atan2(vx).to_degrees(), vz.clamp(-1.0, 1.0).asin().to_degrees());
                let ground =
                    self.night_ground(lon, lat, land, line) * (0.62 + 0.38 * depth) + 0.16 * (1.0 - depth).powi(3);
                light = space + (ground - space) * cover;
            }
            return self.night(light, x, y, at);
        }
        let star = if noise(x / 2, y / 2) > 0.9988 { 46.0 } else { 0.0 };
        let space = [6.0 + star + 14.0 * haze, 9.0 + star + 34.0 * haze, 15.0 + star + 62.0 * haze];
        // A little light from the upper left, so that it looks round.
        let shade = 0.55 + 0.6 * depth * (0.8 - 0.25 * d.x - 0.25 * d.y).clamp(0.0, 1.0);
        let sea = [14.0, 23.0, 39.0];
        let color = [0, 1, 2].map(|i| {
            let ground = sea[i] + (f32::from(LAND[i]) * 1.25 - sea[i]) * land;
            let ground = (ground + (f32::from(BORDER[i]) * 1.15 - ground) * line) * shade;
            (space[i] + (ground - space[i]) * cover).clamp(0.0, 255.0) as u8
        });
        Color32::from_rgb(color[0], color[1], color[2])
    }

    /// Brightness from 0 to 1. Deserts and snow shine, water is dark.
    fn night_ground(&self, lon: f32, lat: f32, land: f32, line: f32) -> f32 {
        let relief = self.scene.relief.map_or(0.0, |r| sample(r, lon, lat));
        let water = 0.19 + 0.95 * relief;
        let ground = 0.46 + 0.56 * relief.powf(0.75);
        (water + (ground - water) * land) * (1.0 - 0.38 * line)
    }

    /// The tube of a night vision device: green, grainy, with fine rows, darker towards the corners.
    fn night(&self, light: f32, x: usize, y: usize, at: Pos2) -> Color32 {
        let half = self.scene.rect.size() / 2.0;
        let corner = ((at - self.scene.rect.center()) / half).length_sq() / 2.0;
        let mut light = light * (1.0 - 0.5 * corner);
        if self.scene.fine {
            let row = (y as f32 / self.scene.pixels_per_point) as usize;
            light = light * if row % 3 == 0 { 0.88 } else { 1.04 } + (noise(x, y) - 0.5) * 0.07;
        }
        let light = light.clamp(0.0, 1.0);
        let strong = light * light;
        Color32::from_rgb(
            (150.0 * strong * light) as u8,
            (6.0 + 236.0 * light) as u8,
            (4.0 + 128.0 * strong * light) as u8,
        )
    }
}

/// Brightness at a place, smooth between the pixels.
fn sample(relief: &[u8], lon: f32, lat: f32) -> f32 {
    let [w, h] = RELIEF;
    let x = ((lon + 180.0) / 360.0 * w as f32 - 0.5).rem_euclid(w as f32);
    let y = ((90.0 - lat) / 180.0 * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize % w, y as usize);
    let (x1, y1) = ((x0 + 1) % w, (y0 + 1).min(h - 1));
    let (fx, fy) = (x.fract(), y.fract());
    let get = |x: usize, y: usize| f32::from(relief[y * w + x]);
    let top = get(x0, y0) * (1.0 - fx) + get(x1, y0) * fx;
    let bottom = get(x0, y1) * (1.0 - fx) + get(x1, y1) * fx;
    (top * (1.0 - fy) + bottom * fy) / 255.0
}

/// The same "random" number from 0 to 1 for the same pixel.
fn noise(x: usize, y: usize) -> f32 {
    let mut n = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
    n = (n ^ (n >> 12)).wrapping_mul(0x297A_2D39);
    ((n ^ (n >> 15)) & 0xFFFF) as f32 / 65535.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::Map;
    use crate::projection::{Globe, View, project};
    use eframe::egui::pos2;

    const PLACES: [(f64, f64, bool); 9] = [
        (7.9, 47.0, true),
        (-105.0, 39.7, true),
        (133.9, -23.7, true),
        (100.0, 65.0, true),
        (0.0, -85.0, true),
        (-40.0, 30.0, false),
        (-150.0, 0.0, false),
        (80.0, -30.0, false),
        (0.0, 88.0, false),
    ];

    #[test]
    fn land_is_in_the_right_place_from_every_side() {
        let (map, rect) = (Map::new(), Rect::from_min_size(pos2(40.0, 20.0), vec2(600.0, 500.0)));
        for (detailed, step) in [(false, 40), (true, 120)] {
            let polygons = map.outlines(detailed);
            for lat in [-89.0, -47.0, 0.0, 47.0, 89.0] {
                for lon in (-180..180).step_by(step) {
                    let camera = Camera::Globe(Globe { lon: f64::from(lon), lat, zoom: 1.0 });
                    let scene = Scene { polygons, relief: None, camera, rect, pixels_per_point: 1.0, fine: true };
                    let ground = ground(&scene, 1.0, 600, 500);
                    for (place_lon, place_lat, expected) in PLACES {
                        let (at, depth) = camera.place(rect, place_lon, place_lat);
                        if depth > 0.3 {
                            let at = at - rect.min;
                            let land = ground[at.y as usize * 600 + at.x as usize][0] > 0.5;
                            assert_eq!(land, expected, "{place_lon} {place_lat} seen from {lon} {lat}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pictures_show_land_brighter() {
        let (map, relief) = (Map::new(), load_relief());
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0));
        let flat = Camera::Flat(View { center: project(8.0, 30.0), zoom: 2.0 });
        let globe = Camera::Globe(Globe { lon: 0.0, lat: 30.0, zoom: 1.0 });
        for (camera, relief) in [(flat, Some(relief.as_slice())), (globe, Some(relief.as_slice())), (globe, None)] {
            for fine in [true, false] {
                let scene = Scene { polygons: map.outlines(false), relief, camera, rect, pixels_per_point: 1.0, fine };
                let image = render(&scene);
                let scale = image.width() as f32 / rect.width();
                assert!(fine == (scale == 1.0));
                let green = |lon, lat| {
                    let at = camera.place(rect, lon, lat).0 * scale;
                    image[(at.x as usize, at.y as usize)].g()
                };
                assert!(green(10.0, 25.0) > green(-30.0, 32.0) + 5, "Sahara and Atlantic");
            }
        }
    }

    #[test]
    fn relief_matches_the_map() {
        let relief = load_relief();
        assert!(sample(&relief, -40.0, 72.0) > 0.9, "Greenland is white");
        assert!(sample(&relief, 22.0, 25.0) > 0.5, "Sahara is bright");
        assert!(sample(&relief, -35.0, 30.0) < 0.2, "Atlantic is dark");
        assert!((sample(&relief, 180.0, 10.0) - sample(&relief, -180.0, 10.0)).abs() < 1e-3);
    }

    /// cargo test --release -- --ignored --nocapture speed
    #[test]
    #[ignore = "measurement"]
    fn speed() {
        let (map, relief) = (Map::new(), load_relief());
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
        for (fine, zoom) in [(false, 1.0), (true, 1.0), (false, 4.0), (true, 4.0)] {
            let camera = Camera::Globe(Globe { lon: 8.0, lat: 47.0, zoom });
            let polygons = map.outlines(zoom > 1.5);
            let scene = Scene { polygons, relief: Some(&relief), camera, rect, pixels_per_point: 1.0, fine };
            let start = std::time::Instant::now();
            (0..10).for_each(|_| drop(render(&scene)));
            println!("fine {fine}, zoom {zoom}: {:.1} ms", start.elapsed().as_secs_f64() * 100.0);
        }
    }
}
