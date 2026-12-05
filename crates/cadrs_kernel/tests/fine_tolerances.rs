//! Sessions that model finer than the default merge distance ([`Tolerances`]), as a part with
//! features under a micron needs. The merge distance is one for the process, which is why these
//! tests are a program of their own.

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::native::tol::Tolerances;
use cadrs_kernel::native::topo::CheckLevel;
use cadrs_kernel::*;
use nalgebra::Point2;

/// The rectangle from `min` to `max` on Top, extruded by `h`.
fn block(k: &mut NativeKernel, min: (f64, f64), max: (f64, f64), h: f64) -> BodyId {
    let pts = [min, (max.0, min.1), max, (min.0, max.1)];
    let curves = (0..4)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % 4]);
            Curve2::Line {
                a: Point2::new(a.0, a.1),
                b: Point2::new(b.0, b.1),
                source: None,
            }
        })
        .collect();
    let region = Region {
        outer: Loop { curves },
        holes: vec![],
        source: None,
    };
    k.extrude(&Profile::new(Plane::top(), vec![region]), Extent::Blind(h))
        .unwrap()
        .bodies[0]
}

/// brep-bench's tangent/hairline-slot: a saw cut a millionth wide. Its outline's long sides are
/// two pieces, not one run both ways (a slit), which the profile merge took them for within its
/// join distance of 1e-5 and refused the outline.
#[test]
fn a_hairline_slot_is_no_slit() {
    let w = 1e-6;
    let mut k = NativeKernel::new();
    k.set_tolerances(Tolerances {
        confusion: 1e-9,
        point: 1e-8,
        retries: [1e-7, 1e-6],
    })
    .unwrap();
    let cube = block(&mut k, (0.0, 0.0), (10.0, 10.0), 10.0);
    let saw = block(&mut k, (5.0, -1.0), (5.0 + w, 11.0), 5.0);
    let m = k.mass_properties(saw).unwrap();
    assert!(
        (m.volume - 60.0 * w).abs() < 1e-12,
        "saw volume {}",
        m.volume
    );
    let out = k.boolean(BoolOp::Subtract, cube, &[saw]).unwrap().bodies[0];
    let issues = k.get(out).unwrap().check_with(CheckLevel::Full);
    assert!(issues.is_empty(), "invalid body: {issues:?}");
    let m = k.mass_properties(out).unwrap();
    assert!(
        (m.volume - (1000.0 - 50.0 * w)).abs() < 1e-9,
        "volume {}",
        m.volume
    );
}
