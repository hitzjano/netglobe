//! Web Mercator projection, the visible part of the map, and the shape of the arcs.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Mercator would stretch the poles to infinity.
const MAX_LAT: f64 = 85.0511;
/// Part of the world map that is worth showing, from northern Greenland to Cape Horn.
const TOP: f32 = 0.10;
const BOTTOM: f32 = 0.70;
const MAX_ZOOM: f32 = 80.0;

/// Longitude and latitude to world coordinates: x and y from 0 to 1, y pointing south.
pub fn project(lon: f64, lat: f64) -> Pos2 {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    let y = 0.5 - (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().ln() / std::f64::consts::TAU;
    pos2(((lon + 180.0) / 360.0) as f32, y as f32)
}

#[cfg(test)]
fn unproject(world: Pos2) -> (f64, f64) {
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * f64::from(world.y))).sinh().atan();
    (f64::from(world.x) * 360.0 - 180.0, lat.to_degrees())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// World coordinates in the middle of the screen.
    pub center: Pos2,
    /// 1 shows the whole world.
    pub zoom: f32,
}

impl Default for View {
    fn default() -> Self {
        Self { center: pos2(0.5, (TOP + BOTTOM) / 2.0), zoom: 1.0 }
    }
}

impl View {
    /// Pixels per world width.
    pub fn scale(&self, rect: Rect) -> f32 {
        rect.width().min(rect.height() / (BOTTOM - TOP)).max(1.0) * self.zoom
    }

    pub fn to_screen(self, rect: Rect, world: Pos2) -> Pos2 {
        rect.center() + (world - self.center) * self.scale(rect)
    }

    pub fn to_world(self, rect: Rect, screen: Pos2) -> Pos2 {
        self.center + (screen - rect.center()) / self.scale(rect)
    }

    pub fn pan(&mut self, rect: Rect, delta: Vec2) {
        self.center -= delta / self.scale(rect);
        self.clamp(rect);
    }

    /// Zooms so that the place under the pointer stays where it is.
    pub fn zoom_at(&mut self, rect: Rect, pointer: Pos2, factor: f32) {
        let before = self.to_world(rect, pointer);
        self.zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        self.center += before - self.to_world(rect, pointer);
        self.clamp(rect);
    }

    pub fn clamp(&mut self, rect: Rect) {
        let half = rect.size() / self.scale(rect) / 2.0;
        let axis = |value: f32, half: f32, min: f32, max: f32| {
            if half * 2.0 >= max - min { (min + max) / 2.0 } else { value.clamp(min + half, max - half) }
        };
        self.center = pos2(axis(self.center.x, half.x, 0.0, 1.0), axis(self.center.y, half.y, TOP, BOTTOM));
    }
}

/// A curve from `a` to `b` that bulges towards the top of the screen. `lane` separates arcs to the same place.
pub fn arc(a: Pos2, b: Pos2, lane: usize) -> Vec<Pos2> {
    let d = b - a;
    let length = d.length();
    let mut normal = if length > 0.0 { vec2(d.y, -d.x) / length } else { vec2(0.0, -1.0) };
    if normal.y > 0.0 {
        normal = -normal;
    }
    let control = a + d * 0.5 + normal * (length * (0.35 + 0.16 * lane as f32) + 6.0 * lane as f32);
    let steps = (length / 14.0).clamp(12.0, 48.0) as usize;
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            (a.to_vec2() * (u * u) + control.to_vec2() * (2.0 * u * t) + b.to_vec2() * (t * t)).to_pos2()
        })
        .collect()
}

/// Shortest distance from `p` to the polyline.
pub fn distance_to(points: &[Pos2], p: Pos2) -> f32 {
    points
        .windows(2)
        .map(|w| {
            let d = w[1] - w[0];
            let t = if d.length_sq() > 0.0 { ((p - w[0]).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
            p.distance(w[0] + d * t)
        })
        .fold(f32::INFINITY, f32::min)
}

/// Great-circle distance between two (lat, lon) points.
pub fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (lat1, lat2) = (a.0.to_radians(), b.0.to_radians());
    let (dlat, dlon) = (lat2 - lat1, (b.1 - a.1).to_radians());
    let h = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: Rect = Rect { min: pos2(300.0, 40.0), max: pos2(1300.0, 740.0) };

    #[test]
    fn known_points() {
        assert!(project(0.0, 0.0).distance(pos2(0.5, 0.5)) < 1e-6);
        assert!(project(-180.0, 85.0511).distance(pos2(0.0, 0.0)) < 1e-4);
        // Zurich, OpenStreetMap tile 0/0/0 position
        assert!(project(8.55, 47.37).distance(pos2(0.52375, 0.35031)) < 1e-4, "{:?}", project(8.55, 47.37));
        assert!(project(0.0, 90.0).y.is_finite() && project(0.0, -90.0).y.is_finite());
    }

    #[test]
    fn round_trip() {
        for (lon, lat) in [(8.55, 47.37), (-122.4, 37.77), (151.2, -33.87), (179.9, 71.0)] {
            let (lon2, lat2) = unproject(project(lon, lat));
            assert!((lon - lon2).abs() < 1e-3 && (lat - lat2).abs() < 1e-3, "{lon2} {lat2}");
        }
    }

    #[test]
    fn screen_round_trip_and_zoom_anchor() {
        let mut view = View::default();
        let pointer = pos2(700.0, 300.0);
        view.zoom_at(RECT, pos2(800.0, 390.0), 4.0);
        let before = view.to_world(RECT, pointer);
        view.zoom_at(RECT, pointer, 2.0);
        assert!(view.to_world(RECT, pointer).distance(before) < 1e-5);
        assert!(view.to_screen(RECT, before).distance(pointer) < 0.05);
    }

    #[test]
    fn view_stays_on_the_map() {
        let mut view = View::default();
        view.zoom_at(RECT, RECT.center(), 0.01);
        assert_eq!(view, View::default());
        view.zoom_at(RECT, RECT.center(), 1e9);
        assert_eq!(view.zoom, MAX_ZOOM);
        view.pan(RECT, vec2(1e9, 1e9));
        let corner = view.to_world(RECT, RECT.min);
        assert!(corner.x > -1e-4 && corner.y > TOP - 1e-4);
    }

    #[test]
    fn arcs_connect_and_bulge_up() {
        let (a, b) = (pos2(0.0, 100.0), pos2(400.0, 100.0));
        for (a, b) in [(a, b), (b, a)] {
            let points = arc(a, b, 0);
            assert!(points[0].distance(a) < 0.01 && points.last().unwrap().distance(b) < 0.01);
            assert!(points[points.len() / 2].y < 40.0);
        }
        assert!(arc(a, b, 1)[10].y < arc(a, b, 0)[10].y);
        assert!(arc(a, a, 0).iter().all(|p| p.is_finite()));
        assert!(distance_to(&[a, b], pos2(200.0, 103.0)) - 3.0 < 0.01);
    }

    #[test]
    fn distances() {
        let km = distance_km((47.37, 8.55), (40.71, -74.01));
        assert!((km - 6325.0).abs() < 30.0, "{km}");
        assert_eq!(distance_km((1.0, 1.0), (1.0, 1.0)), 0.0);
    }
}
