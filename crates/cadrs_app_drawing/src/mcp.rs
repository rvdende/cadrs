//! The MCP server's drawing tools: create a drawing (`create_drawing`), add and change its views
//! (`add_view`, `edit_view`, `add_section_view`), its notes and annotations (`add_note`,
//! `add_annotation`), and list or show its sections (`show_section`), as the Drawing tab's
//! tools do by hand: the same commands, so each change is one undo step of the open document.
//! The app's shared part hands the calls here ([`cadrs_app::areas`]).

use bevy::prelude::*;
use cadrs_app::mcp::{doc, doc_mut, part_studio};
use cadrs_app::{AppClock, UserProfile};
use cadrs_core::document::ElementKind;
use cadrs_mcp::{Call, tools};
use serde_json::{Value, json};

/// The drawing calls, answered; `None` for any other.
pub fn calls(world: &mut World, call: &Call) -> Option<Result<Value, String>> {
    Some(match call {
        Call::CreateDrawing(p) => create_drawing(world, p),
        Call::AddAnnotation(p) => add_annotation(world, p),
        Call::AddView(p) => add_view(world, p),
        Call::EditView(p) => edit_view(world, p),
        Call::AddSectionView(p) => add_section_view(world, p),
        Call::AddNote(p) => add_note(world, p),
        Call::ShowSection(p) => show_section(world, p),
        _ => return None,
    })
}

/// To the micrometre (and no "-0").
fn round(x: f64) -> f64 {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// The sheet template a drawing uses when the call names none: third angle, as the course's
/// drawings are.
const DEFAULT_TEMPLATE: &str = "ANSI_C_MM.dwt";

/// "1:1" or "2:1" as a scale.
fn parse_scale(s: &str) -> Result<cadrs_drawing::standard::Scale, String> {
    let bad = || format!("scale {s:?}: write it as 1:1 or 2:1");
    let (a, b) = s.split_once(':').ok_or_else(bad)?;
    let num: u32 = a.trim().parse().map_err(|_| bad())?;
    let den: u32 = b.trim().parse().map_err(|_| bad())?;
    if num == 0 || den == 0 {
        return Err(bad());
    }
    Ok(cadrs_drawing::standard::Scale { num, den })
}

/// A view as create_drawing and add_annotation describe it.
fn view_json(v: &cadrs_drawing::View) -> Value {
    json!({
        "name": v.name,
        "id": serde_json::to_value(v.id).unwrap_or(Value::Null),
        "scale": format!("{}:{}", v.scale.num, v.scale.den),
        "anchor": v.anchor.map(round),
        "frame": { "dir": v.frame.dir.map(round), "x": v.frame.x.map(round) },
    })
}

/// Creates a drawing of a Part Studio, as the Create Drawing dialog's OK does with its four
/// views, and opens it.
fn create_drawing(world: &mut World, p: &tools::CreateDrawing) -> Result<Value, String> {
    let template_name = p.template.as_deref().unwrap_or(DEFAULT_TEMPLATE);
    let templates = cadrs_drawing::template::builtin_templates();
    let template = templates
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(template_name))
        .cloned()
        .ok_or_else(|| {
            let names: Vec<&str> = templates.iter().map(|t| t.name.as_str()).collect();
            format!(
                "no sheet template named {template_name:?}; the built-in ones are {}",
                names.join(", ")
            )
        })?;
    let scale = p.scale.as_deref().map(parse_scale).transpose()?;
    let element = part_studio(doc(world)?, p.part_studio.as_deref())?;
    let r = cadrs_drawing::ObjectRef {
        element: element.0,
        part: None,
    };
    let drawings = doc(world)?
        .doc
        .elements
        .iter()
        .filter(|e| matches!(e.kind, ElementKind::Drawing(_)))
        .count();
    let name = p
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("Drawing {}", drawings + 1));
    let mut drawing = cadrs_drawing::Drawing::from_template(&template, Some(r));
    drawing.title.drawn_by = Some(world.resource::<UserProfile>().display_name.clone());
    drawing.title.drawn_date = Some(crate::create_dialog::today(world.resource::<AppClock>()));
    if p.four_views.unwrap_or(true) {
        let mut views = crate::create_dialog::four_views_of(&doc(world)?.doc, &drawing, r);
        if views.is_empty() {
            return Err("the Part Studio has no parts to draw".into());
        }
        // P3C.6: the drawing shows the studio as it is now, until it is updated.
        if let Some(src) = cadrs_core::drawing_source::live_source(&doc(world)?.doc, element) {
            for v in &mut views {
                v.source_hash = src.hash_of(v.reference.part);
            }
            drawing.sources.push(src);
        }
        if let Some(sheet) = drawing.sheets.first_mut() {
            if let Some(f) = views.first() {
                sheet.scale = f.scale;
            }
            sheet.views = views;
        }
    }
    if let Some(s) = scale
        && let Some(sheet) = drawing.sheets.first_mut()
    {
        sheet.scale = s;
        for v in &mut sheet.views {
            v.scale = s;
        }
    }
    let views: Vec<Value> = drawing
        .sheets
        .first()
        .map(|s| s.views.iter().map(view_json).collect())
        .unwrap_or_default();
    let sheet_scale = drawing
        .sheets
        .first()
        .map(|s| format!("{}:{}", s.scale.num, s.scale.den))
        .unwrap_or_default();
    let element_drawing = cadrs_core::Element::drawing(name.clone(), drawing);
    let id = element_drawing.id;
    let mut d = doc_mut(world)?;
    let after = d.active;
    d.execute(&cadrs_core::commands::InsertElement {
        element: element_drawing,
        after,
        label: "Create Drawing".into(),
    })
    .map_err(|e| e.to_string())?;
    d.set_active(id);
    Ok(json!({ "drawing": name, "template": template.name, "scale": sheet_scale, "views": views }))
}

/// Makes the named drawing the active tab (the drawing edits run on the active one).
fn open_drawing(world: &mut World, name: Option<&str>) -> Result<(), String> {
    if let Some(name) = name {
        let mut d = doc_mut(world)?;
        let id = d
            .doc
            .elements
            .iter()
            .find(|e| e.name == *name && matches!(e.kind, ElementKind::Drawing(_)))
            .map(|e| e.id)
            .ok_or_else(|| format!("no drawing named {name:?}"))?;
        d.set_active(id);
    }
    let d = doc(world)?;
    let el = d.active_element().ok_or("no tab is active")?;
    match &el.kind {
        ElementKind::Drawing(_) => Ok(()),
        _ => Err(format!("{:?} is not a drawing", el.name)),
    }
}

/// The active drawing.
fn drawing_of(world: &World) -> Result<&cadrs_drawing::Drawing, String> {
    let d = doc(world)?;
    match d.active_element().map(|e| &e.kind) {
        Some(ElementKind::Drawing(drawing)) => Ok(drawing),
        _ => Err("the active tab is not a drawing".into()),
    }
}

/// The view of the active drawing with this name, and its sheet.
fn drawing_view(
    world: &World,
    name: &str,
) -> Result<(cadrs_drawing::SheetId, cadrs_drawing::View), String> {
    let drawing = drawing_of(world)?;
    drawing
        .sheets
        .iter()
        .flat_map(|s| s.views.iter().map(move |v| (s.id, v)))
        .find(|(_, v)| v.name.eq_ignore_ascii_case(name))
        .map(|(s, v)| (s, v.clone()))
        .ok_or_else(|| {
            let names: Vec<&str> = drawing
                .sheets
                .iter()
                .flat_map(|s| s.views.iter())
                .map(|v| v.name.as_str())
                .collect();
            format!("no view named {name:?}; the views are {}", names.join(", "))
        })
}

/// The active drawing's views, as the view tools return them.
fn views_json(world: &World) -> Result<Value, String> {
    let drawing = drawing_of(world)?;
    let views: Vec<Value> = drawing
        .sheets
        .iter()
        .flat_map(|s| s.views.iter())
        .map(view_json)
        .collect();
    Ok(json!({ "views": views }))
}

/// Turns the edge references list_edges gives ({part, edge, seed}) into a drawing's ({edge,
/// shape}: the shape is only what a dangling reference shows), anywhere in an annotation.
fn drawing_edge_refs(v: &mut Value) {
    match v {
        Value::Object(o) => {
            if o.contains_key("part") && o.contains_key("seed") && o.contains_key("edge") {
                let edge = o.remove("edge").unwrap_or(Value::Null);
                *v = json!({ "edge": edge, "shape": { "Point": [0.0, 0.0] } });
                return;
            }
            for x in o.values_mut() {
                drawing_edge_refs(x);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(drawing_edge_refs),
        _ => {}
    }
}

/// Adds a view with any orientation to the active drawing's first sheet.
fn add_view(world: &mut World, p: &tools::AddView) -> Result<Value, String> {
    open_drawing(world, p.drawing.as_deref())?;
    let norm = |v: [f64; 3]| v.iter().map(|c| c * c).sum::<f64>().sqrt();
    if norm(p.dir) < 1e-9 || norm(p.x) < 1e-9 {
        return Err("dir and x must not be zero".into());
    }
    let frame = cadrs_drawing::view::Frame3::new(p.dir, p.x);
    let (sheet, sheet_scale, reference, count) = {
        let drawing = drawing_of(world)?;
        let sheet = drawing.sheets.first().ok_or("the drawing has no sheet")?;
        let reference = match p.part_studio.as_deref() {
            Some(n) => Some(cadrs_drawing::ObjectRef {
                element: part_studio(doc(world)?, Some(n))?.0,
                part: None,
            }),
            None => sheet.views.first().map(|v| v.reference).or(sheet.reference),
        };
        let count = drawing.sheets.iter().map(|s| s.views.len()).sum::<usize>();
        (sheet.id, sheet.scale, reference, count)
    };
    let reference = reference.ok_or("the drawing shows no Part Studio yet: give part_studio")?;
    let scale = match p.scale.as_deref() {
        Some(s) => parse_scale(s)?,
        None => sheet_scale,
    };
    let mut v =
        cadrs_drawing::View::base(reference, cadrs_drawing::NamedView::Front, scale, p.anchor);
    v.frame = frame;
    v.name = p
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| cadrs_drawing::NamedView::of(&frame).map(|n| n.label().to_string()))
        .unwrap_or_else(|| format!("View {}", count + 1));
    v.hidden_lines = p.hidden_lines.unwrap_or(false);
    v.shaded = p.shaded.unwrap_or(false);
    v.rotation = p.rotation.unwrap_or(0.0).to_radians();
    let out = view_json(&v);
    let op = crate::view_tools::insert_view_op(world, sheet, v);
    if !crate::view_tools::edit_drawing(world, op) {
        return Err("the view could not be added".into());
    }
    Ok(out)
}

/// Changes or deletes a view of the active drawing.
fn edit_view(world: &mut World, p: &tools::EditView) -> Result<Value, String> {
    open_drawing(world, p.drawing.as_deref())?;
    let (_, mut v) = drawing_view(world, &p.view)?;
    let op = if p.delete.unwrap_or(false) {
        cadrs_drawing::DrawingOp::DeleteViews { ids: vec![v.id] }
    } else {
        if let Some(n) = p.name.clone().filter(|n| !n.trim().is_empty()) {
            v.name = n;
        }
        if let Some(free) = p.free {
            v.align_suppressed = free;
        }
        if let Some(a) = p.anchor {
            v.anchor = a;
        }
        if let Some(s) = p.scale.as_deref() {
            v.scale = parse_scale(s)?;
            v.scale_inherited = false;
        }
        if let Some(h) = p.hidden_lines {
            v.hidden_lines = h;
        }
        if let Some(s) = p.shaded {
            v.shaded = s;
        }
        if let Some(r) = p.rotation {
            v.rotation = r.to_radians();
        }
        cadrs_drawing::DrawingOp::SetView {
            view: v,
            label: "Edit view".into(),
        }
    };
    if !crate::view_tools::edit_drawing(world, op) {
        return Err("the view could not be changed".into());
    }
    views_json(world)
}

/// Adds a section view of a view of the active drawing.
fn add_section_view(world: &mut World, p: &tools::AddSectionView) -> Result<Value, String> {
    open_drawing(world, p.drawing.as_deref())?;
    let (sheet, parent) = drawing_view(world, &p.view)?;
    let (projection, letter, scale) = {
        let drawing = drawing_of(world)?;
        (
            drawing.projection,
            cadrs_drawing::view_kinds::next_letter(
                drawing.sheets.iter().flat_map(|s| s.views.iter()),
            ),
            drawing.effective_scale(parent.id),
        )
    };
    let mut v =
        cadrs_drawing::view_kinds::section_view(&parent, p.a, p.b, p.at, projection, &letter)
            .ok_or("the cutting line has no length")?;
    if let Some(s) = scale {
        v.scale = s;
    }
    let out = view_json(&v);
    if !crate::view_tools::edit_drawing(
        world,
        cadrs_drawing::DrawingOp::InsertView { sheet, view: v },
    ) {
        return Err("the section view could not be added".into());
    }
    Ok(out)
}

/// Lists the document's drawing sections, or shows one in its Part Studio.
fn show_section(world: &mut World, p: &tools::ShowSection) -> Result<Value, String> {
    let d = doc(world)?;
    let sections: Vec<cadrs_app::drawing_sections::DrawingSection> = d
        .doc
        .elements
        .iter()
        .filter(|e| matches!(e.kind, ElementKind::PartStudio { .. }))
        .flat_map(|e| cadrs_app::drawing_sections::sections_of(&d.doc, e.id))
        .collect();
    let describe = |s: &cadrs_app::drawing_sections::DrawingSection| {
        json!({
            "name": s.name,
            "drawing": s.drawing_name,
            "part_studio": d.doc.element(s.studio).map(|e| e.name.clone()),
            "origin": s.origin.to_array().map(|c| round(c as f64)),
            "removed_side": s.removed.to_array().map(|c| round(c as f64)),
        })
    };
    let Some(name) = p.name.as_deref() else {
        return Ok(json!({ "sections": sections.iter().map(describe).collect::<Vec<_>>() }));
    };
    let found = sections
        .iter()
        .find(|s| {
            s.name.eq_ignore_ascii_case(name.trim())
                && p.drawing
                    .as_deref()
                    .is_none_or(|n| s.drawing_name.eq_ignore_ascii_case(n.trim()))
        })
        .cloned()
        .ok_or_else(|| {
            let names: Vec<&str> = sections.iter().map(|s| s.name.as_str()).collect();
            format!(
                "no section named {name:?}; the sections are {}",
                names.join(", ")
            )
        })?;
    let out = describe(&found);
    cadrs_app::drawing_sections::jump(world, found);
    Ok(out)
}

/// Adds a note to the active drawing's first sheet.
fn add_note(world: &mut World, p: &tools::AddNote) -> Result<Value, String> {
    open_drawing(world, p.drawing.as_deref())?;
    let sheet = drawing_of(world)?
        .sheets
        .first()
        .map(|s| s.id)
        .ok_or("the drawing has no sheet")?;
    let mut note = cadrs_drawing::note::Note::new(p.at, p.height.unwrap_or(3.5));
    note.text = cadrs_drawing::rich::RichText::plain(&p.text);
    let id = note.id;
    if !crate::view_tools::edit_drawing(world, cadrs_drawing::DrawingOp::AddNote { sheet, note }) {
        return Err("the note could not be added".into());
    }
    Ok(json!({ "note": serde_json::to_value(id).unwrap_or(Value::Null) }))
}

/// Adds an annotation to a view of a drawing (the drawing is made the active tab first).
fn add_annotation(world: &mut World, p: &tools::AddAnnotation) -> Result<Value, String> {
    let mut value = p.annotation.clone();
    drawing_edge_refs(&mut value);
    let kind: cadrs_drawing::annotation::AnnotationKind =
        serde_json::from_value(value).map_err(|e| format!("annotation: {e}"))?;
    open_drawing(world, p.drawing.as_deref())?;
    let view = {
        let d = doc(world)?;
        let el = d.active_element().ok_or("no tab is active")?;
        let ElementKind::Drawing(drawing) = &el.kind else {
            return Err(format!("{:?} is not a drawing", el.name));
        };
        let views: Vec<(&str, cadrs_drawing::ViewId)> = drawing
            .sheets
            .iter()
            .flat_map(|s| s.views.iter())
            .map(|v| (v.name.as_str(), v.id))
            .collect();
        views
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(&p.view))
            .map(|(_, id)| *id)
            .ok_or_else(|| {
                let names: Vec<&str> = views.iter().map(|(n, _)| *n).collect();
                format!(
                    "no view named {:?} in {:?}; its views are {}",
                    p.view,
                    el.name,
                    names.join(", ")
                )
            })?
    };
    let annotation = cadrs_drawing::annotation::Annotation::new(kind);
    let id = annotation.id;
    if !crate::view_tools::edit_drawing(
        world,
        cadrs_drawing::DrawingOp::AddAnnotation { view, annotation },
    ) {
        return Err("the annotation could not be added".into());
    }
    Ok(json!({ "view": p.view, "annotation": serde_json::to_value(id).unwrap_or(Value::Null) }))
}
