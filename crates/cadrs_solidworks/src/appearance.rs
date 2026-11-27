//! The colours SolidWorks gave a part's bodies and faces (its Parasolid colour attributes,
//! `cadrs_parasolid::appearances`) on the replayed parts: a body's on the part, a face's on the
//! replayed face at the same place (found by a ray along the face's normal).

use std::collections::BTreeMap;

use cadrs_core::appearance::Appearance;
use cadrs_core::commands::{SetFaceAppearance, SetPartAppearance};
use cadrs_core::ids::ElementId;

use crate::Studio;
use crate::replay::{dir_to_cadrs, to_cadrs};
use crate::report::ImportReport;

fn look(c: [f32; 4]) -> Appearance {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Appearance {
        rgb: [b(c[0]), b(c[1]), b(c[2])],
        alpha: b(c[3]),
    }
}

/// Puts the colours of `transmit` (the part's Parasolid body) on Part Studio `el`'s parts.
pub fn apply(s: &mut Studio, el: ElementId, transmit: &[u8], report: &mut ImportReport) {
    let Ok(a) = cadrs_parasolid::appearances(transmit) else {
        return;
    };
    let parts = s.parts(el);
    let solids: Vec<cadrs_core::PartId> = parts
        .iter()
        .filter(|p| p.solid.volume() > 0.0)
        .map(|p| p.id)
        .collect();
    // The part a ray along `n` meets at `p` (SolidWorks' space), and its face there.
    let hit = |p: [f64; 3], n: [f64; 3]| {
        let (p, n) = (to_cadrs(p), dir_to_cadrs(n));
        let from = [p[0] + n[0] * 0.05, p[1] + n[1] * 0.05, p[2] + n[2] * 0.05];
        let dir = [-n[0], -n[1], -n[2]];
        parts.iter().find_map(|part| {
            let (tri, t) = part.solid.pick(from, dir)?;
            if t >= 0.1 {
                return None;
            }
            Some((
                part.id,
                part.solid.faces[part.solid.face_of_triangle(tri)?].name,
            ))
        })
    };
    // A body's colour: on its part (one body: all the solid parts; several: the part at a point
    // of each).
    let mut body_coloured = 0;
    if let [body] = &a.bodies[..]
        && let Some(c) = body.colour
        && !solids.is_empty()
    {
        body_coloured = 1;
        let _ = s.run(&SetPartAppearance {
            element: el,
            parts: solids.clone(),
            appearance: Some(look(c)),
        });
    } else {
        for b in &a.bodies {
            let (Some(c), Some(p), Some(n)) = (b.colour, b.point, b.normal) else {
                continue;
            };
            if let Some((part, _)) = hit(p, n) {
                body_coloured += 1;
                let _ = s.run(&SetPartAppearance {
                    element: el,
                    parts: vec![part],
                    appearance: Some(look(c)),
                });
            }
        }
    }
    // Faces: the replayed face a short ray along the normal meets at the point.
    let mut by_part: BTreeMap<(cadrs_core::PartId, [u8; 4]), Vec<cadrs_sketch::FaceName>> =
        BTreeMap::new();
    let mut lost = 0;
    for f in &a.faces {
        let p = to_cadrs(f.point);
        let n = dir_to_cadrs(f.normal);
        let from = [p[0] + n[0] * 0.05, p[1] + n[1] * 0.05, p[2] + n[2] * 0.05];
        let dir = [-n[0], -n[1], -n[2]];
        let hit = parts.iter().find_map(|part| {
            let (tri, t) = part.solid.pick(from, dir)?;
            (t < 0.1).then(|| {
                Some((
                    part.id,
                    part.solid.faces[part.solid.face_of_triangle(tri)?].name,
                ))
            })?
        });
        match hit {
            Some((part, face)) => {
                let l = look(f.colour);
                by_part
                    .entry((part, [l.rgb[0], l.rgb[1], l.rgb[2], l.alpha]))
                    .or_default()
                    .push(face);
            }
            None => lost += 1,
        }
    }
    let coloured: usize = by_part.values().map(Vec::len).sum();
    if body_coloured > 0 || coloured > 0 {
        report.notes.push(format!(
            "colours: {body_coloured} bodies', {coloured} faces of their own"
        ));
    }
    for ((part, c), faces) in by_part {
        let _ = s.run(&SetFaceAppearance {
            element: el,
            part,
            faces,
            appearance: Some(Appearance {
                rgb: [c[0], c[1], c[2]],
                alpha: c[3],
            }),
        });
    }
    if lost > 0 {
        report.notes.push(format!(
            "{lost} of {} coloured faces not found on the replayed part",
            a.faces.len()
        ));
    }
}
