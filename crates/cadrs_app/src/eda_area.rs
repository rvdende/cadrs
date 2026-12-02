//! What the shared part knows of the PCB Studio and its Schematic and Layout views, an area
//! above it (`cadrs_app_eda`, issue #412): the board or component shown and how
//! ([`Eda2d`], [`EdaUi`], [`EdaPointer`], which the area keeps), a derived board's layout
//! edited in a 3D view ([`BoardEditing`]), the board instances of an assembly, what the area
//! tells the 3D view ([`EdaShown`]) and what the rest of the app opens in it ([`EdaCalls`]).
//! A build without the area (this crate's own tests) shows no board, and opens nothing.

use std::collections::HashMap;

use bevy::prelude::*;
use cadrs_core::derived::DerivedFeature;
use cadrs_core::pcb::BoardId;
use cadrs_core::pcb::board3d::BoardView;
use cadrs_core::{ElementId, FeatureId, FeatureKind, PartId};
use cadrs_eda::view::View;

use crate::ActiveDocument;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    #[default]
    Schematic,
    Layout,
    ThreeD,
    /// A component's symbol editor.
    Symbol,
    /// A component's footprint editor.
    Footprint,
}

/// What a view shows: a native board, or a component being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    Board(BoardId),
    Component(cadrs_core::pcb::ComponentId),
}

/// The board or component whose view is shown this frame, and in which mode (`None`: not a
/// native board, or not the PCB Studio). Read by the 3D viewport to keep its hands off in 2D.
/// The second field is set when the Layout's tools run **on a board in the 3D view** instead
/// (a derived board's layout edited in a Part Studio): the
/// view stays 3D and the pointer is mapped onto the board's face
/// (`cadrs_app_eda`'s `board_in_studio`).
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq)]
pub struct Eda2d(pub Option<(ElementId, Subject, Mode)>, pub LayoutHost);

/// Where the Layout's tools work: the PCB Studio's flat
/// view, or a board in a 3D view (a Part Studio's derived board, an assembly's board instance),
/// the pointer mapped onto its face. Either way they commit `SetDesign` on the PCB Studio.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LayoutHost {
    #[default]
    Flat,
    Plane(PlaneHost),
}

/// A board copy in a Part Studio whose layout the Layout's tools edit: the copy, its board
/// frame (the layout's origin and axes on its bottom face) and its thickness (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneHost {
    pub target: BoardTarget,
    pub frame: cadrs_sketch::PlaneFrame,
    pub thickness: f64,
}

impl Eda2d {
    /// A 2D view (not the 3D one) is on screen.
    pub fn flat(&self) -> bool {
        self.1 == LayoutHost::Flat && matches!(self.0, Some((_, _, m)) if m != Mode::ThreeD)
    }

    /// The Layout's tools run on a board in a Part Studio's 3D view.
    pub fn plane(&self) -> Option<&PlaneHost> {
        match &self.1 {
            LayoutHost::Plane(h) => Some(h),
            LayoutHost::Flat => None,
        }
    }

    /// The shown native board: (tab, board, mode).
    pub fn board(&self) -> Option<(ElementId, BoardId, Mode)> {
        match self.0? {
            (el, Subject::Board(b), m) => Some((el, b, m)),
            _ => None,
        }
    }

    /// The component being edited: (tab, component, mode).
    pub fn component(&self) -> Option<(ElementId, cadrs_core::pcb::ComponentId, Mode)> {
        match self.0? {
            (el, Subject::Component(c), m) => Some((el, c, m)),
            _ => None,
        }
    }
}

/// View state of the 2D views (not saved, not undone).
#[derive(Resource, Default, Debug)]
pub struct EdaUi {
    pub modes: HashMap<(ElementId, Subject), Mode>,
    /// Per subject and mode: the view, and whether it is still the fitted one.
    pub views: HashMap<(ElementId, Subject, Mode), (View, bool)>,
    /// The box each fitted schematic view was fitted to: it stays fitted to that box (as the
    /// area resizes) while what is drawn grows, until fit (F) takes the drawing's box again.
    pub fit_boxes: HashMap<(ElementId, Subject, Mode), cadrs_eda::units::Bounds>,
    /// The component being edited in a studio (a click on it under Components); a click on a
    /// board goes back to the board.
    pub editing: HashMap<ElementId, cadrs_core::pcb::ComponentId>,
    /// A right- or middle-drag in progress: where the pointer was.
    pub pan_from: Option<Vec2>,
}

impl EdaUi {
    pub fn mode(&self, el: ElementId, s: Subject) -> Mode {
        self.modes.get(&(el, s)).copied().unwrap_or(match s {
            Subject::Board(_) => Mode::Schematic,
            Subject::Component(_) => Mode::Symbol,
        })
    }
}

/// Where the pointer is on the shown 2D view (updated by [`navigate`]).
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct EdaPointer {
    /// Screen position (logical px).
    pub screen: Vec2,
    /// Design point under it (nm).
    pub at: cadrs_eda::units::Pt,
    pub over: bool,
}

/// The derived board copy whose layout is being edited in the Part Studio (§7), if any: its
/// layout is drawn whatever the feature's view, with the Layout tools' preview (a drag in
/// progress) and their selection, layers and highlighted net (`cadrs_app_eda`'s
/// `Preview` and `SceneInputs`).
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct BoardEditing {
    pub target: Option<BoardTarget>,
}

/// A copy of a derived board in a Part Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoardTarget {
    pub studio: ElementId,
    pub feature: FeatureId,
    pub copy: usize,
}

/// A board instance of the active assembly, by its id taken as a feature's (Edit layout in
/// context): its PCB Studio, its board, and the board as the
/// studio derives it for the assembly ([`cadrs_core::pcb::PcbStudio::part_features`]).
/// (A board inside a subassembly goes by its board part's occurrence id.)
pub fn instance_board(
    doc: &ActiveDocument,
    feature: FeatureId,
) -> Option<(ElementId, cadrs_core::pcb::BoardId, &DerivedFeature)> {
    let model = doc.active_element()?.assembly_model()?;
    let (element, b) = match model.instance(cadrs_core::assembly::InstanceId(feature.0)) {
        Some(i) => match i.source {
            cadrs_core::assembly::InstanceSource::Studio {
                element,
                board: Some(b),
            } => (element, b),
            _ => return None,
        },
        // (Inside a subassembly: as the view's parts were last set up.)
        None => {
            let el = doc.active_element()?.id;
            let t = crate::assembly::BOARD_HOSTS.read().ok()?;
            let (_, pcb, b) = t.as_ref()?.get(&el)?.iter().find(|h| h.0 == feature)?;
            (*pcb, *b)
        }
    };
    let cadrs_core::ElementKind::PcbStudio(p) = &doc.doc.element(element)?.kind else {
        return None;
    };
    let f = p
        .part_features()
        .iter()
        .find(|f| f.id == cadrs_core::pcb::board_feature(b))?;
    match &f.kind {
        FeatureKind::Derived(d) => Some((element, b, d)),
        _ => None,
    }
}

/// The board an occurrence is the board part of (a PCB Studio's board, as an assembly shows it).
pub fn board_of_occurrence(
    doc: &cadrs_core::Document,
    o: &cadrs_core::assembly::structure::Occurrence,
) -> Option<cadrs_core::pcb::BoardId> {
    let s = doc.element(o.element)?.pcb()?;
    let b = s
        .boards
        .iter()
        .find(|b| cadrs_core::pcb::board_feature(b.id) == o.part.feature)?
        .id;
    let board_part = cadrs_core::derived::derived_part(
        o.part.feature,
        PartId::new(FeatureId(uuid::Uuid::nil()), 0),
        0,
    );
    (o.part == board_part).then_some(b)
}

/// The board instances of the active assembly, at any depth: (id as a feature's, name).
pub fn assembly_boards(doc: &ActiveDocument) -> Vec<(FeatureId, String)> {
    let Some(el) = doc
        .active_element()
        .filter(|e| e.assembly_model().is_some())
    else {
        return vec![];
    };
    // (As the view's parts were last set up: no walk of the assembly every frame.)
    let out: Vec<FeatureId> = crate::assembly::BOARD_HOSTS
        .read()
        .ok()
        .and_then(|t| {
            t.as_ref()?
                .get(&el.id)
                .map(|h| h.iter().map(|x| x.0).collect())
        })
        .unwrap_or_default();
    out.into_iter()
        .filter_map(|f| {
            Some((
                f,
                instance_board(doc, f)?.2.board.as_ref()?.board_name.clone(),
            ))
        })
        .collect()
}

/// The board instances inside the subassembly instance `top` of the active assembly: (id as a
/// feature's, board name).
pub fn boards_inside(
    doc: &ActiveDocument,
    top: cadrs_core::assembly::InstanceId,
) -> Vec<(FeatureId, String)> {
    let Some(model) = doc.active_element().and_then(|e| e.assembly_model()) else {
        return vec![];
    };
    cadrs_core::assembly::structure::occurrences(&doc.doc, model)
        .iter()
        .filter(|o| o.top == top && o.child.is_some() && board_of_occurrence(&doc.doc, o).is_some())
        .filter_map(|o| {
            Some((
                FeatureId(o.id.0),
                instance_board(doc, FeatureId(o.id.0))?
                    .2
                    .board
                    .as_ref()?
                    .board_name
                    .clone(),
            ))
        })
        .collect()
}

/// Sets a derived board's view (the Feature list's menu): one undo step.
pub fn set_view(world: &mut World, feature: FeatureId, view: BoardView) {
    let Some(el) = world
        .resource::<ActiveDocument>()
        .active_element()
        .map(|e| e.id)
    else {
        return;
    };
    let Some(mut d) = crate::derived_ui::derived_in_active(world, feature) else {
        return;
    };
    let Some(b) = d.board.as_mut() else { return };
    if b.options.view == view {
        return;
    }
    b.options.view = view;
    let label = match view {
        BoardView::Layout => "Show board layout",
        BoardView::ThreeD => "Show board 3D model",
    };
    if let Err(e) =
        world
            .resource_mut::<ActiveDocument>()
            .execute(&cadrs_core::derived::SetDerived {
                element: el,
                feature,
                derived: d,
                links: vec![],
                label: label.into(),
            })
    {
        crate::linked::error_toast(world, e.to_string());
    }
}

/// What the area tells the 3D view, kept up to date by it (it changes only when what it says
/// does).
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct EdaShown {
    /// A footprint is selected in a board's layout edited in the 3D view: F flips it.
    pub footprint_selected: bool,
    /// Board fit's Align waits for a pick in the 3D view, which then highlights what is under
    /// the pointer as it would otherwise not while a layout is edited there.
    pub align_waits: bool,
    /// The PCB Studio's board as shown: the points zoom to fit frames.
    pub fit_points: Vec<Vec3>,
}

/// The area's calls, as the rest of the app makes them.
#[derive(Resource, Clone, Copy)]
pub struct EdaCalls {
    /// Edit layout: copy `copy` of the derived board `feature` (or an assembly's board
    /// instance) has its layout edited in the 3D view.
    pub begin_edit: fn(&mut World, FeatureId, usize),
    /// Create board from a sketch's region (the Feature list's menu).
    pub create_from_sketch: fn(&mut World, FeatureId),
    /// A derived board's outline: unlink it from its sketch, or link it to one (a menu).
    pub unlink_outline: fn(&mut World, FeatureId),
    pub link_outline: fn(&mut World, FeatureId),
    /// Shows a PCB Studio's board in its Layout view.
    pub show_layout: fn(&mut World, ElementId, BoardId),
    /// The PCB Studio's board as shown now: the points zoom to fit frames.
    pub fit_points: fn(&World) -> Vec<Vec3>,
    pub presence: Presence,
    pub thumbnail: BoardThumbnail,
}

/// What the people one edits with see of the Schematic's and Layout's tools (`collab`), for
/// the mode shown.
#[derive(Clone, Copy)]
pub struct Presence {
    /// What the tool is doing, in a few words, else how much is selected (empty: nothing).
    pub doing: fn(&World, Mode) -> String,
    /// The shape being drawn, not made yet (design nm).
    pub draft: fn(&World, Mode) -> Option<Vec<cadrs_eda::units::Pt>>,
    /// The selected items' ids.
    pub selected: fn(&World, Mode) -> Vec<u128>,
}

/// A PCB Studio's board as a document's thumbnail draws it.
#[derive(Clone, Copy)]
pub struct BoardThumbnail {
    /// The board's bodies as the studio shows them in 3D.
    pub bodies: fn(
        &mut World,
        ElementId,
        BoardId,
        &cadrs_core::pcb::PcbBoard,
    ) -> Vec<cadrs_pcb::mesh::BodyMesh>,
    /// A body's mesh, shaded for the view.
    pub body_mesh:
        fn(&cadrs_pcb::mesh::BodyMesh, &crate::camera::ViewState, crate::parts::FaceBase) -> Mesh,
    /// A native board's mask, copper, pads and silkscreen, for its thickness (mm).
    pub skins: fn(&mut World, ElementId, BoardId, f64) -> Vec<MeshAndMaterial>,
}

/// A mesh to draw, and how.
pub type MeshAndMaterial = (Handle<Mesh>, Handle<StandardMaterial>);

/// The area's calls, if it is there.
pub fn calls(world: &World) -> Option<EdaCalls> {
    world.get_resource::<EdaCalls>().copied()
}

/// Opens Edit layout (see [`EdaCalls::begin_edit`]).
pub fn begin_edit(world: &mut World, feature: FeatureId, copy: usize) {
    if let Some(c) = calls(world) {
        (c.begin_edit)(world, feature, copy);
    }
}

/// See [`EdaCalls::create_from_sketch`].
pub fn create_from_sketch(world: &mut World, sketch: FeatureId) {
    if let Some(c) = calls(world) {
        (c.create_from_sketch)(world, sketch);
    }
}

/// See [`EdaCalls::unlink_outline`].
pub fn unlink_outline(world: &mut World, feature: FeatureId) {
    if let Some(c) = calls(world) {
        (c.unlink_outline)(world, feature);
    }
}

/// See [`EdaCalls::link_outline`].
pub fn link_outline(world: &mut World, feature: FeatureId) {
    if let Some(c) = calls(world) {
        (c.link_outline)(world, feature);
    }
}

/// See [`EdaCalls::show_layout`].
pub fn show_layout(world: &mut World, studio: ElementId, board: BoardId) {
    if let Some(c) = calls(world) {
        (c.show_layout)(world, studio, board);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_area_nothing_opens() {
        let mut world = World::new();
        let f = FeatureId(uuid::Uuid::nil());
        begin_edit(&mut world, f, 0);
        create_from_sketch(&mut world, f);
        assert!(calls(&world).is_none());
    }
}
