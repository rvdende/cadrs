//! The SolidWorks feature tree, replayed as cadrs features.
//!
//! Each SolidWorks feature becomes the cadrs feature that builds the same thing, through the
//! command layer. What links them:
//!
//! - **Coordinates.** SolidWorks' model space is +Y up, cadrs's +Z up: a SolidWorks point
//!   `(x, y, z)` (metres) is cadrs's `(x, −z, y)` (mm). That puts SolidWorks' Front, Top and
//!   Right planes, axes and all, exactly on cadrs's (Onshape's) Front, Top and Right.
//! - **Sketches** are drawn entity by entity; each SolidWorks entity's cadrs curve is kept
//!   ([`SketchMap`]), for the faces later features name by it. Relations and dimensions are
//!   added where they hold the geometry where SolidWorks solved it.
//! - **Faces and edges**: SolidWorks names a face by the feature that made it and how (the side
//!   swept from sketch entity N, the start or end cap) and an edge by its two faces; cadrs names
//!   them the same way ([`FaceOrigin::Side`], [`FaceOrigin::Cap`], [`EdgeName`]), so a fillet's
//!   edges are found by name in the parts built so far.

use std::collections::HashMap;

use cadrs_core::applied::{ChamferFeature, ChamferType, EdgeOrFace, FilletFeature, ShellFeature};
use cadrs_core::commands::{AddFeature, AddSketch, EditSketch, RenameFeature};
use cadrs_core::document::{
    AxisRef, BooleanOp, EdgeRef, EndCondition, EndType, ExtrudeFeature, FaceRef, FeatureKind,
    RevolveFeature, RevolveType,
};
use cadrs_core::ids::{ElementId, FeatureId};
use cadrs_core::parts::Part;
use cadrs_core::plane::{PlaneEntity, PlaneFeature, PlaneType};
use cadrs_sketch::constraint::{ConstraintSpec, CurveSpec, Orient, PointSpec};
use cadrs_sketch::{
    CurveId, Dimension, DimensionKind, FaceName, FaceOrigin, PlaneFrame, PlaneRef, Sketch,
    SketchOp, Vec2, Vec3,
};
use cadrs_sldprt::features::{
    self as sw, External, FeatureKind as SwKind, SkEntity, SurfHow, SurfId, TopoName,
};

use crate::report::{FeatureOutcome, FeatureReport};
use crate::{ImportReport, Shape, Studio};

/// A SolidWorks point (metres, +Y up) in cadrs's model space (mm, +Z up).
pub fn to_cadrs(p: [f64; 3]) -> Vec3 {
    [p[0] * 1000.0, -p[2] * 1000.0, p[1] * 1000.0]
}

/// A SolidWorks direction in cadrs's model space.
pub fn dir_to_cadrs(d: [f64; 3]) -> Vec3 {
    [d[0], -d[2], d[1]]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// A sketch's frame in cadrs's model space: origin (mm) and axes.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    pub origin: Vec3,
    pub x: Vec3,
    pub y: Vec3,
    pub normal: Vec3,
}

impl Frame {
    /// From a SolidWorks origin and a rotation whose columns are x, y and the normal (`None`:
    /// the identity, the Front plane).
    fn from_sw(origin: [f64; 3], rotation: Option<[[f64; 3]; 3]>) -> Self {
        let r = rotation.unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let col = |k: usize| dir_to_cadrs([r[0][k], r[1][k], r[2][k]]);
        Self {
            origin: to_cadrs(origin),
            x: col(0),
            y: col(1),
            normal: col(2),
        }
    }

    /// A SolidWorks sketch point (metres, sketch coordinates) in cadrs's model space.
    fn world(&self, x: f64, y: f64) -> Vec3 {
        let (x, y) = (x * 1000.0, y * 1000.0);
        [
            self.origin[0] + self.x[0] * x + self.y[0] * y,
            self.origin[1] + self.x[1] * x + self.y[1] * y,
            self.origin[2] + self.x[2] * x + self.y[2] * y,
        ]
    }
}

/// How a SolidWorks sketch's entities map to cadrs.
#[derive(Debug, Clone, Default)]
pub struct SketchMap {
    pub feature: FeatureId,
    /// Line index → curve.
    pub lines: HashMap<usize, CurveId>,
    /// Arc index → curve.
    pub arcs: HashMap<usize, CurveId>,
    /// SolidWorks entity id (a line's or arc's `id`) → curve.
    pub by_id: HashMap<i32, CurveId>,
    /// Each curve by its SolidWorks curve identifier (what a contour chooser names).
    pub by_curve: HashMap<u32, CurveId>,
    /// The cadrs plane it was drawn on and its frame, and the SolidWorks frame.
    pub plane: Option<PlaneRef>,
    pub sw_frame: Option<Frame>,
}

/// A face as a name pattern: made by operation `op`, as …
#[derive(Debug, Clone, PartialEq)]
enum Pat {
    /// … the side swept from one of these curves.
    Side(FeatureId, Vec<u64>),
    /// … the start (false) or end (true) cap.
    Cap(FeatureId, bool),
    /// … any face it made (a fillet's face, a face named by the feature alone).
    Any(FeatureId),
}

impl Pat {
    fn matches(&self, f: &FaceName) -> bool {
        match self {
            Pat::Side(op, curves) => {
                f.op == op.0
                    && matches!(f.origin, FaceOrigin::Side { curve, .. } if curves.contains(&curve))
            }
            Pat::Cap(op, end) => {
                f.op == op.0 && matches!(f.origin, FaceOrigin::Cap { end: e, .. } if e == *end)
            }
            Pat::Any(op) => f.op == op.0,
        }
    }
}

/// Where a SolidWorks dimension went: the cadrs parameter that holds it.
#[derive(Debug, Clone)]
pub struct DimLink {
    /// The SolidWorks feature it belongs to.
    pub sw_feature: u32,
    pub key: DimKey,
    pub target: cadrs_core::configuration::ParamTarget,
    /// An angle (degrees in cadrs, radians in the file), else a length.
    pub angle: bool,
}

/// A SolidWorks dimension within its feature.
#[derive(Debug, Clone, PartialEq)]
pub enum DimKey {
    /// A feature's dimension, by its name (`D1`).
    Named(String),
    /// A sketch's dimension, by its index in [`sw::Sketch::dimensions`].
    Sketch(usize),
}

/// What the replay made of the tree: the cadrs feature of each SolidWorks one, and where each
/// dimension went.
#[derive(Debug, Clone, Default)]
pub struct ReplayMap {
    pub features: HashMap<u32, FeatureId>,
    pub links: Vec<DimLink>,
    /// Features the tree doesn't pin down (a cut from a face the names don't find): the cadrs
    /// feature and the ways it could be, the one replayed first. The configurations' saved
    /// bodies choose ([`crate::configurations::check_rows`]).
    pub alternatives: Vec<(FeatureId, Vec<FeatureKind>)>,
    /// Features suppressed because SolidWorks' body stands in for them: they stay suppressed
    /// in every configuration.
    pub stood_in: std::collections::HashSet<FeatureId>,
}

/// A feature's own dimensions (not its sketch's), with whether each is an angle.
pub fn feature_dims(kind: &SwKind) -> Vec<(&sw::Dimension, bool)> {
    let pairs: Vec<(&Option<sw::Dimension>, bool)> = match kind {
        SwKind::Extrude(x) => vec![(&x.depth, false), (&x.depth2, false)],
        SwKind::Revolve(x) => vec![(&x.angle, true), (&x.angle2, true)],
        SwKind::Fillet(x) => vec![(&x.dimension, false)],
        SwKind::Chamfer(x) => vec![(&x.distance, false), (&x.second, true)],
        SwKind::Shell(x) => vec![(&x.thickness, false)],
        SwKind::Plane(x) => vec![(&x.offset, false)],
        _ => Vec::new(),
    };
    pairs
        .into_iter()
        .filter_map(|(d, angle)| d.as_ref().map(|d| (d, angle)))
        .collect()
}

struct Replay<'a> {
    /// Sheet metal: the plane of the plate's sketch (where the flat sketch's bend lines lie)
    /// and the SolidWorks sketch frame on it.
    sheet: Option<(PlaneRef, Frame)>,
    /// Sketches whose geometry another feature drew (a Process-Bends' flat sketch).
    drawn: std::collections::HashSet<u32>,
    /// Features suppressed where SolidWorks' body stands in (gone from the part: nothing after
    /// can pattern or mirror them).
    stood_in: std::collections::HashSet<FeatureId>,
    /// Reference axes, by SolidWorks feature: a point on each and its direction (cadrs space).
    axes: HashMap<u32, (Vec3, Vec3)>,
    /// The sketches replayed, in order, and those a feature has used.
    sketch_order: Vec<u32>,
    consumed: std::collections::HashSet<u32>,
    /// The saved configuration's partition and its deltas (the bodies after each feature),
    /// when the part has no imported bodies (those are outside the deltas).
    partition: Option<(Vec<u8>, Vec<Vec<u8>>)>,
    /// SolidWorks' saved body as STEP, where the tree reads only partly.
    final_step: Option<String>,
    /// The last feature checked doesn't leave the part as saved (as it must, when it's the
    /// tree's last that changes the body).
    last_unmatched: bool,
    /// The body SolidWorks had after each rollback mark, as imported (cached).
    saved_at: HashMap<u32, Option<(Shape, Vec<Part>)>>,
    /// Features checked against SolidWorks' body after them, and how many matched.
    checked: (usize, usize),
    links: Vec<DimLink>,
    alternatives: Vec<(FeatureId, Vec<FeatureKind>)>,
    s: &'a mut Studio,
    el: ElementId,
    tree: &'a sw::FeatureTree,
    /// SolidWorks feature id → the cadrs feature made from it.
    features: HashMap<u32, FeatureId>,
    sketches: HashMap<u32, SketchMap>,
    /// SolidWorks plane id → its frame (cadrs space) and the cadrs plane made for it.
    planes: HashMap<u32, (Frame, Option<PlaneRef>)>,
    /// The body SolidWorks saved, to tell a wrong direction from a right one.
    exact: Option<Shape>,
    /// The parts as of the last feature.
    parts: Vec<Part>,
    /// The bodies imported into the part (`Config-N-FeatureBodies/LocalBodies`), each a
    /// Parasolid section, and how many the imported-body features have used.
    /// `LocalBodies`' sections, each with the name of the feature it is the body of
    /// (`<feature>` or `<feature>_<n>`), and whether one was imported.
    local_bodies: Vec<(Option<String>, Vec<u8>)>,
    local_taken: Vec<bool>,
}

/// Replays the active configuration's feature tree of `sw` into Part Studio `el`.
pub fn replay(
    s: &mut Studio,
    el: ElementId,
    sw: &cadrs_sldprt::SwDocument,
    report: &mut ImportReport,
) -> ReplayMap {
    let Some(tree) = sw.active_feature_tree() else {
        report
            .notes
            .push("the file has no feature tree this reader knows".into());
        return ReplayMap::default();
    };
    if let Some(e) = &tree.error {
        report
            .notes
            .push(format!("the feature tree reads only partly: {e}"));
    }
    let local_bodies = sw
        .active_config()
        .map(|n| sw.local_bodies(n))
        .unwrap_or_default();
    let imports = tree.features.iter().any(|f| {
        matches!(f.kind, SwKind::ImportedBody | SwKind::ImportedSurface)
            || matches!(
                f.class.as_str(),
                "moBaseBody_c" | "moMBimport_c" | "moRefSurface_c"
            )
    });
    // (the saved body as a whole, whatever the tree holds: for a stand-in of its unread end)
    // (and for an imported body whose own isn't in the file, the part's only body)
    let single_import = tree
        .features
        .iter()
        .filter(|f| {
            !builds_nothing(&f.class)
                && !matches!(
                    f.kind,
                    SwKind::Sketch(_) | SwKind::Plane(_) | SwKind::RefAxis(_)
                )
        })
        .count()
        == 1
        && (imports
            || tree
                .features
                .iter()
                .any(|f| matches!(f.kind, SwKind::SplitBody(_))));
    let final_step = (tree.error.is_some() || single_import)
        .then(|| cadrs_core::import::solidworks_document_step(sw).ok())
        .flatten()
        .filter(|o| o.bodies > 0)
        .map(|o| o.step);
    let partition = (!imports)
        .then(|| {
            let n = sw.active_config()?;
            let name = sw
                .partition_streams()
                .into_iter()
                .find(|p| p.0 == n)?
                .1
                .to_string();
            let stream = sw.streams.streams.get(&name)?;
            let mut sections = cadrs_sldprt::container::sections(stream, 0);
            if sections.is_empty() {
                return None;
            }
            let first = sections.remove(0);
            Some((first, sections))
        })
        .flatten();
    let mut r = Replay {
        sheet: None,
        drawn: std::collections::HashSet::new(),
        stood_in: std::collections::HashSet::new(),
        axes: HashMap::new(),
        sketch_order: Vec::new(),
        consumed: std::collections::HashSet::new(),
        partition,
        final_step,
        last_unmatched: false,
        saved_at: HashMap::new(),
        checked: (0, 0),
        links: Vec::new(),
        alternatives: Vec::new(),
        local_taken: vec![false; local_bodies.len()],
        local_bodies,
        s,
        el,
        tree: &tree,
        features: HashMap::new(),
        sketches: HashMap::new(),
        planes: HashMap::new(),
        exact: report.exact,
        parts: Vec::new(),
    };
    for f in &tree.features {
        r.feature(f, report);
    }
    // The tree read only partly: the features after where it stopped aren't replayed, so
    // SolidWorks' saved body stands in for them (the history up to there kept, suppressed).
    // (Or the tree's last feature that changes the body wasn't replayed, or didn't build
    // SolidWorks' body: the saved body for it too.)
    let last_skipped = report
        .features
        .iter()
        .rev()
        .find(|x| {
            !matches!(x.outcome, FeatureOutcome::Ignored)
                && !x.kind.contains("ProfileFeature")
                && !x.kind.starts_with("moRef")
        })
        .is_some_and(|x| {
            // (or replayed but not SolidWorks' body, where its own stand-in didn't take)
            matches!(x.outcome, FeatureOutcome::Skipped(_))
                || (x.outcome == FeatureOutcome::Partial
                    && x.notes
                        .iter()
                        .any(|n| n.starts_with("differs from SolidWorks' body after it")))
        });
    // (or the last feature built SolidWorks' body after it, and the part as saved is still
    // another: something after it the tree doesn't hold)
    let last_built = report
        .features
        .iter()
        .rev()
        .find(|x| {
            !matches!(x.outcome, FeatureOutcome::Ignored)
                && !x.kind.contains("ProfileFeature")
                && !x.kind.starts_with("moRef")
        })
        .is_some_and(|x| matches!(x.outcome, FeatureOutcome::Full | FeatureOutcome::Partial));
    // (not where every feature replayed in full and the part is close to the saved one: cadrs's
    // exact construction kept, as the report accepts it)
    let all_full = report
        .features
        .iter()
        .all(|x| matches!(x.outcome, FeatureOutcome::Full | FeatureOutcome::Ignored));
    let final_close = r
        .exact
        .zip(Shape::of(&r.parts))
        .is_some_and(|(e, g)| e.close(&g));
    // (or the last body feature replayed only in part (a feature the tree's read stepped over,
    // 2f121983's last cut) and the part isn't close to the saved one)
    let last_partial = report
        .features
        .iter()
        .rev()
        .find(|x| {
            !matches!(x.outcome, FeatureOutcome::Ignored)
                && !x.kind.contains("ProfileFeature")
                && !x.kind.starts_with("moRef")
        })
        .is_some_and(|x| x.outcome == FeatureOutcome::Partial);
    let last_skipped = last_skipped
        || (last_built && r.last_unmatched && !(all_full && final_close))
        || (last_partial && !final_close);
    if tree.error.is_none() && last_skipped && r.final_step.is_none() {
        r.final_step = cadrs_core::import::solidworks_document_step(sw)
            .ok()
            .filter(|o| o.bodies > 0)
            .map(|o| o.step);
    }
    if (tree.error.is_some() || last_skipped) && r.tail_stand_in() {
        let (name, kind, why) = if tree.error.is_some() {
            (
                "(the features not read)",
                "the feature tree reads only partly",
                "the features after where the tree's read stopped aren't replayed",
            )
        } else {
            (
                "(the last features)",
                "the last features weren't replayed",
                "SolidWorks' saved body stands in for the last features, which weren't replayed",
            )
        };
        report.features.push(FeatureReport {
            name: name.into(),
            kind: kind.into(),
            outcome: FeatureOutcome::StandIn(why.into()),
            notes: Vec::new(),
        });
    }
    if r.checked.0 > 0 {
        report.notes.push(format!(
            "{} of {} features checked build SolidWorks' body after them",
            r.checked.1, r.checked.0
        ));
    }
    ReplayMap {
        features: r.features,
        links: r.links,
        alternatives: r.alternatives,
        stood_in: r.stood_in,
    }
}

impl Replay<'_> {
    fn feature_by_id(&self, id: u32) -> Option<&sw::Feature> {
        fn find(list: &[sw::Feature], id: u32) -> Option<&sw::Feature> {
            list.iter().find(|f| f.id == id)
        }
        find(&self.tree.features, id)
    }

    fn feature(&mut self, f: &sw::Feature, report: &mut ImportReport) {
        let mut fr = FeatureReport {
            name: f.name.clone(),
            kind: f.class.clone(),
            outcome: FeatureOutcome::Full,
            notes: Vec::new(),
        };
        // An imported body needs nothing from the tree but its order: by class, even where the
        // reader stepped over it.
        let imported = matches!(
            f.class.as_str(),
            "moBaseBody_c" | "moMBimport_c" | "moRefSurface_c"
        );
        let result = match &f.kind {
            _ if imported => self.imported_body(f, &mut fr),
            SwKind::Material { name } => {
                // The material's name is the node's ("Material <not specified>" when none).
                let n = if name.is_empty() { &f.name } else { name };
                if !n.is_empty() && !n.starts_with("Material <") {
                    report.material = Some((n.clone(), None));
                }
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }
            // A reference axis builds nothing; kept (cadrs space) for what turns about it.
            SwKind::RefAxis(a) => {
                self.axes
                    .insert(f.id, (to_cadrs(a.start), dir_to_cadrs(a.direction)));
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }
            SwKind::Folder | SwKind::Origin => {
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }
            SwKind::Plane(p) => self.plane(f, p, &mut fr),
            // A flat sketch Process-Bends drew its bend lines from.
            SwKind::Sketch(_) if self.drawn.contains(&f.id) => {
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }
            // A hole's profile sketch: the hole's own sizes stand for it.
            SwKind::Sketch(_)
                if self.tree.features.iter().any(
                    |h| matches!(&h.kind, SwKind::Hole(x) if x.profile_sketch == Some(f.id)),
                ) =>
            {
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }
            SwKind::Sketch(sk) => self.sketch(f, sk, &mut fr),
            SwKind::Extrude(x) => self.extrude(f, x, &mut fr),
            SwKind::Revolve(x) => self.revolve(f, x, &mut fr),
            SwKind::Fillet(x) => self.fillet(f, x, &mut fr),
            SwKind::Chamfer(x) => self.chamfer(f, x, &mut fr),
            SwKind::Shell(x) => self.shell(f, x, &mut fr),
            SwKind::Loft(x) => self.loft(f, x, &mut fr),
            SwKind::SplitLine(x) => self.split_line(f, x, &mut fr),
            SwKind::CircularPattern(x) => self.circular_pattern(f, x, &mut fr),
            SwKind::ImportedBody => self.imported_body(f, &mut fr).map(|()| {
                if f.class == "moMirrorStock_c" {
                    self.mirror_stock(f, &mut fr);
                }
            }),
            // A surface imported into the part (its sheet is the next LocalBodies section too).
            SwKind::ImportedSurface => self.imported_body(f, &mut fr),
            SwKind::Mirror(x) => self.mirror(f, x, &mut fr),
            SwKind::LinearPattern(x) => self.linear_pattern(f, x, &mut fr),
            // Objects that build nothing (history items, folders, the origin, references,
            // sketch entities and dimensions the reader stepped over as if features).
            SwKind::Unknown if builds_nothing(&f.class) => {
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }
            SwKind::Hole(x) => self.hole(f, x, &mut fr),
            SwKind::DeleteBody(x) => self.delete_body(f, x, &mut fr),
            SwKind::Scale(x) => self.scale(f, x, &mut fr),
            SwKind::MoveFace(x) => self.move_face(f, x, &mut fr),
            SwKind::Draft(x) => self.draft(f, x, &mut fr),
            SwKind::SplitBody(x) => self.split_body(f, x, &mut fr),
            SwKind::Dome(x) => self.dome(f, x, &mut fr),
            SwKind::Sketch3D(x) => self.sketch_3d(f, x, &mut fr),
            SwKind::SheetMetal(x) => self.sheet_metal(f, x, &mut fr),
            // (A flat plate stays as it is; the sharp sketch after it holds nothing to build.)
            SwKind::FlattenBends(_) => {
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }
            SwKind::ProcessBends(x) => self.process_bends(f, x, &mut fr),
            // Built by the Process-Bends they belong to.
            SwKind::Bend(_) => {
                fr.outcome = FeatureOutcome::Ignored;
                Ok(())
            }

            SwKind::Sweep(_) => Err("a sweep is not replayed yet".into()),
            SwKind::Unknown => Err(format!("{} is not read yet", f.class)),
        };
        if let Err(why) = result {
            // SolidWorks' body after it stands in, where the part's deltas give it.
            fr.outcome = if self.stand_in(f) {
                FeatureOutcome::StandIn(why)
            } else {
                FeatureOutcome::Skipped(why)
            };
        } else if fr.outcome == FeatureOutcome::Full && !fr.notes.is_empty() {
            fr.outcome = FeatureOutcome::Partial;
        }
        // Checked against the body SolidWorks had after this feature.
        if matches!(fr.outcome, FeatureOutcome::Full | FeatureOutcome::Partial)
            && let Some(want) = self.shape_after(f)
        {
            // (checked against the part as saved: the tree's last feature)
            // (whether the part as saved isn't this feature's body: for the tree's last
            // feature, something after it, not in the tree, changed the body)
            // (only where it was checked at its own mark)
            let got = Shape::of(&self.parts);
            let at_mark = self
                .mark_after(f)
                .and_then(|m| self.saved_shape_at(m))
                .is_some_and(|m| got.is_some_and(|g| m.close(&g)));
            self.last_unmatched = at_mark
                && self.exact.is_some_and(|e| {
                    !got.is_some_and(|g| e.matches(&g) || e.close(&g))
                        || e.faces != got.map_or(0, |g| g.faces)
                        || (e.volume - got.map_or(0.0, |g| g.volume)).abs() > 1e-6 * e.volume.abs()
                });
            self.checked.0 += 1;
            match Shape::of(&self.parts) {
                Some(got) if want.close(&got) => self.checked.1 += 1,
                got => {
                    // Not even the same design built another way (`Shape::close`): SolidWorks'
                    // body stands in, so what follows builds on the right body (the feature is
                    // kept, suppressed, with those before it). A part that differs from the
                    // saved one is the less accurate result.
                    let far = true;
                    let got = got.map_or("no solid".to_string(), |g| {
                        format!("{:.3} mm³, {} faces", g.volume, g.faces)
                    });
                    let why = format!(
                        "differs from SolidWorks' body after it ({:.3} mm³, {} faces): {got}",
                        want.volume, want.faces
                    );
                    if far && self.stand_in(f) {
                        fr.outcome = FeatureOutcome::StandIn(why);
                    } else {
                        fr.notes.push(why);
                        if fr.outcome == FeatureOutcome::Full {
                            fr.outcome = FeatureOutcome::Partial;
                        }
                    }
                }
            }
        }
        report.features.push(fr);
    }

    /// Adds `kind` as feature `f`, named as in SolidWorks, and rebuilds.
    fn add(
        &mut self,
        f: &sw::Feature,
        base: &str,
        kind: FeatureKind,
        fr: &mut FeatureReport,
    ) -> Result<FeatureId, String> {
        let id = FeatureId::new();
        self.s
            .run(&AddFeature {
                element: self.el,
                feature: id,
                base_name: base.into(),
                kind,
            })
            .map_err(|e| e.to_string())?;
        self.rename(id, &f.name);
        self.features.insert(f.id, id);
        self.rebuild(id, fr);
        self.link_dims(f, id);
        Ok(id)
    }

    /// Records which field of cadrs feature `id` holds each of `f`'s dimensions: the field
    /// showing its value.
    fn link_dims(&mut self, f: &sw::Feature, id: FeatureId) {
        let Some(feature) = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(id))
            .cloned()
        else {
            return;
        };
        let slots = cadrs_core::configuration::parameter_slots(&feature);
        let mut used = vec![false; slots.len()];
        for (d, angle) in feature_dims(&f.kind) {
            let want = if angle {
                format!("{} deg", fmt_num(d.value.to_degrees()))
            } else {
                format!("{} mm", fmt_num(d.value * 1000.0))
            };
            let Some(k) = (0..slots.len()).find(|&k| !used[k] && slots[k].2 == want) else {
                continue;
            };
            used[k] = true;
            let occurrence = slots[..k].iter().filter(|s| s.0 == slots[k].0).count() as u32;
            self.links.push(DimLink {
                sw_feature: f.id,
                key: DimKey::Named(d.name.clone()),
                target: cadrs_core::configuration::ParamTarget::Field {
                    feature: id,
                    label: slots[k].0.to_string(),
                    occurrence,
                },
                angle,
            });
        }
    }

    fn rename(&mut self, id: FeatureId, name: &str) {
        let _ = self.s.run(&RenameFeature {
            element: self.el,
            feature: id,
            name: name.to_string(),
        });
    }

    /// Rebuilds, noting feature `id`'s rebuild error.
    fn rebuild(&mut self, id: FeatureId, fr: &mut FeatureReport) {
        if let Some(b) = self.s.build(self.el) {
            if let Some((_, e)) = b.errors.iter().find(|(f, _)| *f == id) {
                fr.notes.push(format!("rebuild error: {e}"));
            }
            self.parts = b.parts.clone();
        }
    }

    /// The shape of the body SolidWorks had at rollback mark `mark` (after a feature), imported
    /// into a scratch Part Studio; `None` when the part's deltas don't give it.
    /// The rollback mark of SolidWorks' body after feature `f`: its own, or (one the reader
    /// didn't find) [`FINAL`], the part as saved, when no feature after it builds anything.
    /// SolidWorks' body after `f`: at its mark, or for the tree's last feature that changes the
    /// body (with no mark after it), the part as saved.
    fn shape_after(&mut self, f: &sw::Feature) -> Option<Shape> {
        if let Some(m) = self.mark_after(f)
            && let Some(sh) = self.saved_shape_at(m)
        {
            return Some(sh);
        }
        // (not for a suppressed feature: the part as saved doesn't hold it)
        if self.tree.error.is_some() || f.is_suppressed() {
            return None;
        }
        let i = self.tree.features.iter().position(|x| x.id == f.id)?;
        let last = self.tree.features[i + 1..].iter().all(|x| {
            x.is_suppressed()
                || builds_nothing(&x.class)
                || matches!(
                    x.kind,
                    SwKind::Folder
                        | SwKind::Origin
                        | SwKind::Material { .. }
                        | SwKind::Plane(_)
                        | SwKind::Sketch(_)
                        | SwKind::RefAxis(_)
                )
        });
        (last && !builds_nothing(&f.class))
            .then_some(self.exact)
            .flatten()
    }

    fn mark_after(&self, f: &sw::Feature) -> Option<u32> {
        if f.mark.is_some() {
            return f.mark;
        }
        // The next mark, where everything between builds nothing (a cosmetic thread after a
        // hole has one: the body is the same).
        if let Some(i) = self.tree.features.iter().position(|x| x.id == f.id) {
            for x in &self.tree.features[i + 1..] {
                let nothing = x.is_suppressed()
                    || matches!(
                        x.kind,
                        SwKind::Folder
                            | SwKind::Origin
                            | SwKind::Material { .. }
                            | SwKind::Plane(_)
                            | SwKind::Sketch(_)
                            | SwKind::RefAxis(_)
                    )
                    || (matches!(x.kind, SwKind::Unknown) && builds_nothing(&x.class));
                if !nothing {
                    break;
                }
                if x.mark.is_some() && !matches!(x.kind, SwKind::Sketch(_)) {
                    return x.mark;
                }
            }
        }
        // Only a tree read to its end says nothing builds after it.
        // (not for a suppressed feature: the part as saved doesn't hold it)
        if self.tree.error.is_some() || f.is_suppressed() {
            return None;
        }
        let i = self.tree.features.iter().position(|x| x.id == f.id)?;
        let builds = |x: &sw::Feature| {
            !x.is_suppressed()
                && !matches!(
                    x.kind,
                    SwKind::Folder
                        | SwKind::Origin
                        | SwKind::Material { .. }
                        | SwKind::Plane(_)
                        | SwKind::Sketch(_)
                        | SwKind::RefAxis(_)
                )
                && !(matches!(x.kind, SwKind::Unknown) && builds_nothing(&x.class))
        };
        (!self.tree.features[i + 1..].iter().any(builds)).then_some(FINAL)
    }

    fn saved_shape_at(&mut self, mark: u32) -> Option<Shape> {
        self.saved_at(mark).map(|(s, _)| s)
    }

    /// The parts SolidWorks had at rollback mark `mark`, with their shape (cached).
    fn saved_at(&mut self, mark: u32) -> Option<(Shape, Vec<Part>)> {
        if let Some(s) = self.saved_at.get(&mark) {
            return s.clone();
        }
        let shape = (|| {
            let (partition, deltas) = self.partition.as_ref()?;
            let step = if mark == FINAL {
                cadrs_parasolid::transmit_to_step(partition).ok()?
            } else {
                let deltas: Vec<&[u8]> = deltas.iter().map(Vec::as_slice).collect();
                let file = cadrs_parasolid::partition_at_mark(partition, &deltas, mark).ok()?;
                cadrs_parasolid::file_to_step(&file, "part").ok()?
            };
            if step.bodies == 0 {
                return None;
            }
            let el = ElementId::new();
            self.s
                .run(&cadrs_core::commands::AddElement {
                    id: el,
                    kind: cadrs_core::commands::NewElementKind::PartStudio,
                    name: Some(format!("mark {mark}")),
                    after: None,
                })
                .ok()?;
            let ok = self
                .s
                .run(&cadrs_core::import::AddImport {
                    element: el,
                    feature: FeatureId::new(),
                    file_name: format!("mark-{mark}.step"),
                    bytes: std::sync::Arc::new(step.step.into_bytes()),
                    y_axis_up: true,
                    units: None,
                })
                .is_ok();
            let parts = if ok { self.s.parts(el) } else { Vec::new() };
            let _ = self.s.run(&cadrs_core::commands::DeleteElement { id: el });
            Shape::of(&parts).map(|s| (s, parts))
        })();
        self.saved_at.insert(mark, shape.clone());
        shape
    }

    /// The edges of the parts now that SolidWorks' body after feature `f` no longer has: their
    /// middles off its surface (by more than `away` mm). What a fillet or chamfer whose edges
    /// the tree doesn't name rounded or cut.
    fn edges_gone_after(&mut self, f: &sw::Feature, away: f64) -> Vec<EdgeOrFace> {
        let Some((_, after)) = self.mark_after(f).and_then(|m| self.saved_at(m)) else {
            return Vec::new();
        };
        let tris: Vec<[Vec3; 3]> = after
            .iter()
            .flat_map(|p| {
                let s = &p.solid;
                s.indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|t| {
                        [
                            s.positions[t[0] as usize],
                            s.positions[t[1] as usize],
                            s.positions[t[2] as usize],
                        ]
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut out = Vec::new();
        for part in &self.parts {
            for e in &part.solid.edges {
                if e.points.is_empty() {
                    continue;
                }
                // (The middle along it: a straight edge has only its two ends.)
                let m = e.midpoint();
                let d = tris
                    .iter()
                    .map(|t| point_triangle_distance(m, t))
                    .fold(f64::INFINITY, f64::min);
                if std::env::var_os("CADRS_SW_DEBUG").is_some() {
                    eprintln!(
                        "edge mid {m:?} {} points: {d:.4} from the body after",
                        e.points.len()
                    );
                }
                if d > away {
                    out.push(EdgeOrFace::Edge(EdgeRef {
                        part: part.id,
                        edge: e.name,
                        seed: m,
                    }));
                }
            }
        }
        out
    }

    /// Puts SolidWorks' body after feature `f` (which wasn't replayed) in its place: an Import
    /// of it, the part features before it suppressed (kept, as the history they are). The replay
    /// goes on from that body.
    /// SolidWorks' saved body in place of everything replayed so far (suppressed), when the
    /// parts the replay has aren't it: for the features after a partly read tree.
    fn tail_stand_in(&mut self) -> bool {
        let Some(step) = self.final_step.clone() else {
            return false;
        };
        let (Some(want), got) = (self.exact, Shape::of(&self.parts)) else {
            return false;
        };
        if got.is_some_and(|g| want.matches(&g) || want.same_but_faces(&g)) {
            return false;
        }
        let earlier: Vec<FeatureId> = self
            .s
            .doc
            .element(self.el)
            .map(|e| {
                e.features()
                    .iter()
                    .filter(|x| x.is_part_feature())
                    .map(|x| x.id)
                    .collect()
            })
            .unwrap_or_default();
        self.stood_in.extend(earlier.iter().copied());
        if !earlier.is_empty() {
            let _ = self.s.run(&cadrs_core::commands::SetSuppressed {
                element: self.el,
                features: earlier,
                suppressed: true,
                label: "Suppress".into(),
            });
        }
        let id = FeatureId::new();
        if self
            .s
            .run(&cadrs_core::import::AddImport {
                element: self.el,
                feature: id,
                file_name: "Saved body.step".into(),
                bytes: std::sync::Arc::new(step.into_bytes()),
                y_axis_up: true,
                units: None,
            })
            .is_err()
        {
            return false;
        }
        self.rename(id, "Features not read (SolidWorks body)");
        let mut scratch = FeatureReport {
            name: String::new(),
            kind: String::new(),
            outcome: FeatureOutcome::Full,
            notes: Vec::new(),
        };
        self.rebuild(id, &mut scratch);
        true
    }

    fn stand_in(&mut self, f: &sw::Feature) -> bool {
        let Some(mark) = f.mark else { return false };
        // Only for a feature that changed the body (not a sketch, a plane): the body after it
        // must differ from the parts the replay has.
        match (self.saved_shape_at(mark), Shape::of(&self.parts)) {
            (Some(want), Some(got)) if want.close(&got) => return false,
            (None, _) => return false,
            _ => {}
        }
        let Some((partition, deltas)) = self.partition.as_ref() else {
            return false;
        };
        let deltas: Vec<&[u8]> = deltas.iter().map(Vec::as_slice).collect();
        let Ok(file) = cadrs_parasolid::partition_at_mark(partition, &deltas, mark) else {
            return false;
        };
        let Ok(step) = cadrs_parasolid::file_to_step(&file, "part") else {
            return false;
        };
        if step.bodies == 0 {
            return false;
        }
        // (debugging: each stand-in's STEP, by its mark, to see what the import makes of it)
        if let Some(dir) = std::env::var_os("CADRS_SW_STEP_DIR") {
            let _ = std::fs::write(
                std::path::Path::new(&dir).join(format!("{mark}.step")),
                &step.step,
            );
        }
        let earlier: Vec<FeatureId> = self
            .s
            .doc
            .element(self.el)
            .map(|e| {
                e.features()
                    .iter()
                    .filter(|x| x.is_part_feature())
                    .map(|x| x.id)
                    .collect()
            })
            .unwrap_or_default();
        self.stood_in.extend(earlier.iter().copied());
        if !earlier.is_empty() {
            let _ = self.s.run(&cadrs_core::commands::SetSuppressed {
                element: self.el,
                features: earlier,
                suppressed: true,
                label: "Suppress".into(),
            });
        }
        let id = FeatureId::new();
        if self
            .s
            .run(&cadrs_core::import::AddImport {
                element: self.el,
                feature: id,
                file_name: format!("{}.step", f.name),
                bytes: std::sync::Arc::new(step.step.into_bytes()),
                y_axis_up: true,
                units: None,
            })
            .is_err()
        {
            return false;
        }
        self.rename(id, &format!("{} (SolidWorks body)", f.name));
        // (Not mapped as `f`: a pattern or mirror of `f` would copy the whole body.)
        self.features.remove(&f.id);
        let mut scratch = FeatureReport {
            name: String::new(),
            kind: String::new(),
            outcome: FeatureOutcome::Full,
            notes: Vec::new(),
        };
        self.rebuild(id, &mut scratch);
        true
    }

    /// Whether the parts now are SolidWorks' body after feature `f` (`None`: not known).
    /// A hole wizard feature as a cadrs Hole. Where its holes are comes from SolidWorks' body
    /// after it: the cylinders and cones about axes the part didn't have, one hole per axis,
    /// drilled from the end with the head (a counterbore or countersink) or away from the drill
    /// point. The holes on each entry plane are the points of a sketch on it; the sizes are the
    /// holes' own (the reader's where the body shows no head). The end (blind to the depth
    /// measured, through all, up to next) is the one that builds SolidWorks' body.
    fn hole(
        &mut self,
        f: &sw::Feature,
        h: &sw::Hole,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::applied::HoleFeature;
        use cadrs_core::hole::{HoleEnd, HoleSpec, HoleStyle, HoleType, Length};
        use cadrs_kernel::SurfaceKind as K;
        let mark = self
            .mark_after(f)
            .ok_or("where its holes are is not read (no body after it)")?;
        let (_, after) = self
            .saved_at(mark)
            .ok_or("SolidWorks' body after it is not read")?;
        // Faces of revolution: point on the axis, unit direction, radius, cone?, their points.
        type Rev = (Vec3, Vec3, f64, bool, Vec<Vec3>);
        let revs = |parts: &[Part]| -> Vec<Rev> {
            let mut out = Vec::new();
            for p in parts {
                let sol = &p.solid;
                for face in &sol.faces {
                    let cone = match face.kind {
                        Some(K::Cylinder) => false,
                        Some(K::Cone) => true,
                        _ => continue,
                    };
                    let (Some((o, d)), Some(r)) = (face.axis, face.radius) else {
                        continue;
                    };
                    let pts: Vec<Vec3> = sol.indices
                        [3 * face.first_triangle..3 * (face.first_triangle + face.triangle_count)]
                        .iter()
                        .map(|&i| sol.positions[i as usize])
                        .collect();
                    out.push((o, d, r, cone, pts));
                }
            }
            out
        };
        let same_line = |a: &Rev, o: Vec3, d: Vec3| {
            norm3(cross(a.1, d)) < 1e-6 && {
                let w = sub(a.0, o);
                norm3(sub(w, scale3(d, dot(w, d)))) < 1e-3
            }
        };
        let before = revs(&self.parts);
        let new: Vec<Rev> = revs(&after)
            .into_iter()
            .filter(|a| {
                !before
                    .iter()
                    .any(|b| b.3 == a.3 && (b.2 - a.2).abs() < 1e-4 && same_line(b, a.0, a.1))
            })
            .collect();
        // One hole per axis line.
        let mut axes: Vec<Vec<Rev>> = Vec::new();
        for a in new {
            match axes.iter_mut().find(|g| same_line(&g[0], a.0, a.1)) {
                Some(g) => g.push(a),
                None => axes.push(vec![a]),
            }
        }
        if axes.is_empty() {
            return Err("no hole was found in SolidWorks' body after it".into());
        }
        struct One {
            entry: Vec3,
            /// Into the material.
            dir: Vec3,
            drill: f64,
            depth: f64,
            head: Option<(bool, f64, f64)>,
        }
        if std::env::var_os("CADRS_SW_DEBUG").is_some() {
            for g in &axes {
                let v: Vec<(bool, f64, usize)> = g.iter().map(|a| (a.3, a.2, a.4.len())).collect();
                eprintln!("hole axis {:?} {:?}: {v:?}", g[0].0, g[0].1);
            }
        }
        let mut holes: Vec<One> = Vec::new();
        for g in &axes {
            let (o, d) = (g[0].0, g[0].1);
            let t = |p: Vec3| dot(sub(p, o), d);
            let radial = |p: Vec3| {
                let w = sub(p, o);
                norm3(sub(w, scale3(d, dot(w, d))))
            };
            let range = |pts: &[Vec3]| {
                pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), &p| {
                    (lo.min(t(p)), hi.max(t(p)))
                })
            };
            // The drill: the narrowest new cylinder, else (a head on a hole the part had) the
            // narrowest one already there on this axis.
            let Some(drill) = g
                .iter()
                .filter(|a| !a.3)
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .or_else(|| {
                    before
                        .iter()
                        .filter(|b| !b.3 && same_line(b, o, d))
                        .min_by(|a, b| a.2.total_cmp(&b.2))
                })
            else {
                continue;
            };
            let r = drill.2;
            let (d0, d1) = range(&drill.4);
            // A head (wider cylinder or a cone wider than the drill) is at the entry; a cone no
            // wider than it is the drill point, at the bottom.
            let head = g.iter().find(|a| {
                !std::ptr::eq(*a, drill)
                    && a.4.iter().map(|&p| radial(p)).fold(0.0, f64::max) > r * 1.02
            });
            let tip = g
                .iter()
                .find(|a| a.3 && a.4.iter().map(|&p| radial(p)).fold(0.0, f64::max) <= r * 1.02);
            let (lo, hi) = g
                .iter()
                .map(|a| range(&a.4))
                .fold((f64::MAX, f64::MIN), |(l, h), (a, b)| (l.min(a), h.max(b)));
            let mid = |a: &Rev| {
                let (x, y) = range(&a.4);
                (x + y) / 2.0
            };
            // Entry at the top (`hi`) unless the head is low or the drill point high.
            let from_hi = match (head, tip) {
                (Some(hd), _) => mid(hd) > (d0 + d1) / 2.0,
                (None, Some(tp)) => mid(tp) < (d0 + d1) / 2.0,
                (None, None) => true,
            };
            let (te, dir) = if from_hi {
                (hi, scale3(d, -1.0))
            } else {
                (lo, d)
            };
            let far = if from_hi { d0 } else { d1 };
            let head = head.map(|hd| {
                let wide = hd.4.iter().map(|&p| radial(p)).fold(0.0, f64::max);
                let (a, b) = range(&hd.4);
                (hd.3, 2.0 * wide, (b - a).abs())
            });
            holes.push(One {
                entry: add(o, scale3(d, te)),
                dir,
                drill: 2.0 * r,
                depth: (te - far).abs(),
                head,
            });
        }
        let Some(first) = holes.first() else {
            return Err("no drilled hole was found in SolidWorks' body after it".into());
        };
        // The spec, from the first hole (one wizard feature is one size).
        let mut spec = HoleSpec::new(format!("{} mm", fmt_mm(first.drill)));
        spec.hole_type = HoleType::Drilled;
        spec.diameter = Length::mm(first.drill);
        spec.depth = Length::mm(first.depth);
        match first.head {
            Some((false, dia, depth)) => {
                spec.style = HoleStyle::Counterbore;
                spec.cbore_diameter = Length::mm(dia);
                spec.cbore_depth = Length::mm(depth);
            }
            Some((true, dia, _)) => {
                spec.style = HoleStyle::Countersink;
                spec.csink_diameter = Length::mm(dia);
                let angle = h.head_angle.as_ref().map_or(90.0, |a| a.value.to_degrees());
                spec.csink_angle = Length::deg(angle);
            }
            None => spec.style = HoleStyle::Simple,
        }
        if matches!(h.kind, sw::HoleKind::Tapped) {
            fr.notes
                .push("a tapped hole: drilled to its tap drill (no thread modelled)".into());
        }
        // A sketch of points on each entry plane.
        let mut sketches: Vec<FeatureId> = Vec::new();
        let mut done = vec![false; holes.len()];
        for i in 0..holes.len() {
            if done[i] {
                continue;
            }
            let n = scale3(holes[i].dir, -1.0);
            let level = dot(holes[i].entry, n);
            let group: Vec<usize> = (i..holes.len())
                .filter(|&j| {
                    !done[j]
                        && norm3(sub(scale3(holes[j].dir, -1.0), n)) < 1e-6
                        && (dot(holes[j].entry, n) - level).abs() < 1e-3
                })
                .collect();
            let x = {
                let a = if n[0].abs() < 0.9 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 1.0, 0.0]
                };
                let x = cross(a, n);
                scale3(x, 1.0 / norm3(x))
            };
            let frame = Frame {
                origin: holes[i].entry,
                x,
                y: cross(n, x),
                normal: n,
            };
            let plane = self
                .fixed_plane(&frame, &format!("{} plane", f.name), fr)
                .ok_or("its hole plane could not be made")?;
            let id = FeatureId::new();
            self.s
                .run(&AddSketch {
                    element: self.el,
                    feature: id,
                    plane: Some(plane),
                })
                .map_err(|e| e.to_string())?;
            self.rename(id, &format!("{} positions", f.name));
            let pf = plane.frame();
            for &j in &group {
                done[j] = true;
                let w = sub(holes[j].entry, pf.origin);
                let _ = self.s.run(&EditSketch {
                    element: self.el,
                    feature: id,
                    op: SketchOp::AddPoint {
                        pos: Vec2::new(dot(w, pf.u), dot(w, pf.v)),
                    },
                });
            }
            sketches.push(id);
        }
        let id = FeatureId::new();
        let hf = |end: HoleEnd, flip: bool| {
            let mut spec = spec.clone();
            spec.end = end;
            FeatureKind::Hole(HoleFeature {
                sketches: sketches.clone(),
                spec,
                flip,
                ..HoleFeature::default()
            })
        };
        self.s
            .run(&AddFeature {
                element: self.el,
                feature: id,
                base_name: "Hole".into(),
                kind: hf(HoleEnd::Blind, false),
            })
            .map_err(|e| e.to_string())?;
        self.rename(id, &f.name);
        self.features.insert(f.id, id);
        self.rebuild(id, fr);
        if self.as_saved_after(f) == Some(false) {
            for (end, flip) in [
                (HoleEnd::ThroughAll, false),
                (HoleEnd::UpToNext, false),
                (HoleEnd::Blind, true),
                (HoleEnd::ThroughAll, true),
            ] {
                self.set_kind(id, hf(end, flip), fr);
                if self.as_saved_after(f) == Some(true) {
                    break;
                }
            }
        }
        Ok(())
    }

    /// How well the parts now fit SolidWorks' body after `f`: 2 the same, 1 close (the same
    /// design built another way), 0 neither; `None` not known.
    fn fit_after(&mut self, f: &sw::Feature) -> Option<u8> {
        let want = self.shape_after(f)?;
        Some(match Shape::of(&self.parts) {
            Some(got) if want.matches(&got) => 2,
            Some(got) if want.close(&got) => 1,
            _ => 0,
        })
    }

    /// Gives feature `id` (SolidWorks' `f`) the first of `kinds` that builds SolidWorks' body
    /// after it, else the first close to it, else the first of them. `kinds[0]` is what `id`
    /// has now. Whether one fitted (`None`: nothing to check against).
    fn pick(
        &mut self,
        f: &sw::Feature,
        id: FeatureId,
        kinds: &[FeatureKind],
        fr: &mut FeatureReport,
    ) -> Option<bool> {
        // Ranked by fit, then (all off) by how near: the volume, then the face count.
        let want = self.shape_after(f);
        let mut best: Option<(u8, f64, usize, usize)> = None;
        for (i, k) in kinds.iter().enumerate() {
            if i > 0 {
                self.set_kind(id, k.clone(), fr);
            }
            let fit = self.fit_after(f)?;
            if std::env::var_os("CADRS_SW_DEBUG").is_some() {
                let got = Shape::of(&self.parts);
                let err = self.s.build(self.el).and_then(|b| {
                    b.errors
                        .iter()
                        .find(|(x, _)| *x == id)
                        .map(|(_, e)| e.clone())
                });
                let want = self.shape_after(f);
                eprintln!(
                    "pick {} #{i}: fit {fit}, {:?} {:?}\n    got box {:?}\n   want box {:?}",
                    f.name,
                    got.as_ref().map(|g| (g.volume, g.faces)),
                    err,
                    got.map(|g| g.bbox),
                    want.map(|w| w.bbox)
                );
            }
            if fit == 2 {
                return Some(true);
            }
            let (dv, df) = match (Shape::of(&self.parts), want.as_ref()) {
                (Some(g), Some(w)) => (
                    (g.volume - w.volume).abs() / w.volume.abs().max(1e-9),
                    g.faces.abs_diff(w.faces),
                ),
                _ => (f64::INFINITY, usize::MAX),
            };
            let better = best.is_none_or(|(b, bv, bf, _)| {
                fit > b || (fit == b && (dv < bv - 1e-9 || ((dv - bv).abs() <= 1e-9 && df < bf)))
            });
            if better {
                best = Some((fit, dv, df, i));
            }
        }
        let (fit, _, _, i) = best?;
        if i + 1 != kinds.len() {
            self.set_kind(id, kinds[i].clone(), fr);
        }
        Some(fit > 0)
    }

    /// Extrudes like `base` from each level of SolidWorks' body after `f` (along `plane`'s
    /// normal, the plane itself among them, the nearest nine) blind to another.
    fn level_pairs(
        &mut self,
        f: &sw::Feature,
        plane: PlaneRef,
        base: &ExtrudeFeature,
    ) -> Vec<ExtrudeFeature> {
        let mut lv = self.signed_levels_after(f, plane);
        lv.push(0.0);
        lv.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
        lv.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        lv.truncate(9);
        let mut out = Vec::new();
        for &a in &lv {
            for &b in &lv {
                if (b - a).abs() < 1e-6 {
                    continue;
                }
                let up = b > a;
                let depth = (b - a).abs();
                out.push(ExtrudeFeature {
                    end: EndType::Blind,
                    symmetric: false,
                    second: None,
                    flip: !up,
                    depth,
                    depth_expr: format!("{} mm", fmt_num(depth)),
                    start_offset: (a.abs() > 1e-6).then(|| cadrs_core::document::Offset {
                        value: a.abs(),
                        expr: format!("{} mm", fmt_num(a.abs())),
                        // Against the extrude direction when it lies behind.
                        flip: (a > 0.0) != up,
                    }),
                    ..base.clone()
                });
            }
        }
        out
    }

    /// The signed distances (along its normal) from `plane` of SolidWorks' body's planar faces
    /// parallel to it after `f`.
    fn signed_levels_after(&mut self, f: &sw::Feature, plane: PlaneRef) -> Vec<f64> {
        let Some((_, after)) = self.mark_after(f).and_then(|m| self.saved_at(m)) else {
            return Vec::new();
        };
        let pf = plane.frame();
        let n = pf.normal();
        let mut out: Vec<f64> = Vec::new();
        for p in &after {
            for face in &p.solid.faces {
                let Some(fp) = &face.plane else { continue };
                let m = cross(fp.u, fp.v);
                let len = norm3(m);
                if len < 1e-12 || norm3(cross(scale3(m, 1.0 / len), n)) > 1e-6 {
                    continue;
                }
                let t = dot(sub(fp.origin, pf.origin), n);
                if !out.iter().any(|o| (o - t).abs() < 1e-6) {
                    out.push(t);
                }
            }
        }
        out
    }

    /// The distances from `plane` of SolidWorks' body's planar faces parallel to it after `f`
    /// (where an up-to end can stop), nearest first.
    fn levels_after(&mut self, f: &sw::Feature, plane: PlaneRef) -> Vec<f64> {
        let Some((_, after)) = self.mark_after(f).and_then(|m| self.saved_at(m)) else {
            return Vec::new();
        };
        let pf = plane.frame();
        let n = pf.normal();
        let mut out: Vec<f64> = Vec::new();
        for p in &after {
            for face in &p.solid.faces {
                let Some(fp) = &face.plane else { continue };
                let m = cross(fp.u, fp.v);
                let len = norm3(m);
                if len < 1e-12 || norm3(cross(scale3(m, 1.0 / len), n)) > 1e-6 {
                    continue;
                }
                let t = dot(sub(fp.origin, pf.origin), n).abs();
                if t > 1e-6 && !out.iter().any(|o| (o - t).abs() < 1e-6) {
                    out.push(t);
                }
            }
        }
        out.sort_by(f64::total_cmp);
        out.truncate(16);
        out
    }

    /// Which of the sketch's regions extrude `id` takes, where the whole sketch doesn't build
    /// SolidWorks' body after it (the contours a SolidWorks feature picks aren't read): all
    /// but one, one alone, and (up to five regions) every other choice, against that body.
    fn pick_regions(
        &mut self,
        f: &sw::Feature,
        id: FeatureId,
        map: &SketchMap,
        contours: &[Vec<u32>],
        fr: &mut FeatureReport,
    ) {
        let sketch = map.feature;
        use cadrs_core::document::RegionRef;
        if !matches!(self.fit_after(f), Some(0 | 1)) {
            return;
        }
        let Some(g) = self.geometry(sketch) else {
            return;
        };
        let regs = cadrs_sketch::region::regions(&g);
        let n = regs.len();
        if std::env::var_os("CADRS_SW_DEBUG").is_some() {
            eprintln!(
                "regions of {}: {n} (contours read {})",
                f.name,
                contours.len()
            );
        }
        if !(2..=64).contains(&n) {
            return;
        }
        let Some(FeatureKind::Extrude(cur)) = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(id))
            .map(|x| x.kind.clone())
        else {
            return;
        };
        let mut subsets: Vec<Vec<usize>> = Vec::new();
        let mut read: Option<Vec<usize>> = None;
        // The contours the feature picks, where read (each by its boundary curves' ids): the
        // regions with those outer boundaries, tried first.
        if !contours.is_empty() {
            let picked: Option<Vec<usize>> = contours
                .iter()
                .map(|c| {
                    // A curve the contour names that the sketch doesn't have (renumbered after
                    // a copy was made): the region with all the known ones and as many curves.
                    let mut want: Vec<CurveId> = c
                        .iter()
                        .filter_map(|i| map.by_curve.get(i).copied())
                        .collect();
                    want.sort();
                    want.dedup();
                    let size = {
                        let mut ids = c.clone();
                        ids.sort();
                        ids.dedup();
                        ids.len()
                    };
                    if want.is_empty() {
                        return None;
                    }
                    let found: Vec<usize> = regs
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| {
                            let mut have = r.curves.clone();
                            have.sort();
                            have.dedup();
                            have.len() == size && want.iter().all(|w| have.contains(w))
                        })
                        .map(|(i, _)| i)
                        .collect();
                    (found.len() == 1).then(|| found[0])
                })
                .collect();
            if std::env::var_os("CADRS_SW_DEBUG").is_some() {
                eprintln!(
                    "contours {contours:?}: {:?} of {n} regions; curves known {:?}",
                    picked,
                    map.by_curve.keys().collect::<Vec<_>>()
                );
            }
            if let Some(mut p) = picked {
                p.sort();
                p.dedup();
                read = Some(p.clone());
                subsets.push(p);
            }
        }
        // Groups a profile often takes: the regions with holes (rings), those without (discs),
        // and each set of regions of the same area (repeated bosses or holes).
        {
            let area = |r: &cadrs_sketch::region::Region| {
                let a = |pts: &[Vec2]| {
                    let k = pts.len();
                    (0..k)
                        .map(|i| {
                            let (p, q) = (pts[i], pts[(i + 1) % k]);
                            p.x * q.y - q.x * p.y
                        })
                        .sum::<f64>()
                        .abs()
                        / 2.0
                };
                a(&r.outer) - r.holes.iter().map(|h| a(h)).sum::<f64>()
            };
            let ringed: Vec<usize> = (0..n).filter(|&i| !regs[i].holes.is_empty()).collect();
            let plain: Vec<usize> = (0..n).filter(|&i| regs[i].holes.is_empty()).collect();
            for g in [ringed, plain] {
                if !g.is_empty() && g.len() < n {
                    subsets.push(g);
                }
            }
            let areas: Vec<f64> = regs.iter().map(area).collect();
            let mut seen: Vec<f64> = Vec::new();
            for &a in &areas {
                if seen.iter().any(|s| (s - a).abs() <= 1e-6 * a.max(1.0)) {
                    continue;
                }
                seen.push(a);
                let g: Vec<usize> = (0..n)
                    .filter(|&i| (areas[i] - a).abs() <= 1e-6 * a.max(1.0))
                    .collect();
                if g.len() > 1 && g.len() < n {
                    subsets.push(g);
                }
            }
        }
        subsets.extend((0..n).map(|skip| (0..n).filter(|&i| i != skip).collect()));
        subsets.extend((0..n).map(|i| vec![i]));
        if n <= 5 {
            for mask in 1u32..(1 << n) - 1 {
                let k = mask.count_ones() as usize;
                if k > 1 && k < n - 1 {
                    subsets.push((0..n).filter(|i| mask & (1 << i) != 0).collect());
                }
            }
        }
        let mut kinds = vec![FeatureKind::Extrude(cur.clone())];
        // The read contours with the other ends too (the end chosen for the whole sketch may
        // be wrong for them).
        if let Some(sub) = &read {
            let regions: Vec<RegionRef> = sub
                .iter()
                .map(|&i| RegionRef::new(sketch, &regs[i]))
                .collect();
            for (end, flip) in [
                (cur.end, !cur.flip),
                (EndType::ThroughAll, cur.flip),
                (EndType::ThroughAll, !cur.flip),
            ] {
                kinds.push(FeatureKind::Extrude(ExtrudeFeature {
                    sketches: Vec::new(),
                    regions: regions.clone(),
                    end,
                    flip,
                    ..cur.clone()
                }));
            }
        }
        kinds.extend(subsets.iter().map(|sub| {
            FeatureKind::Extrude(ExtrudeFeature {
                sketches: Vec::new(),
                regions: sub
                    .iter()
                    .map(|&i| RegionRef::new(sketch, &regs[i]))
                    .collect(),
                ..cur.clone()
            })
        }));
        // (and each region alone the other way: a boss partly inside the body one way)
        if n <= 16 {
            kinds.extend((0..n).map(|i| {
                FeatureKind::Extrude(ExtrudeFeature {
                    sketches: Vec::new(),
                    regions: vec![RegionRef::new(sketch, &regs[i])],
                    flip: !cur.flip,
                    ..cur.clone()
                })
            }));
        }
        if self.pick(f, id, &kinds, fr) == Some(true)
            && let Some(FeatureKind::Extrude(x)) = self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(id))
                .map(|x| x.kind.clone())
            && x.sketches.is_empty()
        {
            fr.notes.push(format!(
                "{} of its sketch's {n} regions, as SolidWorks' body after it has",
                x.regions.len()
            ));
        }
    }

    fn as_saved_after(&mut self, f: &sw::Feature) -> Option<bool> {
        let want = self.shape_after(f)?;
        Some(Shape::of(&self.parts).is_some_and(|got| want.close(&got)))
    }

    // Planes ------------------------------------------------------------------------------

    fn plane(
        &mut self,
        f: &sw::Feature,
        p: &sw::Plane,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let frame = Frame::from_sw(p.origin, p.rotation);
        let normal = dir_to_cadrs(p.normal);
        let frame = Frame { normal, ..frame };
        // The default planes are cadrs's own.
        if let Some(d) = default_plane(&frame) {
            self.planes.insert(f.id, (frame, Some(d)));
            fr.outcome = FeatureOutcome::Ignored;
            return Ok(());
        }
        // Another plane: an Offset plane from the default plane it is parallel to.
        let made = self
            .offset_plane(&frame, &f.name, fr)
            .or_else(|| self.fixed_plane(&frame, &f.name, fr));
        self.planes.insert(f.id, (frame, made));
        if made.is_none() {
            return Err("the plane could not be made".into());
        }
        Ok(())
    }

    /// A Fixed plane at `frame` (one parallel to no default plane, whose references SolidWorks
    /// didn't keep or this reader doesn't follow).
    fn fixed_plane(
        &mut self,
        frame: &Frame,
        name: &str,
        fr: &mut FeatureReport,
    ) -> Option<PlaneRef> {
        let id = FeatureId::new();
        let kind = FeatureKind::Plane(PlaneFeature {
            kind: PlaneType::Fixed,
            fixed: Some(PlaneFrame {
                origin: frame.origin,
                u: frame.x,
                v: frame.y,
            }),
            ..PlaneFeature::default()
        });
        self.s
            .run(&AddFeature {
                element: self.el,
                feature: id,
                base_name: "Plane".into(),
                kind,
            })
            .ok()?;
        self.rename(id, name);
        self.rebuild(id, fr);
        let b = self.s.build(self.el)?;
        let f = *b.planes.get(&id)?;
        Some(PlaneRef::Feature(cadrs_sketch::FeaturePlane::new(id.0, f)))
    }

    /// An Offset plane through `frame`'s origin, parallel to the default plane it is parallel
    /// to; `None` if it is parallel to none.
    fn offset_plane(
        &mut self,
        frame: &Frame,
        name: &str,
        fr: &mut FeatureReport,
    ) -> Option<PlaneRef> {
        let n = frame.normal;
        let (base, axis) = [
            (PlaneRef::Top, 2),
            (PlaneRef::Front, 1),
            (PlaneRef::Right, 0),
        ]
        .into_iter()
        .find(|(_, k)| n[*k].abs() > 1.0 - 1e-9)?;
        let base_normal = base.frame().normal();
        let offset = dot(frame.origin, base_normal);
        let _ = axis;
        let id = FeatureId::new();
        let kind = FeatureKind::Plane(PlaneFeature {
            kind: PlaneType::Offset,
            entities: vec![PlaneEntity::Plane(base)],
            offset: offset.abs(),
            offset_expr: format!("{} mm", fmt_num(offset.abs())),
            flip: offset < 0.0,
            ..PlaneFeature::default()
        });
        self.s
            .run(&AddFeature {
                element: self.el,
                feature: id,
                base_name: "Plane".into(),
                kind,
            })
            .ok()?;
        self.rename(id, name);
        self.rebuild(id, fr);
        let b = self.s.build(self.el)?;
        let f = *b.planes.get(&id)?;
        Some(PlaneRef::Feature(cadrs_sketch::FeaturePlane::new(id.0, f)))
    }

    /// The cadrs plane to draw a sketch with frame `frame` on: a default plane, a part face, or
    /// a new Offset plane.
    fn plane_for(&mut self, frame: &Frame, name: &str, fr: &mut FeatureReport) -> Option<PlaneRef> {
        if let Some(d) = default_plane(frame) {
            return Some(d);
        }
        // A planar face of the parts built so far, in the sketch's plane.
        let mut best: Option<(bool, PlaneRef)> = None;
        let features = self
            .s
            .doc
            .element(self.el)
            .map(|e| e.features().to_vec())
            .unwrap_or_default();
        for part in &self.parts {
            for (i, face) in part.solid.faces.iter().enumerate() {
                let Some(pf) = face.plane else { continue };
                let n = pf.normal();
                let parallel = dot(n, frame.normal);
                if parallel.abs() < 1.0 - 1e-9 || dot(sub(frame.origin, pf.origin), n).abs() > 1e-6
                {
                    continue;
                }
                let same = parallel > 0.0;
                if best.as_ref().is_some_and(|(s, _)| *s || !same) {
                    continue;
                }
                if let Some(p) = plane_on(&features, part, i) {
                    best = Some((same, p));
                }
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
        let plane_name = format!("{name} plane");
        self.offset_plane(frame, &plane_name, fr)
            .or_else(|| self.fixed_plane(frame, &plane_name, fr))
    }

    // Sketches ----------------------------------------------------------------------------

    fn sketch_frame(&self, sk: &sw::Sketch) -> Result<Frame, String> {
        match &sk.plane {
            sw::SketchPlane::Plane(r) => {
                let (pf, _) = self
                    .planes
                    .get(&r.id)
                    .copied()
                    .ok_or_else(|| format!("its plane (feature {}) was not read", r.id))?;
                Ok(match sk.rotation {
                    Some(rot) => {
                        let mut f = Frame::from_sw([0.0; 3], Some(rot));
                        f.origin = pf.origin;
                        if let Some(o) = sk.offset {
                            f.origin = to_cadrs(o);
                        }
                        f
                    }
                    None => pf,
                })
            }
            sw::SketchPlane::Face => Ok(self.face_frame(sk)),
            // A plane the reader didn't name but whose frame it found (a scanned sketch): on a
            // face, as a face sketch (`origin` is a point of the face's plane, the offset places
            // the sketch in it); else by that frame. A normal alone doesn't fix the axes.
            sw::SketchPlane::Unknown => match (sk.rotation, sk.origin, sk.offset) {
                (Some(_), Some(_), Some(_)) if sk.normal.is_some() => Ok(self.face_frame(sk)),
                (Some(rot), Some(o), _) | (Some(rot), None, Some(o)) => {
                    Ok(Frame::from_sw(o, Some(rot)))
                }
                _ => Err("its plane is not read yet".into()),
            },
        }
    }

    /// A face sketch's frame from its placement.
    fn face_frame(&self, sk: &sw::Sketch) -> Frame {
        {
            {
                // Its placement. Which way the offset reads isn't known for sure: as the origin
                // itself (either sign), or in the sketch's axes (−R·o where the placement maps
                // model space into the sketch, as fb449daa's Sketch2 shows). The face plane the
                // reader gives settles it; else the one that puts the sketch on a face of the
                // part, in that order.
                let o = sk.offset.unwrap_or([0.0; 3]);
                let r = sk.rotation;
                let ro = |k: f64| -> [f64; 3] {
                    match r {
                        Some(m) => [0, 1, 2]
                            .map(|i| k * (m[i][0] * o[0] + m[i][1] * o[1] + m[i][2] * o[2])),
                        None => o.map(|v| k * v),
                    }
                };
                let cands: Vec<Frame> = [o, o.map(|v| -v), ro(-1.0), ro(1.0)]
                    .into_iter()
                    .map(|c| Frame::from_sw(c, r))
                    .collect();
                if let (Some(po), Some(pn)) = (sk.origin, sk.normal) {
                    let (po, pn) = (to_cadrs(po), dir_to_cadrs(pn));
                    if let Some(c) = cands.iter().find(|c| {
                        dot(sub(c.origin, po), pn).abs() < 1e-6 && norm3(cross(c.normal, pn)) < 1e-6
                    }) {
                        return *c;
                    }
                }
                if std::env::var_os("CADRS_SW_DEBUG").is_some() {
                    for c in &cands {
                        eprintln!(
                            "face sketch candidate origin {:?} normal {:?}: on a face {}",
                            c.origin,
                            c.normal,
                            self.face_at(c)
                        );
                    }
                }
                // (none on a face, no rotation or offset read (the face's plane at most): where
                // its points land on a face, d49566bc's Sketch3)
                cands
                    .iter()
                    .find(|c| self.face_at(c))
                    .copied()
                    .or_else(|| {
                        (sk.rotation.is_none() && sk.offset.is_none())
                            .then(|| self.unplaced_face_frame(sk))
                            .flatten()
                    })
                    .unwrap_or(cands[0])
            }
        }
    }

    /// A face sketch whose placement isn't read: on the planar face of the parts built so far
    /// where most of its points land, its axes one of the 24 along the model's, its origin the
    /// model's projected onto the face (SolidWorks' for a sketch on a face). `None` where no
    /// point lands on any face.
    fn unplaced_face_frame(&self, sk: &sw::Sketch) -> Option<Frame> {
        if sk.points.is_empty() {
            return None;
        }
        let axes: [Vec3; 6] = [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ];
        // (on the face's plane where the reader gives it)
        let known = sk
            .origin
            .zip(sk.normal)
            .map(|(o, n)| (to_cadrs(o), dir_to_cadrs(n)));
        let mut best: Option<(usize, Frame)> = None;
        for part in &self.parts {
            let s = &part.solid;
            for face in &s.faces {
                let Some(pf) = face.plane else { continue };
                let n = pf.normal();
                if let Some((po, pn)) = known
                    && (dot(n, pn).abs() < 1.0 - 1e-9 || dot(sub(pf.origin, po), pn).abs() > 1e-6)
                {
                    continue;
                }
                let tris: Vec<[Vec3; 3]> = (face.first_triangle
                    ..face.first_triangle + face.triangle_count)
                    .map(|t| {
                        let i = |k: usize| s.positions[s.indices[3 * t + k] as usize];
                        [i(0), i(1), i(2)]
                    })
                    .collect();
                let on_face = |p: Vec3| tris.iter().any(|t| crate::replay::point_in_triangle(p, t));
                let d = dot(pf.origin, n);
                let origin = [n[0] * d, n[1] * d, n[2] * d];
                for x in axes {
                    for y in axes {
                        if dot(x, y).abs() > 1e-9 {
                            continue;
                        }
                        let normal = cross(x, y);
                        if dot(normal, n).abs() < 1.0 - 1e-9 {
                            continue;
                        }
                        let f = Frame {
                            origin,
                            x,
                            y,
                            normal,
                        };
                        let hits = sk
                            .points
                            .iter()
                            .filter(|p| on_face(f.world(p.x, p.y)))
                            .count();
                        if hits > 0 && best.as_ref().is_none_or(|(h, _)| hits > *h) {
                            best = Some((hits, f));
                        }
                    }
                }
            }
        }
        best.map(|(_, f)| f)
    }

    /// Whether a planar face of the parts built so far lies in `frame`'s plane.
    fn face_at(&self, frame: &Frame) -> bool {
        self.parts.iter().any(|part| {
            part.solid.faces.iter().any(|face| {
                face.plane.is_some_and(|pf| {
                    let n = pf.normal();
                    dot(n, frame.normal).abs() > 1.0 - 1e-9
                        && dot(sub(frame.origin, pf.origin), n).abs() < 1e-6
                })
            })
        })
    }

    fn sketch(
        &mut self,
        f: &sw::Feature,
        sk: &sw::Sketch,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let frame = self.sketch_frame(sk)?;
        let plane = self
            .plane_for(&frame, &f.name, fr)
            .ok_or("no cadrs plane for its plane")?;
        let id = FeatureId::new();
        self.s
            .run(&AddSketch {
                element: self.el,
                feature: id,
                plane: Some(plane),
            })
            .map_err(|e| e.to_string())?;
        self.rename(id, &f.name);
        self.features.insert(f.id, id);
        let pf = plane.frame();
        let mirrored = dot(cross(pf.u, pf.v), frame.normal) < 0.0;
        let to2 = |x: f64, y: f64| -> Vec2 {
            let w = sub(frame.world(x, y), pf.origin);
            Vec2::new(dot(w, pf.u), dot(w, pf.v))
        };
        let pts: Vec<Vec2> = sk.points.iter().map(|p| to2(p.x, p.y)).collect();
        let mut map = SketchMap {
            feature: id,
            plane: Some(plane),
            sw_frame: Some(frame),
            ..Default::default()
        };
        let mut skipped = 0;
        for (i, l) in sk.lines.iter().enumerate() {
            let (Some(&a), Some(&b)) = (pts.get(l.start), pts.get(l.end)) else {
                skipped += 1;
                continue;
            };
            if a.distance(b) < 1e-9 {
                continue;
            }
            let op = SketchOp::AddPolyline {
                points: vec![a, b],
                closed: false,
                construction: l.construction,
                label: "Add line",
            };
            match self.add_curve(id, op) {
                Ok(Some(c)) => {
                    map.lines.insert(i, c);
                    map.by_id.insert(l.id, c);
                    map.by_curve.insert(l.curve, c);
                }
                Ok(None) => skipped += 1,
                Err(e) => fr.notes.push(format!("line {}: {e}", l.id)),
            }
        }
        for (i, a) in sk.arcs.iter().enumerate() {
            let (Some(&c), Some(&s0), Some(&e0)) =
                (pts.get(a.centre), pts.get(a.start), pts.get(a.end))
            else {
                skipped += 1;
                continue;
            };
            let op = if a.start == a.end || s0.distance(e0) < 1e-9 {
                SketchOp::AddCircle {
                    center: c,
                    radius: c.distance(s0),
                    construction: a.construction,
                }
            } else {
                // SolidWorks runs arcs counter-clockwise about its sketch normal; a plane facing
                // the other way sees them clockwise.
                let (start, end) = if mirrored { (e0, s0) } else { (s0, e0) };
                SketchOp::AddArc {
                    center: c,
                    start,
                    end,
                    construction: a.construction,
                }
            };
            match self.add_curve(id, op) {
                Ok(Some(cid)) => {
                    map.arcs.insert(i, cid);
                    map.by_id.insert(a.id, cid);
                    map.by_curve.insert(a.curve, cid);
                }
                Ok(None) => skipped += 1,
                Err(e) => fr.notes.push(format!("arc {}: {e}", a.id)),
            }
        }
        if skipped > 0 {
            fr.notes.push(format!("{skipped} entities not drawn"));
        }
        self.constrain(f.id, id, sk, &pts, &map, fr);
        self.sketches.insert(f.id, map);
        self.sketch_order.push(f.id);
        self.rebuild(id, fr);
        Ok(())
    }

    fn geometry(&self, sketch: FeatureId) -> Option<Sketch> {
        self.s
            .doc
            .element(self.el)?
            .feature(sketch)?
            .sketch()
            .map(|s| s.geometry.clone())
    }

    /// Runs `op` on `sketch`; the curve it added.
    fn add_curve(&mut self, sketch: FeatureId, op: SketchOp) -> Result<Option<CurveId>, String> {
        let before: std::collections::HashSet<CurveId> = self
            .geometry(sketch)
            .map(|g| g.curves.keys().collect())
            .unwrap_or_default();
        self.s
            .run(&EditSketch {
                element: self.el,
                feature: sketch,
                op,
            })
            .map_err(|e| e.to_string())?;
        Ok(self
            .geometry(sketch)
            .and_then(|g| g.curves.keys().find(|c| !before.contains(c))))
    }

    /// Adds the sketch's relations and dimensions that hold its geometry where it is.
    #[allow(clippy::too_many_arguments)]
    fn constrain(
        &mut self,
        sw_id: u32,
        id: FeatureId,
        sk: &sw::Sketch,
        pts: &[Vec2],
        map: &SketchMap,
        fr: &mut FeatureReport,
    ) {
        let Some(g) = self.geometry(id) else { return };
        let curve = |e: &SkEntity| -> Option<CurveId> {
            match e {
                SkEntity::Line(i) => map.lines.get(i).copied(),
                SkEntity::Arc(i) => map.arcs.get(i).copied(),
                _ => None,
            }
        };
        let point = |e: &SkEntity| -> Option<Vec2> {
            match e {
                SkEntity::Point(i) => pts.get(*i).copied(),
                _ => None,
            }
        };
        let mut ops = Vec::new();
        // Points tied to the Origin.
        for (i, p) in sk.points.iter().enumerate() {
            let at_origin = matches!(&p.external, Some(External::SketchEntity { name: Some(n), .. }) if n.starts_with("Point1@Origin"));
            if (at_origin || p.flags & 1 != 0)
                && let Some(&q) = pts.get(i)
                && q.length() < 1e-6
            {
                ops.push(SketchOp::AddConstraints(vec![ConstraintSpec::Coincident(
                    PointSpec::At(q),
                    PointSpec::Origin,
                )]));
            }
        }
        for r in &sk.relations {
            let c: Vec<CurveId> = r.entities.iter().filter_map(curve).collect();
            let p: Vec<Vec2> = r.entities.iter().filter_map(point).collect();
            let spec = match (r.kind, c.as_slice(), p.as_slice()) {
                (4, [l], _) => ConstraintSpec::Horizontal(Orient::Line(CurveSpec::Id(*l))),
                (5, [l], _) => ConstraintSpec::Vertical(Orient::Line(CurveSpec::Id(*l))),
                (25, _, [a, b]) | (4, [], [a, b]) => {
                    ConstraintSpec::Horizontal(Orient::Points(PointSpec::At(*a), PointSpec::At(*b)))
                }
                (26, _, [a, b]) | (5, [], [a, b]) => {
                    ConstraintSpec::Vertical(Orient::Points(PointSpec::At(*a), PointSpec::At(*b)))
                }
                (6, [a, b], _) => ConstraintSpec::Tangent(CurveSpec::Id(*a), CurveSpec::Id(*b)),
                (7, [a, b], _) => ConstraintSpec::Parallel(CurveSpec::Id(*a), CurveSpec::Id(*b)),
                (8, [a, b], _) => {
                    ConstraintSpec::Perpendicular(CurveSpec::Id(*a), CurveSpec::Id(*b))
                }
                (9, [c], [q]) => ConstraintSpec::PointOnCurve(PointSpec::At(*q), CurveSpec::Id(*c)),
                (10, [a, b], _) => ConstraintSpec::Concentric(CurveSpec::Id(*a), CurveSpec::Id(*b)),
                (12, [c], [q]) => ConstraintSpec::Midpoint(PointSpec::At(*q), CurveSpec::Id(*c)),
                (14, [a, b], _) | (28, [a, b], _) => {
                    ConstraintSpec::Equal(CurveSpec::Id(*a), CurveSpec::Id(*b))
                }
                (17, [c], _) => ConstraintSpec::FixCurve(CurveSpec::Id(*c)),
                (17, [], [q]) => ConstraintSpec::FixPoint(PointSpec::At(*q)),
                _ => continue,
            };
            ops.push(SketchOp::AddConstraints(vec![spec]));
        }
        // The sketch dimensions added, by their index in the SolidWorks sketch.
        let mut dim_of_op: HashMap<usize, (usize, DimensionKind, bool)> = HashMap::new();
        for (i, d) in sk.dimensions.iter().enumerate() {
            let Some(value) = d.dimension.as_ref().map(|d| d.value) else {
                continue;
            };
            if let Some(dim) = dimension_of(&g, d, value, &curve, &point) {
                let angle = matches!(dim.kind, DimensionKind::Angle { .. });
                dim_of_op.insert(ops.len(), (i, dim.kind, angle));
                ops.push(SketchOp::SetDimension {
                    dimension: dim,
                    moves: Vec::new(),
                    radii: Vec::new(),
                });
            }
        }
        // Each op is tried on a copy: kept if the sketch solves with every point where it was.
        let mut work = g.clone();
        let (mut kept, mut left) = (Vec::new(), 0);
        let mut kept_dims = Vec::new();
        for (k, op) in ops.into_iter().enumerate() {
            let mut trial = work.clone();
            if op.apply(&mut trial).is_ok() && drift(&g, &trial) < 1e-6 {
                work = trial;
                kept.push(op);
                if let Some(d) = dim_of_op.get(&k) {
                    kept_dims.push(*d);
                }
            } else {
                left += 1;
            }
        }
        if !kept.is_empty()
            && let Err(e) = self.s.run(&EditSketch {
                element: self.el,
                feature: id,
                op: SketchOp::Batch(kept),
            })
        {
            fr.notes.push(format!("relations: {e}"));
        }
        // Relations that conflict (redundant with the shared end points, or with each other) put
        // the sketch in error: left out, as the Onshape importer does.
        let mut dropped = 0;
        for _ in 0..5 {
            let Some(g) = self.geometry(id) else { break };
            let a = cadrs_sketch::solve::analyze(&g);
            if !a.has_conflicts() {
                break;
            }
            let (constraints, dimensions) =
                (a.conflicting.clone(), a.conflicting_dimensions.clone());
            if constraints.is_empty() && dimensions.is_empty() {
                break;
            }
            dropped += constraints.len() + dimensions.len();
            let _ = self.s.run(&EditSketch {
                element: self.el,
                feature: id,
                op: SketchOp::Delete {
                    curves: Vec::new(),
                    points: Vec::new(),
                    dimensions,
                    constraints,
                },
            });
        }
        if dropped > 0 {
            fr.notes.push(format!(
                "{dropped} conflicting relations or dimensions left out"
            ));
        }
        // Each kept dimension's id, for configurations.
        if let Some(g) = self.geometry(id) {
            for (i, kind, angle) in kept_dims {
                if let Some((did, _)) = g.dimensions.iter().find(|(_, d)| d.kind == kind) {
                    self.links.push(DimLink {
                        sw_feature: sw_id,
                        key: DimKey::Sketch(i),
                        target: cadrs_core::configuration::ParamTarget::Dimension {
                            feature: id,
                            dimension: did,
                        },
                        angle,
                    });
                }
            }
        }
        if left > 0 {
            fr.notes.push(format!(
                "{left} relations or dimensions left out (they would move the geometry)"
            ));
        }
    }

    // Features made from a sketch ----------------------------------------------------------

    /// The cadrs sketch and map of SolidWorks sketch feature `id`.
    fn sketch_map(&mut self, id: Option<u32>) -> Result<SketchMap, String> {
        // Not named (the tree didn't read the link): the last sketch replayed that no feature
        // has used yet, as SolidWorks puts a feature's sketch just before it. The body after
        // the feature checks it.
        // (the same where the link read names something that is no sketch: a field misread,
        // 70477058's Rotation2 naming feature 2, a plane)
        let named_sketch = id.filter(|i| {
            self.sketches.contains_key(i)
                || self
                    .tree
                    .features
                    .iter()
                    .any(|t| t.id == *i && matches!(t.kind, SwKind::Sketch(_)))
        });
        let id = match named_sketch {
            Some(id) => id,
            None => *self
                .sketch_order
                .iter()
                .rev()
                .find(|s| !self.consumed.contains(*s))
                .ok_or(if id.is_some() {
                    "its sketch link names no sketch"
                } else {
                    "its sketch is not read"
                })?,
        };
        self.consumed.insert(id);
        self.sketches
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("its sketch (feature {id}) was not replayed"))
    }

    fn extrude(
        &mut self,
        f: &sw::Feature,
        x: &sw::Extrude,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        // The reader can't yet tell every boss from a cut (both can be moICE_c with op 102):
        // SolidWorks' default names can.
        let mut x = x.clone();
        if x.cut && f.name.starts_with("Boss-") {
            x.cut = false;
        } else if !x.cut && f.name.starts_with("Cut-") {
            x.cut = true;
        }
        let x = &x;
        let map = self.sketch_map(x.sketch.or_else(|| f.children.first().copied()))?;
        let plane = map.plane.ok_or("its sketch has no plane")?;
        let frame = map.sw_frame.ok_or("its sketch has no plane")?;
        // Extruding along the SolidWorks sketch normal (a cut into the material, against it).
        let along = dot(plane.frame().normal(), frame.normal) > 0.0;
        let depth = |d: &Option<sw::Dimension>| d.as_ref().map_or(10.0, |d| d.value * 1000.0);
        let (end, symmetric) = match x.end {
            0 => (EndType::Blind, false),
            1 => (EndType::ThroughAll, false),
            2 => (EndType::UpToNext, false),
            6 => (EndType::Blind, true),
            // Through all both ways: the second direction through all too (below).
            9 => (EndType::ThroughAll, false),
            e => {
                fr.notes
                    .push(format!("end condition {e} replayed as blind"));
                (EndType::Blind, false)
            }
        };
        let d1 = depth(&x.depth);
        let second = ((x.both_directions || x.end == 9) && !symmetric).then(|| {
            let d = depth(&x.depth2);
            EndCondition {
                end: if matches!(x.end, 1 | 9) {
                    EndType::ThroughAll
                } else {
                    EndType::Blind
                },
                depth: d,
                depth_expr: format!("{} mm", fmt_num(d)),
                up_to: None,
                offset: None,
            }
        });
        // "From: Surface/Face": it starts at that face (a planar one: its distance from the
        // sketch plane along the extrude direction) rather than on the sketch plane.
        // A face named only by simple reps is an imported body's, named in the model it came
        // from: its name isn't this part's to resolve (the candidates below are tried instead).
        let imported_name = |t: &TopoName| {
            !t.chains.is_empty()
                && t.chains
                    .iter()
                    .flatten()
                    .all(|id| matches!(id.how, SurfHow::Simple { .. }))
        };
        let from = x
            .from_face
            .as_ref()
            .filter(|t| !imported_name(t))
            .and_then(|t| self.face(t))
            .map(|f| f.seed);
        let pf = plane.frame();
        // Not found by name (a face of an imported body, named in the model it came from): the
        // planar faces parallel to the sketch plane are the candidates.
        let candidates: Vec<Vec3> = if x.from_face.is_some() && from.is_none() {
            let n = pf.normal();
            let mut at: Vec<(f64, Vec3)> = Vec::new();
            for part in &self.parts {
                for (i, face) in part.solid.faces.iter().enumerate() {
                    let (Some(fp), Some(seed)) = (face.plane, part.solid.face_point(i)) else {
                        continue;
                    };
                    let d = dot(sub(fp.origin, pf.origin), n);
                    if dot(fp.normal(), n).abs() > 1.0 - 1e-9
                        && d.abs() > 1e-6
                        && !at.iter().any(|(e, _)| (e - d).abs() < 1e-6)
                    {
                        at.push((d, seed));
                    }
                }
            }
            at.into_iter().map(|(_, p)| p).collect()
        } else {
            Vec::new()
        };
        if x.from_face.is_some() && from.is_none() && candidates.is_empty() {
            fr.notes
                .push("the face it starts from was not found".into());
        }
        let start_offset = |flip: bool, from: Option<Vec3>| {
            let f = from?;
            let n = pf.normal();
            let n = if flip { [-n[0], -n[1], -n[2]] } else { n };
            let d = dot(sub(f, pf.origin), n);
            (d.abs() > 1e-9).then(|| cadrs_core::document::Offset {
                value: d.abs(),
                expr: format!("{} mm", fmt_num(d.abs())),
                flip: d < 0.0,
            })
        };
        let make_from = |flip: bool, from: Option<Vec3>| ExtrudeFeature {
            start_offset: start_offset(flip, from),
            sketches: vec![map.feature],
            op: if x.cut {
                BooleanOp::Remove
            } else {
                BooleanOp::Add
            },
            end,
            depth: d1,
            depth_expr: format!("{} mm", fmt_num(d1)),
            flip,
            symmetric,
            second: second.clone(),
            ..ExtrudeFeature::default()
        };
        // Along the sketch normal unless SolidWorks' Reverse direction is set; then the other
        // way if that builds nothing or goes outside the saved part (the flag is fitted on few
        // parts).
        let first = !along ^ x.reversed;
        let before = Shape::of(&self.parts);
        if !candidates.is_empty() {
            // Each candidate face, each way: the configurations' saved bodies choose.
            let kinds: Vec<FeatureKind> = candidates
                .iter()
                .flat_map(|c| {
                    [first, !first].map(|fl| FeatureKind::Extrude(make_from(fl, Some(*c))))
                })
                .collect();
            let id = self.add(f, "Extrude", kinds[0].clone(), fr)?;
            // The body after it, where known, picks the candidate at once.
            // (Then from each level of SolidWorks' body after it to another: the start may be
            // none of the part's faces.)
            let mut all = kinds.clone();
            all.extend(
                self.level_pairs(f, plane, &make_from(first, None))
                    .into_iter()
                    .map(FeatureKind::Extrude),
            );
            if self.pick(f, id, &all, fr) == Some(true) {
                return Ok(());
            }
            self.set_kind(id, kinds[0].clone(), fr);
            fr.notes.push(format!(
                "the face it starts from is named in another model: {} candidates, checked against the configurations",
                kinds.len()
            ));
            self.alternatives.push((id, kinds));
            return Ok(());
        }
        let make = |flip: bool| make_from(flip, from);
        let id = self.add(f, "Extrude", FeatureKind::Extrude(make(first)), fr)?;
        // SolidWorks' own body after it says which way, where the part's deltas give it.
        match self.fit_after(f) {
            Some(2) => return Ok(()),
            Some(_) => {
                // The other way; then the other end conditions (one the tree read wrongly or
                // not at all): through all one way or both, mid plane, blind.
                let base = make(first);
                let mut tries: Vec<ExtrudeFeature> = vec![base.clone()];
                if !symmetric {
                    tries.push(make(!first));
                }
                let d = base.depth;
                let through = |flip: bool, both: bool| ExtrudeFeature {
                    end: EndType::ThroughAll,
                    symmetric: false,
                    flip,
                    second: both.then(|| EndCondition {
                        end: EndType::ThroughAll,
                        depth: d,
                        depth_expr: base.depth_expr.clone(),
                        up_to: None,
                        offset: None,
                    }),
                    ..base.clone()
                };
                tries.extend([
                    through(first, false),
                    through(!first, false),
                    through(first, true),
                ]);
                tries.push(ExtrudeFeature {
                    end: EndType::Blind,
                    symmetric: true,
                    second: None,
                    ..base.clone()
                });
                for flip in [first, !first] {
                    tries.push(ExtrudeFeature {
                        end: EndType::Blind,
                        symmetric: false,
                        second: None,
                        flip,
                        ..base.clone()
                    });
                }
                // Up to next, a vertex, surface, body or an offset from one (their faces aren't
                // read): blind to each level of SolidWorks' body after it, parallel to the sketch.
                // (Up to next too: cadrs's finds nothing where SolidWorks stops at the next face.)
                // Its start face not found (in another model): from each level of SolidWorks'
                // body after it to another, the sketch plane among them.
                // (and where the end isn't read: its start offset can be off as well, a 2018
                // part's up-to-surface extrude starting 1 mm off its sketch)
                if (x.from_face.is_some() && from.is_none()) || !matches!(x.end, 0 | 1 | 6 | 9) {
                    tries.extend(self.level_pairs(f, plane, &base));
                }
                if !matches!(x.end, 0 | 1 | 6 | 9) || x.end_unknown {
                    for t in self.levels_after(f, plane) {
                        for flip in [first, !first] {
                            tries.push(ExtrudeFeature {
                                end: EndType::Blind,
                                symmetric: false,
                                second: None,
                                flip,
                                depth: t,
                                depth_expr: format!("{} mm", fmt_num(t)),
                                ..base.clone()
                            });
                        }
                    }
                }
                let kinds: Vec<FeatureKind> = tries.into_iter().map(FeatureKind::Extrude).collect();
                self.pick(f, id, &kinds, fr);
                // The extrude's own contours, else its sketch's (a profile can keep the pick).
                let contours = if x.contours.is_empty() {
                    x.sketch
                        .or_else(|| f.children.first().copied())
                        .and_then(|sid| self.tree.features.iter().find(|t| t.id == sid))
                        .and_then(|t| match &t.kind {
                            SwKind::Sketch(sk) => Some(sk.contours.clone()),
                            _ => None,
                        })
                        .unwrap_or_default()
                } else {
                    x.contours.clone()
                };
                self.pick_regions(f, id, &map, &contours, fr);
                return Ok(());
            }
            None => {}
        }
        if self.plausible(before, x.cut) {
            return Ok(());
        }
        // No body to check against: the other way, then (an end the tree read wrongly, or one
        // that can't be met: up to next with nothing ahead) through all either way or both,
        // blind either way, kept at the first that's plausible.
        let base = make(first);
        let d = base.depth;
        let mut tries: Vec<ExtrudeFeature> = Vec::new();
        if !symmetric {
            tries.push(make(!first));
        }
        for flip in [first, !first] {
            tries.push(ExtrudeFeature {
                end: EndType::ThroughAll,
                symmetric: false,
                second: None,
                flip,
                ..base.clone()
            });
        }
        tries.push(ExtrudeFeature {
            end: EndType::ThroughAll,
            symmetric: false,
            flip: first,
            second: Some(EndCondition {
                end: EndType::ThroughAll,
                depth: d,
                depth_expr: base.depth_expr.clone(),
                up_to: None,
                offset: None,
            }),
            ..base.clone()
        });
        for flip in [first, !first] {
            tries.push(ExtrudeFeature {
                end: EndType::Blind,
                symmetric: false,
                second: None,
                flip,
                ..base.clone()
            });
        }
        for t in tries {
            self.set_kind(id, FeatureKind::Extrude(t), fr);
            if self.plausible(before, x.cut) {
                fr.notes.push(
                    "its end isn't checked (no body after it): the first plausible end is taken"
                        .into(),
                );
                return Ok(());
            }
        }
        self.set_kind(id, FeatureKind::Extrude(base), fr);
        fr.notes.push("its direction could not be told".into());
        Ok(())
    }

    /// Whether the parts as built now are plausible after a boss or cut that went from `before`:
    /// a cut removed something, a boss stayed inside the saved part's box.
    fn plausible(&self, before: Option<Shape>, cut: bool) -> bool {
        let now = Shape::of(&self.parts);
        if cut {
            return match (before, now) {
                (Some(b), Some(n)) => n.volume < b.volume - 1e-6,
                (Some(_), None) => true,
                _ => false,
            };
        }
        match (now, self.exact) {
            (Some(n), Some(x)) => (0..3)
                .all(|k| n.bbox[k] >= x.bbox[k] - 0.05 && n.bbox[k + 3] <= x.bbox[k + 3] + 0.05),
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    fn set_kind(&mut self, id: FeatureId, kind: FeatureKind, fr: &mut FeatureReport) {
        let Some(mut feature) = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(id))
            .cloned()
        else {
            return;
        };
        feature.kind = kind;
        let _ = self.s.run(&cadrs_core::commands::ReplaceFeature {
            element: self.el,
            feature,
            label: "Edit".into(),
        });
        fr.notes.retain(|n| !n.starts_with("rebuild error"));
        self.rebuild(id, fr);
    }

    fn revolve(
        &mut self,
        f: &sw::Feature,
        x: &sw::Revolve,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let map = self.sketch_map(x.sketch.or_else(|| f.children.first().copied()))?;
        use cadrs_core::document::OriginAxis;
        let read = match &x.axis {
            Some(External::SketchEntity {
                entity: Some(SkEntity::Line(i)),
                feature,
                ..
            }) => {
                let m = self.sketches.get(&feature.id).unwrap_or(&map);
                m.lines.get(i).map(|&c| AxisRef::SketchCurve {
                    sketch: m.feature,
                    curve: c,
                })
            }
            // A reference axis on one of the origin's.
            Some(External::SketchEntity { feature, .. }) => {
                self.axes.get(&feature.id).and_then(|&(p, d)| {
                    if norm3(sub(p, scale3(d, dot(p, d)))) > 1e-3 {
                        return None;
                    }
                    [
                        (OriginAxis::X, [1.0, 0.0, 0.0]),
                        (OriginAxis::Y, [0.0, 1.0, 0.0]),
                        (OriginAxis::Z, [0.0, 0.0, 1.0]),
                    ]
                    .into_iter()
                    .find(|(_, a)| norm3(cross(*a, d)) < 1e-6)
                    .map(|(o, _)| AxisRef::Origin(o))
                })
            }
            _ => None,
        };
        // Not read: each line of its sketch, then the origin's axes, against SolidWorks' body
        // after it.
        let mut axes: Vec<AxisRef> = read.into_iter().collect();
        if axes.is_empty() {
            let mut lines: Vec<(&usize, &CurveId)> = map.lines.iter().collect();
            lines.sort();
            axes.extend(lines.into_iter().map(|(_, &c)| AxisRef::SketchCurve {
                sketch: map.feature,
                curve: c,
            }));
            axes.extend(
                [OriginAxis::X, OriginAxis::Y, OriginAxis::Z]
                    .into_iter()
                    .map(AxisRef::Origin),
            );
        }
        if axes.is_empty() {
            return Err("its axis is not replayed yet".into());
        }
        let angle = x.angle.as_ref().map_or(std::f64::consts::TAU, |d| d.value);
        let deg = angle.to_degrees();
        let full = (deg - 360.0).abs() < 1e-6;
        let make = |axis: AxisRef, flip: bool| {
            FeatureKind::Revolve(RevolveFeature {
                sketches: vec![map.feature],
                op: if x.cut {
                    BooleanOp::Remove
                } else {
                    BooleanOp::Add
                },
                axis: Some(axis),
                kind: if full {
                    RevolveType::Full
                } else {
                    RevolveType::Blind
                },
                angle: deg,
                angle_expr: format!("{} deg", fmt_num(deg)),
                flip,
                ..RevolveFeature::default()
            })
        };
        let before = Shape::of(&self.parts);
        let id = self.add(f, "Revolve", make(axes[0], false), fr)?;
        if self.fit_after(f).is_some() {
            let mut kinds = Vec::new();
            for &a in &axes {
                kinds.push(make(a, false));
                if !full {
                    kinds.push(make(a, true));
                }
            }
            if self.pick(f, id, &kinds, fr) != Some(true) && read.is_none() {
                fr.notes.push(
                    "its axis is not read: none tried builds SolidWorks' body after it".into(),
                );
            }
        } else if read.is_none() {
            // (no body after it to check: the first axis tried that keeps the part inside
            // SolidWorks' saved one; a wrong axis sweeps far outside it)
            let mut inside = self.inside_exact();
            if !inside {
                'axes: for &a in axes.iter().skip(1) {
                    for fl in [false, true] {
                        if fl && full {
                            continue;
                        }
                        self.set_kind(id, make(a, fl), fr);
                        if self.inside_exact() {
                            inside = true;
                            break 'axes;
                        }
                    }
                }
            }
            if inside {
                fr.notes.push(
                    "its axis is not read: the first of its sketch's lines that keeps the part inside SolidWorks' is taken".into(),
                );
            } else {
                let _ = self.s.run(&cadrs_core::commands::DeleteFeature {
                    element: self.el,
                    feature: id,
                    label: "Delete".into(),
                });
                self.features.remove(&f.id);
                self.rebuild(id, fr);
                return Err(
                    "its axis is not read, and no axis tried keeps the part inside SolidWorks'"
                        .into(),
                );
            }
        } else if !full && !self.plausible(before, x.cut) {
            self.set_kind(id, make(axes[0], true), fr);
        }
        Ok(())
    }

    fn loft(
        &mut self,
        f: &sw::Feature,
        x: &sw::Loft,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let mut profiles = Vec::new();
        for p in &x.profiles {
            let m = self
                .sketches
                .get(&p.id)
                .ok_or_else(|| format!("its profile (feature {}) was not replayed", p.id))?;
            profiles.push(cadrs_core::advanced::LoftProfile::Sketch(m.feature));
        }
        if profiles.len() < 2 {
            return Err("it has fewer than two profiles".into());
        }
        let kind = FeatureKind::Loft(cadrs_core::advanced::LoftFeature {
            profiles,
            op: BooleanOp::Add,
            ..cadrs_core::advanced::LoftFeature::default()
        });
        self.add(f, "Loft", kind, fr).map(|_| ())
    }

    fn split_line(
        &mut self,
        f: &sw::Feature,
        x: &sw::SplitLine,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let map = self.sketch_map(x.sketch.or_else(|| f.children.first().copied()))?;
        let mut faces: Vec<FaceRef> = Vec::new();
        for t in &x.faces {
            if let Some(fc) = self.face(t)
                && !faces.iter().any(|g| g.face == fc.face)
            {
                faces.push(fc);
            }
        }
        if faces.is_empty() {
            // Not read: the planar faces SolidWorks' body after it has more faces on (the
            // same plane, facing the same way) than the part has now: the faces it split.
            faces = self.planar_faces_split_after(f);
            if !faces.is_empty() {
                fr.notes.push(format!(
                    "its {} faces found from SolidWorks' body after it",
                    faces.len()
                ));
            }
        }
        if faces.is_empty() {
            return Err("none of its faces was found".into());
        }
        let parts = faces
            .iter()
            .map(|fc| fc.part)
            .collect::<std::collections::BTreeSet<_>>();
        let kind = FeatureKind::Split(cadrs_core::advanced::SplitFeature {
            parts: parts.into_iter().collect(),
            tool: Some(cadrs_core::advanced::SplitToolRef::Sketch(map.feature)),
            split_type: cadrs_core::advanced::SplitType::Face,
            faces,
            ..cadrs_core::advanced::SplitFeature::default()
        });
        self.add(f, "Split", kind, fr).map(|_| ())
    }

    /// A body imported into the part: an Import of each of its Parasolid sections in
    /// `LocalBodies` (named after the feature, `<name>` or `<name>_<n>`; the stream isn't in
    /// tree order), hidden bodies included (a later feature used them up). A file whose
    /// sections aren't named: the next one not taken.
    fn imported_body(&mut self, f: &sw::Feature, fr: &mut FeatureReport) -> Result<(), String> {
        let named = |n: &str| {
            n == f.name
                || n.strip_prefix(f.name.as_str())
                    .and_then(|r| r.strip_prefix('_'))
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        };
        let mut picked: Vec<usize> = (0..self.local_bodies.len())
            .filter(|&i| {
                !self.local_taken[i] && self.local_bodies[i].0.as_deref().is_some_and(named)
            })
            .collect();
        // The last imported body in the tree also takes the unnamed sections left (bodies of
        // one import written without names: 2e6e140a has one named and seven unnamed).
        let last_import = self
            .tree
            .features
            .iter()
            .rev()
            .find(|x| matches!(x.kind, SwKind::ImportedBody | SwKind::ImportedSurface))
            .is_some_and(|x| x.id == f.id);
        let unnamed = |i: usize, taken: &[bool]| {
            !taken[i] && self.local_bodies[i].0.as_deref().is_none_or(str::is_empty)
        };
        if picked.is_empty() || last_import {
            let more: Vec<usize> = (0..self.local_bodies.len())
                .filter(|&i| unnamed(i, &self.local_taken) && !picked.contains(&i))
                .collect();
            if last_import {
                picked.extend(more);
            } else {
                picked.extend(more.first());
            }
        }
        if picked.is_empty() {
            if self.saved_as_only_body(
                f,
                fr,
                "its body isn't in the file (LocalBodies): the part's, as saved (nothing else builds one)",
            )? {
                return Ok(());
            }
            return Err("its body is not in the file (LocalBodies)".into());
        }
        let n = picked.len();
        for (k, i) in picked.into_iter().enumerate() {
            self.local_taken[i] = true;
            let bytes = self.local_bodies[i].1.clone();
            if n == 1 {
                self.import_transmit(f, bytes, fr)?;
            } else {
                let mut g = f.clone();
                if k > 0 {
                    g.name = format!("{} ({})", f.name, k + 1);
                }
                self.import_transmit(&g, bytes, fr)?;
            }
        }
        Ok(())
    }

    /// A mirrored part's body (moMirrorStock_c): SolidWorks keeps it un-mirrored, so it is
    /// mirrored about the plane among the feature's children that builds SolidWorks' body (or
    /// the saved part's box), the original deleted.
    fn mirror_stock(&mut self, f: &sw::Feature, fr: &mut FeatureReport) {
        use cadrs_core::pattern::{MirrorFeature, MirrorPlane, PatternType};
        let Some(&import) = self.features.get(&f.id) else {
            return;
        };
        let originals: Vec<cadrs_core::PartId> = self
            .parts
            .iter()
            .filter(|p| p.feature == import)
            .map(|p| p.id)
            .collect();
        if originals.is_empty() {
            return;
        }
        let planes: Vec<PlaneRef> = f
            .children
            .iter()
            .filter_map(|c| self.planes.get(c).and_then(|(_, p)| *p))
            .collect();
        if planes.is_empty() {
            fr.notes
                .push("its mirror plane was not found: the body is left un-mirrored".into());
            return;
        }
        let make = |p: PlaneRef| {
            FeatureKind::Mirror(MirrorFeature {
                mirror_type: PatternType::Part,
                parts: originals.clone(),
                plane: Some(MirrorPlane::Plane(p)),
                op: BooleanOp::New,
                ..MirrorFeature::default()
            })
        };
        let Ok(m) = self.add(f, "Mirror", make(planes[0]), fr) else {
            return;
        };
        self.features.insert(f.id, import);
        let del = FeatureId::new();
        if self
            .s
            .run(&AddFeature {
                element: self.el,
                feature: del,
                base_name: "Delete part".into(),
                kind: FeatureKind::DeletePart(cadrs_core::document::DeletePartFeature {
                    parts: originals.clone(),
                }),
            })
            .is_err()
        {
            return;
        }
        self.rebuild(del, fr);
        let fits = |r: &mut Self| -> bool {
            match r.fit_after(f) {
                Some(fit) => fit > 0,
                None => match (Shape::of(&r.parts), r.exact) {
                    (Some(n), Some(x)) => (0..6).all(|k| (n.bbox[k] - x.bbox[k]).abs() < 0.05),
                    _ => false,
                },
            }
        };
        for (i, &p) in planes.iter().enumerate() {
            if i > 0 {
                self.set_kind(m, make(p), fr);
                self.rebuild(del, fr);
            }
            if fits(self) {
                fr.notes.push(
                    "mirrored about its plane (SolidWorks keeps the body un-mirrored)".into(),
                );
                return;
            }
        }
        let _ = self.s.run(&cadrs_core::commands::SetSuppressed {
            element: self.el,
            features: vec![m, del],
            suppressed: true,
            label: "Suppress".into(),
        });
        fr.notes
            .push("no plane of it mirrors the body to SolidWorks' place".into());
    }

    /// For the part's only body-making feature, whose body isn't in the file: SolidWorks' saved
    /// body as it (an Import), noted `why`. Whether it was.
    fn saved_as_only_body(
        &mut self,
        f: &sw::Feature,
        fr: &mut FeatureReport,
        why: &str,
    ) -> Result<bool, String> {
        let only = self
            .tree
            .features
            .iter()
            .filter(|x| {
                !builds_nothing(&x.class)
                    && !matches!(
                        x.kind,
                        SwKind::Sketch(_) | SwKind::Plane(_) | SwKind::RefAxis(_)
                    )
            })
            .count()
            == 1;
        let Some(step) = self.final_step.clone().filter(|_| only) else {
            return Ok(false);
        };
        let id = FeatureId::new();
        self.s
            .run(&cadrs_core::import::AddImport {
                element: self.el,
                feature: id,
                file_name: format!("{}.step", f.name),
                bytes: std::sync::Arc::new(step.into_bytes()),
                y_axis_up: true,
                units: None,
            })
            .map_err(|e| e.to_string())?;
        self.rename(id, &f.name);
        self.features.insert(f.id, id);
        self.rebuild(id, fr);
        fr.notes.push(why.into());
        Ok(true)
    }

    /// A body a split saved from another part: its Parasolid transmit, kept in the tree, as an
    /// Import (the other part's history isn't in this file).
    fn split_body(
        &mut self,
        f: &sw::Feature,
        x: &sw::SplitBody,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let Some(body) = x.body.clone() else {
            if self.saved_as_only_body(
                f,
                fr,
                "the body of a part it was derived from, not in the file: the part's, as saved (nothing else builds one)",
            )? {
                return Ok(());
            }
            return Err("its body is not read".into());
        };
        self.import_transmit(f, body, fr)?;
        fr.notes.push(match &x.configuration {
            Some(c) => format!("the body of a split in another part (configuration {c})"),
            None => "the body of a split in another part".into(),
        });
        Ok(())
    }

    /// A body delete as a cadrs Delete part: the bodies the tree names, else the parts with no
    /// part of the same volume in SolidWorks' body after it.
    fn delete_body(
        &mut self,
        f: &sw::Feature,
        x: &sw::DeleteBody,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let mut parts = self.bodies(&x.bodies);
        if parts.is_empty()
            && let Some((_, after)) = self.mark_after(f).and_then(|m| self.saved_at(m))
        {
            let vol = |p: &Part| p.mass.as_ref().map(|m| m.volume);
            parts = self
                .parts
                .iter()
                .filter(|p| {
                    let Some(v) = vol(p) else { return false };
                    !after
                        .iter()
                        .any(|a| vol(a).is_some_and(|w| (w - v).abs() <= 1e-3 * v.abs().max(1e-9)))
                })
                .map(|p| p.id)
                .collect();
        }
        if parts.is_empty() {
            // Nothing to delete (a Delete/Keep that keeps every body): fine if the parts are
            // already SolidWorks' body after it.
            if self.fit_after(f).is_some_and(|fit| fit > 0) {
                fr.outcome = FeatureOutcome::Ignored;
                return Ok(());
            }
            // No body after it to tell (imported bodies aren't in the rollback partitions):
            // a Delete/Keep followed by a fresh import clears the bodies made before it.
            let i = self.tree.features.iter().position(|x| x.id == f.id);
            let import_follows = i.is_some_and(|i| {
                self.tree.features[i + 1..]
                    .iter()
                    .find(|x| {
                        !matches!(
                            x.kind,
                            SwKind::Sketch(_) | SwKind::Plane(_) | SwKind::Folder
                        )
                    })
                    .is_some_and(|x| {
                        matches!(x.kind, SwKind::ImportedBody | SwKind::ImportedSurface)
                    })
            });
            if import_follows && self.fit_after(f).is_none() && !self.parts.is_empty() {
                fr.notes.push(
                    "which bodies it deletes isn't read: those made before it (a fresh import follows)".into(),
                );
                parts = self.parts.iter().map(|p| p.id).collect();
            } else {
                return Err("the bodies it deletes were not found".into());
            }
        }
        let kind = FeatureKind::DeletePart(cadrs_core::document::DeletePartFeature { parts });
        self.add(f, "Delete part", kind, fr).map(|_| ())
    }

    /// A scale as a cadrs Transform, Scale uniformly about the origin. SolidWorks' factors are
    /// per axis (`[1.08, 1, 1]` scales X alone, as the pin parts show); a scale that isn't
    /// the same on all three, cadrs has no transform for yet.
    fn scale(
        &mut self,
        f: &sw::Feature,
        x: &sw::Scale,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::transform::{TransformFeature, TransformType};
        let [a, b, c] = x.factors;
        let parts: Vec<cadrs_core::PartId> = self.parts.iter().map(|p| p.id).collect();
        if parts.is_empty() {
            return Err("there is no part to scale".into());
        }
        if (a - b).abs() > 1e-12 || (a - c).abs() > 1e-12 {
            // By X, Y and Z: SolidWorks' axes are cadrs's (x, -z, y), so its factors
            // (sx, sy, sz) are cadrs's (sx, sz, sy).
            let f3 = [a, c, b];
            let kind = FeatureKind::Transform(TransformFeature {
                transform_type: TransformType::ScaleXyz,
                parts,
                scale_xyz: f3,
                scale_xyz_expr: f3.map(fmt_num),
                ..TransformFeature::default()
            });
            self.add(f, "Scale", kind, fr)?;
            return Ok(());
        }
        let k = a;
        let kind = FeatureKind::Transform(TransformFeature {
            transform_type: TransformType::ScaleUniformly,
            parts,
            scale: k,
            scale_expr: fmt_num(k),
            ..TransformFeature::default()
        });
        self.add(f, "Scale", kind, fr)?;
        if self.fit_after(f) == Some(0) {
            fr.notes.push(
                "scaled uniformly about the origin; SolidWorks' body after it differs (about the centroid, or X only?)"
                    .into(),
            );
        }
        Ok(())
    }

    /// Imports Parasolid transmit `bytes` (binary or text) as feature `f`.
    fn import_transmit(
        &mut self,
        f: &sw::Feature,
        bytes: Vec<u8>,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let ext = if bytes.starts_with(b"PS") {
            "x_b"
        } else {
            "x_t"
        };
        let id = FeatureId::new();
        self.s
            .run(&cadrs_core::import::AddImport {
                element: self.el,
                feature: id,
                file_name: format!("{}.{ext}", f.name),
                bytes: std::sync::Arc::new(bytes),
                y_axis_up: true,
                units: None,
            })
            .map_err(|e| e.to_string())?;
        self.rename(id, &f.name);
        self.features.insert(f.id, id);
        self.rebuild(id, fr);
        Ok(())
    }

    /// The cadrs features of SolidWorks features `ids` (those replayed).
    fn mapped(&self, ids: &[u32], fr: &mut FeatureReport) -> Vec<FeatureId> {
        let out: Vec<FeatureId> = ids
            .iter()
            .filter_map(|i| self.features.get(i).copied())
            .filter(|id| !self.stood_in.contains(id))
            .collect();
        if out.len() < ids.len() {
            fr.notes.push(format!(
                "{} of its {} features were not replayed",
                ids.len() - out.len(),
                ids.len()
            ));
        }
        out
    }

    /// The parts the bodies (each named by a face) are.
    fn bodies(&self, names: &[TopoName]) -> Vec<cadrs_core::PartId> {
        let mut out = Vec::new();
        for t in names {
            if let Some(f) = self.face(t)
                && !out.contains(&f.part)
            {
                out.push(f.part);
            }
        }
        out
    }

    fn faces_of(&self, names: &[TopoName]) -> Vec<FaceRef> {
        names.iter().filter_map(|t| self.face(t)).collect()
    }

    fn mirror(
        &mut self,
        f: &sw::Feature,
        x: &sw::Mirror,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::pattern::{MirrorFeature, MirrorPlane, PatternType};
        let read_plane = match &x.plane {
            Some(sw::PlaneReference::Plane(r)) => self
                .planes
                .get(&r.id)
                .and_then(|(_, p)| *p)
                .map(MirrorPlane::Plane),
            Some(sw::PlaneReference::Face(t)) => self.face(t).map(MirrorPlane::Face),
            None => None,
        };
        let seeds = self.pattern_seeds(&x.features, &x.bodies, &x.faces, fr);
        // What isn't read is chosen against SolidWorks' body after it: the default planes and
        // the planes read, the whole body or the last features.
        let planes: Vec<MirrorPlane> = match read_plane {
            Some(p) => vec![p],
            None => self
                .candidate_planes()
                .into_iter()
                .map(MirrorPlane::Plane)
                .collect(),
        };
        let guessed = read_plane.is_none() || seeds.len() > 1;
        if guessed && self.fit_after(f).is_none() {
            return Err(if read_plane.is_none() {
                "its mirror plane was not found".into()
            } else {
                "nothing it mirrors was found".into()
            });
        }
        if seeds.is_empty() {
            return Err("nothing it mirrors was found".into());
        }
        let mut kinds = Vec::new();
        for plane in &planes {
            for (t, parts, features, faces) in &seeds {
                kinds.push(FeatureKind::Mirror(MirrorFeature {
                    mirror_type: *t,
                    parts: parts.clone(),
                    features: features.clone(),
                    faces: faces.clone(),
                    plane: Some(*plane),
                    op: BooleanOp::Add,
                    ..MirrorFeature::default()
                }));
            }
        }
        let id = self.add(f, "Mirror", kinds[0].clone(), fr)?;
        if guessed {
            self.pick(f, id, &kinds, fr);
            fr.notes.push(
                "its plane or what it mirrors chosen against SolidWorks' body after it".into(),
            );
        }
        let _ = PatternType::Feature;
        Ok(())
    }

    /// A Move Face that offsets or translates faces (its distance; a rotation isn't
    /// replayed): the faces the tree names, else the planar faces SolidWorks' body after it has
    /// left; all of them or one at a time, outward or inward, as that body has it.
    fn move_face(
        &mut self,
        f: &sw::Feature,
        x: &sw::MoveFace,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::direct_edit::{DirectEditFeature, DirectEditKind};
        let d = x
            .distance
            .as_ref()
            .ok_or("a face rotation is not replayed yet")?
            .value
            * 1000.0;
        let mut faces: Vec<FaceRef> = x.faces.iter().filter_map(|t| self.face(t)).collect();
        if faces.is_empty() {
            faces = self.planar_faces_gone_after(f);
        }
        if faces.is_empty() {
            return Err("the faces it moves were not found".into());
        }
        let make = |fs: Vec<FaceRef>, dist: f64| {
            FeatureKind::DirectEdit(DirectEditFeature {
                kind: DirectEditKind::MoveFace,
                faces: fs,
                distance: dist,
                distance_expr: format!("{} mm", fmt_num(dist)),
            })
        };
        let mut kinds = vec![make(faces.clone(), d), make(faces.clone(), -d)];
        if faces.len() > 1 {
            for fc in faces.iter().take(8) {
                kinds.push(make(vec![*fc], d));
                kinds.push(make(vec![*fc], -d));
            }
        }
        let id = self.add(f, "Move face", kinds[0].clone(), fr)?;
        self.pick(f, id, &kinds, fr);
        Ok(())
    }

    /// What a pattern or mirror copies: what the tree names, else (to be chosen against the
    /// body after it) the whole body, and the last one, two or three features that built it.
    #[allow(clippy::type_complexity)]
    fn pattern_seeds(
        &mut self,
        ids: &[u32],
        bodies: &[TopoName],
        faces: &[TopoName],
        fr: &mut FeatureReport,
    ) -> Vec<(
        cadrs_core::pattern::PatternType,
        Vec<cadrs_core::PartId>,
        Vec<FeatureId>,
        Vec<FaceRef>,
    )> {
        use cadrs_core::pattern::PatternType;
        let features = self.mapped(ids, fr);
        let parts = self.bodies(bodies);
        let faces = self.faces_of(faces);
        if !features.is_empty() {
            return vec![(PatternType::Feature, Vec::new(), features, Vec::new())];
        }
        if !parts.is_empty() {
            return vec![(PatternType::Part, parts, Vec::new(), Vec::new())];
        }
        if !faces.is_empty() {
            return vec![(PatternType::Face, Vec::new(), Vec::new(), faces)];
        }
        let mut out = Vec::new();
        let last: Vec<FeatureId> = self
            .s
            .doc
            .element(self.el)
            .map(|e| {
                e.features()
                    .iter()
                    .filter(|x| x.is_part_feature() && !self.stood_in.contains(&x.id))
                    .filter(|x| !matches!(x.kind, FeatureKind::Import(_)))
                    .map(|x| x.id)
                    .collect()
            })
            .unwrap_or_default();
        for k in 1..=3.min(last.len()) {
            out.push((
                PatternType::Feature,
                Vec::new(),
                last[last.len() - k..].to_vec(),
                Vec::new(),
            ));
        }
        let all: Vec<cadrs_core::PartId> = self.parts.iter().map(|p| p.id).collect();
        if !all.is_empty() {
            out.push((PatternType::Part, all, Vec::new(), Vec::new()));
        }
        out
    }

    /// The planes a mirror or pattern direction may use when the tree doesn't say: the
    /// default ones and every plane replayed.
    fn candidate_planes(&self) -> Vec<PlaneRef> {
        let mut out: Vec<PlaneRef> = PlaneRef::ALL.to_vec();
        for (_, p) in self.planes.values() {
            if let Some(p) = p
                && !out.contains(p)
            {
                out.push(*p);
            }
        }
        out
    }

    /// A direction SolidWorks gives as a sketch line or a model edge.
    fn direction(&self, e: &External) -> Option<cadrs_core::document::DirectionRef> {
        use cadrs_core::document::DirectionRef;
        match e {
            External::SketchEntity {
                feature,
                entity: Some(SkEntity::Line(i)),
                ..
            } => {
                let m = self.sketches.get(&feature.id)?;
                Some(DirectionRef::SketchLine {
                    sketch: m.feature,
                    curve: *m.lines.get(i)?,
                })
            }
            External::Edge(t) => self.edge(t).map(DirectionRef::Edge),
            _ => None,
        }
    }

    fn linear_pattern(
        &mut self,
        f: &sw::Feature,
        x: &sw::LinearPattern,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::document::DirectionRef;
        use cadrs_core::pattern::{LinearDirection, PatternFeature, PatternKind};
        let seeds = self.pattern_seeds(&x.features, &x.bodies, &x.faces, fr);
        if seeds.is_empty() {
            return Err("nothing it patterns was found".into());
        }
        let ldir = |d: DirectionRef, k: usize, flip: bool| -> Option<LinearDirection> {
            let count = *x.counts.get(k)?;
            let mm = x.spacings.get(k).copied().unwrap_or(0.0) * 1000.0;
            Some(LinearDirection {
                direction: Some(d),
                distance: mm,
                distance_expr: format!("{} mm", fmt_num(mm)),
                count,
                flip,
                ..LinearDirection::default()
            })
        };
        // Directions as read, else the default planes' normals (the origin's axes) and the
        // planes replayed, chosen against SolidWorks' body after it.
        let read = |k: usize| x.directions.get(k).and_then(|e| self.direction(e));
        let read1 = read(0);
        let read2 = read(1);
        let dirs1: Vec<DirectionRef> = match read1 {
            Some(d) => vec![d],
            None => self
                .candidate_planes()
                .into_iter()
                .map(DirectionRef::PlaneNormal)
                .collect(),
        };
        let guessed = read1.is_none() || seeds.len() > 1;
        if guessed && self.fit_after(f).is_none() {
            return Err(if read1.is_none() {
                "its first direction was not found".into()
            } else {
                "nothing it patterns was found".into()
            });
        }
        let second_count = x.counts.get(1).copied().unwrap_or(1);
        let dirs2: Vec<Option<DirectionRef>> = if second_count > 1 {
            match read2 {
                Some(d) => vec![Some(d)],
                None => self
                    .candidate_planes()
                    .into_iter()
                    .map(|p| Some(DirectionRef::PlaneNormal(p)))
                    .collect(),
            }
        } else {
            vec![None]
        };
        let make = |d1: DirectionRef, d2: Option<DirectionRef>, f1: bool, f2: bool, seed: usize| {
            let (t, parts, features, faces) = &seeds[seed];
            let first = ldir(d1, 0, f1)?;
            let mut p = PatternFeature {
                kind: PatternKind::Linear,
                pattern_type: *t,
                parts: parts.clone(),
                features: features.clone(),
                faces: faces.clone(),
                first,
                ..PatternFeature::default()
            };
            if let Some(d2) = d2 {
                p.second_on = true;
                p.second = ldir(d2, 1, f2)?;
            }
            Some(FeatureKind::Pattern(p))
        };
        let mut kinds = Vec::new();
        for seed in 0..seeds.len() {
            for &d1 in &dirs1 {
                for &d2 in &dirs2 {
                    for (f1, f2) in [(false, false), (true, false), (false, true), (true, true)] {
                        if d2.is_none() && f2 {
                            continue;
                        }
                        kinds.extend(make(d1, d2, f1, f2, seed));
                    }
                }
            }
        }
        kinds.truncate(96);
        let Some(first) = kinds.first().cloned() else {
            return Err("its count is not read".into());
        };
        let id = self.add(f, "Linear pattern", first, fr)?;
        if self.fit_after(f).is_some() {
            self.pick(f, id, &kinds, fr);
            if guessed {
                fr.notes.push(
                    "its direction or what it patterns chosen against SolidWorks' body after it"
                        .into(),
                );
            }
        } else {
            // Which way along each direction is not read: the way that stays inside the saved
            // part.
            for k in kinds.iter().skip(1).take(3) {
                if self.inside_exact() {
                    break;
                }
                self.set_kind(id, k.clone(), fr);
            }
        }
        Ok(())
    }

    /// A circular pattern of features. Its axis is the tree's where read (a sketch line or
    /// circle, an edge, a reference axis on one of the origin's); else the origin's axes are
    /// tried. Equal spacing over the angle or the angle between instances, and the way round,
    /// are the ones that build SolidWorks' body after it.
    fn circular_pattern(
        &mut self,
        f: &sw::Feature,
        x: &sw::CircularPattern,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::document::OriginAxis;
        use cadrs_core::pattern::{LinearDirection, PatternFeature, PatternKind, PatternType};
        let features = self.mapped(&x.features, fr);
        if features.is_empty() {
            return Err("nothing it patterns was found".into());
        }
        let count = x.count.ok_or("its instance count is not read")?;
        let angle = x.angle.ok_or("its angle is not read")?.to_degrees();
        let origin_axis = |p: Vec3, d: Vec3| -> Option<AxisRef> {
            if norm3(sub(p, scale3(d, dot(p, d)))) > 1e-3 {
                return None;
            }
            [
                (OriginAxis::X, [1.0, 0.0, 0.0]),
                (OriginAxis::Y, [0.0, 1.0, 0.0]),
                (OriginAxis::Z, [0.0, 0.0, 1.0]),
            ]
            .into_iter()
            .find(|(_, a)| norm3(cross(*a, d)) < 1e-6)
            .map(|(o, _)| AxisRef::Origin(o))
        };
        let read = match &x.axis {
            Some(External::SketchEntity {
                feature,
                entity: Some(e @ (SkEntity::Line(_) | SkEntity::Arc(_))),
                ..
            }) => self.sketches.get(&feature.id).and_then(|m| {
                let c = match e {
                    SkEntity::Line(i) => m.lines.get(i),
                    SkEntity::Arc(i) => m.arcs.get(i),
                    _ => None,
                }?;
                Some(AxisRef::SketchCurve {
                    sketch: m.feature,
                    curve: *c,
                })
            }),
            Some(External::SketchEntity { feature, .. }) => self
                .axes
                .get(&feature.id)
                .and_then(|&(p, d)| origin_axis(p, d)),
            Some(External::Edge(t)) => self.edge(t).map(AxisRef::Edge),
            _ => None,
        };
        let mut axes: Vec<AxisRef> = read.into_iter().collect();
        if axes.is_empty() {
            axes.extend(
                [OriginAxis::X, OriginAxis::Y, OriginAxis::Z]
                    .into_iter()
                    .map(AxisRef::Origin),
            );
        }
        let full = (angle - 360.0).abs() < 1e-6;
        let make = |axis: &AxisRef, equal: bool, flip: bool| {
            let total = if equal || full {
                angle
            } else {
                angle * (count.max(2) - 1) as f64
            };
            FeatureKind::Pattern(PatternFeature {
                kind: PatternKind::Circular,
                pattern_type: PatternType::Feature,
                features: features.clone(),
                axis: Some(*axis),
                angle: total,
                angle_expr: format!("{} deg", fmt_num(total)),
                equal_spacing: equal || full,
                first: LinearDirection {
                    count,
                    flip,
                    ..LinearDirection::default()
                },
                ..PatternFeature::default()
            })
        };
        let mut tries = Vec::new();
        for a in &axes {
            for equal in if full { vec![true] } else { vec![false, true] } {
                for flip in [false, true] {
                    tries.push((*a, equal, flip));
                }
            }
        }
        let (a0, e0, f0) = tries[0];
        let id = self.add(f, "Circular pattern", make(&a0, e0, f0), fr)?;
        if self.as_saved_after(f) == Some(false) {
            let mut found = false;
            for (a, e, fl) in tries.iter().skip(1) {
                self.set_kind(id, make(a, *e, *fl), fr);
                if self.as_saved_after(f) == Some(true) {
                    found = true;
                    break;
                }
            }
            if !found {
                self.set_kind(id, make(&a0, e0, f0), fr);
            }
        } else if read.is_none() && self.as_saved_after(f).is_none() {
            fr.notes
                .push("its axis is not read: the origin's X axis is taken".into());
        }
        Ok(())
    }

    /// Whether the parts as built now stay inside the saved part's box.
    fn inside_exact(&self) -> bool {
        match (Shape::of(&self.parts), self.exact) {
            (Some(n), Some(x)) => (0..3)
                .all(|k| n.bbox[k] >= x.bbox[k] - 0.05 && n.bbox[k + 3] <= x.bbox[k + 3] + 0.05),
            _ => true,
        }
    }

    // Features on edges and faces ------------------------------------------------------------

    /// The face pattern a SolidWorks surface id stands for.
    fn pattern(&self, s: &SurfId) -> Option<Pat> {
        let fid = s.feature?.id;
        let op = *self.features.get(&fid)?;
        Some(match &s.how {
            SurfHow::FromSketchEntity { entity } => {
                let sk = self.sketch_of_feature(fid)?;
                let c = *sk.by_id.get(&(*entity as i32))?;
                Pat::Side(op, vec![curve_key(c)])
            }
            SurfHow::FromSketchEntity3 { ints } => {
                let sk = self.sketch_of_feature(fid)?;
                let c = *sk.by_id.get(&ints[0])?;
                Pat::Side(op, vec![curve_key(c)])
            }
            SurfHow::EndFace { end } | SurfHow::EndFace3 { end, .. } => Pat::Cap(op, *end == 1),
            _ => Pat::Any(op),
        })
    }

    /// The sketch a feature (an extrude, a revolve) was made from.
    fn sketch_of_feature(&self, fid: u32) -> Option<&SketchMap> {
        let f = self.feature_by_id(fid)?;
        let sk = match &f.kind {
            SwKind::Extrude(x) => x.sketch,
            SwKind::Revolve(x) => x.sketch,
            _ => None,
        }
        .or_else(|| f.children.first().copied())?;
        self.sketches.get(&sk)
    }

    /// The two face patterns of a SolidWorks edge name.
    fn edge_patterns(&self, t: &TopoName) -> Option<(Pat, Pat)> {
        let ids: Vec<&SurfId> = t.chains.iter().flatten().collect();
        let a = self.pattern(ids.first()?)?;
        let b = self.pattern(ids.get(1)?)?;
        Some((a, b))
    }

    fn edge(&self, t: &TopoName) -> Option<EdgeRef> {
        let (a, b) = self.edge_patterns(t)?;
        for part in &self.parts {
            for e in &part.solid.edges {
                let [f, g] = e.name.faces;
                if (a.matches(&f) && b.matches(&g)) || (a.matches(&g) && b.matches(&f)) {
                    let seed = e
                        .points
                        .get(e.points.len() / 2)
                        .copied()
                        .unwrap_or([0.0; 3]);
                    return Some(EdgeRef {
                        part: part.id,
                        edge: e.name,
                        seed,
                    });
                }
            }
        }
        None
    }

    fn face(&self, t: &TopoName) -> Option<FaceRef> {
        let first = t.chains.iter().flatten().next()?;
        let pat = self.pattern(first)?;
        for part in &self.parts {
            if let Some(i) = part.solid.faces.iter().position(|f| pat.matches(&f.name)) {
                return Some(FaceRef {
                    part: part.id,
                    face: part.solid.faces[i].name,
                    seed: part.solid.face_point(i).unwrap_or([0.0; 3]),
                });
            }
        }
        None
    }

    fn edges(&self, names: &[TopoName], fr: &mut FeatureReport) -> Vec<EdgeOrFace> {
        let mut out = Vec::new();
        let mut lost = 0;
        let debug = std::env::var_os("CADRS_SW_DEBUG").is_some();
        for t in names {
            match self.edge(t) {
                Some(e) => {
                    if debug {
                        eprintln!(
                            "edge {:?} -> {:?} at {:?}",
                            self.edge_patterns(t),
                            e.edge,
                            e.seed
                        );
                    }
                    if out
                        .iter()
                        .any(|o| matches!(o, EdgeOrFace::Edge(x) if x.edge == e.edge))
                    {
                        fr.notes
                            .push("two of its edge names found the same edge".into());
                    }
                    out.push(EdgeOrFace::Edge(e))
                }
                None => lost += 1,
            }
        }
        if lost > 0 {
            fr.notes
                .push(format!("{lost} of its {} edges not found", names.len()));
        }
        out
    }

    fn fillet(
        &mut self,
        f: &sw::Feature,
        x: &sw::Fillet,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let r = x.dimension.as_ref().map_or(x.radius, |d| d.value) * 1000.0;
        // (CADRS_SW_NO_EDGE_NAMES: edges from the body after it alone, to test that way.)
        let mut entities = if std::env::var_os("CADRS_SW_NO_EDGE_NAMES").is_some() {
            Vec::new()
        } else {
            self.edges(&x.edges, fr)
        };
        if entities.is_empty() && r > 0.0 {
            // The edges SolidWorks' body after it no longer has (rounded away).
            entities = self.edges_gone_after(f, (0.1 * r).max(1e-3));
            if !entities.is_empty() {
                fr.notes.push(format!(
                    "its {} edges found from SolidWorks' body after it",
                    entities.len()
                ));
            }
        }
        if entities.is_empty() {
            return Err("none of its edges was found".into());
        }
        if x.variable {
            return self.variable_fillet(f, x, entities, r, fr);
        }
        let base = FilletFeature {
            entities,
            size: r,
            size_expr: format!("{} mm", fmt_num(r)),
            tangent_propagation: true,
            ..FilletFeature::default()
        };
        let id = self.add(f, "Fillet", FeatureKind::Fillet(base.clone()), fr)?;
        let sets = self.edge_choices(f, &base.entities, (0.1 * r).max(1e-3));
        if !sets.is_empty() {
            let mut kinds = vec![FeatureKind::Fillet(base.clone())];
            kinds.extend(sets.into_iter().map(|e| {
                FeatureKind::Fillet(FilletFeature {
                    entities: e,
                    ..base.clone()
                })
            }));
            self.pick(f, id, &kinds, fr);
        }
        Ok(())
    }

    /// A variable-radius fillet: its radii (KeyWords) at the ends of its edges. Which radius
    /// goes to which vertex, and a smooth or straight transition, aren't read: the choices are
    /// tried against SolidWorks' body after it.
    fn variable_fillet(
        &mut self,
        f: &sw::Feature,
        x: &sw::Fillet,
        entities: Vec<EdgeOrFace>,
        r: f64,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::applied::VertexRadius;
        use cadrs_core::document::VertexRef;
        let radii: Vec<f64> = x
            .radii
            .iter()
            .map(|d| d.value * 1000.0)
            .filter(|v| *v > 0.0)
            .collect();
        // The edges' end vertices (each once), in the order the edges give them.
        let mut ends: Vec<VertexRef> = Vec::new();
        for e in &entities {
            let EdgeOrFace::Edge(er) = e else { continue };
            let Some(part) = self.parts.iter().find(|p| p.id == er.part) else {
                continue;
            };
            let Some(edge) = part.solid.edges.iter().find(|x| x.name == er.edge) else {
                continue;
            };
            for p in [edge.points.first(), edge.points.last()]
                .into_iter()
                .flatten()
            {
                let Some(v) = part
                    .solid
                    .vertices
                    .iter()
                    .min_by(|a, b| norm3(sub(a.point, *p)).total_cmp(&norm3(sub(b.point, *p))))
                else {
                    continue;
                };
                if norm3(sub(v.point, *p)) < 1e-6 && !ends.iter().any(|w| w.vertex == v.name) {
                    ends.push(VertexRef {
                        part: part.id,
                        vertex: v.name,
                        point: v.point,
                    });
                }
            }
        }
        let base = FilletFeature {
            entities: entities.clone(),
            size: r,
            size_expr: format!("{} mm", fmt_num(r)),
            tangent_propagation: true,
            ..FilletFeature::default()
        };
        if radii.len() < 2 || ends.len() < 2 {
            fr.notes.push("a variable-radius fillet replayed at its smallest radius (its vertices or radii not found)".into());
            return self
                .add(f, "Fillet", FeatureKind::Fillet(base), fr)
                .map(|_| ());
        }
        let make = |order: &[f64], smooth: bool| {
            FeatureKind::Fillet(FilletFeature {
                variable: true,
                vertices: ends
                    .iter()
                    .zip(order.iter().cycle())
                    .map(|(v, &rad)| VertexRadius {
                        vertex: *v,
                        radius: rad,
                        expr: format!("{} mm", fmt_num(rad)),
                    })
                    .collect(),
                smooth_transition: smooth,
                ..base.clone()
            })
        };
        let rev: Vec<f64> = radii.iter().rev().copied().collect();
        let kinds: Vec<FeatureKind> =
            [(&radii, true), (&rev, true), (&radii, false), (&rev, false)]
                .into_iter()
                .map(|(o, sm)| make(o, sm))
                .collect();
        let id = self.add(f, "Fillet", kinds[0].clone(), fr)?;
        self.pick(f, id, &kinds, fr);
        Ok(())
    }

    /// A 3D sketch: its lines and arcs, in model space (cadrs's 3D sketch holds fixed curves).
    /// An arc is read by its centre and ends: it runs the short way between them; a full
    /// circle or a half one (no plane to tell) is left out, noted.
    fn sketch_3d(
        &mut self,
        f: &sw::Feature,
        x: &sw::Sketch3D,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::sketch3d::{Sketch3dCurve, Sketch3dFeature};
        let at = |i: usize| x.points.get(i).map(|(_, p)| to_cadrs(*p));
        let mut curves = Vec::new();
        let mut left = 0;
        for l in x.lines.iter().filter(|l| !l.construction) {
            match (at(l.start), at(l.end)) {
                (Some(a), Some(b)) if norm3(sub(a, b)) > 1e-9 => {
                    curves.push(Sketch3dCurve::Line { start: a, end: b })
                }
                _ => left += 1,
            }
        }
        for a in x.arcs.iter().filter(|a| !a.construction) {
            let (Some(c), Some(p), Some(q)) = (at(a.centre), at(a.start), at(a.end)) else {
                left += 1;
                continue;
            };
            let (u, w) = (sub(p, c), sub(q, c));
            let r = norm3(u);
            let mid = add(u, w);
            if norm3(cross(u, w)) < 1e-9 * r * r || norm3(mid) < 1e-9 {
                left += 1;
                continue;
            }
            let mid = add(c, scale3(mid, r / norm3(mid)));
            curves.push(Sketch3dCurve::Arc {
                start: p,
                mid,
                end: q,
            });
        }
        if curves.is_empty() {
            return Err("its 3D curves were not read".into());
        }
        if left > 0 {
            fr.notes.push(format!(
                "{left} of its curves left out (a full or half circle, or not read)"
            ));
        }
        let kind = FeatureKind::Sketch3d(Sketch3dFeature {
            curves,
            ..Sketch3dFeature::default()
        });
        self.add(f, "3D sketch", kind, fr).map(|_| ())
    }

    /// A dome on flat faces: the faces the tree names, else those SolidWorks' body after it no
    /// longer has; raised or sunk, creased or continuous, as that body has it.
    fn dome(
        &mut self,
        f: &sw::Feature,
        x: &sw::Dome,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::applied::DomeFeature;
        let h = x.height.as_ref().ok_or("its height is not read")?.value * 1000.0;
        let mut faces: Vec<FaceRef> = x.faces.iter().filter_map(|t| self.face(t)).collect();
        if faces.is_empty() {
            faces = self.planar_faces_gone_after(f);
            if !faces.is_empty() {
                fr.notes.push(format!(
                    "its {} faces found from SolidWorks' body after it",
                    faces.len()
                ));
            }
        }
        if faces.is_empty() {
            return Err("the faces it domes were not found".into());
        }
        let make = |reverse: bool, continuous: bool, elliptical: bool| {
            FeatureKind::Dome(DomeFeature {
                faces: faces.clone(),
                height: h,
                height_expr: format!("{} mm", fmt_num(h)),
                reverse,
                elliptical,
                continuous,
            })
        };
        let mut kinds = Vec::new();
        for reverse in [false, true] {
            for continuous in [false, true] {
                for elliptical in [false, true] {
                    kinds.push(make(reverse, continuous, elliptical));
                }
            }
        }
        let id = self.add(f, "Dome", kinds[0].clone(), fr)?;
        self.pick(f, id, &kinds, fr);
        Ok(())
    }

    fn chamfer(
        &mut self,
        f: &sw::Feature,
        x: &sw::Chamfer,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let d = x.distance.as_ref().ok_or("its distance is not read")?.value * 1000.0;
        // (CADRS_SW_NO_EDGE_NAMES: edges from the body after it alone, to test that way.)
        let mut entities = if std::env::var_os("CADRS_SW_NO_EDGE_NAMES").is_some() {
            Vec::new()
        } else {
            self.edges(&x.edges, fr)
        };
        if entities.is_empty() && d > 0.0 {
            // The edges SolidWorks' body after it no longer has (cut away).
            entities = self.edges_gone_after(f, (0.1 * d).max(1e-3));
            if !entities.is_empty() {
                fr.notes.push(format!(
                    "its {} edges found from SolidWorks' body after it",
                    entities.len()
                ));
            }
        }
        if entities.is_empty() {
            return Err("none of its edges was found".into());
        }
        let mut c = ChamferFeature {
            entities,
            distance: d,
            distance_expr: format!("{} mm", fmt_num(d)),
            tangent_propagation: true,
            ..ChamferFeature::default()
        };
        if let Some(second) = &x.second {
            let a = second.value.to_degrees();
            if (a - 45.0).abs() > 1e-9 {
                c.kind = ChamferType::DistanceAngle;
                c.angle = a;
                c.angle_expr = format!("{} deg", fmt_num(a));
            }
        }
        let id = self.add(f, "Chamfer", FeatureKind::Chamfer(c.clone()), fr)?;
        let sets = self.edge_choices(f, &c.entities, (0.1 * d).max(1e-3));
        if !sets.is_empty() {
            let mut kinds = vec![FeatureKind::Chamfer(c.clone())];
            kinds.extend(sets.into_iter().map(|e| {
                FeatureKind::Chamfer(ChamferFeature {
                    entities: e,
                    ..c.clone()
                })
            }));
            self.pick(f, id, &kinds, fr);
        }
        Ok(())
    }

    /// Other edge sets to try where the edges first taken don't build SolidWorks' body after
    /// `f`: the edges that body no longer has (if not those already), and of whichever set is
    /// in hand all but one, one alone and (up to five) pairs.
    fn edge_choices(
        &mut self,
        f: &sw::Feature,
        first: &[EdgeOrFace],
        away: f64,
    ) -> Vec<Vec<EdgeOrFace>> {
        if !matches!(self.fit_after(f), Some(0 | 1)) {
            return Vec::new();
        }
        let gone = self.edges_gone_after(f, away);
        let mut out: Vec<Vec<EdgeOrFace>> = Vec::new();
        if !gone.is_empty() && gone != first {
            // (with the feature built, the edges still to go are those its names missed: with
            // the named ones, first)
            if !first.is_empty() {
                let mut both = first.to_vec();
                both.extend(gone.iter().filter(|e| !first.contains(e)).copied());
                out.push(both);
            }
            out.push(gone.clone());
        }
        for set in [first.to_vec(), gone] {
            let n = set.len();
            if !(2..=8).contains(&n) {
                continue;
            }
            for skip in 0..n {
                out.push((0..n).filter(|&i| i != skip).map(|i| set[i]).collect());
            }
            out.extend(set.iter().map(|e| vec![*e]));
            if n <= 5 {
                for i in 0..n {
                    for j in i + 1..n {
                        out.push(vec![set[i], set[j]]);
                    }
                }
            }
        }
        out.dedup();
        out
    }

    /// The planar faces of the parts now on whose plane (facing the same way) SolidWorks' body
    /// after `f` has more faces than the parts have now: the faces a split line split.
    fn planar_faces_split_after(&mut self, f: &sw::Feature) -> Vec<FaceRef> {
        let Some((_, after)) = self.mark_after(f).and_then(|m| self.saved_at(m)) else {
            return Vec::new();
        };
        let planes = |parts: &[Part]| -> Vec<(Vec3, f64)> {
            parts
                .iter()
                .flat_map(|p| p.solid.faces.iter())
                .filter_map(|fc| {
                    let pf = fc.plane.as_ref()?;
                    let n = pf.normal();
                    Some((n, dot(pf.origin, n)))
                })
                .collect()
        };
        let (now, later) = (planes(&self.parts), planes(&after));
        let count = |v: &[(Vec3, f64)], n: Vec3, d: f64| {
            v.iter()
                .filter(|(m, e)| dot(*m, n) > 1.0 - 1e-9 && (e - d).abs() < 1e-4)
                .count()
        };
        let mut out = Vec::new();
        for part in &self.parts {
            for fc in &part.solid.faces {
                let Some(pf) = &fc.plane else { continue };
                let n = pf.normal();
                let d = dot(pf.origin, n);
                if count(&later, n, d) > count(&now, n, d) {
                    out.push(FaceRef {
                        part: part.id,
                        face: fc.name,
                        seed: fc.center.unwrap_or(pf.origin),
                    });
                }
            }
        }
        out
    }

    /// The planar faces of the parts now that SolidWorks' body after `f` has less than half of
    /// on their plane, facing the same way (a shell's open faces: a rim is left on the plane).
    fn planar_faces_gone_after(&mut self, f: &sw::Feature) -> Vec<FaceRef> {
        let Some((_, after)) = self.mark_after(f).and_then(|m| self.saved_at(m)) else {
            return Vec::new();
        };
        let planes: Vec<(Vec3, f64, f64)> = after
            .iter()
            .flat_map(|p| p.solid.faces.iter())
            .filter_map(|fc| {
                let pf = fc.plane.as_ref()?;
                let n = pf.normal();
                Some((n, dot(pf.origin, n), fc.area.unwrap_or(0.0)))
            })
            .collect();
        let mut out = Vec::new();
        for part in &self.parts {
            let sol = &part.solid;
            for fc in &sol.faces {
                let Some(pf) = &fc.plane else { continue };
                let n = pf.normal();
                let d = dot(pf.origin, n);
                let left: f64 = planes
                    .iter()
                    .filter(|(m, e, _)| dot(*m, n) > 1.0 - 1e-9 && (e - d).abs() < 1e-4)
                    .map(|(_, _, a)| a)
                    .sum();
                let Some(area) = fc.area else { continue };
                if left >= 0.5 * area {
                    continue;
                }
                let seed = fc.center.unwrap_or_else(|| {
                    let i = 3 * fc.first_triangle;
                    let t = [0, 1, 2].map(|k| sol.positions[sol.indices[i + k] as usize]);
                    scale3(add(add(t[0], t[1]), t[2]), 1.0 / 3.0)
                });
                out.push(FaceRef {
                    part: part.id,
                    face: fc.name,
                    seed,
                });
            }
        }
        out
    }

    /// A draft. Its faces and neutral plane aren't read: the faces are the planar ones
    /// SolidWorks' body after it has left (tilted off their planes), the neutral plane one of
    /// the planar faces square to them all, each way, kept where it builds that body.
    fn draft(
        &mut self,
        f: &sw::Feature,
        x: &sw::Draft,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::draft::{DraftFeature, DraftType};
        use cadrs_core::pattern::MirrorPlane;
        let angle = x
            .angle
            .as_ref()
            .ok_or("its angle is not read")?
            .value
            .to_degrees();
        let mut faces = self.planar_faces_gone_after(f);
        // Cylinders it turned into cones: those SolidWorks' body after it no longer has.
        let cylinders = self.cylinders_gone_after(f);
        let axes: Vec<Vec3> = cylinders.iter().map(|(_, a)| *a).collect();
        faces.extend(cylinders.into_iter().map(|(r, _)| r));
        if faces.is_empty() {
            return Err("the faces it drafts were not found".into());
        }
        let normal_of = |r: &FaceRef, parts: &[Part]| -> Option<Vec3> {
            let p = parts.iter().find(|p| p.id == r.part)?;
            let fc = p.solid.faces.iter().find(|fc| fc.name == r.face)?;
            fc.plane.as_ref().map(|pf| pf.normal())
        };
        let drafted: Vec<Vec3> = faces
            .iter()
            .filter_map(|r| normal_of(r, &self.parts))
            .collect();
        let mut neutral: Vec<FaceRef> = Vec::new();
        let mut planes: Vec<(Vec3, f64)> = Vec::new();
        for part in &self.parts {
            let sol = &part.solid;
            for fc in &sol.faces {
                let Some(pf) = &fc.plane else { continue };
                let n = pf.normal();
                if faces.iter().any(|r| r.part == part.id && r.face == fc.name)
                    || !drafted.iter().all(|d| dot(*d, n).abs() < 1e-6)
                    || !axes.iter().all(|a| norm3(cross(*a, n)) < 1e-6)
                {
                    continue;
                }
                let d = dot(pf.origin, n);
                if planes
                    .iter()
                    .any(|(m, e)| dot(*m, n).abs() > 1.0 - 1e-9 && (e.abs() - d.abs()).abs() < 1e-6)
                {
                    continue;
                }
                planes.push((n, d));
                let seed = fc.center.unwrap_or(pf.origin);
                neutral.push(FaceRef {
                    part: part.id,
                    face: fc.name,
                    seed,
                });
            }
        }
        if neutral.is_empty() {
            return Err("its neutral plane was not found".into());
        }
        neutral.truncate(8);
        let make = |n: &FaceRef, flip: bool| {
            FeatureKind::Draft(DraftFeature {
                draft_type: DraftType::NeutralPlane,
                neutral: Some(MirrorPlane::Face(*n)),
                faces: faces.clone(),
                angle,
                angle_expr: format!("{} deg", fmt_num(angle)),
                flip,
                ..DraftFeature::default()
            })
        };
        let mut kinds = Vec::new();
        for n in &neutral {
            kinds.push(make(n, false));
            kinds.push(make(n, true));
        }
        let id = self.add(f, "Draft", kinds[0].clone(), fr)?;
        self.pick(f, id, &kinds, fr);
        fr.notes.push(format!(
            "its {} faces and neutral plane found from SolidWorks' body after it",
            faces.len()
        ));
        Ok(())
    }

    /// The cylindrical faces of the parts now that SolidWorks' body after `f` has no cylinder
    /// of the same radius about the same axis for, with their axes.
    fn cylinders_gone_after(&mut self, f: &sw::Feature) -> Vec<(FaceRef, Vec3)> {
        use cadrs_kernel::SurfaceKind as K;
        let Some((_, after)) = self.mark_after(f).and_then(|m| self.saved_at(m)) else {
            return Vec::new();
        };
        let kept: Vec<(Vec3, Vec3, f64)> = after
            .iter()
            .flat_map(|p| p.solid.faces.iter())
            .filter(|fc| fc.kind == Some(K::Cylinder))
            .filter_map(|fc| Some((fc.axis?.0, fc.axis?.1, fc.radius?)))
            .collect();
        let mut out = Vec::new();
        for part in &self.parts {
            for fc in &part.solid.faces {
                if fc.kind != Some(K::Cylinder) {
                    continue;
                }
                let (Some((o, d)), Some(r)) = (fc.axis, fc.radius) else {
                    continue;
                };
                let same = kept.iter().any(|(p, e, s)| {
                    (s - r).abs() < 1e-6 && norm3(cross(*e, d)) < 1e-6 && {
                        let w = sub(*p, o);
                        norm3(sub(w, scale3(d, dot(w, d)))) < 1e-4
                    }
                });
                if !same {
                    let seed = fc.center.unwrap_or(o);
                    out.push((
                        FaceRef {
                            part: part.id,
                            face: fc.name,
                            seed,
                        },
                        d,
                    ));
                }
            }
        }
        out
    }

    /// The planar face of the parts now through `p`, square to `n` (`p` inside it).
    fn planar_face_at(&self, p: Vec3, n: Vec3) -> Option<FaceRef> {
        for part in &self.parts {
            let sol = &part.solid;
            for fc in &sol.faces {
                let Some(pf) = &fc.plane else { continue };
                if norm3(cross(pf.normal(), n)) > 1e-6 || dot(sub(p, pf.origin), n).abs() > 1e-6 {
                    continue;
                }
                let tris = &sol.indices
                    [3 * fc.first_triangle..3 * (fc.first_triangle + fc.triangle_count)];
                let inside = tris.as_chunks::<3>().0.iter().any(|t| {
                    let [a, b, c] = [0, 1, 2].map(|k| sol.positions[t[k] as usize]);
                    point_triangle_distance(p, &[a, b, c]) < 1e-6
                });
                if inside {
                    return Some(FaceRef {
                        part: part.id,
                        face: fc.name,
                        seed: p,
                    });
                }
            }
        }
        None
    }

    /// SolidWorks' Sheet-Metal on a flat plate (Insert Bends): a cadrs sheet metal Thicken of
    /// the plate's sketch face (its thickness, bend radius and K-factor), the solid plate
    /// deleted; the way the material goes is the one that keeps the plate where it is.
    fn sheet_metal(
        &mut self,
        f: &sw::Feature,
        x: &sw::SheetMetal,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::sheetmetal::{SheetMetalModelFeature, SheetMetalOp};
        let t = x
            .thickness
            .as_ref()
            .ok_or("its thickness is not read")?
            .value
            * 1000.0;
        let r = x.radius.as_ref().map_or(t, |d| d.value * 1000.0);
        let k = x.k_factor.unwrap_or(0.5);
        let (plane, frame) = self
            .sketch_order
            .first()
            .and_then(|id| self.sketches.get(id))
            .and_then(|m| Some((m.plane?, m.sw_frame?)))
            .ok_or("the plate's sketch was not replayed")?;
        let before = Shape::of(&self.parts).ok_or("there is no plate")?;
        let plate: Vec<cadrs_core::PartId> = self.parts.iter().map(|p| p.id).collect();
        let pf = plane.frame();
        // A point of the plate's face on the sketch plane: its centre.
        let mid = {
            let b = before.bbox;
            let c = [
                (b[0] + b[3]) / 2.0,
                (b[1] + b[4]) / 2.0,
                (b[2] + b[5]) / 2.0,
            ];
            let n = pf.normal();
            sub(c, scale3(n, dot(sub(c, pf.origin), n)))
        };
        // (The centre can fall in a hole: else the largest face on the sketch plane.)
        let face = self
            .planar_face_at(mid, pf.normal())
            .or_else(|| {
                let n = pf.normal();
                self.parts
                    .iter()
                    .flat_map(|p| {
                        p.solid.faces.iter().filter_map(move |fc| {
                            let fp = fc.plane.as_ref()?;
                            (norm3(cross(fp.normal(), n)) < 1e-6
                                && dot(sub(fp.origin, pf.origin), n).abs() < 1e-6)
                                .then(|| {
                                    (
                                        fc.area.unwrap_or(0.0),
                                        FaceRef {
                                            part: p.id,
                                            face: fc.name,
                                            seed: fc.center.unwrap_or(fp.origin),
                                        },
                                    )
                                })
                        })
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, r)| r)
            })
            .ok_or("the plate's face on its sketch plane was not found")?;
        let make = |flip: bool| {
            let mut m = SheetMetalModelFeature {
                operation: SheetMetalOp::Thicken,
                faces: vec![face],
                flip_thickness: flip,
                ..SheetMetalModelFeature::default()
            };
            m.params.thickness = t;
            m.params.bend_radius = r;
            m.params.k_factor = k;
            FeatureKind::SheetMetalModel(m)
        };
        let id = self.add(f, "Sheet metal", make(false), fr)?;
        let del = FeatureId::new();
        self.s
            .run(&AddFeature {
                element: self.el,
                feature: del,
                base_name: "Delete part".into(),
                kind: FeatureKind::DeletePart(cadrs_core::document::DeletePartFeature {
                    parts: plate,
                }),
            })
            .map_err(|e| e.to_string())?;
        self.rebuild(del, fr);
        let same = |r: &Self| Shape::of(&r.parts).is_some_and(|s| s.same_but_faces(&before));
        if !same(self) {
            self.set_kind(id, make(true), fr);
            self.rebuild(del, fr);
            if !same(self) {
                fr.notes
                    .push("the sheet doesn't take the plate's place either way".into());
            }
        }
        self.sheet = Some((plane, frame));
        Ok(())
    }

    /// SolidWorks' Process-Bends: the flat sketch's bend lines (drawn on the plate's sketch
    /// plane: the flat sketch stores none, its coordinates are the plate sketch's) as cadrs
    /// Bends at their angles. Which way each bends and which side stays isn't read: the four
    /// choices, the same for every bend, are tried against the part as saved.
    fn process_bends(
        &mut self,
        f: &sw::Feature,
        x: &sw::ProcessBends,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        use cadrs_core::sheetmetal::CurveRef;
        use cadrs_core::sheetmetal_tools::{BendFeature, LineRef, SheetMetalTool};
        let (plane, frame) = self.sheet.ok_or("its sheet metal was not replayed")?;
        let sid = x.sketch.ok_or("its flat sketch is not read")?;
        let sk = match self
            .tree
            .features
            .iter()
            .find(|t| t.id == sid)
            .map(|t| &t.kind)
        {
            Some(SwKind::Sketch(sk)) => sk.clone(),
            _ => return Err("its flat sketch is not read".into()),
        };
        let lines: Vec<(Vec2, Vec2)> = sk
            .lines
            .iter()
            .filter(|l| !l.construction)
            .filter_map(|l| {
                let (a, b) = (sk.points.get(l.start)?, sk.points.get(l.end)?);
                Some(((a.x, a.y), (b.x, b.y)))
            })
            .map(|((ax, ay), (bx, by))| {
                let pf = plane.frame();
                let to2 = |x: f64, y: f64| {
                    let w = sub(frame.world(x, y), pf.origin);
                    Vec2::new(dot(w, pf.u), dot(w, pf.v))
                };
                (to2(ax, ay), to2(bx, by))
            })
            .collect();
        if lines.len() < x.bends.len() || x.bends.is_empty() {
            return Err("its bend lines were not found".into());
        }
        let sketch = FeatureId::new();
        self.s
            .run(&AddSketch {
                element: self.el,
                feature: sketch,
                plane: Some(plane),
            })
            .map_err(|e| e.to_string())?;
        self.rename(sketch, "Bend lines");
        self.drawn.insert(sid);
        let mut curves = Vec::new();
        for (a, b) in &lines[..x.bends.len()] {
            let c = self
                .add_curve(
                    sketch,
                    SketchOp::AddPolyline {
                        points: vec![*a, *b],
                        closed: false,
                        construction: false,
                        label: "Add line",
                    },
                )?
                .ok_or("a bend line could not be drawn")?;
            curves.push((c, *a, *b));
        }
        let pf = plane.frame();
        let n = pf.normal();
        let world = |p: Vec2| add(pf.origin, add(scale3(pf.u, p.x), scale3(pf.v, p.y)));
        let mut ids = Vec::new();
        let make = |c: CurveId, face: Option<FaceRef>, deg: f64, hold: bool, opp: bool| {
            FeatureKind::SheetMetalTool(SheetMetalTool::Bend(BendFeature {
                line: Some(LineRef::Sketch(CurveRef { sketch, curve: c })),
                face,
                angle: deg,
                angle_expr: format!("{} deg", fmt_num(deg)),
                hold_opposite: hold,
                opposite: opp,
                ..BendFeature::default()
            }))
        };
        // Each bend holds the side its line has the plate's middle on (the bends sit about the
        // main plate): which flag value that is, is one of the global choices below.
        let centre = {
            let pts: Vec<Vec2> = curves.iter().flat_map(|(_, a, b)| [*a, *b]).collect();
            let k = pts.len().max(1) as f64;
            Vec2::new(
                pts.iter().map(|p| p.x).sum::<f64>() / k,
                pts.iter().map(|p| p.y).sum::<f64>() / k,
            )
        };
        let side: Vec<bool> = curves
            .iter()
            .map(|(_, a, b)| {
                let (d, w) = ((b.x - a.x, b.y - a.y), (centre.x - a.x, centre.y - a.y));
                d.0 * w.1 - d.1 * w.0 > 0.0
            })
            .collect();
        let mut specs = Vec::new();
        for (i, b) in x.bends.iter().enumerate() {
            let deg = b.angle.as_ref().map_or(90.0, |d| d.value.to_degrees());
            let (c, p, q) = curves[i];
            let m = world(Vec2::new((p.x + q.x) / 2.0, (p.y + q.y) / 2.0));
            let face = self.planar_face_at(m, n);
            let mut g = f.clone();
            g.name = b.name.clone();
            let id = self.add(&g, "Bend", make(c, face, deg, false, false), fr)?;
            ids.push(id);
            specs.push((c, face, deg));
        }
        self.features.insert(f.id, *ids.last().unwrap());
        // The four choices against the part as saved.
        let want = self.exact;
        let mut best: Option<(f64, bool, bool)> = None;
        for (hold, opp) in [(false, false), (true, false), (false, true), (true, true)] {
            for (k, &id) in ids.iter().enumerate() {
                let (c, face, deg) = specs[k];
                self.set_kind(id, make(c, face, deg, hold != side[k], opp), fr);
            }
            let dv = match (Shape::of(&self.parts), want) {
                (Some(g), Some(w)) if (0..6).all(|j| (g.bbox[j] - w.bbox[j]).abs() < 0.05) => {
                    (g.volume - w.volume).abs() / w.volume.abs().max(1e-9)
                }
                _ => f64::INFINITY,
            };
            if best.is_none_or(|(b, _, _)| dv < b) {
                best = Some((dv, hold, opp));
            }
        }
        if let Some((dv, hold, opp)) = best {
            for (k, &id) in ids.iter().enumerate() {
                let (c, face, deg) = specs[k];
                self.set_kind(id, make(c, face, deg, hold != side[k], opp), fr);
            }
            if !dv.is_finite() {
                fr.notes
                    .push("no choice of bend sides puts the part in SolidWorks' box".into());
            }
        }
        fr.notes.push(format!(
            "{} bends; their sides chosen against the part as saved",
            ids.len()
        ));
        Ok(())
    }

    fn shell(
        &mut self,
        f: &sw::Feature,
        x: &sw::Shell,
        fr: &mut FeatureReport,
    ) -> Result<(), String> {
        let mut faces = Vec::new();
        for t in &x.faces {
            match self.face(t) {
                Some(fc) => faces.push(fc),
                None => fr.notes.push("a removed face was not found".into()),
            }
        }
        // (its thickness not read: the one that builds SolidWorks' body after it, below)
        let read_t = x.thickness.as_ref().map(|d| d.value * 1000.0);
        if read_t.is_none() && self.mark_after(f).is_none() {
            return Err("its thickness is not read".into());
        }
        let t = read_t.unwrap_or(1.0);
        // Its open faces not read: the planar faces of the part that SolidWorks' body after it
        // has nothing on (no face on that plane, facing the same way).
        let mut hollow = x.faces.is_empty();
        if faces.is_empty() {
            let gone = self.planar_faces_gone_after(f);
            if !gone.is_empty() {
                fr.notes.push(format!(
                    "its {} open faces found from SolidWorks' body after it",
                    gone.len()
                ));
                faces = gone;
                hollow = false;
            }
        }
        let parts: Vec<_> = self.parts.iter().map(|p| p.id).collect();
        let make = |t: f64| {
            FeatureKind::Shell(ShellFeature {
                faces: faces.clone(),
                hollow,
                parts: parts.clone(),
                thickness: t,
                thickness_expr: format!("{} mm", fmt_num(t)),
                ..ShellFeature::default()
            })
        };
        let id = self.add(f, "Shell", make(t), fr)?;
        if read_t.is_none() {
            // The body grows with the wall: the thickness whose volume is SolidWorks' body's
            // after it, by bisection (within half the part's smallest extent), then rounded to
            // 0.01 mm.
            let want = self
                .mark_after(f)
                .and_then(|m| self.saved_at(m))
                .map(|(s, _)| s);
            let Some(want) = want else {
                return Err("its thickness is not read".into());
            };
            let max = self
                .exact
                .map(|x| {
                    (0..3)
                        .map(|k| x.bbox[k + 3] - x.bbox[k])
                        .fold(f64::INFINITY, f64::min)
                        / 2.0
                })
                .unwrap_or(10.0)
                .max(0.1);
            let vol = |r: &mut Self, t: f64, fr: &mut FeatureReport| -> Option<f64> {
                r.set_kind(id, make(t), fr);
                if r.s.error(r.el, id).is_some() {
                    return None;
                }
                Shape::of(&r.parts).map(|s| s.volume)
            };
            let (mut lo, mut hi) = (0.001_f64, max);
            for _ in 0..30 {
                let mid = (lo + hi) / 2.0;
                match vol(self, mid, fr) {
                    Some(v) if v < want.volume => lo = mid,
                    Some(_) => hi = mid,
                    None => hi = mid,
                }
            }
            let t = ((lo + hi) / 2.0 * 100.0).round() / 100.0;
            self.set_kind(id, make(t), fr);
            fr.notes.retain(|n| !n.starts_with("rebuild error"));
            if self.fit_after(f).is_some_and(|k| k > 0) {
                fr.notes.push(format!(
                    "its thickness, {} mm, found from SolidWorks' body after it",
                    fmt_num(t)
                ));
            } else {
                return Err(
                    "its thickness is not read (none tried builds SolidWorks' body after it)"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

/// A sketch curve's id as face names carry it.
fn curve_key(c: CurveId) -> u64 {
    use slotmap::Key;
    c.data().as_ffi()
}

/// The default plane a frame lies on (through the origin, its normal along the plane's).
fn default_plane(f: &Frame) -> Option<PlaneRef> {
    PlaneRef::ALL.into_iter().find(|p| {
        let n = p.frame().normal();
        dot(n, f.normal).abs() > 1.0 - 1e-9 && dot(f.origin, n).abs() < 1e-6
    })
}

/// A plane on face `fi` of `part`, as cadrs's sketch on face takes it.
fn plane_on(
    features: &[cadrs_core::document::Feature],
    part: &Part,
    fi: usize,
) -> Option<PlaneRef> {
    let face = &part.solid.faces[fi];
    let frame: PlaneFrame = face.plane?;
    let maker = FeatureId(face.name.op);
    let feature = if features
        .iter()
        .any(|f| f.id == maker && f.is_part_feature())
    {
        maker
    } else {
        part.id.feature
    };
    Some(PlaneRef::Face(cadrs_sketch::FacePlane {
        feature: feature.0,
        face: face.name,
        origin: frame.origin,
        u: frame.u,
        v: frame.v,
        seed: part.solid.face_point(fi),
        upright: false,
        back: false,
    }))
}

/// How far any point of `b` is from where it is in `a`.
fn drift(a: &Sketch, b: &Sketch) -> f64 {
    a.points
        .iter()
        .map(|(id, p)| {
            b.points
                .get(id)
                .map_or(f64::INFINITY, |q| p.pos.distance(q.pos))
        })
        .fold(0.0, f64::max)
}

/// The cadrs dimension a SolidWorks sketch dimension is, by what it measures and its value
/// (metres or radians).
fn dimension_of(
    g: &Sketch,
    d: &sw::SkDimension,
    value: f64,
    curve: &dyn Fn(&SkEntity) -> Option<CurveId>,
    point: &dyn Fn(&SkEntity) -> Option<Vec2>,
) -> Option<Dimension> {
    let near = |q: Vec2| {
        g.points
            .iter()
            .find(|(_, p)| p.pos.distance(q) < 1e-6)
            .map(|(id, _)| id)
    };
    let mm = value * 1000.0;
    let curves: Vec<CurveId> = d.entities.iter().filter_map(curve).collect();
    let points: Vec<Vec2> = d.entities.iter().filter_map(point).collect();
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6 * b.abs().max(1.0);
    let kind = match (curves.as_slice(), points.as_slice()) {
        ([c], []) => {
            let r = match g.curves.get(*c)?.kind {
                cadrs_sketch::CurveKind::Circle { radius, .. } => radius,
                cadrs_sketch::CurveKind::Arc { center, start, .. } => {
                    g.points.get(center)?.pos.distance(g.points.get(start)?.pos)
                }
                _ => return None,
            };
            if close(mm, 2.0 * r) {
                DimensionKind::Diameter { curve: *c }
            } else if close(mm, r) {
                DimensionKind::Radius { curve: *c }
            } else {
                return None;
            }
        }
        ([], [a, b]) => {
            let (pa, pb) = (near(*a)?, near(*b)?);
            if close(mm, a.distance(*b)) {
                DimensionKind::Aligned { a: pa, b: pb }
            } else if close(mm, (a.x - b.x).abs()) {
                DimensionKind::Horizontal { a: pa, b: pb }
            } else if close(mm, (a.y - b.y).abs()) {
                DimensionKind::Vertical { a: pa, b: pb }
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let value = cadrs_sketch::dimension::measure(g, kind)?;
    Some(Dimension::new(kind, value, 0.0))
}

/// A number as a field shows it: up to six decimals, no trailing zeros.
fn fmt_num(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The distance from `p` to the triangle `t`.
fn point_triangle_distance(p: Vec3, t: &[Vec3; 3]) -> f64 {
    let [a, b, c] = *t;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let closest = |q: Vec3| norm3(sub(p, q));
    if d1 <= 0.0 && d2 <= 0.0 {
        return closest(a);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return closest(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return closest(add(a, scale3(ab, v)));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return closest(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return closest(add(a, scale3(ac, w)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return closest(add(b, scale3(sub(c, b), w)));
    }
    let denom = 1.0 / (va + vb + vc);
    let (v, w) = (vb * denom, vc * denom);
    closest(add(a, add(scale3(ab, v), scale3(ac, w))))
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale3(a: Vec3, k: f64) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn norm3(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// Whether an archive class builds no geometry: history and folder items, the origin, face and
/// edge references, a body chooser, sketch entities and dimensions (`sg…`), the reader's own
/// node objects (`@…`).
fn builds_nothing(class: &str) -> bool {
    class.starts_with('@')
        || class.starts_with("sg")
        || class.contains("Folder")
        || matches!(
            class,
            "moHistoryFeatItemData_c"
                | "moOriginProfileFeature_c"
                | "moEdgeRef_c"
                | "moFaceRef_c"
                | "moVertexRef_c"
                | "moPerBodyChooserData_c"
                | "moCompFeature_c"
                | "moNotesAreaFtrFolder_c"
                | "moLightFolder_c"
                | "moDetailCabinet_c"
                | "moSensorFolder_c"
                | "moCompVertex_c"
                | "moCosmeticThread_c"
        )
}

/// The "mark" of the part as saved (after every feature).
const FINAL: u32 = u32::MAX;

/// A length in mm as the hole size shows it.
fn fmt_mm(v: f64) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Whether `p` lies in triangle `t` (in its plane, within 1e-4 mm).
pub(crate) fn point_in_triangle(p: Vec3, t: &[Vec3; 3]) -> bool {
    let [a, b, c] = *t;
    let n = cross(sub(b, a), sub(c, a));
    let nn = dot(n, n);
    if nn < 1e-18 {
        return false;
    }
    let w = sub(p, a);
    if dot(w, n).abs() / nn.sqrt() > 1e-4 {
        return false;
    }
    let side = |u: Vec3, v: Vec3| dot(cross(sub(v, u), sub(p, u)), n) >= -1e-9 * nn;
    side(a, b) && side(b, c) && side(c, a)
}
