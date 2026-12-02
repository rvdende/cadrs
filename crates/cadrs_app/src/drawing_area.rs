//! What the shared part knows of the Drawing tab, an area above it (`cadrs_app_drawing`,
//! issue #412): what the tab shows ([`DrawingShown`], which the area keeps up to date), and the
//! dialogs the rest of the app opens in it ([`DrawingCalls`], which the area registers). A
//! build without the area (this crate's own tests) shows no sheet, and opens nothing.

use bevy::prelude::*;
use cadrs_core::{ElementId, PartId};
use cadrs_drawing::ObjectRef;

/// The sheet a Drawing tab shows, as other people's pointers are placed on it (`collab`).
#[derive(Debug, Clone, PartialEq)]
pub struct ShownSheet {
    /// The drawing (its tab) and the sheet.
    pub drawing: ElementId,
    pub sheet: cadrs_drawing::SheetId,
    /// The screen point (logical px) of sheet point (0, 0), and the pixels per sheet mm.
    pub origin: Vec2,
    pub ppm: f32,
    /// The part of the viewport the sheet is shown in (the open side panes left out).
    pub area: Rect,
    /// The pointer on the sheet (mm), while it is.
    pub pointer: Option<Vec2>,
    /// The sheet's views, bottom to top: each one's name and the box it covers (sheet mm).
    pub views: Vec<ShownView>,
}

/// A view on the shown sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownView {
    pub name: String,
    pub lo: [f64; 2],
    pub hi: [f64; 2],
}

impl ShownSheet {
    /// A sheet point (mm) on the screen (logical px).
    pub fn to_screen(&self, s: Vec2) -> Vec2 {
        self.origin + Vec2::new(s.x, -s.y) * self.ppm
    }

    /// The topmost view at a sheet point (mm), `pad` mm round each view's box.
    pub fn view_at(&self, p: Vec2, pad: f64) -> Option<&ShownView> {
        let (x, y) = (p.x as f64, p.y as f64);
        self.views.iter().rev().find(|v| {
            x >= v.lo[0] - pad && x <= v.hi[0] + pad && y >= v.lo[1] - pad && y <= v.hi[1] + pad
        })
    }
}

/// What the Drawing tab shows, kept by its area: the sheet (`None` off a Drawing tab), what
/// its tool is doing in a few words ("Inserting a view", for the people one edits with), and
/// the width of the pane open at the sheet's left (0 when none is).
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct DrawingShown {
    pub sheet: Option<ShownSheet>,
    pub doing: Option<&'static str>,
    pub left_pane: f32,
}

/// The Drawing area's dialogs, as the rest of the app opens them.
#[derive(Resource, Clone, Copy)]
pub struct DrawingCalls {
    /// Create Drawing, of what (`None`: the dialog asks).
    pub create: fn(&mut World, Option<ObjectRef>),
    /// Create Drawing of a part from the Parts list (named after the part).
    pub create_of_part: fn(&mut World, ObjectRef),
    /// Create drawing of a sheet metal part's flat pattern.
    pub create_of_flat: fn(&mut World, ObjectRef),
    /// A drawing's Export dialog.
    pub export: fn(&mut World, ElementId),
}

fn calls(world: &World) -> Option<DrawingCalls> {
    world.get_resource::<DrawingCalls>().copied()
}

/// Opens Create Drawing (see [`DrawingCalls::create`]).
pub fn open_create_drawing(world: &mut World, reference: Option<ObjectRef>) {
    if let Some(c) = calls(world) {
        (c.create)(world, reference);
    }
}

/// Opens Create Drawing of a part (see [`DrawingCalls::create_of_part`]).
pub fn open_create_drawing_of_part(world: &mut World, r: ObjectRef) {
    if let Some(c) = calls(world) {
        (c.create_of_part)(world, r);
    }
}

/// Opens Create drawing of flat pattern (see [`DrawingCalls::create_of_flat`]).
pub fn open_create_drawing_of_flat(world: &mut World, r: ObjectRef) {
    if let Some(c) = calls(world) {
        (c.create_of_flat)(world, r);
    }
}

/// Opens a drawing's Export dialog.
pub fn open_drawing_export(world: &mut World, element: ElementId) {
    if let Some(c) = calls(world) {
        (c.export)(world, element);
    }
}

/// What a whole tab is as a drawing's reference (an assembly, a Part Studio).
pub fn reference_to(id: ElementId) -> ObjectRef {
    ObjectRef {
        element: id.0,
        part: None,
    }
}

/// Whether part `part` of Part Studio `element` is a sheet metal part with a flat pattern.
pub fn is_sheet_metal_part(doc: &cadrs_core::Document, element: ElementId, part: PartId) -> bool {
    let Some(el) = doc.element(element) else {
        return false;
    };
    let build = cadrs_core::rebuild::build(&el.part_features());
    cadrs_core::flat_drawing::flat_parts(&build.sheet_metal).contains(&part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> ShownSheet {
        ShownSheet {
            drawing: ElementId(uuid::Uuid::nil()),
            sheet: cadrs_drawing::SheetId(uuid::Uuid::nil()),
            origin: Vec2::new(100.0, 500.0),
            ppm: 2.0,
            area: Rect::new(0.0, 0.0, 800.0, 600.0),
            pointer: None,
            views: vec![
                ShownView {
                    name: "Front".into(),
                    lo: [10.0, 10.0],
                    hi: [50.0, 40.0],
                },
                ShownView {
                    name: "Detail A".into(),
                    lo: [40.0, 30.0],
                    hi: [60.0, 50.0],
                },
            ],
        }
    }

    #[test]
    fn a_sheet_point_is_placed_with_y_up() {
        let s = sheet();
        assert_eq!(s.to_screen(Vec2::ZERO), Vec2::new(100.0, 500.0));
        assert_eq!(s.to_screen(Vec2::new(10.0, 20.0)), Vec2::new(120.0, 460.0));
    }

    #[test]
    fn the_view_at_a_point_is_the_topmost() {
        let s = sheet();
        let name = |p: Vec2| s.view_at(p, 0.0).map(|v| v.name.as_str());
        assert_eq!(name(Vec2::new(20.0, 20.0)), Some("Front"));
        assert_eq!(name(Vec2::new(45.0, 35.0)), Some("Detail A"));
        assert_eq!(name(Vec2::new(5.0, 5.0)), None);
        assert_eq!(
            s.view_at(Vec2::new(8.5, 20.0), 2.0)
                .map(|v| v.name.as_str()),
            Some("Front")
        );
    }

    #[test]
    fn without_the_area_nothing_opens() {
        let mut world = World::new();
        open_create_drawing(&mut world, None);
        open_drawing_export(&mut world, ElementId(uuid::Uuid::nil()));
    }
}
