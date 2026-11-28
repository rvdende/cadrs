//! Dome (SolidWorks' Dome) measured exactly: a spherical cap of height h on a circle of radius a
//! adds πh²(3R − h)/3 (R = (a² + h²)/2h), half an ellipsoid (2/3)πa²h; the radial dome (each
//! boundary point to the apex along a quarter ellipse) adds (2/3)·area·h on any face, since its
//! volume is h∫sin²θ cos θ dθ · ∮|(b − c) × db| = (2/3)·h·A; the continuous dome on a 20 square
//! adds h·(∫x(20 − x)dx)²/10⁴. An indent takes the same away.

use std::f64::consts::PI;

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::*;
use nalgebra::Point2;

fn prism(k: &mut NativeKernel, outer: Vec<Curve2>, holes: Vec<Vec<Curve2>>, h: f64) -> BodyId {
    k.extrude(
        &Profile::new(
            Plane::top(),
            vec![Region {
                outer: Loop { curves: outer },
                holes: holes.into_iter().map(|curves| Loop { curves }).collect(),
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

fn polygon(pts: &[(f64, f64)]) -> Vec<Curve2> {
    (0..pts.len())
        .map(|i| line(pts[i], pts[(i + 1) % pts.len()]))
        .collect()
}

fn circle(cx: f64, cy: f64, r: f64) -> Vec<Curve2> {
    vec![Curve2::Arc {
        center: Point2::new(cx, cy),
        radius: r,
        start_angle: 0.0,
        sweep: 2.0 * PI,
        source: None,
    }]
}

fn volume(k: &NativeKernel, b: BodyId) -> f64 {
    k.mass_properties(b).unwrap().volume
}

fn valid(k: &NativeKernel, b: BodyId) {
    let issues = k.get(b).unwrap().check();
    assert!(issues.is_empty(), "{issues:?}");
}

/// The flat face whose centroid is at height `z` (the top).
fn top(k: &NativeKernel, b: BodyId, z: f64) -> FaceId {
    k.faces(b)
        .unwrap()
        .into_iter()
        .find(|f| f.kind == SurfaceKind::Plane && (f.center.z - z).abs() < 1e-9)
        .expect("the top face")
        .id
}

fn spec(face: FaceId, height: f64) -> DomeSpec {
    DomeSpec {
        faces: vec![face],
        height,
        reverse: false,
        elliptical: false,
        continuous: false,
    }
}

#[track_caller]
fn close(got: f64, want: f64) {
    assert!(
        (got - want).abs() <= 1e-6 * want.abs().max(1.0),
        "{got} vs {want}"
    );
}

/// A dome on a 10-radius cylinder's top: the spherical cap of height 4 (a sphere of radius
/// 14.5), up and sunk in; elliptical, half the ellipsoid of semi-axes 10 and 4.
#[test]
fn a_dome_on_a_circle_is_a_spherical_cap_or_half_an_ellipsoid() {
    let mut k = NativeKernel::new();
    let b = prism(&mut k, circle(0.0, 0.0, 10.0), vec![], 10.0);
    let v0 = volume(&k, b);
    let f = top(&k, b, 10.0);
    let (a, h) = (10.0, 4.0);
    let r = (a * a + h * h) / (2.0 * h);
    let cap = PI * h * h * (3.0 * r - h) / 3.0;
    let up = k.dome(b, &spec(f, h)).unwrap().bodies[0];
    valid(&k, up);
    close(volume(&k, up) - v0, cap);
    let faces = k.faces(up).unwrap();
    let sphere = faces
        .iter()
        .find(|f| f.kind == SurfaceKind::Sphere)
        .expect("a sphere");
    assert!((sphere.radius.unwrap() - r).abs() < 1e-9);
    let bb = k.bounding_box(up).unwrap();
    assert!((bb.max.z - 14.0).abs() < 1e-6, "{:?}", bb.max);

    let down = k
        .dome(
            b,
            &DomeSpec {
                reverse: true,
                ..spec(f, h)
            },
        )
        .unwrap()
        .bodies[0];
    valid(&k, down);
    close(v0 - volume(&k, down), cap);

    let ell = k
        .dome(
            b,
            &DomeSpec {
                elliptical: true,
                ..spec(f, h)
            },
        )
        .unwrap()
        .bodies[0];
    valid(&k, ell);
    close(volume(&k, ell) - v0, 2.0 / 3.0 * PI * a * a * h);
    // Higher than the radius: more than a hemisphere, still the sphere through the circle.
    let tall = k.dome(b, &spec(f, 15.0)).unwrap().bodies[0];
    valid(&k, tall);
    let r = (a * a + 225.0) / 30.0;
    close(
        volume(&k, tall) - v0,
        PI * 225.0 * (3.0 * r - 15.0) / 3.0,
    );
}

/// The radial dome on a square, a slot and a triangle adds (2/3)·area·h; sunk in, takes it.
#[test]
fn a_radial_dome_adds_two_thirds_of_its_prism() {
    let mut k = NativeKernel::new();
    let square = prism(
        &mut k,
        polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]),
        vec![],
        10.0,
    );
    let slot = prism(
        &mut k,
        vec![
            line((-10.0, -5.0), (10.0, -5.0)),
            Curve2::Arc {
                center: Point2::new(10.0, 0.0),
                radius: 5.0,
                start_angle: -PI / 2.0,
                sweep: PI,
                source: None,
            },
            line((10.0, 5.0), (-10.0, 5.0)),
            Curve2::Arc {
                center: Point2::new(-10.0, 0.0),
                radius: 5.0,
                start_angle: PI / 2.0,
                sweep: PI,
                source: None,
            },
        ],
        vec![],
        10.0,
    );
    let tri = prism(
        &mut k,
        polygon(&[(0.0, 0.0), (30.0, 0.0), (5.0, 20.0)]),
        vec![],
        10.0,
    );
    for (b, area) in [(square, 400.0), (slot, 200.0 + 25.0 * PI), (tri, 300.0)] {
        let v0 = volume(&k, b);
        let f = top(&k, b, 10.0);
        let up = k.dome(b, &spec(f, 3.0)).unwrap().bodies[0];
        valid(&k, up);
        close(volume(&k, up) - v0, 2.0 / 3.0 * area * 3.0);
        let bb = k.bounding_box(up).unwrap();
        assert!((bb.max.z - 13.0).abs() < 1e-6, "{:?}", bb.max);
        let down = k
            .dome(
                b,
                &DomeSpec {
                    reverse: true,
                    ..spec(f, 3.0)
                },
            )
            .unwrap()
            .bodies[0];
        valid(&k, down);
        close(v0 - volume(&k, down), 2.0 / 3.0 * area * 3.0);
    }
}

/// The continuous dome on a 20 square, 3 high: the height is 3·x(20 − x)·y(20 − y)/10⁴, adding
/// 3·(4000/3)²/10⁴ = 1600/3; on a regular hexagon its apex sits at the centre.
#[test]
fn a_continuous_dome_is_the_product_of_the_side_distances() {
    let mut k = NativeKernel::new();
    let b = prism(
        &mut k,
        polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]),
        vec![],
        10.0,
    );
    let v0 = volume(&k, b);
    let f = top(&k, b, 10.0);
    let smooth = DomeSpec {
        continuous: true,
        ..spec(f, 3.0)
    };
    let up = k.dome(b, &smooth).unwrap().bodies[0];
    valid(&k, up);
    close(volume(&k, up) - v0, 1600.0 / 3.0);
    let bb = k.bounding_box(up).unwrap();
    assert!((bb.max.z - 13.0).abs() < 1e-6, "{:?}", bb.max);
    let down = k
        .dome(
            b,
            &DomeSpec {
                reverse: true,
                ..smooth.clone()
            },
        )
        .unwrap()
        .bodies[0];
    valid(&k, down);
    close(v0 - volume(&k, down), 1600.0 / 3.0);
    // A regular hexagon of circumradius 10 (a split side among its edges: two collinear
    // halves are one side): z = 3 at its centre.
    let mut pts: Vec<(f64, f64)> = (0..6)
        .map(|i| {
            let a = PI / 3.0 * i as f64;
            (10.0 * a.cos(), 10.0 * a.sin())
        })
        .collect();
    pts.insert(1, (7.5, 0.5 * 10.0 * (PI / 3.0).sin()));
    let hex = prism(&mut k, polygon(&pts), vec![], 5.0);
    let f = top(&k, hex, 5.0);
    let up = k
        .dome(
            hex,
            &DomeSpec {
                continuous: true,
                ..spec(f, 3.0)
            },
        )
        .unwrap()
        .bodies[0];
    valid(&k, up);
    let bb = k.bounding_box(up).unwrap();
    assert!((bb.max.z - 8.0).abs() < 1e-6, "{:?}", bb.max);
}

/// Refused: an indent deeper than the part, a curved face, a face with a hole, a continuous
/// dome on a face with an arc, a non-positive height.
#[test]
fn a_dome_that_cannot_be_is_refused() {
    let mut k = NativeKernel::new();
    let b = prism(
        &mut k,
        polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]),
        vec![],
        10.0,
    );
    let f = top(&k, b, 10.0);
    for continuous in [false, true] {
        let deep = DomeSpec {
            reverse: true,
            continuous,
            ..spec(f, 12.0)
        };
        assert!(k.dome(b, &deep).is_err());
    }
    assert!(k.dome(b, &spec(f, 0.0)).is_err());
    let cyl = prism(&mut k, circle(0.0, 0.0, 10.0), vec![], 10.0);
    let side = k
        .faces(cyl)
        .unwrap()
        .into_iter()
        .find(|f| f.kind == SurfaceKind::Cylinder)
        .unwrap()
        .id;
    assert!(k.dome(cyl, &spec(side, 2.0)).is_err());
    let holed = prism(
        &mut k,
        polygon(&[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]),
        vec![circle(10.0, 10.0, 3.0)],
        10.0,
    );
    let f = top(&k, holed, 10.0);
    assert!(k.dome(holed, &spec(f, 2.0)).is_err());
    let f = top(&k, cyl, 10.0);
    // (On a circle `continuous` has no say: the spherical cap.)
    assert!(
        k.dome(
            cyl,
            &DomeSpec {
                continuous: true,
                ..spec(f, 2.0)
            }
        )
        .is_ok()
    );
}
