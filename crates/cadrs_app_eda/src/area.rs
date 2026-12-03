//! What the app's shared part calls in the PCB Studio and the boards' Schematic and Layout,
//! registered with it (`cadrs_app::areas`, `cadrs_app::eda_area`), and what this area tells
//! the 3D view ([`EdaShown`]).

use bevy::prelude::*;
use cadrs_app::ActiveDocument;
use cadrs_app::areas::{RegisterArea, Steps, TabArea, TabPanel};
use cadrs_app::eda_area::{BoardThumbnail, Eda2d, EdaCalls, EdaShown, Mode};
use cadrs_app::viewport::ActiveKind;
use cadrs_core::ElementId;
use cadrs_core::pcb::BoardId;

use crate::board_fit::{AlignStep, FitState};
use crate::eda::layout_tools::LayoutState;
use crate::pcb::view::PcbScene;

pub(crate) fn register(app: &mut App) {
    app.tab_area(
        ActiveKind::PcbStudio,
        TabArea {
            toolbar: crate::pcb::toolbar,
            // P3H.3: the PCB Studio's Boards/Components panel.
            panel: Some(TabPanel {
                fill: crate::pcb::panel,
                width: crate::pcb::PANEL_W,
            }),
        },
    )
    .script_steps(Steps {
        mine: steps_mine,
        run: steps_run,
    })
    .script_probe(crate::eda::view_probe)
    .insert_resource(EdaCalls {
        begin_edit: crate::board_in_studio::begin_edit,
        create_from_sketch: crate::board_in_studio::create_from_sketch,
        unlink_outline: crate::board_in_studio::unlink_outline,
        link_outline: crate::board_in_studio::link_outline_menu,
        show_layout,
        fit_points: |world| {
            world
                .get_resource::<PcbScene>()
                .map_or_else(|| vec![Vec3::ZERO], |s| s.fit_points())
        },
        presence: crate::presence::PRESENCE,
        thumbnail: BoardThumbnail {
            bodies: |world, e, b, board| {
                crate::pcb::view::board_view_bodies(
                    world,
                    e,
                    b,
                    board,
                    &mut std::collections::hash_map::DefaultHasher::new(),
                )
            },
            body_mesh: |body, view, base| crate::pcb::view::body_mesh(body, view, base, 0),
            skins: board_skins,
        },
    })
    // At the frame's end, after the tools and the scene have changed: the 3D view's keys and
    // hover read it the next frame (they had no order against the tools before either).
    .add_systems(Last, publish_shown);
    #[cfg(not(target_arch = "wasm32"))]
    app.mcp_calls(crate::mcp_board::calls);
}

/// The scenario steps that are this area's: `board …` (boards in Part Studios), run where the
/// shared part's own steps are; `pcb-…` and `eda-…`, which the PCB Studio's and the views'
/// own systems read from the script's messages.
fn steps_mine(text: &str) -> bool {
    text.starts_with("board ")
        || crate::pcb::is_script_command(text)
        || crate::eda::is_script_command(text)
}

fn steps_run(world: &mut World, text: &str) {
    if let Some(rest) = text.strip_prefix("board ") {
        crate::board_in_studio::script(world, rest.trim());
    }
}

fn show_layout(world: &mut World, studio: ElementId, board: BoardId) {
    crate::pcb::show_board(world, studio, board);
    crate::eda::set_mode_of(world, studio, board, Mode::Layout);
}

fn board_skins(
    world: &mut World,
    e: ElementId,
    b: BoardId,
    thickness: f64,
) -> Vec<(Handle<Mesh>, Handle<StandardMaterial>)> {
    let design = crate::eda::design(world.resource::<ActiveDocument>(), e, b).cloned();
    design
        .map(|d| crate::pcb::view::skins(world, &d, thickness))
        .unwrap_or_default()
        .into_iter()
        .map(|(_, mesh, material)| (mesh, material))
        .collect()
}

/// Keeps [`EdaShown`] up to date (it changes only when what it says does).
fn publish_shown(
    eda: Res<Eda2d>,
    layout: Res<LayoutState>,
    fit: Res<FitState>,
    scene: Option<Res<PcbScene>>,
    mut shown: ResMut<EdaShown>,
) {
    let footprint_selected = eda.plane().is_some()
        && layout
            .selection
            .iter()
            .any(|i| matches!(i, cadrs_eda::board_edit::BoardItem::Footprint(_)));
    let align_waits = fit.align != AlignStep::Off;
    if shown.footprint_selected != footprint_selected || shown.align_waits != align_waits {
        shown.footprint_selected = footprint_selected;
        shown.align_waits = align_waits;
    }
    if let Some(scene) = scene.filter(|s| s.is_changed()) {
        let pts = scene.fit_points();
        if shown.fit_points != pts {
            shown.fit_points = pts;
        }
    }
}
