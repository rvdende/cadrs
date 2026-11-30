//! Variable-radius fillets (P3.10, PS14.6; SolidWorks' VarFillet), measured exactly: the
//! fillet's section square to its edge is the circular arc of the law's radius there, tangent to
//! both faces (so it removes (1 − π/4) r² per mm along a 90° edge between planes, and, round a
//! circular edge, that area about its centroid by Pappus). Straight (linear) and smooth (cubic
//! Hermite) transitions, a closed edge's periodic law and a tangent chain whose law runs on
//! smoothly through its vertices.

use std::f64::consts::PI;

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3};

const L: f64 = 30.0;

/// The prism `h` high on the closed outline `curves` in the top plane.
fn prism(k: &mut NativeKernel, curves: Vec<Curve2>, h: f64) -> BodyId {
    k.extrude(
        &Profile::new(
            Plane::top(),
            vec![Region {
                outer: Loop { curves },
                holes: vec![],
                source: None,
            }],
        ),
        Extent::Blind(h),
    )
    .unwrap()
    .bodies[0]
}

fn line(a: (f64, f64), b: (f64, f64)) -> Curve2 {
    Curve2::Line {
        a: Point2::new(a.0, a.1),
        b: Point2::new(b.0, b.1),
        source: None,
    }
}

/// The 10 × 20 × 30 box on the top plane, and its vertical edge along the z axis (faces x = 0
/// and y = 0, the solid in x, y > 0), with whether that edge runs up (its start at z = 0).
fn box_and_edge(k: &mut NativeKernel) -> (BodyId, EdgeId, bool) {
    let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 20.0), (0.0, 20.0)];
    let b = prism(
        k,
        (0..4).map(|i| line(pts[i], pts[(i + 1) % 4])).collect(),
        L,
    );
    let e = k
        .edges(b)
        .unwrap()
        .into_iter()
        .find(|e| (e.mid - Point3::new(0.0, 0.0, L / 2.0)).norm() < 1e-9)
        .expect("the edge on the z axis");
    (b, e.id, e.start.z < e.end.z)
}

fn volume(k: &NativeKernel, b: BodyId) -> f64 {
    k.mass_properties(b).unwrap().volume
}

fn valid(k: &NativeKernel, b: BodyId) {
    let issues = k.get(b).unwrap().check();
    assert!(issues.is_empty(), "{issues:?}");
}

/// Gauss–Legendre nodes and weights on [-1, 1] (Newton on the Legendre polynomial).
fn gauss(n: usize) -> Vec<(f64, f64)> {
    let legendre = |x: f64| {
        let (mut p0, mut p1) = (1.0, x);
        for k in 2..=n {
            let p2 = ((2 * k - 1) as f64 * x * p1 - (k - 1) as f64 * p0) / k as f64;
            p0 = p1;
            p1 = p2;
        }
        (p1, n as f64 * (x * p1 - p0) / (x * x - 1.0))
    };
    (0..n)
        .map(|i| {
            let mut x = (PI * (i as f64 + 0.75) / (n as f64 + 0.5)).cos();
            for _ in 0..100 {
                let (p, dp) = legendre(x);
                x -= p / dp;
                if (p / dp).abs() < 1e-16 {
                    break;
                }
            }
            let dp = legendre(x).1;
            (x, 2.0 / ((1.0 - x * x) * dp * dp))
        })
        .collect()
}

/// ∫ f over [a, b] in `panels` pieces, 16-point Gauss–Legendre on each.
fn integrate(f: &dyn Fn(f64) -> f64, a: f64, b: f64, panels: usize) -> f64 {
    let g = gauss(16);
    let h = (b - a) / panels as f64;
    let mut v = 0.0;
    for p in 0..panels {
        let (x0, x1) = (a + h * p as f64, a + h * (p + 1) as f64);
        for &(x, w) in &g {
            v += f(0.5 * (x0 + x1) + 0.5 * (x1 - x0) * x) * w * 0.5 * h;
        }
    }
    v
}

/// What a fillet of the law `r` (by fraction of the edge) removes along a straight 90° edge of
/// length `len` between planes: (1 − π/4) ∫ r² ds.
fn removed_straight(r: &dyn Fn(f64) -> f64, len: f64) -> f64 {
    (1.0 - PI / 4.0) * len * integrate(&|t| r(t).powi(2), 0.0, 1.0, 8)
}

/// What it removes round a convex 90° circular edge of radius `big` between a plane and the
/// cylinder (`len` long): the section's area (1 − π/4) r² turned about the axis at its
/// centroid's distance, big − r (5/6 − π/4)/(1 − π/4) (Pappus).
fn removed_round(r: &dyn Fn(f64) -> f64, len: f64, big: f64) -> f64 {
    let per = |t: f64| {
        let r = r(t);
        (1.0 - PI / 4.0) * r * r - (5.0 / 6.0 - PI / 4.0) * r.powi(3) / big
    };
    len * integrate(&per, 0.0, 1.0, 8)
}

/// A straight transition from 2 at the foot to 4 at the top: (1 − π/4)·280 removed.
#[test]
fn a_linear_variable_fillet_removes_its_sections() {
    let mut k = NativeKernel::new();
    let (b, edge, up) = box_and_edge(&mut k);
    let (a, c) = if up { (2.0, 4.0) } else { (4.0, 2.0) };
    let law = FilletLaw::linear(edge, vec![(0.0, a), (1.0, c)]);
    let out = k.fillet_variable(b, &[law], true).unwrap().bodies[0];
    valid(&k, out);
    let want = (1.0 - PI / 4.0) * 280.0;
    let got = 6000.0 - volume(&k, out);
    assert!((got - want).abs() < 1e-6 * want, "{got} vs {want}");
}

/// A smooth transition from 2 to 4, level at both ends (slopes 0: 2 + 2(3t² − 2t³)), and one
/// through a third radius in the middle with the slopes [`smooth_slopes`] gives.
#[test]
fn a_smooth_variable_fillet_removes_its_sections() {
    let mut k = NativeKernel::new();
    let (b, edge, _) = box_and_edge(&mut k);
    let level = FilletLaw {
        edge,
        radii: vec![(0.0, 2.0), (1.0, 4.0)],
    };
    let flat = vec![0.0, 0.0];
    let r = |t: f64| 2.0 + 2.0 * (3.0 * t * t - 2.0 * t * t * t);
    assert!((level.radius_at_smooth(&flat, 0.3) - r(0.3)).abs() < 1e-12);
    let out = k
        .fillet_variable_smooth(b, &[level], &[flat], true)
        .unwrap()
        .bodies[0];
    valid(&k, out);
    let want = removed_straight(&r, L);
    let got = 6000.0 - volume(&k, out);
    assert!((got - want).abs() < 1e-6 * want, "{got} vs {want}");

    let pts = vec![(0.0, 2.0), (0.4, 3.5), (1.0, 2.5)];
    let slopes = smooth_slopes(&pts, false);
    let three = FilletLaw { edge, radii: pts };
    let out = k
        .fillet_variable_smooth(
            b,
            std::slice::from_ref(&three),
            std::slice::from_ref(&slopes),
            true,
        )
        .unwrap()
        .bodies[0];
    valid(&k, out);
    let want = removed_straight(&|t| three.radius_at_smooth(&slopes, t), L);
    let got = 6000.0 - volume(&k, out);
    assert!((got - want).abs() < 1e-6 * want, "{got} vs {want}");
    // Smooth through its points, and more than the straight transition removes there (the
    // spline bulges above the chords of a law that rises and falls).
    let straight = removed_straight(
        &|t| FilletLaw::linear(edge, three.radii.clone()).radius_at(t),
        L,
    );
    assert!(got > straight, "{got} vs {straight}");
}

/// A cylinder's top edge (closed) with a periodic smooth law, 2 → 3 → 2 round it: Pappus.
#[test]
fn a_variable_fillet_round_a_closed_edge() {
    let mut k = NativeKernel::new();
    let big = 10.0;
    let circle = Curve2::Arc {
        center: Point2::new(0.0, 0.0),
        radius: big,
        start_angle: 0.0,
        sweep: 2.0 * PI,
        source: None,
    };
    let b = prism(&mut k, vec![circle], 10.0);
    let v0 = volume(&k, b);
    let top = k
        .edges(b)
        .unwrap()
        .into_iter()
        .find(|e| e.mid.z > 9.0)
        .expect("the top edge");
    let pts = vec![(0.0, 2.0), (0.5, 3.0), (1.0, 2.0)];
    let slopes = smooth_slopes(&pts, true);
    let law = FilletLaw {
        edge: top.id,
        radii: pts,
    };
    let out = k
        .fillet_variable_smooth(
            b,
            std::slice::from_ref(&law),
            std::slice::from_ref(&slopes),
            true,
        )
        .unwrap()
        .bodies[0];
    valid(&k, out);
    let want = removed_round(&|t| law.radius_at_smooth(&slopes, t), 2.0 * PI * big, big);
    let got = v0 - volume(&k, out);
    assert!((got - want).abs() < 1e-6 * want, "{got} vs {want}");
}

/// A stadium's top loop (two lines, two half circles: one tangent chain) with radii 2 and 3 at
/// its vertices in turn, the law smooth through them all round the chain: each edge's law is
/// given the chain's slope at its vertices, so the radius runs on C1 from edge to edge.
#[test]
fn a_smooth_variable_fillet_along_a_tangent_chain() {
    let mut k = NativeKernel::new();
    let (half, big, h) = (10.0, 5.0, 10.0);
    let arc = |cx: f64, a0: f64| Curve2::Arc {
        center: Point2::new(cx, 0.0),
        radius: big,
        start_angle: a0,
        sweep: PI,
        source: None,
    };
    let b = prism(
        &mut k,
        vec![
            line((-half, -big), (half, -big)),
            arc(half, -PI / 2.0),
            line((half, big), (-half, big)),
            arc(-half, PI / 2.0),
        ],
        h,
    );
    let v0 = volume(&k, b);
    // The chain's vertices in order round it, and their radii.
    let verts = [
        (Point3::new(half, -big, h), 2.0),
        (Point3::new(half, big, h), 3.0),
        (Point3::new(-half, big, h), 2.0),
        (Point3::new(-half, -big, h), 3.0),
    ];
    let edges: Vec<EdgeInfo> = k
        .edges(b)
        .unwrap()
        .into_iter()
        .filter(|e| e.mid.z > h - 1e-6)
        .collect();
    assert_eq!(edges.len(), 4);
    let near = |p: &Point3<f64>, q: &Point3<f64>| (p - q).norm() < 1e-6;
    // The chain's stations by length: each vertex, and the first again.
    let mut stations = vec![(0.0, verts[0].1)];
    let mut order = Vec::new();
    for i in 0..4 {
        let (a, c) = (&verts[i].0, &verts[(i + 1) % 4].0);
        let e = edges
            .iter()
            .find(|e| near(&e.start, a) && near(&e.end, c) || near(&e.start, c) && near(&e.end, a))
            .expect("an edge between the vertices");
        let forward = near(&e.start, a);
        order.push((e.clone(), forward));
        stations.push((stations[i].0 + e.length, verts[(i + 1) % 4].1));
    }
    let slopes = smooth_slopes(&stations, true);
    let mut laws = Vec::new();
    let mut law_slopes = Vec::new();
    let mut want = 0.0;
    for (i, (e, forward)) in order.iter().enumerate() {
        let (ra, rc) = (stations[i].1, stations[i + 1].1);
        let (ma, mc) = (slopes[i] * e.length, slopes[i + 1] * e.length);
        let (law, d) = if *forward {
            (
                FilletLaw {
                    edge: e.id,
                    radii: vec![(0.0, ra), (1.0, rc)],
                },
                vec![ma, mc],
            )
        } else {
            (
                FilletLaw {
                    edge: e.id,
                    radii: vec![(0.0, rc), (1.0, ra)],
                },
                vec![-mc, -ma],
            )
        };
        let r = |t: f64| law.radius_at_smooth(&d, t);
        want += if i % 2 == 0 {
            removed_round(&r, e.length, big)
        } else {
            removed_straight(&r, e.length)
        };
        laws.push(law);
        law_slopes.push(d);
    }
    let out = k
        .fillet_variable_smooth(b, &laws, &law_slopes, true)
        .unwrap()
        .bodies[0];
    valid(&k, out);
    let got = v0 - volume(&k, out);
    // (A changing radius's strips are B-splines fitted to 1e-6 of the size round the half
    // circles: 7e-6 of what is removed here, a straight transition's too; constant, exact.)
    assert!((got - want).abs() < 2e-5 * want, "{got} vs {want}");
}

/// [`smooth_slopes`]: two stations make the straight transition; points on a line keep its
/// slope; a turning point is level; a closed chain's ends agree.
#[test]
fn smooth_slopes_follow_their_points() {
    assert_eq!(
        smooth_slopes(&[(0.0, 1.0), (2.0, 3.0)], false),
        vec![1.0, 1.0]
    );
    let on_line = smooth_slopes(&[(0.0, 1.0), (1.0, 1.5), (3.0, 2.5)], false);
    assert!(
        on_line.iter().all(|m| (m - 0.5).abs() < 1e-12),
        "{on_line:?}"
    );
    let peak = smooth_slopes(&[(0.0, 1.0), (1.0, 2.0), (2.0, 1.0)], false);
    assert_eq!(peak[1], 0.0);
    let closed = smooth_slopes(&[(0.0, 1.0), (1.0, 2.0), (3.0, 3.0), (4.0, 1.0)], true);
    assert_eq!(closed[0], closed[3]);
}
