//! The Thread feature (`cadrs_core::thread`) through the document's commands: a thread cut
//! into a shaft and into a hole, with volumes from the kernel.
#![cfg(feature = "brep")]

use cadrs_core::commands::{
    AddExtrude, AddFeature, AddSketch, EditSketch, SetExtrude, SetThreadsCosmetic,
};
use cadrs_core::document::{Document, EdgeRef, ExtrudeFeature, FeatureKind, RegionRef};
use cadrs_core::thread::{ThreadEnd, ThreadFeature};
use cadrs_core::{ElementId, Feature, FeatureId, History, Part, rebuild};
use cadrs_sketch::{PlaneRef, Sketch, SketchOp, Vec2};

struct Studio {
    d: Document,
    h: History,
    el: ElementId,
}

impl Studio {
    fn new() -> Self {
        let d = Document::new("Surfacing");
        let el = d.elements[0].id;
        Self {
            d,
            h: History::default(),
            el,
        }
    }

    fn features(&self) -> Vec<Feature> {
        self.d.element(self.el).unwrap().features().to_vec()
    }

    fn g(&self, f: FeatureId) -> Sketch {
        self.d
            .element(self.el)
            .unwrap()
            .feature(f)
            .unwrap()
            .sketch()
            .unwrap()
            .geometry
            .clone()
    }

    fn sketch(&mut self, plane: PlaneRef, ops: Vec<SketchOp>) -> FeatureId {
        let f = FeatureId::new();
        self.h
            .execute(
                &mut self.d,
                &AddSketch {
                    element: self.el,
                    feature: f,
                    plane: Some(plane),
                },
            )
            .unwrap();
        for op in ops {
            self.h
                .execute(
                    &mut self.d,
                    &EditSketch {
                        element: self.el,
                        feature: f,
                        op,
                    },
                )
                .unwrap();
        }
        f
    }

    fn extrude(&mut self, e: ExtrudeFeature) -> FeatureId {
        let f = FeatureId::new();
        self.h
            .execute(
                &mut self.d,
                &AddExtrude {
                    element: self.el,
                    feature: f,
                    extrude: ExtrudeFeature::default(),
                },
            )
            .unwrap();
        self.h
            .execute(
                &mut self.d,
                &SetExtrude {
                    element: self.el,
                    feature: f,
                    extrude: e,
                    label: "Extrude".into(),
                },
            )
            .unwrap();
        f
    }

    fn add(&mut self, base: &str, kind: FeatureKind) -> FeatureId {
        let feature = FeatureId::new();
        self.h
            .execute(
                &mut self.d,
                &AddFeature {
                    element: self.el,
                    feature,
                    base_name: base.into(),
                    kind,
                },
            )
            .unwrap();
        feature
    }

    fn build(&self) -> std::sync::Arc<rebuild::Build> {
        let b = rebuild::build(&self.features());
        assert!(b.errors.is_empty(), "rebuild errors: {:?}", b.errors);
        b
    }

    fn parts(&self) -> Vec<Part> {
        self.build().parts.clone()
    }
}

fn volume(p: &Part) -> f64 {
    p.mass.as_ref().expect("kernel mass").volume
}

fn close(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * b.abs().max(1e-9)
}

/// The edge of `part` passing nearest `p`.
fn edge_near(part: &Part, p: [f64; 3]) -> EdgeRef {
    let e = part
        .solid
        .edges
        .iter()
        .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
        .unwrap();
    assert!(e.distance(p) < 1e-3, "no edge at {p:?}");
    EdgeRef {
        part: part.id,
        edge: e.name,
        seed: p,
    }
}

fn circle(r: f64) -> SketchOp {
    SketchOp::AddCircle {
        center: Vec2::new(0.0, 0.0),
        radius: r,
        construction: false,
    }
}

/// The thread's groove per mm of thread (its section within the cylinder, revolved, per pitch):
/// an M10x1.5 cut into Ø10 takes ~13.3 mm³/mm.
const M10_PER_MM: f64 = 13.3;

#[test]
fn an_external_thread_cuts_its_groove_into_a_shaft() {
    let mut st = Studio::new();
    let s = st.sketch(PlaneRef::Top, vec![circle(5.0)]);
    st.extrude(ExtrudeFeature {
        sketches: vec![s],
        depth: 20.0,
        depth_expr: "20 mm".into(),
        ..Default::default()
    });
    let shaft = st.parts()[0].clone();
    let before = volume(&shaft);
    let t = std::time::Instant::now();
    st.add(
        "External thread",
        FeatureKind::Thread(ThreadFeature {
            edge: Some(edge_near(&shaft, [5.0, 0.0, 20.0])),
            length: 12.0,
            length_expr: "12 mm".into(),
            ..Default::default()
        }),
    );
    let b = st.build();
    eprintln!("thread built in {:?}", t.elapsed());
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert_eq!(b.parts.len(), 1);
    let cut = before - volume(&b.parts[0]);
    // About 11.6 mm of the groove is in the shaft (from its end to 12 − P/2, and its half width).
    let want = M10_PER_MM * 11.6;
    assert!(close(cut, want, 0.1), "{cut} vs {want}");
}

#[test]
fn an_internal_thread_cuts_into_a_tapped_hole_and_runs_through() {
    let mut st = Studio::new();
    let s = st.sketch(
        PlaneRef::Top,
        vec![
            SketchOp::AddPolyline {
                points: vec![
                    Vec2::new(-10.0, -10.0),
                    Vec2::new(10.0, -10.0),
                    Vec2::new(10.0, 10.0),
                    Vec2::new(-10.0, 10.0),
                ],
                closed: true,
                construction: false,
                label: "Add rectangle",
            },
            circle(4.25),
        ],
    );
    let regions = cadrs_sketch::region::regions(&st.g(s));
    let plate = regions.iter().find(|r| !r.holes.is_empty()).unwrap();
    st.extrude(ExtrudeFeature {
        regions: vec![RegionRef::new(s, plate)],
        depth: 8.0,
        depth_expr: "8 mm".into(),
        ..Default::default()
    });
    let block = st.parts()[0].clone();
    let before = volume(&block);
    st.add(
        "Internal thread",
        FeatureKind::Thread(ThreadFeature {
            edge: Some(edge_near(&block, [4.25, 0.0, 8.0])),
            end: ThreadEnd::Full,
            clockwise: false,
            ..Default::default()
        }),
    );
    let b = st.build();
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert_eq!(b.parts.len(), 1);
    let cut = before - volume(&b.parts[0]);
    // The groove from Ø8.5 out to Ø10 (narrower than the shaft's), all 8 mm of the hole.
    assert!(cut > 4.0 * 8.0 && cut < M10_PER_MM * 8.0, "{cut}");
}

/// #377: a thread's cylinder picked by its face starts from the open end: a stud's free end,
/// not its shoulder on the plate; a through hole's either mouth; no edge for a flat face.
#[test]
fn a_cylinder_face_names_the_edge_at_its_open_end() {
    let mut st = Studio::new();
    let s = st.sketch(PlaneRef::Top, vec![circle(5.0), circle(15.0)]);
    let regions = cadrs_sketch::region::regions(&st.g(s));
    let ring = regions.iter().find(|r| !r.holes.is_empty()).unwrap();
    let disc = regions.iter().find(|r| r.holes.is_empty()).unwrap();
    st.extrude(ExtrudeFeature {
        regions: vec![RegionRef::new(s, ring)],
        depth: 5.0,
        depth_expr: "5 mm".into(),
        ..Default::default()
    });
    // The plate with a through hole: either mouth, and the hole is internal.
    let plate = st.parts()[0].clone();
    let hole = plate
        .solid
        .faces
        .iter()
        .position(|f| f.radius.is_some_and(|r| (r - 5.0).abs() < 1e-6))
        .expect("the hole's face");
    let e = cadrs_core::thread::face_edge(&plate.solid, hole).expect("a mouth");
    let c = cadrs_core::thread::cylinder(&plate.solid, e).unwrap();
    assert!(!c.external && close(c.height, 5.0, 1e-6), "{c:?}");
    let flat = plate
        .solid
        .faces
        .iter()
        .position(|f| f.radius.is_none())
        .unwrap();
    assert_eq!(cadrs_core::thread::face_edge(&plate.solid, flat), None);

    // A stud through it, joined: its wall above the plate runs from the shoulder (z = 5) to
    // the free end (z = 20), where the thread starts.
    st.extrude(ExtrudeFeature {
        regions: vec![RegionRef::new(s, disc)],
        depth: 20.0,
        depth_expr: "20 mm".into(),
        op: cadrs_core::document::BooleanOp::Add,
        ..Default::default()
    });
    let parts = st.parts();
    assert_eq!(parts.len(), 1);
    let solid = &parts[0].solid;
    let wall = solid
        .faces
        .iter()
        .position(|f| f.radius.is_some_and(|r| (r - 5.0).abs() < 1e-6))
        .expect("the stud's wall");
    let e = cadrs_core::thread::face_edge(solid, wall).expect("the free end");
    let c = cadrs_core::thread::cylinder(solid, e).unwrap();
    assert!(c.external, "{c:?}");
    assert!(close(c.start[2], 20.0, 1e-6) && c.dir[2] < -0.99, "{c:?}");
    assert!(close(c.height, 15.0, 1e-6), "{c:?}");
}

#[test]
fn a_shaft_of_no_standard_size_warns() {
    let mut st = Studio::new();
    let s = st.sketch(PlaneRef::Top, vec![circle(4.8)]);
    st.extrude(ExtrudeFeature {
        sketches: vec![s],
        depth: 10.0,
        depth_expr: "10 mm".into(),
        ..Default::default()
    });
    let shaft = st.parts()[0].clone();
    st.add(
        "External thread",
        FeatureKind::Thread(ThreadFeature {
            edge: Some(edge_near(&shaft, [4.8, 0.0, 10.0])),
            length: 5.0,
            length_expr: "5 mm".into(),
            ..Default::default()
        }),
    );
    let b = st.build();
    assert_eq!(b.warnings.len(), 1, "{:?}", b.warnings);
}

/// #493: a cosmetic thread leaves the shaft as it was and is only drawn: its lines come from
/// the cylinder it picked, its root at the minor diameter on a shaft.
#[test]
fn a_cosmetic_thread_leaves_the_part_and_is_drawn() {
    let mut st = Studio::new();
    let s = st.sketch(PlaneRef::Top, vec![circle(5.0)]);
    st.extrude(ExtrudeFeature {
        sketches: vec![s],
        depth: 20.0,
        depth_expr: "20 mm".into(),
        ..Default::default()
    });
    let shaft = st.parts()[0].clone();
    let before = volume(&shaft);
    st.add(
        "Cosmetic thread",
        FeatureKind::Thread(ThreadFeature {
            edge: Some(edge_near(&shaft, [5.0, 0.0, 20.0])),
            length: 12.0,
            length_expr: "12 mm".into(),
            cosmetic: true,
            ..Default::default()
        }),
    );
    let b = st.build();
    assert!(b.errors.is_empty(), "{:?}", b.errors);
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert_eq!(b.parts.len(), 1);
    assert!(
        close(volume(&b.parts[0]), before, 1e-9),
        "the shaft is left as it was"
    );
    let parts: Vec<&Part> = b.parts.iter().collect();
    let threads = cadrs_core::views::threads(&parts, &st.features());
    assert_eq!(threads.len(), 1, "{threads:?}");
    let t = threads[0];
    assert!(t.external);
    assert!(!t.through, "12 mm of a 20 mm shaft");
    assert!((t.major - 10.0).abs() < 1e-9 && (t.length - 12.0).abs() < 1e-9);
    // M10x1.5: the basic minor diameter, 10 − 5H/4.
    assert!((t.minor - (10.0 - 1.25 * 3f64.sqrt() / 2.0 * 1.5)).abs() < 1e-9);
    // From the shaft's top end, down it.
    assert!(
        (t.center[2] - 20.0).abs() < 1e-6 && t.axis[2] < -0.99,
        "{t:?}"
    );
}

/// #493: the Thread dialog's *All threads* button makes every thread of the studio cosmetic in
/// one step (the shaft plain again), and back to modelled; undo restores the groove.
#[test]
fn all_threads_turn_cosmetic_and_back_in_one_step() {
    let mut st = Studio::new();
    let s = st.sketch(PlaneRef::Top, vec![circle(5.0)]);
    st.extrude(ExtrudeFeature {
        sketches: vec![s],
        depth: 20.0,
        depth_expr: "20 mm".into(),
        ..Default::default()
    });
    let shaft = st.parts()[0].clone();
    let plain = volume(&shaft);
    st.add(
        "Thread",
        FeatureKind::Thread(ThreadFeature {
            edge: Some(edge_near(&shaft, [5.0, 0.0, 20.0])),
            length: 6.0,
            length_expr: "6 mm".into(),
            ..Default::default()
        }),
    );
    let modelled = volume(&st.build().parts[0]);
    assert!(
        modelled < plain - 1.0,
        "the groove is cut: {modelled} of {plain}"
    );
    let all = |cosmetic| SetThreadsCosmetic {
        element: st.el,
        cosmetic,
    };
    let cmd = all(true);
    st.h.execute(&mut st.d, &cmd).unwrap();
    assert!(close(volume(&st.build().parts[0]), plain, 1e-9));
    // Nothing left to change: no empty step.
    assert!(st.h.execute(&mut st.d, &cmd).is_err());
    st.h.undo(&mut st.d);
    assert!(close(volume(&st.build().parts[0]), modelled, 1e-9));
    let cmd = all(true);
    st.h.execute(&mut st.d, &cmd).unwrap();
    let cmd = all(false);
    st.h.execute(&mut st.d, &cmd).unwrap();
    assert!(close(volume(&st.build().parts[0]), modelled, 1e-9));
}

/// How well the points `pts` on the thread's root follow a helix of `pitch` about −Z through
/// the origin, right-handed (`right`) or left: 1 when every one lies on one, about 0 when they
/// are spread round (the mean of their phases on the unit circle).
fn on_helix(pts: &[[f64; 3]], pitch: f64, right: bool) -> f64 {
    let tau = std::f64::consts::TAU;
    let (mut c, mut s) = (0.0, 0.0);
    for p in pts {
        // Along the axis (−Z) and the angle about it (right-handed about −Z: from X toward −Y).
        let t = -p[2];
        let th = (-p[1]).atan2(p[0]);
        let phase = t / pitch - if right { th / tau } else { -th / tau };
        c += (tau * phase).cos();
        s += (tau * phase).sin();
    }
    (c * c + s * s).sqrt() / pts.len() as f64
}

/// A Right-hand thread winds right-handed (a turn clockwise seen from its entry advances it
/// into the part), a Left-hand one the other way: the points of the groove's root lie on the
/// helix of that hand (the root's flat is a quarter pitch wide: its edges an eighth of a
/// turn either side of it, so about 0.7). The cosmetic thread's texture draws the same
/// helix.
#[test]
fn a_right_hand_thread_is_right_handed() {
    for clockwise in [true, false] {
        let mut st = Studio::new();
        let s = st.sketch(PlaneRef::Top, vec![circle(5.0)]);
        st.extrude(ExtrudeFeature {
            sketches: vec![s],
            depth: 20.0,
            depth_expr: "20 mm".into(),
            ..Default::default()
        });
        let shaft = st.parts()[0].clone();
        st.add(
            "Thread",
            FeatureKind::Thread(ThreadFeature {
                edge: Some(edge_near(&shaft, [5.0, 0.0, 20.0])),
                length: 8.0,
                length_expr: "8 mm".into(),
                clockwise,
                ..Default::default()
            }),
        );
        let b = st.build();
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        // M10x1.5's root: 10/2 − 5H/8.
        let root = 5.0 - 5.0 / 8.0 * 3f64.sqrt() / 2.0 * 1.5;
        // The shaft's top end is at z = 20: down from there.
        let pts: Vec<[f64; 3]> = b.parts[0]
            .solid
            .positions
            .iter()
            .map(|p| [p[0], p[1], p[2] - 20.0])
            .filter(|p| (p[0].hypot(p[1]) - root).abs() < 1e-3 && p[2] < -0.5 && p[2] > -6.0)
            .collect();
        assert!(pts.len() > 20, "{} points on the root", pts.len());
        let (right, left) = (on_helix(&pts, 1.5, true), on_helix(&pts, 1.5, false));
        assert!(
            if clockwise {
                right > 0.6 && left < 0.3
            } else {
                left > 0.6 && right < 0.3
            },
            "clockwise {clockwise}: right {right:.3}, left {left:.3}"
        );
    }
}
