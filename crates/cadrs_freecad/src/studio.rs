//! The document being built, through the command layer (as a person's edits would go), and
//! the shapes the import compares: what the history builds against what FreeCAD stored.

use std::sync::Arc;

use cadrs_core::command::{Command, CommandError, History};
use cadrs_core::commands::{AddElement, NewElementKind};
use cadrs_core::document::Document;
use cadrs_core::ids::{ElementId, FeatureId, PartId};
use cadrs_core::import::AddImport;
use cadrs_core::parts::{Part, PartKind};
use cadrs_sketch::Vec3;

use crate::geom::{cross, dot, sub};
use crate::reader::Placement;

/// A document being built: its commands go through the undo layer, as a person's would.
pub struct Studio {
    pub doc: Document,
    history: History,
}

impl Studio {
    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            // (enough undo for the import's own trials: a sketch's constraints, a feature's
            // readings)
            history: History::new(64),
        }
    }

    pub fn run(&mut self, c: &dyn Command) -> Result<(), CommandError> {
        self.history.execute(&mut self.doc, c)
    }

    /// Takes back the last command.
    pub fn undo(&mut self) -> bool {
        self.history.undo(&mut self.doc).is_some()
    }

    /// `element`'s features rebuilt, as the Part Studio shows them.
    pub fn build(&self, element: ElementId) -> Option<Arc<cadrs_core::rebuild::Build>> {
        let el = self.doc.element(element)?;
        Some(cadrs_core::rebuild::build(&el.active_features()))
    }

    /// The parts `element`'s features build.
    pub fn parts(&self, element: ElementId) -> Vec<Part> {
        self.build(element)
            .map(|b| b.parts.clone())
            .unwrap_or_default()
    }

    /// Feature `id`'s rebuild error in `element`, if it has one.
    pub fn error(&self, element: ElementId, id: FeatureId) -> Option<String> {
        self.build(element)?
            .errors
            .iter()
            .find(|(f, _)| *f == id)
            .map(|(_, e)| e.to_string())
    }
}

pub(crate) fn run(s: &mut Studio, c: &dyn Command) -> Result<(), String> {
    s.run(c).map_err(|e| e.to_string())
}

/// A shape's measures: what a history's result is compared by with FreeCAD's stored one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// The solids' volume (mm³), or (`sheet`) the sheets' area (mm²).
    pub volume: f64,
    /// No solid, only sheets: `volume` is their area.
    pub sheet: bool,
    /// The mesh's area (mm²).
    pub area: f64,
    /// The faces, together (FreeCAD's Refine merges faces cadrs may keep apart: not compared).
    pub faces: usize,
    /// min x, y, z, max x, y, z (mm), of the mesh.
    pub bbox: [f64; 6],
}

impl Shape {
    /// The measures of `parts`.
    pub fn of(parts: &[Part]) -> Option<Self> {
        let refs: Vec<&Part> = parts.iter().collect();
        Self::of_refs(&refs, None)
    }

    /// The measures of `parts`, their meshes moved by `place` (a stored shape's container).
    pub(crate) fn of_refs(parts: &[&Part], place: Option<&Placement>) -> Option<Self> {
        let tris = triangles_of(parts, place);
        if tris.is_empty() {
            return None;
        }
        let solids: Vec<&&Part> = parts
            .iter()
            .filter(|p| p.kind == PartKind::Solid && p.solid.volume() > 0.0)
            .collect();
        let area: f64 = tris
            .iter()
            .map(|[a, b, c]| {
                let n = cross(sub(*b, *a), sub(*c, *a));
                0.5 * dot(n, n).sqrt()
            })
            .sum();
        let mut bbox = [
            f64::INFINITY,
            f64::INFINITY,
            f64::INFINITY,
            -f64::INFINITY,
            -f64::INFINITY,
            -f64::INFINITY,
        ];
        for t in &tris {
            for p in t {
                for k in 0..3 {
                    bbox[k] = bbox[k].min(p[k]);
                    bbox[k + 3] = bbox[k + 3].max(p[k]);
                }
            }
        }
        let faces = parts.iter().map(|p| p.solid.faces.len()).sum();
        if solids.is_empty() {
            return Some(Self {
                volume: area,
                sheet: true,
                area,
                faces,
                bbox,
            });
        }
        let volume = solids
            .iter()
            .map(|p| {
                p.mass
                    .as_ref()
                    .map(|m| m.volume)
                    .filter(|&v| v > 0.0)
                    .unwrap_or_else(|| p.solid.volume())
            })
            .sum();
        Some(Self {
            volume,
            sheet: false,
            area,
            faces,
            bbox,
        })
    }

    fn dv_db(&self, other: &Shape) -> (f64, f64) {
        let (a, b) = if self.sheet || other.sheet {
            (self.area, other.area)
        } else {
            (self.volume, other.volume)
        };
        let dv = (a - b).abs() / a.abs().max(1e-9);
        let size = (0..3)
            .map(|k| self.bbox[k + 3] - self.bbox[k])
            .fold(0.0, f64::max);
        let db = self
            .bbox
            .iter()
            .zip(&other.bbox)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        // (the extent relative to the part's size, the meshes sagging on large curved faces)
        (dv, db / size.max(1.0))
    }

    /// Whether `other` is the same shape: the volume within 0.2 % and the extent within 0.2 %
    /// of the part's size (faces aren't compared: FreeCAD's Refine merges what cadrs keeps).
    pub fn agrees(&self, other: &Shape) -> bool {
        let (dv, db) = self.dv_db(other);
        self.sheet == other.sheet && dv < 2e-3 && db < 2e-3
    }

    /// Whether `other` is nearly the same shape: the volume and extent within 2 %. FreeCAD's
    /// numbers aren't the measure: cadrs's kernel can be the more exact of the two (a helix,
    /// a fitted surface), so a translation this close is kept, with the difference noted.
    pub fn close(&self, other: &Shape) -> bool {
        let (dv, db) = self.dv_db(other);
        self.sheet == other.sheet && dv < 2e-2 && db < 2e-2
    }

    /// The differences as text ("volume 0.40 %, extent 0.10 %").
    pub fn difference(&self, other: &Shape) -> String {
        let (dv, db) = self.dv_db(other);
        format!("volume {:.2} %, extent {:.2} %", dv * 100.0, db * 100.0)
    }
}

/// The triangles of `parts`' meshes, moved by `place`.
pub(crate) fn triangles_of(parts: &[&Part], place: Option<&Placement>) -> Vec<[Vec3; 3]> {
    let mv = |p: Vec3| place.map_or(p, |pl| pl.apply(p));
    parts
        .iter()
        .flat_map(|p| {
            let s = &p.solid;
            s.indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    [
                        mv(s.positions[t[0] as usize]),
                        mv(s.positions[t[1] as usize]),
                        mv(s.positions[t[2] as usize]),
                    ]
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A point inside face `face` of `part` (its first triangle's centre), None for a face with
/// no triangles.
pub(crate) fn point_on_face(part: &Part, face: usize) -> Option<Vec3> {
    let s = &part.solid;
    let f = s.faces.get(face)?;
    if f.triangle_count == 0 {
        return f.center;
    }
    let t = f.first_triangle * 3;
    let idx = s.indices.get(t..t + 3)?;
    let p: Vec<Vec3> = idx.iter().map(|&i| s.positions[i as usize]).collect();
    Some([
        (p[0][0] + p[1][0] + p[2][0]) / 3.0,
        (p[0][1] + p[1][1] + p[2][1]) / 3.0,
        (p[0][2] + p[1][2] + p[2][2]) / 3.0,
    ])
}

/// A FreeCAD shape (`.brp`) as cadrs reads it: its parts' mesh in model space and its measures
/// (to check what the history builds against), and its OCCT-indexed edges and faces in model
/// space (what FreeCAD's `Edge12` and `Face3` name). Its geometry is never put into the
/// document: every feature is translated.
pub(crate) struct Stored {
    pub shape: Option<Shape>,
    pub tris: Vec<[Vec3; 3]>,
    pub edges: Vec<Vec3>,
    pub faces: Vec<Vec<usize>>,
}

impl Stored {
    /// Reads `bytes` (an OCCT BRep text file in the coordinates of a container placed at
    /// `place`) through cadrs's own import, in a document of its own.
    pub(crate) fn read(bytes: Vec<u8>, place: &Placement) -> Result<Stored, String> {
        if !bytes.starts_with(b"DBRep_DrawableShape")
            && !bytes
                .windows(18)
                .take(4096)
                .any(|w| w == b"CASCADE Topology V")
        {
            return Err("a binary stored shape (only OCCT's text format is read)".into());
        }
        let bytes = Arc::new(bytes);
        let mut s = Studio::new(Document::empty("stored"));
        let el = ElementId::new();
        let feature = FeatureId::new();
        run(
            &mut s,
            &AddElement {
                id: el,
                kind: NewElementKind::PartStudio,
                name: None,
                after: None,
            },
        )?;
        run(
            &mut s,
            &AddImport {
                element: el,
                feature,
                file_name: "stored.brp".into(),
                bytes: bytes.clone(),
                y_axis_up: false,
                units: None,
            },
        )?;
        let parts = s.parts(el);
        if parts.is_empty() {
            return Err(s
                .error(el, feature)
                .unwrap_or_else(|| "it holds no part".into()));
        }
        let refs: Vec<&Part> = parts.iter().collect();
        let tris = triangles_of(&refs, Some(place));
        if tris.is_empty() {
            let faces: usize = parts.iter().map(|p| p.solid.faces.len()).sum();
            return Err(format!(
                "cadrs's import of it draws none of its {faces} faces"
            ));
        }
        let shape = Shape::of_refs(&refs, Some(place));
        let (edges, faces) = match cadrs_kernel::exchange::occt_elements(&bytes) {
            Ok(e) => (
                e.edges.into_iter().map(|p| place.apply(p)).collect(),
                e.faces,
            ),
            Err(_) => (Vec::new(), Vec::new()),
        };
        Ok(Stored {
            shape,
            tris,
            edges,
            faces,
        })
    }
}

/// The edge of `parts` (of `only`, when given) nearest `p`, within `tol`.
pub(crate) fn edge_near(
    parts: &[Part],
    only: Option<PartId>,
    p: Vec3,
    tol: f64,
) -> Option<cadrs_core::document::EdgeRef> {
    let mut best: Option<(f64, cadrs_core::document::EdgeRef)> = None;
    for part in parts.iter().filter(|x| only.is_none_or(|o| x.id == o)) {
        for e in &part.solid.edges {
            if e.points.is_empty() {
                continue;
            }
            let d = e.distance(p);
            if d <= tol && best.as_ref().is_none_or(|b| d < b.0) {
                best = Some((
                    d,
                    cadrs_core::document::EdgeRef {
                        part: part.id,
                        edge: e.name,
                        seed: e.midpoint(),
                    },
                ));
            }
        }
    }
    best.map(|b| b.1)
}

/// The face of `parts` (of `only`) whose boundary holds the most of `points` (each within
/// `tol` of it): a stored face's edges' middles name the cadrs face between them.
pub(crate) fn face_through(
    parts: &[Part],
    only: Option<PartId>,
    points: &[Vec3],
    tol: f64,
) -> Option<cadrs_core::document::FaceRef> {
    let mut best: Option<(usize, f64, cadrs_core::document::FaceRef)> = None;
    for part in parts.iter().filter(|x| only.is_none_or(|o| x.id == o)) {
        for (i, f) in part.solid.faces.iter().enumerate() {
            let hits = points
                .iter()
                .filter(|p| face_holds(part, i, **p, tol))
                .count();
            if hits == 0 {
                continue;
            }
            let area = f.area.unwrap_or(0.0);
            // (more points on it; among as many, the smaller face: the one the edges bound)
            let better = best
                .as_ref()
                .is_none_or(|b| hits > b.0 || (hits == b.0 && area < b.1));
            if better {
                let seed = point_on_face(part, i).unwrap_or(points[0]);
                best = Some((
                    hits,
                    area,
                    cadrs_core::document::FaceRef {
                        part: part.id,
                        face: f.name,
                        seed,
                    },
                ));
            }
        }
    }
    best.filter(|b| b.0 * 2 >= points.len().max(1)).map(|b| b.2)
}

/// Whether `p` lies on face `face` of `part`: within `tol` of one of its triangles.
pub(crate) fn face_holds(part: &Part, face: usize, p: Vec3, tol: f64) -> bool {
    let s = &part.solid;
    let Some(f) = s.faces.get(face) else {
        return false;
    };
    (f.first_triangle..f.first_triangle + f.triangle_count).any(|t| {
        let i = t * 3;
        let Some(idx) = s.indices.get(i..i + 3) else {
            return false;
        };
        let tri = [
            s.positions[idx[0] as usize],
            s.positions[idx[1] as usize],
            s.positions[idx[2] as usize],
        ];
        crate::geom::point_triangle_distance(p, &tri) <= tol
    })
}
