//! What the shared part knows of the Simulation panel, a crate above this one
//! (`cadrs_app_simulation`, issue #412): the rows the assembly's Instances list makes room for,
//! and the load dialog's state, which the assembly's triad steps aside for. The area fills and
//! keeps them.

use bevy::prelude::*;
use cadrs_core::ElementId;
use cadrs_core::simulation::SimLoad;

/// The "Loads (n)" header row of the Instances list (spawned by the document shell).
#[derive(Component)]
pub struct LoadsHeader;

/// The container of the assembly's load rows (spawned by the document shell).
#[derive(Component)]
pub struct LoadRows;

/// The load dialog open: the load being made or edited.
#[derive(Resource, Debug, Clone)]
pub struct LoadSession {
    pub element: ElementId,
    pub load: SimLoad,
    pub editing: bool,
    /// The value field's text ("100 N"), and whether it doesn't read.
    pub text: String,
    pub text_error: bool,
}
