//! Onshape's rules ([`KernelRules::Onshape`]): where Onshape's features do more than another
//! kernel's operations. One for the process, which is why these tests are a program of their
//! own.

use cadrs_kernel::native::NativeKernel;
use cadrs_kernel::native::tol::KernelRules;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Unit, Vector3};

/// A surface sweep of an open profile round a closed path with sharp corners (a stadium of
/// two lines and two arcs about the centre, which meet the lines at an angle): by Onshape's
/// rules one sheet, joined at each corner where the pieces meet (the profile lies inside every
/// turn), whose two open rims each go once round.
#[test]
fn surface_sweep_joined_at_sharp_corners() {
    let mut k = NativeKernel::new();
    k.set_rules(KernelRules::Onshape).unwrap();
    let (x, r) = (17.5f64, 25.0f64);
    let y = (r * r - x * x).sqrt();
    let top = Plane::top();
    let p = |a: f64, b: f64| Point2::new(a, b);
    let line = |a, b| PathCurve::Sketch {
        plane: top,
        curve: Curve2::Line { a, b, source: None },
    };
    let arc = |from: f64, sweep: f64| PathCurve::Sketch {
        plane: top,
        curve: Curve2::Arc {
            center: p(0.0, 0.0),
            radius: r,
            start_angle: from,
            sweep,
            source: None,
        },
    };
    let a0 = y.atan2(x);
    let path = vec![
        line(p(x, y), p(x, -y)),
        arc(-a0, -(std::f64::consts::PI - 2.0 * a0)),
        line(p(-x, -y), p(-x, y)),
        arc(
            std::f64::consts::PI - a0,
            -(std::f64::consts::PI - 2.0 * a0),
        ),
    ];
    // The profile on the plane y = 0 (its normal −y): a quarter circle of radius 3 inside the
    // line x = 17.5, from (17.5, 0) up to (14.5, 3) (x across, z up).
    let plane = Plane {
        origin: Point3::origin(),
        x_dir: Unit::new_normalize(Vector3::x()),
        normal: Unit::new_normalize(-Vector3::y()),
    };
    let profile = Profile {
        plane,
        regions: vec![],
        chains: vec![Chain {
            curves: vec![Curve2::Arc {
                center: p(14.5, 0.0),
                radius: 3.0,
                start_angle: 0.0,
                sweep: std::f64::consts::FRAC_PI_2,
                source: Some(7),
            }],
            source: Some(1),
        }],
    };
    let spec = SweepSpec {
        body: BodyKind::Surface,
        path,
        control: SweepControl::None,
        corners: Default::default(),
        faces: vec![],
    };
    let r = k.sweep_with(&profile, &spec).unwrap();
    assert_eq!(r.bodies.len(), 1);
    let edges = k.edges(r.bodies[0]).unwrap();
    // Every edge but the rims is between two faces: the rims are the open edges, two loops.
    let open: Vec<_> = edges
        .iter()
        .filter(|e| e.faces.iter().filter(|f| f.is_some()).count() == 1)
        .collect();
    let near = |a: Point3<f64>, b: Point3<f64>| (a - b).norm() < 1e-6;
    let mut loops = 0;
    let mut left: Vec<_> = open.clone();
    while let Some(first) = left.pop() {
        loops += 1;
        let (start, mut at) = (first.start, first.end);
        while !near(at, start) {
            let i = left
                .iter()
                .position(|e| near(e.start, at) || near(e.end, at))
                .expect("the rim goes on");
            let e = left.remove(i);
            at = if near(e.start, at) { e.end } else { e.start };
        }
    }
    assert_eq!(loops, 2, "{} open edges", open.len());
}

/// CADEvolve 5032: a slot whose flat ends are tangent to two holes leaves the material either
/// side of it touching along the tangent lines only. Parasolid makes each side a solid of its
/// own; the pinched solid held both.
#[test]
fn a_solid_pinched_along_a_tangent_line_is_two() {
    let mut k = NativeKernel::new();
    k.set_rules(KernelRules::Onshape).unwrap();
    let block = |min: [f64; 3], max: [f64; 3]| Primitive::Box {
        min: Point3::from(min),
        max: Point3::from(max),
    };
    let hole = |x: f64| Primitive::Cylinder {
        base: Point3::new(x, 0.0, -1.0),
        axis: Vector3::z_axis(),
        radius: 2.5,
        height: 4.0,
    };
    let mut make = |p: Primitive| k.primitive(&p).unwrap().bodies[0];
    let strip = make(block([-12.0, -1.5, 0.0], [12.0, 1.5, 2.0]));
    let holes = [make(hole(-7.5)), make(hole(7.5))];
    let slot = make(block([-5.0, -0.5, -1.0], [5.0, 0.5, 3.0]));
    let holed = k.boolean(BoolOp::Subtract, strip, &holes).unwrap().bodies[0];
    let cut = k.boolean(BoolOp::Subtract, holed, &[slot]).unwrap().bodies[0];
    let mut volumes: Vec<f64> = k
        .split_solids(cut)
        .unwrap()
        .into_iter()
        .map(|r| k.mass_properties(r.bodies[0]).unwrap().volume)
        .collect();
    volumes.sort_by(f64::total_cmp);
    // The two ends beyond the holes, and the two sides of the slot.
    assert_eq!(volumes.len(), 4, "{volumes:?}");
    assert!((volumes[0] - volumes[1]).abs() < 1e-9, "{volumes:?}");
    assert!((volumes[2] - volumes[3]).abs() < 1e-9, "{volumes:?}");
    assert!(k.edges(cut).unwrap().iter().all(|e| e.faces[1].is_some()));
}

/// CADEvolve 2257: a 5 × 2 bar's upright edges rounded a micron short of half its thickness.
/// The flat strip left between two rounds is narrower than Parasolid tells two points apart:
/// it goes, and the rounds either side of it are one half cylinder.
#[test]
fn rounds_that_all_but_meet_are_one_round() {
    let mut k = NativeKernel::new();
    k.set_rules(KernelRules::Onshape).unwrap();
    let bar = k
        .primitive(&Primitive::Box {
            min: Point3::new(0.0, 0.0, 0.0),
            max: Point3::new(5.0, 2.0, 40.0),
        })
        .unwrap()
        .bodies[0];
    let upright: Vec<EdgeId> = k
        .edges(bar)
        .unwrap()
        .into_iter()
        .filter(|e| (e.end - e.start).x.abs() < 1e-9 && (e.end - e.start).y.abs() < 1e-9)
        .map(|e| e.id)
        .collect();
    assert_eq!(upright.len(), 4);
    let r = 1.0 - 1e-6;
    let round = k.fillet(bar, &upright, r).unwrap().bodies[0];
    let faces = k.faces(round).unwrap();
    assert_eq!(faces.len(), 6);
    let want = 40.0 * (10.0 - (4.0 - std::f64::consts::PI) * r * r);
    let v = k.mass_properties(round).unwrap().volume;
    assert!((v - want).abs() < 1e-3, "{v} vs {want}");
}

/// CADEvolve 3613: a slab's every edge rounded by half its height. The rounds along the top
/// and the bottom of a wall lie on one cylinder, those at a corner on one sphere: Parasolid
/// has each as one face, four half cylinders and four quarter spheres between two flats.
#[test]
fn rounds_on_one_surface_are_one_face() {
    let mut k = NativeKernel::new();
    k.set_rules(KernelRules::Onshape).unwrap();
    let slab = k
        .primitive(&Primitive::Box {
            min: Point3::new(0.0, 0.0, 0.0),
            max: Point3::new(1.4, 1.9, 0.1),
        })
        .unwrap()
        .bodies[0];
    // (As it lies and turned out of the axes: a corner's sphere takes its poles from them.)
    let turn = nalgebra::Isometry3::new(
        Vector3::new(3.0, -2.0, 5.0),
        Vector3::new(1.0, 1.0, 0.3).normalize() * 0.7,
    );
    let turned = k.transform(slab, &turn).unwrap().bodies[0];
    for body in [slab, turned] {
        let all: Vec<EdgeId> = k.edges(body).unwrap().iter().map(|e| e.id).collect();
        let round = k.fillet(body, &all, 0.05).unwrap().bodies[0];
        let kinds: Vec<_> = k
            .faces(round)
            .unwrap()
            .iter()
            .map(|f| (f.kind, f.area))
            .collect();
        assert_eq!(kinds.len(), 10, "{kinds:?}");
    }
    // A frame: its window's corners round into quarter tori, 18 faces in all.
    let window = k
        .primitive(&Primitive::Box {
            min: Point3::new(0.2, 0.2, 0.0),
            max: Point3::new(1.2, 1.7, 0.100001),
        })
        .unwrap()
        .bodies[0];
    let frame = k.boolean(BoolOp::Subtract, slab, &[window]).unwrap().bodies[0];
    let all: Vec<EdgeId> = k.edges(frame).unwrap().iter().map(|e| e.id).collect();
    let round = k.fillet(frame, &all, 0.05).unwrap().bodies[0];
    assert_eq!(k.faces(round).unwrap().len(), 18);
    let v = k.mass_properties(round).unwrap().volume;
    assert!((v - 0.103737309).abs() < 1e-8, "{v}");
}

/// CADEvolve 1587: a lattice's node ball in the corner of its tray, tangent to the floor at
/// its pole, where the two walls cut it along meridians a third of a micron off that pole.
/// The union came back with an open shell and the ball was left out.
#[test]
fn a_ball_cut_through_its_pole_joins_a_tray_s_corner() {
    use cadrs_kernel::native::bodyio;
    let mut k = NativeKernel::new();
    k.set_rules(KernelRules::Onshape).unwrap();
    let corner = k.insert(bodyio::read(include_bytes!("data/lattice_node_corner.body")).unwrap());
    let ball = k.insert(bodyio::read(include_bytes!("data/lattice_node_ball.body")).unwrap());
    let before = k.mass_properties(corner).unwrap().volume;
    let joined = k.boolean(BoolOp::Union, corner, &[ball]).unwrap().bodies[0];
    let added = k.mass_properties(joined).unwrap().volume - before;
    // (A sixth of the ball lies between the walls, less what the struts hold of it.)
    assert!((added - 0.0215).abs() < 1e-3, "{added}");
}

/// CADEvolve 5080's rib: a wall 0.5 thick with its four upright edges rounded 0.3. The two
/// fillets on each narrow side run past one another and meet in a ridge, as Parasolid has them
/// (Onshape, 2026-12-05); the kernel refused them as too large for the face between.
#[test]
fn fillets_wider_than_the_face_between_them_cut_one_another() {
    let (w, d, h, r) = (0.5_f64, 1.0, 20.0, 0.3_f64);
    let mut k = NativeKernel::new();
    k.set_rules(KernelRules::Onshape).unwrap();
    let wall = k
        .primitive(&Primitive::Box {
            min: Point3::origin(),
            max: Point3::new(w, d, h),
        })
        .unwrap()
        .bodies[0];
    let upright: Vec<EdgeId> = k
        .edges(wall)
        .unwrap()
        .into_iter()
        .filter(|e| (e.end - e.start).cross(&Vector3::z()).norm() < 1e-9)
        .map(|e| e.id)
        .collect();
    assert_eq!(upright.len(), 4);
    let rounded = k.fillet(wall, &upright, r).unwrap().bodies[0];
    // A corner's fillet takes (1 − π/4) r²; two on a narrow side both take the strip between
    // their centres under the lower of their arcs.
    let corner = (1.0 - std::f64::consts::FRAC_PI_4) * r * r;
    let t = r - w / 2.0;
    let under = r * t - 0.5 * (t * (r * r - t * t).sqrt() + r * r * (t / r).asin());
    let section = w * d - 4.0 * corner + 2.0 * 2.0 * under;
    let v = k.mass_properties(rounded).unwrap().volume;
    assert!((v - section * h).abs() < 1e-9, "{v} vs {}", section * h);
    // Two flat sides, two ends, four fillets.
    assert_eq!(k.faces(rounded).unwrap().len(), 8);
}
