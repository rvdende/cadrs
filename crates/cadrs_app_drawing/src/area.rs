//! What the app's shared part calls in the Drawing tab, registered with it (`cadrs_app::areas`,
//! `cadrs_app::drawing_area`, `cadrs_app::linked::InsertViewBrowser`), and what this tab tells
//! it of the sheet it shows ([`DrawingShown`], for other people's pointers and the Reference
//! manager's place).

use bevy::prelude::*;
use cadrs_app::ActiveDocument;
use cadrs_app::areas::{RegisterArea, Steps, TabArea};
use cadrs_app::drawing_area::{DrawingCalls, DrawingShown, ShownSheet, ShownView};
use cadrs_app::linked::{Browse, InsertViewBrowser, Opened};
use cadrs_app::viewport::{ActiveKind, ViewportRect};

use crate::view_tools::{InsertViewState, ViewTool};
use crate::views::{ViewCache, sheet_bounds};
use crate::{DrawingUi, active_drawing, current_view, sheet_area, sheet_to_screen};

pub(crate) fn register(app: &mut App) {
    app.tab_area(
        ActiveKind::Drawing,
        TabArea {
            toolbar: crate::toolbar::drawing_toolbar,
            // The feature panel is hidden on a drawing: the Sheets flyout takes its place.
            panel: None,
        },
    )
    .script_steps(Steps {
        mine: crate::script::mine,
        run: crate::script::run,
    })
    .script_probe(crate::script::probe)
    .insert_resource(DrawingCalls {
        create: crate::create_dialog::open_create_drawing,
        create_of_part: crate::create_dialog::open_create_drawing_of_part,
        create_of_flat: crate::create_dialog::open_create_drawing_flat,
        export: crate::export_dialog::open_drawing_export,
    })
    .insert_resource(InsertViewBrowser {
        browse,
        shows_current,
        show_current,
    })
    .add_systems(Update, publish_shown.after(crate::apply_sheet_camera));
    #[cfg(not(target_arch = "wasm32"))]
    app.mcp_calls(crate::mcp::calls);
}

fn browse(world: &mut World) -> Option<Mut<'_, Browse>> {
    world
        .get_resource_mut::<InsertViewState>()
        .map(|s| s.map_unchanged(|s| &mut s.browse))
}

fn shows_current(world: &World) -> bool {
    world
        .get_resource::<InsertViewState>()
        .is_some_and(|s| s.current_graph || s.current.is_some())
}

fn show_current(world: &mut World, opened: Opened) {
    if let Some(mut s) = world.get_resource_mut::<InsertViewState>() {
        s.current = Some(opened);
        s.current_graph = false;
    }
}

/// What the view tool is doing, in a few words.
fn doing(tool: &ViewTool) -> Option<&'static str> {
    match tool {
        ViewTool::None => None,
        ViewTool::Insert => Some("Inserting a view"),
        ViewTool::Projected { .. } => Some("Projecting a view"),
        ViewTool::Auxiliary { .. } => Some("Adding an auxiliary view"),
        ViewTool::Section { .. } => Some("Adding a section view"),
        _ => Some("Editing views"),
    }
}

/// Keeps [`DrawingShown`] up to date (it changes only when what it says does).
fn publish_shown(
    doc: Option<Res<ActiveDocument>>,
    kind: Res<ActiveKind>,
    ui: Res<DrawingUi>,
    rect: Res<ViewportRect>,
    cache: Option<Res<ViewCache>>,
    mut shown: ResMut<DrawingShown>,
) {
    // Nothing it is made from changed (a closed document is a change: its resource is gone,
    // which change detection doesn't see), so neither has it.
    let changed = doc.as_ref().is_none_or(|d| d.is_changed())
        || cache.as_ref().is_some_and(|c| c.is_changed())
        || kind.is_changed()
        || ui.is_changed()
        || rect.is_changed();
    if !changed {
        return;
    }
    let on_drawing = *kind == ActiveKind::Drawing;
    let sheet = doc.as_deref().filter(|_| on_drawing).and_then(|doc| {
        let ((drawing, sheet), view) = current_view(doc, &ui)?;
        let (id, d) = active_drawing(doc)?;
        let area = sheet_area(&rect, &ui);
        let views = d
            .sheets
            .get(ui.sheet_index(id, d))
            .map(|s| {
                s.views
                    .iter()
                    .map(|v| {
                        let g = cache.as_deref().and_then(|c| c.geometry(v));
                        let (lo, hi) = sheet_bounds(v, g.as_deref());
                        ShownView {
                            name: v.name.clone(),
                            lo,
                            hi,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(ShownSheet {
            drawing,
            sheet,
            origin: sheet_to_screen(view, area, Vec2::ZERO),
            ppm: view.ppm,
            area,
            pointer: ui.pointer,
            views,
        })
    });
    let new = DrawingShown {
        sheet,
        doing: on_drawing.then(|| doing(&ui.tool)).flatten(),
        left_pane: if on_drawing && ui.sheets_open {
            crate::panels::SHEETS_WIDTH
        } else {
            0.0
        },
    };
    shown.set_if_neq(new);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_sheet_places_points_as_the_sheet_view_does() {
        let view = crate::SheetView {
            center: Vec2::new(200.0, 150.0),
            ppm: 1.5,
            fitted: false,
        };
        let area = Rect::new(100.0, 50.0, 900.0, 650.0);
        let shown = ShownSheet {
            drawing: cadrs_core::ElementId(uuid::Uuid::nil()),
            sheet: cadrs_drawing::SheetId(uuid::Uuid::nil()),
            origin: sheet_to_screen(view, area, Vec2::ZERO),
            ppm: view.ppm,
            area,
            pointer: None,
            views: Vec::new(),
        };
        for p in [Vec2::ZERO, Vec2::new(12.5, 80.0), Vec2::new(420.0, 297.0)] {
            let (a, b) = (shown.to_screen(p), sheet_to_screen(view, area, p));
            assert!(a.distance(b) < 1e-3, "{p}: {a} vs {b}");
        }
    }
}
