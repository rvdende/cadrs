//! A SolidWorks part's feature tree as typed features, read from the archive ([`crate::archive`]).
//!
//! **Units are the file's: metres and radians.** Points, lengths and dimension values are in
//! metres (multiply by 1000 for millimetres), angles in radians.
//!
//! Coordinates:
//! - A plane's or sketch's `rotation` is row-major with the **columns** the sketch's x axis,
//!   y axis and normal in model space (Top Plane: x → +X, y → −Z, normal +Y). `None` is the
//!   identity (Front Plane). Model space is SolidWorks', +Y up.
//! - Sketch entities refer to points by their index in [`Sketch::points`]; relations, regions
//!   and the revolve axis refer to entities by [`SkEntity`], an index into the list of its kind.
//!   Arcs run counter-clockwise (about the sketch normal) from `start` to `end`; a full circle
//!   has `start == end`.
//!
//! Faces and edges are named, not stored ([`TopoName`]): by the feature that made each face and
//! how (the side face swept from sketch entity N, the start or end cap, a fillet face …),
//! with the faces around it to tell it apart. A replay resolves them against its own faces.
//!
//! Some fields were fitted on the controlled models of *SLDPRT format research* only (noted
//! "fitted"); their raw bytes are kept beside them.

use crate::archive::{Archive, Obj, Val};

/// A configuration's feature tree.
#[derive(Debug, Clone)]
pub struct FeatureTree {
    /// The features in tree order (top level; folders included).
    pub features: Vec<Feature>,
    /// Saved by SolidWorks 2011–2014 (else 2015 and later).
    pub legacy: bool,
    /// Where the archive read stopped short (the features read so far are listed).
    pub error: Option<String>,
    /// Features the reader stepped over (also marked in [`Feature::skipped`]).
    pub skipped: usize,
}

/// One feature of the tree.
#[derive(Debug, Clone)]
pub struct Feature {
    /// Its id (the KeyWords id, and what face names refer to).
    pub id: u32,
    pub name: String,
    /// The archive class (`moExtrusion_c`, …).
    pub class: String,
    /// The node's flags (not decoded; suppression is likely among them).
    pub flags: u32,
    /// The features it absorbed (an extrude's sketch), by id.
    pub children: Vec<u32>,
    pub kind: FeatureKind,
    /// Why the reader stepped over it, when it did: its read stopped (a class or layout not
    /// known yet) and the tree was read on after it. Its `kind` is then [`FeatureKind::Unknown`].
    pub skipped: Option<String>,
    /// Suppressed in this configuration: the u32 at offset 4 of the 12 bytes after the node's
    /// children is 1 (found on the VEX parts whose "30" configuration suppresses the length
    /// cut, the other configurations having it at 0).
    pub suppressed: bool,
    /// The partition mark (Parasolid PMARK id) set after this feature: the u32 at +0 of the
    /// feature data (`moPMarkRecord_c`) it holds, when it holds one (cadmpeg, sldprt.md §3.4).
    /// The partition's deltas lead back from the current mark through these marks.
    pub mark: Option<u32>,
}

/// What a feature is.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)] // kept unboxed: the importer matches on it
pub enum FeatureKind {
    /// Folders, lights, notes and the like: nothing to build.
    Folder,
    Material {
        name: String,
    },
    Plane(Plane),
    Origin,
    Sketch(Sketch),
    Extrude(Extrude),
    Revolve(Revolve),
    Fillet(Fillet),
    Chamfer(Chamfer),
    Shell(Shell),
    Loft(Loft),
    SplitLine(SplitLine),
    CircularPattern(CircularPattern),
    Mirror(Mirror),
    LinearPattern(LinearPattern),
    /// A body imported from another file (`Imported1`): its geometry is in the partition
    /// (`Config-N-FeatureBodies/LocalBodies`), not in the tree.
    ImportedBody,
    /// A reference axis (`moRefAxis_c`).
    RefAxis(RefAxis),
    /// A hole wizard hole (`moHoleWzd_c`), sized from its profile sketch's dimensions.
    Hole(Hole),
    /// Body-Delete/Keep (`moDeleteBody_c`).
    DeleteBody(DeleteBody),
    /// A body scaled (`moScale_c`).
    Scale(Scale),
    /// Faces moved (`moMoveFace_c`, Move Face).
    MoveFace(MoveFace),
    /// A 3D sketch (`mo3DProfileFeature_c`).
    Sketch3D(Sketch3D),
    /// A draft (`moDraft_c`).
    Draft(Draft),
    /// An imported surface (`moRefSurface_c`, "Surface-Imported1"): a sheet body, stored like
    /// imported bodies in `Config-N-FeatureBodies/LocalBodies` (in tree order, imported
    /// bodies and surfaces alike). Its own data isn't decoded.
    ImportedSurface,
    /// A body a split saved into a part of its own (`moSplitBody_c`, "Stock-<part>-1"): the
    /// body comes from the other part, its Parasolid transmit kept in the tree.
    SplitBody(SplitBody),
    /// A dome on faces (`moDome_c`): its height, the faces domed.
    Dome(Dome),
    /// A body made sheet metal (`moSheetMetal_c`, Sheet-Metal1 of Insert Bends on a solid of
    /// even thickness): its thickness, default bend radius and K-factor.
    SheetMetal(SheetMetal),
    /// The body's bends flattened (`moFlattenBends_c`, Flatten-Bends1 of Insert Bends), with
    /// its sharp sketch (the next sketch in the tree). On a body with no bends yet (a flat
    /// plate) it changes nothing.
    FlattenBends(SketchedSheet),
    /// Bends sketched on the flattened body (`moProcessBends_c`, Process-Bends1 of Insert
    /// Bends): the flat sketch's lines, one bend (FlatBend<n>) each.
    ProcessBends(ProcessBends),
    /// One bend of a Process-Bends (`moOneBend_c`, FlatBend<n>): built by that feature, listed
    /// in its `bends`.
    Bend(Bend),
    /// A sweep (`moSweep_c`, `moSweepCut_c`): its path and profile as far as they read.
    Sweep(Sweep),
    /// A feature whose class the model doesn't type yet.
    Unknown,
}

/// A sweep, boss or cut.
#[derive(Debug, Clone, PartialEq)]
pub struct Sweep {
    pub cut: bool,
    /// The path: the sketch (feature id) its curve reference names.
    pub path: Option<u32>,
    /// The profile sketch (feature id), when it is one.
    pub profile: Option<u32>,
    /// A circular profile's model edge (its circle reference), when it is one.
    pub profile_edge: Option<TopoName>,
    /// A circular profile's diameter, when given.
    pub circle_diameter: Option<Dimension>,
}

/// Sheet metal's parameters (metres).
#[derive(Debug, Clone, PartialEq)]
pub struct SheetMetal {
    /// The sheet's thickness (KeyWords' `Thickness`).
    pub thickness: Option<Dimension>,
    /// The default bend radius (D1, as `R10`).
    pub radius: Option<Dimension>,
    /// The K-factor (D2): where the neutral layer lies, from the inside of a bend, as a
    /// fraction of the thickness.
    pub k_factor: Option<f64>,
}

/// A sheet-metal feature that works with a sketch of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct SketchedSheet {
    /// The sketch's feature id (the sketch follows it in the tree).
    pub sketch: Option<u32>,
}

/// Bends sketched on a flat body.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessBends {
    /// The flat sketch's feature id (the sketch follows it in the tree): its lines that aren't
    /// construction are the bend lines, in the order of `bends`.
    pub sketch: Option<u32>,
    /// The bends, FlatBend1 first (KeyWords' `FlatBend` entries).
    pub bends: Vec<Bend>,
}

/// One bend.
#[derive(Debug, Clone, PartialEq)]
pub struct Bend {
    /// Its KeyWords id and name (FlatBend1 …).
    pub id: u32,
    pub name: String,
    /// The bend angle (D4).
    pub angle: Option<Dimension>,
    /// Which way it bends and which side stays put are not read yet.
    pub direction: Option<bool>,
}

/// A dome.
#[derive(Debug, Clone, PartialEq)]
pub struct Dome {
    /// The height (metres).
    pub height: Option<Dimension>,
    /// The faces domed.
    pub faces: Vec<TopoName>,
}

/// A body from a split in another part.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitBody {
    /// The body, a Parasolid transmit (text or binary, as `cadrs_parasolid` reads them).
    pub body: Option<Vec<u8>>,
    /// The feature in the other part the body is the result of (its id and stamp there).
    pub source: Option<FeatureRef>,
    /// The other part's configuration.
    pub configuration: Option<String>,
}

/// A reference to a feature: its id and creation time (unix seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureRef {
    pub id: u32,
    pub stamp: u32,
}

/// A dimension: its name (`D1`) and value (metres or radians).
#[derive(Debug, Clone, PartialEq)]
pub struct Dimension {
    pub name: String,
    pub value: f64,
}

/// A reference plane.
#[derive(Debug, Clone, PartialEq)]
pub struct Plane {
    pub origin: [f64; 3],
    pub normal: [f64; 3],
    pub rotation: Option<[[f64; 3]; 3]>,
    /// For a plane made from another plane or a face: what, and the offset.
    pub reference: Option<PlaneReference>,
    pub offset: Option<Dimension>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaneReference {
    Plane(FeatureRef),
    Face(TopoName),
}

/// A sketch entity, by its index in the list of its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkEntity {
    Point(usize),
    Line(usize),
    Arc(usize),
    /// A handle of another kind (`sgEntHandle`), by its raw id.
    Other(u32),
}

/// Outside geometry a sketch entity is tied to.
#[derive(Debug, Clone, PartialEq)]
pub enum External {
    /// An entity of another sketch (the Origin's point is `Point1@Origin`).
    SketchEntity {
        feature: FeatureRef,
        entity: Option<SkEntity>,
        name: Option<String>,
    },
    /// A model edge.
    Edge(TopoName),
    Other {
        class: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkPoint {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    /// 0x1e, or 0x1f for the Origin's point.
    pub kind: u16,
    /// Bit 1: the start of a full circle; 1: the Origin's point; 8: a split-line point.
    pub flags: u16,
    pub external: Option<External>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkLine {
    pub id: i32,
    /// The curve's identifier other features name it by (a contour's curves, [`Extrude::contours`]):
    /// the u32 its record opens with (the chain identifier).
    pub curve: u32,
    pub start: usize,
    pub end: usize,
    pub construction: bool,
    pub external: Option<External>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkArc {
    pub id: i32,
    /// The curve's identifier other features name it by (a contour's curves, [`Extrude::contours`]):
    /// the u32 its record opens with (the chain identifier).
    pub curve: u32,
    pub start: usize,
    pub end: usize,
    pub centre: usize,
    pub construction: bool,
    pub external: Option<External>,
}

/// A sketch relation: its type (SolidWorks' `swConstraintType_e`: 4 horizontal, 5 vertical,
/// 9 coincident, 14 equal length, 17 fixed …) and the entities it ties.
#[derive(Debug, Clone, PartialEq)]
pub struct Relation {
    pub kind: u32,
    pub entities: Vec<SkEntity>,
}

/// A sketch dimension (`sgPntPntDist`, `sgCircleDim` …): its value and the entities measured.
#[derive(Debug, Clone, PartialEq)]
pub struct SkDimension {
    pub class: String,
    pub dimension: Option<Dimension>,
    pub entities: Vec<SkEntity>,
}

/// What a sketch lies on.
#[derive(Debug, Clone, PartialEq)]
pub enum SketchPlane {
    Plane(FeatureRef),
    /// A model face; [`Sketch::face_parasolid`] holds it.
    Face,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sketch {
    pub plane: SketchPlane,
    /// The sketch's placement (columns: x, y, normal in model space); `None` = the plane's own.
    pub rotation: Option<[[f64; 3]; 3]>,
    /// For a sketch on a face: its offset along the face normal, as a vector (metres).
    pub offset: Option<[f64; 3]>,
    pub points: Vec<SkPoint>,
    pub lines: Vec<SkLine>,
    pub arcs: Vec<SkArc>,
    pub relations: Vec<Relation>,
    pub dimensions: Vec<SkDimension>,
    /// Closed regions, each by its boundary entities (empty in files from SolidWorks 2011).
    pub regions: Vec<Vec<SkEntity>>,
    /// The centreline a revolve uses, if the sketch names one.
    pub axis: Option<SkEntity>,
    /// For a sketch on a face: the face as a zlib-compressed Parasolid transmit file.
    pub face_parasolid: Option<Vec<u8>>,
    /// The sketch's patterns (circular ones read; fitted on one part).
    pub patterns: Vec<SkPattern>,
    /// For a profile that takes some contours (of its own sketch or another's, a contour
    /// chooser): each its boundary curves, by [`SkLine::curve`] / [`SkArc::curve`]. Empty: all.
    pub contours: Vec<Vec<u32>>,
    /// For a sketch on a face: its hidden plane (SolidWorks model space, metres): a point of the
    /// face's plane and its normal (decoded sketches: the `moFaceRefPlnData_c`'s; scanned ones:
    /// as far as found).
    pub origin: Option<[f64; 3]>,
    pub normal: Option<[f64; 3]>,
    /// Found by record signature after the full decode stopped ([`crate::sketch_scan`]):
    /// points, lines, arcs and circles, and the plane and rotation when found; no relations,
    /// dimensions or regions.
    pub scanned: bool,
}

/// A sketch pattern: copies of sketch entities about a centre (circular) or along directions
/// (linear, not read yet).
#[derive(Debug, Clone, PartialEq)]
pub struct SkPattern {
    pub kind: SkPatternKind,
    /// The entities the record names: for a circular pattern two lines and an arc of the
    /// pattern's construction (seed reference, angle) — their roles aren't settled.
    pub entities: Vec<SkEntity>,
    /// The instance count (the seed included), from its dimension.
    pub count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SkPatternKind {
    Circular {
        /// The centre point.
        centre: Option<SkEntity>,
    },
    Linear,
}

/// An extrude, boss or cut.
#[derive(Debug, Clone, PartialEq)]
pub struct Extrude {
    pub cut: bool,
    /// The sketch extruded (feature id).
    pub sketch: Option<u32>,
    /// Direction 1's end condition (SolidWorks' `swEndConditions_e`: 0 blind, 1 through all,
    /// 2 up to next, 3 up to vertex, 4 up to surface, 5 offset from surface, 6 mid plane, 7 up
    /// to body), the u32 at byte 16 of [`Self::end_raw`]. Seen: 0, 1 and 6 (mid plane: `depth`
    /// is the total depth).
    pub end: u16,
    /// Direction 2's end condition (the u32 at byte 20), when [`Self::both_directions`].
    pub end2: u16,
    /// SolidWorks' "reverse direction" (byte 10 of [`Self::end_raw`]). Seen on blind bosses
    /// and on the controlled through-all cuts (C04 and kin, whose cut goes into the boss on
    /// the sketch normal's side): check the direction against the material.
    pub reversed: bool,
    /// Where the extrude starts when not on its sketch plane: the face (or surface) it starts
    /// from (the "From: Surface/Face/Plane" condition).
    pub from_face: Option<TopoName>,
    /// Whether a second direction is used (fitted on two-direction blind extrudes).
    pub both_directions: bool,
    pub depth: Option<Dimension>,
    pub depth2: Option<Dimension>,
    /// The end condition's raw 24 bytes.
    pub end_raw: Vec<u8>,
    /// The end condition wasn't found (a stepped-over extrude): `end` is 0 and `depth` is
    /// KeyWords' D1, and the end may as well be through all or mid plane (to tell by the body
    /// after the feature, [`Feature::mark`]).
    pub end_unknown: bool,
    /// The contours it extrudes, where it picks some of its sketch's (a contour chooser in its
    /// bytes): each its boundary curves, by the identifier the sketch's lines and arcs carry as
    /// [`SkLine::curve`] / [`SkArc::curve`]. Empty: the whole sketch, or not read.
    pub contours: Vec<Vec<u32>>,
    /// The bodies a cut acts on, each named by one of its faces.
    pub scope: Vec<TopoName>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Revolve {
    pub cut: bool,
    pub sketch: Option<u32>,
    /// The axis: a line of a sketch (feature, entity), or a model edge.
    pub axis: Option<External>,
    pub angle: Option<Dimension>,
    pub angle2: Option<Dimension>,
    pub end_raw: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fillet {
    pub radius: f64,
    pub dimension: Option<Dimension>,
    pub edges: Vec<TopoName>,
    /// A variable-radius fillet (`VarFillet_c`): `radius` is its smallest radius above zero,
    /// and `radii` every radius it gives (KeyWords).
    pub variable: bool,
    pub radii: Vec<Dimension>,
}

/// A body deleted or kept (`moDeleteBody_c`, Body-Delete/Keep). Which bodies isn't read: the
/// body after it ([`Feature::mark`]) tells.
#[derive(Debug, Clone, PartialEq)]
pub struct DeleteBody {
    pub bodies: Vec<TopoName>,
}

/// A body scaled (`moScale_c`): the three factors as stored. The first is the factor of a
/// uniform scale; the other two were 1 in every part seen, so whether the scale is uniform (or
/// those are Y and Z of a non-uniform one) isn't read, nor what it scales about (centroid,
/// origin, a coordinate system): the body after it ([`Feature::mark`]) tells.
#[derive(Debug, Clone, PartialEq)]
pub struct Scale {
    pub factors: [f64; 3],
}

/// A 3D sketch, found by record signature: its points (model space, metres) and the lines and
/// arcs between them (indices into `points`; an arc's centre too). Its relations aren't read.
#[derive(Debug, Clone, PartialEq)]
pub struct Sketch3D {
    pub points: Vec<(u32, [f64; 3])>,
    pub lines: Vec<SkLine>,
    pub arcs: Vec<SkArc>,
}

/// Faces moved (Move Face): its value (KeyWords' D1), a distance (metres), or an angle (radians)
/// when it rotates. Which faces, and whether it offsets, translates or rotates them, aren't read:
/// the body after it ([`Feature::mark`]) tells.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveFace {
    pub faces: Vec<TopoName>,
    pub distance: Option<Dimension>,
    pub angle: Option<Dimension>,
}

/// A draft (`moDraft_c`): its angle (KeyWords). The faces and the neutral plane aren't read:
/// the body after it tells.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub angle: Option<Dimension>,
    pub faces: Vec<TopoName>,
    pub neutral: Option<PlaneReference>,
}

/// A hole wizard hole, typed from its profile sketch's dimensions (KeyWords: diameters, lengths
/// and angles, by their display). Where the holes are (the position sketch's points, on a face)
/// and whether they go through aren't read: the body after the feature ([`Feature::mark`]) has
/// them.
#[derive(Debug, Clone, PartialEq)]
pub struct Hole {
    pub kind: HoleKind,
    pub diameter: Option<Dimension>,
    /// The hole's depth as displayed (a through hole shows one too).
    pub depth: Option<Dimension>,
    /// A counterbore's or countersink's diameter.
    pub head_diameter: Option<Dimension>,
    /// A counterbore's depth.
    pub head_depth: Option<Dimension>,
    /// A countersink's angle (radians).
    pub head_angle: Option<Dimension>,
    /// The profile sketch (feature id) and all its dimensions, as given.
    pub profile_sketch: Option<u32>,
    pub dimensions: Vec<Dimension>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoleKind {
    Simple,
    Counterbore,
    Countersink,
    /// Threaded (tap drill and thread diameters): `diameter` is the smaller.
    Tapped,
    /// Some other combination of dimensions.
    Other,
}

/// A reference axis: the segment SolidWorks shows (model space, metres) and its direction.
#[derive(Debug, Clone, PartialEq)]
pub struct RefAxis {
    pub start: [f64; 3],
    pub end: [f64; 3],
    /// Unit, from `start` to `end`.
    pub direction: [f64; 3],
    /// How it was made: its data's class (`moPlanePtAxisData_c`: through a point, normal to a
    /// plane; …), when defined in its bytes.
    pub how: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chamfer {
    /// The distance and the second value (an angle for angle–distance chamfers).
    pub distance: Option<Dimension>,
    pub second: Option<Dimension>,
    pub edges: Vec<TopoName>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    pub thickness: Option<Dimension>,
    /// The faces removed.
    pub faces: Vec<TopoName>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loft {
    /// The profiles, by sketch feature.
    pub profiles: Vec<FeatureRef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SplitLine {
    /// The sketch projected (an absorbed child).
    pub sketch: Option<u32>,
    /// The faces split.
    pub faces: Vec<TopoName>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CircularPattern {
    /// The features patterned.
    pub features: Vec<u32>,
    pub axis: Option<External>,
    pub dimensions: Vec<Dimension>,
    /// The instance count (seed included): the pattern's integer dimension.
    pub count: Option<u32>,
    /// The angle (radians): the total angle with equal spacing (360° = 2π), else between
    /// instances. Whether spacing is equal isn't decoded: an angle of 2π reads as equal.
    pub angle: Option<f64>,
    /// `features` weren't read but taken as the last body-changing features before the
    /// pattern, as many as its list holds (a pattern stepped over; check against the body
    /// after it).
    pub features_guessed: bool,
}

/// A mirror of features, faces or bodies about a plane or planar face.
#[derive(Debug, Clone, PartialEq)]
pub struct Mirror {
    /// The features mirrored, by id.
    pub features: Vec<u32>,
    /// The faces mirrored.
    pub faces: Vec<TopoName>,
    /// The bodies mirrored, each named by one of its faces.
    pub bodies: Vec<TopoName>,
    /// The mirror plane: a reference plane, or a planar face.
    pub plane: Option<PlaneReference>,
    /// `features` weren't read but taken as the last body-changing features before it, as
    /// many as its list holds (a mirror stepped over; check against the body after it).
    pub features_guessed: bool,
}

/// A linear pattern of features, faces or bodies, in one or two directions.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearPattern {
    pub features: Vec<u32>,
    pub faces: Vec<TopoName>,
    pub bodies: Vec<TopoName>,
    /// Each direction's reference (a sketch line or a model edge), in order (direction 1 first;
    /// a second only when it is used).
    pub directions: Vec<External>,
    /// Per direction: the instance count (seed included) and the spacing (metres), as far as
    /// read. Fitted on one 2022 part: direction 1's count, its spacing, direction 2's count and
    /// spacing (the count 1 when unused).
    pub counts: Vec<u32>,
    pub spacings: Vec<f64>,
    /// Every dimension of the pattern, in file order.
    pub dimensions: Vec<Dimension>,
    /// `features` weren't read but taken as the last body-changing features before it, as
    /// many as its list holds (a pattern stepped over; check against the body after it).
    pub features_guessed: bool,
}

/// A face or edge, named by the faces around it. Each chain lists surface ids: for a face, the
/// face itself and then its neighbours; for an edge, its two faces and then the faces at its
/// ends.
#[derive(Debug, Clone, PartialEq)]
pub struct TopoName {
    /// 6 face, 5 face of a cut, 4 edge, 1 a body's only face (fitted).
    pub kind: u32,
    /// A Parasolid tag of the entity when it was named (0 when none).
    pub tag: u32,
    pub chains: Vec<Vec<SurfId>>,
}

/// How a feature named a face.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfId {
    pub feature: Option<FeatureRef>,
    pub how: SurfHow,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SurfHow {
    /// The side face swept from sketch entity `entity` (an entity id, not an index).
    FromSketchEntity {
        entity: u32,
    },
    /// The same with three integers (entity, …).
    FromSketchEntity3 {
        ints: [i32; 3],
    },
    /// A cap: 0 the start (the sketch plane), 1 the end.
    EndFace {
        end: u32,
    },
    EndFace3 {
        end: u32,
        b: u32,
        c: i32,
    },
    /// A face of a fillet or chamfer.
    Fillet {
        a: u32,
    },
    /// A face named by the feature alone.
    Simple {
        a: u32,
    },
    /// A face of a pattern instance, named by its seed's chain.
    PatternInstance {
        seed: Vec<SurfId>,
    },
    /// An edge named by a trimmed sketch segment.
    TrimmedSegment {
        entity: u32,
        right: bool,
    },
    /// Faces named through several items and edges (a fillet's target, a split line).
    Composite {
        items: Vec<Vec<SurfId>>,
        edges: Vec<TopoName>,
    },
    Other {
        class: String,
    },
}

/// Whether a body feature removes material: bits 0x8a of its node flags (fitted on every
/// extrude and cut of the controlled set, 2011 and 2022; the op code in the body header is 102
/// for any feature acting on an existing body, boss or cut).
fn is_cut(o: &Obj) -> bool {
    o.u("flags").is_some_and(|f| f & 0x8a == 0x8a)
}

/// Reads the typed tree from an archive.
pub fn feature_tree(a: &Archive) -> FeatureTree {
    feature_tree_with(a, &|_, _, _| None, &[])
}

/// A dimension's value (metres or radians) found elsewhere than the feature's own objects: by
/// feature id, feature name and dimension name (`D1`).
pub type DimensionLookup<'a> = &'a dyn Fn(u32, &str, &str) -> Option<f64>;

/// [`feature_tree`], with the values of dimensions the archive doesn't give looked up in
/// `dims` (the KeyWords index, for the configuration it shows), and the geometry of sketches
/// written in the configuration's own archive (`sketches`, by feature name;
/// [`crate::sketch_scan::config_sketches`]).
pub fn feature_tree_with(
    a: &Archive,
    dims: DimensionLookup,
    sketches: &[(String, crate::sketch_scan::ScannedSketch)],
) -> FeatureTree {
    let cx = Cx { a };
    let mut features = Vec::new();
    let last = a.top.len().checked_sub(1);
    for (k, &i) in a.top.iter().enumerate() {
        if let Some(o) = a.get(i) {
            let mut f = cx.feature(o);
            f.mark = f.mark.or_else(|| a.top_marks.get(&i).copied());
            // children whose references don't resolve (the indices drifted over stretches
            // stepped over, so they name an index past the object's): the latest profile
            // before it at or below each reference
            if f.children.is_empty()
                && !o.list("children").is_empty()
                && matches!(f.kind, FeatureKind::Extrude(_) | FeatureKind::Revolve(_))
            {
                f.children = o
                    .list("children")
                    .iter()
                    .filter_map(Val::index)
                    .filter_map(|r| {
                        a.top
                            .iter()
                            .copied()
                            .filter(|&t| t <= r && t < i)
                            .filter_map(|t| a.get(t))
                            .filter(|p| p.class == "moProfileFeature_c")
                            .max_by_key(|p| p.index)
                            .and_then(|p| p.u("id"))
                            .map(|x| x as u32)
                    })
                    .collect();
            }
            // a profile reusing another's sketch whose own read didn't type (a scanned one):
            // the tree's copy of it, with this profile's contours
            if o.class == "moProfileFeature_c"
                && matches!(f.kind, FeatureKind::Unknown)
                && let Some(src) = cx
                    .obj(o.get("sketch"))
                    .filter(|s| s.class == "moProfileFeature_c")
                && let Some(id) = src.u("id")
                && let Some(FeatureKind::Sketch(sk)) = features
                    .iter()
                    .find(|x: &&Feature| u64::from(x.id) == id)
                    .map(|x| &x.kind)
            {
                let mut sk = sk.clone();
                sk.contours = cx.contours_in(o);
                f.kind = FeatureKind::Sketch(sk);
            }
            // a pattern or mirror whose list of features doesn't resolve (indices drifted over
            // stretches stepped over): the last features before it that change the body, as
            // many as its list holds
            let listed = cx
                .obj(o.get("features"))
                .map_or(0, |l| l.list("items").len());
            let guess = |n: usize, features: &[Feature], mark: Option<u32>| -> Vec<u32> {
                let before: Vec<u32> = features
                    .iter()
                    .rev()
                    .filter(|p: &&Feature| !holds_no_record(p) && p.mark.is_some())
                    .filter(|p| mark.is_none_or(|m| p.mark.is_some_and(|pm| pm < m)))
                    .take(n)
                    .map(|p| p.id)
                    .collect();
                before.into_iter().rev().collect()
            };
            match &mut f.kind {
                FeatureKind::LinearPattern(x) if x.features.is_empty() && listed > 0 => {
                    x.features = guess(listed, &features, f.mark);
                    x.features_guessed = true;
                }
                FeatureKind::Mirror(x) if x.features.is_empty() && listed > 0 => {
                    x.features = guess(listed, &features, f.mark);
                    x.features_guessed = true;
                }
                FeatureKind::CircularPattern(x) if x.features.is_empty() && listed > 0 => {
                    x.features = guess(listed, &features, f.mark);
                    x.features_guessed = true;
                }
                _ => {}
            }
            // a feature whose read stopped (skipped, or the last one when the read ended
            // inside it) holds only part of its fields: not typed
            let stopped = a
                .skipped
                .iter()
                .find(|s| s.index == i)
                .map(|s| s.error.to_string())
                .or_else(|| {
                    (Some(k) == last && a.failed_slot.is_some())
                        .then(|| a.error.as_ref().map(|e| e.to_string()))
                        .flatten()
                });
            // a profile whose sketch Config-0 holds (first written there, by an equation that
            // names it): that geometry, and the rest of the sketch the profile holds (its plane,
            // rotation and offset)
            if stopped.is_none()
                && o.class == "moProfileFeature_c"
                && matches!(f.kind, FeatureKind::Unknown)
                && o.get("on_plane").is_some()
                && let Some((_, geometry)) = sketches.iter().find(|(n, _)| *n == f.name)
            {
                let mut sk = scanned_sketch(geometry);
                if o.u("on_plane") != Some(0)
                    && let Some(r) = cx.obj(o.get("plane")).and_then(|p| cx.fref(p))
                {
                    sk.plane = SketchPlane::Plane(r);
                }
                if let Some(m) = mat(o.list("rot")) {
                    sk.rotation = Some(m);
                }
                if let Some(v) = o.vec3("offset") {
                    sk.offset = Some(v);
                }
                sk.contours = cx.contours_in(o);
                f.kind = FeatureKind::Sketch(sk);
            }
            if let Some(why) = stopped {
                if f.name.is_empty()
                    && let Some(k) = a.skipped.iter().find(|s| s.index == i)
                {
                    f.name = k.name.clone();
                }
                // its id not read: KeyWords' for its name (before later features refer to it)
                if f.id == 0
                    && !f.name.is_empty()
                    && let Some(id) = dims(0, &f.name, "#id")
                {
                    f.id = id as u32;
                }
                let looked_up = |d: &str| {
                    dims(f.id, &f.name, d).map(|value| Dimension {
                        name: d.to_string(),
                        value,
                    })
                };
                f.kind = FeatureKind::Unknown;
                f.skipped = Some(why);
                f.mark = f
                    .mark
                    .or_else(|| a.skipped.iter().find(|s| s.index == i).and_then(|s| s.mark));
                // a 3D sketch: its points and curves by record signature
                if o.class == "mo3DProfileFeature_c"
                    && let Some(sc) = a
                        .skipped
                        .iter()
                        .find(|s| s.index == i)
                        .and_then(|s| s.sketch.as_ref())
                    && sc.points3d.len() > 1
                {
                    let n = sc.points3d.len();
                    let mut lines = Vec::new();
                    let mut arcs = Vec::new();
                    for (k, &(start, end, construction, centre)) in sc.segments.iter().enumerate() {
                        let (sid, curve) =
                            sc.segment_ids.get(k).copied().unwrap_or((k as i32 + 1, 0));
                        if start >= n || end >= n {
                            continue;
                        }
                        match centre {
                            Some(c) if c < n => arcs.push(SkArc {
                                id: sid,
                                curve,
                                start,
                                end,
                                centre: c,
                                construction,
                                external: None,
                            }),
                            Some(_) => {}
                            None => lines.push(SkLine {
                                id: sid,
                                curve,
                                start,
                                end,
                                construction,
                                external: None,
                            }),
                        }
                    }
                    f.kind = FeatureKind::Sketch3D(Sketch3D {
                        points: sc.points3d.clone(),
                        lines,
                        arcs,
                    });
                }
                // a sketch whose decode stopped: its geometry by record signature
                if let Some(sc) = a
                    .skipped
                    .iter()
                    .find(|s| s.index == i)
                    .and_then(|s| s.sketch.as_ref())
                    && sc.points.len() > 1
                {
                    f.kind = FeatureKind::Sketch(scanned_sketch(sc));
                }
                // a sketch whose geometry the configuration's archive holds: that geometry, and
                // the placement found here
                if o.class == "moProfileFeature_c"
                    && let Some((_, geometry)) = sketches.iter().find(|(n, _)| *n == f.name)
                {
                    let here = a
                        .skipped
                        .iter()
                        .find(|s| s.index == i)
                        .and_then(|s| s.sketch.clone())
                        .unwrap_or_default();
                    if here.points.len() <= 1 {
                        let merged = crate::sketch_scan::ScannedSketch {
                            points: geometry.points.clone(),
                            segments: geometry.segments.clone(),
                            segment_ids: geometry.segment_ids.clone(),
                            ..here
                        };
                        f.kind = FeatureKind::Sketch(scanned_sketch(&merged));
                    }
                }
                // a plane whose read stopped after its frame
                if o.class == "moRefPlane_c"
                    && let Some(d) = cx
                        .obj(o.get("data"))
                        .filter(|d| d.get("frame_only").is_some())
                {
                    f.kind = FeatureKind::Plane(cx.plane(d));
                }
                // an extrude whose end condition wasn't found: blind by KeyWords' depth, the
                // end marked unknown (the body after it tells)
                if matches!(o.class.as_str(), "moExtrusion_c" | "moICE_c" | "moCut_c")
                    && matches!(f.kind, FeatureKind::Unknown)
                    && (f.flags != 0 || o.class == "moExtrusion_c")
                {
                    let mut x = cx.extrude(o);
                    x.end = 0;
                    x.end2 = 0;
                    x.end_unknown = true;
                    x.reversed = false;
                    x.both_directions = false;
                    x.from_face = None;
                    x.depth = looked_up("D1");
                    x.depth2 = None;
                    x.end_raw = Vec::new();
                    f.kind = FeatureKind::Extrude(x);
                }
                // sheet metal: its values by KeyWords; the bends of a Process-Bends are filled in
                // from KeyWords' FlatBend entries once the tree is read
                match o.class.as_str() {
                    "moSheetMetal_c" => {
                        f.kind = FeatureKind::SheetMetal(SheetMetal {
                            thickness: looked_up("Thickness"),
                            radius: looked_up("D1"),
                            k_factor: dims(f.id, &f.name, "#D2"),
                        });
                    }
                    "moFlattenBends_c" => {
                        f.kind = FeatureKind::FlattenBends(SketchedSheet { sketch: None });
                    }
                    "moProcessBends_c" => {
                        f.kind = FeatureKind::ProcessBends(ProcessBends {
                            sketch: None,
                            bends: Vec::new(),
                        });
                    }
                    // a split line: its sketch (else the one before it, by the tree) and the
                    // faces its record lists
                    "moPLine_c" => {
                        let faces = a
                            .skipped
                            .iter()
                            .find(|s| s.index == i)
                            .map(|s| {
                                s.faces_obj
                                    .iter()
                                    .filter_map(|v| cx.obj(Some(v)))
                                    .filter_map(|c| cx.comp_face(c))
                                    .collect()
                            })
                            .unwrap_or_default();
                        f.kind = FeatureKind::SplitLine(SplitLine {
                            sketch: f.children.first().copied(),
                            faces,
                        });
                    }
                    "moSweep_c" | "moSweepCut_c" => {
                        let k = a.skipped.iter().find(|s| s.index == i);
                        let path = k
                            .and_then(|k| cx.obj(k.curve_obj.as_ref()))
                            .and_then(|g| cx.obj(g.get("profile")))
                            .and_then(|p| p.u("feature"))
                            .map(|x| x as u32);
                        let profile_edge = k
                            .and_then(|k| cx.obj(k.circle_obj.as_ref()))
                            .and_then(|c| cx.obj(c.get("ent")))
                            .and_then(|e| cx.comp_face(e));
                        f.kind = FeatureKind::Sweep(Sweep {
                            cut: o.class == "moSweepCut_c",
                            path,
                            profile: None,
                            profile_edge,
                            circle_diameter: looked_up("D1"),
                        });
                    }
                    "moOneBend_c" => {
                        f.kind = FeatureKind::Bend(Bend {
                            id: f.id,
                            name: f.name.clone(),
                            angle: looked_up("D4"),
                            direction: None,
                        });
                    }
                    _ => {}
                }
                // fillets and chamfers: their values by KeyWords; their edges aren't read (the
                // body after the feature tells which)
                match o.class.as_str() {
                    "Fillet_c" => {
                        let d = looked_up("D1");
                        f.kind = FeatureKind::Fillet(Fillet {
                            radius: d.as_ref().map_or(0.0, |d| d.value),
                            dimension: d,
                            edges: Vec::new(),
                            variable: false,
                            radii: Vec::new(),
                        });
                    }
                    "Chamfer_c" => {
                        f.kind = FeatureKind::Chamfer(Chamfer {
                            distance: looked_up("D1"),
                            second: looked_up("D2"),
                            edges: Vec::new(),
                        });
                    }
                    _ => {}
                }
                // a revolve: its axis and angle read on trial, else the angle by KeyWords
                if matches!(o.class.as_str(), "moRevolution_c" | "moRevCut_c")
                    && (f.flags != 0 || o.class == "moRevolution_c")
                {
                    let k = a
                        .skipped
                        .iter()
                        .find(|s| s.index == i)
                        .and_then(|s| s.revolve.clone());
                    let mut x = cx.revolve(o);
                    x.axis = k.as_ref().and_then(|k| k.axis.clone());
                    x.angle = k
                        .as_ref()
                        .and_then(|k| k.angle.clone())
                        .or_else(|| looked_up("D1"));
                    x.angle2 = k.as_ref().and_then(|k| k.angle2.clone());
                    x.end_raw = k.map(|k| k.end_raw).unwrap_or_default();
                    f.kind = FeatureKind::Revolve(x);
                }
                // patterns and mirrors: their features read, or the last ones before them that
                // change the body, as many as their list holds; sizes by KeyWords
                if matches!(
                    o.class.as_str(),
                    "moCirPattern_c" | "moLPattern_c" | "moMirrorPattern_c"
                ) && let Some(k) = a.skipped.iter().find(|s| s.index == i)
                {
                    let (pfeatures, guessed) = if !k.pattern_features.is_empty() {
                        (k.pattern_features.clone(), false)
                    } else if let Some(n) = k.pattern_count.filter(|&n| n > 0) {
                        let before: Vec<u32> = features
                            .iter()
                            .rev()
                            .filter(|p: &&Feature| !holds_no_record(p) && p.mark.is_some())
                            .filter(|p| f.mark.is_none_or(|m| p.mark.is_some_and(|pm| pm < m)))
                            .take(n)
                            .map(|p| p.id)
                            .collect();
                        (before.into_iter().rev().collect(), true)
                    } else {
                        (Vec::new(), false)
                    };
                    match o.class.as_str() {
                        "moCirPattern_c" => {
                            let count = dims(f.id, &f.name, "#D1").map(|c| c.round() as u32);
                            let angle = looked_up("D2");
                            f.kind = FeatureKind::CircularPattern(CircularPattern {
                                features: pfeatures,
                                axis: None,
                                dimensions: angle.iter().cloned().collect(),
                                count,
                                angle: angle.map(|d| d.value),
                                features_guessed: guessed,
                            });
                        }
                        // direction 1: D1 the count, D3 the spacing; direction 2: D2, D4
                        "moLPattern_c" => {
                            let mut counts = Vec::new();
                            let mut spacings = Vec::new();
                            let mut dimensions = Vec::new();
                            for (c, sp) in [("D1", "D3"), ("D2", "D4")] {
                                if let (Some(n), Some(d)) =
                                    (dims(f.id, &f.name, &format!("#{c}")), looked_up(sp))
                                {
                                    counts.push(n.round() as u32);
                                    spacings.push(d.value);
                                    dimensions.push(d);
                                }
                            }
                            // its first direction: a sketch line or a model edge
                            let directions = k
                                .direction_obj
                                .as_ref()
                                .and_then(|v| cx.obj(Some(v)))
                                .and_then(|t| {
                                    if t.class == "moLineRef_w" {
                                        cx.external_of(t.get("ent"))
                                    } else {
                                        cx.comp_face(t).map(External::Edge)
                                    }
                                })
                                .into_iter()
                                .collect();
                            f.kind = FeatureKind::LinearPattern(LinearPattern {
                                features: pfeatures,
                                faces: Vec::new(),
                                bodies: Vec::new(),
                                directions,
                                counts,
                                spacings,
                                dimensions,
                                features_guessed: guessed,
                            });
                        }
                        _ => {
                            f.kind = FeatureKind::Mirror(Mirror {
                                features: pfeatures,
                                faces: Vec::new(),
                                bodies: Vec::new(),
                                plane: k
                                    .plane_obj
                                    .as_ref()
                                    .and_then(|v| cx.obj(Some(v)))
                                    .and_then(|r| match r.class.as_str() {
                                        "moCompRefPlane_c" => cx.fref(r).map(PlaneReference::Plane),
                                        "moCompFace_c" => cx.comp_face(r).map(PlaneReference::Face),
                                        _ => None,
                                    })
                                    .or_else(|| {
                                        k.plane_ref.map(|(id, stamp)| {
                                            PlaneReference::Plane(FeatureRef { id, stamp })
                                        })
                                    }),
                                features_guessed: guessed,
                            });
                        }
                    }
                }
                match o.class.as_str() {
                    "moShell_c" => {
                        f.kind = FeatureKind::Shell(Shell {
                            thickness: looked_up("D1"),
                            faces: Vec::new(),
                        })
                    }
                    "moDeleteBody_c" => {
                        f.kind = FeatureKind::DeleteBody(DeleteBody { bodies: Vec::new() })
                    }
                    "moDraft_c" => {
                        f.kind = FeatureKind::Draft(Draft {
                            angle: looked_up("D1"),
                            faces: Vec::new(),
                            neutral: None,
                        })
                    }
                    _ => {}
                }
                // folders whose read stopped inside (the configuration table's, the reference
                // axes'): stepping over them loses nothing to build
                // (and an attribute: its parameters only, nothing to build)
                if matches!(
                    o.class.as_str(),
                    "moConfigTableFolder_c" | "moRefAxisFtrFolder_c" | "moAttribute_c"
                ) {
                    f.kind = FeatureKind::Folder;
                }
                // a reference axis: found by signature
                if let Some((start, end, direction, how)) = a
                    .skipped
                    .iter()
                    .find(|s| s.index == i)
                    .and_then(|s| s.axis.clone())
                {
                    f.kind = FeatureKind::RefAxis(RefAxis {
                        start,
                        end,
                        direction,
                        how,
                    });
                }
                // a plane whose frame wasn't read: the frame found by signature
                if o.class == "moRefPlane_c"
                    && matches!(f.kind, FeatureKind::Unknown)
                    && let Some((origin, normal, rotation)) = a
                        .skipped
                        .iter()
                        .find(|s| s.index == i)
                        .and_then(|s| s.plane)
                {
                    f.kind = FeatureKind::Plane(Plane {
                        origin,
                        normal,
                        rotation,
                        reference: None,
                        offset: None,
                    });
                }
                // an imported surface: nothing of it is decoded but its node
                if o.class == "moRefSurface_c" {
                    f.kind = FeatureKind::ImportedSurface;
                }
                // an imported body (or a derived or mirrored part's): its body is in
                // LocalBodies (StockBodies), whatever its own read did
                if matches!(
                    o.class.as_str(),
                    "moBaseBody_c"
                        | "moMBimport_c"
                        | "moSavedExtBody_c"
                        | "moMirrorStock_c"
                        | "moStock_c"
                ) {
                    f.kind = FeatureKind::ImportedBody;
                }
                // an extrude whose decode stopped: its end condition read from the bytes
                // stepped over, when its node (flags: cut or boss) was read and it starts at
                // its sketch's plane
                if let Some(e) = a
                    .skipped
                    .iter()
                    .find(|s| s.index == i)
                    .and_then(|s| s.extrude_end.as_ref())
                    && (f.flags != 0 || o.class == "moExtrusion_c")
                    && e.from_type.unwrap_or(0) == 0
                {
                    let both = e.x0[2] == 0;
                    let depth = e
                        .depth
                        .clone()
                        .or_else(|| cx.dim(e.depth_ref.as_ref()))
                        .or_else(|| looked_up("D1"));
                    let depth2 = e
                        .depth2
                        .clone()
                        .or_else(|| cx.dim(e.depth2_ref.as_ref()))
                        .or_else(|| both.then(|| looked_up("D2")).flatten());
                    let mut x = cx.extrude(o);
                    let u16_at = |at: usize| u16::from_le_bytes([e.x0[at], e.x0[at + 1]]);
                    x.end = u16_at(16);
                    x.end2 = u16_at(20);
                    x.reversed = e.x0[10] != 0;
                    x.both_directions = e.x0[2] == 0;
                    x.depth = depth;
                    x.depth2 = depth2;
                    x.from_face = None;
                    x.end_raw = e.x0.clone();
                    // a blind or mid-plane end needs its depth
                    if x.depth.is_some() || !matches!(x.end, 0 | 6) {
                        f.kind = FeatureKind::Extrude(x);
                    }
                }
            }
            // features that hold no record of their own (sketches, planes, folders): a record
            // in their bytes is a later feature's
            if holds_no_record(&f) {
                // a record in a sketch's bytes after a stepped-over feature that has none: that
                // feature's (a hole wizard's sketches are its children; the read went on at
                // them as if they were features, and the hole's record follows them)
                if let Some(m) = f.mark.take()
                    && let Some(prev) = features
                        .iter_mut()
                        .rev()
                        .find(|p: &&mut Feature| !holds_no_record(p))
                    && prev.mark.is_none()
                    && prev.skipped.is_some()
                {
                    prev.mark = Some(m);
                }
            }
            // profiles written inside this feature (one reusing another sketch's contours,
            // `Sketch2<3>`, written where the extrude first refers to it): listed before it
            for p in a.objects.iter().filter(|p| {
                p.class == "moProfileFeature_c"
                    && p.index != i
                    && o.at < p.at
                    && p.at < o.end
                    && p.u("id").is_some()
            }) {
                let mut q = cx.feature(p);
                q.mark = None;
                if matches!(q.kind, FeatureKind::Sketch(_))
                    && !features.iter().any(|x: &Feature| x.id == q.id)
                {
                    features.push(q);
                }
            }
            features.push(f);
        }
    }
    FeatureTree {
        features,
        legacy: a.legacy,
        error: a.error.as_ref().map(|e| e.to_string()),
        skipped: a.skipped.len(),
    }
}

/// Whether a feature changes the body (holds a feature-data record of its own; not a sketch,
/// a plane, a folder).
pub fn changes_body(f: &Feature) -> bool {
    !holds_no_record(f)
}

/// A feature that holds no feature-data record of its own (sketches, planes, folders).
fn holds_no_record(f: &Feature) -> bool {
    matches!(
        f.kind,
        FeatureKind::Sketch(_)
            | FeatureKind::Plane(_)
            | FeatureKind::Origin
            | FeatureKind::Folder
            | FeatureKind::Material { .. }
    ) || matches!(
        f.class.as_str(),
        "moProfileFeature_c" | "mo3DProfileFeature_c" | "moOriginProfileFeature_c" | "moRefPlane_c"
    )
}

/// A sketch found by record signature, as a [`Sketch`].
pub(crate) fn scanned_sketch(sc: &crate::sketch_scan::ScannedSketch) -> Sketch {
    let points: Vec<SkPoint> = sc
        .points
        .iter()
        .map(|&(id, x, y, kind, _)| SkPoint {
            id,
            x,
            y,
            kind,
            flags: 0,
            external: None,
        })
        .collect();
    let n = points.len();
    let mut lines = Vec::new();
    let mut arcs = Vec::new();
    for (k, &(start, end, construction, centre)) in sc.segments.iter().enumerate() {
        let (sid, curve) = sc.segment_ids.get(k).copied().unwrap_or((k as i32 + 1, 0));
        if start >= n || end >= n {
            continue;
        }
        match centre {
            Some(c) if c < n => arcs.push(SkArc {
                id: sid,
                curve,
                start,
                end,
                centre: c,
                construction,
                external: None,
            }),
            Some(_) => {}
            None => lines.push(SkLine {
                id: sid,
                curve,
                start,
                end,
                construction,
                external: None,
            }),
        }
    }
    // without a rotation the frame is the identity's, so a hidden plane alone places the sketch
    // only when its normal is +z
    let frame_ok = sc
        .face_frame
        .is_some_and(|(_, n, r)| r.is_some() || (n[2] - 1.0).abs() < 1e-9);
    let face = sc.plane.is_none() && (sc.placement.is_some() || frame_ok);
    // the placement as the full decode reads it; else the hidden plane's origin projected on
    // its normal, which is where the placement's offset lies
    let (rotation, offset) = match (sc.placement, sc.face_frame) {
        (Some((r, o)), _) => (r, Some(o)),
        (None, Some((o, n, r))) if frame_ok => {
            let d = o[0] * n[0] + o[1] * n[1] + o[2] * n[2];
            (r, Some([d * n[0], d * n[1], d * n[2]]))
        }
        _ => (None, None),
    };
    Sketch {
        plane: match sc.plane {
            Some((id, stamp)) => SketchPlane::Plane(FeatureRef { id, stamp }),
            None if face => SketchPlane::Face,
            None => SketchPlane::Unknown,
        },
        rotation: if face { rotation } else { sc.rotation },
        origin: if face {
            sc.face_frame.map(|f| f.0)
        } else {
            None
        },
        normal: if face {
            sc.face_frame.map(|f| f.1)
        } else {
            None
        },
        offset: if face { offset } else { None },
        points,
        lines,
        arcs,
        relations: Vec::new(),
        dimensions: Vec::new(),
        regions: Vec::new(),
        axis: None,
        face_parasolid: None,
        patterns: Vec::new(),
        scanned: true,
        contours: Vec::new(),
    }
}

struct Cx<'a> {
    a: &'a Archive,
}

fn mat(l: &[Val]) -> Option<[[f64; 3]; 3]> {
    let row = |v: &Val| -> Option<[f64; 3]> {
        let r = v.as_list();
        Some([
            r.first()?.as_f64()?,
            r.get(1)?.as_f64()?,
            r.get(2)?.as_f64()?,
        ])
    };
    if l.len() != 3 {
        return None;
    }
    Some([row(&l[0])?, row(&l[1])?, row(&l[2])?])
}

impl Cx<'_> {
    fn obj(&self, v: Option<&Val>) -> Option<&Obj> {
        self.a.resolve(v)
    }

    fn feature(&self, o: &Obj) -> Feature {
        let children = o
            .list("children")
            .iter()
            .filter_map(|v| self.obj(Some(v)))
            .filter_map(|c| c.u("id").map(|x| x as u32))
            .collect();
        let kind = match o.class.as_str() {
            "moRefPlane_c" => self
                .obj(o.get("data"))
                .map(|d| FeatureKind::Plane(self.plane(d)))
                .unwrap_or(FeatureKind::Unknown),
            "moOriginProfileFeature_c" => FeatureKind::Origin,
            // (read as objects now, typed as when stepped over)
            "moDeleteBody_c" => FeatureKind::DeleteBody(DeleteBody { bodies: Vec::new() }),
            // an axis: its data's frame (start, end, two f64, the direction)
            "moRefAxis_c" => match self.obj(o.get("data")) {
                Some(d) if d.list("frame").len() == 11 => {
                    let v: Vec<f64> = d.list("frame").iter().filter_map(Val::as_f64).collect();
                    if v.len() == 11 {
                        FeatureKind::RefAxis(RefAxis {
                            start: [v[0], v[1], v[2]],
                            end: [v[3], v[4], v[5]],
                            direction: [v[8], v[9], v[10]],
                            how: d.class.clone(),
                        })
                    } else {
                        FeatureKind::Unknown
                    }
                }
                _ => FeatureKind::Unknown,
            },
            "moProfileFeature_c" => match self
                .obj(o.get("sketch"))
                // a profile reusing another's sketch (`Sketch2<3>`): that profile's sketch
                .and_then(|s| {
                    if s.class == "moProfileFeature_c" {
                        self.obj(s.get("sketch"))
                    } else {
                        Some(s)
                    }
                }) {
                Some(s) => {
                    let mut sk = self.sketch(s);
                    sk.contours = self.contours_in(o);
                    FeatureKind::Sketch(sk)
                }
                None => FeatureKind::Unknown,
            },
            "moExtrusion_c" | "moICE_c" | "moCut_c" => FeatureKind::Extrude(self.extrude(o)),
            "moRevolution_c" | "moRevCut_c" => FeatureKind::Revolve(self.revolve(o)),
            "Fillet_c" => FeatureKind::Fillet(Fillet {
                radius: o.f("radius").unwrap_or(0.0),
                dimension: self.list_dim(o, "radii"),
                edges: self.comp_edges(o, "edges"),
                variable: false,
                radii: Vec::new(),
            }),
            "Chamfer_c" => FeatureKind::Chamfer(Chamfer {
                distance: self.dim(o.get("dim")),
                second: self.dim(o.get("dim2")),
                edges: self.comp_edges(o, "edges"),
            }),
            "moDome_c" => FeatureKind::Dome(Dome {
                height: self.dim(o.get("dim")),
                faces: self.comp_edges(o, "faces"),
            }),
            "moShell_c" => {
                let mut faces: Vec<TopoName> = self
                    .obj(o.get("target"))
                    .and_then(|t| self.comp_face(t))
                    .into_iter()
                    .collect();
                faces.extend(self.comp_edges(o, "faces"));
                FeatureKind::Shell(Shell {
                    thickness: self.dim(o.get("dim")),
                    faces,
                })
            }
            "moBlend_c" => FeatureKind::Loft(Loft {
                profiles: o
                    .list("profiles")
                    .iter()
                    .filter_map(|p| self.obj(Some(p)))
                    .filter_map(|p| self.obj(p.get("profile")))
                    .filter_map(|p| self.fref(p))
                    .collect(),
            }),
            "moPLine_c" => FeatureKind::SplitLine(SplitLine {
                sketch: None,
                faces: o
                    .list("face_refs")
                    .iter()
                    .filter_map(|f| self.obj(Some(f)))
                    .filter_map(|f| self.comp_face(f))
                    .collect(),
            }),
            "moCirPattern_c" => FeatureKind::CircularPattern({
                let dims: Vec<&Obj> = o
                    .list("dims")
                    .iter()
                    .chain(o.get("angle_dim"))
                    .filter_map(|d| self.obj(Some(d)))
                    .collect();
                let count = dims
                    .iter()
                    .find(|d| self.dim_is_count(d))
                    .and_then(|d| self.dim(Some(&Val::Obj(d.index))))
                    .map(|d| d.value.round() as u32);
                let angle = dims
                    .iter()
                    .filter(|d| !self.dim_is_count(d))
                    .filter_map(|d| self.dim(Some(&Val::Obj(d.index))))
                    .map(|d| d.value)
                    .find(|v| *v > 0.0 && *v <= std::f64::consts::TAU + 1e-9);
                CircularPattern {
                    count,
                    angle,
                    features_guessed: false,
                    features: self
                        .obj(o.get("features"))
                        .map(|l| {
                            l.list("items")
                                .iter()
                                .filter_map(|f| self.obj(Some(f)))
                                .filter_map(|f| f.u("id"))
                                .map(|x| x as u32)
                                .collect()
                        })
                        .unwrap_or_default(),
                    axis: self
                        .obj(o.get("axis"))
                        .and_then(|x| self.external_of(x.get("ent"))),
                    dimensions: o
                        .list("dims")
                        .iter()
                        .chain(o.get("angle_dim"))
                        .filter_map(|d| self.dim(Some(d)))
                        .collect(),
                }
            }),
            "moMirrorPattern_c" => {
                let (features, faces, bodies) = self.pattern_lists(o);
                FeatureKind::Mirror(Mirror {
                    features,
                    faces,
                    bodies,
                    plane: self
                        .obj(o.get("plane"))
                        .and_then(|r| match r.class.as_str() {
                            "moCompRefPlane_c" => self.fref(r).map(PlaneReference::Plane),
                            "moCompFace_c" => self.comp_face(r).map(PlaneReference::Face),
                            _ => None,
                        }),
                    features_guessed: false,
                })
            }
            "moLPattern_c" => {
                let (features, faces, bodies) = self.pattern_lists(o);
                let tail: Vec<&Obj> = o
                    .list("tail")
                    .iter()
                    .filter_map(|v| self.obj(Some(v)))
                    .collect();
                let dimensions: Vec<Dimension> = tail
                    .iter()
                    .filter_map(|t| self.dim(Some(&Val::Obj(t.index))))
                    .collect();
                let mut counts = Vec::new();
                let mut spacings = Vec::new();
                for t in &tail {
                    let is_count = self.dim_is_count(t);
                    if let Some(d) = self.dim(Some(&Val::Obj(t.index))) {
                        if is_count {
                            counts.push(d.value.round() as u32);
                        } else {
                            spacings.push(d.value);
                        }
                    }
                }
                let directions = tail
                    .iter()
                    .filter(|t| t.class == "moLineRef_w" || t.class == "moCompEdge_c")
                    .filter_map(|t| {
                        if t.class == "moLineRef_w" {
                            self.external_of(t.get("ent"))
                        } else {
                            self.comp_face(t).map(External::Edge)
                        }
                    })
                    .collect();
                FeatureKind::LinearPattern(LinearPattern {
                    features,
                    faces,
                    bodies,
                    directions,
                    counts,
                    spacings,
                    dimensions,
                    features_guessed: false,
                })
            }
            "moBaseBody_c" | "moMBimport_c" | "moSavedExtBody_c" | "moMirrorStock_c"
            | "moStock_c" => FeatureKind::ImportedBody,
            "moScale_c" => match o.vec3("factors") {
                Some(factors) => FeatureKind::Scale(Scale { factors }),
                None => FeatureKind::Unknown,
            },
            "moSplitBody_c" => {
                let body = match o.get("body") {
                    Some(Val::Bytes(b)) => Some(b.clone()),
                    _ => None,
                };
                let bf = self
                    .obj(o.get("body_feature"))
                    .and_then(|r| self.obj(r.get("comp")));
                let source = bf.and_then(|c| {
                    Some(FeatureRef {
                        id: c.u("feature")? as u32,
                        stamp: c.u("stamp")? as u32,
                    })
                });
                let configuration = bf
                    .and_then(|c| self.obj(c.get("comp")))
                    .and_then(|u| u.s("configuration"))
                    .map(str::to_string);
                FeatureKind::SplitBody(SplitBody {
                    body,
                    source,
                    configuration,
                })
            }
            "moMaterialFolder_c" => FeatureKind::Material {
                name: o.s("material").unwrap_or("").to_string(),
            },
            c if c.ends_with("Folder_c")
                || matches!(
                    c,
                    "moDetailCabinet_c"
                        | "moAmbientLight_c"
                        | "moDirectionLight_c"
                        | "moEnvFolder_c"
                        | "moAttribute_c"
                ) =>
            {
                FeatureKind::Folder
            }
            _ => FeatureKind::Unknown,
        };
        let mut f = Feature {
            id: o.u("id").unwrap_or(0) as u32,
            name: o.s("name").unwrap_or("").to_string(),
            class: o.class.clone(),
            flags: o.u("flags").unwrap_or(0) as u32,
            children,
            kind,
            skipped: None,
            mark: ["spec", "data"]
                .iter()
                .filter_map(|k| self.obj(o.get(k)))
                .find(|d| d.class == "moPMarkRecord_c")
                .and_then(|d| d.u("version"))
                .map(|v| v as u32),
            suppressed: {
                let n = o.obj("node").and_then(|i| self.a.get(i)).unwrap_or(o);
                n.u("suppressed") == Some(1)
            },
        };
        let first_child = f.children.first().copied();
        match &mut f.kind {
            FeatureKind::Extrude(e) => e.sketch = first_child,
            FeatureKind::Revolve(r) => r.sketch = first_child,
            FeatureKind::SplitLine(s) => s.sketch = first_child,
            _ => {}
        }
        f
    }

    /// A mirror's or pattern's features (ids), faces and bodies.
    fn pattern_lists(&self, o: &Obj) -> (Vec<u32>, Vec<TopoName>, Vec<TopoName>) {
        let items = |k: &str| -> Vec<&Obj> {
            self.obj(o.get(k))
                .map(|l| {
                    l.list("items")
                        .iter()
                        .filter_map(|i| self.obj(Some(i)))
                        .collect()
                })
                .unwrap_or_default()
        };
        let features = items("features")
            .iter()
            .filter_map(|f| f.u("id"))
            .map(|x| x as u32)
            .collect();
        let faces = items("faces")
            .iter()
            .filter_map(|f| self.comp_face(f))
            .collect();
        let bodies = items("bodies")
            .iter()
            .filter_map(|f| self.comp_face(f))
            .collect();
        (features, faces, bodies)
    }

    /// Whether a displayed dimension holds a count (an integer parameter).
    fn dim_is_count(&self, o: &Obj) -> bool {
        let mut cur = Some(o);
        for _ in 0..6 {
            let Some(c) = cur else { return false };
            if c.class == "moIntegerParameter_c" {
                return true;
            }
            cur = self
                .obj(c.get("handle"))
                .or_else(|| self.obj(c.get("dim")))
                .or_else(|| self.obj(c.get("param")));
        }
        false
    }

    fn fref(&self, o: &Obj) -> Option<FeatureRef> {
        Some(FeatureRef {
            id: o.u("feature")? as u32,
            stamp: o.u("stamp").unwrap_or(0) as u32,
        })
    }

    fn plane(&self, d: &Obj) -> Plane {
        let mut p = Plane {
            origin: d.vec3("origin").unwrap_or_default(),
            normal: d.vec3("normal").unwrap_or([0.0, 0.0, 1.0]),
            rotation: mat(d.list("rot")),
            reference: None,
            offset: None,
        };
        if d.class == "moFaceRefPlnData_c" {
            p.reference = self.obj(d.get("ref")).and_then(|r| match r.class.as_str() {
                "moCompRefPlane_c" => self.fref(r).map(PlaneReference::Plane),
                "moCompFace_c" => self.comp_face(r).map(PlaneReference::Face),
                _ => None,
            });
            p.offset = self.dim(d.get("dim"));
        }
        p
    }

    /// A dimension: a displayed dimension, its handle, the dimension object, the parameter.
    fn dim(&self, v: Option<&Val>) -> Option<Dimension> {
        let mut o = self.obj(v)?;
        for _ in 0..6 {
            match o.class.as_str() {
                "moLengthParameter_c" | "moAngleParameter_c" | "moIntegerParameter_c" => {
                    let value = o.f("value").or_else(|| o.u("value").map(|x| x as f64))?;
                    let name = self
                        .obj(o.get("node"))
                        .and_then(|n| n.s("name"))
                        .unwrap_or("")
                        .to_string();
                    return Some(Dimension { name, value });
                }
                _ => {
                    o = self
                        .obj(o.get("handle"))
                        .or_else(|| self.obj(o.get("dim")))
                        .or_else(|| self.obj(o.get("param")))?;
                }
            }
        }
        None
    }

    fn list_dim(&self, o: &Obj, k: &str) -> Option<Dimension> {
        let l = self.obj(o.get(k))?;
        l.list("items").iter().find_map(|i| self.dim(Some(i)))
    }

    /// The faces or edges in an object list of `moCompEdge_c` / `moCompFace_c`.
    fn comp_edges(&self, o: &Obj, k: &str) -> Vec<TopoName> {
        let Some(l) = self.obj(o.get(k)) else {
            return Vec::new();
        };
        l.list("items")
            .iter()
            .filter_map(|i| self.obj(Some(i)))
            .filter_map(|c| self.comp_face(c))
            .collect()
    }

    fn comp_face(&self, c: &Obj) -> Option<TopoName> {
        match c.class.as_str() {
            "moCompEdge_c" => self.topo(self.obj(c.get("edge"))?),
            "moCompFace_c" | "moCompSolidBody_c" => self.topo(self.obj(c.get("face"))?),
            "moFaceRef_c" | "moEdgeRef_c" | "moVertexRef_c" => self.topo(c),
            "moCompVertex_c" => self.topo(self.obj(c.get("vertex"))?),
            "moPLineSurfIdRep_c" => Some(TopoName {
                kind: 6,
                tag: 0,
                chains: vec![self.chain(c)],
            }),
            _ => None,
        }
    }

    fn topo(&self, r: &Obj) -> Option<TopoName> {
        let chains = if r.class == "moFaceRef_c" || r.class == "moVertexRef_c" {
            r.list("reps")
                .iter()
                .filter_map(|x| self.obj(Some(x)))
                .map(|x| self.chain(x))
                .collect()
        } else if r.class == "moEdgeRef_c" {
            self.obj(r.get("rep"))
                .map(|x| vec![self.chain(x)])
                .unwrap_or_default()
        } else {
            return None;
        };
        Some(TopoName {
            kind: r.u("kind").unwrap_or(0) as u32,
            tag: r.u("tag").unwrap_or(0) as u32,
            chains,
        })
    }

    /// A representation and the chain of children under it.
    fn chain(&self, first: &Obj) -> Vec<SurfId> {
        let mut out = Vec::new();
        let mut cur = Some(first);
        while let Some(o) = cur {
            if out.len() > 64 {
                break;
            }
            out.push(self.surf(o));
            cur = match o.class.as_str() {
                "moCirPatternSurfIdRep2_c"
                | "moCirPatternSurfIdRep_c"
                | "moLPatternSurfIdRep_c"
                | "moMirPatternSurfIdRep_c" => None,
                _ => self.obj(o.get("child")),
            };
        }
        out
    }

    fn surf(&self, o: &Obj) -> SurfId {
        let feature = self.obj(o.get("fr")).and_then(|f| self.fref(f));
        let u = |k: &str| o.u(k).unwrap_or(0) as u32;
        let how = match o.class.as_str() {
            "moFromSktEntSurfIdRep_c" => SurfHow::FromSketchEntity {
                entity: u("entity"),
            },
            "moFromSktEnt3IntSurfIdRep_c" => {
                let l = o.list("ints");
                let i = |k: usize| l.get(k).and_then(Val::as_i64).unwrap_or(0) as i32;
                SurfHow::FromSketchEntity3 {
                    ints: [i(0), i(1), i(2)],
                }
            }
            "moEndFaceSurfIdRep_c" => SurfHow::EndFace { end: u("end") },
            "moEndFace3IntSurfIdRep_c" => SurfHow::EndFace3 {
                end: u("end"),
                b: u("b"),
                c: o.i("c").unwrap_or(0) as i32,
            },
            "moFilletSurfIdRep_c" => SurfHow::Fillet { a: u("a") },
            "moSimpleSurfIdRep_c" => SurfHow::Simple { a: u("a") },
            "moCirPatternSurfIdRep2_c"
            | "moCirPatternSurfIdRep_c"
            | "moLPatternSurfIdRep_c"
            | "moMirPatternSurfIdRep_c" => SurfHow::PatternInstance {
                seed: self
                    .obj(o.get("child"))
                    .map(|c| self.chain(c))
                    .unwrap_or_default(),
            },
            "moSegmRightTrimEdgeIdRep_c" | "moSegmLeftTrimEdgeIdRep_c" => SurfHow::TrimmedSegment {
                entity: u("entity"),
                right: o.class.starts_with("moSegmRight"),
            },
            "moSurfaceIdRep_c" | "moPLineSurfIdRep_c" | "moPLineProjIdRep_c" => {
                SurfHow::Composite {
                    items: o
                        .list("items")
                        .iter()
                        .filter_map(|i| self.obj(Some(i)))
                        .map(|i| self.chain(i))
                        .collect(),
                    edges: o
                        .list("edges")
                        .iter()
                        .filter_map(|e| self.obj(Some(e)))
                        .filter_map(|e| self.topo(e))
                        .collect(),
                }
            }
            c => SurfHow::Other {
                class: c.to_string(),
            },
        };
        SurfId { feature, how }
    }

    fn handle(&self, v: &Val) -> Option<SkEntity> {
        let h = self.obj(Some(v))?;
        let id = h.u("id")?;
        Some(match h.class.as_str() {
            "sgPointHandle" => SkEntity::Point(id as usize),
            "sgLineHandle" => SkEntity::Line(id as usize),
            "sgArcHandle" => SkEntity::Arc(id as usize),
            _ => SkEntity::Other(id as u32),
        })
    }

    /// The outside geometry behind a sketch entity's attribute object (`sgExtEnt_c` →
    /// `moSketchExtRef_w` → the entity).
    fn external(&self, v: &Val) -> Option<External> {
        let e = self.obj(Some(v))?;
        let r = if e.class == "sgExtEnt_c" {
            self.obj(e.get("ref"))?
        } else {
            e
        };
        let mut x = self.external_of(r.get("ent"))?;
        if let External::SketchEntity { name, .. } = &mut x {
            *name = r.s("name").map(str::to_string).or_else(|| {
                self.obj(r.get("backup"))
                    .and_then(|b| b.s("name"))
                    .map(str::to_string)
            });
        }
        Some(x)
    }

    fn external_of(&self, v: Option<&Val>) -> Option<External> {
        let ent = self.obj(v)?;
        Some(match ent.class.as_str() {
            "moCompSketchEntHandle_c" => External::SketchEntity {
                feature: self.fref(ent)?,
                entity: ent.get("handle").and_then(|h| self.handle(h)),
                name: None,
            },
            "moCompEdge_c" | "moCompFace_c" => match self.comp_face(ent) {
                Some(t) => External::Edge(t),
                None => External::Other {
                    class: ent.class.clone(),
                },
            },
            // an edge named by its chain alone (a line reference to a sketch-made edge)
            c if c.ends_with("IdRep_c") => External::Edge(TopoName {
                kind: 4,
                tag: 0,
                chains: vec![self.chain(ent)],
            }),
            c => External::Other {
                class: c.to_string(),
            },
        })
    }

    /// The contours a contour chooser written in `o`'s bytes picks: each the curves its edges
    /// name (their `moSegm…EdgeIdRep_c` entities: an edge's curve and the two it meets), else
    /// the curve of the first "from sketch entity" of their name; each once, as first named.
    fn contours_in(&self, o: &Obj) -> Vec<Vec<u32>> {
        // the sketch the contours are of: the profile's (through a reused one's), or that of a
        // profile written inside this feature; its curves' ids to their identifiers
        let profile = if o.class == "moProfileFeature_c" {
            Some(o)
        } else {
            self.a
                .objects
                .iter()
                .find(|p| p.class == "moProfileFeature_c" && o.at < p.at && p.at < o.end)
        };
        let sketch = profile
            .and_then(|p| self.obj(p.get("sketch")))
            .and_then(|s| {
                if s.class == "moProfileFeature_c" {
                    self.obj(s.get("sketch"))
                } else {
                    Some(s)
                }
            });
        let chooser = self
            .a
            .objects
            .iter()
            .find(|c| c.class == "moContourChooser_c" && o.at <= c.at && c.at < o.end);
        // (no chooser in the feature, as in a 2020 part: its profile's (a child of the
        // feature), kept with the profile; for a feature only, not for the sketch's regions)
        let kept = || {
            if o.class == "moProfileFeature_c" {
                return None;
            }
            let p = o
                .list("children")
                .iter()
                .filter_map(|c| self.obj(Some(c)))
                .find(|c| c.class == "moProfileFeature_c")?;
            let c = p
                .list("chooser")
                .iter()
                .filter_map(|c| self.obj(Some(c)))
                .find(|c| c.class == "moContourChooser_c")?;
            let l = c.list("contours");
            (!l.is_empty()).then(|| (l.to_vec(), self.obj(p.get("sketch"))))
        };
        let (contours, sketch) = match chooser {
            Some(c) => (c.list("contours").to_vec(), sketch),
            None => match kept() {
                Some((l, s)) => (l, s),
                None => return Vec::new(),
            },
        };
        let curve_of: std::collections::HashMap<i64, u32> = sketch
            .map(|s| {
                ["lines", "arcs"]
                    .iter()
                    .flat_map(|k| s.list(k))
                    .filter_map(|l| {
                        let l = l.as_list();
                        Some((l.get(1)?.as_i64()?, l.first()?.as_u64()? as u32))
                    })
                    .collect()
            })
            .unwrap_or_default();
        contours
            .iter()
            .filter_map(|k| self.obj(Some(k)))
            .map(|k| {
                k.list("edges")
                    .iter()
                    .filter_map(|e| self.obj(Some(e)))
                    .flat_map(|e| {
                        // a sketch segment's edge: its trimmed-segment reps name its curve and
                        // the two it meets (not in a fixed order): the contour is all of them
                        let segm: Vec<u32> = e
                            .list("more_reps")
                            .iter()
                            .filter_map(|r| self.obj(Some(r)))
                            .filter(|r| {
                                r.class.starts_with("moSegm") && r.class.ends_with("EdgeIdRep_c")
                            })
                            .filter_map(|r| r.u("entity"))
                            .map(|x| x as u32)
                            .collect();
                        if !segm.is_empty() {
                            return segm;
                        }
                        // a "from sketch entity" names the curve by its id
                        self.comp_face(e)
                            .and_then(|t| {
                                t.chains.iter().flatten().find_map(|s| match &s.how {
                                    SurfHow::FromSketchEntity { entity } => {
                                        Some(i64::from(*entity))
                                    }
                                    SurfHow::FromSketchEntity3 { ints } if ints[0] >= 0 => {
                                        Some(i64::from(ints[0]))
                                    }
                                    _ => None,
                                })
                            })
                            .and_then(|id| curve_of.get(&id).copied())
                            .into_iter()
                            .collect()
                    })
                    .fold(Vec::new(), |mut v, c| {
                        if !v.contains(&c) {
                            v.push(c);
                        }
                        v
                    })
            })
            .filter(|c| !c.is_empty())
            .collect()
    }

    fn sketch(&self, s: &Obj) -> Sketch {
        let points = s
            .list("points")
            .iter()
            .map(|p| {
                let l = p.as_list();
                let g = |k: usize| l.get(k);
                SkPoint {
                    id: g(0).and_then(Val::as_u64).unwrap_or(0) as u32,
                    external: g(1).and_then(|v| self.external(v)),
                    kind: g(2).and_then(Val::as_u64).unwrap_or(0) as u16,
                    x: g(3).and_then(Val::as_f64).unwrap_or(0.0),
                    y: g(4).and_then(Val::as_f64).unwrap_or(0.0),
                    flags: g(5).and_then(Val::as_u64).unwrap_or(0) as u16,
                }
            })
            .collect();
        let seg = |v: &Val| {
            let l = v.as_list();
            let n = |k: usize| l.get(k).and_then(Val::as_i64).unwrap_or(0);
            (
                n(1) as i32,
                l.get(2).and_then(|x| self.external(x)),
                n(3) as usize,
                n(4) as usize,
                n(5) == 0,
                n(8) as usize,
            )
        };
        let lines = s
            .list("lines")
            .iter()
            .map(|v| {
                let (id, external, start, end, construction, _) = seg(v);
                SkLine {
                    id,
                    curve: v.as_list().first().and_then(Val::as_u64).unwrap_or(0) as u32,
                    start,
                    end,
                    construction,
                    external,
                }
            })
            .collect();
        let arcs = s
            .list("arcs")
            .iter()
            .map(|v| {
                let (id, external, start, end, construction, centre) = seg(v);
                SkArc {
                    id,
                    curve: v.as_list().first().and_then(Val::as_u64).unwrap_or(0) as u32,
                    start,
                    end,
                    centre,
                    construction,
                    external,
                }
            })
            .collect();
        let relations = s
            .list("relations")
            .iter()
            .map(|r| {
                let l = r.as_list();
                Relation {
                    kind: l.first().and_then(Val::as_u64).unwrap_or(0) as u32,
                    entities: l[1..].iter().filter_map(|h| self.handle(h)).collect(),
                }
            })
            .collect();
        let dimensions = s
            .list("dims")
            .iter()
            .filter_map(|d| self.obj(Some(d)))
            .map(|d| SkDimension {
                class: d.class.clone(),
                dimension: self.dim(d.get("param")),
                entities: d.list("h").iter().filter_map(|h| self.handle(h)).collect(),
            })
            .collect();
        let regions = self
            .obj(s.get("regions"))
            .map(|l| {
                l.list("items")
                    .iter()
                    .filter_map(|r| self.obj(Some(r)))
                    .filter_map(|r| self.obj(r.get("edges")))
                    .map(|e| {
                        e.list("items")
                            .iter()
                            .filter_map(|h| self.handle(h))
                            .collect()
                    })
                    .collect()
            })
            .unwrap_or_default();
        // the hidden plane (a `moRefPlane_c` of id −1) and its data
        let face_plane = (s.u("on_plane") == Some(0))
            .then(|| self.obj(s.get("face_plane")))
            .flatten()
            .and_then(|f| {
                if f.class == "moRefPlane_c" {
                    self.obj(f.get("data"))
                } else {
                    Some(f)
                }
            })
            .filter(|f| f.vec3("origin").is_some() && f.vec3("normal").is_some());
        let plane = if s.u("on_plane") == Some(0) {
            SketchPlane::Face
        } else {
            match self.obj(s.get("plane")).and_then(|p| self.fref(p)) {
                Some(f) => SketchPlane::Plane(f),
                None => SketchPlane::Unknown,
            }
        };
        Sketch {
            plane,
            rotation: mat(s.list("rot")),
            // (a placement read from the wrong bytes is no position a part has: not read)
            offset: s
                .vec3("offset")
                .filter(|o| o.iter().all(|v| v.is_finite() && v.abs() < 100.0)),
            points,
            lines,
            arcs,
            relations,
            dimensions,
            regions,
            axis: s.get("axis").and_then(|h| self.handle(h)),
            face_parasolid: s.get("face_parasolid").map(|b| b.as_bytes().to_vec()),
            scanned: false,
            contours: Vec::new(),
            // a sketch on a face: the face's plane as its hidden plane gives it (model space)
            origin: face_plane.and_then(|f| f.vec3("origin")),
            normal: face_plane.and_then(|f| f.vec3("normal")),
            patterns: s
                .list("patterns")
                .iter()
                .map(|p| {
                    let l = p.as_list();
                    let h = |k: usize| l.get(k).and_then(|v| self.handle(v));
                    SkPattern {
                        kind: SkPatternKind::Circular { centre: h(5) },
                        entities: (2..5).filter_map(h).collect(),
                        count: l
                            .get(6)
                            .and_then(|d| self.obj(Some(d)))
                            .and_then(|d| self.dim(d.get("param")))
                            .map(|d| d.value.round() as u32),
                    }
                })
                .collect(),
        }
    }

    fn extrude(&self, o: &Obj) -> Extrude {
        let spec = self.obj(o.get("end_spec"));
        let raw = spec
            .and_then(|s| s.get("x0"))
            .map(|b| b.as_bytes().to_vec())
            .unwrap_or_default();
        let u16_at = |at: usize| {
            raw.get(at..at + 2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .unwrap_or(0)
        };
        Extrude {
            // The node flags tell: every cut has bits 0x8a (flags 0x…1ca against 0x…140 for a
            // boss), in 2011 and 2022. `op` doesn't (102 is any feature acting on an existing
            // body: C20's merging Boss-Extrude2 is a moICE_c with op 102, like the cuts).
            cut: is_cut(o) || o.class == "moCut_c",
            sketch: None,
            end: u16_at(16),
            end2: u16_at(20),
            from_face: self
                .obj(o.get("from"))
                .and_then(|f| self.obj(f.get("face")))
                .and_then(|w| self.obj(w.get("ent")).or(Some(w)))
                .and_then(|c| self.comp_face(c)),
            reversed: raw.get(10).is_some_and(|&b| b != 0),
            both_directions: raw.get(2) == Some(&0),
            depth: spec.and_then(|s| self.dim(s.get("dim"))),
            depth2: spec.and_then(|s| self.dim(s.get("dim2"))),
            scope: o
                .list("scope")
                .iter()
                .filter_map(|b| self.obj(Some(b)))
                .filter_map(|b| self.comp_face(b))
                .collect(),
            end_raw: raw,
            end_unknown: false,
            contours: self.contours_in(o),
        }
    }

    fn revolve(&self, o: &Obj) -> Revolve {
        let spec = self.obj(o.get("end_spec"));
        Revolve {
            cut: o.class == "moRevCut_c" || is_cut(o),
            sketch: None,
            axis: self
                .obj(o.get("axis"))
                .and_then(|x| self.external_of(x.get("ent"))),
            angle: spec.and_then(|s| self.dim(s.get("dim"))),
            angle2: spec.and_then(|s| self.dim(s.get("dim2"))),
            end_raw: spec
                .and_then(|s| s.get("x0"))
                .map(|b| b.as_bytes().to_vec())
                .unwrap_or_default(),
        }
    }
}

impl Feature {
    /// Whether the feature is suppressed in its configuration ([`Feature::suppressed`]).
    pub fn is_suppressed(&self) -> bool {
        self.suppressed
    }
}
