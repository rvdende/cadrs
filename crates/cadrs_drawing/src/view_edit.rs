//! Editing a detail, crop, broken-out or break view after it is made (#489): the grips a selected
//! view shows on the sheet, and the view as a drag of one of them leaves it.
//!
//! - **Detail view**: its circle (drawn on the parent) has a grip at its centre, which moves the
//!   circle over the parent (the detail stays where it is on the sheet and shows the new region),
//!   and one on its rim, which makes it larger or smaller.
//! - **Crop view**: its boundary is drawn while the view is selected; a rectangle has a grip at
//!   each corner (the opposite one stays put), a spline one at each of its points, and the
//!   boundary itself moves the whole of it.
//! - **Broken-out section**: as a spline crop, on its boundary. Its depth is in the view's
//!   Properties.
//! - **Break view**: each break band's two lines have a grip at each end; a line slides along
//!   the view, never closer to its pair than the gap the break leaves on paper, nor into
//!   another band.
//!
//! Everything here works on sheet points (mm) and returns the edited [`View`]; the app saves it
//! with one `SetView` (one undo step).

use crate::view::{View, ViewId, rotate};
use crate::view_kinds::{BREAK_GAP, Boundary, BoundaryKind, P2, circle_polygon};

/// What of a view's region a drag takes hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionGrip {
    /// A detail view's circle: its centre (moves it).
    DetailCentre,
    /// A detail view's circle: its rim (resizes it).
    DetailRim,
    /// A crop view's boundary.
    Crop(BoundaryGrip),
    /// A broken-out section's boundary.
    BrokenOut(BoundaryGrip),
    /// Break `index`'s line at the low (`hi: false`) or high end of its band.
    BreakLine { index: usize, hi: bool },
}

/// What of a closed boundary a drag takes hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryGrip {
    /// The boundary itself: the whole of it moves.
    Body,
    /// A rectangle's corner (0..4, as [`Boundary::polygon`] lists them) or a spline's point.
    Point(usize),
}

/// A grip on the sheet: whose it is, what it holds and where it is drawn (sheet mm).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionHandle {
    pub view: ViewId,
    pub grip: RegionGrip,
    pub at: P2,
}

/// Half the side of a region grip's square on the sheet (mm).
pub const GRIP_HALF: f64 = 0.9;

/// The smallest a detail circle gets on paper (radius, mm).
pub const MIN_DETAIL_RADIUS: f64 = 2.0;

/// The smallest a crop or broken-out rectangle is dragged to, across, on the sheet (mm).
pub const MIN_REGION: f64 = 2.0;

fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn seg_dist(p: P2, a: P2, b: P2) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l2 = d[0] * d[0] + d[1] * d[1];
    if l2 < 1e-18 {
        return dist(p, a);
    }
    let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0);
    dist(p, [a[0] + d[0] * t, a[1] + d[1] * t])
}

/// The views whose regions show grips while `selected` are: each selected view, and the detail
/// views of a selected parent (their circle is on it).
pub fn editable<'a>(views: &'a [View], selected: &[ViewId]) -> Vec<&'a View> {
    views
        .iter()
        .filter(|v| {
            selected.contains(&v.id)
                || (v.detail.is_some() && v.parent.is_some_and(|p| selected.contains(&p)))
        })
        .collect()
}

/// The sheet points of a boundary's grips: a rectangle's four corners, a spline's points.
fn boundary_points(view: &View, b: &Boundary) -> Vec<P2> {
    let pts = match b.kind {
        BoundaryKind::Rectangle => b.polygon(),
        BoundaryKind::Spline => b.points.clone(),
    };
    pts.into_iter().map(|p| view.to_sheet(p)).collect()
}

/// A boundary as drawn on the sheet, closed.
pub fn boundary_outline(view: &View, b: &Boundary) -> Vec<P2> {
    let mut pts: Vec<P2> = b.polygon().into_iter().map(|p| view.to_sheet(p)).collect();
    if let Some(f) = pts.first().copied() {
        pts.push(f);
    }
    pts
}

/// The outlines a selected view's regions are drawn with while it is being edited (sheet mm,
/// closed): its crop boundary (a crop view shows no boundary otherwise). The detail circle and
/// the broken-out line are drawn by the view itself.
pub fn region_outlines(view: &View) -> Vec<Vec<P2>> {
    view.crop
        .iter()
        .map(|b| boundary_outline(view, b))
        .collect()
}

/// The grips of `view`, whose parent is `parent` (for a detail's circle) and whose projection
/// spans `extent` in its 2D frame (for where a break line's grip goes).
pub fn region_handles(
    view: &View,
    parent: Option<&View>,
    extent: Option<(P2, P2)>,
) -> Vec<RegionHandle> {
    let mut out = Vec::new();
    let h = |grip, at| RegionHandle {
        view: view.id,
        grip,
        at,
    };
    if let (Some(dt), Some(parent)) = (&view.detail, parent) {
        let c = parent.to_sheet(dt.center);
        let r = dt.radius * parent.scale.factor();
        out.push(h(RegionGrip::DetailCentre, c));
        // On the rim, low and right: away from the letter (upper right).
        let a = -std::f64::consts::FRAC_PI_4;
        out.push(h(
            RegionGrip::DetailRim,
            [c[0] + r * a.cos(), c[1] + r * a.sin()],
        ));
    }
    if let Some(b) = &view.crop {
        for (i, p) in boundary_points(view, b).into_iter().enumerate() {
            out.push(h(RegionGrip::Crop(BoundaryGrip::Point(i)), p));
        }
    }
    if let Some(bo) = &view.broken_out {
        for (i, p) in boundary_points(view, &bo.boundary).into_iter().enumerate() {
            out.push(h(RegionGrip::BrokenOut(BoundaryGrip::Point(i)), p));
        }
    }
    if let Some((lo, hi)) = extent {
        for (index, b) in view.breaks.iter().enumerate() {
            let (i, j) = if b.vertical { (0, 1) } else { (1, 0) };
            let mid = (lo[j] + hi[j]) / 2.0;
            for (end, c) in [(false, b.lo.min(b.hi)), (true, b.lo.max(b.hi))] {
                let mut p = [0.0; 2];
                p[i] = c;
                p[j] = mid;
                out.push(h(
                    RegionGrip::BreakLine { index, hi: end },
                    break_line_point(view, b.vertical, c, end, p),
                ));
            }
        }
    }
    out
}

/// Where a break line at `c` is on the sheet: the near side of the gap for the low line, the
/// far side for the high one (both map to the same model point otherwise).
fn break_line_point(view: &View, vertical: bool, c: f64, hi: bool, p: P2) -> P2 {
    let i = if vertical { 0 } else { 1 };
    // A hair inside the kept material on its own side.
    let eps = 1e-6 * (1.0 + c.abs());
    let mut q = p;
    q[i] = if hi { c + eps } else { c - eps };
    view.to_sheet(q)
}

/// The grip of `handles` nearest the sheet point `p` within `tol`, and else a boundary of one of
/// `views` (crop or broken-out) within `tol` of its line, which moves the whole of it, or a
/// detail circle's rim.
pub fn grip_at(
    handles: &[RegionHandle],
    views: &[&View],
    parent_of: &dyn Fn(&View) -> Option<View>,
    p: P2,
    tol: f64,
) -> Option<RegionHandle> {
    let near = handles
        .iter()
        .map(|h| (dist(h.at, p), h))
        .filter(|(d, _)| *d <= tol.max(GRIP_HALF * 1.5))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, h)| *h);
    if near.is_some() {
        return near;
    }
    for v in views.iter().rev() {
        let on = |b: &Boundary| {
            boundary_outline(v, b)
                .windows(2)
                .any(|w| seg_dist(p, w[0], w[1]) <= tol)
        };
        if v.crop.as_ref().is_some_and(on) {
            return Some(RegionHandle {
                view: v.id,
                grip: RegionGrip::Crop(BoundaryGrip::Body),
                at: p,
            });
        }
        if v.broken_out.as_ref().is_some_and(|bo| on(&bo.boundary)) {
            return Some(RegionHandle {
                view: v.id,
                grip: RegionGrip::BrokenOut(BoundaryGrip::Body),
                at: p,
            });
        }
        if let (Some(dt), Some(parent)) = (&v.detail, parent_of(v)) {
            let c = parent.to_sheet(dt.center);
            let r = dt.radius * parent.scale.factor();
            if (dist(c, p) - r).abs() <= tol {
                return Some(RegionHandle {
                    view: v.id,
                    grip: RegionGrip::DetailRim,
                    at: p,
                });
            }
        }
    }
    None
}

/// A sheet drag (`start` to `p`) as a move in `view`'s 2D frame (model mm). Breaks are left out:
/// a drag across one is still the distance the pointer went on paper, at the view's scale.
fn model_delta(view: &View, start: P2, p: P2) -> P2 {
    let k = view.scale.factor().max(1e-12);
    let d = rotate([p[0] - start[0], p[1] - start[1]], -view.rotation);
    [d[0] / k, d[1] / k]
}

fn moved_boundary(
    view: &View,
    b: &Boundary,
    grip: BoundaryGrip,
    start: P2,
    p: P2,
) -> Option<Boundary> {
    let d = model_delta(view, start, p);
    let shift = |q: P2| [q[0] + d[0], q[1] + d[1]];
    match (grip, b.kind) {
        (BoundaryGrip::Body, _) => Some(Boundary {
            kind: b.kind,
            points: b.points.iter().map(|q| shift(*q)).collect(),
        }),
        (BoundaryGrip::Point(i), BoundaryKind::Rectangle) => {
            let poly = b.polygon();
            let (corner, opposite) = (*poly.get(i)?, poly[(i + 2) % 4]);
            let c = shift(corner);
            // A rectangle never folds over itself, nor shrinks to nothing: the corner stays on
            // its own side, at least `MIN_REGION` (on the sheet) from the opposite one.
            let min = MIN_REGION / view.scale.factor().max(1e-12);
            let fix = |c: f64, o: f64, was: f64| {
                if (was - o).signum() * (c - o) < min {
                    o + (was - o).signum() * min
                } else {
                    c
                }
            };
            let c = [
                fix(c[0], opposite[0], corner[0]),
                fix(c[1], opposite[1], corner[1]),
            ];
            Some(Boundary::rectangle(opposite, c))
        }
        (BoundaryGrip::Point(i), BoundaryKind::Spline) => {
            let mut points = b.points.clone();
            let q = points.get_mut(i)?;
            *q = shift(*q);
            Some(Boundary::spline(points))
        }
    }
}

/// `view` as dragging its grip `grip` from the sheet point `start` to `p` leaves it; `parent` is
/// its parent (a detail circle is on it). `None` when the grip isn't the view's.
pub fn region_dragged(
    view: &View,
    parent: Option<&View>,
    grip: RegionGrip,
    start: P2,
    p: P2,
) -> Option<View> {
    let mut v = view.clone();
    match grip {
        RegionGrip::DetailCentre => {
            let parent = parent?;
            let dt = v.detail.as_mut()?;
            let d = model_delta(parent, start, p);
            let old = dt.center;
            dt.center = [old[0] + d[0], old[1] + d[1]];
            // The detail stays put on the sheet: what moves is the region it shows.
            let k = v.scale.factor();
            let off = rotate(
                [(old[0] - dt.center[0]) * k, (old[1] - dt.center[1]) * k],
                v.rotation,
            );
            v.anchor = [v.anchor[0] + off[0], v.anchor[1] + off[1]];
        }
        RegionGrip::DetailRim => {
            let parent = parent?;
            let dt = v.detail.as_mut()?;
            let k = parent.scale.factor().max(1e-12);
            let r = dist(parent.to_sheet(dt.center), p);
            dt.radius = r.max(MIN_DETAIL_RADIUS) / k;
        }
        RegionGrip::Crop(g) => {
            let b = moved_boundary(view, v.crop.as_ref()?, g, start, p)?;
            v.crop = Some(b);
        }
        RegionGrip::BrokenOut(g) => {
            let bo = v.broken_out.as_mut()?;
            bo.boundary = moved_boundary(view, &bo.boundary, g, start, p)?;
        }
        RegionGrip::BreakLine { index, hi } => {
            let this = *v.breaks.get(index)?;
            let i = if this.vertical { 0 } else { 1 };
            let along = model_delta(view, start, p)[i];
            let gap = BREAK_GAP / view.scale.factor().max(1e-12);
            let (lo0, hi0) = (this.lo.min(this.hi), this.lo.max(this.hi));
            // Nor does it reach into another band the same way: between them stays a gap.
            let others = v
                .breaks
                .iter()
                .enumerate()
                .filter(|(j, o)| *j != index && o.vertical == this.vertical);
            let ceiling = others
                .clone()
                .map(|(_, o)| o.lo.min(o.hi))
                .filter(|lo| *lo >= hi0)
                .fold(f64::INFINITY, f64::min)
                - gap;
            let floor = others
                .map(|(_, o)| o.lo.max(o.hi))
                .filter(|hi| *hi <= lo0)
                .fold(f64::NEG_INFINITY, f64::max)
                + gap;
            // The band always removes more than the gap it leaves, else it isn't a break.
            let min = gap * 1.05;
            let (lo, hi_) = if hi {
                (lo0, (hi0 + along).min(ceiling).max(lo0 + min))
            } else {
                ((lo0 + along).max(floor).min(hi0 - min), hi0)
            };
            let b = v.breaks.get_mut(index)?;
            b.lo = lo;
            b.hi = hi_;
        }
    }
    Some(v)
}

/// The detail circle on the sheet (closed), as `view`'s parent shows it: for drawing a drag's
/// preview.
pub fn detail_outline(view: &View, parent: &View) -> Option<Vec<P2>> {
    let dt = view.detail.as_ref()?;
    let mut pts = circle_polygon(
        parent.to_sheet(dt.center),
        dt.radius * parent.scale.factor(),
        96,
    );
    if let Some(f) = pts.first().copied() {
        pts.push(f);
    }
    Some(pts)
}

/// The text a grip's hint shows (a catalog key).
pub fn hint_key(grip: RegionGrip) -> &'static str {
    match grip {
        RegionGrip::DetailCentre => "drawing-hint-detail-move",
        RegionGrip::DetailRim => "drawing-hint-detail-resize",
        RegionGrip::Crop(BoundaryGrip::Body) | RegionGrip::BrokenOut(BoundaryGrip::Body) => {
            "drawing-hint-boundary-move"
        }
        RegionGrip::Crop(_) | RegionGrip::BrokenOut(_) => "drawing-hint-boundary-point",
        RegionGrip::BreakLine { .. } => "drawing-hint-break-move",
    }
}

/// The undo step's name for a drag of `grip`.
pub fn undo_label(grip: RegionGrip) -> &'static str {
    match grip {
        RegionGrip::DetailCentre => "Move detail circle",
        RegionGrip::DetailRim => "Resize detail circle",
        RegionGrip::Crop(_) => "Edit crop boundary",
        RegionGrip::BrokenOut(_) => "Edit broken-out boundary",
        RegionGrip::BreakLine { .. } => "Move break line",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::Scale;
    use crate::view_kinds::{Break, BrokenOut, detail_view};

    fn base() -> View {
        View::base(
            crate::ObjectRef {
                element: uuid::Uuid::nil(),
                part: None,
            },
            crate::view::NamedView::Front,
            Scale::new(1, 1),
            [100.0, 100.0],
        )
    }

    fn close(a: P2, b: P2) -> bool {
        dist(a, b) < 1e-6
    }

    #[test]
    fn detail_centre_moves_the_region_not_the_detail() {
        let parent = base();
        let d = detail_view(
            &parent,
            [10.0, 0.0],
            5.0,
            Scale::new(2, 1),
            [200.0, 100.0],
            "B",
        );
        let hs = region_handles(&d, Some(&parent), None);
        let c = hs
            .iter()
            .find(|h| h.grip == RegionGrip::DetailCentre)
            .unwrap();
        assert!(close(c.at, [110.0, 100.0]));
        let moved = region_dragged(
            &d,
            Some(&parent),
            RegionGrip::DetailCentre,
            c.at,
            [115.0, 103.0],
        )
        .unwrap();
        let dt = moved.detail.as_ref().unwrap();
        assert!(close(dt.center, [15.0, 3.0]));
        // The circle's centre is drawn where it was in the detail view.
        assert!(close(moved.to_sheet(dt.center), d.to_sheet([10.0, 0.0])));
    }

    #[test]
    fn detail_rim_resizes() {
        let parent = base();
        let d = detail_view(
            &parent,
            [0.0, 0.0],
            5.0,
            Scale::new(2, 1),
            [200.0, 100.0],
            "B",
        );
        let moved = region_dragged(
            &d,
            Some(&parent),
            RegionGrip::DetailRim,
            [105.0, 100.0],
            [100.0, 112.0],
        )
        .unwrap();
        assert!((moved.detail.unwrap().radius - 12.0).abs() < 1e-9);
        let tiny = region_dragged(
            &d,
            Some(&parent),
            RegionGrip::DetailRim,
            [105.0, 100.0],
            [100.0, 100.0],
        )
        .unwrap();
        assert!((tiny.detail.unwrap().radius - MIN_DETAIL_RADIUS).abs() < 1e-9);
    }

    #[test]
    fn crop_corner_keeps_the_opposite_one() {
        let mut v = base();
        v.crop = Some(Boundary::rectangle([-10.0, -5.0], [10.0, 5.0]));
        let hs = region_handles(&v, None, None);
        assert_eq!(hs.len(), 4);
        // Corner 2 is (10, 5): drag it to (20, 8).
        let at = hs[2].at;
        let moved = region_dragged(&v, None, hs[2].grip, at, [at[0] + 10.0, at[1] + 3.0]).unwrap();
        let poly = moved.crop.unwrap().polygon();
        assert_eq!(
            poly,
            vec![[-10.0, -5.0], [20.0, -5.0], [20.0, 8.0], [-10.0, 8.0]]
        );
        // Past the opposite corner it stops short instead of folding over.
        let folded = region_dragged(&v, None, hs[2].grip, at, [at[0] - 40.0, at[1]]).unwrap();
        let poly = folded.crop.unwrap().polygon();
        assert!((poly[1][0] - poly[0][0] - MIN_REGION).abs() < 1e-9);
    }

    #[test]
    fn crop_body_moves_all() {
        let mut v = base();
        v.rotation = std::f64::consts::FRAC_PI_2;
        v.crop = Some(Boundary::spline(vec![[0.0, 0.0], [10.0, 0.0], [5.0, 8.0]]));
        let moved = region_dragged(
            &v,
            None,
            RegionGrip::Crop(BoundaryGrip::Body),
            [0.0, 0.0],
            [0.0, 4.0],
        )
        .unwrap();
        // Up on the sheet is +x in a view turned a quarter.
        assert_eq!(
            moved.crop.unwrap().points[0].map(|c| (c * 1e6).round() / 1e6),
            [4.0, 0.0]
        );
    }

    #[test]
    fn boundary_line_takes_hold_of_the_whole() {
        let mut v = base();
        v.crop = Some(Boundary::rectangle([-10.0, -5.0], [10.0, 5.0]));
        let views = [&v];
        let none = |_: &View| None;
        let g = grip_at(&[], &views, &none, [100.0, 105.2], 0.5).unwrap();
        assert_eq!(g.grip, RegionGrip::Crop(BoundaryGrip::Body));
        assert!(grip_at(&[], &views, &none, [100.0, 100.0], 0.5).is_none());
    }

    #[test]
    fn broken_out_point_moves() {
        let mut v = base();
        v.broken_out = Some(BrokenOut {
            boundary: Boundary::spline(vec![[0.0, 0.0], [10.0, 0.0], [5.0, 8.0]]),
            depth: 3.0,
        });
        let hs = region_handles(&v, None, None);
        let moved = region_dragged(
            &v,
            None,
            hs[1].grip,
            hs[1].at,
            [hs[1].at[0] + 2.0, hs[1].at[1]],
        )
        .unwrap();
        let bo = moved.broken_out.unwrap();
        assert_eq!(bo.boundary.points[1], [12.0, 0.0]);
        assert_eq!(bo.depth, 3.0);
    }

    #[test]
    fn break_lines_slide_but_keep_their_gap() {
        let mut v = base();
        v.breaks.push(Break {
            vertical: true,
            lo: 20.0,
            hi: 60.0,
        });
        let hs = region_handles(&v, None, Some(([-50.0, -10.0], [100.0, 10.0])));
        assert_eq!(hs.len(), 2);
        let lo = hs
            .iter()
            .find(|h| {
                h.grip
                    == RegionGrip::BreakLine {
                        index: 0,
                        hi: false,
                    }
            })
            .unwrap();
        let hi = hs
            .iter()
            .find(|h| h.grip == RegionGrip::BreakLine { index: 0, hi: true })
            .unwrap();
        // The far line is drawn a gap past the near one.
        assert!((hi.at[0] - lo.at[0] - BREAK_GAP).abs() < 1e-3);
        let moved = region_dragged(&v, None, lo.grip, lo.at, [lo.at[0] - 5.0, lo.at[1]]).unwrap();
        assert_eq!((moved.breaks[0].lo, moved.breaks[0].hi), (15.0, 60.0));
        let moved = region_dragged(&v, None, hi.grip, hi.at, [hi.at[0] + 7.0, hi.at[1]]).unwrap();
        assert_eq!((moved.breaks[0].lo, moved.breaks[0].hi), (20.0, 67.0));
        // Pushed into its pair, it stops a little more than a gap away.
        let squeezed =
            region_dragged(&v, None, lo.grip, lo.at, [lo.at[0] + 100.0, lo.at[1]]).unwrap();
        let b = squeezed.breaks[0];
        assert!(b.hi - b.lo > BREAK_GAP && b.hi - b.lo < BREAK_GAP * 1.1);
        // Dragged into another band the same way, it stops a gap short of it.
        v.breaks.push(Break {
            vertical: true,
            lo: 80.0,
            hi: 90.0,
        });
        let crossed =
            region_dragged(&v, None, hi.grip, hi.at, [hi.at[0] + 50.0, hi.at[1]]).unwrap();
        assert!((crossed.breaks[0].hi - (80.0 - BREAK_GAP)).abs() < 1e-9);
        assert_eq!((crossed.breaks[1].lo, crossed.breaks[1].hi), (80.0, 90.0));
    }

    #[test]
    fn a_selected_parent_edits_its_details() {
        let parent = base();
        let d = detail_view(
            &parent,
            [0.0, 0.0],
            5.0,
            Scale::new(2, 1),
            [200.0, 100.0],
            "B",
        );
        let views = vec![parent.clone(), d.clone()];
        let e = editable(&views, &[parent.id]);
        assert_eq!(e.len(), 2);
        assert!(editable(&views, &[]).is_empty());
    }
}
