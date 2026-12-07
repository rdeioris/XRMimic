//! XR_KHR_visibility_mask: the part of each eye's picture the simulated
//! lenses show. A lens-like shape: the ellipse inscribed in the eye's tangent
//! rectangle (its field of view), with its lower corner on the nose side cut
//! off. All three of the extension's masks come from the same outline, in
//! view-space tangent coordinates (the z = -1 plane: x right, y up), wound
//! counter-clockwise.

use crate::math::Fov;

/// Points on the outline. A multiple of 8, so the tangent rectangle's
/// corners (at 45 degrees in the ellipse's own coordinates) are sample angles.
pub const SEGMENTS: usize = 64;

/// Where the nose cut sits: its distance from the ellipse's centre along the
/// lower-nasal diagonal, in units of the ellipse's radii (1 = no cut).
const NOSE_CUT: f32 = 0.9;

/// XrVisibilityMaskTypeKHR.
pub const HIDDEN_TRIANGLE_MESH: i32 = 1;
pub const VISIBLE_TRIANGLE_MESH: i32 = 2;
pub const LINE_LOOP: i32 = 3;

/// Vertices (tangent x, y) and indices: triangles for the meshes, the loop's
/// order for the line loop.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub vertices: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// The eye's tangent rectangle: centre and half sizes.
fn frame(fov: Fov) -> ([f32; 2], [f32; 2]) {
    let (l, r, u, d) = (fov.left.tan(), fov.right.tan(), fov.up.tan(), fov.down.tan());
    ([(l + r) * 0.5, (u + d) * 0.5], [(r - l) * 0.5, (u - d) * 0.5])
}

fn angle(i: usize) -> f32 {
    std::f32::consts::TAU * (i % SEGMENTS) as f32 / SEGMENTS as f32
}

/// The visible area's outline for eye `eye` (0 left, 1 right; its nose is on
/// the right of the left eye), counter-clockwise, starting at +x.
pub fn outline(fov: Fov, eye: usize) -> Vec<[f32; 2]> {
    let (c, h) = frame(fov);
    let nose = if eye == 0 { 1.0 } else { -1.0 };
    (0..SEGMENTS)
        .map(|i| {
            let (s, co) = angle(i).sin_cos();
            // Along the lower-nasal diagonal: past NOSE_CUT is cut off.
            let k = (co * nose - s) / std::f32::consts::SQRT_2;
            let r = if k > NOSE_CUT { NOSE_CUT / k } else { 1.0 };
            [c[0] + h[0] * r * co, c[1] + h[1] * r * s]
        })
        .collect()
}

/// The tangent rectangle's edge in the direction of outline point `i`.
fn rim(fov: Fov, i: usize) -> [f32; 2] {
    let (c, h) = frame(fov);
    let (s, co) = angle(i).sin_cos();
    let t = 1.0 / co.abs().max(s.abs());
    [c[0] + h[0] * t * co, c[1] + h[1] * t * s]
}

/// What xrGetVisibilityMaskKHR returns for one eye and mask type (None: not a type).
pub fn mask(fov: Fov, eye: usize, ty: i32) -> Option<Mask> {
    let n = SEGMENTS as u32;
    let line = outline(fov, eye);
    Some(match ty {
        VISIBLE_TRIANGLE_MESH => {
            // A fan from the centre (the outline is convex around it).
            let (c, _) = frame(fov);
            let mut vertices = vec![c];
            vertices.extend(line);
            let indices = (0..n).flat_map(|i| [0, 1 + i, 1 + (i + 1) % n]).collect();
            Mask { vertices, indices }
        }
        HIDDEN_TRIANGLE_MESH => {
            // The ring between the outline (0..n) and the rectangle's edge (n..2n).
            let mut vertices = line;
            vertices.extend((0..SEGMENTS).map(|i| rim(fov, i)));
            let indices = (0..n)
                .flat_map(|i| {
                    let j = (i + 1) % n;
                    [i, n + i, n + j, i, n + j, j]
                })
                .collect();
            Mask { vertices, indices }
        }
        LINE_LOOP => Mask { vertices: line, indices: (0..n).collect() },
        _ => return None,
    })
}

/// Whether a tangent point is inside the visible area (the outline, convex).
pub fn visible(fov: Fov, eye: usize, p: [f32; 2]) -> bool {
    let line = outline(fov, eye);
    (0..line.len()).all(|i| {
        let (a, b) = (line[i], line[(i + 1) % line.len()]);
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) >= 0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quest2(eye: usize) -> Fov {
        let f = Fov { left: -52f32.to_radians(), right: 42f32.to_radians(), up: 48f32.to_radians(), down: -50f32.to_radians() };
        if eye == 0 { f } else { f.mirrored() }
    }

    fn area(m: &Mask) -> f32 {
        m.indices
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| m.vertices[i as usize]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) * 0.5
            })
            .sum()
    }

    #[test]
    fn meshes_wind_counter_clockwise_and_tile_the_rectangle() {
        for eye in 0..2 {
            let f = quest2(eye);
            let (hidden, shown) = (mask(f, eye, HIDDEN_TRIANGLE_MESH).unwrap(), mask(f, eye, VISIBLE_TRIANGLE_MESH).unwrap());
            for m in [&hidden, &shown] {
                for t in m.indices.chunks(3) {
                    let [a, b, c] = [t[0], t[1], t[2]].map(|i| m.vertices[i as usize]);
                    let cross = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                    assert!(cross >= -1e-6, "eye {eye}: a clockwise triangle {t:?}");
                }
            }
            let (_, h) = frame(f);
            let rect = 4.0 * h[0] * h[1];
            assert!((area(&hidden) + area(&shown) - rect).abs() < 1e-4 * rect, "eye {eye}");
            // An ellipse covers pi/4 of its rectangle; the nose cut takes a little.
            let share = area(&shown) / rect;
            assert!(share > 0.7 && share < 0.785, "eye {eye}: {share}");
        }
    }

    #[test]
    fn the_loop_is_the_visible_meshs_outline_and_the_nose_is_cut() {
        let f = quest2(0);
        let lp = mask(f, 0, LINE_LOOP).unwrap();
        let shown = mask(f, 0, VISIBLE_TRIANGLE_MESH).unwrap();
        assert_eq!(lp.vertices[..], shown.vertices[1..]);
        let (c, h) = frame(f);
        // Lower right (the left eye's nose) is hidden, lower left is not.
        let at = |u: f32, v: f32| [c[0] + h[0] * u, c[1] + h[1] * v];
        assert!(!visible(f, 0, at(0.68, -0.68)));
        assert!(visible(f, 0, at(-0.68, -0.68)));
        assert!(visible(f, 1, at(0.68, -0.68)) && !visible(f, 1, at(-0.68, -0.68)), "mirrored");
        assert!(visible(f, 0, c) && !visible(f, 0, at(0.95, 0.95)));
        assert!(mask(f, 0, 4).is_none());
    }
}
