//! What the shared part knows of the Variable Studio tab, a crate above this one
//! (`cadrs_app_variable_studio`, issue #412): the Insert Variable Studio dialog's state, whose
//! document browser is [`crate::linked`]'s. The area opens and keeps it.

use bevy::prelude::*;
use cadrs_core::ElementId;
use uuid::Uuid;

use crate::linked::Browse;

/// The Insert Variable Studio dialog's state.
#[derive(Resource, Debug, Clone)]
pub struct InsertSession {
    /// The Variable Studio it inserts into.
    pub studio: ElementId,
    /// 0: Current document, 1: Other documents.
    pub tab: usize,
    pub browse: Browse,
    /// The source studio picked (in this document, or in the opened one).
    pub source: Option<ElementId>,
    /// The variables picked; empty: the whole table.
    pub only: Vec<String>,
    /// Change version: the inserted table the pick replaces.
    pub replace: Option<Uuid>,
}
