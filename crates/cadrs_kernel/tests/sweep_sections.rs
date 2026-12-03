//! Sweeps through sections ([`Kernel::sweep_sections`]): the profile becomes each section where
//! it lies along the path.

use std::f64::consts::PI;

use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Vector3};

fn circle_profile(plane: Plane, centre: Point2<f64>, r: f64) -> Profile {
    Profile::new(
        plane,
        vec![Region {
            outer: Loop {
                curves: vec![Curve2::Circle {
                    center: centre,
                    radius: r,
                    source: None,
                }],
            },
            holes: vec![],
            source: Some(1),
        }],
    )
}

fn square_profile(plane: Plane, half: f64) -> Profile {
    let c = [(-half, -half), (half, -half), (half, half), (-half, half)];
    let curves = (0..4)
        .map(|i| Curve2::Line {
            a: Point2::new(c[i].0, c[i].1),
            b: Point2::new(c[(i + 1) % 4].0, c[(i + 1) % 4].1),
            source: None,
        })
        .collect();
    Profile::new(
        plane,
        vec![Region {
            outer: Loop { curves },
            holes: vec![],
            source: Some(1),
        }],
    )
}

fn level(z: f64) -> Plane {
    Plane {
        origin: Point3::new(0.0, 0.0, z),
        ..Plane::top()
    }
}

fn up(len: f64) -> Vec<PathCurve> {
    vec![PathCurve::Sketch {
        // (x along X, y up Z)
        plane: Plane {
            origin: Point3::origin(),
            x_dir: Vector3::x_axis(),
            normal: -Vector3::y_axis(),
        },
        curve: Curve2::Line {
            a: Point2::new(0.0, 0.0),
            b: Point2::new(0.0, len),
            source: None,
        },
    }]
}

fn spec(path: Vec<PathCurve>, control: SweepControl) -> SweepSpec {
    SweepSpec {
        body: BodyKind::Solid,
        path,
        control,
        corners: Default::default(),
        faces: vec![],
    }
}

fn volume(k: &DefaultKernel, r: &OpResult) -> f64 {
    k.mass_properties(r.bodies[0]).unwrap().volume
}

/// A circle of radius 2 through one of radius 3 20 above it: the frustum π·h·(r₀² + r₀r₁ + r₁²)/3.
#[test]
fn a_circle_to_a_larger_circle_up_a_line_is_a_frustum() {
    let mut k = DefaultKernel::new();
    let r = k
        .sweep_sections(
            &circle_profile(level(0.0), Point2::origin(), 2.0),
            &spec(up(20.0), SweepControl::None),
            &[circle_profile(level(20.0), Point2::origin(), 3.0)],
        )
        .unwrap();
    let want = PI * 20.0 * (4.0 + 6.0 + 9.0) / 3.0;
    let v = volume(&k, &r);
    assert!((v - want).abs() < 1e-4 * want, "{v} against {want}");
}

/// Along a quarter circle of radius 20, a circle of radius 2 at its start and 3 at its end: the
/// section stays centred on the path, so the volume is ∫πr² ds, r running evenly along the
/// path's length L: πL(r₀² + r₀r₁ + r₁²)/3.
#[test]
fn a_circle_grows_round_a_bend() {
    let mut k = DefaultKernel::new();
    let path = vec![PathCurve::Sketch {
        plane: Plane::top(),
        curve: Curve2::Arc {
            center: Point2::new(20.0, 0.0),
            radius: 20.0,
            start_angle: PI,
            sweep: -PI / 2.0,
            source: None,
        },
    }];
    // At the start (the origin, leaving along +Y) and the end (20, 20, leaving along +X).
    let start = Plane {
        origin: Point3::origin(),
        x_dir: Vector3::x_axis(),
        normal: Vector3::y_axis(),
    };
    let end = Plane {
        origin: Point3::new(20.0, 20.0, 0.0),
        x_dir: Vector3::y_axis(),
        normal: Vector3::x_axis(),
    };
    let r = k
        .sweep_sections(
            &circle_profile(start, Point2::origin(), 2.0),
            &spec(path, SweepControl::None),
            &[circle_profile(end, Point2::origin(), 3.0)],
        )
        .unwrap();
    let l = PI / 2.0 * 20.0;
    let want = PI * l * (4.0 + 6.0 + 9.0) / 3.0;
    let v = volume(&k, &r);
    assert!((v - want).abs() < 1e-4 * want, "{v} against {want}");
}

/// A square through a larger square turned 45° (a section drawn from another corner): each
/// section a square, the ends their own size.
#[test]
fn a_square_through_a_turned_larger_square() {
    let mut k = DefaultKernel::new();
    let small = square_profile(level(0.0), 2.0);
    let mut big = square_profile(level(10.0), 3.0);
    // Turned 45° in its plane: the same square drawn about a turned x axis.
    big.plane.x_dir = nalgebra::Unit::new_normalize(Vector3::new(1.0, 1.0, 0.0));
    let r = k
        .sweep_sections(&small, &spec(up(10.0), SweepControl::None), &[big])
        .unwrap();
    let v = volume(&k, &r);
    // Between the frustum of the unturned squares and the prism of the larger one.
    assert!(v > 16.0 * 10.0 && v < 36.0 * 10.0, "{v}");
    assert_eq!(k.solid_count(r.bodies[0]).unwrap(), 1);
}

/// A section that is no scaled copy of the profile is refused, not built wrong.
#[test]
fn a_section_of_another_shape_is_refused() {
    let mut k = DefaultKernel::new();
    let e = k.sweep_sections(
        &circle_profile(level(0.0), Point2::origin(), 2.0),
        &spec(up(10.0), SweepControl::None),
        &[square_profile(level(10.0), 2.0)],
    );
    assert!(e.is_err());
}
