//! The PCB Studio, a native board's Schematic and Layout views, and boards in Part Studios and
//! assemblies (editing a derived board's layout in the 3D view, fitting it to the parts
//! around it), as a crate above the app's shared part, `cadrs_app` (issue #412): an edit here
//! rebuilds this crate and the link, not `cadrs_app`. The shared part can't name this crate:
//! what it calls here is registered with it ([`area`]), and what it reads of the views shown
//! is `cadrs_app::eda_area`. The `cadrs` binary adds [`EdaAreaPlugin`].

mod area;
mod board_fit;
mod board_in_studio;
mod eda;
#[cfg(not(target_arch = "wasm32"))]
mod mcp_board;
mod pcb;
mod presence;

/// The user's part libraries, which the binary loads from its data folder.
pub use eda::libraries::UserLibraries;

use bevy::prelude::*;

/// The PCB Studio and the boards' views and tools.
pub struct EdaAreaPlugin;

impl Plugin for EdaAreaPlugin {
    fn build(&self, app: &mut App) {
        area::register(app);
        app.add_plugins((
            board_in_studio::BoardInStudioPlugin,
            board_fit::BoardFitPlugin,
            pcb::PcbPlugin,
            eda::EdaPlugin,
        ));
    }
}
