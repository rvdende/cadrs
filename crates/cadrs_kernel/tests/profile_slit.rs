//! A region whose outline runs a curve both ways (a slit: a line joining a loop inside it to its
//! outline, as a sketch draws one) extrudes as the region with a hole, with no faces along the
//! slit, and a block filling the hole's bottom unites with it into one body (babyproof's lever
//! in the Onshape corpus: the slit's edge was used by four faces, and the union failed).

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::native::topo::CheckLevel;
use cadrs_kernel::*;
use nalgebra::Point2;

fn lines(pts: &[(f64, f64)]) -> Loop {
    Loop {
        curves: (0..pts.len())
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                Curve2::Line {
                    a: Point2::new(a.0, a.1),
                    b: Point2::new(b.0, b.1),
                    source: None,
                }
            })
            .collect(),
    }
}

fn extrude(k: &mut NativeKernel, outer: Loop, h: f64) -> BodyId {
    let region = Region {
        outer,
        holes: vec![],
        source: None,
    };
    k.extrude(&Profile::new(Plane::top(), vec![region]), Extent::Blind(h))
        .unwrap()
        .bodies[0]
}

#[test]
fn a_slit_bounds_no_face_and_the_body_unites() {
    let mut k = NativeKernel::new();
    // The square 0..10 less the square 3..7, joined by the slit x = 5 from y = 0 to y = 3: the
    // outline runs up the slit, round the inner square clockwise and back down.
    let slit = lines(&[
        (0.0, 0.0),
        (5.0, 0.0),
        (5.0, 3.0),
        (3.0, 3.0),
        (3.0, 7.0),
        (7.0, 7.0),
        (7.0, 3.0),
        (5.0, 3.0),
        (5.0, 0.0),
        (10.0, 0.0),
        (10.0, 10.0),
        (0.0, 10.0),
    ]);
    let ring = extrude(&mut k, slit, 4.0);
    let issues = k.get(ring).unwrap().check_with(CheckLevel::Full);
    assert!(issues.is_empty(), "invalid body: {issues:?}");
    let m = k.mass_properties(ring).unwrap();
    assert!((m.volume - 84.0 * 4.0).abs() < 1e-9, "volume {}", m.volume);
    // Five sides outside and five in the hole (the bottom lines are two curves each, meeting
    // at the slit), two caps: none along the slit (it made two more).
    let n = k.faces(ring).unwrap().len();
    assert_eq!(n, 12, "no faces along the slit, not {n}");
    // The hole's bottom, filled 1 mm deep: touches the hole's four sides.
    let plug = extrude(
        &mut k,
        lines(&[(3.0, 3.0), (7.0, 3.0), (7.0, 7.0), (3.0, 7.0)]),
        1.0,
    );
    let out = k.boolean(BoolOp::Union, ring, &[plug]).unwrap();
    assert_eq!(out.bodies.len(), 1, "one body");
    let b = out.bodies[0];
    let issues = k.get(b).unwrap().check_with(CheckLevel::Full);
    assert!(issues.is_empty(), "invalid body: {issues:?}");
    let m = k.mass_properties(b).unwrap();
    assert!(
        (m.volume - (84.0 * 4.0 + 16.0)).abs() < 1e-9,
        "volume {}",
        m.volume
    );
}
