//! The areas of the app that are crates of their own, above `cadrs_app` (issue #412): an edit
//! in one rebuilds that crate and this link, not the app's shared part. Their plugins go in
//! after [`cadrs_app::CadrsAppPlugin`], and register with it what it calls in them
//! (`cadrs_app::areas`).

use bevy::prelude::*;

/// Every area's plugin: the CAM Studio (`cadrs_app_cam`), the Drawing tab
/// (`cadrs_app_drawing`), the PCB Studio with the boards' views (`cadrs_app_eda`), the
/// social side (`cadrs_app_social`), the Simulation panel (`cadrs_app_simulation`), the Render
/// Studio (`cadrs_app_render`) and the Variable Studio (`cadrs_app_variable_studio`).
pub struct AreaPlugins;

impl Plugin for AreaPlugins {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            cadrs_app_cam::CamUiPlugin,
            cadrs_app_drawing::DrawingPlugin,
            cadrs_app_eda::EdaAreaPlugin,
            cadrs_app_social::SocialAreaPlugin,
            cadrs_app_simulation::SimulationPlugin,
            cadrs_app_render::RenderUiPlugin,
            cadrs_app_variable_studio::VariableStudioUiPlugin,
        ));
    }
}
