//! Which of a big assembly's group placements have parts of their own
//! ([`crate::parts::DrawGroup`], [`super::AssemblyParts::expanded`]).
//!
//! A group's placements are drawn from its parts' one list of placements and have no parts in
//! [`PartCache::parts`], so hover, picks, selection and drags, which work on parts, have none
//! to work on. The placement under the pointer, and those with something selected, are given
//! theirs: the robot under the pointer of a million is fifty parts, as one alone is.
//!
//! Under the pointer is found without a part: the pick ray against the boxes of regions of
//! placements, then of the placements in the regions it passes through, nearest first, then
//! against the group's parts in the subassembly's frame (the ray moved into it), until a hit
//! nearer than the next placement's box.

use std::collections::HashSet;

use bevy::prelude::*;
use cadrs_core::ids::PartId;

use crate::parts::{DrawGroup, PartCache};
use crate::viewport::{Selection, ViewportDrag, ViewportRect, ViewportView};

/// How many placements a region of the pointer's search holds.
const REGION: usize = 256;

type Bounds = ([f64; 3], [f64; 3]);

/// A group's placements in regions of [`REGION`] near each other, with their boxes.
struct Regions {
    /// Each region's box and its placements (by their place in the group's).
    regions: Vec<(Bounds, Vec<(u32, Bounds)>)>,
}

fn grow(b: &mut Bounds, o: &Bounds) {
    for i in 0..3 {
        b.0[i] = b.0[i].min(o.0[i]);
        b.1[i] = b.1[i].max(o.1[i]);
    }
}

impl Regions {
    fn of(g: &DrawGroup) -> Self {
        let mut at: Vec<(u32, Bounds)> = (0..g.places.len())
            .filter(|i| !g.places[*i].hidden)
            .filter_map(|i| Some((i as u32, g.place_bounds(i)?)))
            .collect();
        // (Sorted along each axis in turn, a slab at a time: neighbours together.)
        at.sort_by(|a, b| a.1.0[0].total_cmp(&b.1.0[0]));
        let mut regions = Vec::new();
        let slab = (at.len() as f64).sqrt().ceil().max(1.0) as usize * REGION.isqrt();
        for s in at.chunks_mut(slab.max(REGION)) {
            s.sort_by(|a, b| a.1.0[1].total_cmp(&b.1.0[1]));
            for run in s.chunks(REGION) {
                let mut b = run[0].1;
                for (_, o) in run {
                    grow(&mut b, o);
                }
                regions.push((b, run.to_vec()));
            }
        }
        Self { regions }
    }
}

/// The group placement whose parts the line from `o` along `d` meets first: its group, its
/// place, and how far along.
fn under(
    groups: &[DrawGroup],
    regions: &[Regions],
    o: [f64; 3],
    d: [f64; 3],
) -> Option<(usize, u32, f64)> {
    // Every placement whose box the line enters, nearest first.
    let mut boxes: Vec<(f64, usize, u32)> = Vec::new();
    for (gi, r) in regions.iter().enumerate() {
        for (b, places) in &r.regions {
            if crate::part_tree::line_enters(o, d, b).is_none() {
                continue;
            }
            for (i, pb) in places {
                if let Some(t) = crate::part_tree::line_enters(o, d, pb) {
                    boxes.push((t, gi, *i));
                }
            }
        }
    }
    boxes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut best: Option<(usize, u32, f64)> = None;
    for (enters, gi, i) in boxes {
        if best.is_some_and(|(.., t)| t < enters) {
            break;
        }
        let g = &groups[gi];
        let Some(p) = g.places.get(i as usize) else {
            continue;
        };
        // The line in the subassembly's frame.
        let back = p.pose.inverse();
        let (lo, ld) = (back.apply(o), back.rotate(d));
        for part in g.parts.iter() {
            if let Some((_, t)) = part.solid.pick_where(lo, ld, |_| true)
                && best.is_none_or(|(.., bt)| t < bt)
            {
                best = Some((gi, i, t));
            }
        }
    }
    best
}

/// The placement of `groups` the view part `part` is a part of.
fn place_of(groups: &[DrawGroup], part: PartId) -> Option<(usize, u32)> {
    if part.index == 0 {
        return None;
    }
    let k = part.index - 1;
    for (gi, g) in groups.iter().enumerate() {
        let n = g.parts.len() as u32;
        if let Some(i) = g
            .places
            .iter()
            .position(|p| p.top().0 == part.feature.0 && k >= p.first && k < p.first + n)
        {
            return Some((gi, i as u32));
        }
    }
    None
}

/// What [`expand_groups`] keeps between frames.
#[derive(Default)]
pub struct ExpandState {
    /// The groups the regions were made of ([`PartCache::groups_version`]).
    version: u64,
    regions: Vec<Regions>,
    /// The pointer and the view the placement under the pointer was found for, and it.
    pointer: Option<(Vec2, crate::camera::ViewState)>,
    hovered: Option<PartId>,
    /// The placements with something selected, as the selection was.
    selected: HashSet<PartId>,
}

/// Gives the group placement under the pointer, and those with something selected, parts of
/// their own ([`super::AssemblyParts::expanded`]).
#[allow(clippy::too_many_arguments)]
pub fn expand_groups(
    cache: Res<PartCache>,
    drag: Res<ViewportDrag>,
    rect: Res<ViewportRect>,
    view: Res<ViewportView>,
    selection: Res<Selection>,
    mut asm: ResMut<super::AssemblyParts>,
    mut state: Local<ExpandState>,
) {
    if cache.groups.is_empty() {
        if !asm.expanded.is_empty() {
            asm.expanded.clear();
        }
        *state = ExpandState::default();
        return;
    }
    // (A drag keeps what it drags.)
    if asm.live || drag.navigating() {
        return;
    }
    if state.version != cache.groups_version || state.regions.len() != cache.groups.len() {
        state.regions = cache.groups.iter().map(Regions::of).collect();
        state.version = cache.groups_version;
        state.pointer = None;
    }
    if selection.is_changed() || state.version != cache.groups_version {
        state.selected = selection
            .0
            .iter()
            .filter_map(|p| p.part())
            .filter_map(|p| place_of(&cache.groups, p))
            .map(|(g, i)| cache.groups[g].places[i as usize].view_part(0))
            .collect();
    }
    let at = rect.offset(drag.pointer());
    let inside = rect.0.contains(drag.pointer());
    if inside && state.pointer != Some((at, view.view)) {
        state.pointer = Some((at, view.view));
        let (o, d) = view.view.ray(at);
        let f = |v: Vec3| [v.x as f64, v.y as f64, v.z as f64];
        state.hovered = under(&cache.groups, &state.regions, f(o), f(d))
            .map(|(g, i, _)| cache.groups[g].places[i as usize].view_part(0));
    }
    let mut want = state.selected.clone();
    want.extend(state.hovered);
    if asm.expanded != want {
        asm.expanded = want;
    }
}
