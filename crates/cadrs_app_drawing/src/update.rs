//! Update from this workspace (P3C.6, D13.2, X11).
//!
//! A drawing shows its studios as it kept them ([`cadrs_drawing::ModelSource`]), so editing a
//! Part Studio changes nothing on the sheet. This module watches the workspace:
//!
//! - **Dependency tracking.** For each studio the active drawing keeps, the workspace's state is
//!   rebuilt on the worker thread (cached, so usually free) whenever it changes, and the
//!   dependency hash of each part computed ([`cadrs_core::drawing_source::part_hash`]). A view is
//!   out of date when its part's hash differs from the one it shows
//!   ([`cadrs_drawing::Drawing::out_of_date`]); a change in another studio or another part of the
//!   same studio leaves it alone.
//! - **The gold icon.** While any view of the drawing is out of date, the toolbar's "Update from
//!   this workspace" button's glyph is gold, like Onshape's (`ex3-step8.png`), and its tooltip says how
//!   many views are out of date.
//! - **Updating.** A click on it or **Ctrl+Q** projects every out-of-date view from the
//!   workspace (on the worker thread), then applies one undoable
//!   [`cadrs_drawing::DrawingOp::Update`]: the
//!   studios' new states, the views' new hashes and their annotations re-measured, dangling ones
//!   frozen red where they were (see [`cadrs_drawing::update`]). The new projections go straight
//!   into the view cache, so the sheet shows them at once.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bevy::prelude::*;
use cadrs_core::drawing_source::{GONE, StudioState, source_of};
use cadrs_core::views::{PendingView, ViewGeometry};
use cadrs_core::{ElementId, ElementKind};
use cadrs_drawing::annotation::ViewModel;
use cadrs_drawing::{ModelSource, ObjectRef, ViewId};
use cadrs_ui::Tooltip;
use cadrs_ui::i18n::{tr, tr_with};

use super::active_drawing;
use super::views::ViewCache;
use cadrs_app::ActiveDocument;
use cadrs_app::viewport::ActiveKind;

pub struct UpdatePlugin;

impl Plugin for UpdatePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Workspace>()
            .add_systems(
                Update,
                (
                    track_workspace,
                    drive_update,
                    sync_update_button,
                    flag_pending_update,
                )
                    .chain()
                    .before(super::views::ViewsSet)
                    .run_if(in_state(cadrs_app::AppState::Document)),
            )
            .add_systems(
                OnExit(cadrs_app::AppState::Document),
                |mut w: ResMut<Workspace>| *w = Workspace::default(),
            );
    }
}

/// An update being projected, or a driving dimension's update still to come, is work in
/// flight: a scripted step (or a screenshot) waits for the drawing to show it.
fn flag_pending_update(
    ws: Res<Workspace>,
    mut pending: ResMut<cadrs_ui::PendingWork>,
    mut why: ResMut<cadrs_ui::PendingWhy>,
) {
    if ws.pending.is_some() || ws.update_when_stale.is_some() {
        pending.0 = true;
        why.add("drawing update");
    }
}

/// A studio's workspace state and its parts' dependency hashes.
struct Live {
    /// A hash of the state (what it was computed for).
    key: u64,
    state: Arc<StudioState>,
    build: Option<cadrs_core::rebuild::Pending>,
    /// The state as a drawing source, once its build is done.
    source: Option<ModelSource>,
}

/// An assembly's workspace state and its dependency hash (P3C.5): its studios are rebuilt on
/// the worker thread, then its drawing source is made.
struct LiveAsm {
    key: u64,
    state: Arc<cadrs_core::drawing_assembly::AssemblyState>,
    builds: Vec<(ElementId, cadrs_core::rebuild::Pending)>,
    done: HashMap<ElementId, Arc<cadrs_core::rebuild::Build>>,
    source: Option<ModelSource>,
}

/// What a view showed before the update.
enum Old {
    Known(Option<Arc<ViewGeometry>>),
    Pending(PendingView),
}

/// An update waiting for its projections.
struct PendingUpdate {
    drawing: ElementId,
    sources: Vec<ModelSource>,
    /// Each view: what it showed (projected now if it wasn't shown yet) and its new projection.
    views: Vec<(ViewId, Old, PendingView)>,
    done: Vec<(ViewId, Option<Arc<ViewGeometry>>, Arc<ViewGeometry>)>,
    /// The driving dimension's undo step it joins (taken when it started, so an update
    /// projected before that change never joins it).
    join: Option<u64>,
    /// It updates the BOM and cut list tables too (not an update a driving dimension brought).
    tables: bool,
}

/// The workspace as the active drawing sees it.
#[derive(Resource, Default)]
pub struct Workspace {
    live: HashMap<ElementId, Live>,
    /// The assemblies the drawing shows or lists in BOM tables (P3C.5).
    assemblies: HashMap<ElementId, LiveAsm>,
    /// The active drawing's out-of-date BOM tables (P3C.5, D14.8).
    pub stale_boms: Vec<(cadrs_drawing::SheetId, cadrs_drawing::TableId)>,
    /// A cut list table is among them (#318).
    cut_lists_stale: bool,
    pending: Option<PendingUpdate>,
    /// The document changed since the workspace states were last compared.
    dirty: bool,
    /// The active drawing's out-of-date views.
    pub stale: Vec<ViewId>,
    /// A view whose model was just changed from the drawing (a driving dimension): the drawing
    /// updates once the rebuild shows it out of date, and the wait ends if it never does.
    pub update_when_stale: Option<ViewId>,
    /// That change's undo step ([`cadrs_core::History::last_step`]): the update it brings joins
    /// it, so one undo takes back both, unless another step came in between.
    pub drive_step: Option<u64>,
}

impl Workspace {
    /// The model source of `el` as the workspace has it now, once it is known.
    fn live_source(&self, el: ElementId) -> Option<&ModelSource> {
        match self.assemblies.get(&el) {
            Some(a) => a.source.as_ref(),
            None => self.live.get(&el)?.source.as_ref(),
        }
    }

    /// The workspace's dependency hash of what a view of `r` shows, once it is known.
    pub fn live_hash(&self, r: &ObjectRef) -> Option<u64> {
        let el = ElementId(r.element);
        let src = match self.assemblies.get(&el) {
            Some(a) => a.source.as_ref()?,
            None => self.live.get(&el)?.source.as_ref()?,
        };
        Some(src.hash_of(r.part).unwrap_or(GONE))
    }

    /// The workspace's dependency hash of what view `v` shows (its exploded view or named
    /// position included), once it is known.
    pub fn live_view_hash(&self, v: &cadrs_drawing::View) -> Option<u64> {
        let el = ElementId(v.reference.element);
        let src = match self.assemblies.get(&el) {
            Some(a) => a.source.as_ref()?,
            None => self.live.get(&el)?.source.as_ref()?,
        };
        Some(src.view_hash(v).unwrap_or(GONE))
    }

    /// An update is being made.
    pub fn updating(&self) -> bool {
        self.pending.is_some()
    }
}

fn state_key(s: &StudioState) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{s:?}").hash(&mut h);
    h.finish()
}

/// Keeps the workspace hashes of the active drawing's studios current and finds its
/// out-of-date views.
fn track_workspace(
    doc: Option<Res<ActiveDocument>>,
    kind: Res<ActiveKind>,
    mut ws: ResMut<Workspace>,
    mut commands: Commands,
) {
    // Edits made in another tab are seen when the drawing is shown again.
    if doc.as_ref().is_some_and(|d| d.is_changed()) {
        ws.dirty = true;
    }
    let Some(doc) = doc.filter(|_| *kind == ActiveKind::Drawing) else {
        if !ws.stale.is_empty() {
            ws.stale.clear();
        }
        return;
    };
    let Some((_, d)) = active_drawing(&doc) else {
        return;
    };
    let dirty = std::mem::take(&mut ws.dirty);
    // Assemblies (P3C.5): the ones with a source, and the ones BOM tables list.
    let mut asms: Vec<ElementId> = d
        .sources
        .iter()
        .map(|s| ElementId(s.element))
        .filter(|e| cadrs_core::drawing_assembly::is_assembly(&doc.doc, *e))
        .collect();
    for b in d
        .sheets
        .iter()
        .flat_map(|s| s.tables.iter())
        .filter_map(|t| t.bom.as_ref())
    {
        let e = ElementId(b.assembly);
        if !asms.contains(&e) {
            asms.push(e);
        }
    }
    for id in &asms {
        if dirty || !ws.assemblies.contains_key(id) {
            let Some(state) = cadrs_core::drawing_assembly::AssemblyState::of(&doc.doc, *id) else {
                ws.assemblies.remove(id);
                continue;
            };
            // The assembly's own settings and properties count too (the BOM reads them).
            let extra = doc
                .doc
                .element(*id)
                .and_then(|e| e.assembly_model())
                .map(|a| format!("{:?}{:?}", a.bom, a.properties))
                .unwrap_or_default();
            let props = format!(
                "{:?}{:?}",
                doc.doc
                    .standard_content
                    .iter()
                    .map(|p| (&p.part_number, &p.description))
                    .collect::<Vec<_>>(),
                doc.doc.properties
            );
            let key = {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                format!("{state:?}{extra}{props}").hash(&mut h);
                h.finish()
            };
            if ws.assemblies.get(id).is_none_or(|l| l.key != key) {
                let builds = state
                    .studios
                    .iter()
                    .map(|(e, st)| (*e, cadrs_core::rebuild::request(st.features.clone())))
                    .collect();
                ws.assemblies.insert(
                    *id,
                    LiveAsm {
                        key,
                        state: Arc::new(state),
                        builds,
                        done: HashMap::new(),
                        source: None,
                    },
                );
            }
        }
        if let Some(l) = ws.assemblies.get_mut(id) {
            let mut i = 0;
            while i < l.builds.len() {
                if let Some(b) = l.builds[i].1.poll() {
                    let (e, _) = l.builds.remove(i);
                    l.done.insert(e, b);
                } else {
                    i += 1;
                }
            }
            if l.builds.is_empty() && l.source.is_none() {
                l.source = Some(cadrs_core::drawing_assembly::source_of(
                    &doc.doc, *id, &l.state, &l.done,
                ));
            }
        }
    }
    // Part Studios: the ones with a source, and the ones cut list tables list (#318).
    let mut studios: Vec<ElementId> = d
        .sources
        .iter()
        .map(|s| ElementId(s.element))
        .filter(|e| !asms.contains(e))
        .collect();
    for c in d
        .sheets
        .iter()
        .flat_map(|s| s.tables.iter())
        .filter_map(|t| t.cut_list.as_ref())
    {
        let e = ElementId(c.studio);
        if !studios.contains(&e) && !asms.contains(&e) {
            studios.push(e);
        }
    }
    for id in &studios {
        let Some(el) = doc.doc.element(*id) else {
            ws.live.remove(id);
            continue;
        };
        if !matches!(el.kind, ElementKind::PartStudio { .. }) {
            continue;
        }
        // The state is compared only when the document changed (or on first sight).
        if dirty || !ws.live.contains_key(id) {
            let Some(state) = StudioState::of(el) else {
                continue;
            };
            let key = state_key(&state);
            if ws.live.get(id).is_none_or(|l| l.key != key) {
                let build = Some(cadrs_core::rebuild::request(state.features.clone()));
                ws.live.insert(
                    *id,
                    Live {
                        key,
                        state: Arc::new(state),
                        build,
                        source: None,
                    },
                );
            }
        }
        if let Some(l) = ws.live.get_mut(id)
            && let Some(p) = &mut l.build
            && let Some(b) = p.poll()
        {
            l.source = Some(source_of(*id, &l.state, &b));
            l.build = None;
        }
    }
    let stale = d.out_of_date(&|v| ws.live_view_hash(v));
    if ws.stale != stale {
        ws.stale = stale;
    }
    let stale_boms = d.stale_boms(&|r| ws.live_hash(r));
    if ws.stale_boms != stale_boms {
        // (The tooltip says "tables" for them when a cut list is among them.)
        ws.cut_lists_stale = stale_boms.iter().any(|(sheet, t)| {
            d.sheet(*sheet)
                .and_then(|s| s.tables.iter().find(|x| x.id == *t))
                .is_some_and(|x| x.cut_list.is_some())
        });
        ws.stale_boms = stale_boms;
    }
    // A driving dimension's change shown as soon as the rebuild has it (the view goes out of
    // date); with every rebuild done and the view still current, there is nothing to show.
    // The driving dimension's change undone: its update isn't waited for, and one under way
    // is dropped (it would show the change undone; the views stay as they are). Another step
    // since (the Update button pressed before the rebuild had the change, another edit): the
    // update still comes, as a step of its own, since it can no longer join the change.
    let history = &doc.history;
    let last = history.last_step();
    if let Some(s) = ws.drive_step {
        if !history.has_step(s) {
            ws.drive_step = None;
            ws.update_when_stale = None;
        } else if last != Some(s) {
            ws.drive_step = None;
        }
    }
    if let Some(s) = ws.pending.as_ref().and_then(|p| p.join) {
        if !history.has_step(s) {
            ws.pending = None;
        } else if last != Some(s)
            && let Some(p) = ws.pending.as_mut()
        {
            p.join = None;
        }
    }
    if let Some(v) = ws.update_when_stale {
        let building = ws.live.values().any(|l| l.build.is_some())
            || ws.assemblies.values().any(|a| !a.builds.is_empty());
        // (While another update is being made, after it.)
        if ws.stale.contains(&v) && ws.pending.is_none() {
            ws.update_when_stale = None;
            let studio = d.view(v).map(|(_, x)| x.reference.element);
            commands.queue(move |w: &mut World| start_update_of(w, studio));
        } else if !ws.stale.contains(&v) && !dirty && !building && ws.pending.is_none() {
            ws.update_when_stale = None;
            ws.drive_step = None;
        }
    }
}

/// Starts updating the active drawing from the workspace (the Update button, Ctrl+Q): projects
/// its out-of-date views; [`drive_update`] applies the update when they are done.
pub fn start_update(world: &mut World) {
    start_update_of(world, None);
}

/// Starts updating the active drawing's views of model `only` (all of its out-of-date views
/// and tables for `None`): after a driving dimension, the views of the studio it changed. All
/// of them, those already out of date before the change too: the drawing keeps one state of
/// each studio, which every view of it shows.
fn start_update_of(world: &mut World, only: Option<uuid::Uuid>) {
    let Some((drawing, d)) = world
        .get_resource::<ActiveDocument>()
        .and_then(|doc| active_drawing(doc).map(|(id, d)| (id, d.clone())))
    else {
        return;
    };
    let ws = world.resource::<Workspace>();
    let stale: Vec<ViewId> = ws
        .stale
        .iter()
        .copied()
        .filter(|id| {
            only.is_none_or(|el| d.view(*id).is_some_and(|(_, v)| v.reference.element == el))
        })
        .collect();
    if ws.pending.is_some() || (stale.is_empty() && (only.is_some() || ws.stale_boms.is_empty())) {
        return;
    }
    // Only BOM tables are out of date (P3C.5): their new rows, at once.
    if stale.is_empty() {
        let op = world.get_resource::<ActiveDocument>().map(|doc| {
            cadrs_core::drawing_source::with_bom_tables(
                &doc.doc,
                &d,
                cadrs_drawing::DrawingOp::Batch {
                    ops: Vec::new(),
                    label: "Update from this workspace".into(),
                },
            )
        });
        if let Some(op) = op {
            // (Only tables: never a driving dimension's update, which is of a studio's views.)
            execute_update(world, drawing, op, None);
        }
        return;
    }
    let mut sources: Vec<ModelSource> = Vec::new();
    let mut work = Vec::new();
    let mut asm_work = Vec::new();
    for id in stale {
        let Some((_, v)) = d.view(id) else { continue };
        let studio = ElementId(v.reference.element);
        // An assembly view (P3C.5).
        if let Some(live) = ws.assemblies.get(&studio) {
            let Some(src) = &live.source else { continue };
            if !sources.iter().any(|s| s.element == src.element) {
                sources.push(src.clone());
            }
            asm_work.push((id, v.clone(), live.state.clone()));
            continue;
        }
        let Some(live) = ws.live.get(&studio) else {
            continue;
        };
        let Some(src) = &live.source else { continue };
        if !sources.iter().any(|s| s.element == src.element) {
            sources.push(src.clone());
        }
        work.push((id, v.clone(), live.state.clone()));
    }
    let cache = world.resource::<ViewCache>();
    let asm_views: Vec<(ViewId, Old, PendingView)> = asm_work
        .into_iter()
        .map(|(id, v, state)| {
            use cadrs_core::drawing_assembly::{AssemblyState, request};
            let old = match cache.geometry(&v) {
                Some(g) => Old::Known(Some(g)),
                None => match d
                    .source(v.reference.element)
                    .and_then(|s| AssemblyState::parse(&s.snapshot))
                {
                    Some(st) => Old::Pending(request(st, &v)),
                    None => Old::Known(None),
                },
            };
            (id, old, request((*state).clone(), &v))
        })
        .collect();
    let mut views: Vec<(ViewId, Old, PendingView)> = work
        .into_iter()
        .map(|(id, v, state)| {
            // What the view showed: its cached geometry, else a projection of the drawing's state
            // (a view on a sheet not shown since the drawing was opened).
            let old = match cache.geometry(&v) {
                Some(g) => Old::Known(Some(g)),
                None => match d
                    .source(v.reference.element)
                    .and_then(|s| StudioState::parse(&s.snapshot))
                {
                    Some(st) => Old::Pending(cadrs_core::views::request(
                        st.features.clone(),
                        ViewCache::request(&st, &v),
                    )),
                    None => Old::Known(None),
                },
            };
            let req = ViewCache::request(&state, &v);
            (
                id,
                old,
                cadrs_core::views::request(state.features.clone(), req),
            )
        })
        .collect();
    views.extend(asm_views);
    let mut ws = world.resource_mut::<Workspace>();
    // Only the update a driving dimension started joins its undo step. The Update button
    // pressed before the rebuild has the change is a step of its own; the update that shows
    // the change still follows (`track_workspace`), as another, since a step now lies between.
    let join = if only.is_some() {
        ws.drive_step.take()
    } else {
        None
    };
    ws.pending = Some(PendingUpdate {
        drawing,
        sources,
        views,
        done: Vec::new(),
        join,
        tables: only.is_none(),
    });
}

/// Applies an update once its projections are done.
fn drive_update(world: &mut World) {
    let finished = {
        let mut ws = world.resource_mut::<Workspace>();
        let Some(p) = &mut ws.pending else { return };
        let mut i = 0;
        while i < p.views.len() {
            if let Old::Pending(o) = &p.views[i].1
                && let Some(r) = o.poll()
            {
                p.views[i].1 = Old::Known(r.ok());
            }
            if matches!(p.views[i].1, Old::Pending(_)) {
                i += 1;
                continue;
            }
            match p.views[i].2.poll() {
                Some(r) => {
                    let (id, old, _) = p.views.remove(i);
                    let old = match old {
                        Old::Known(g) => g,
                        Old::Pending(_) => None,
                    };
                    match r {
                        Ok(g) => p.done.push((id, old, g)),
                        Err(e) => warn!("Update: a view didn't project: {e}"),
                    }
                }
                None => i += 1,
            }
        }
        p.views.is_empty()
    };
    if !finished {
        return;
    }
    let Some(p) = world.resource_mut::<Workspace>().pending.take() else {
        return;
    };
    // The models changed while the views were projected (an undo, another edit): the update
    // would show what they no longer are. Dropped; the views stay out of date and update
    // from what the models are now.
    {
        let ws = world.resource::<Workspace>();
        let moved = p.sources.iter().any(|s| {
            ws.live_source(ElementId(s.element))
                .is_some_and(|now| now.snapshot != s.snapshot || now.parts != s.parts)
        });
        if moved {
            return;
        }
    }
    let Some(d) = world
        .get_resource::<ActiveDocument>()
        .and_then(|doc| doc.doc.element(p.drawing)?.drawing_data().cloned())
    else {
        return;
    };
    let models: Vec<(ViewId, Option<&dyn ViewModel>, &dyn ViewModel)> = p
        .done
        .iter()
        .map(|(id, old, new)| {
            (
                *id,
                old.as_deref().map(|g| g as &dyn ViewModel),
                &**new as &dyn ViewModel,
            )
        })
        .collect();
    let op = cadrs_drawing::update::update_op(&d, p.sources.clone(), &models);
    // With the BOM tables of the assemblies (P3C.5, D14.8), in the same step.
    let op = match world.get_resource::<ActiveDocument>() {
        Some(doc) if p.tables => cadrs_core::drawing_source::with_bom_tables(&doc.doc, &d, op),
        _ => op,
    };
    // The new projections are what the views show after the update.
    {
        let mut cache = world.resource_mut::<ViewCache>();
        for (id, _, g) in &p.done {
            if let Some((_, v)) = d.view(*id)
                && let Some(src) = p.sources.iter().find(|s| s.element == v.reference.element)
            {
                let key = if src.assembly.is_some() {
                    ViewCache::assembly_key_with(&src.snapshot, v)
                } else {
                    ViewCache::key_with(&src.snapshot, v)
                };
                cache.insert(key, g.clone());
            }
        }
    }
    execute_update(world, p.drawing, op, p.join);
    // Annotations of the old model are no longer selected or dragged.
    let mut ann = world.resource_mut::<super::annotations::AnnotationUi>();
    ann.drag = None;
    ann.drag_preview = None;
}

/// Applies an update of `drawing`. One a driving dimension brought joins that change's undo
/// step `join` ([`Workspace::drive_step`]) when it directly follows it.
fn execute_update(
    world: &mut World,
    drawing: ElementId,
    op: cadrs_drawing::DrawingOp,
    join: Option<u64>,
) {
    let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
        return;
    };
    match doc.execute(&cadrs_core::commands::EditDrawing {
        element: drawing,
        op,
    }) {
        Ok(()) => {
            if let Some(step) = join {
                doc.join_last(step);
            }
        }
        Err(e) => warn!("Update refused: {e}"),
    }
}

/// The Update button's normal colours (kept when it turns gold).
#[derive(Component, Clone)]
struct NormalVisuals(cadrs_ui::Visuals);

/// Onshape's gold (`ex3-step8.png`), a shade deeper so the glyph reads on white.
pub fn gold() -> Color {
    Color::srgb_u8(0xe6, 0xa5, 0x00)
}

/// Gold while the drawing is out of date, with a tooltip that says so.
#[allow(clippy::type_complexity)]
fn sync_update_button(
    ws: Res<Workspace>,
    mut q: Query<(
        Entity,
        &Name,
        &mut cadrs_ui::Visuals,
        Option<&NormalVisuals>,
        Option<&Tooltip>,
    )>,
    mut commands: Commands,
) {
    for (e, name, mut vis, normal, tip) in &mut q {
        if name.as_str() != "drawing-update" {
            continue;
        }
        let Some(normal) = normal.cloned() else {
            commands.entity(e).insert(NormalVisuals(vis.clone()));
            continue;
        };
        let n = ws.stale.len() + ws.stale_boms.len();
        // Gold glyph on the usual button (`ex3-step8.png`: the icon itself turns gold).
        let want = if n > 0 {
            let mut v = normal.0.clone();
            v.foreground = cadrs_ui::StateColors::new(
                gold(),
                Color::srgb_u8(0xc9, 0x8e, 0x00),
                Color::srgb_u8(0xc9, 0x8e, 0x00),
                gold(),
            );
            v
        } else {
            normal.0.clone()
        };
        if *vis != want {
            *vis = want;
        }
        let text = match (n, ws.updating()) {
            (_, true) => tr("drawing-update-updating"),
            (0, _) => tr("drawing-update-up-to-date"),
            (_, _) if !ws.stale_boms.is_empty() => {
                let v = ws.stale.len();
                let b = ws.stale_boms.len();
                // BOM tables, or tables when a cut list is among them.
                let tables = match (b, ws.cut_lists_stale) {
                    (1, false) => tr("drawing-update-one-bom-table"),
                    (_, false) => {
                        tr_with("drawing-update-bom-tables", &[("count", &b.to_string())])
                    }
                    (1, true) => tr("drawing-update-one-table"),
                    (_, true) => tr_with("drawing-update-tables", &[("count", &b.to_string())]),
                };
                match v {
                    0 => tr_with("drawing-update-tables-stale", &[("tables", &tables)]),
                    _ => {
                        let views = if v == 1 {
                            tr("drawing-update-one-view")
                        } else {
                            tr_with("drawing-update-views", &[("count", &v.to_string())])
                        };
                        tr_with(
                            "drawing-update-views-tables-stale",
                            &[("views", &views), ("tables", &tables)],
                        )
                    }
                }
            }
            (1, _) => tr("drawing-update-one-view-stale"),
            (n, _) => tr_with("drawing-update-views-stale", &[("count", &n.to_string())]),
        };
        let want_tip = Tooltip::new(text);
        if !tip.is_some_and(|t| t.says_the_same(&want_tip)) {
            commands.entity(e).insert(want_tip);
        }
    }
}
