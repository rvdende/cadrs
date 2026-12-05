//! Lofts and sweeps through curves, projected curves and faces split along curves, on shapes
//! whose areas follow from a formula (derived next to each): a failure is the kernel's, not a
//! stale fixture's. Every result must also pass the full validity check.

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::native::topo::CheckLevel;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Vector3};

/// A straight line in space as a path curve.
fn line(a: [f64; 3], b: [f64; 3]) -> PathCurve {
    PathCurve::Bezier3 {
        poles: vec![Point3::from(a), Point3::from(b)],
        weights: Vec::new(),
    }
}

fn area(k: &NativeKernel, body: BodyId) -> f64 {
    k.faces(body).unwrap().iter().map(|f| f.area).sum()
}

fn valid(k: &NativeKernel, body: BodyId) {
    let issues = k.get(body).unwrap().check_with(CheckLevel::Full);
    assert!(issues.is_empty(), "{issues:?}");
}

fn loft(sections: Vec<CurveSection>, guides: Vec<Vec<PathCurve>>) -> CurveLoftSpec {
    CurveLoftSpec {
        sections,
        guides,
        start: CurveLoftEnd::default(),
        end: CurveLoftEnd::default(),
        source: 1,
    }
}

#[test]
fn a_loft_of_two_lines_is_the_ruled_rectangle() {
    // Two parallel 10 mm lines 5 apart: the rectangle between them, 10 × 5 = 50.
    let mut k = NativeKernel::new();
    let spec = loft(
        vec![
            CurveSection::Wire(vec![line([0.0, 0.0, 0.0], [10.0, 0.0, 0.0])]),
            CurveSection::Wire(vec![line([0.0, 0.0, 5.0], [10.0, 0.0, 5.0])]),
        ],
        Vec::new(),
    );
    let b = k.loft_curves(&spec).unwrap().bodies[0];
    valid(&k, b);
    assert!((area(&k, b) - 50.0).abs() < 1e-6, "{}", area(&k, b));
}

#[test]
fn a_loft_of_two_lines_in_a_plane_is_a_flat_face() {
    // A 10 mm line and a 4 mm line above its middle, 3 up: the trapezoid between them is a
    // flat face of four straight edges, (10 + 4) / 2 · 3 = 21, not a surface fitted to it.
    let mut k = NativeKernel::new();
    let spec = loft(
        vec![
            CurveSection::Wire(vec![line([0.0, 0.0, 0.0], [10.0, 0.0, 0.0])]),
            // (Drawn the other way: the loft runs it as the first.)
            CurveSection::Wire(vec![line([7.0, 0.0, 3.0], [3.0, 0.0, 3.0])]),
        ],
        Vec::new(),
    );
    let b = k.loft_curves(&spec).unwrap().bodies[0];
    valid(&k, b);
    let faces = k.faces(b).unwrap();
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].kind, SurfaceKind::Plane);
    assert_eq!(k.edges(b).unwrap().len(), 4);
    assert!((area(&k, b) - 21.0).abs() < 1e-9, "{}", area(&k, b));
    // A line lofted to a point in its plane: the triangle, 10 · 3 / 2.
    let spec = loft(
        vec![
            CurveSection::Wire(vec![line([0.0, 0.0, 0.0], [10.0, 0.0, 0.0])]),
            CurveSection::Point(Point3::new(5.0, 0.0, 3.0)),
        ],
        Vec::new(),
    );
    let b = k.loft_curves(&spec).unwrap().bodies[0];
    valid(&k, b);
    let faces = k.faces(b).unwrap();
    assert_eq!((faces.len(), faces[0].kind), (1, SurfaceKind::Plane));
    assert_eq!(k.edges(b).unwrap().len(), 3);
    assert!((area(&k, b) - 15.0).abs() < 1e-9, "{}", area(&k, b));
}

#[test]
fn a_loft_of_two_skew_lines_stays_the_ruled_surface() {
    // Two 10 mm lines 5 apart, the upper turned a quarter turn about the axis between their
    // middles: no plane holds both, and the loft is the doubly ruled surface between them.
    let mut k = NativeKernel::new();
    let spec = loft(
        vec![
            CurveSection::Wire(vec![line([-5.0, 0.0, 0.0], [5.0, 0.0, 0.0])]),
            CurveSection::Wire(vec![line([0.0, -5.0, 5.0], [0.0, 5.0, 5.0])]),
        ],
        Vec::new(),
    );
    let b = k.loft_curves(&spec).unwrap().bodies[0];
    valid(&k, b);
    let faces = k.faces(b).unwrap();
    assert_eq!((faces.len(), faces[0].kind), (1, SurfaceKind::Other));
}

#[test]
fn two_lines_meeting_in_a_point_and_a_guide_make_the_triangle() {
    // Two profiles from (10, 0, 0) and (0, 10, 0) to the origin, a guide joining their free
    // ends: the Coons patch of three straight lines in a plane is the flat triangle, 10 · 10 / 2.
    let mut k = NativeKernel::new();
    let spec = loft(
        vec![
            CurveSection::Wire(vec![line([10.0, 0.0, 0.0], [0.0, 0.0, 0.0])]),
            CurveSection::Wire(vec![line([0.0, 10.0, 0.0], [0.0, 0.0, 0.0])]),
        ],
        vec![vec![line([10.0, 0.0, 0.0], [0.0, 10.0, 0.0])]],
    );
    let b = k.loft_curves(&spec).unwrap().bodies[0];
    valid(&k, b);
    assert!((area(&k, b) - 50.0).abs() < 1e-6, "{}", area(&k, b));
    // Every point of it lies in the plane z = 0.
    let bb = k.bounding_box(b).unwrap();
    assert!(bb.min.z.abs() < 1e-9 && bb.max.z.abs() < 1e-9, "{bb:?}");
}

#[test]
fn one_guide_turns_a_profile_drawn_the_other_way() {
    // The triangle above with its second profile drawn from the origin out: one guide gives no
    // pair of guides to order, so where it meets the profiles (the first's start, the second's
    // end) says the second runs the other way. The same flat triangle, 50.
    let mut k = NativeKernel::new();
    let spec = loft(
        vec![
            CurveSection::Wire(vec![line([10.0, 0.0, 0.0], [0.0, 0.0, 0.0])]),
            CurveSection::Wire(vec![line([0.0, 0.0, 0.0], [0.0, 10.0, 0.0])]),
        ],
        vec![vec![line([10.0, 0.0, 0.0], [0.0, 10.0, 0.0])]],
    );
    let b = k.loft_curves(&spec).unwrap().bodies[0];
    valid(&k, b);
    assert!((area(&k, b) - 50.0).abs() < 1e-6, "{}", area(&k, b));
}

#[test]
fn a_line_swept_along_a_line_is_a_rectangle() {
    // A 4 mm line swept 7 mm along a line square to it, keeping its orientation: 4 × 7 = 28.
    let mut k = NativeKernel::new();
    let spec = CurveSweepSpec {
        profile: vec![line([0.0, 0.0, 0.0], [0.0, 0.0, 4.0])],
        path: vec![line([0.0, 0.0, 0.0], [7.0, 0.0, 0.0])],
        frame: SweepFrame::KeepOrientation,
        source: 1,
    };
    let b = k.sweep_curves(&spec).unwrap().bodies[0];
    valid(&k, b);
    assert!((area(&k, b) - 28.0).abs() < 1e-6, "{}", area(&k, b));
}

/// A 10 × 10 square sheet in the plane z = 0, corner at the origin (the Fill of its sides).
fn square(k: &mut NativeKernel) -> BodyId {
    let c = [
        Point2::new(0.0, 0.0),
        Point2::new(10.0, 0.0),
        Point2::new(10.0, 10.0),
        Point2::new(0.0, 10.0),
    ];
    let spec = FillSpec {
        curves: (0..4)
            .map(|i| FillCurve::Sketch {
                plane: Plane::top(),
                curve: Curve2::Line {
                    a: c[i],
                    b: c[(i + 1) % 4],
                    source: None,
                },
            })
            .collect(),
        source: 1,
    };
    k.fill(&spec).unwrap().bodies[0]
}

#[test]
fn a_curve_projected_onto_a_plane_lands_on_it() {
    // A line 5 mm above the square, dropped straight down: the same line on it.
    let mut k = NativeKernel::new();
    let sq = square(&mut k);
    let spec = ProjectCurveSpec {
        curves: vec![line([2.0, 1.0, 5.0], [8.0, 9.0, 5.0])],
        faces: vec![(sq, FaceId(0))],
        direction: Vector3::new(0.0, 0.0, -1.0),
    };
    let pieces = k.project_curve(&spec).unwrap();
    assert_eq!(pieces.len(), 1);
    let p = &pieces[0];
    let (a, b) = (p.poles[0], p.poles[p.poles.len() - 1]);
    assert!((a - Point3::new(2.0, 1.0, 0.0)).norm() < 1e-6, "{a:?}");
    assert!((b - Point3::new(8.0, 9.0, 0.0)).norm() < 1e-6, "{b:?}");
    assert!(p.poles.iter().all(|q| q.z.abs() < 1e-9));
}

#[test]
fn a_face_split_along_a_line_across_it_keeps_its_area() {
    // The square cut along x = 4 from edge to edge: pieces of 40 and 60.
    let mut k = NativeKernel::new();
    let sq = square(&mut k);
    let r = k
        .split_faces(
            sq,
            &[FaceId(0)],
            &SplitTool::Curves(vec![line([4.0, 0.0, 0.0], [4.0, 10.0, 0.0])]),
        )
        .unwrap();
    let b = r.bodies[0];
    valid(&k, b);
    let mut areas: Vec<f64> = k.faces(b).unwrap().iter().map(|f| f.area).collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas.len(), 2, "{areas:?}");
    assert!(
        (areas[0] - 40.0).abs() < 1e-6 && (areas[1] - 60.0).abs() < 1e-6,
        "{areas:?}"
    );
}

#[test]
fn a_curve_drawn_near_a_face_cuts_it_along_its_feet() {
    // The same cut by a line 0.2 above the square: it falls onto x = 4.
    let mut k = NativeKernel::new();
    let sq = square(&mut k);
    let r = k
        .split_faces(
            sq,
            &[FaceId(0)],
            &SplitTool::Curves(vec![line([4.0, 0.0, 0.2], [4.0, 10.0, 0.2])]),
        )
        .unwrap();
    let b = r.bodies[0];
    valid(&k, b);
    let mut areas: Vec<f64> = k.faces(b).unwrap().iter().map(|f| f.area).collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas.len(), 2, "{areas:?}");
    assert!(
        (areas[0] - 40.0).abs() < 1e-6 && (areas[1] - 60.0).abs() < 1e-6,
        "{areas:?}"
    );
}

#[test]
fn lines_joined_end_to_end_cut_a_face_as_one() {
    // x = 4 drawn as two lines that meet in the middle of the square.
    let mut k = NativeKernel::new();
    let sq = square(&mut k);
    let r = k
        .split_faces(
            sq,
            &[FaceId(0)],
            &SplitTool::Curves(vec![
                line([4.0, 0.0, 0.0], [4.0, 5.0, 0.0]),
                line([4.0, 5.0, 0.0], [4.0, 10.0, 0.0]),
            ]),
        )
        .unwrap();
    let mut areas: Vec<f64> = k
        .faces(r.bodies[0])
        .unwrap()
        .iter()
        .map(|f| f.area)
        .collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas.len(), 2, "{areas:?}");
    assert!(
        (areas[0] - 40.0).abs() < 1e-6 && (areas[1] - 60.0).abs() < 1e-6,
        "{areas:?}"
    );
}

/// A polynomial B-spline of one span through `poles`.
fn span(poles: &[[f64; 3]]) -> Bspline3 {
    let d = poles.len() - 1;
    Bspline3 {
        degree: d,
        knots: [vec![0.0; d + 1], vec![1.0; d + 1]].concat(),
        poles: poles.iter().map(|p| Point3::from(*p)).collect(),
        weights: Vec::new(),
    }
}

fn patches(sides: Vec<Vec<Vec<Bspline3>>>) -> CurvePatchesSpec {
    CurvePatchesSpec {
        patches: sides,
        grids: Vec::new(),
        tolerance: 1e-4,
        source: 1,
    }
}

#[test]
fn patches_of_a_net_of_curves_are_sewn_along_shared_sides() {
    // Two 10 × 10 squares side by side, one's far side in two pieces: 200, in one sheet whose
    // shared side is one edge (4 + 4 - 1 = 7).
    let mut k = NativeKernel::new();
    let l = |a, b| vec![span(&[a, b])];
    let (a, b, c, d) = (
        [0.0, 0.0, 0.0],
        [10.0, 0.0, 0.0],
        [10.0, 10.0, 0.0],
        [0.0, 10.0, 0.0],
    );
    let (e, f) = ([20.0, 0.0, 0.0], [20.0, 10.0, 0.0]);
    let far = vec![span(&[e, [20.0, 4.0, 0.0]]), span(&[[20.0, 4.0, 0.0], f])];
    let r = k
        .curve_patches(&patches(vec![
            vec![l(a, b), l(b, c), l(c, d), l(d, a)],
            vec![l(b, e), far, l(f, c), l(c, b)],
        ]))
        .unwrap();
    assert_eq!(r.bodies.len(), 1);
    let body = r.bodies[0];
    valid(&k, body);
    assert_eq!(k.faces(body).unwrap().len(), 2);
    assert_eq!(k.edges(body).unwrap().len(), 7);
    assert!((area(&k, body) - 200.0).abs() < 1e-6);
    let m = k.mass_properties(body).unwrap();
    assert!((m.surface_area - 200.0).abs() < 1e-6, "{}", m.surface_area);
}

#[test]
fn a_patch_runs_through_its_curved_sides() {
    // Two parabolas (half-width a = 5, height h = 2.5) 10 apart, lines between their ends: the
    // parabolic cylinder, 10 × (√(a² + 4h²) + a²/2h · asinh(2h/a)).
    let mut k = NativeKernel::new();
    let arch = |y: f64| vec![span(&[[0.0, y, 0.0], [5.0, y, 5.0], [10.0, y, 0.0]])];
    let back = vec![span(&[
        [10.0, 10.0, 0.0],
        [5.0, 10.0, 5.0],
        [0.0, 10.0, 0.0],
    ])];
    let r = k
        .curve_patches(&patches(vec![vec![
            arch(0.0),
            vec![span(&[[10.0, 0.0, 0.0], [10.0, 10.0, 0.0]])],
            back,
            vec![span(&[[0.0, 10.0, 0.0], [0.0, 0.0, 0.0]])],
        ]]))
        .unwrap();
    let body = r.bodies[0];
    valid(&k, body);
    let length = 50f64.sqrt() + 5.0 * 1f64.asinh();
    assert!((area(&k, body) - 10.0 * length).abs() < 1e-6);
}

#[test]
fn three_curves_make_a_patch_with_a_corner_for_a_side() {
    // The triangle (0, 0) (10, 0) (0, 10): 50.
    let mut k = NativeKernel::new();
    let l = |a, b| vec![span(&[a, b])];
    let (a, b, c) = ([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]);
    let r = k
        .curve_patches(&patches(vec![vec![l(a, b), l(b, c), l(c, a)]]))
        .unwrap();
    valid(&k, r.bodies[0]);
    assert!((area(&k, r.bodies[0]) - 50.0).abs() < 1e-6);
    let m = k.mass_properties(r.bodies[0]).unwrap();
    assert!((m.surface_area - 50.0).abs() < 1e-6, "{}", m.surface_area);
}

#[test]
fn a_grid_of_curves_is_one_surface_through_them_all() {
    // Three parabolic arches (half-width 5, height 2.5, each in two halves) 5 apart, crossed
    // by three straight lines: the parabolic cylinder of `a_patch_runs_through_its_curved_sides`
    // as one face, with a triangle sewn onto one of its stretches.
    let mut k = NativeKernel::new();
    let arch = |y: f64| {
        vec![
            vec![span(&[[0.0, y, 0.0], [2.5, y, 2.5], [5.0, y, 2.5]])],
            vec![span(&[[5.0, y, 2.5], [7.5, y, 2.5], [10.0, y, 0.0]])],
        ]
    };
    let rail = |x: f64, z: f64| {
        vec![
            vec![span(&[[x, 0.0, z], [x, 5.0, z]])],
            vec![span(&[[x, 5.0, z], [x, 10.0, z]])],
        ]
    };
    let l = |a, b| vec![span(&[a, b])];
    let (a, b, c) = ([0.0, 0.0, 0.0], [0.0, 5.0, 0.0], [-5.0, 0.0, 0.0]);
    let r = k
        .curve_patches(&CurvePatchesSpec {
            patches: vec![vec![l(a, b), l(b, c), l(c, a)]],
            grids: vec![CurveGrid {
                rows: vec![arch(0.0), arch(5.0), arch(10.0)],
                columns: vec![rail(0.0, 0.0), rail(5.0, 2.5), rail(10.0, 0.0)],
            }],
            tolerance: 1e-4,
            source: 1,
        })
        .unwrap();
    assert_eq!(r.bodies.len(), 1);
    let body = r.bodies[0];
    valid(&k, body);
    assert_eq!(k.faces(body).unwrap().len(), 2);
    // (Eight stretches round the grid; two more round the triangle, and its corner's.)
    assert_eq!(k.edges(body).unwrap().len(), 11);
    let length = 50f64.sqrt() + 5.0 * 1f64.asinh();
    assert!(
        (area(&k, body) - 10.0 * length - 12.5).abs() < 1e-6,
        "{}",
        area(&k, body)
    );
}
