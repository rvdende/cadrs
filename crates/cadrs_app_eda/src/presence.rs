//! What the people one edits with see of the Schematic's and Layout's tools
//! (`cadrs_app::eda_area::Presence`, read by `cadrs_app::collab::presence`).

use bevy::prelude::*;
use cadrs_app::eda_area::{Mode, Presence};
use cadrs_eda::units::Pt;

use crate::eda::layout_tools::{DrawKind, LayoutState, Tool as LayTool};
use crate::eda::schematic_tools::{SchState, Tool as SchTool};

pub(crate) const PRESENCE: Presence = Presence {
    doing,
    draft,
    selected,
};

/// What the tool is doing, in a few words ("Routing GND"), else how much is selected; empty
/// while nothing in particular.
fn doing(world: &World, mode: Mode) -> String {
    let selected = |n: usize| match n {
        0 => String::new(),
        n => format!("{n} selected"),
    };
    match mode {
        Mode::Schematic => {
            let Some(s) = world.get_resource::<SchState>() else {
                return String::new();
            };
            if s.moving.is_some() {
                return "Moving".into();
            }
            match &s.tool {
                SchTool::Select => selected(s.selection.len()),
                SchTool::Place(sym) => {
                    let name = sym.id.rsplit(':').next().unwrap_or(&sym.id);
                    format!("Placing {name}")
                }
                SchTool::Wire(_) => "Wiring".into(),
                SchTool::Label(_) | SchTool::GlobalLabel(_) => "Placing a label".into(),
                SchTool::NoConnect => "Marking no-connects".into(),
                SchTool::Paste(_) => "Pasting".into(),
                SchTool::Text(_) => "Placing text".into(),
            }
        }
        Mode::Layout => {
            let Some(s) = world.get_resource::<LayoutState>() else {
                return String::new();
            };
            match &s.tool {
                LayTool::Select => selected(s.selection.len()),
                LayTool::Outline(_) => "Drawing the outline".into(),
                LayTool::Route { net, .. } if net.is_empty() => "Routing".into(),
                LayTool::Route { net, .. } => format!("Routing {net}"),
                LayTool::Zone { net, .. } => format!("Drawing a {net} zone"),
                LayTool::Draw { kind, .. } => match kind {
                    DrawKind::Line => "Drawing a line".into(),
                    DrawKind::Rect => "Drawing a rectangle".into(),
                    DrawKind::Circle => "Drawing a circle".into(),
                },
                LayTool::Polygon(_) => "Drawing a polygon".into(),
                LayTool::Text(_) => "Placing text".into(),
                LayTool::Graphic(_) => "Placing artwork".into(),
                LayTool::Keepout { .. } => "Drawing a keep-out".into(),
                LayTool::Measure { .. } => "Measuring".into(),
            }
        }
        _ => String::new(),
    }
}

/// The shape being drawn, not made yet: the schematic's wire, or the layout's route, zone or
/// outline so far (design nm).
fn draft(world: &World, mode: Mode) -> Option<Vec<Pt>> {
    match mode {
        Mode::Schematic => match &world.get_resource::<SchState>()?.tool {
            SchTool::Wire(pts) => Some(pts.clone()),
            _ => None,
        },
        Mode::Layout => match &world.get_resource::<LayoutState>()?.tool {
            LayTool::Route { runs, .. } => {
                Some(runs.iter().flat_map(|(_, p)| p.iter().copied()).collect())
            }
            LayTool::Zone { pts, .. } | LayTool::Polygon(pts) | LayTool::Keepout { pts, .. } => {
                Some(pts.clone())
            }
            LayTool::Outline(Some(p)) | LayTool::Draw { start: Some(p), .. } => Some(vec![*p]),
            LayTool::Measure { a: Some(a), b } => {
                Some([Some(*a), *b].into_iter().flatten().collect())
            }
            _ => None,
        },
        _ => None,
    }
}

/// The selected schematic or layout items' ids.
fn selected(world: &World, mode: Mode) -> Vec<u128> {
    match mode {
        Mode::Schematic => world
            .get_resource::<SchState>()
            .map(|s| {
                use cadrs_eda::sch_edit::SchItem as I;
                s.selection
                    .iter()
                    .map(|i| match i {
                        I::Symbol(u)
                        | I::Field(u, _)
                        | I::Wire(u)
                        | I::Bus(u)
                        | I::Junction(u)
                        | I::NoConnect(u)
                        | I::Label(u)
                        | I::Note(u)
                        | I::Drawing(u) => u.as_u128(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Mode::Layout => world
            .get_resource::<LayoutState>()
            .map(|s| s.selection.iter().map(|i| i.id().as_u128()).collect())
            .unwrap_or_default(),
        _ => vec![],
    }
}
