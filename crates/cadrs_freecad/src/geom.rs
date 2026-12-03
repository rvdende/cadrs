//! Vectors, frames and FreeCAD placements in cadrs's model space.
//!
//! FreeCAD and cadrs share their axes (Z up) and units (mm), so a FreeCAD world point is a
//! cadrs one: only placements (a container's and an object's own) have to be applied.

use cadrs_sketch::{Vec2, Vec3};

use crate::reader::Placement;

pub(crate) fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub(crate) fn scale(a: Vec3, k: f64) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
pub(crate) fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(crate) fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}
pub(crate) fn unit(a: Vec3) -> Option<Vec3> {
    let n = norm(a);
    (n > 1e-12).then(|| scale(a, 1.0 / n))
}
#[cfg(test)]
pub(crate) fn close3(a: Vec3, b: Vec3, tol: f64) -> bool {
    norm(sub(a, b)) <= tol
}

/// A frame in cadrs's model space: its origin and unit in-plane axes (a sketch's, a
/// primitive's base).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub origin: Vec3,
    pub x: Vec3,
    pub y: Vec3,
}

impl Frame {
    pub fn normal(&self) -> Vec3 {
        cross(self.x, self.y)
    }
    pub fn world(&self, u: f64, v: f64) -> Vec3 {
        add(add(self.origin, scale(self.x, u)), scale(self.y, v))
    }
    /// A point of the frame's plane in its own coordinates.
    pub fn local(&self, p: Vec3) -> Vec2 {
        let w = sub(p, self.origin);
        Vec2::new(dot(w, self.x), dot(w, self.y))
    }
    /// The frame of a placement: its position, and its rotation's x and y axes.
    pub fn of(p: &Placement) -> Frame {
        let m = p.matrix();
        Frame {
            origin: p.position,
            x: [m[0][0], m[1][0], m[2][0]],
            y: [m[0][1], m[1][1], m[2][1]],
        }
    }
}

/// A placement's rotation as an axis (unit) and an angle (degrees), None when it doesn't turn.
pub(crate) fn axis_angle(p: &Placement) -> Option<(Vec3, f64)> {
    let [x, y, z, w] = p.rotation;
    let s = (x * x + y * y + z * z).sqrt();
    if s < 1e-12 {
        return None;
    }
    let angle = 2.0 * s.atan2(w);
    let angle = angle.to_degrees();
    if angle.abs() < 1e-9 || (angle.abs() - 360.0).abs() < 1e-9 {
        return None;
    }
    Some(([x / s, y / s, z / s], angle))
}

/// The direction placement `p` turns `d` to (no translation).
pub(crate) fn rotate(p: &Placement, d: Vec3) -> Vec3 {
    let m = p.matrix();
    [
        m[0][0] * d[0] + m[0][1] * d[1] + m[0][2] * d[2],
        m[1][0] * d[0] + m[1][1] * d[1] + m[1][2] * d[2],
        m[2][0] * d[0] + m[2][1] * d[1] + m[2][2] * d[2],
    ]
}

pub(crate) fn fmt_num(x: f64) -> String {
    let r = (x * 1e9).round() / 1e9;
    let s = format!("{r}");
    if s == "-0" { "0".into() } else { s }
}

/// `v` mm as an expression.
pub(crate) fn mm(v: f64) -> String {
    format!("{} mm", fmt_num(v))
}

/// `v` degrees as an expression.
pub(crate) fn deg(v: f64) -> String {
    format!("{} deg", fmt_num(v))
}

pub(crate) fn point_triangle_distance(p: Vec3, t: &[Vec3; 3]) -> f64 {
    let [a, b, c] = *t;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let closest = |q: Vec3| norm(sub(p, q));
    if d1 <= 0.0 && d2 <= 0.0 {
        return closest(a);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return closest(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return closest(add(a, scale(ab, v)));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return closest(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return closest(add(a, scale(ac, w)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return closest(add(b, scale(sub(c, b), w)));
    }
    let denom = 1.0 / (va + vb + vc);
    let (v, w) = (vb * denom, vc * denom);
    closest(add(a, add(scale(ab, v), scale(ac, w))))
}

/// A polynomial B-spline (degree 1 to 3, `knots` of length `pts.len() + deg + 1`) as cubic
/// Bézier pieces: each knot in its domain inserted up to the degree (Boehm), each span then a
/// Bézier, raised to cubic. (As cadrs_cadir does.)
pub(crate) fn bezier_pieces(deg: usize, knots: &[f64], pts: &[Vec2]) -> Option<Vec<[Vec2; 4]>> {
    let n = pts.len();
    if !(1..=3).contains(&deg) || n <= deg || knots.len() != n + deg + 1 {
        return None;
    }
    if knots.windows(2).any(|w| w[1] < w[0]) {
        return None;
    }
    let (a, b) = (knots[deg], knots[n]);
    let eps = 1e-12 * (b - a).abs().max(1.0);
    let mut t = knots.to_vec();
    let mut c = pts.to_vec();
    let mut distinct: Vec<f64> = Vec::new();
    for &u in &knots[deg..=n] {
        if distinct.last().is_none_or(|&l| (u - l).abs() > eps) {
            distinct.push(u);
        }
    }
    for &u in &distinct {
        let m = t.iter().filter(|&&x| (x - u).abs() <= eps).count();
        for _ in m..deg {
            let last = c.len() - 1;
            let k = (0..t.len() - 1)
                .rev()
                .find(|&k| k <= last && t[k] <= u + eps && u + eps < t[k + 1])
                .or_else(|| {
                    (0..t.len() - 1)
                        .rev()
                        .find(|&k| k <= last && t[k] < u - eps && u <= t[k + 1] + eps)
                })?;
            if k < deg {
                return None;
            }
            let mut q = Vec::with_capacity(deg);
            for i in k + 1 - deg..=k {
                let d = t[i + deg] - t[i];
                let al = if d.abs() < eps { 0.0 } else { (u - t[i]) / d };
                q.push(Vec2::new(
                    (1.0 - al) * c[i - 1].x + al * c[i].x,
                    (1.0 - al) * c[i - 1].y + al * c[i].y,
                ));
            }
            let mut nc = c[..=k - deg].to_vec();
            nc.extend(q);
            nc.extend_from_slice(&c[k..]);
            c = nc;
            t.insert(k + 1, u);
        }
    }
    let lerp = |p: Vec2, q: Vec2, s: f64| Vec2::new(p.x + (q.x - p.x) * s, p.y + (q.y - p.y) * s);
    let mut out = Vec::new();
    for j in deg..t.len() - deg - 1 {
        if t[j] + eps < a || t[j + 1] > b + eps || t[j + 1] - t[j] <= eps {
            continue;
        }
        let s = &c[j - deg..=j];
        out.push(match deg {
            1 => [
                s[0],
                lerp(s[0], s[1], 1.0 / 3.0),
                lerp(s[0], s[1], 2.0 / 3.0),
                s[1],
            ],
            2 => [
                s[0],
                lerp(s[0], s[1], 2.0 / 3.0),
                lerp(s[2], s[1], 2.0 / 3.0),
                s[2],
            ],
            _ => [s[0], s[1], s[2], s[3]],
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_frame_and_axis_angle() {
        // 90 degrees about z, at (1, 2, 3)
        let p = Placement::from_axis_angle(
            [1.0, 2.0, 3.0],
            [0.0, 0.0, 1.0],
            std::f64::consts::FRAC_PI_2,
        );
        let f = Frame::of(&p);
        assert!(close3(f.origin, [1.0, 2.0, 3.0], 1e-12));
        assert!(close3(f.x, [0.0, 1.0, 0.0], 1e-12), "{:?}", f.x);
        assert!(close3(f.y, [-1.0, 0.0, 0.0], 1e-12), "{:?}", f.y);
        let (axis, angle) = axis_angle(&p).unwrap();
        assert!(close3(axis, [0.0, 0.0, 1.0], 1e-12));
        assert!((angle - 90.0).abs() < 1e-9);
        assert!(close3(rotate(&p, [1.0, 0.0, 0.0]), [0.0, 1.0, 0.0], 1e-12));
    }

    #[test]
    fn clamped_cubic_as_two_pieces() {
        let p = |x: f64, y: f64| Vec2::new(x, y);
        let pts = [p(0., 0.), p(1., 2.), p(3., 2.), p(4., 0.), p(6., -1.)];
        let knots = [0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0];
        let pieces = bezier_pieces(3, &knots, &pts).unwrap();
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0][0], pts[0]);
        assert_eq!(pieces[1][3], pts[4]);
    }
}
