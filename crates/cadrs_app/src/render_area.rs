//! What the shared part knows of the Render Studio tab, a crate above this one
//! (`cadrs_app_render`, issue #412): which element a new Render Studio renders. The area does
//! the rest.

use cadrs_core::{ElementId, ElementKind};

use crate::ActiveDocument;

/// The source tab for a new Render Studio: the active tab if it is a Part Studio or an
/// Assembly, else the first one.
pub fn default_source(doc: &ActiveDocument) -> Option<ElementId> {
    let is_3d = |e: &cadrs_core::Element| {
        matches!(
            e.kind,
            ElementKind::PartStudio { .. } | ElementKind::Assembly
        )
    };
    doc.active_element()
        .filter(|e| is_3d(e))
        .or_else(|| doc.doc.elements.iter().find(|e| is_3d(e)))
        .map(|e| e.id)
}
