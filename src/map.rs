//! The background map: Natural Earth countries, turned into triangles once and into screen meshes when the view changes.

use std::sync::Arc;

use eframe::egui::epaint::{Mesh, Vertex, WHITE_UV};
use eframe::egui::{Color32, Pos2, Rect, Shape, Vec2};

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
    cached: Option<(View, Rect, f32, Arc<Mesh>)>,
}

impl Map {
    pub fn new() -> Self {
        let (coarse, countries) = load(include_bytes!("../assets/world_110m.bin"));
        let (detailed, _) = load(include_bytes!("../assets/world_50m.bin"));
        Self { coarse, detailed, countries, cached: None }
    }

    /// The map as one mesh. It is kept until the view, window or display scale changes.
    pub fn shape(&mut self, view: View, rect: Rect, pixels_per_point: f32) -> Shape {
        if let Some((v, r, p, mesh)) = &self.cached
            && (*v, *r, *p) == (view, rect, pixels_per_point)
        {
            return Shape::Mesh(mesh.clone());
        }
        let polygons = if view.zoom < DETAIL_ZOOM { &self.coarse } else { &self.detailed };
        let mesh = Arc::new(build(polygons, view, rect, pixels_per_point));
        self.cached = Some((view, rect, pixels_per_point, mesh.clone()));
        Shape::Mesh(mesh)
    }
}

fn build(polygons: &[Polygon], view: View, rect: Rect, pixels_per_point: f32) -> Mesh {
    let visible = Rect::from_min_max(view.to_world(rect, rect.min), view.to_world(rect, rect.max));
    let shown = || polygons.iter().filter(|p| p.bounds.intersects(visible));
    let mut mesh = Mesh::default();
    for p in shown() {
        let base = mesh.vertices.len() as u32;
        mesh.vertices.extend(p.points.iter().map(|w| Vertex {
            pos: view.to_screen(rect, *w),
            uv: WHITE_UV,
            color: LAND,
        }));
        mesh.indices.extend(p.triangles.iter().map(|i| base + i));
    }
    for p in shown() {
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
    use eframe::egui::pos2;

    fn contains(polygons: &[Polygon], lon: f64, lat: f64) -> bool {
        let p = project(lon, lat);
        polygons.iter().filter(|g| g.bounds.contains(p)).any(|g| {
            g.triangles.chunks_exact(3).any(|t| {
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
    fn mesh_is_valid_and_cached() {
        let mut map = Map::new();
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 700.0));
        for zoom in [1.0, 3.0, 40.0] {
            let view = View { center: project(8.5, 47.4), zoom };
            let (Shape::Mesh(a), Shape::Mesh(b)) = (map.shape(view, rect, 1.0), map.shape(view, rect, 1.0)) else {
                panic!()
            };
            assert!(a.is_valid() && !a.is_empty() && Arc::ptr_eq(&a, &b));
            // Border lines are thin, so no triangle may stretch far beyond the land.
            let land = map.coarse.iter().chain(&map.detailed).map(|p| p.bounds).reduce(Rect::union).unwrap();
            let limit = Rect::from_min_max(view.to_screen(rect, land.min), view.to_screen(rect, land.max)).expand(5.0);
            assert!(a.vertices.iter().all(|v| limit.contains(v.pos)));
        }
    }

    #[test]
    fn cities_are_complete() {
        let cities = cities();
        assert_eq!(cities.len(), include_str!("../assets/cities.tsv").lines().count());
        assert!(cities.iter().any(|c| c.name == "Bern" && c.country == "Switzerland"));
    }
}
