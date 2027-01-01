//! Arcs that look like a beam of light: a thin bright core in a soft glow. Made of strips with a smooth cross section,
//! because egui's own lines have one brightness over their whole width.

use eframe::egui::epaint::{Mesh, Vertex, WHITE_UV};
use eframe::egui::{Color32, Pos2, Vec2};

/// A point of the line and its color.
pub type Point = (Pos2, Color32);

/// Distance from the middle and strength there.
type Profile = &'static [(f32, f32)];

const CORE: Profile = &[(-1.3, 0.0), (-0.35, 1.0), (0.35, 1.0), (1.3, 0.0)];
const EDGE: Profile = &[(-2.6, 0.0), (-0.8, 0.9), (0.8, 0.9), (2.6, 0.0)];
const GLOW: Profile = &[(-9.0, 0.0), (-4.0, 0.10), (0.0, 0.34), (4.0, 0.10), (9.0, 0.0)];
const SHADE: Profile = &[(-5.0, 0.0), (-2.0, 0.8), (2.0, 0.8), (5.0, 0.0)];

pub struct Look {
    /// 1 is the normal thickness.
    pub size: f32,
    pub opacity: f32,
    /// How strongly it shines, normally 1.
    pub glow: f32,
    /// The ground is bright: put a dark strip below instead of adding light to it.
    pub on_bright: bool,
}

pub fn beam(points: &[Point], look: &Look, mesh: &mut Mesh) {
    if look.on_bright {
        strip(points, SHADE, look.size, |_| Color32::BLACK.gamma_multiply(look.opacity), mesh);
    }
    let light = |color: Color32, strength: f32| {
        let color = color.gamma_multiply((strength * look.opacity).min(1.0));
        if look.on_bright { color } else { color.additive() }
    };
    strip(points, GLOW, look.size, |c| light(c, 0.8 * look.glow), mesh);
    // Not added, otherwise a red beam would turn pink.
    strip(points, EDGE, look.size, |c| c.gamma_multiply(look.opacity), mesh);
    let core = |c: Color32| c.lerp_to_gamma(Color32::WHITE, 0.15).gamma_multiply(look.opacity);
    strip(points, CORE, look.size, core, mesh);
}

fn strip(points: &[Point], profile: Profile, size: f32, color: impl Fn(Color32) -> Color32, mesh: &mut Mesh) {
    if points.len() < 2 {
        return;
    }
    let across = profile.len() as u32;
    let first = mesh.vertices.len() as u32;
    for (i, (at, own)) in points.iter().enumerate() {
        let (before, after) = (points[i.saturating_sub(1)].0, points[(i + 1).min(points.len() - 1)].0);
        let side: Vec2 = (after - before).normalized().rot90();
        let own = color(*own);
        mesh.vertices.extend(profile.iter().map(|(offset, strength)| Vertex {
            pos: *at + side * *offset * size,
            uv: WHITE_UV,
            color: own.gamma_multiply(*strength),
        }));
        if i > 0 {
            let row = first + i as u32 * across;
            for k in 0..across - 1 {
                let [a, b, c, d] = [row - across + k, row - across + k + 1, row + k, row + k + 1];
                mesh.indices.extend([a, b, c, b, c, d]);
            }
        }
    }
}

/// Cuts a line into pieces of the length `dash` with a `gap` in between. `shift` moves the pattern along the line.
pub fn dashes(points: &[Point], dash: f32, gap: f32, shift: f32) -> Vec<Vec<Point>> {
    let mut pieces = Vec::new();
    let mut piece: Vec<Point> = Vec::new();
    let mut phase = (-shift).rem_euclid(dash + gap);
    for pair in points.windows(2) {
        let ((a, color_a), (b, color_b)) = (pair[0], pair[1]);
        let length = a.distance(b);
        let point = |done: f32| {
            let t = if length > 0.0 { done / length } else { 0.0 };
            (a.lerp(b, t), color_a.lerp_to_gamma(color_b, t))
        };
        let mut done = 0.0;
        if phase < dash && piece.is_empty() {
            piece.push(point(0.0));
        }
        while done < length {
            let inside = phase < dash;
            let step = (if inside { dash - phase } else { dash + gap - phase }).max(0.01);
            if done + step > length {
                phase += length - done;
                done = length;
                if inside {
                    piece.push(point(length));
                }
            } else {
                done += step;
                if inside {
                    phase = dash;
                    piece.push(point(done));
                    pieces.push(std::mem::take(&mut piece));
                } else {
                    phase = 0.0;
                    piece.push(point(done));
                }
            }
        }
    }
    pieces.push(piece);
    pieces.retain(|p| p.len() > 1);
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    fn line(xs: &[f32]) -> Vec<Point> {
        xs.iter().map(|x| (pos2(*x, 0.0), Color32::from_gray(*x as u8))).collect()
    }

    #[test]
    fn dashes_keep_their_length_over_corners() {
        let ends = |shift| -> Vec<(f32, f32)> {
            let pieces = dashes(&line(&[0.0, 12.0, 15.0, 33.0]), 7.0, 6.0, shift);
            pieces.iter().map(|p| (p[0].0.x, p[p.len() - 1].0.x)).collect()
        };
        let near = |a: &[(f32, f32)], b: &[(f32, f32)]| {
            assert!(
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() + (a.1 - b.1).abs() < 0.1),
                "{a:?}"
            );
        };
        near(&ends(0.0), &[(0.0, 7.0), (13.0, 20.0), (26.0, 33.0)]);
        near(&ends(3.0), &[(3.0, 10.0), (16.0, 23.0), (29.0, 33.0)]);
        near(&ends(13.0), &ends(0.0));
    }

    #[test]
    fn beam_is_a_valid_mesh() {
        for on_bright in [false, true] {
            let mut mesh = Mesh::default();
            let look = Look { size: 1.0, opacity: 1.0, glow: 1.0, on_bright };
            beam(&line(&[0.0, 10.0, 10.0, 40.0]), &look, &mut mesh);
            beam(&line(&[5.0]), &look, &mut mesh);
            assert!(mesh.is_valid() && !mesh.is_empty());
            assert!(mesh.vertices.iter().all(|v| v.pos.is_finite() && v.pos.y.abs() <= 9.01));
        }
    }
}
