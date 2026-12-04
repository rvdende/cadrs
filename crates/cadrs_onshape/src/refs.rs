//! Onshape geometry references (queries) to cadrs references.
//!
//! Onshape names an entity by its history (`query`): what operation made it and from what
//! (sketch entities, other faces). cadrs names faces the same way (`cadrs_kernel::naming`):
//! a cap of a region (the region keyed by its sketch and boundary curves), the side swept by a
//! sketch curve. So a reference is translated by reading what the query says it was made from,
//! mapping Onshape's feature and sketch entity ids to cadrs's, and finding the face in the
//! cadrs model (rebuilt up to the feature that refers to it) with that history.

use std::collections::{BTreeSet, HashMap};

use cadrs_core::document::{FaceRef, RegionRef};
use cadrs_core::ids::{FeatureId, PartId};
use cadrs_core::parts::Part;
use cadrs_kernel::naming::FaceOrigin;
use cadrs_sketch::region::regions_shared;
use cadrs_sketch::{CurveId, Sketch, Vec3};
use serde_json::Value as Json;

use crate::query::{self, Value};
use crate::sketch::SketchMap;

/// A decoded query parameter: the query tree, or for `qSketchRegion(id + "<feature>")`, the
/// whole sketch.
#[derive(Debug, Clone)]
pub enum Pick {
    Query(Value),
    /// Every region of this Onshape sketch feature; with `true` (`qSketchRegion(…, true)`,
    /// "filter inner loops"), only those not inside another region's hole.
    WholeSketch(String, bool),
    /// Only deterministic ids (no query string): not resolvable offline.
    Opaque(Vec<String>),
}

impl Pick {
    /// The default plane this pick is, if it is one (by deterministic id or by query:
    /// `Top.planeOp`, …).
    pub fn default_plane(&self) -> Option<cadrs_sketch::PlaneRef> {
        use cadrs_sketch::PlaneRef;
        let name = match self {
            Pick::Opaque(ids) => match ids.first().map(String::as_str) {
                Some(crate::sketch::TOP_ID) => "Top",
                Some(crate::sketch::FRONT_ID) => "Front",
                Some(crate::sketch::RIGHT_ID) => "Right",
                _ => return None,
            },
            Pick::Query(q) => q
                .get("operationId")
                .and_then(Value::as_str)?
                .strip_suffix(".planeOp")?,
            Pick::WholeSketch(..) => return None,
        };
        match name {
            "Top" => Some(PlaneRef::Top),
            "Front" => Some(PlaneRef::Front),
            "Right" => Some(PlaneRef::Right),
            _ => None,
        }
    }

    /// Whether this pick is the Part Studio's origin.
    pub fn is_origin(&self) -> bool {
        match self {
            Pick::Opaque(ids) => ids.first().map(String::as_str) == Some(crate::sketch::ORIGIN_ID),
            Pick::Query(q) => q
                .get("operationId")
                .and_then(Value::as_str)
                .is_some_and(|o| o.starts_with("Origin.")),
            Pick::WholeSketch(..) => false,
        }
    }
}

/// The picks of a feature parameter.
pub fn picks(param: Option<&Json>) -> Vec<Pick> {
    let Some(p) = param else { return Vec::new() };
    p["queries"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| {
            let ids = q["deterministicIds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Json::as_str)
                .map(String::from)
                .collect();
            let Some(s) = q["queryString"].as_str() else {
                return Pick::Opaque(ids);
            };
            if let Some(i) = s.find("qSketchRegion(id + \"") {
                let rest = &s[i + "qSketchRegion(id + \"".len()..];
                if let Some(end) = rest.find('"') {
                    let outer = rest[end + 1..]
                        .trim_start()
                        .strip_prefix(',')
                        .is_some_and(|r| r.trim_start().starts_with("true"));
                    return Pick::WholeSketch(rest[..end].to_string(), outer);
                }
            }
            if let Some(v) = created_body(s) {
                return Pick::Query(v);
            }
            match query::decode(s) {
                Ok(Some(v)) => Pick::Query(v),
                _ => Pick::Opaque(ids),
            }
        })
        .collect()
}

/// The bodies a feature made, as FeatureScript says it (`qCreatedBy(id + "<feature>",
/// EntityType.BODY)`, or with `makeId("<feature>")`): what a feature written through the API
/// or by a custom feature selects. Read as the query the dialog would have stored.
fn created_body(s: &str) -> Option<Value> {
    let rest = s.split("qCreatedBy(").nth(1)?;
    let (target, kind) = rest.split_once(',')?;
    if !kind.trim_start().starts_with("EntityType.BODY") {
        return None;
    }
    let feature = target.split('"').nth(1)?;
    if !(target.contains("id +") || target.contains("makeId(")) || feature.is_empty() {
        return None;
    }
    query::decode(&format!(
        "query=qCompressed(1.0,\"%B5$QueryM4Sa$entityTypeBa$EntityTypeS4$BODYSb$historyTypeS8$\
         CREATIONSb$operationIdB2$IdA1S{:x}${feature}S9$queryTypeSa$SWEPT_BODY\",id);",
        feature.len()
    ))
    .ok()
    .flatten()
}

/// The Onshape feature id an operation id belongs to (`"FmJm…_0.opExtrude"` → `"FmJm…_0"`).
pub fn op_feature(op: &str) -> &str {
    op.split('.').next().unwrap_or(op)
}

fn op_of(q: &Value) -> Option<&str> {
    q.get("operationId")?.as_str()
}

/// Every sketch entity id of sketch `sketch` the query mentions anywhere.
/// The features whose operations query `q` names anywhere in it (their ids, as
/// [`op_feature`] has them).
pub fn operations(q: &Value, out: &mut BTreeSet<String>) {
    match q {
        Value::Typed(_, v) => operations(v, out),
        Value::Map(m) => {
            for (k, v) in m {
                if k == "operationId"
                    && let Some(op) = v.as_str()
                {
                    out.insert(op_feature(op).to_string());
                }
                operations(v, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| operations(v, out)),
        _ => {}
    }
}

pub fn sketch_entities(q: &Value, sketch: &str, out: &mut BTreeSet<String>) {
    match q {
        Value::Typed(_, v) => sketch_entities(v, sketch, out),
        Value::Map(m) => {
            let is_entity = m
                .iter()
                .any(|(k, v)| k == "queryType" && v.as_str() == Some("SKETCH_ENTITY"));
            if is_entity
                && let (Some(op), Some(id)) = (
                    m.iter()
                        .find(|(k, _)| k == "operationId")
                        .and_then(|(_, v)| v.as_str()),
                    m.iter()
                        .find(|(k, _)| k == "sketchEntityId")
                        .and_then(|(_, v)| v.as_str()),
                )
                && op_feature(op) == sketch
            {
                out.insert(id.to_string());
            }
            for (_, v) in m {
                sketch_entities(v, sketch, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| sketch_entities(v, sketch, out)),
        _ => {}
    }
}

/// Every Onshape sketch feature id the query mentions as a sketch-entity source.
pub fn sketches_in(q: &Value, out: &mut BTreeSet<String>) {
    match q {
        Value::Typed(_, v) => sketches_in(v, out),
        Value::Map(m) => {
            if m.iter()
                .any(|(k, v)| k == "queryType" && v.as_str() == Some("SKETCH_ENTITY"))
                && let Some(op) = m
                    .iter()
                    .find(|(k, _)| k == "operationId")
                    .and_then(|(_, v)| v.as_str())
            {
                out.insert(op_feature(op).to_string());
            }
            for (_, v) in m {
                sketches_in(v, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| sketches_in(v, out)),
        _ => {}
    }
}

/// The cadrs curves of Onshape sketch entities (unknown ones left out).
fn curves_of(ids: &BTreeSet<String>, map: &SketchMap) -> BTreeSet<CurveId> {
    ids.iter()
        .filter_map(|i| map.curves.get(i).copied())
        .collect()
}

/// The region of sketch `g` that `curves` describe: the one whose boundary (outer or holes)
/// has the most of them, then the fewest others, then the smallest. Onshape's region queries
/// list the edges around a region but also neighbouring ones (construction lines, the edges of
/// a point's curves), so not every curve named is on the boundary. With no curves named, the
/// sketch's only region, if it has one.
pub fn region_with(sketch: FeatureId, g: &Sketch, curves: &BTreeSet<CurveId>) -> Option<RegionRef> {
    let all = regions_shared(g);
    if curves.is_empty() {
        return (all.len() == 1).then(|| RegionRef::new(sketch, &all[0]));
    }
    let boundary = |r: &cadrs_sketch::region::Region| -> BTreeSet<CurveId> {
        r.curves
            .iter()
            .chain(r.hole_curves.iter().flatten())
            .copied()
            .collect()
    };
    all.iter()
        .map(|r| {
            let b = boundary(r);
            let hits = curves.intersection(&b).count();
            (r, hits, b.len() - hits)
        })
        .filter(|(_, hits, _)| *hits > 0)
        .max_by(|(a, ha, xa), (b, hb, xb)| {
            ha.cmp(hb)
                .then(xb.cmp(xa))
                .then(region_area(b).total_cmp(&region_area(a)))
        })
        .map(|(r, _, _)| RegionRef::new(sketch, r))
}

/// The region with at least as many pieces of each curve on its boundary as the query names
/// it times (`times`: a curve Onshape lists three times bounds the region along three
/// stretches, as a circle does a face it runs along between notches). `None` unless a curve is
/// named more than once and exactly one region has them all; and `None` if a region is
/// bounded by exactly the named `curves` (then cadrs has in one piece what Onshape lists in
/// two, and that region is the one).
pub fn region_by_piece_counts(
    sketch: FeatureId,
    g: &Sketch,
    curves: &BTreeSet<CurveId>,
    times: &HashMap<CurveId, usize>,
) -> Option<RegionRef> {
    if !times.values().any(|n| *n > 1) {
        return None;
    }
    let all = regions_shared(g);
    let exact = |r: &cadrs_sketch::region::Region| {
        let b: BTreeSet<CurveId> = r
            .curves
            .iter()
            .chain(r.hole_curves.iter().flatten())
            .copied()
            .collect();
        b == *curves
    };
    if all.iter().any(exact) {
        return None;
    }
    let mut fits = all.iter().filter(|r| {
        times.iter().all(|(c, n)| {
            r.curves
                .iter()
                .chain(r.hole_piece_curves.iter().flatten())
                .filter(|x| *x == c)
                .count()
                >= *n
        })
    });
    match (fits.next(), fits.next()) {
        (Some(r), None) => Some(RegionRef::new(sketch, r)),
        _ => None,
    }
}

/// The region whose whole boundary is face edges imprinted on the sketch, all of them among
/// `curves`: what a query means that lists only model edges around its region (a face's
/// outline the sketch's own lines only reach into, ending inside it). `None` unless exactly
/// one region is so.
pub fn region_of_imprint_alone(
    sketch: FeatureId,
    g: &Sketch,
    curves: &BTreeSet<CurveId>,
) -> Option<RegionRef> {
    let all = regions_shared(g);
    let mut fits = all.iter().filter(|r| {
        let mut b = r.curves.iter().chain(r.hole_curves.iter().flatten());
        !r.curves.is_empty() && b.all(|c| cadrs_sketch::is_synthetic(*c) && curves.contains(c))
    });
    match (fits.next(), fits.next()) {
        (Some(r), None) => Some(RegionRef::new(sketch, r)),
        _ => None,
    }
}

/// How many of `sides` (a sketch line and ±1) region `r` agrees with, if +1 means the region
/// is on the line's left (going from its start to its end), and if it means the right.
pub fn side_agreement(
    g: &Sketch,
    r: &cadrs_sketch::region::Region,
    sides: &[(CurveId, f64)],
) -> (usize, usize) {
    let (mut left, mut right) = (0, 0);
    for (c, sign) in sides {
        let Some(on_left) = side_of(g, r, *c) else {
            continue;
        };
        let plus_left = *sign > 0.0;
        if on_left == plus_left {
            left += 1;
        } else {
            right += 1;
        }
    }
    (left, right)
}

/// Whether region `r` lies on the left of line `c` (at its middle), if `c` is a line on its
/// boundary.
fn side_of(g: &Sketch, r: &cadrs_sketch::region::Region, c: CurveId) -> Option<bool> {
    let pieces = || {
        r.outer_pieces.iter().zip(&r.curves).chain(
            r.hole_pieces
                .iter()
                .flatten()
                .zip(r.hole_piece_curves.iter().flatten()),
        )
    };
    let (a, b) = match g.curves.get(c)?.kind {
        cadrs_sketch::CurveKind::Line { a, b } => (a, b),
        // A circle or arc runs counter-clockwise (as Onshape's do, and cadrs stores arcs): its
        // left is towards its centre. Tested beside the middle of the region's piece of it.
        cadrs_sketch::CurveKind::Circle { center, .. }
        | cadrs_sketch::CurveKind::Arc { center, .. } => {
            let ctr = g.points.get(center)?.pos;
            let m = pieces()
                .filter(|(_, pc)| **pc == c)
                .find_map(|(p, _)| match p {
                    cadrs_sketch::region::Piece::Arc(a) => Some(a.mid()),
                    _ => None,
                })?;
            let to = ctr - m;
            let len = to.length();
            if len < 1e-9 {
                return None;
            }
            let eps = (len * 1e-3).min(1e-2);
            let inward = r.contains(m + to * (eps / len));
            let outward = r.contains(m - to * (eps / len));
            return (inward != outward).then_some(inward);
        }
        cadrs_sketch::CurveKind::Spline { .. } => return spline_side_of(g, r, c),
        _ => return None,
    };
    let (a, b) = (g.points.get(a)?.pos, g.points.get(b)?.pos);
    let d = b - a;
    let len = d.length();
    if len < 1e-9 {
        return None;
    }
    let n = cadrs_sketch::Vec2::new(-d.y / len, d.x / len);
    // Test beside the part of the line the region is bounded by (a line can run past it or be
    // split by other curves), else beside the line's middle.
    let pieces = r.outer_pieces.iter().zip(&r.curves).chain(
        r.hole_pieces
            .iter()
            .flatten()
            .zip(r.hole_piece_curves.iter().flatten()),
    );
    let m = pieces
        .filter(|(_, pc)| **pc == c)
        .map(|(p, _)| (p.start(), p.end()))
        .max_by(|x, y| x.0.distance(x.1).total_cmp(&y.0.distance(y.1)))
        .map(|(p, q)| cadrs_sketch::Vec2::new((p.x + q.x) / 2.0, (p.y + q.y) / 2.0))
        .unwrap_or_else(|| cadrs_sketch::Vec2::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0));
    let eps = (len * 1e-3).min(1e-2);
    let l = r.contains(m + n * eps);
    let rt = r.contains(m - n * eps);
    (l != rt).then_some(l)
}

/// Whether region `r` lies on the left of spline `c` (seen along the spline's direction), at
/// the middle of the longest piece of its boundary on the spline.
fn spline_side_of(g: &Sketch, r: &cadrs_sketch::region::Region, c: CurveId) -> Option<bool> {
    use cadrs_sketch::spline;
    let spans = g.spline_spans(c)?;
    let pieces = r.outer_pieces.iter().zip(&r.curves).chain(
        r.hole_pieces
            .iter()
            .flatten()
            .zip(r.hole_piece_curves.iter().flatten()),
    );
    let piece = pieces
        .filter(|(_, pc)| **pc == c)
        .map(|(p, _)| *p)
        .max_by(|x, y| {
            x.start()
                .distance(x.end())
                .total_cmp(&y.start().distance(y.end()))
        })?;
    let m = match piece {
        cadrs_sketch::region::Piece::Bezier(b) => b.point_at(0.5),
        p => p.start().midpoint(p.end()),
    };
    let (i, t, _) = spline::nearest(&spans, m)?;
    let d = spline::bez_tangent(&spans[i], t);
    let n = d.perp();
    let size = spans.iter().map(|b| b[0].distance(b[3])).sum::<f64>();
    let eps = (size * 1e-4).min(1e-2);
    let l = r.contains(m + n * eps);
    let rt = r.contains(m - n * eps);
    (l != rt).then_some(l)
}

/// The sketch entity a region query's boundary entry is itself (a sketch edge, or the imprint of
/// one), not those its own disambiguation mentions.
pub fn own_sketch_entity(q: &Value, sketch: &str) -> Option<String> {
    let of = |v: &Value| -> Option<String> {
        if v.get("queryType")?.as_str()? == "SKETCH_ENTITY"
            && op_feature(v.get("operationId")?.as_str()?) == sketch
        {
            v.get("sketchEntityId")?.as_str().map(String::from)
        } else {
            None
        }
    };
    if let Some(id) = of(q) {
        return Some(id);
    }
    match q.get("derivedFrom")? {
        Value::Array(a) if a.len() == 1 => of(&a[0]),
        Value::Array(_) => None,
        v => of(v),
    }
}

/// [`region_with`], ranking candidates first by the side of each named line they are on (+1:
/// its left, going from its start to its end), then by how many of the curves the region's
/// own boundary entries name (`direct`) they have, then by all named curves. A candidate must
/// be on the named side of at least as many named lines on its boundary as it is on the other
/// side of, and have at least half the direct
/// curves (or, failing that, half of all named curves): with none such, the face Onshape means
/// isn't one of cadrs's regions (it can be one Onshape splits differently), and nothing is
/// returned rather than a wrong region.
pub fn region_with_sides(
    sketch: FeatureId,
    g: &Sketch,
    curves: &BTreeSet<CurveId>,
    direct: &BTreeSet<CurveId>,
    sides: &[(CurveId, f64)],
    entries: usize,
) -> Option<RegionRef> {
    if (sides.is_empty() && direct.is_empty()) || curves.is_empty() {
        return region_with(sketch, g, curves);
    }
    let all = regions_shared(g);
    let boundary = |r: &cadrs_sketch::region::Region| -> BTreeSet<CurveId> {
        r.curves
            .iter()
            .chain(r.hole_curves.iter().flatten())
            .copied()
            .collect()
    };
    if std::env::var_os("CADRS_ONSHAPE_DEBUG_REGIONS").is_some() {
        for (i, r) in all.iter().enumerate() {
            let b = boundary(r);
            let (agree, disagree) = side_agreement(g, r, sides);
            eprintln!(
                "   cand {i}: area {:.1} boundary {} hits {}/{} direct {}/{} sides +{agree} -{disagree}",
                region_area(r),
                b.len(),
                curves.intersection(&b).count(),
                curves.len(),
                direct.intersection(&b).count(),
                direct.len()
            );
        }
    }
    // The regions bounded by exactly the named curves, each of the query's edges among them
    // (a circle named alone with an edge that wasn't found also bounds a sliver outside it). When the sides rule them all out
    // (the pieces a face edge cuts a circle into don't all run the circle's way, so their
    // sides can't be read), a region with fewer of the curves is not the one meant: the
    // closest of these on the sides is.
    if !sides.is_empty() && !direct.is_empty() {
        let full: Vec<(&cadrs_sketch::region::Region, i64)> = all
            .iter()
            .filter(|r| {
                let b = boundary(r);
                b.len() == entries && b == *curves
            })
            .map(|r| {
                let (agree, disagree) = side_agreement(g, r, sides);
                (r, agree as i64 - disagree as i64)
            })
            .collect();
        if !full.is_empty() && full.iter().all(|(_, s)| *s < 0) {
            let best = full.iter().map(|(_, s)| *s).max()?;
            let mut at_best = full.iter().filter(|(_, s)| *s == best);
            if let (Some((r, _)), None) = (at_best.next(), at_best.next()) {
                if std::env::var_os("CADRS_ONSHAPE_DEBUG_REGIONS").is_some() {
                    eprintln!(
                        "REGION by its exact boundary, against the sides: {:?} of {:?}",
                        (region_area(r), best),
                        full.iter()
                            .map(|(r, s)| (region_area(r), *s))
                            .collect::<Vec<_>>()
                    );
                }
                return Some(RegionRef::new(sketch, r));
            }
        }
    }
    all.iter()
        .filter_map(|r| {
            let b = boundary(r);
            let hits = curves.intersection(&b).count();
            let (agree, disagree) = side_agreement(g, r, sides);
            let direct_hits = direct.intersection(&b).count();
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_CANDS").is_some() {
                eprintln!("CAND boundary {} curves ({} imprinted), hits {hits}/{}, direct {direct_hits}/{}, sides +{agree} -{disagree}, area {:.2}", b.len(), b.iter().filter(|c| cadrs_sketch::is_synthetic(**c)).count(), curves.len(), direct.len(), r.area());
            }
            // Tier 1: half the direct curves; tier 0: half of all named curves (the direct ones
            // may not bound any cadrs region, imprinted face edges do).
            let tier = if 2 * direct_hits >= direct.len() {
                1
            } else if 2 * hits >= curves.len() {
                0
            } else {
                return None;
            };
            // Sides are a vote: a line cadrs split or runs the other way can disagree on its own.
            // Onshape lists every edge around the region: a boundary of that many edges fits.
            let size_fit = entries > 0 && b.len() == entries;
            // A region bounded by every edge Onshape names and no other is the one, whatever
            // the sides say: they can disagree where two of its edges touch (an arc tangent
            // to a line), and a region with half the edges would win on them.
            let whole = size_fit && !direct.is_empty() && direct_hits == direct.len() && hits == b.len();
            (hits > 0 && (disagree <= agree || whole)).then_some((r, (tier, whole), agree as i64 - disagree as i64, size_fit, direct_hits, hits, b.len() - hits))
        })
        .max_by(|(a, ta, sa, fa, da, ha, xa), (b, tb, sb, fb, db, hb, xb)| {
            ta.cmp(tb).then(sa.cmp(sb)).then(fa.cmp(fb)).then(da.cmp(db)).then(ha.cmp(hb)).then(xb.cmp(xa)).then(region_area(b).total_cmp(&region_area(a)))
        })
        .map(|(r, ..)| RegionRef::new(sketch, r))
        // Every candidate on the wrong side of the named lines: the sides can't be trusted here
        // (a sketch line along an edge of the face it is drawn on is named by the imprinted
        // edge, whose direction follows the face's loop), so choose without them.
        .or_else(|| if sides.is_empty() { None } else { region_with_sides(sketch, g, curves, direct, &[], entries) })
}

/// The region bounded by the named piece of each line of `ends`: `(line, crossing curve, end)`
/// says the region's piece of `line` starts (`end` -1) or ends (+1) where `crossing` meets the
/// line (Onshape's way of telling apart the pieces a circle cuts a line into). The region must
/// also be on the named side of its lines (`sides`). `None` unless exactly one region fits, or
/// if a named curve is not a line.
pub fn region_by_piece_ends(
    sketch: FeatureId,
    g: &Sketch,
    sides: &[(CurveId, f64)],
    ends: &[(CurveId, CurveId, f64)],
) -> Option<RegionRef> {
    use cadrs_sketch::CurveKind;
    let all = regions_shared(g);
    let pos = |p| g.points.get(p).map(|q: &cadrs_sketch::Point| q.pos);
    // How far a point is from a curve (a line, an arc's or a circle's whole circle).
    let off = |c: CurveId, p: cadrs_sketch::Vec2| -> Option<f64> {
        Some(match g.curves.get(c)?.kind {
            CurveKind::Line { a, b } => {
                let (a, b) = (pos(a)?, pos(b)?);
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let l = (dx * dx + dy * dy).sqrt();
                ((p.x - a.x) * dy - (p.y - a.y) * dx).abs() / l
            }
            CurveKind::Circle { center, radius } => {
                let c = pos(center)?;
                (((p.x - c.x).powi(2) + (p.y - c.y).powi(2)).sqrt() - radius).abs()
            }
            CurveKind::Arc { center, start, .. } => {
                let (c, s) = (pos(center)?, pos(start)?);
                let r = ((s.x - c.x).powi(2) + (s.y - c.y).powi(2)).sqrt();
                (((p.x - c.x).powi(2) + (p.y - c.y).powi(2)).sqrt() - r).abs()
            }
            _ => return None,
        })
    };
    let tol = 1e-6;
    let mut fits: Vec<&cadrs_sketch::region::Region> = Vec::new();
    'regions: for r in all.iter() {
        let (agree, disagree) = side_agreement(g, r, sides);
        if disagree > agree {
            continue;
        }
        for &(line, crossing, end) in ends {
            let CurveKind::Line { a, b } = g.curves.get(line)?.kind else {
                return None;
            };
            let (a, b) = (pos(a)?, pos(b)?);
            if !r
                .curves
                .iter()
                .chain(r.hole_curves.iter().flatten())
                .any(|c| *c == line)
            {
                continue 'regions;
            }
            // The region's points on the line, by how far along it they are.
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let mut on: Vec<(f64, cadrs_sketch::Vec2)> = r
                .outer
                .iter()
                .chain(r.holes.iter().flatten())
                .filter(|p| off(line, **p).is_some_and(|d| d < tol))
                .map(|p| ((p.x - a.x) * dx + (p.y - a.y) * dy, *p))
                .collect();
            on.sort_by(|x, y| x.0.total_cmp(&y.0));
            let at = if end < 0.0 { on.first() } else { on.last() };
            let Some((_, at)) = at else {
                continue 'regions;
            };
            if !off(crossing, *at).is_some_and(|d| d < tol) {
                continue 'regions;
            }
        }
        fits.push(r);
    }
    match fits[..] {
        [r] => Some(RegionRef::new(sketch, r)),
        _ => None,
    }
}

/// When no region of `g` has every one of `direct` (the sketch curves a query names) on its
/// boundary, but the sketch without its imprint has one that does: the pieces the imprinted face
/// edges cut it into (Onshape's one region, which cadrs cuts with the face edges the sketch lies
/// across). Their areas must add up to the whole's. Otherwise empty.
///
/// (Onshape names a sketch line that lies along a face edge by the edge, so `direct` can miss
/// some of the lines around the region: the whole is the smallest region that has them all.)
///
/// When every edge the query lists (`entries` of them) is a sketch curve and the whole has more
/// drawn curves around it than that, the whole is not the region meant (Onshape would list
/// them all): nothing is returned.
pub fn pieces_bounded_by(
    sketch: FeatureId,
    g: &Sketch,
    direct: &BTreeSet<CurveId>,
    entries: usize,
) -> Vec<RegionRef> {
    if direct.len() < 3 || g.imprint.is_empty() {
        return Vec::new();
    }
    let all = regions_shared(g);
    let drawn = |r: &cadrs_sketch::region::Region| -> BTreeSet<CurveId> {
        r.curves
            .iter()
            .chain(r.hole_curves.iter().flatten())
            .copied()
            .filter(|c| !cadrs_sketch::is_synthetic(*c))
            .collect()
    };
    if all.iter().any(|r| direct.is_subset(&drawn(r))) {
        return Vec::new();
    }
    let mut bare = g.clone();
    bare.imprint.clear();
    let Some(whole) = regions_shared(&bare)
        .iter()
        .filter(|r| direct.is_subset(&drawn(r)))
        .min_by(|a, b| region_area(a).total_cmp(&region_area(b)))
        .cloned()
    else {
        return Vec::new();
    };
    if entries == direct.len() && drawn(&whole).len() > entries {
        return Vec::new();
    }
    let pieces: Vec<RegionRef> = all
        .iter()
        .map(|r| RegionRef::new(sketch, r))
        .filter(|r| whole.contains(r.seed))
        .collect();
    let sum: f64 = all
        .iter()
        .filter(|r| whole.contains(RegionRef::new(sketch, r).seed))
        .map(region_area)
        .sum();
    if pieces.len() > 1 && (sum - region_area(&whole)).abs() <= 1e-6 * region_area(&whole).max(1.0)
    {
        pieces
    } else {
        Vec::new()
    }
}

/// When no region of `g` has every one of `direct` on its boundary, but those curves by
/// themselves close one: the pieces the sketch's other curves cut it into. (A query written
/// when the region was whole, before curves drawn across it since; Onshape names the region
/// by the edges it had.) Their areas must add up to the whole's. Otherwise empty.
///
/// When the named curves close it only with the rest of their loops (Onshape named a few of
/// its edges), the pieces are narrowed to those on each named edge in turn (`order`, the
/// query's), passing over an edge none of those left is on: speaker's Extrude 6 names a ring
/// by three edges of each outline, and of the two pieces a later loop between the outlines
/// cuts it in, Onshape keeps the one on the edge named first (inside the later loop). A ring
/// named by every edge (innerdoor_honda92's) keeps all its pieces, and so does a region that
/// the later curves cut across, every piece on its outline (racingrigrumble's Extrude 10: the
/// ring between a rectangle and a face's edges, cut by two lines into three strips).
///
/// `imprinted` are the face's edges the query names (imprinted ids), with the rest of their
/// imprinted loops when it names only a few.
pub fn pieces_of_split_region(
    sketch: FeatureId,
    g: &Sketch,
    direct: &BTreeSet<CurveId>,
    imprinted: &BTreeSet<CurveId>,
    order: &[CurveId],
) -> Vec<RegionRef> {
    // (Two curves close a region too: a ring between two closed curves, an arc and its chord.)
    if direct.len() < 2 {
        return Vec::new();
    }
    let named: BTreeSet<CurveId> = direct.union(imprinted).copied().collect();
    let direct = &named;
    let all = regions_shared(g);
    let boundary = |r: &cadrs_sketch::region::Region| -> BTreeSet<CurveId> {
        r.curves
            .iter()
            .chain(r.hole_curves.iter().flatten())
            .copied()
            .collect()
    };
    // (A region bounded by exactly those curves is still there: nothing cut it.)
    if all.iter().any(|r| boundary(r) == *direct) {
        return Vec::new();
    }
    let mut bare = g.clone();
    bare.imprint.retain(|i| imprinted.contains(&i.id));
    bare.curves.retain(|k, _| direct.contains(&k));
    // (The one bounded by them all: two closed curves, one inside the other, bound the ring
    // between them and the inner one's inside.)
    let bare_regions = regions_shared(&bare);
    let wholes: Vec<_> = bare_regions
        .iter()
        .filter(|w| boundary(w) == *direct)
        .collect();
    let closed;
    let (whole, narrow) = match &wholes[..] {
        [w] => (*w, false),
        _ => {
            // A query names only some of a region's edges (a few of a long loop's): those
            // closed with the rest of the loops they are on, the curves joined to them end to
            // end, unless a region still has them all on its boundary (nothing cut it).
            if all.iter().any(|r| boundary(r).is_superset(direct)) {
                return Vec::new();
            }
            // First with only the curves that close a gap between them (both ends on the named
            // ones: a rectangle's fourth side), then with all joined to them (whose loops may
            // run on into curves drawn since, racingrigrumble's Extrude 10).
            let mut found = None;
            for tight in [true, false] {
                let loops = joined_curves(g, direct, tight);
                let rims = joined_imprints(g, imprinted, tight);
                if loops.union(&rims).count() == direct.len() {
                    continue;
                }
                bare.curves.clone_from(&g.curves);
                bare.curves.retain(|k, _| loops.contains(&k));
                bare.imprint.clone_from(&g.imprint);
                bare.imprint.retain(|i| rims.contains(&i.id));
                let regions = regions_shared(&bare);
                let wholes: Vec<usize> = (0..regions.len())
                    .filter(|i| boundary(&regions[*i]).is_superset(direct))
                    .collect();
                if let [w] = wholes[..] {
                    found = Some((regions, w));
                    break;
                }
            }
            let Some((regions, w)) = found else {
                return Vec::new();
            };
            closed = regions;
            (&closed[w], true)
        }
    };
    let inside: Vec<&cadrs_sketch::region::Region> = all
        .iter()
        .filter(|r| whole.contains(RegionRef::new(sketch, r).seed))
        .collect();
    let sum: f64 = inside.iter().map(|r| region_area(r)).sum();
    if inside.len() < 2 || (sum - region_area(whole)).abs() > 1e-6 * region_area(whole).max(1.0) {
        return Vec::new();
    }
    // Cut across: every piece is on the whole's outline. All of them.
    let outline: BTreeSet<CurveId> = whole.curves.iter().copied().collect();
    // Pieces in a hole of the whole, off its outline (rings between a face's holes and the
    // sketch's larger circles round them, POWER SUPPLY S-350-24's bracket): not Onshape's.
    let inside: Vec<&cadrs_sketch::region::Region> = if narrow {
        inside
    } else {
        let on: Vec<_> = inside
            .iter()
            .copied()
            .filter(|r| r.curves.iter().any(|c| outline.contains(c)))
            .collect();
        if on.is_empty() { inside } else { on }
    };
    if narrow
        && inside
            .iter()
            .all(|r| r.curves.iter().any(|c| outline.contains(c)))
    {
        return inside.iter().map(|r| RegionRef::new(sketch, r)).collect();
    }
    // (Narrowed only where the later curves cut between the outlines, not across a named
    // curve: one cut, as in 3030 2020 connect's sketch, leaves pieces Onshape names otherwise.)
    if narrow
        && order
            .iter()
            .any(|c| inside.iter().filter(|r| boundary(r).contains(c)).count() > 1)
    {
        return Vec::new();
    }
    let mut kept = inside;
    for c in order.iter().filter(|_| narrow) {
        let on: Vec<_> = kept
            .iter()
            .copied()
            .filter(|r| boundary(r).contains(c))
            .collect();
        if !on.is_empty() {
            kept = on;
        }
    }
    kept.iter().map(|r| RegionRef::new(sketch, r)).collect()
}

/// When no region has every one of `direct` (all sketch curves) on its boundary and they
/// close none by themselves: the regions tied for the most of them, if several, each with
/// three or more, on the sides `sides` gives. (A query written before curves drawn since cut
/// the region apart and moved one of its holes: 3030 2020 connect's Extrude 1 names three
/// sides of a rectangle, its two holes and a hole now elsewhere; the rectangle is now in two,
/// each with three of them.) Otherwise empty.
pub fn pieces_with_most_named(
    sketch: FeatureId,
    g: &Sketch,
    direct: &BTreeSet<CurveId>,
    sides: &[(CurveId, f64)],
) -> Vec<RegionRef> {
    if direct.len() < 4 {
        return Vec::new();
    }
    let all = regions_shared(g);
    let boundary = |r: &cadrs_sketch::region::Region| -> BTreeSet<CurveId> {
        r.curves
            .iter()
            .chain(r.hole_curves.iter().flatten())
            .copied()
            .collect()
    };
    if all.iter().any(|r| boundary(r).is_superset(direct)) {
        return Vec::new();
    }
    let named = |r: &cadrs_sketch::region::Region| boundary(r).intersection(direct).count();
    let most = all.iter().map(named).max().unwrap_or(0);
    let tied: Vec<_> = all.iter().filter(|r| named(r) == most).collect();
    // (All on one side of the named lines, as one region was.)
    let agree: BTreeSet<(bool, bool)> = tied
        .iter()
        .map(|r| {
            let (left, right) = side_agreement(g, r, sides);
            (left > 0, right > 0)
        })
        .collect();
    if most < 3 || tied.len() < 2 || agree.len() > 1 || agree.contains(&(true, true)) {
        return Vec::new();
    }
    tied.iter().map(|r| RegionRef::new(sketch, r)).collect()
}

/// The imprinted edges `seed` names and the others joined to them end to end, however far (the
/// loops of the face's edges they are on); `tight`, only those with both ends on them.
fn joined_imprints(g: &Sketch, seed: &BTreeSet<CurveId>, tight: bool) -> BTreeSet<CurveId> {
    use cadrs_sketch::ImprintShape;
    let ends = |s: &ImprintShape| -> Option<[cadrs_sketch::Vec2; 2]> {
        match *s {
            ImprintShape::Line(a, b) => Some([a, b]),
            ImprintShape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                let at = |t: f64| center + cadrs_sketch::Vec2::new(t.cos(), t.sin()) * radius;
                Some([at(start_angle), at(start_angle + sweep)])
            }
            ImprintShape::Circle(..) | ImprintShape::Ellipse { .. } => None,
        }
    };
    let mut out: BTreeSet<CurveId> = seed.clone();
    loop {
        let mut grew = false;
        for a in &g.imprint {
            if out.contains(&a.id) {
                continue;
            }
            let Some(ea) = ends(&a.shape) else { continue };
            let on = |p: &cadrs_sketch::Vec2| {
                g.imprint.iter().filter(|b| out.contains(&b.id)).any(|b| {
                    ends(&b.shape).is_some_and(|eb| eb.iter().any(|q| p.distance(*q) < 1e-6))
                })
            };
            let joined = if tight {
                ea.iter().all(on)
            } else {
                ea.iter().any(on)
            };
            if joined {
                out.insert(a.id);
                grew = true;
            }
        }
        if !grew {
            return out;
        }
    }
}

/// `seed` and the sketch's other curves joined to them end to end, however far (the loops
/// they are on); `tight`, only those with both ends on them (closing a gap).
fn joined_curves(g: &Sketch, seed: &BTreeSet<CurveId>, tight: bool) -> BTreeSet<CurveId> {
    let ends: Vec<(CurveId, [cadrs_sketch::Vec2; 2])> = g
        .curves
        .iter()
        .filter(|(_, c)| !c.construction)
        .filter_map(|(id, _)| {
            let (a, b) = g.curve_ends(id)?;
            Some((id, [g.pos(a), g.pos(b)]))
        })
        .collect();
    let mut out = seed.clone();
    loop {
        let at: Vec<cadrs_sketch::Vec2> = ends
            .iter()
            .filter(|(id, _)| out.contains(id))
            .flat_map(|(_, p)| *p)
            .collect();
        let more: Vec<CurveId> = ends
            .iter()
            .filter(|(id, p)| {
                let on = |q: &cadrs_sketch::Vec2| at.iter().any(|r| r.distance(*q) < 1e-6);
                !out.contains(id)
                    && if tight {
                        p.iter().all(on)
                    } else {
                        p.iter().any(on)
                    }
            })
            .map(|(id, _)| *id)
            .collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more);
    }
}

fn region_area(r: &cadrs_sketch::region::Region) -> f64 {
    r.area().abs()
}

/// The regions of sketch `g` not in an inner loop of another region (Onshape's "filter inner
/// loops"), when that leaves some out; otherwise `None` (the whole sketch). An inner loop is a
/// hole, or a loop a slit joins to the region's outline (a curve its outline runs both ways:
/// babyproof's lever, whose inner loop hangs from the outline by a stub of arc).
pub fn outer_regions(sketch: FeatureId, g: &Sketch) -> Option<Vec<RegionRef>> {
    use cadrs_sketch::Vec2;
    use cadrs_sketch::region::Piece;
    let all = regions_shared(g);
    let near = |a: Vec2, b: Vec2| a.distance(b) < 1e-7;
    // Points along a piece, for a polygon of its loop.
    let along = |p: &Piece| match p {
        Piece::Arc(a) => vec![p.start(), a.mid()],
        _ => vec![p.start()],
    };
    // A region's inner loops: its holes, and the loops its outline closes round once the pieces
    // it runs both ways are taken out (those with the outline's area turned, clockwise). Of the
    // regions of the sketch's own curves, as Onshape's are: the edges of the face it is on,
    // imprinted, close none (speaker's Extrude 9 keeps a region in a hole of the face, and the
    // potentiometer's Extrude 8 two circles that only a face's edge closes a region round).
    let mut own_curves = g.clone();
    own_curves.imprint.clear();
    let own_regions = regions_shared(&own_curves);
    let inner = |r: &cadrs_sketch::region::Region| -> Vec<Vec<Vec2>> {
        let mut loops: Vec<Vec<Vec2>> = r.holes.clone();
        let ps = &r.outer_pieces;
        let mut dead = vec![false; ps.len()];
        for i in 0..ps.len() {
            for j in i + 1..ps.len() {
                if !dead[i]
                    && !dead[j]
                    && near(ps[i].start(), ps[j].end())
                    && near(ps[i].end(), ps[j].start())
                    && (ps[i].area_term() + ps[j].area_term()).abs() < 1e-9
                {
                    dead[i] = true;
                    dead[j] = true;
                }
            }
        }
        if !dead.iter().any(|d| *d) {
            return loops;
        }
        let live: Vec<&Piece> = ps
            .iter()
            .zip(&dead)
            .filter(|(_, d)| !**d)
            .map(|(p, _)| p)
            .collect();
        let mut used = vec![false; live.len()];
        for s0 in 0..live.len() {
            if used[s0] {
                continue;
            }
            used[s0] = true;
            let start = live[s0].start();
            let mut chain = vec![live[s0]];
            loop {
                let end = chain.last().map_or(start, |p| p.end());
                if near(end, start) {
                    break;
                }
                let Some(k) = (0..live.len()).find(|k| !used[*k] && near(live[*k].start(), end))
                else {
                    break;
                };
                used[k] = true;
                chain.push(live[k]);
            }
            let area: f64 = chain.iter().map(|p| p.area_term()).sum();
            if area < 0.0 {
                loops.push(chain.iter().flat_map(|p| along(p)).collect());
            }
        }
        loops
    };
    let holes: Vec<Vec<Vec2>> = own_regions.iter().flat_map(inner).collect();
    // The regions of the sketch's own curves, those in an inner loop left out; then the pieces
    // the face's imprinted edges cut them in (a region only the face's edges bound is none of
    // the sketch's: the door latch's Extrude 8).
    let kept: Vec<&cadrs_sketch::region::Region> = own_regions
        .iter()
        .filter(|o| {
            let seed = RegionRef::new(sketch, o).seed;
            !holes
                .iter()
                .any(|h| cadrs_sketch::geom::point_in_polygon(seed, h))
        })
        .collect();
    if kept.len() == own_regions.len() {
        return None;
    }
    let outer: Vec<RegionRef> = all
        .iter()
        .map(|r| RegionRef::new(sketch, r))
        .filter(|r| kept.iter().any(|o| o.contains(r.seed)))
        .collect();
    (!outer.is_empty() && outer.len() < all.len()).then_some(outer)
}

/// A sketch-region pick (an extrude's "entities"): the face the sketch's imprint made, named
/// by its adjacent sketch edges.
pub fn region_of(q: &Value, sketches: &HashMap<String, (SketchMap, Sketch)>) -> Option<RegionRef> {
    let op = op_of(q)?;
    let sketch = op_feature(op);
    let (map, g) = sketches.get(sketch)?;
    let mut ids = BTreeSet::new();
    sketch_entities(q, sketch, &mut ids);
    region_with(map.feature, g, &curves_of(&ids, map))
}

/// A face as the query describes it, to look up in the cadrs model.
#[derive(Debug, Clone)]
pub struct FacePattern {
    /// The cadrs feature that made it.
    pub op: uuid::Uuid,
    pub kind: PatternKind,
}

#[derive(Debug, Clone)]
pub enum PatternKind {
    /// A cap: `end` (far end) or start; the region's boundary curves if known.
    Cap { end: bool, region: Option<u64> },
    /// The side swept by one of these curves.
    Side { curves: BTreeSet<u64> },
}

/// The face pattern a face query describes, if it is one we can translate. Faces a later
/// operation merged or split keep their origin's pattern (cadrs keeps the name of a face a
/// boolean only trims, and numbers the pieces of a split one).
pub fn face_pattern(
    q: &Value,
    features: &HashMap<String, FeatureId>,
    sketches: &HashMap<String, (SketchMap, Sketch)>,
) -> Option<FacePattern> {
    face_patterns(q, features, sketches).into_iter().next()
}

/// Every face pattern the query could mean (a merge of several faces gives each).
pub fn face_patterns(
    q: &Value,
    features: &HashMap<String, FeatureId>,
    sketches: &HashMap<String, (SketchMap, Sketch)>,
) -> Vec<FacePattern> {
    if q.get("entityType").and_then(Value::as_str) != Some("FACE") {
        return Vec::new();
    }
    let Some(qtype) = q.get("queryType").and_then(Value::as_str) else {
        return Vec::new();
    };
    if matches!(qtype, "MERGE" | "SPLIT") {
        return derived(q)
            .iter()
            .flat_map(|d| face_patterns(d, features, sketches))
            .collect();
    }
    let Some(op) = op_of(q) else {
        return Vec::new();
    };
    let Some(&feature) = features.get(op_feature(op)) else {
        return Vec::new();
    };
    let (curves, region) = sources(q, sketches);
    let kind = match qtype {
        "CAP_FACE" => PatternKind::Cap {
            end: !q.get("isStart").and_then(Value::as_bool).unwrap_or(true),
            region,
        },
        "SWEPT_FACE" => PatternKind::Side { curves },
        _ => return Vec::new(),
    };
    vec![FacePattern {
        op: feature.0,
        kind,
    }]
}

/// What a query was derived from (`derivedFrom`, one or several).
fn derived(q: &Value) -> Vec<&Value> {
    match q.get("derivedFrom") {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v) => vec![v],
        None => Vec::new(),
    }
}

/// The cadrs curve sources (as face names hold them) of the sketch entities a query
/// mentions, and the region they bound, if they bound one.
fn sources(
    q: &Value,
    sketches: &HashMap<String, (SketchMap, Sketch)>,
) -> (BTreeSet<u64>, Option<u64>) {
    let mut srcs = BTreeSet::new();
    sketches_in(q, &mut srcs);
    let mut curves = BTreeSet::new();
    let mut region = None;
    for s in &srcs {
        if let Some((map, g)) = sketches.get(s) {
            let mut ids = BTreeSet::new();
            sketch_entities(q, s, &mut ids);
            let cs = curves_of(&ids, map);
            curves.extend(cs.iter().map(|c| cadrs_core::brep::curve_source(*c)));
            if region.is_none() {
                region = region_with(map.feature, g, &cs).map(|r| r.key());
            }
        }
    }
    (curves, region)
}

/// An edge as the query describes it: the faces on its two sides.
#[derive(Debug, Clone)]
pub struct EdgePattern {
    pub a: Vec<FacePattern>,
    pub b: Vec<FacePattern>,
}

/// The edge pattern an edge query describes, if it is one we can translate.
pub fn edge_pattern(
    q: &Value,
    features: &HashMap<String, FeatureId>,
    sketches: &HashMap<String, (SketchMap, Sketch)>,
) -> Option<EdgePattern> {
    if q.get("entityType")?.as_str()? != "EDGE" {
        return None;
    }
    let qtype = q.get("queryType")?.as_str()?;
    match qtype {
        "MERGE" | "SPLIT" => derived(q)
            .into_iter()
            .find_map(|d| edge_pattern(d, features, sketches)),
        "INTERSECT" => {
            let faces: Vec<Vec<FacePattern>> = derived(q)
                .into_iter()
                .map(|d| face_patterns(d, features, sketches))
                .collect();
            match faces.as_slice() {
                [a, b] if !a.is_empty() && !b.is_empty() => Some(EdgePattern {
                    a: a.clone(),
                    b: b.clone(),
                }),
                _ => None,
            }
        }
        "CAP_EDGE" | "SWEPT_EDGE" => {
            let op = features.get(op_feature(op_of(q)?))?.0;
            let (curves, _) = sources(q, sketches);
            let side = |c: u64| FacePattern {
                op,
                kind: PatternKind::Side {
                    curves: BTreeSet::from([c]),
                },
            };
            if qtype == "CAP_EDGE" {
                let end = !q.get("isStart").and_then(Value::as_bool).unwrap_or(true);
                Some(EdgePattern {
                    a: vec![FacePattern {
                        op,
                        kind: PatternKind::Cap { end, region: None },
                    }],
                    b: curves.iter().map(|c| side(*c)).collect(),
                })
            } else {
                let mut it = curves.iter();
                let (c1, c2) = (*it.next()?, *it.next()?);
                Some(EdgePattern {
                    a: vec![side(c1)],
                    b: vec![side(c2)],
                })
            }
        }
        _ => None,
    }
}

fn matches(f: &cadrs_kernel::naming::FaceName, pats: &[FacePattern]) -> bool {
    pats.iter().any(|p| {
        p.op == f.op
            && match (&p.kind, f.origin) {
                (PatternKind::Cap { end, region }, FaceOrigin::Cap { region: r, end: e }) => {
                    *end == e && region.is_none_or(|x| x == r)
                }
                (PatternKind::Side { curves }, FaceOrigin::Side { curve, .. }) => {
                    curves.contains(&curve)
                }
                _ => false,
            }
    })
}

/// The face of `parts` that matches `pat`: its part, name and a point on it. A cap whose region
/// is known must be that region's; otherwise any cap at that end of the operation will do.
pub fn find_face(parts: &[Part], pat: &FacePattern) -> Option<FaceRef> {
    let exact = |f: &cadrs_kernel::naming::FaceName| matches(f, std::slice::from_ref(pat));
    let loose = |f: &cadrs_kernel::naming::FaceName| match &pat.kind {
        PatternKind::Cap {
            end,
            region: Some(_),
        } => {
            let any = FacePattern {
                op: pat.op,
                kind: PatternKind::Cap {
                    end: *end,
                    region: None,
                },
            };
            matches(f, std::slice::from_ref(&any))
        }
        _ => false,
    };
    for test in [
        &exact as &dyn Fn(&cadrs_kernel::naming::FaceName) -> bool,
        &loose,
    ] {
        for part in parts {
            if let Some(i) = part.solid.faces.iter().position(|f| test(&f.name)) {
                let seed: Vec3 = part.solid.face_point(i).unwrap_or([0.0; 3]);
                return Some(FaceRef {
                    part: part.id,
                    face: part.solid.faces[i].name,
                    seed,
                });
            }
        }
    }
    None
}

/// The edge of `parts` between faces matching the pattern's two sides.
pub fn find_edge(parts: &[Part], pat: &EdgePattern) -> Option<cadrs_core::document::EdgeRef> {
    for part in parts {
        for e in &part.solid.edges {
            let [f, g] = e.name.faces;
            if (matches(&f, &pat.a) && matches(&g, &pat.b))
                || (matches(&g, &pat.a) && matches(&f, &pat.b))
            {
                let seed = e
                    .points
                    .get(e.points.len() / 2)
                    .copied()
                    .unwrap_or([0.0; 3]);
                return Some(cadrs_core::document::EdgeRef {
                    part: part.id,
                    edge: e.name,
                    seed,
                });
            }
        }
    }
    None
}

/// The parts a body query names (the bodies an operation made).
pub fn parts_of(q: &Value, features: &HashMap<String, FeatureId>, parts: &[Part]) -> Vec<PartId> {
    let Some(op) = op_of(q) else {
        return Vec::new();
    };
    let Some(f) = features.get(op_feature(op)) else {
        return Vec::new();
    };
    parts
        .iter()
        .filter(|p| p.id.feature == *f)
        .map(|p| p.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_sketch::Vec2;

    /// A rectangle with a wedge against its corner, the two sharing parts of two of the
    /// rectangle's lines. Onshape names the wedge by its four edges; the sides it gives for the
    /// two shared lines are the rectangle's. The region with all four edges is the wedge,
    /// though the rectangle has two of them and no side against it.
    #[test]
    fn a_region_with_every_named_edge_beats_one_the_sides_favour() {
        let mut g = Sketch::new();
        let p = Vec2::new;
        let bottom = g.add_line(p(-2.8, 9.55), p(2.8, 9.55));
        let right = g.add_line(p(2.8, 9.55), p(2.8, 36.95));
        g.add_line(p(2.8, 36.95), p(-2.8, 36.95));
        g.add_line(p(-2.8, 36.95), p(-2.8, 9.55));
        let slant = g.add_line(p(2.8, 15.29), p(8.47, 4.41));
        let under = g.add_line(p(8.47, 4.41), p(0.0, 9.55));
        let named: BTreeSet<CurveId> = [bottom, right, slant, under].into();
        let sides = [(bottom, 1.0), (right, 1.0), (slant, -1.0), (under, -1.0)];
        let sketch = FeatureId(uuid::Uuid::nil());
        let found = region_with_sides(sketch, &g, &named, &named, &sides, 4)
            .and_then(|r| r.resolve(&g))
            .expect("a region");
        assert!(
            found.curves.contains(&slant) && found.curves.contains(&under),
            "the wedge, not the rectangle (area {:.1})",
            found.area()
        );
    }

    /// A ring between two closed outlines, named by both, that a later line cuts across: the
    /// outlines alone bound the ring and the inner one's inside, and the ring's pieces are
    /// the region meant (innerdoor_honda92's Extrude 2), not the inside or one piece.
    #[test]
    fn a_ring_cut_by_a_later_line_is_all_its_pieces() {
        let mut g = Sketch::new();
        let p = Vec2::new;
        let mut square = |lo: f64, hi: f64| {
            [
                g.add_line(p(lo, lo), p(hi, lo)),
                g.add_line(p(hi, lo), p(hi, hi)),
                g.add_line(p(hi, hi), p(lo, hi)),
                g.add_line(p(lo, hi), p(lo, lo)),
            ]
        };
        let outer = square(0.0, 10.0);
        let inner = square(3.0, 7.0);
        g.add_line(p(0.0, 1.5), p(10.0, 1.5));
        let named: BTreeSet<CurveId> = outer.into_iter().chain(inner).collect();
        let sketch = FeatureId(uuid::Uuid::nil());
        let pieces = pieces_of_split_region(
            sketch,
            &g,
            &named,
            &BTreeSet::new(),
            &named.iter().copied().collect::<Vec<_>>(),
        );
        let area: f64 = pieces
            .iter()
            .filter_map(|r| r.resolve(&g))
            .map(|r| r.area().abs())
            .sum();
        assert_eq!(pieces.len(), 2, "the strip and the rest of the ring");
        assert!((area - 84.0).abs() < 1e-6, "the ring's area, not {area}");
    }

    /// A ring between a rectangle and a face's square edges, named by three sides of each, that
    /// two later lines cut across: all three pieces (racingrigrumble's Extrude 10).
    #[test]
    fn a_ring_named_with_face_edges_and_cut_across_keeps_every_piece() {
        use cadrs_sketch::{Imprint, ImprintShape, synthetic_curve};
        let mut g = Sketch::new();
        let p = Vec2::new;
        let outer = [
            g.add_line(p(0.0, 0.0), p(10.0, 0.0)),
            g.add_line(p(10.0, 0.0), p(10.0, 10.0)),
            g.add_line(p(10.0, 10.0), p(0.0, 10.0)),
            g.add_line(p(0.0, 10.0), p(0.0, 0.0)),
        ];
        let c = [p(3.0, 3.0), p(7.0, 3.0), p(7.0, 7.0), p(3.0, 7.0)];
        let face: Vec<CurveId> = (0..4)
            .map(|i| {
                let id = synthetic_curve(1, i as u32);
                g.imprint.push(Imprint {
                    id,
                    shape: ImprintShape::Line(c[i], c[(i + 1) % 4]),
                    link: None,
                });
                id
            })
            .collect();
        g.add_line(p(0.0, 2.0), p(10.0, 2.0));
        g.add_line(p(0.0, 8.0), p(10.0, 8.0));
        let order = [outer[0], outer[2], outer[3]];
        let direct: BTreeSet<CurveId> = order.into_iter().collect();
        let imprinted: BTreeSet<CurveId> = face[..3].iter().copied().collect();
        let sketch = FeatureId(uuid::Uuid::nil());
        let pieces = pieces_of_split_region(sketch, &g, &direct, &imprinted, &order);
        let area: f64 = pieces
            .iter()
            .filter_map(|r| r.resolve(&g))
            .map(|r| r.area().abs())
            .sum();
        assert_eq!(pieces.len(), 3, "both strips and the band round the face");
        assert!((area - 84.0).abs() < 1e-6, "the ring's area, not {area}");
    }

    /// A ring named by a few edges of each outline (the inner one's first) that a later loop
    /// between the outlines cuts along: the piece inside the later loop, the one on the edge
    /// named first (speaker's Extrude 6).
    #[test]
    fn a_ring_named_by_a_few_edges_and_cut_by_a_loop_is_the_piece_on_the_first() {
        let mut g = Sketch::new();
        let p = Vec2::new;
        let mut square = |lo: f64, hi: f64| {
            [
                g.add_line(p(lo, lo), p(hi, lo)),
                g.add_line(p(hi, lo), p(hi, hi)),
                g.add_line(p(hi, hi), p(lo, hi)),
                g.add_line(p(lo, hi), p(lo, lo)),
            ]
        };
        let outer = square(0.0, 10.0);
        square(1.0, 9.0);
        let inner = square(3.0, 7.0);
        let order = [inner[0], inner[1], outer[0], outer[1], outer[2]];
        let named: BTreeSet<CurveId> = order.into_iter().collect();
        let sketch = FeatureId(uuid::Uuid::nil());
        let pieces = pieces_of_split_region(sketch, &g, &named, &BTreeSet::new(), &order);
        let areas: Vec<f64> = pieces
            .iter()
            .filter_map(|r| r.resolve(&g))
            .map(|r| r.area().abs())
            .collect();
        assert_eq!(areas.len(), 1, "one piece, not {areas:?}");
        assert!(
            (areas[0] - 48.0).abs() < 1e-6,
            "the inner strip, not {areas:?}"
        );
    }
}
