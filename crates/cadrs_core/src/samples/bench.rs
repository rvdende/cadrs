//! Documents of any size, for finding where cadrs stops being usable (issue 400,
//! `tools/benchmark`): an assembly of `n` instances of a few small parts.
//!
//! - **The parts** ([`KINDS`] of them at most) are in one Part Studio, "Parts": a block, a
//!   round bar, an angle, a plate with a hole, a hexagon bar and a channel. Each is a sketch and
//!   an extrude (the plate a second pair, Remove), so they rebuild in milliseconds and have the
//!   faces a real assembly's parts have: flat ones, a cylinder, an inner edge.
//! - **The assembly** places instance `i` of part `i % kinds` at cell `i` of a cube of cells
//!   [`PITCH`] apart, so a million instances fill a 100 × 100 × 100 block 6 m on a side, and
//!   whatever the count, the parts are as crowded and as far apart as each other.
//! - **Nested** ([`Spec::nest`]): the instances are instead those of a **Module** assembly,
//!   placed `n / nest` times by the top assembly: the same number of parts on screen from far
//!   fewer instances in the document, as a real master assembly is built.
//!
//! Everything is written directly (a fixture, like a file opened from disk) with fixed ids, so
//! runs compare.

use cadrs_sketch::{PlaneRef, Sketch, SketchOp, Vec2};

use crate::assembly::{Instance, InstanceId, InstanceSource, Pose};
use crate::document::{
    BooleanOp, Document, Element, ElementKind, ExtrudeFeature, Feature, FeatureKind, SketchFeature,
};
use crate::ids::{ElementId, FeatureId, PartId};

/// How many different parts there are.
pub const KINDS: usize = 6;

/// The distance between neighbouring instances (mm); the parts are at most 40 across.
pub const PITCH: f64 = 60.0;

/// What to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    /// How many part instances the assembly shows.
    pub instances: usize,
    /// How many different parts they are of (1 to [`KINDS`]).
    pub kinds: usize,
    /// 0: every instance is the top assembly's. Otherwise the instances per module, the top
    /// assembly placing as many modules as it takes.
    pub nest: usize,
}

impl Spec {
    pub fn flat(instances: usize) -> Self {
        Self {
            instances,
            kinds: KINDS,
            nest: 0,
        }
    }
}

const fn id(n: u128) -> u128 {
    0xbe7c_4000_0000_0000_0000_0000_0000_0000 | n
}

/// The Part Studio, the top assembly and the module's tabs.
pub const PARTS: ElementId = ElementId::from_u128(id(1));
pub const ASSEMBLY: ElementId = ElementId::from_u128(id(2));
pub const MODULE: ElementId = ElementId::from_u128(id(3));

fn feature(n: u128) -> FeatureId {
    FeatureId::from_u128(id(0x1_0000 + n))
}

/// Part `k`'s id (its first extrude's part).
pub fn part(k: usize) -> PartId {
    PartId::new(feature(k as u128 * 10 + 2), 0)
}

/// Instance `i`'s id (the top assembly's, or with `module` the module's).
pub fn instance(i: usize, module: bool) -> InstanceId {
    let space: u128 = if module {
        0x2_0000_0000_0000
    } else {
        0x1_0000_0000_0000
    };
    InstanceId(uuid::Uuid::from_u128(id(space + i as u128)))
}

fn polygon(points: &[[f64; 2]]) -> SketchOp {
    SketchOp::AddPolyline {
        points: points.iter().map(|p| Vec2::new(p[0], p[1])).collect(),
        closed: true,
        construction: false,
        label: "Add line",
    }
}

fn circle(r: f64) -> SketchOp {
    SketchOp::AddCircle {
        center: Vec2::new(0.0, 0.0),
        radius: r,
        construction: false,
    }
}

fn rect(w: f64, h: f64) -> SketchOp {
    polygon(&[
        [-w / 2.0, -h / 2.0],
        [w / 2.0, -h / 2.0],
        [w / 2.0, h / 2.0],
        [-w / 2.0, h / 2.0],
    ])
}

fn sketch(fid: FeatureId, name: String, ops: &[SketchOp]) -> Feature {
    let mut geometry = Sketch::default();
    for op in ops {
        op.apply(&mut geometry).expect("fixture sketch");
    }
    Feature::new(
        fid,
        name,
        FeatureKind::Sketch(SketchFeature {
            plane: Some(PlaneRef::Top),
            geometry,
            ..SketchFeature::default()
        }),
    )
}

fn extrude(fid: FeatureId, name: String, of: FeatureId, depth: f64, op: BooleanOp) -> Feature {
    Feature::new(
        fid,
        name,
        FeatureKind::Extrude(ExtrudeFeature {
            sketches: vec![of],
            depth,
            depth_expr: format!("{depth} mm"),
            op,
            // (Each cuts only its own part.)
            merge_scope: if op == BooleanOp::New {
                Vec::new()
            } else {
                vec![PartId::new(FeatureId::from_u128(fid.0.as_u128() - 2), 0)]
            },
            merge_scope_set: op != BooleanOp::New,
            ..Default::default()
        }),
    )
}

/// The features of the first `kinds` parts. The parts are all about the origin: each is placed
/// by its instances.
pub fn part_features(kinds: usize) -> Vec<Feature> {
    let hexagon: Vec<[f64; 2]> = (0..6)
        .map(|i| {
            let a = std::f64::consts::PI / 3.0 * i as f64;
            [14.0 * a.cos(), 14.0 * a.sin()]
        })
        .collect();
    let shapes: [(&str, Vec<SketchOp>, f64); KINDS] = [
        ("Block", vec![rect(40.0, 30.0)], 20.0),
        ("Bar", vec![circle(12.0)], 36.0),
        (
            "Angle",
            vec![polygon(&[
                [-18.0, -18.0],
                [18.0, -18.0],
                [18.0, -10.0],
                [-10.0, -10.0],
                [-10.0, 18.0],
                [-18.0, 18.0],
            ])],
            30.0,
        ),
        ("Plate", vec![rect(40.0, 40.0)], 8.0),
        ("Hexagon", vec![polygon(&hexagon)], 30.0),
        (
            "Channel",
            vec![polygon(&[
                [-18.0, -14.0],
                [18.0, -14.0],
                [18.0, 14.0],
                [12.0, 14.0],
                [12.0, -8.0],
                [-12.0, -8.0],
                [-12.0, 14.0],
                [-18.0, 14.0],
            ])],
            36.0,
        ),
    ];
    let mut out = Vec::new();
    for (k, (name, ops, depth)) in shapes.into_iter().enumerate().take(kinds.clamp(1, KINDS)) {
        let base = k as u128 * 10;
        out.push(sketch(feature(base + 1), format!("{name} sketch"), &ops));
        out.push(extrude(
            feature(base + 2),
            name.to_string(),
            feature(base + 1),
            depth,
            BooleanOp::New,
        ));
        if name == "Plate" {
            // Its hole, through.
            out.push(sketch(
                feature(base + 3),
                "Hole sketch".into(),
                &[circle(9.0)],
            ));
            out.push(extrude(
                feature(base + 4),
                "Hole".into(),
                feature(base + 3),
                depth,
                BooleanOp::Remove,
            ));
        }
    }
    out
}

/// Where cell `i` of a cube of `count` cells is: along X first, then Y, then up.
pub fn cell(i: usize, count: usize) -> [f64; 3] {
    let side = ((count as f64).cbrt().ceil() as usize).max(1);
    let (x, y, z) = (i % side, (i / side) % side, i / (side * side));
    [x as f64 * PITCH, y as f64 * PITCH, z as f64 * PITCH]
}

/// `count` instances of the parts, in a cube of cells.
fn part_instances(count: usize, kinds: usize, module: bool) -> Vec<Instance> {
    let kinds = kinds.clamp(1, KINDS);
    (0..count)
        .map(|i| {
            let mut x = Instance::new(
                instance(i, module),
                InstanceSource::Part {
                    element: PARTS,
                    part: part(i % kinds),
                },
                Pose::translation(cell(i, count)),
            );
            // "Block <3>": the third of its part.
            x.index = (i / kinds) as u32 + 1;
            x
        })
        .collect()
}

/// The document: "Parts", "Assembly 1" and, nested, "Module".
pub fn document(spec: Spec) -> Document {
    let mut doc = Document::empty(format!("Benchmark ({} instances)", spec.instances));
    let mut parts = Element::part_studio("Parts");
    parts.id = PARTS;
    if let ElementKind::PartStudio { features, .. } = &mut parts.kind {
        *features = part_features(spec.kinds);
    }
    doc.elements.push(parts);
    let mut top = Element::assembly("Assembly 1");
    top.id = ASSEMBLY;
    if spec.nest == 0 {
        top.assembly.instances = part_instances(spec.instances, spec.kinds, false).into();
        doc.elements.push(top);
        return doc;
    }
    let per = spec.nest.min(spec.instances.max(1));
    let mut module = Element::assembly("Module");
    module.id = MODULE;
    module.assembly.instances = part_instances(per, spec.kinds, true).into();
    // A module is a cube of cells; the modules stand in a cube of such cubes.
    let modules = spec.instances.div_ceil(per);
    let side = ((per as f64).cbrt().ceil()).max(1.0);
    let pitch = side * PITCH + PITCH;
    top.assembly.instances = (0..modules)
        .map(|i| {
            let c = cell(i, modules);
            let mut x = Instance::new(
                instance(i, false),
                InstanceSource::Assembly { element: MODULE },
                Pose::translation([
                    c[0] / PITCH * pitch,
                    c[1] / PITCH * pitch,
                    c[2] / PITCH * pitch,
                ]),
            );
            x.index = i as u32 + 1;
            x
        })
        .collect();
    doc.elements.push(top);
    doc.elements.push(module);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_build_and_the_instances_are_of_them() {
        let doc = document(Spec::flat(50));
        let studio = doc.element(PARTS).expect("the Part Studio");
        let built = crate::rebuild::build(studio.features());
        assert!(built.errors.is_empty(), "{:?}", built.errors);
        assert_eq!(built.parts.len(), KINDS);
        let asm = &doc.element(ASSEMBLY).expect("the assembly").assembly;
        assert_eq!(asm.instances.len(), 50);
        for (i, x) in asm.instances.iter().enumerate() {
            let p = x.source.part().expect("a part instance");
            assert!(built.parts.iter().any(|q| q.id == p), "instance {i}");
        }
        // No two at one place, none twice.
        let mut at: Vec<[i64; 3]> = asm
            .instances
            .iter()
            .map(|x| x.pose.translation.map(|c| c.round() as i64))
            .collect();
        at.sort_unstable();
        at.dedup();
        assert_eq!(at.len(), 50);
        // The plate has its hole: less than its slab.
        let plate = built.parts.iter().find(|p| p.id == part(3)).unwrap();
        let v = plate.mass.as_ref().unwrap().volume;
        assert!(v < 40.0 * 40.0 * 8.0 - 1500.0, "{v}");
    }

    /// Issue 400: a part is meshed at four qualities, from a few triangles to what a Part
    /// Studio shows, with the same faces under the same names at each.
    #[test]
    fn a_part_is_meshed_at_four_qualities() {
        let features = part_features(KINDS);
        let built = crate::rebuild::build(&features);
        let triangles = |s: &crate::solid::Solid| s.indices.len() / 3;
        // The bar (a cylinder) and the plate (a slab with a round hole): fewer triangles the
        // coarser.
        for k in [1, 3] {
            let full = &built.parts.iter().find(|p| p.id == part(k)).unwrap().solid;
            let coarser = crate::rebuild::request_display_levels(features.clone(), part(k))
                .wait()
                .expect("the kernel answers");
            assert_eq!(coarser.len(), 3, "part {k}");
            let counts: Vec<usize> = coarser
                .iter()
                .map(triangles)
                .chain([triangles(full)])
                .collect();
            for pair in counts.windows(2) {
                assert!(pair[0] < pair[1], "part {k}: {counts:?}");
            }
            assert!(counts[0] * 6 <= counts[3], "part {k}: {counts:?}");
            for level in &coarser {
                let names = |s: &crate::solid::Solid| -> Vec<_> {
                    s.faces.iter().map(|f| f.name).collect()
                };
                assert_eq!(names(level), names(full), "part {k}");
                assert_eq!(level.edges.len(), full.edges.len(), "part {k}");
                // Every triangle is some face's.
                let of_faces: usize = level.faces.iter().map(|f| f.triangle_count).sum();
                assert_eq!(of_faces, triangles(level), "part {k}");
                // And the mesh is the part's: inside its box.
                let (lo, hi) = full.bounds().unwrap();
                for q in &level.positions {
                    for a in 0..3 {
                        assert!(q[a] > lo[a] - 1e-6 && q[a] < hi[a] + 1e-6, "part {k}");
                    }
                }
            }
        }
        // The bar's points are on its cylinder at any quality (radius 12).
        let coarser = crate::rebuild::request_display_levels(features.clone(), part(1))
            .wait()
            .unwrap();
        for q in &coarser[0].positions {
            let r = (q[0] * q[0] + q[1] * q[1]).sqrt();
            assert!(r < 12.0 + 1e-6, "{q:?}");
        }
        // A block has flat faces only: twelve triangles at every quality.
        let block = crate::rebuild::request_display_levels(features.clone(), part(0))
            .wait()
            .unwrap();
        let full = &built.parts.iter().find(|p| p.id == part(0)).unwrap().solid;
        assert_eq!(triangles(full), 12);
        assert!(block.iter().all(|s| triangles(s) == 12));
        // A part that isn't there has none.
        let none = crate::rebuild::request_display_levels(features, PartId::new(feature(999), 0))
            .wait()
            .unwrap();
        assert!(none.is_empty());
    }

    /// Issue 400: an assembly's parts are placements of their parts' solids, made into
    /// solids of their own only when read; their boxes, their names and what they place are
    /// known without.
    #[test]
    fn an_assemblys_parts_are_placements_until_they_are_read() {
        use crate::parts::SolidRef;
        let doc = document(Spec::flat(60));
        let built = crate::rebuild::build(doc.element(PARTS).unwrap().features());
        let asm = &doc.element(ASSEMBLY).unwrap().assembly;
        let (parts, _) = crate::assembly::instance_parts(&doc, asm, |_| Some(built.clone()));
        assert_eq!(parts.len(), 60);
        assert!(parts.iter().all(|p| !p.solid.is_made()));
        for (i, p) in parts.iter().enumerate() {
            let seed = &built.part(part(i % KINDS)).unwrap().solid;
            // What it places, and where.
            let (of, pose) = p.solid.placement().expect("a placement");
            assert!(std::sync::Arc::ptr_eq(of, seed.as_arc()));
            assert_eq!(pose.translation, cell(i, 60));
            // Its faces by name, as its part's.
            assert_eq!(p.solid.names().faces.len(), seed.faces.len());
            assert!(!p.solid.is_made(), "names() made instance {i}");
        }
        // The box of a placement holds the solid it would be made into (from the seed's box,
        // which has a pick's margin: no point of the seed is moved for it), closely where the
        // placement only moves; its points are the solid's.
        let p = &parts[7];
        let boxed = p.solid.bounds().unwrap();
        let mut points = Vec::new();
        p.solid.for_each_point(|q| points.push(q));
        assert!(!p.solid.is_made());
        let made = SolidRef::from(crate::solid::Solid::placed(
            p.solid.placement().unwrap().0,
            p.solid.placement().unwrap().1,
        ));
        let exact = made.bounds().unwrap();
        for a in 0..3 {
            assert!(boxed.0[a] <= exact.0[a] && exact.1[a] <= boxed.1[a]);
            assert!(exact.0[a] - boxed.0[a] < 1e-3 && boxed.1[a] - exact.1[a] < 1e-3);
        }
        assert_eq!(points, made.positions);
        // Turned, it still holds every point (a box round the seed's box turned).
        let turned = Pose {
            rotation: [
                [0.6, -0.8, 0.0],
                [0.8, 0.6, 0.0],
                [0.0, 0.0, 1.0],
            ],
            translation: [5.0, -7.0, 11.0],
        };
        let seed = p.solid.placement().unwrap().0;
        let (lo, hi) = SolidRef::placed(seed, &turned).bounds().unwrap();
        for q in &seed.positions {
            let w = turned.apply(*q);
            for a in 0..3 {
                assert!(lo[a] <= w[a] && w[a] <= hi[a], "{w:?} in {lo:?} {hi:?}");
            }
        }
        // Two placements of one solid at one place are the same; elsewhere they are not.
        let again = SolidRef::placed(
            p.solid.placement().unwrap().0,
            p.solid.placement().unwrap().1,
        );
        assert!(p.solid == again && !p.solid.ptr_eq(&again));
        assert!(parts[7].solid != parts[13].solid);
        assert!(!p.solid.is_made() && !again.is_made());
        // Read, it is the solid moved there, once.
        assert_eq!(p.solid.positions, made.positions);
        assert!(p.solid.is_made());
        assert!(std::sync::Arc::ptr_eq(
            p.solid.as_arc(),
            p.solid.clone().as_arc()
        ));
        // The others are still placements.
        assert_eq!(parts.iter().filter(|p| p.solid.is_made()).count(), 1);
    }

    #[test]
    fn nested_shows_as_many_parts_from_few_instances() {
        let spec = Spec {
            instances: 1000,
            kinds: 3,
            nest: 100,
        };
        let doc = document(spec);
        let top = &doc.element(ASSEMBLY).unwrap().assembly;
        let module = &doc.element(MODULE).unwrap().assembly;
        assert_eq!((top.instances.len(), module.instances.len()), (10, 100));
        let shown = crate::assembly::structure::occurrences(&doc, top);
        assert_eq!(shown.len(), 1000);
    }
}
