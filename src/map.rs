//! The background map: Natural Earth countries. While the view moves it is drawn as triangles. As soon as it rests, it
//! becomes a picture, because drawing 70,000 corners again in every frame would be a waste.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::epaint::{Mesh, Vertex, WHITE_UV};
use eframe::egui::{Color32, ColorImage, Context, Pos2, Rect, Shape, TextureHandle, TextureOptions, Vec2, pos2};

use crate::projection::{View, project};

pub const OCEAN: Color32 = Color32::from_rgb(9, 14, 23);
const LAND: Color32 = Color32::from_rgb(25, 36, 51);
const BORDER: Color32 = Color32::from_rgb(52, 72, 97);

/// From this zoom on the detailed outlines are used.
const DETAIL_ZOOM: f32 = 2.5;

struct Polygon {
    bounds: Rect,
    points: Vec<Pos2>,
    /// Index behind the last point of each ring.
    ring_ends: Vec<usize>,
    triangles: Vec<u32>,
}

pub struct Label {
    pub name: String,
    pub position: Pos2,
    /// Smallest web map zoom level at which it is worth showing.
    pub min_level: f32,
}

pub struct City {
    pub name: &'static str,
    pub country: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub population: u32,
    pub rank: u8,
}

/// Places from Natural Earth, sorted by country and size.
pub fn cities() -> Vec<City> {
    let parse = |line: &'static str| {
        let mut f = line.split('\t');
        Some(City {
            country: f.next()?,
            name: f.next()?,
            lat: f.next()?.parse().ok()?,
            lon: f.next()?.parse().ok()?,
            population: f.next()?.parse().ok()?,
            rank: f.next()?.parse().ok()?,
        })
    };
    include_str!("../assets/cities.tsv").lines().filter_map(parse).collect()
}

pub struct Map {
    coarse: Vec<Polygon>,
    detailed: Vec<Polygon>,
    pub countries: Vec<Label>,
    mesh: Option<(Frame, Arc<Mesh>)>,
    picture: Option<(Frame, TextureHandle)>,
    /// Since when the view has not changed.
    still: Option<(Frame, Instant)>,
}

/// Everything the look of the map depends on.
#[derive(Clone, Copy, PartialEq)]
struct Frame {
    view: View,
    rect: Rect,
    pixels_per_point: f32,
}

/// The view has to rest this long before the picture is made.
const REST: Duration = Duration::from_millis(250);

impl Map {
    pub fn new() -> Self {
        let (coarse, countries) = load(include_bytes!("../assets/world_110m.bin"));
        let (detailed, _) = load(include_bytes!("../assets/world_50m.bin"));
        Self { coarse, detailed, countries, mesh: None, picture: None, still: None }
    }

    pub fn shape(&mut self, ctx: &Context, view: View, rect: Rect) -> Shape {
        // Whole pixels, otherwise the picture would be blurred.
        let pixels_per_point = ctx.pixels_per_point();
        let snap = |p: Pos2| (p.to_vec2() * pixels_per_point).round().to_pos2() / pixels_per_point;
        let frame = Frame { view, rect: Rect::from_min_max(snap(rect.min), snap(rect.max)), pixels_per_point };
        let since = match self.still {
            Some((f, since)) if f == frame => since,
            _ => {
                self.still = Some((frame, Instant::now()));
                ctx.request_repaint_after(REST + Duration::from_millis(10));
                Instant::now()
            }
        };
        if since.elapsed() >= REST && self.picture.as_ref().is_none_or(|(f, _)| *f != frame) {
            self.picture = rasterize(self.polygons(view), frame)
                .map(|image| (frame, ctx.load_texture("map", image, TextureOptions::NEAREST)));
            self.mesh = None;
        }
        match &self.picture {
            Some((f, texture)) if *f == frame => {
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                Shape::image(texture.id(), frame.rect, whole, Color32::WHITE)
            }
            _ => Shape::Mesh(self.mesh(frame)),
        }
    }

    fn polygons(&self, view: View) -> &[Polygon] {
        if view.zoom < DETAIL_ZOOM { &self.coarse } else { &self.detailed }
    }

    fn mesh(&mut self, frame: Frame) -> Arc<Mesh> {
        match &self.mesh {
            Some((f, mesh)) if *f == frame => mesh.clone(),
            _ => {
                let mesh = Arc::new(build(self.polygons(frame.view), frame));
                self.mesh = Some((frame, mesh.clone()));
                mesh
            }
        }
    }
}

/// Outlines that touch the visible part.
fn shown(polygons: &[Polygon], Frame { view, rect, .. }: Frame) -> impl Iterator<Item = &Polygon> {
    let visible = Rect::from_min_max(view.to_world(rect, rect.min), view.to_world(rect, rect.max));
    polygons.iter().filter(move |p| p.bounds.intersects(visible))
}

fn rasterize(polygons: &[Polygon], frame: Frame) -> Option<ColorImage> {
    let Frame { view, rect, pixels_per_point } = frame;
    let size = (rect.size() * pixels_per_point).round();
    let mut pixmap = tiny_skia::Pixmap::new(size.x as u32, size.y as u32)?;
    let paint = |c: Color32| {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(c.r(), c.g(), c.b(), 255);
        paint
    };
    pixmap.fill(tiny_skia::Color::from_rgba8(OCEAN.r(), OCEAN.g(), OCEAN.b(), 255));
    let mut path = tiny_skia::PathBuilder::new();
    for p in shown(polygons, frame) {
        let mut start = 0;
        for end in &p.ring_ends {
            for (i, w) in p.points[start..*end].iter().enumerate() {
                let at = (view.to_screen(rect, *w) - rect.min) * pixels_per_point;
                if i == 0 { path.move_to(at.x, at.y) } else { path.line_to(at.x, at.y) }
            }
            path.close();
            start = *end;
        }
    }
    if let Some(path) = path.finish() {
        let same = tiny_skia::Transform::identity();
        pixmap.fill_path(&path, &paint(LAND), tiny_skia::FillRule::EvenOdd, same, None);
        let stroke = tiny_skia::Stroke { width: 1.0, ..Default::default() };
        pixmap.stroke_path(&path, &paint(BORDER), &stroke, same, None);
    }
    Some(ColorImage::from_rgba_premultiplied([size.x as usize, size.y as usize], pixmap.data()))
}

fn build(polygons: &[Polygon], frame: Frame) -> Mesh {
    let Frame { view, rect, pixels_per_point } = frame;
    let mut mesh = Mesh::default();
    for p in shown(polygons, frame) {
        let base = mesh.vertices.len() as u32;
        mesh.vertices.extend(p.points.iter().map(|w| Vertex {
            pos: view.to_screen(rect, *w),
            uv: WHITE_UV,
            color: LAND,
        }));
        mesh.indices.extend(p.triangles.iter().map(|i| base + i));
    }
    for p in shown(polygons, frame) {
        let mut start = 0;
        for end in &p.ring_ends {
            outline(p.points[start..*end].iter().map(|w| view.to_screen(rect, *w)), 1.0 / pixels_per_point, &mut mesh);
            start = *end;
        }
    }
    mesh
}

/// A thin closed line with soft edges. egui's own lines grow long spikes at the sharp corners of coastlines, so here
/// every piece is a separate strip.
fn outline(points: impl Iterator<Item = Pos2>, pixel: f32, mesh: &mut Mesh) {
    let mut kept: Vec<Pos2> = Vec::new();
    for p in points {
        // Skip what is too small to be seen.
        if kept.last().is_none_or(|last| last.distance(p) >= pixel) {
            kept.push(p);
        }
    }
    if kept.len() < 3 {
        return;
    }
    for (i, a) in kept.iter().enumerate() {
        let b = kept[(i + 1) % kept.len()];
        let side = (b - *a).normalized().rot90() * pixel;
        let base = mesh.vertices.len() as u32;
        for (offset, color) in [(-side, Color32::TRANSPARENT), (Vec2::ZERO, BORDER), (side, Color32::TRANSPARENT)] {
            mesh.vertices.extend([*a, b].map(|p| Vertex { pos: p + offset, uv: WHITE_UV, color }));
        }
        mesh.indices.extend([0, 1, 2, 1, 2, 3, 2, 3, 4, 3, 4, 5].map(|i| base + i));
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let (head, tail) = self.0.split_first_chunk().expect("embedded map is complete");
        self.0 = tail;
        *head
    }

    fn count(&mut self) -> usize {
        u16::from_le_bytes(self.bytes()).into()
    }

    fn point(&mut self) -> Pos2 {
        let lon = f64::from(i16::from_le_bytes(self.bytes())) / 32767.0 * 180.0;
        let lat = f64::from(i16::from_le_bytes(self.bytes())) / 32767.0 * 90.0;
        project(lon, lat)
    }
}

/// See tools/prepare_map.py for the format.
fn load(data: &[u8]) -> (Vec<Polygon>, Vec<Label>) {
    let mut r = Reader(data);
    let (mut polygons, mut labels) = (Vec::new(), Vec::new());
    let mut earcut = earcut::Earcut::new();
    for _ in 0..r.count() {
        let [length] = r.bytes();
        let (name, rest) = r.0.split_at(length.into());
        r.0 = rest;
        let name = String::from_utf8_lossy(name).into_owned();
        let position = r.point();
        let [level] = r.bytes();
        labels.push(Label { name, position, min_level: f32::from(level) / 10.0 });
        for _ in 0..r.count() {
            let (mut points, mut ring_ends) = (Vec::new(), Vec::new());
            for _ in 0..r.count() {
                for _ in 0..r.count() {
                    points.push(r.point());
                }
                ring_ends.push(points.len());
            }
            let holes: Vec<u32> = ring_ends[..ring_ends.len() - 1].iter().map(|e| *e as u32).collect();
            let mut triangles = Vec::new();
            earcut.earcut(points.iter().map(|p| [p.x, p.y]), &holes, &mut triangles);
            polygons.push(Polygon { bounds: Rect::from_points(&points), points, ring_ends, triangles });
        }
    }
    assert!(r.0.is_empty(), "embedded map has the expected format");
    (polygons, labels)
}

/// Web map zoom level, where 0 means the world is 256 points wide.
pub fn level(view: View, rect: Rect) -> f32 {
    (view.scale(rect) / 256.0).log2()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains(polygons: &[Polygon], lon: f64, lat: f64) -> bool {
        let p = project(lon, lat);
        polygons.iter().filter(|g| g.bounds.contains(p)).any(|g| {
            g.triangles.as_chunks::<3>().0.iter().any(|t| {
                let [a, b, c] = [0, 1, 2].map(|i| g.points[t[i] as usize]);
                let side = |a: Pos2, b: Pos2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
                let s = [side(a, b), side(b, c), side(c, a)];
                s.iter().all(|s| *s >= 0.0) || s.iter().all(|s| *s <= 0.0)
            })
        })
    }

    #[test]
    fn land_is_land_and_sea_is_sea() {
        let map = Map::new();
        for polygons in [&map.coarse, &map.detailed] {
            // Bern, Denver, Alice Springs, Nairobi, inside of Lesotho (a hole in South Africa)
            for (lon, lat) in [(7.45, 46.95), (-105.0, 39.7), (133.9, -23.7), (36.8, -1.3), (28.2, -29.5)] {
                assert!(contains(polygons, lon, lat), "{lon} {lat} is land");
            }
            for (lon, lat) in [(-40.0, 30.0), (-150.0, 0.0), (80.0, -30.0), (3.0, 56.5)] {
                assert!(!contains(polygons, lon, lat), "{lon} {lat} is sea");
            }
        }
        assert!(map.countries.iter().any(|c| c.name == "Switzerland"));
    }

    #[test]
    fn mesh_and_picture_match() {
        let map = Map::new();
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 700.0));
        for zoom in [1.0, 3.0, 40.0] {
            let view = View { center: project(8.5, 47.4), zoom };
            let frame = Frame { view, rect, pixels_per_point: 1.0 };
            let mesh = build(map.polygons(view), frame);
            assert!(mesh.is_valid() && !mesh.is_empty());
            // Border lines are thin, so no triangle may stretch beyond the land.
            let land = map.polygons(view).iter().map(|p| p.bounds).reduce(Rect::union).unwrap();
            let limit = Rect::from_min_max(view.to_screen(rect, land.min), view.to_screen(rect, land.max)).expand(2.0);
            assert!(mesh.vertices.iter().all(|v| limit.contains(v.pos)));

            let image = rasterize(map.polygons(view), frame).unwrap();
            assert_eq!(image.resolution(), [900, 700]);
            for (lon, lat, color) in [(7.9, 47.0, LAND), (9.5, 47.5, LAND), (3.0, 56.5, OCEAN), (-30.0, 45.0, OCEAN)] {
                let at = view.to_screen(rect, project(lon, lat));
                if rect.shrink(1.0).contains(at) {
                    let pixel = image[(at.x as usize, at.y as usize)];
                    assert!(pixel == color || pixel != OCEAN && color == LAND, "{lon} {lat} at zoom {zoom}: {pixel:?}");
                }
            }
        }
    }

    #[test]
    fn cities_are_complete() {
        let cities = cities();
        assert_eq!(cities.len(), include_str!("../assets/cities.tsv").lines().count());
        assert!(cities.iter().any(|c| c.name == "Bern" && c.country == "Switzerland"));
    }
}
