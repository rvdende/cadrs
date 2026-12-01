//! Imports SolidWorks parts (`.sldprt`) as editable cadrs documents.
//!
//! The file is read by `cadrs_sldprt` (container, feature tree) and its exact body by
//! `cadrs_parasolid` (through cadrs_core's Import feature, which reads `.sldprt` files). The
//! feature tree is replayed through the cadrs command layer ([`replay`]), as `cadrs_onshape`
//! does for Onshape documents, so the result is an ordinary document with its history.
//!
//! The replay is checked against the body SolidWorks saved: when the replayed part has the
//! same volume and extent, the Part Studio is the history alone. When it doesn't (a feature
//! cadrs can't translate yet, or one that came out differently), the document gets the exact
//! body as an Import in its own Part Studio, first, and the history beside it, so what opens is
//! never less than the part; the [`report::ImportReport`] says which features fell short.

pub mod appearance;
pub mod assembly;
pub mod configurations;
pub mod equations;
pub mod mates;
pub mod replay;
pub mod report;

use std::sync::Arc;

use cadrs_core::command::{Command, CommandError, History};
use cadrs_core::commands::{AddElement, NewElementKind, RenameFeature};
use cadrs_core::document::Document;
use cadrs_core::ids::{ElementId, FeatureId};
use cadrs_core::import::AddImport;
use cadrs_core::library::DocumentMeta;
use cadrs_core::parts::Part;

pub use report::{FeatureOutcome, FeatureReport, ImportReport};

/// A document being built through the command layer (with an undo history, as the app would).
pub struct Studio {
    pub doc: Document,
    history: History,
}

impl Studio {
    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            history: History::new(1),
        }
    }

    pub fn run(&mut self, c: &dyn Command) -> Result<(), CommandError> {
        self.history.execute(&mut self.doc, c)
    }

    /// `element`'s features rebuilt, as the Part Studio shows them.
    pub fn build(&self, element: ElementId) -> Option<Arc<cadrs_core::rebuild::Build>> {
        let el = self.doc.element(element)?;
        // What the Part Studio shows: above its rollback bar, not suppressed (by a
        // configuration too), after its configuration's values.
        Some(cadrs_core::rebuild::build(&el.active_features()))
    }

    /// The parts `element`'s features build, as a rebuild makes them.
    pub fn parts(&self, element: ElementId) -> Vec<Part> {
        self.build(element)
            .map(|b| b.parts.clone())
            .unwrap_or_default()
    }

    /// The rebuild error of feature `id` of `element`, if it has one.
    pub fn error(&self, element: ElementId, id: FeatureId) -> Option<String> {
        let b = self.build(element)?;
        b.errors
            .iter()
            .find(|(f, _)| *f == id)
            .map(|(_, e)| e.clone())
    }
}

/// An imported document.
pub struct Imported {
    pub doc: Document,
    pub meta: DocumentMeta,
    pub report: ImportReport,
}

/// How the import went with respect to the saved body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub volume: f64,
    /// The solids' faces, together.
    pub faces: usize,
    /// min x, y, z, max x, y, z (mm).
    pub bbox: [f64; 6],
}

impl Shape {
    pub fn of(parts: &[Part]) -> Option<Self> {
        let solids: Vec<&Part> = parts.iter().filter(|p| p.solid.volume() > 0.0).collect();
        if solids.is_empty() {
            return None;
        }
        let volume = solids
            .iter()
            .map(|p| {
                // (the exact volume, unless its integration gave none for a solid that has
                // one: then the mesh's)
                p.mass
                    .as_ref()
                    .map(|m| m.volume)
                    .filter(|&v| v > 0.0)
                    .unwrap_or_else(|| p.solid.volume())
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
        for p in &solids {
            let Some((lo, hi)) = p.solid.bounds() else {
                continue;
            };
            for k in 0..3 {
                bbox[k] = bbox[k].min(lo[k]);
                bbox[k + 3] = bbox[k + 3].max(hi[k]);
            }
        }
        let faces = solids.iter().map(|p| p.solid.faces.len()).sum();
        Some(Self {
            volume,
            faces,
            bbox,
        })
    }

    /// Whether `other` is the same shape: as many faces, volume within 0.1 % and extent within
    /// 0.05 mm (the display mesh the extent comes from sags on curved faces).
    pub fn matches(&self, other: &Shape) -> bool {
        let dv = (self.volume - other.volume).abs() / self.volume.abs().max(1e-9);
        let db = self
            .bbox
            .iter()
            .zip(&other.bbox)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        dv < 1e-3 && db < 0.05 && self.faces == other.faces
    }

    /// Whether `other` is the same design built another way: the same extent, and as many faces
    /// with the volume within 0.5 % (a loft cadrs rules by angle where SolidWorks follows its
    /// NURBS form), or the volume within a millionth whatever the faces (the same shape with its faces
    /// split otherwise: cadrs merges neighbouring faces on one surface). cadrs's construction is
    /// kept then, not SolidWorks' artifact.
    /// Whether `other` is the same shape with its faces split otherwise: the same extent and the
    /// volume within a millionth (a feature left out, however small, changes it more).
    pub fn same_but_faces(&self, other: &Shape) -> bool {
        let dv = (self.volume - other.volume).abs() / self.volume.abs().max(1e-9);
        let db = self
            .bbox
            .iter()
            .zip(&other.bbox)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        dv < 1e-6 && db < 0.05
    }

    pub fn close(&self, other: &Shape) -> bool {
        let dv = (self.volume - other.volume).abs() / self.volume.abs().max(1e-9);
        let db = self
            .bbox
            .iter()
            .zip(&other.bbox)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        // (or one face more or fewer within a ten-thousandth: a blend's face SolidWorks splits
        // or merges)
        db < 0.05
            && ((dv < 5e-3 && self.faces == other.faces)
                || dv < 1e-6
                || (dv < 1e-4 && self.faces.abs_diff(other.faces) <= 1))
    }
}

/// Imports the SolidWorks part `bytes` (file `file_name`) for `user` at `now` (unix seconds).
pub fn import_part(
    bytes: &[u8],
    file_name: &str,
    user: &str,
    now: i64,
) -> Result<Imported, String> {
    let stem = stem_of(file_name, "SolidWorks part");
    let mut s = Studio::new(Document::empty(stem));
    let part = import_part_into(&mut s, bytes, file_name)?;
    Ok(Imported {
        doc: s.doc,
        meta: DocumentMeta::new(user, now),
        report: part.report,
    })
}

/// A file name without its extension (`fallback` if it has none).
pub(crate) fn stem_of(file_name: &str, fallback: &str) -> String {
    // A SolidWorks path may be a Windows one.
    let leaf = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    std::path::Path::new(leaf)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// A part imported into a document.
pub struct PartImport {
    /// The Part Studio that is the part: the history when it builds the part, else the saved
    /// body's.
    pub element: ElementId,
    pub report: ImportReport,
}

/// Imports the SolidWorks part `bytes` (file `file_name`) into `s`'s document: a Part Studio
/// with its history and, if that doesn't build the saved body, one with the body beside it.
pub fn import_part_into(
    s: &mut Studio,
    bytes: &[u8],
    file_name: &str,
) -> Result<PartImport, String> {
    let sw = cadrs_sldprt::SwDocument::read(bytes)?;
    let stem = stem_of(file_name, "SolidWorks part");
    let mut report = ImportReport {
        file_name: file_name.to_string(),
        ..Default::default()
    };

    // The exact body, in a Part Studio of its own: what the replay is checked against.
    let exact_el = ElementId::new();
    s.run(&AddElement {
        id: exact_el,
        kind: NewElementKind::PartStudio,
        name: Some(stem.clone()),
        after: None,
    })
    .map_err(|e| e.to_string())?;
    let import_id = FeatureId::new();
    s.run(&AddImport {
        element: exact_el,
        feature: import_id,
        file_name: file_name.to_string(),
        bytes: Arc::new(bytes.to_vec()),
        // SolidWorks models +Y up: turned as the replay turns it ([`replay::to_cadrs`]).
        y_axis_up: true,
        units: None,
    })
    .map_err(|e| e.to_string())?;
    s.run(&RenameFeature {
        element: exact_el,
        feature: import_id,
        name: "SolidWorks body".into(),
    })
    .map_err(|e| e.to_string())?;
    let exact = Shape::of(&s.parts(exact_el));
    report.exact = exact;
    if let Some(e) = s.error(exact_el, import_id) {
        report.notes.push(format!("the saved body: {e}"));
    }

    // The history, replayed.
    let history_el = ElementId::new();
    s.run(&AddElement {
        id: history_el,
        kind: NewElementKind::PartStudio,
        name: Some(format!("{stem} (history)")),
        after: None,
    })
    .map_err(|e| e.to_string())?;
    // Global variables first, above the features that use them.
    equations::add_globals(s, history_el, &sw, &mut report);
    let map = replay::replay(s, history_el, &sw, &mut report);
    let driven = match sw.active_feature_tree() {
        Some(tree) => equations::connect_dimensions(s, history_el, &sw, &tree, &map, &mut report),
        None => Vec::new(),
    };
    configurations::configure(s, history_el, &sw, &map, &driven, &mut report);
    let replayed = Shape::of(&s.parts(history_el));
    report.replayed = replayed;
    report.matches = matches!((exact, replayed), (Some(a), Some(b)) if a.matches(&b));
    // (a part of sketches alone, a master sketch: no solid saved and none built, every feature
    // replayed: its history is the part)
    if exact.is_none()
        && replayed.is_none()
        && !report.features.is_empty()
        && report
            .features
            .iter()
            .any(|f| !matches!(f.outcome, FeatureOutcome::Ignored))
        && report.features.iter().all(|f| {
            matches!(
                f.outcome,
                FeatureOutcome::Full | FeatureOutcome::Partial | FeatureOutcome::Ignored
            )
        })
        && s.parts(history_el).is_empty()
    {
        report.matches = true;
        report
            .notes
            .push("no solid: the part is its sketches, all replayed".into());
    }
    // Every feature replayed in full and the part the same design: the history is the part,
    // cadrs's construction of it kept (with a note of the difference).
    let all_full = report
        .features
        .iter()
        .all(|f| matches!(f.outcome, FeatureOutcome::Full | FeatureOutcome::Ignored));
    if !report.matches
        && all_full
        && let (Some(a), Some(b)) = (exact, replayed)
        && a.close(&b)
    {
        report.matches = true;
        report.notes.push(format!(
            "the history builds the part with {:+.3} % of SolidWorks' volume: cadrs's own construction of a feature, kept",
            (b.volume / a.volume - 1.0) * 100.0
        ));
    }

    // The same shape with its faces split otherwise (cadrs merges neighbouring faces on one
    // surface): the volume within a millionth and the same extent.
    if !report.matches
        && let (Some(a), Some(b)) = (exact, replayed)
        && a.same_but_faces(&b)
    {
        report.matches = true;
        report.notes.push(format!(
            "the history builds the part; it has {} faces where SolidWorks' has {} (neighbouring faces on one surface merged)",
            b.faces, a.faces
        ));
    }

    // The parts are named after the file, as SolidWorks names a part's body (several: "name (2)" …).
    let solids: Vec<cadrs_core::PartId> = s
        .parts(history_el)
        .iter()
        .filter(|p| p.solid.volume() > 0.0)
        .map(|p| p.id)
        .collect();
    for (i, part) in solids.iter().enumerate() {
        let name = if i == 0 {
            stem.clone()
        } else {
            format!("{stem} ({})", i + 1)
        };
        let _ = s.run(&cadrs_core::commands::RenamePart {
            element: history_el,
            part: *part,
            name,
        });
    }
    // The material, from cadrs's library (by what SolidWorks calls it).
    if let Some((sw_name, ours)) = report.material.as_mut()
        && let Some(m) = library_material(sw_name)
    {
        *ours = Some(m.name.clone());
        for el in [history_el, exact_el] {
            let parts: Vec<cadrs_core::PartId> = s.parts(el).iter().map(|p| p.id).collect();
            if !parts.is_empty() {
                let _ = s.run(&cadrs_core::commands::SetPartMaterial {
                    element: el,
                    parts,
                    material: Some(m.clone()),
                });
            }
        }
    }
    // SolidWorks' colours on the history's parts (the saved body's Import has them already).
    if report.matches
        && let Ok(p) = sw.active_partition()
    {
        appearance::apply(s, history_el, &p.data, &mut report);
    }
    let element = if report.matches {
        // The history is the part: the exact body's tab goes.
        s.run(&cadrs_core::commands::DeleteElement { id: exact_el })
            .map_err(|e| e.to_string())?;
        s.run(&cadrs_core::commands::RenameElement {
            id: history_el,
            name: stem,
        })
        .map_err(|e| e.to_string())?;
        history_el
    } else {
        exact_el
    };
    Ok(PartImport { element, report })
}

/// The cadrs library material a SolidWorks material name stands for, if any.
pub fn library_material(sw: &str) -> Option<cadrs_core::material::Material> {
    let l = sw.to_lowercase();
    const TABLE: &[(&[&str], &str)] = &[
        (&["6061"], "Aluminum - 6061"),
        (&["7075"], "Aluminum - 7075"),
        (&["1060"], "Aluminum - 1060"),
        (&["a380", "380 alloy"], "Aluminum - 380"),
        (&["304", "stainless"], "Stainless Steel - 304"),
        (&["a36"], "Steel - A36"),
        (
            &["plain carbon", "1020", "1018", "1045", "carbon steel"],
            "Carbon Steel",
        ),
        (&["cast iron", "grey iron", "gray iron"], "Cast Iron"),
        (&["brass"], "Brass"),
        (&["bronze"], "Bronze"),
        (&["copper"], "Copper"),
        (&["ti-6al", "titanium"], "Titanium - Ti-6Al-4V"),
        (&["abs"], "ABS"),
        (&["pla"], "PLA"),
        (&["nylon", "pa66", "pa 66", "polyamide"], "Nylon 6/6"),
        (&["polycarbonate"], "Polycarbonate"),
        (&["acetal", "delrin", "pom"], "Acetal"),
        (&["acrylic", "pmma"], "Acrylic"),
        (&["polypropylene"], "Polypropylene"),
        (&["alumin"], "Aluminum - 6061"),
        (&["steel"], "Steel"),
    ];
    let word = |k: &str| {
        // Short keys (abs, pla, pom) as whole words only.
        if k.len() > 4 {
            l.contains(k)
        } else {
            l.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|w| w == k)
        }
    };
    TABLE
        .iter()
        .find(|(keys, _)| keys.iter().any(|k| word(k)))
        .and_then(|(_, name)| cadrs_core::material::library(name))
        .or_else(|| {
            cadrs_core::material::search(sw)
                .first()
                .map(|m| m.material())
        })
}
