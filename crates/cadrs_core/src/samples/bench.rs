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
    /// Small holes drilled through every part (0 to [`HOLES_MOST`]): a part of a dozen
    /// triangles becomes one of hundreds to thousands, as real parts are.
    pub holes: usize,
    /// Mates between the top assembly's instances (a flat assembly's).
    pub mates: Mates,
}

/// How a flat assembly's instances are mated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mates {
    #[default]
    None,
    /// Rows of this many instances, each joined to the next by a revolute mate about Z: a
    /// chain, free to fold.
    Chains(usize),
    /// Squares of four instances joined round by revolute mates about Z: a four-bar loop,
    /// closed, with more mates than it needs.
    Loops,
}

/// The most holes a part takes ([`Spec::holes`]).
pub const HOLES_MOST: usize = 15;

impl Spec {
    pub fn flat(instances: usize) -> Self {
        Self {
            instances,
            kinds: KINDS,
            nest: 0,
            holes: 0,
            mates: Mates::None,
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

/// Where part `kind`'s small holes go (mm, in its sketch): [`HOLES_MOST`] places inside its
/// outline, clear of each other and of its edges.
fn hole_sites(kind: usize) -> Vec<[f64; 2]> {
    let ring = |r: f64, n: usize, turn: f64| -> Vec<[f64; 2]> {
        (0..n)
            .map(|k| {
                let a = turn + std::f64::consts::TAU * k as f64 / n as f64;
                [r * a.cos(), r * a.sin()]
            })
            .collect()
    };
    let row = |from: f64, step: f64, n: usize, at: &dyn Fn(f64) -> [f64; 2]| -> Vec<[f64; 2]> {
        (0..n).map(|k| at(from + step * k as f64)).collect()
    };
    let mut sites = match kind {
        // Block, 40 × 30: a grid.
        0 => (0..15)
            .map(|k| [-14.0 + 7.0 * (k % 5) as f64, -9.0 + 9.0 * (k / 5) as f64])
            .collect(),
        // Bar, radius 12: the middle and two rings.
        1 => [vec![[0.0, 0.0]], ring(4.5, 6, 0.0), ring(9.0, 8, 0.3)].concat(),
        // Angle: along its two legs.
        2 => [
            row(-14.0, 4.0, 8, &|x| [x, -14.0]),
            row(-10.0, 4.0, 7, &|y| [-14.0, y]),
        ]
        .concat(),
        // Plate, 40 × 40 with a hole of radius 9: a ring round the hole.
        3 => ring(14.0, 15, 0.1),
        // Hexagon, 12 mm to its flats: the middle and two rings.
        4 => [vec![[0.0, 0.0]], ring(4.5, 6, 0.0), ring(9.0, 8, 0.3)].concat(),
        // Channel: along its web and up its walls.
        _ => [
            row(-15.0, 4.0, 7, &|x| [x, -11.0]),
            row(-4.0, 4.0, 4, &|y| [15.0, y]),
            row(-4.0, 4.0, 4, &|y| [-15.0, y]),
        ]
        .concat(),
    };
    sites.truncate(HOLES_MOST);
    sites
}

fn extrude(fid: FeatureId, name: String, of: FeatureId, depth: f64, op: BooleanOp) -> Feature {
    extrude_of(
        fid,
        name,
        of,
        depth,
        op,
        PartId::new(FeatureId::from_u128(fid.0.as_u128().wrapping_sub(2)), 0),
    )
}

/// An extrude that, cutting, cuts the part `scope` alone.
fn extrude_of(
    fid: FeatureId,
    name: String,
    of: FeatureId,
    depth: f64,
    op: BooleanOp,
    scope: PartId,
) -> Feature {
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
                vec![scope]
            },
            merge_scope_set: op != BooleanOp::New,
            ..Default::default()
        }),
    )
}

/// `count` perforated plates, `depth` mm thick, side by side along X: each a sketch of a 120 mm
/// square with a grid of `side` × `side` holes, extruded as a New part. None reads another, so a
/// rebuild computes them side by side (and spreads them over P2P compute's peers); each takes a
/// while (its many faces), as the features of a heavy Part Studio do.
pub fn perforated_plates(count: usize, side: usize, depth: f64) -> Vec<Feature> {
    let pitch = 110.0 / side.max(1) as f64;
    let mut out = Vec::new();
    for k in 0..count {
        let base = 0x10_0000 + k as u128 * 10;
        let x = 150.0 * k as f64;
        let mut ops = vec![polygon(&[
            [x - 60.0, -60.0],
            [x + 60.0, -60.0],
            [x + 60.0, 60.0],
            [x - 60.0, 60.0],
        ])];
        for i in 0..side {
            for j in 0..side {
                ops.push(SketchOp::AddCircle {
                    center: Vec2::new(
                        x - 55.0 + pitch * (i as f64 + 0.5),
                        -55.0 + pitch * (j as f64 + 0.5),
                    ),
                    radius: pitch * 0.3,
                    construction: false,
                });
            }
        }
        out.push(sketch(feature(base + 1), format!("Plate {k} sketch"), &ops));
        out.push(extrude(
            feature(base + 2),
            format!("Plate {k}"),
            feature(base + 1),
            depth,
            BooleanOp::New,
        ));
    }
    out
}

/// The features of the first `kinds` parts. The parts are all about the origin: each is placed
/// by its instances.
pub fn part_features(kinds: usize) -> Vec<Feature> {
    part_features_with(kinds, 0)
}

/// [`part_features`], each part with `holes` small holes through it ([`Spec::holes`]).
pub fn part_features_with(kinds: usize, holes: usize) -> Vec<Feature> {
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
        let sites = hole_sites(k);
        let n = holes.min(sites.len());
        if n > 0 {
            let circles: Vec<SketchOp> = sites[..n]
                .iter()
                .map(|c| SketchOp::AddCircle {
                    center: Vec2::new(c[0], c[1]),
                    radius: 1.5,
                    construction: false,
                })
                .collect();
            out.push(sketch(
                feature(base + 5),
                "Small holes sketch".into(),
                &circles,
            ));
            out.push(extrude_of(
                feature(base + 6),
                "Small holes".into(),
                feature(base + 5),
                depth,
                BooleanOp::Remove,
                part(k),
            ));
        }
    }
    out
}

/// How many cells a side the cube of `count` cells has ([`cell`]).
pub fn side(count: usize) -> usize {
    ((count as f64).cbrt().ceil() as usize).max(1)
}

/// The mates of a flat assembly of `count` instances ([`Spec::mates`]). Each is a revolute
/// mate about Z between two neighbouring instances, at the point halfway between them: where
/// the instances stand, every mate holds.
pub fn mates(count: usize, layout: Mates) -> Vec<crate::assembly::mate::MateFeature> {
    use crate::assembly::connector::{ConnectorFrame, MateConnector};
    use crate::assembly::mate::{Mate, MateFeature, MateId, MateKind, MateType};
    let n = side(count);
    let half = PITCH / 2.0;
    let mut out = Vec::new();
    // `a` and `b` joined at `a + toward`, a point `toward` from a and the opposite from b.
    let mut join = |a: usize, b: usize, toward: [f64; 2]| {
        let at = |i: usize, s: f64| {
            MateConnector::at(
                instance(i, false),
                ConnectorFrame::new(
                    [s * toward[0] * half, s * toward[1] * half, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 0.0],
                ),
            )
        };
        let id = MateId(uuid::Uuid::from_u128(id(
            0x3_0000_0000_0000 + out.len() as u128
        )));
        out.push(MateFeature::new(
            id,
            format!("Revolute {}", out.len() + 1),
            MateKind::Mate(Mate::new(MateType::Revolute, at(a, 1.0), at(b, -1.0))),
        ));
    };
    match layout {
        Mates::None => {}
        Mates::Chains(length) => {
            let length = length.max(2);
            for i in 0..count.saturating_sub(1) {
                // (The next one in its row, and in its run of `length`.)
                let x = i % n;
                if x + 1 < n && !(x + 1).is_multiple_of(length) {
                    join(i, i + 1, [1.0, 0.0]);
                }
            }
        }
        Mates::Loops => {
            for i in 0..count {
                let (x, y) = (i % n, i / n % n);
                let (b, c, d) = (i + 1, i + 1 + n, i + n);
                if x % 2 == 0 && y % 2 == 0 && x + 1 < n && y + 1 < n && c < count {
                    join(i, b, [1.0, 0.0]);
                    join(b, c, [0.0, 1.0]);
                    join(c, d, [-1.0, 0.0]);
                    join(d, i, [0.0, -1.0]);
                }
            }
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
        *features = part_features_with(spec.kinds, spec.holes);
    }
    doc.elements.push(parts);
    let mut top = Element::assembly("Assembly 1");
    top.id = ASSEMBLY;
    if spec.nest == 0 {
        top.assembly.instances = part_instances(spec.instances, spec.kinds, false).into();
        top.assembly.mates = mates(spec.instances, spec.mates).into();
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

    /// Issue 400: the benchmark's parts take small holes (hundreds to thousands of
    /// triangles a part), and its instances mates that hold where they stand: chains, and
    /// closed loops of four.
    #[test]
    fn parts_take_holes_and_instances_take_mates() {
        use crate::assembly::connector::MateConnector;
        use crate::assembly::solver::{self, Pull};
        let plain = crate::rebuild::build(&part_features(KINDS));
        let holed = crate::rebuild::build(&part_features_with(KINDS, 8));
        assert!(holed.errors.is_empty(), "{:?}", holed.errors);
        assert_eq!(holed.parts.len(), KINDS);
        let depths = [20.0, 36.0, 30.0, 8.0, 30.0, 36.0];
        for (k, depth) in depths.into_iter().enumerate() {
            let of = |b: &crate::rebuild::Build| b.part(part(k)).unwrap().clone();
            let (a, b) = (of(&plain), of(&holed));
            let triangles = |p: &crate::parts::Part| p.solid.indices.len() / 3;
            assert!(
                triangles(&b) > triangles(&a) + 800,
                "part {k}: {}",
                triangles(&b)
            );
            // Eight holes of radius 1.5 through it, each inside it: that much less of it.
            let gone = a.mass.as_ref().unwrap().volume - b.mass.as_ref().unwrap().volume;
            let want = 8.0 * std::f64::consts::PI * 1.5 * 1.5 * depth;
            assert!(
                (gone - want).abs() < 0.02 * want,
                "part {k}: {gone} of {want}"
            );
        }
        // As many holes as a part takes, and no more.
        let most = crate::rebuild::build(&part_features_with(KINDS, 99));
        assert!(most.errors.is_empty(), "{:?}", most.errors);
        assert!((0..KINDS).all(|k| hole_sites(k).len() == HOLES_MOST));

        // 64 instances stand 4 × 4 × 4. Chains of 3: two mates a row of four. Loops: four
        // squares a layer, four mates each.
        assert_eq!(side(64), 4);
        assert_eq!(mates(64, Mates::Chains(3)).len(), 16 * 2);
        assert_eq!(mates(64, Mates::Loops).len(), 4 * 4 * 4);
        assert!(mates(64, Mates::None).is_empty());
        let frame = |c: &MateConnector| c.local_frame(None);
        for layout in [Mates::Chains(3), Mates::Chains(4), Mates::Loops] {
            let doc = document(Spec {
                mates: layout,
                ..Spec::flat(64)
            });
            let asm = &doc.element(ASSEMBLY).unwrap().assembly;
            assert!(!asm.mates.is_empty());
            // They hold where the instances stand.
            assert_eq!(solver::unsatisfied(asm, &frame), vec![], "{layout:?}");
            // A drag of the first instance moves what it is tied to and nothing else, and
            // the mates still hold.
            let dragged = instance(0, false);
            let tied = solver::coupled(asm, &[dragged]);
            let expect = match layout {
                Mates::Chains(n) => n.min(4),
                _ => 4,
            };
            assert_eq!(tied.instances.len(), expect, "{layout:?}");
            let pull = Pull {
                instance: dragged,
                point: [0.0; 3],
                target: [-20.0, 12.0, 0.0],
                view: Some([0.0, 0.0, 1.0]),
            };
            let solved = solver::drag(&tied, &frame, &[pull]);
            assert!(solved.converged, "{layout:?}: {}", solved.residual);
            let mut after = tied.clone();
            for (id, pose) in &solved.poses {
                after.instance_mut(*id).unwrap().pose = *pose;
            }
            assert_eq!(solver::unsatisfied(&after, &frame), vec![], "{layout:?}");
            // (It did move.)
            let moved = after.instance(dragged).unwrap().pose.translation;
            assert!(moved[0] < -1.0 || moved[1] > 1.0, "{layout:?}: {moved:?}");
        }
    }

    /// A solid crosses from the kernel process as bincode, which can't have a field left
    /// out: a doubly curved face's grid with no cover (all of the face is there) is read back
    /// as it was written. (Left out when `None`, every solid with such a face failed to be
    /// read: no part of its Part Studio reached the app.)
    #[test]
    fn a_surface_grid_without_a_cover_crosses_as_bincode() {
        use crate::solid::{GridCover, Solid, SurfaceGrid};
        for cover in [
            None,
            Some(GridCover {
                cells: vec![GridCover::ALL, GridCover::PART],
                part: vec![0xf0f0],
            }),
        ] {
            let solid = Solid {
                grids: vec![SurfaceGrid {
                    face: 0,
                    rows: vec![vec![([0.0; 3], [0.0, 0.0, 1.0]); 2]; 2],
                    cover,
                }],
                ..Default::default()
            };
            let bytes = bincode::serialize(&solid).unwrap();
            let back: Solid = bincode::deserialize(&bytes).expect("the solid reads back");
            assert_eq!(back.grids, solid.grids);
        }
    }

    /// Issue 400: a document's hash is the hash of its text, made without the text being
    /// kept (a million instances are hundreds of megabytes of it).
    #[test]
    fn a_documents_hash_is_its_texts() {
        use crate::history_log::{HistoryLog, document_hash};
        for n in [0, 3, 2500] {
            let doc = document(Spec::flat(n));
            let text = ron::to_string(&doc).unwrap();
            assert_eq!(
                document_hash(&doc),
                cadrs_kernel::naming::stable_hash(text.as_bytes()),
                "{n} instances"
            );
        }
        // Two documents that differ have two.
        let (a, b) = (document(Spec::flat(3)), document(Spec::flat(4)));
        assert_ne!(document_hash(&a), document_hash(&b));
        // A log's first entry has its document's (made on another thread, waited for).
        let log = HistoryLog::start(&a, 0, "tester");
        assert_eq!(log.entries[0].hash.get(), document_hash(&a));
    }

    /// Issue 400: a document with many instances is written with an instance a line: half
    /// the text, read back the same; a small one is written as ever.
    #[test]
    fn a_big_assembly_is_stored_an_instance_a_line() {
        use crate::store::{COMPACT_FROM, pretty_config};
        let per_instance = |n: usize| {
            let text = |n| {
                let doc = document(Spec::flat(n));
                ron::ser::to_string_pretty(&doc, pretty_config(&doc, 0)).unwrap()
            };
            (text(n).len() - text(n - 1000).len()) / 1000
        };
        // (Below the limit: a field a line.)
        let small = per_instance(COMPACT_FROM);
        let big = per_instance(COMPACT_FROM + 3000);
        assert!(small > 600, "{small}");
        assert!(big < 350, "{big}");
        let doc = document(Spec::flat(COMPACT_FROM + 1));
        let text = ron::ser::to_string_pretty(&doc, pretty_config(&doc, 0)).unwrap();
        // An instance a line.
        let lines = text.lines().filter(|l| l.contains("source:")).count();
        assert_eq!(lines, COMPACT_FROM + 1);
        let back: Document = ron::from_str(&text).unwrap();
        assert_eq!(back, doc);
        // In a document's file, a level deeper, the same.
        let file = crate::store::DocumentFile {
            version: crate::store::SCHEMA_VERSION,
            meta: crate::DocumentMeta::new("tester", 0),
            document: doc.clone(),
        };
        let text = file.text().unwrap();
        assert_eq!(
            text.lines().filter(|l| l.contains("source:")).count(),
            COMPACT_FROM + 1
        );
        let back: crate::store::DocumentFile = ron::from_str(&text).unwrap();
        assert_eq!(back.document, doc);
        // A small document is written as it always was.
        let doc = document(Spec::flat(10));
        assert_eq!(
            ron::ser::to_string_pretty(&doc, pretty_config(&doc, 0)).unwrap(),
            ron::ser::to_string_pretty(&doc, ron::ser::PrettyConfig::default()).unwrap()
        );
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
            rotation: [[0.6, -0.8, 0.0], [0.8, 0.6, 0.0], [0.0, 0.0, 1.0]],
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
        // A pick through the placement is the pick of the solid it would be made into (the
        // same face, as far along the line), and leaves it a placement.
        let turned = SolidRef::placed(seed, &turned);
        let made_turned = SolidRef::from(crate::solid::Solid::placed(
            turned.placement().unwrap().0,
            turned.placement().unwrap().1,
        ));
        let mid = {
            let (lo, hi) = made_turned.bounds().unwrap();
            [0, 1, 2].map(|a| (lo[a] + hi[a]) / 2.0)
        };
        let mut hits = 0;
        for dir in [
            [0.0, 0.0, -1.0],
            [1.0, 0.0, 0.0],
            [0.3, -0.5, 0.81],
            [-0.7, 0.7, 0.1],
        ] {
            let from = [0, 1, 2].map(|a| mid[a] - 300.0 * dir[a]);
            let through = turned.pick(from, dir);
            let direct = made_turned.pick(from, dir);
            match (through, direct) {
                (Some((f, t)), Some((g, u))) => {
                    assert_eq!(f, g, "{dir:?}");
                    assert!((t - u).abs() < 1e-6, "{dir:?}: {t} {u}");
                    hits += 1;
                }
                (None, None) => {}
                other => panic!("{dir:?}: {other:?}"),
            }
        }
        assert!(hits >= 3, "{hits}");
        // A line that misses it hits nothing.
        assert_eq!(turned.pick([1e4, 1e4, 1e4], [0.0, 0.0, 1.0]), None);
        assert!(!turned.is_made());
        assert!(turned.unmade().is_some());
        assert!(made_turned.unmade().is_none());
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
            kinds: 3,
            nest: 100,
            ..Spec::flat(1000)
        };
        let doc = document(spec);
        let top = &doc.element(ASSEMBLY).unwrap().assembly;
        let module = &doc.element(MODULE).unwrap().assembly;
        assert_eq!((top.instances.len(), module.instances.len()), (10, 100));
        let shown = crate::assembly::structure::occurrences(&doc, top);
        assert_eq!(shown.len(), 1000);
    }
}
