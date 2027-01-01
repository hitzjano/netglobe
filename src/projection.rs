//! Web Mercator projection, the globe, the visible part of them, and the shape of the arcs.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Mercator would stretch the poles to infinity.
const MAX_LAT: f64 = 85.0511;
/// Part of the world map that is worth showing, from northern Greenland to Cape Horn.
const TOP: f32 = 0.10;
pub const BOTTOM: f32 = 0.70;
const MAX_ZOOM: f32 = 80.0;

/// Longitude and latitude to world coordinates: x and y from 0 to 1, y pointing south.
pub fn project(lon: f64, lat: f64) -> Pos2 {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    let y = 0.5 - (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().ln() / std::f64::consts::TAU;
    pos2(((lon + 180.0) / 360.0) as f32, y as f32)
}

pub fn unproject(world: Pos2) -> (f64, f64) {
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

/// The globe seen from far away. The place `lon`, `lat` is in the middle, north is up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Globe {
    pub lon: f64,
    pub lat: f64,
    pub zoom: f32,
}

pub type Vec3 = [f32; 3];

/// Point on a ball with the radius 1.
pub fn unit(lon: f64, lat: f64) -> Vec3 {
    let ((sin_lon, cos_lon), (sin_lat, cos_lat)) = (lon.to_radians().sin_cos(), lat.to_radians().sin_cos());
    [(cos_lat * cos_lon) as f32, (cos_lat * sin_lon) as f32, sin_lat as f32]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Directions on the screen: right, up and towards the viewer.
#[derive(Clone, Copy)]
pub struct Axes(pub [Vec3; 3]);

impl Axes {
    pub fn to_view(self, v: Vec3) -> Vec3 {
        self.0.map(|axis| dot(axis, v))
    }

    pub fn place_of(self, [x, y, z]: Vec3) -> Vec3 {
        let [right, up, front] = self.0;
        [0, 1, 2].map(|i| right[i] * x + up[i] * y + front[i] * z)
    }
}

impl Globe {
    const MAX_ZOOM: f32 = 30.0;

    /// A place a bit off the middle, because arcs from the exact middle look like straight lines.
    pub fn over(lon: f64, lat: f64) -> Self {
        Self { lon: (lon + 162.0).rem_euclid(360.0) - 180.0, lat: (lat * 0.5).clamp(-50.0, 50.0), zoom: 1.0 }
    }

    pub fn axes(&self) -> Axes {
        let up = if self.lat > 0.0 { unit(self.lon + 180.0, 90.0 - self.lat) } else { unit(self.lon, 90.0 + self.lat) };
        Axes([unit(self.lon + 90.0, 0.0), up, unit(self.lon, self.lat)])
    }

    pub fn radius(&self, rect: Rect) -> f32 {
        (rect.width().min(rect.height()) * 0.42 * self.zoom).max(1.0)
    }

    /// Longitude and latitude under a point of the screen.
    pub fn place_at(&self, rect: Rect, at: Pos2) -> Option<(f64, f64)> {
        let d = (at - rect.center()) / self.radius(rect);
        let depth = 1.0 - d.length_sq();
        (depth > 0.0).then(|| {
            let [x, y, z] = self.axes().place_of([d.x, -d.y, depth.sqrt()]);
            (f64::from(y.atan2(x)).to_degrees(), f64::from(z.clamp(-1.0, 1.0).asin()).to_degrees())
        })
    }

    fn turn(&mut self, lon: f64, lat: f64) {
        self.lon = (self.lon + lon + 180.0).rem_euclid(360.0) - 180.0;
        self.lat = (self.lat + lat).clamp(-89.0, 89.0);
    }

    pub fn drag(&mut self, rect: Rect, delta: Vec2) {
        let degrees = (delta / self.radius(rect)) * 1f32.to_degrees();
        self.turn(-f64::from(degrees.x) / self.lat.to_radians().cos().max(0.3), degrees.y.into());
    }

    /// Zooms so that the place under the pointer stays about where it is.
    pub fn zoom_at(&mut self, rect: Rect, pointer: Pos2, factor: f32) {
        let before = self.place_at(rect, pointer);
        self.zoom = (self.zoom * factor).clamp(1.0, Self::MAX_ZOOM);
        if let (Some(a), Some(b)) = (before, self.place_at(rect, pointer)) {
            self.turn((a.0 - b.0 + 180.0).rem_euclid(360.0) - 180.0, a.1 - b.1);
        }
    }

    /// Turns a part of the way towards a place. Returns whether it has arrived.
    pub fn approach(&mut self, (lon, lat): (f64, f64), part: f64) -> bool {
        let d = ((lon - self.lon + 180.0).rem_euclid(360.0) - 180.0, lat.clamp(-89.0, 89.0) - self.lat);
        let arrived = part >= 1.0 || d.0.abs() + d.1.abs() < 0.3;
        let part = if arrived { 1.0 } else { part };
        self.turn(d.0 * part, d.1 * part);
        arrived
    }

    /// The shortest way over the ground, lifted up in the middle. `false` marks points behind the globe.
    pub fn arc(&self, rect: Rect, from: (f64, f64), to: (f64, f64), lane: usize) -> Vec<(Pos2, bool)> {
        let (a, mut b) = (unit(from.0, from.1), unit(to.0, to.1));
        if dot(a, b) < -0.9999 {
            // Exactly opposite: every way is the shortest, take one.
            b = unit(to.0 + 1.0, to.1 + 1.0);
        }
        let angle = dot(a, b).clamp(-1.0, 1.0).acos();
        let (axes, radius) = (self.axes(), self.radius(rect));
        let height = angle * 0.14 * (1.0 + 0.4 * lane as f32);
        let steps = (angle * radius / 12.0).clamp(12.0, 72.0) as usize;
        (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                let (pa, pb) = if angle < 1e-3 {
                    (1.0 - t, t)
                } else {
                    (((1.0 - t) * angle).sin() / angle.sin(), (t * angle).sin() / angle.sin())
                };
                let lift = 1.0 + height * (std::f32::consts::PI * t).sin();
                let [x, y, z] = axes.to_view([0, 1, 2].map(|k| (a[k] * pa + b[k] * pb) * lift));
                (rect.center() + vec2(x, -y) * radius, z >= 0.0 || x.hypot(y) >= 1.0)
            })
            .collect()
    }
}

/// How the world is looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Camera {
    Flat(View),
    Globe(Globe),
}

impl Camera {
    /// Position on the screen, and how much the ground faces the viewer: 1 in the middle, below 0 behind the globe.
    pub fn place(&self, rect: Rect, lon: f64, lat: f64) -> (Pos2, f32) {
        match self {
            Self::Flat(view) => (view.to_screen(rect, project(lon, lat)), 1.0),
            Self::Globe(globe) => {
                let [x, y, z] = globe.axes().to_view(unit(lon, lat));
                (rect.center() + vec2(x, -y) * globe.radius(rect), z)
            }
        }
    }

    pub fn arc(&self, rect: Rect, from: (f64, f64), to: (f64, f64), lane: usize) -> Vec<(Pos2, bool)> {
        match self {
            Self::Flat(_) => {
                let [a, b] = [from, to].map(|(lon, lat)| self.place(rect, lon, lat).0);
                arc(a, b, lane).into_iter().map(|p| (p, true)).collect()
            }
            Self::Globe(globe) => globe.arc(rect, from, to, lane),
        }
    }

    /// Web map zoom level, where 0 means the world is 256 points wide.
    pub fn level(&self, rect: Rect) -> f32 {
        let width = match self {
            Self::Flat(view) => view.scale(rect),
            Self::Globe(globe) => globe.radius(rect) * std::f32::consts::TAU,
        };
        (width / 256.0).log2()
    }

    /// Close enough to write a name next to every destination.
    pub fn is_close(&self) -> bool {
        match self {
            Self::Flat(view) => view.zoom > 6.0,
            Self::Globe(globe) => globe.zoom > 3.0,
        }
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

    #[test]
    fn globe_round_trip() {
        let rect = Rect::from_min_size(pos2(100.0, 50.0), vec2(900.0, 700.0));
        for (lon, lat) in [(8.5, 47.4), (-120.0, -33.0), (179.0, 0.0), (0.0, 89.0)] {
            let globe = Globe { lon, lat, zoom: 1.0 };
            let (at, depth) = Camera::Globe(globe).place(rect, lon, lat);
            assert!(at.distance(rect.center()) < 0.1 && depth > 0.999);
            assert!(Camera::Globe(globe).place(rect, lon + 180.0, -lat).1 < -0.999, "the other side is hidden");
        }
        let globe = Globe { lon: 8.5, lat: 47.4, zoom: 1.0 };
        let camera = Camera::Globe(globe);
        // North is up, east is right.
        assert!(camera.place(rect, 8.5, 60.0).0.y < rect.center().y);
        assert!(camera.place(rect, 20.0, 47.4).0.x > rect.center().x);
        let (at, _) = camera.place(rect, -30.0, 20.0);
        let (lon, lat) = globe.place_at(rect, at).unwrap();
        assert!((lon + 30.0).abs() < 0.1 && (lat - 20.0).abs() < 0.1, "{lon} {lat}");
        assert_eq!(globe.place_at(rect, rect.min), None);
    }

    #[test]
    fn globe_moves() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0));
        let mut globe = Globe::over(170.0, 10.0);
        globe.drag(rect, vec2(-200.0, 50.0));
        assert!(globe.lon < -140.0 && globe.lat > 10.0, "west comes in over the date line: {globe:?}");
        let pointer = pos2(520.0, 300.0);
        let before = globe.place_at(rect, pointer).unwrap();
        globe.zoom_at(rect, pointer, 1.3);
        let after = globe.place_at(rect, pointer).unwrap();
        assert!((before.0 - after.0).abs() < 2.0 && (before.1 - after.1).abs() < 2.0, "{before:?} {after:?}");
        let steps = (0..200).take_while(|_| !globe.approach((8.5, 47.4), 0.15)).count();
        assert!(steps < 100 && (globe.lon - 8.5).abs() < 1e-6 && (globe.lat - 47.4).abs() < 1e-6);
    }

    #[test]
    fn globe_arcs() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0));
        let globe = Globe::over(8.5, 47.4);
        let (home, near, far) = ((8.5, 47.4), (-0.1, 51.5), (151.2, -33.9));
        for to in [near, far, home, (-171.5, -47.4)] {
            for lane in 0..3 {
                let arc = globe.arc(rect, home, to, lane);
                assert!(arc.iter().all(|(p, _)| p.is_finite()), "{to:?}");
                assert!(arc[0].0.distance(Camera::Globe(globe).place(rect, home.0, home.1).0) < 0.1);
            }
        }
        assert!(globe.arc(rect, home, near, 0).iter().all(|(_, seen)| *seen));
        let arc = globe.arc(rect, home, far, 0);
        assert!(arc[0].1 && !arc[arc.len() - 1].1, "Sydney is behind the globe");
    }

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
