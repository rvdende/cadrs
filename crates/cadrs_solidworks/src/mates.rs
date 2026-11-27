//! A SolidWorks assembly's mates, replayed as cadrs mates.
//!
//! SolidWorks mates are single constraints (two faces coincident, two cylinders concentric …);
//! cadrs's, like Onshape's, are joints between two mate connectors (Revolute, Slider,
//! Cylindrical …). The replay works per pair of instances:
//!
//! 1. Each mate's references are found as faces of the placed instances: its candidate surfaces
//!    ([`cadrs_sldprt::mates::Mate::surfaces`], in assembly space) that lie on a face of an
//!    instance and that, paired with one on another instance, hold the mate as SolidWorks
//!    solved it (coincident planes, coaxial cylinders …). The names the mate gives its
//!    components only break ties: they can be stale.
//! 2. The mates between the same two instances are taken together: each constrains the motion
//!    of the second instance against the first (a twist `(ω, v)`), and what motion is left (the
//!    null space of those rows) is the joint: none Fastened, a turn Revolute, a slide Slider,
//!    both about one axis Cylindrical, a plane's Planar, a point's Ball …
//! 3. The joint becomes a cadrs mate with both connectors at the same frame where the instances
//!    are, so solving keeps every instance where SolidWorks placed it. Limit mates become the
//!    joint's limits.
//!
//! A mate to the assembly's own geometry (its origin, planes) fixes its instance.

use std::collections::{BTreeMap, HashMap};

use cadrs_core::assembly::commands::{AddMateFeature, SetInstancesFixed};
use cadrs_core::assembly::connector::{ConnectorFrame, MateConnector};
use cadrs_core::assembly::mate::{Mate, MateFeature, MateId, MateKind, MateLimits, MateType};
use cadrs_core::assembly::{InstanceId, Pose};
use cadrs_core::ids::ElementId;
use cadrs_sldprt::mates::{Mate as SwMate, MateType as SwType, Surface};
use nalgebra::{DMatrix, Vector3};

use crate::Studio;
use crate::report::ImportReport;

type V3 = [f64; 3];

/// An instance as placed: what the mates are matched against.
#[derive(Debug, Clone)]
pub struct Placed {
    pub id: InstanceId,
    /// Its Part Studio (for its faces).
    pub studio: ElementId,
    pub pose: Pose,
    /// Its component name (`Fitting^On&Off Switch`) and number (the `2` of `Fitting-2`).
    pub name: String,
    pub number: u32,
}

/// A face of a placed instance, in assembly space (mm).
#[derive(Debug, Clone, Copy)]
enum Face {
    Plane { point: V3, normal: V3 },
    Cylinder { point: V3, axis: V3, radius: f64 },
}

/// A constraint between two instances, as found: its kind and its geometry on each side.
#[derive(Debug, Clone)]
struct Found {
    mate: usize,
    a: usize,
    b: usize,
    fa: Face,
    fb: Face,
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> V3 {
    let n = norm(a).max(1e-300);
    [a[0] / n, a[1] / n, a[2] / n]
}
fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// A SolidWorks point (metres, +Y up) in cadrs's space (mm, +Z up).
fn pt(p: V3) -> V3 {
    crate::replay::to_cadrs(p)
}
fn dir(d: V3) -> V3 {
    crate::replay::dir_to_cadrs(d)
}

fn face_of(s: &Surface) -> Face {
    match *s {
        Surface::Plane { point, normal } => Face::Plane {
            point: pt(point),
            normal: dir(normal),
        },
        Surface::Cylinder {
            point,
            axis,
            radius,
        } => Face::Cylinder {
            point: pt(point),
            axis: dir(axis),
            radius: radius * 1000.0,
        },
    }
}

/// Positions within this (mm) and directions within this count as the same.
const TOL: f64 = 1e-3;
const ANG: f64 = 1e-6;

fn same_plane(p: V3, n: V3, q: V3, m: V3) -> bool {
    dot(n, m).abs() > 1.0 - ANG && dot(sub(q, p), n).abs() < TOL
}

fn same_axis(p: V3, a: V3, q: V3, b: V3) -> bool {
    dot(a, b).abs() > 1.0 - ANG && norm(cross(sub(q, p), a)) < TOL
}

/// The faces of each placed instance, in assembly space.
fn faces(s: &Studio, placed: &[Placed]) -> Vec<Vec<Face>> {
    let mut by_studio: HashMap<ElementId, Vec<Face>> = HashMap::new();
    placed
        .iter()
        .map(|p| {
            if p.id == InstanceId::ORIGIN {
                // The assembly's own planes (Front, Top, Right) through its origin.
                return [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]]
                    .into_iter()
                    .map(|n| Face::Plane {
                        point: [0.0; 3],
                        normal: n,
                    })
                    .collect();
            }
            let local = by_studio
                .entry(p.studio)
                .or_insert_with(|| {
                    let mut out = Vec::new();
                    for part in s.parts(p.studio) {
                        for f in &part.solid.faces {
                            if let Some(pl) = f.plane {
                                out.push(Face::Plane {
                                    point: pl.origin,
                                    normal: pl.normal(),
                                });
                            }
                            if let (Some((o, a)), Some(r)) = (f.axis, f.radius) {
                                out.push(Face::Cylinder {
                                    point: o,
                                    axis: a,
                                    radius: r,
                                });
                            }
                        }
                    }
                    out
                })
                .clone();
            local
                .into_iter()
                .map(|f| match f {
                    Face::Plane { point, normal } => Face::Plane {
                        point: p.pose.apply(point),
                        normal: p.pose.rotate(normal),
                    },
                    Face::Cylinder {
                        point,
                        axis,
                        radius,
                    } => Face::Cylinder {
                        point: p.pose.apply(point),
                        axis: p.pose.rotate(axis),
                        radius,
                    },
                })
                .collect()
        })
        .collect()
}

/// Whether surface `s` lies on one of `faces`.
fn on(s: &Face, faces: &[Face]) -> bool {
    faces.iter().any(|f| match (s, f) {
        (
            Face::Plane { point, normal },
            Face::Plane {
                point: q,
                normal: m,
            },
        ) => same_plane(*point, *normal, *q, *m),
        (
            Face::Cylinder {
                point,
                axis,
                radius,
            },
            Face::Cylinder {
                point: q,
                axis: b,
                radius: r,
            },
        ) => same_axis(*point, *axis, *q, *b) && (radius - r).abs() < TOL,
        _ => false,
    })
}

/// Whether faces `a` (one instance) and `b` (the other) hold mate `m` as placed.
fn holds(m: &SwMate, a: &Face, b: &Face) -> bool {
    match (&m.kind, a, b) {
        (
            SwType::Coincident | SwType::Distance,
            Face::Plane {
                point: p,
                normal: n,
            },
            Face::Plane {
                point: q,
                normal: k,
            },
        ) => {
            let d = dot(sub(*q, *p), *n).abs();
            let want = match m.kind {
                SwType::Distance => m.value.unwrap_or(0.0) * 1000.0,
                _ => 0.0,
            };
            dot(*n, *k).abs() > 1.0 - ANG && (d - want).abs() < TOL
        }
        (
            SwType::Concentric,
            Face::Cylinder {
                point: p, axis: a, ..
            },
            Face::Cylinder {
                point: q, axis: b, ..
            },
        ) => same_axis(*p, *a, *q, *b),
        (
            SwType::Coincident,
            Face::Cylinder {
                point: p, axis: a, ..
            },
            Face::Cylinder {
                point: q, axis: b, ..
            },
        ) => same_axis(*p, *a, *q, *b),
        (SwType::Parallel, Face::Plane { normal: n, .. }, Face::Plane { normal: k, .. }) => {
            dot(*n, *k).abs() > 1.0 - ANG
        }
        (SwType::Parallel, Face::Cylinder { axis: n, .. }, Face::Cylinder { axis: k, .. }) => {
            dot(*n, *k).abs() > 1.0 - ANG
        }
        (SwType::Perpendicular, Face::Plane { normal: n, .. }, Face::Plane { normal: k, .. }) => {
            dot(*n, *k).abs() < ANG
        }
        (
            SwType::LimitDistance,
            Face::Plane {
                point: p,
                normal: n,
            },
            Face::Plane {
                point: q,
                normal: k,
            },
        ) => {
            // Parallel, as far apart as the limit allows.
            let d = dot(sub(*q, *p), *n).abs();
            dot(*n, *k).abs() > 1.0 - ANG
                && m.range()
                    .is_none_or(|(lo, hi)| d > lo * 1000.0 - TOL && d < hi * 1000.0 + TOL)
        }
        (SwType::LimitAngle, Face::Plane { .. }, Face::Plane { .. }) => true,
        _ => false,
    }
}

/// How well an instance matches a component name a mate gives (`Fitting-2`, `Copy of Body^…-1`).
fn name_score(p: &Placed, comp: &str) -> u32 {
    let base = |s: &str| {
        let s = s.trim_start_matches("Copy of ");
        s.split('^').next().unwrap_or(s).trim().to_lowercase()
    };
    let (name, number) = match comp.rsplit_once('-') {
        Some((n, k)) if k.chars().all(|c| c.is_ascii_digit()) => (n, k.parse().ok()),
        _ => (comp, None),
    };
    let mut score = 0;
    if base(name) == base(&p.name) {
        score += 2;
        if number == Some(p.number) {
            score += 1;
        }
    }
    score
}

/// Replays `mates` between the instances `placed` of assembly `el`.
pub fn replay(
    s: &mut Studio,
    el: ElementId,
    mates: &[SwMate],
    placed: &[Placed],
    report: &mut ImportReport,
) {
    if mates.is_empty() || placed.is_empty() {
        return;
    }
    // The assembly itself, for mates to its planes: last, fixed.
    let mut all = placed.to_vec();
    all.push(Placed {
        id: InstanceId::ORIGIN,
        studio: ElementId::from_u128(0),
        pose: Pose::IDENTITY,
        name: String::new(),
        number: 0,
    });
    let origin = all.len() - 1;
    let placed = &all[..];
    let faces = faces(s, placed);
    let mut found: Vec<Found> = Vec::new();
    let mut grounded: Vec<usize> = Vec::new();
    let mut lost = Vec::new();
    let suppressed = mates.iter().filter(|m| m.suppressed).count();
    if suppressed > 0 {
        report
            .notes
            .push(format!("{suppressed} suppressed mates left out"));
    }
    for (mi, m) in mates.iter().enumerate() {
        if m.suppressed {
            continue;
        }
        // A coincident of a component's origin with the assembly's: that instance is fixed.
        if matches!(m.kind, SwType::Coordinate)
            || (m.components.len() == 1 && !m.origins.is_empty())
        {
            let best = placed
                .iter()
                .enumerate()
                .max_by_key(|(_, p)| {
                    m.components
                        .iter()
                        .map(|c| name_score(p, c))
                        .max()
                        .unwrap_or(0)
                })
                .filter(|(_, p)| m.components.iter().any(|c| name_score(p, c) > 0));
            match best {
                Some((i, _)) => grounded.push(i),
                None => lost.push(format!("{}: its component was not found", m.name)),
            }
            continue;
        }
        if matches!(
            m.kind,
            SwType::Other(_) | SwType::Tangent | SwType::Gear | SwType::Symmetric
        ) {
            lost.push(format!("{} ({:?}) is not replayed yet", m.name, m.kind));
            continue;
        }
        let cand: Vec<Face> = m.surfaces.iter().map(face_of).collect();
        // Where each candidate lies.
        let on_inst: Vec<Vec<usize>> = cand
            .iter()
            .map(|c| (0..placed.len()).filter(|&i| on(c, &faces[i])).collect())
            .collect();
        if std::env::var_os("CADRS_SW_MATES_DEBUG").is_some() {
            eprintln!("{} {:?}:", m.name, m.kind);
            for (c, on) in cand.iter().zip(&on_inst) {
                eprintln!("    {c:?} on {on:?}");
            }
        }
        if m.kind == SwType::Width {
            match width(m, &cand, &on_inst, placed, mi) {
                Some(f) => found.push(f),
                None => lost.push(format!(
                    "{}: its faces were not found on the instances",
                    m.name
                )),
            }
            continue;
        }
        let mut best: Option<(u32, Found)> = None;
        for (x, fa) in cand.iter().enumerate() {
            for (y, fb) in cand.iter().enumerate() {
                if x == y || !holds(m, fa, fb) {
                    continue;
                }
                for &a in &on_inst[x] {
                    for &b in &on_inst[y] {
                        // The assembly's planes only for a mate naming one component.
                        if a == b || ((a == origin || b == origin) && m.components.len() > 1) {
                            continue;
                        }
                        let score = m
                            .components
                            .first()
                            .map_or(0, |c| name_score(&placed[a], c))
                            + m.components.get(1).map_or(0, |c| name_score(&placed[b], c))
                            + 1;
                        if best.as_ref().is_none_or(|(s, _)| score > *s) {
                            best = Some((
                                score,
                                Found {
                                    mate: mi,
                                    a,
                                    b,
                                    fa: *fa,
                                    fb: *fb,
                                },
                            ));
                        }
                    }
                }
            }
        }
        match best {
            Some((_, f)) => found.push(f),
            None => lost.push(format!(
                "{}: its faces were not found on the instances",
                m.name
            )),
        }
    }

    // The joints, per pair of instances (first in the assembly's order as the base).
    let mut pairs: BTreeMap<(usize, usize), Vec<Found>> = BTreeMap::new();
    for f in found {
        let (a, b) = (f.a.min(f.b), f.a.max(f.b));
        let f = if f.a == a {
            f
        } else {
            Found {
                a,
                b,
                fa: f.fb,
                fb: f.fa,
                ..f
            }
        };
        pairs.entry((a, b)).or_default().push(f);
    }
    let mut mated: Vec<usize> = Vec::new();
    for ((a, b), list) in &pairs {
        match joint(mates, list) {
            Ok(j) => {
                let names: Vec<&str> = list.iter().map(|f| mates[f.mate].name.as_str()).collect();
                let pa = &placed[*a];
                let pb = &placed[*b];
                let ca = MateConnector::at(pa.id, j.frame.moved(&pa.pose.inverse()));
                let cb = MateConnector::at(pb.id, j.frame.moved(&pb.pose.inverse()));
                let mut mate = Mate::new(j.kind, ca, cb);
                mate.limits = j.limits;
                let feature =
                    MateFeature::new(MateId::new(), names.join(" + "), MateKind::Mate(mate));
                match s.run(&AddMateFeature {
                    element: el,
                    feature,
                    poses: Vec::new(),
                }) {
                    Ok(()) => {
                        mated.extend([*a, *b]);
                        for n in j.notes {
                            report.notes.push(format!("{}: {n}", names.join(" + ")));
                        }
                    }
                    Err(e) => lost.push(format!("{}: {e}", names.join(" + "))),
                }
            }
            Err(e) => {
                let names: Vec<&str> = list.iter().map(|f| mates[f.mate].name.as_str()).collect();
                lost.push(format!("{}: {e}", names.join(" + ")));
            }
        }
    }
    report.notes.extend(lost);

    // Fixed: the grounded instances and, in each group of mated instances with none, its first;
    // the rest of the mated ones move.
    let mut group: Vec<usize> = (0..placed.len()).collect();
    fn root(g: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while g[r] != r {
            r = g[r];
        }
        g[i] = r;
        r
    }
    for (a, b) in pairs.keys() {
        let (ra, rb) = (root(&mut group, *a), root(&mut group, *b));
        if ra != rb {
            group[ra.max(rb)] = ra.min(rb);
        }
    }
    let mut anchored: std::collections::HashSet<usize> = Default::default();
    // The assembly's origin, and its first instance (SolidWorks fixes the first component).
    grounded.extend([origin, 0]);
    for &g in &grounded {
        let r = root(&mut group, g);
        anchored.insert(r);
    }
    let mut free = Vec::new();
    for (i, p) in placed.iter().enumerate() {
        if !mated.contains(&i) || grounded.contains(&i) || i == origin {
            continue;
        }
        // The group's first instance stays fixed.
        if anchored.insert(root(&mut group, i)) {
            continue;
        }
        free.push(p.id);
    }
    if !free.is_empty() {
        let _ = s.run(&SetInstancesFixed {
            element: el,
            instances: free,
            fixed: false,
        });
    }
}

/// A width mate: two parallel faces of one instance (the width) and two of another (the tab),
/// their middle planes the same as placed. Found as the two middle planes, coincident.
fn width(
    m: &SwMate,
    cand: &[Face],
    on_inst: &[Vec<usize>],
    placed: &[Placed],
    mi: usize,
) -> Option<Found> {
    let planes: Vec<(usize, V3, V3)> = cand
        .iter()
        .enumerate()
        .filter_map(|(i, c)| match c {
            Face::Plane { point, normal } => Some((i, *point, *normal)),
            _ => None,
        })
        .collect();
    // Pairs of distinct parallel planes on one instance: (instance, middle point, normal, gap).
    let mut pairs: Vec<(usize, V3, V3, f64)> = Vec::new();
    for (x, (i, p, n)) in planes.iter().enumerate() {
        for (j, q, k) in planes.iter().skip(x + 1) {
            let gap = dot(sub(*q, *p), *n).abs();
            if dot(*n, *k).abs() < 1.0 - ANG || gap < TOL {
                continue;
            }
            for &a in &on_inst[*i] {
                if on_inst[*j].contains(&a) {
                    let mid = scale([p[0] + q[0], p[1] + q[1], p[2] + q[2]], 0.5);
                    pairs.push((a, mid, *n, gap));
                }
            }
        }
    }
    let mut best: Option<(u32, Found)> = None;
    for (x, (a, pa, na, ga)) in pairs.iter().enumerate() {
        for (b, pb, nb, gb) in pairs.iter().skip(x + 1) {
            if a == b || dot(*na, *nb).abs() < 1.0 - ANG || dot(sub(*pb, *pa), *na).abs() > TOL {
                continue;
            }
            // The width is the wider pair.
            let (wa, wb) = if ga >= gb { (*a, *b) } else { (*b, *a) };
            let score = m
                .components
                .first()
                .map_or(0, |c| name_score(&placed[wa], c))
                + m.components
                    .get(1)
                    .map_or(0, |c| name_score(&placed[wb], c))
                + 1;
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((
                    score,
                    Found {
                        mate: mi,
                        a: *a,
                        b: *b,
                        fa: Face::Plane {
                            point: *pa,
                            normal: *na,
                        },
                        fb: Face::Plane {
                            point: *pb,
                            normal: *nb,
                        },
                    },
                ));
            }
        }
    }
    best.map(|(_, f)| f)
}

/// A joint between two instances.
struct Joint {
    kind: MateType,
    frame: ConnectorFrame,
    limits: Option<MateLimits>,
    notes: Vec<String>,
}

/// The joint the constraints `list` (between the same two instances) leave.
fn joint(mates: &[SwMate], list: &[Found]) -> Result<Joint, String> {
    // Rows r with r · (ω, v) = 0 for the second instance's twist against the first's (the
    // velocity of a point p is v + ω × p). Lengths in metres to keep the rows balanced.
    let mut rows: Vec<[f64; 6]> = Vec::new();
    let m = |p: V3| scale(p, 1e-3);
    let perp = |n: V3| {
        let t = if n[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let t1 = unit(cross(n, t));
        (t1, cross(n, t1))
    };
    let mut anchor: Option<V3> = None;
    for f in list {
        let mate = &mates[f.mate];
        match (&mate.kind, f.fa, f.fb) {
            (
                SwType::Coincident | SwType::Distance | SwType::Width,
                Face::Plane { point, normal },
                Face::Plane { .. },
            ) => {
                let (t1, t2) = perp(normal);
                rows.push([t1[0], t1[1], t1[2], 0.0, 0.0, 0.0]);
                rows.push([t2[0], t2[1], t2[2], 0.0, 0.0, 0.0]);
                let pn = cross(m(point), normal);
                rows.push([pn[0], pn[1], pn[2], normal[0], normal[1], normal[2]]);
                anchor.get_or_insert(point);
            }
            (
                SwType::Concentric | SwType::Coincident,
                Face::Cylinder { point, axis, .. },
                Face::Cylinder { .. },
            ) => {
                let (t1, t2) = perp(axis);
                for t in [t1, t2] {
                    rows.push([t[0], t[1], t[2], 0.0, 0.0, 0.0]);
                    let pt = cross(m(point), t);
                    rows.push([pt[0], pt[1], pt[2], t[0], t[1], t[2]]);
                }
                anchor = Some(point);
            }
            (
                SwType::Parallel,
                Face::Plane { normal, .. } | Face::Cylinder { axis: normal, .. },
                _,
            ) => {
                let (t1, t2) = perp(normal);
                rows.push([t1[0], t1[1], t1[2], 0.0, 0.0, 0.0]);
                rows.push([t2[0], t2[1], t2[2], 0.0, 0.0, 0.0]);
            }
            (
                SwType::Perpendicular,
                Face::Plane { normal: n1, .. },
                Face::Plane { normal: n2, .. },
            ) => {
                let r = cross(n2, n1);
                rows.push([r[0], r[1], r[2], 0.0, 0.0, 0.0]);
            }
            (SwType::Angle, Face::Plane { normal: n1, .. }, Face::Plane { normal: n2, .. }) => {
                let r = cross(n2, n1);
                if norm(r) > 1e-9 {
                    let r = unit(r);
                    rows.push([r[0], r[1], r[2], 0.0, 0.0, 0.0]);
                }
            }
            (SwType::Lock, _, _) => {
                for k in 0..6 {
                    let mut r = [0.0; 6];
                    r[k] = 1.0;
                    rows.push(r);
                }
            }
            _ => {}
        }
    }
    // The motion left: the null space of the rows.
    let free = null_space(&rows);
    let mut notes = Vec::new();
    // Split it into rotation and translation parts.
    let rot: Vec<V3> = free.iter().map(|x| [x[0], x[1], x[2]]).collect();
    let rot_rank = rank3(&rot);
    let (kind, z, origin) = match (free.len(), rot_rank) {
        (0, _) => (MateType::Fastened, [0.0, 0.0, 1.0], anchor),
        (1, 1) => {
            let (w, c) = axis_of(&free[0]);
            (MateType::Revolute, w, Some(c))
        }
        (1, 0) => (
            MateType::Slider,
            unit([free[0][3], free[0][4], free[0][5]]),
            anchor,
        ),
        (2, 1) => {
            // A turn and a slide: along the same axis (Cylindrical) or across it (Pin slot).
            let w = unit(
                rot.iter()
                    .copied()
                    .max_by(|a, b| norm(*a).total_cmp(&norm(*b)))
                    .unwrap(),
            );
            let turn = free
                .iter()
                .max_by(|a, b| norm([a[0], a[1], a[2]]).total_cmp(&norm([b[0], b[1], b[2]])))
                .unwrap();
            let (_, c) = axis_of(turn);
            let slide = translation_free(&free, w);
            if slide.is_some_and(|t| dot(t, w).abs() > 1.0 - 1e-6) || slide.is_none() {
                (MateType::Cylindrical, w, Some(c))
            } else {
                notes.push("a turn and a slide across it: a pin slot".into());
                (MateType::PinSlot, w, Some(c))
            }
        }
        (3, 1) => {
            let w = unit(
                rot.iter()
                    .copied()
                    .max_by(|a, b| norm(*a).total_cmp(&norm(*b)))
                    .unwrap(),
            );
            (MateType::Planar, w, anchor)
        }
        (3, 3) => {
            let c = ball_centre(&free).unwrap_or(anchor.unwrap_or([0.0; 3]));
            (MateType::Ball, [0.0, 0.0, 1.0], Some(c))
        }
        (4, 1) => {
            let w = unit(
                rot.iter()
                    .copied()
                    .max_by(|a, b| norm(*a).total_cmp(&norm(*b)))
                    .unwrap(),
            );
            (MateType::Parallel, w, anchor)
        }
        (2, 0) => {
            notes
                .push("slides in a plane without turning: replayed as planar (it can turn)".into());
            let n = unit(cross(
                [free[0][3], free[0][4], free[0][5]],
                [free[1][3], free[1][4], free[1][5]],
            ));
            (MateType::Planar, n, anchor)
        }
        (6, _) => return Err("its mates leave the instances free".into()),
        (n, r) => {
            return Err(format!(
                "its mates leave {n} degrees of freedom ({r} turns) that no cadrs mate has"
            ));
        }
    };
    let origin = origin.unwrap_or([0.0; 3]);
    let x = {
        let t = if z[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        unit(cross(cross(z, t), z))
    };
    let frame = ConnectorFrame::new(origin, unit(z), x);
    // Limits.
    let mut limits = MateLimits::default();
    let mut any = false;
    for f in list {
        let mate = &mates[f.mate];
        match (&mate.kind, f.fa, f.fb) {
            (
                SwType::LimitDistance,
                Face::Plane {
                    point: p,
                    normal: n,
                },
                Face::Plane { point: q, .. },
            ) => {
                let Some((lo, hi)) = mate.range() else {
                    continue;
                };
                let (lo, hi) = (lo * 1000.0, hi * 1000.0);
                let along = dot(n, frame.z);
                if along.abs() > 1.0 - 1e-6
                    && matches!(
                        kind,
                        MateType::Fastened | MateType::Revolute | MateType::Ball
                    )
                {
                    // Along an axis the joint doesn't slide on: it holds anyway.
                    continue;
                }
                if along.abs() < 1.0 - 1e-6
                    || !matches!(kind, MateType::Slider | MateType::Cylindrical)
                {
                    notes.push(format!(
                        "{}: a limit not along the joint's axis is left out",
                        mate.name
                    ));
                    continue;
                }
                // The distance as placed, and how it changes as the second instance moves +z.
                let d0 = dot(sub(q, p), n);
                let s = if d0 < 0.0 { -along } else { along };
                let d0 = d0.abs();
                let (a, b) = ((lo - d0) / s, (hi - d0) / s);
                limits.z = Some((a.min(b), a.max(b)));
                any = true;
            }
            (
                SwType::LimitAngle,
                Face::Plane { normal: n1, .. },
                Face::Plane { normal: n2, .. },
            ) => {
                let Some((lo, hi)) = mate.range() else {
                    continue;
                };
                if !matches!(kind, MateType::Revolute | MateType::Cylindrical) {
                    notes.push(format!(
                        "{}: an angle limit without a turn is left out",
                        mate.name
                    ));
                    continue;
                }
                let theta = dot(n1, n2).clamp(-1.0, 1.0).acos();
                if theta < lo - 1e-9 || theta > hi + 1e-9 {
                    notes.push(format!(
                        "{}: its range doesn't hold the placed angle; left out",
                        mate.name
                    ));
                    continue;
                }
                limits.angle = Some((lo - theta, hi - theta));
                any = true;
            }
            _ => {}
        }
    }
    Ok(Joint {
        kind,
        frame,
        limits: any.then_some(limits),
        notes,
    })
}

/// A basis of the null space of `rows` (each a 6-vector).
fn null_space(rows: &[[f64; 6]]) -> Vec<[f64; 6]> {
    if rows.is_empty() {
        return (0..6)
            .map(|k| {
                let mut e = [0.0; 6];
                e[k] = 1.0;
                e
            })
            .collect();
    }
    let n = rows.len().max(6);
    let mut m = DMatrix::<f64>::zeros(n, 6);
    for (i, r) in rows.iter().enumerate() {
        let len = r.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-300);
        for k in 0..6 {
            m[(i, k)] = r[k] / len;
        }
    }
    let svd = m.svd(false, true);
    let vt = svd.v_t.expect("v_t");
    let mut out = Vec::new();
    for (i, sv) in svd.singular_values.iter().enumerate() {
        if *sv < 1e-7 {
            let row = vt.row(i);
            out.push([row[0], row[1], row[2], row[3], row[4], row[5]]);
        }
    }
    out
}

/// The rank of a set of 3-vectors.
fn rank3(v: &[V3]) -> usize {
    if v.is_empty() {
        return 0;
    }
    let mut m = DMatrix::<f64>::zeros(v.len().max(3), 3);
    for (i, x) in v.iter().enumerate() {
        for k in 0..3 {
            m[(i, k)] = x[k];
        }
    }
    m.svd(false, false)
        .singular_values
        .iter()
        .filter(|s| **s > 1e-6)
        .count()
}

/// A twist's axis direction and a point on it (mm).
fn axis_of(t: &[f64; 6]) -> (V3, V3) {
    let w = [t[0], t[1], t[2]];
    let v = [t[3], t[4], t[5]];
    let ww = dot(w, w).max(1e-300);
    // v = −ω × c (+ pitch ω): c = ω × v / |ω|² (metres) → mm.
    let c = scale(cross(w, v), 1000.0 / ww);
    (unit(w), c)
}

/// A pure translation in the span of `free` other than along nothing: its direction, if any.
fn translation_free(free: &[[f64; 6]], w: V3) -> Option<V3> {
    // Combinations with no rotation: solve Σ cᵢ ωᵢ = 0.
    if free.len() < 2 {
        return None;
    }
    let (a, b) = (&free[0], &free[1]);
    let wa = [a[0], a[1], a[2]];
    let wb = [b[0], b[1], b[2]];
    // c_a wa + c_b wb = 0 with both along w.
    let (ka, kb) = (dot(wa, w), dot(wb, w));
    let (ca, cb) = if kb.abs() > ka.abs() {
        (1.0, -ka / kb)
    } else {
        (-kb / ka.max(1e-300), 1.0)
    };
    let t = [
        ca * a[3] + cb * b[3],
        ca * a[4] + cb * b[4],
        ca * a[5] + cb * b[5],
    ];
    (norm(t) > 1e-9).then(|| unit(t))
}

/// The point three turns leave in place.
fn ball_centre(free: &[[f64; 6]]) -> Option<V3> {
    // For each twist v = c × ω, i.e. [ω]ₓᵀ c = v: least squares over all three.
    let mut a = DMatrix::<f64>::zeros(9, 3);
    let mut b = nalgebra::DVector::<f64>::zeros(9);
    for (i, t) in free.iter().enumerate() {
        let w = Vector3::new(t[0], t[1], t[2]);
        // c × w = −w × c: the matrix of c ↦ c × w.
        let m = -w.cross_matrix();
        for r in 0..3 {
            for k in 0..3 {
                a[(3 * i + r, k)] = m[(r, k)];
            }
            b[3 * i + r] = t[3 + r];
        }
    }
    let svd = a.svd(true, true);
    let c = svd.solve(&b, 1e-9).ok()?;
    Some([c[0] * 1000.0, c[1] * 1000.0, c[2] * 1000.0])
}
