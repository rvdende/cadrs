//! Editing a detail, crop, broken-out or break view on the sheet (#489): a selected view shows
//! grips on its regions (a detail's circle on its parent, a crop's or broken-out section's
//! boundary, each break line), and a drag of one changes the view (`cadrs_drawing::view_edit`).
//! The view follows the pointer while the button is held (a broken-out section only shows its
//! new boundary: its cut is made when the button is let go), and the change is one undo step.

use bevy::prelude::*;
use cadrs_drawing::view_edit::{self, RegionGrip, RegionHandle};
use cadrs_drawing::{Drawing, View};

use super::DrawingUi;
use super::views::ViewCache;

/// A region grip pressed on: dragged once the pointer moves a few pixels.
#[derive(Debug, Clone)]
pub struct RegionDrag {
    pub handle: RegionHandle,
    pub start: Vec2,
    /// The view and its parent as they were when the drag began.
    pub view: View,
    pub parent: Option<View>,
    pub moving: bool,
}

/// The views of sheet `index` whose grips show, and their grips.
pub fn handles(
    d: &Drawing,
    index: usize,
    cache: &ViewCache,
    ui: &DrawingUi,
) -> (Vec<View>, Vec<RegionHandle>) {
    let Some(sheet) = d.sheets.get(index) else {
        return (Vec::new(), Vec::new());
    };
    let views: Vec<View> = view_edit::editable(&sheet.views, &ui.selected)
        .into_iter()
        .cloned()
        .collect();
    let mut out = Vec::new();
    for v in &views {
        let parent = v.parent.and_then(|p| d.view(p)).map(|(_, p)| p);
        let extent = cache.geometry(v).and_then(|g| {
            g.projection
                .bounds()
                .map(|(lo, hi)| ([lo.x, lo.y], [hi.x, hi.y]))
        });
        out.extend(view_edit::region_handles(v, parent, extent));
    }
    (views, out)
}

/// The grip a press at `p` (sheet mm) takes hold of, if any.
pub fn grip_at(
    d: &Drawing,
    index: usize,
    cache: &ViewCache,
    ui: &DrawingUi,
    p: Vec2,
    tol: f64,
) -> Option<RegionHandle> {
    let (views, hs) = handles(d, index, cache, ui);
    let refs: Vec<&View> = views.iter().collect();
    let parent_of = |v: &View| v.parent.and_then(|p| d.view(p)).map(|(_, p)| p.clone());
    view_edit::grip_at(&hs, &refs, &parent_of, [p.x as f64, p.y as f64], tol)
}

/// Starts a drag of the grip `h`.
pub fn start(d: &Drawing, h: RegionHandle, p: Vec2) -> Option<RegionDrag> {
    let (_, view) = d.view(h.view)?;
    let parent = view.parent.and_then(|p| d.view(p)).map(|(_, p)| p.clone());
    Some(RegionDrag {
        handle: h,
        start: p,
        view: view.clone(),
        parent,
        moving: false,
    })
}

/// The view as the drag leaves it with the pointer at `p`.
pub fn preview(drag: &RegionDrag, p: Vec2) -> Option<View> {
    view_edit::region_dragged(
        &drag.view,
        drag.parent.as_ref(),
        drag.handle.grip,
        [drag.start.x as f64, drag.start.y as f64],
        [p.x as f64, p.y as f64],
    )
}

/// Whether the sheet can draw `preview` in `original`'s place at once: its projection (its cut)
/// is the same. A broken-out boundary being dragged changes the cut, which takes the kernel.
pub fn shown_live(original: &View, preview: &View) -> bool {
    original.effective_cut() == preview.effective_cut()
}

/// The overlay's lines (sheet mm) and grips (centre, whether highlighted).
pub type Overlay = (Vec<Vec<[f64; 2]>>, Vec<([f64; 2], bool)>);

/// What a selected view draws to be edited, in blue: its crop boundary, the boundary a
/// broken-out drag would leave, and its grips (squares; the one under the pointer or held,
/// larger).
pub fn overlay(
    d: &Drawing,
    index: usize,
    cache: &ViewCache,
    ui: &DrawingUi,
) -> Overlay {
    let mut lines = Vec::new();
    let (views, hs) = handles(d, index, cache, ui);
    let preview = ui.region_preview.as_ref();
    for v in &views {
        let v = preview.filter(|p| p.id == v.id).unwrap_or(v);
        lines.extend(view_edit::region_outlines(v));
        if let Some(bo) = &v.broken_out
            && preview.is_some_and(|p| p.id == v.id)
        {
            lines.push(view_edit::boundary_outline(v, &bo.boundary));
        }
    }
    let held = ui.region_drag.as_ref().map(|d| d.handle);
    let hot = held.or(ui.region_hover);
    // While a grip is dragged, the grips are where the preview has them.
    let hs = match (&ui.region_drag, preview) {
        (Some(drag), Some(p)) => {
            let parent = drag.parent.as_ref();
            let extent = cache.geometry(&drag.view).and_then(|g| {
                g.projection
                    .bounds()
                    .map(|(lo, hi)| ([lo.x, lo.y], [hi.x, hi.y]))
            });
            let mut moved = view_edit::region_handles(p, parent, extent);
            moved.extend(hs.into_iter().filter(|h| h.view != p.id));
            moved
        }
        _ => hs,
    };
    let grips = hs
        .iter()
        .map(|h| {
            let big = hot.is_some_and(|o| o.view == h.view && o.grip == h.grip);
            (h.at, big)
        })
        .collect();
    (lines, grips)
}

/// The hint while the pointer is on a grip or one is dragged (a catalog key).
pub fn hint(ui: &DrawingUi) -> Option<&'static str> {
    let g: RegionGrip = ui
        .region_drag
        .as_ref()
        .map(|d| d.handle.grip)
        .or(ui.region_hover.map(|h| h.grip))?;
    Some(view_edit::hint_key(g))
}
