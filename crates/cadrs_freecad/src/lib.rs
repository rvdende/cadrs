//! Imports FreeCAD documents (`.FCStd`) as cadrs documents with their whole design history:
//! every sketch with its geometry, constraints and dimensions, every PartDesign and Part
//! feature as the cadrs feature that does the same, spreadsheet aliases and VarSet properties
//! as variables, each expression in cadrs's grammar naming them, so the design stays editable.
//!
//! FreeCAD's stored shapes (`*.brp`) are what each translated feature is checked against (its
//! volume and extent), and what the element names features pick (`Edge12`, `Face3`) are read
//! from. Where a feature can't be translated, or its translation doesn't build what FreeCAD
//! did, FreeCAD's shape stands in for it, named as it was and showing the error
//! "error importing freecad: …", so the rest of the history builds and the work goes on; the
//! translation, when there is one, is kept beside it (suppressed) to finish by hand.
//!
//! The reader ([`reader`]) is MitCad's (MIT; see NOTICE). No FreeCAD code is used.

pub mod reader;

mod expr;
mod features;
mod geom;
mod params;
mod part;
mod sketch;
mod studio;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use cadrs_core::commands::{
    AddElement, AddFeature, DeleteFeature, NewElementKind, RenameFeature, ReplaceFeature,
    SetSuppressed,
};
use cadrs_core::document::{DeletePartFeature, Document, FeatureKind};
use cadrs_core::ids::{ElementId, FeatureId, PartId};
use cadrs_core::import::ImportFeature;
use cadrs_core::parts::Part;
use cadrs_core::plane::{PlaneFeature, PlaneType};
use cadrs_sketch::{FeaturePlane, PlaneFrame, PlaneRef};

pub use studio::{Shape, Studio};

use crate::geom::{Frame, dot, fmt_num, sub};
use crate::params::Params;
use crate::reader::{Document as FcDoc, FcstdFile, Object, Placement};
use crate::sketch::Drawn;
use crate::studio::{Stored, run};

/// What became of one of the file's objects.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Translated, and it builds what FreeCAD did.
    Built,
    /// Translated, with something of it left out or differing (said what).
    Partial(String),
    /// Not translated, or its translation doesn't build what FreeCAD did: FreeCAD's shape
    /// stands in for it, in error (said why).
    Failed(String),
    /// Not imported (said why).
    Skipped(String),
}

/// One of the file's objects and what became of it.
#[derive(Debug, Clone)]
pub struct Row {
    /// Its label.
    pub name: String,
    /// Its FreeCAD type (`PartDesign::Pad`).
    pub kind: String,
    pub outcome: Outcome,
}

/// How an import went.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub file_name: String,
    /// The FreeCAD that saved it.
    pub version: String,
    pub rows: Vec<Row>,
    /// What FreeCAD stored for the shown objects.
    pub exact: Option<Shape>,
    /// What the imported history builds.
    pub replayed: Option<Shape>,
    pub notes: Vec<String>,
}

impl Report {
    /// Whether the history builds what FreeCAD stored, with nothing standing in.
    pub fn matches(&self) -> bool {
        self.count(|o| matches!(o, Outcome::Failed(_))) == 0
            && match (self.exact, self.replayed) {
                (Some(a), Some(b)) => a.close(&b),
                (None, None) => true,
                _ => false,
            }
    }

    pub fn count(&self, f: impl Fn(&Outcome) -> bool) -> usize {
        self.rows.iter().filter(|r| f(&r.outcome)).count()
    }

    /// The report as text, for a console.
    pub fn text(&self) -> String {
        let mut s = format!("{} (FreeCAD {})\n", self.file_name, self.version);
        for r in &self.rows {
            let o = match &r.outcome {
                Outcome::Built => "built".to_string(),
                Outcome::Partial(w) => format!("partly: {w}"),
                Outcome::Failed(w) => format!("FreeCAD's shape stands in: {w}"),
                Outcome::Skipped(w) => format!("not imported: {w}"),
            };
            s += &format!("  {:<28} {:<28} {o}\n", r.name, r.kind);
        }
        for n in &self.notes {
            s += &format!("  note: {n}\n");
        }
        let shape = |x: &Option<Shape>| match x {
            Some(x) if x.sheet => format!("sheets of {:.3} mm²", x.volume),
            Some(x) => format!("{:.3} mm³", x.volume),
            None => "none".into(),
        };
        s += &format!(
            "  {} of {} built ({} partly, {} standing in); FreeCAD's shape {}; history {}; {}\n",
            self.count(|o| matches!(o, Outcome::Built)),
            self.rows.len(),
            self.count(|o| matches!(o, Outcome::Partial(_))),
            self.count(|o| matches!(o, Outcome::Failed(_))),
            shape(&self.exact),
            shape(&self.replayed),
            if self.matches() {
                "the history builds the design"
            } else {
                "the history does not build all of the design"
            }
        );
        s
    }
}

/// An imported document and how it went.
pub struct Imported {
    pub doc: Document,
    pub report: Report,
}

/// Whether `file_name` is a FreeCAD document.
pub fn is_freecad(file_name: &str) -> bool {
    file_name.to_ascii_lowercase().ends_with(".fcstd")
}

fn stem_of(file_name: &str) -> String {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    base.rsplit_once('.').map_or(base, |(s, _)| s).to_string()
}

/// Imports the FreeCAD document `bytes` (named `file_name`) into a new cadrs document: one
/// Part Studio with its whole history. Links into other files are left out: see
/// [`import_with`].
pub fn import(file_name: &str, bytes: &[u8]) -> Result<Imported, String> {
    import_with(file_name, bytes, &|_| None)
}

/// [`import`], with `linked` reading the other files the document's links point to (by the
/// path FreeCAD stores, relative to the document's folder): what a link shows of one comes in
/// as its shape.
pub fn import_with(
    file_name: &str,
    bytes: &[u8],
    linked: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<Imported, String> {
    let fc = FcstdFile::from_bytes(bytes.to_vec()).map_err(|e| format!("{file_name}: {e}"))?;
    let stem = stem_of(file_name);
    let mut s = Studio::new(Document::empty(stem.clone()));
    let el = ElementId::new();
    run(
        &mut s,
        &AddElement {
            id: el,
            kind: NewElementKind::PartStudio,
            name: Some(stem),
            after: None,
        },
    )?;
    let doc = &fc.document;
    let report = Report {
        file_name: file_name.to_string(),
        version: doc.program_version.clone(),
        notes: fc.warnings.clone(),
        ..Default::default()
    };
    let mut imp = Importer {
        fc: &fc,
        doc,
        s,
        el,
        params: Params::collect(doc),
        report,
        drawn: HashMap::new(),
        planes: HashMap::new(),
        built: HashMap::new(),
        part_of: HashMap::new(),
        body_part: HashMap::new(),
        owner: HashMap::new(),
        stored: HashMap::new(),
        no_check: false,
        link_shapes: HashMap::new(),
        link_sources: HashMap::new(),
        linked,
        other_files: HashMap::new(),
    };
    imp.run()?;
    Ok(Imported {
        doc: imp.s.doc,
        report: imp.report,
    })
}

/// Where a feature's result goes, to know the part it leaves.
#[derive(Debug, Clone)]
pub(crate) enum Dest {
    /// A PartDesign body's solid (its part, or this feature's new one).
    Body(String),
    /// A part the feature changes (a boolean's target).
    Part(PartId),
    /// The feature's own new part.
    New,
}

/// What a check of a feature against FreeCAD's shape says.
pub(crate) enum Check {
    Agrees,
    /// Nearly FreeCAD's ([`Shape::close`]): kept, the difference noted.
    Close(String),
    Differs(String),
    /// Nothing to check against (no stored shape, or one FreeCAD didn't keep up to date).
    Unknown,
}

pub(crate) struct Importer<'a> {
    pub fc: &'a FcstdFile,
    /// The FreeCAD document.
    pub doc: &'a FcDoc,
    pub s: Studio,
    /// The Part Studio.
    pub el: ElementId,
    pub params: Params,
    pub report: Report,
    /// The sketches drawn, by FreeCAD name.
    pub drawn: HashMap<String, Drawn>,
    /// Datum and origin planes, by FreeCAD name.
    pub planes: HashMap<String, PlaneRef>,
    /// The cadrs feature each FreeCAD object became.
    pub built: HashMap<String, FeatureId>,
    /// The part holding each FreeCAD object's result.
    pub part_of: HashMap<String, PartId>,
    /// Each body's solid so far.
    pub body_part: HashMap<String, PartId>,
    /// The FreeCAD object whose result each part last held.
    pub owner: HashMap<PartId, String>,
    stored: HashMap<String, Option<Rc<Stored>>>,
    /// Set while one FreeCAD object becomes several cadrs features: only the last is checked.
    pub no_check: bool,
    /// What FreeCAD shows of each link (the linked shapes, moved): links store none.
    pub link_shapes: HashMap<String, Vec<Shape>>,
    /// What each link shows: FreeCAD's stored shapes it reaches (through links of links), each
    /// with the map that takes it there.
    pub link_sources: HashMap<String, Vec<(Rc<crate::studio::Stored>, crate::part::Map3)>>,
    /// Reads another file a link points to.
    pub linked: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    /// The other files read, by the path links give.
    pub other_files: HashMap<String, Option<Rc<FcstdFile>>>,
}

const CONTAINERS: &[&str] = &[
    "PartDesign::Body",
    "App::Part",
    "App::DocumentObjectGroup",
    "App::Origin",
    "Assembly::AssemblyObject",
    "Assembly::JointGroup",
];

fn is_container(o: &Object) -> bool {
    CONTAINERS.contains(&o.type_name.as_str())
}

impl<'a> Importer<'a> {
    // Objects and placements ---------------------------------------------------------------

    pub(crate) fn obj(&self, name: &str) -> Option<&'a Object> {
        self.doc.object(name)
    }

    pub(crate) fn label_of(&self, name: &str) -> String {
        self.obj(name)
            .map_or_else(|| name.to_string(), |o| o.label().to_string())
    }

    /// The Body, App::Part or group whose `Group` holds `name`.
    pub(crate) fn container(&self, name: &str) -> Option<&'a Object> {
        self.doc.objects.iter().find(|o| {
            (is_container(o) && o.links("Group").iter().any(|l| l.object == name))
                // (an origin's axes and planes are its; an origin is its body's or part's)
                || (o.type_name == "App::Origin" && o.links("OriginFeatures").iter().any(|l| l.object == name))
                || (o.type_name != "App::Origin" && o.link("Origin").is_some_and(|l| l.object == name))
        })
    }

    /// The PartDesign body `name` is a feature of.
    pub(crate) fn body_of(&self, name: &str) -> Option<&'a Object> {
        self.container(name)
            .filter(|c| c.type_name == "PartDesign::Body")
    }

    /// The placement of `name`'s container in model space (its stored shape's frame).
    pub(crate) fn container_global(&self, name: &str) -> Placement {
        let mut seen = HashSet::new();
        self.container_global_in(name, &mut seen)
    }

    fn container_global_in(&self, name: &str, seen: &mut HashSet<String>) -> Placement {
        if !seen.insert(name.to_string()) {
            return Placement::IDENTITY;
        }
        match self.container(name) {
            Some(c) => self
                .container_global_in(&c.name, seen)
                .multiply(&c.placement().unwrap_or_default()),
            None => Placement::IDENTITY,
        }
    }

    /// `name`'s own placement in model space (its container's, then its own).
    pub(crate) fn global(&self, name: &str) -> Placement {
        let own = self
            .obj(name)
            .and_then(|o| o.placement())
            .unwrap_or_default();
        self.container_global(name).multiply(&own)
    }

    /// FreeCAD's stored shape of `name`, in model space (read once).
    pub(crate) fn stored(&mut self, name: &str) -> Option<Rc<Stored>> {
        if let Some(s) = self.stored.get(name) {
            return s.clone();
        }
        let place = self.container_global(name);
        let s = self
            .fc
            .shape_data(name)
            .ok()
            .flatten()
            .and_then(|b| {
                Stored::read(b, &place)
                    .map_err(|e| {
                        if std::env::var_os("CADRS_FREECAD_DEBUG").is_some() {
                            eprintln!("[freecad] {name}: FreeCAD's shape not read: {e}");
                        }
                    })
                    .ok()
            })
            .map(Rc::new);
        self.stored.insert(name.to_string(), s.clone());
        s
    }

    // Features ------------------------------------------------------------------------------

    pub(crate) fn row(&mut self, name: &str, outcome: Outcome) {
        let kind = self
            .obj(name)
            .map(|o| o.type_name.clone())
            .unwrap_or_default();
        self.report.rows.push(Row {
            name: self.label_of(name),
            kind,
            outcome,
        });
    }

    pub(crate) fn rename(&mut self, id: FeatureId, name: &str) {
        if !name.is_empty() {
            let _ = self.s.run(&RenameFeature {
                element: self.el,
                feature: id,
                name: name.to_string(),
            });
        }
    }

    /// Adds feature `kind` for FreeCAD object `name`, named as it is.
    pub(crate) fn add(
        &mut self,
        name: &str,
        base: &str,
        kind: FeatureKind,
    ) -> Result<FeatureId, String> {
        let id = FeatureId::new();
        run(
            &mut self.s,
            &AddFeature {
                element: self.el,
                feature: id,
                base_name: base.into(),
                kind,
            },
        )?;
        let label = self.label_of(name);
        self.rename(id, &label);
        self.built.insert(name.to_string(), id);
        Ok(id)
    }

    /// Adds a helper feature (a plane, a part's removal), named `label`.
    pub(crate) fn add_helper(
        &mut self,
        label: &str,
        base: &str,
        kind: FeatureKind,
    ) -> Result<FeatureId, String> {
        let id = FeatureId::new();
        run(
            &mut self.s,
            &AddFeature {
                element: self.el,
                feature: id,
                base_name: base.into(),
                kind,
            },
        )?;
        self.rename(id, label);
        Ok(id)
    }

    /// Feature `id` with `kind` instead.
    pub(crate) fn set_kind(&mut self, id: FeatureId, kind: FeatureKind) -> bool {
        let Some(mut feature) = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(id))
            .cloned()
        else {
            return false;
        };
        feature.kind = kind;
        self.s
            .run(&ReplaceFeature {
                element: self.el,
                feature,
                label: "Edit".into(),
            })
            .is_ok()
    }

    fn kind_of(&self, id: FeatureId) -> Option<FeatureKind> {
        Some(self.s.doc.element(self.el)?.feature(id)?.kind.clone())
    }

    /// A fixed plane feature with `frame`, named `label`.
    pub(crate) fn fixed_plane(&mut self, frame: &Frame, label: &str) -> Result<PlaneRef, String> {
        let id = self.add_helper(
            label,
            "Plane",
            FeatureKind::Plane(PlaneFeature {
                kind: PlaneType::Fixed,
                fixed: Some(PlaneFrame {
                    origin: frame.origin,
                    u: frame.x,
                    v: frame.y,
                }),
                ..PlaneFeature::default()
            }),
        )?;
        let b = self.s.build(self.el).ok_or("no rebuild")?;
        let pf = *b.planes.get(&id).ok_or("the plane did not build")?;
        Ok(PlaneRef::Feature(FeaturePlane::new(id.0, pf)))
    }

    /// The plane a sketch in `frame` is drawn on: one whose u and v are the sketch's x and y
    /// (so its coordinates are FreeCAD's): `prefer` (the datum plane it is attached to) or a
    /// default plane when it is one, else a fixed plane named after the sketch.
    pub(crate) fn plane_for(
        &mut self,
        frame: &Frame,
        label: &str,
        prefer: Option<PlaneRef>,
    ) -> Result<PlaneRef, String> {
        let same = |p: &PlaneFrame| {
            let eq = |a: [f64; 3], b: [f64; 3], t: f64| (0..3).all(|k| (a[k] - b[k]).abs() <= t);
            eq(p.origin, frame.origin, 1e-9) && eq(p.u, frame.x, 1e-12) && eq(p.v, frame.y, 1e-12)
        };
        if let Some(p) = prefer
            && same(&p.frame())
        {
            return Ok(p);
        }
        if let Some(p) = PlaneRef::ALL.into_iter().find(|p| same(&p.frame())) {
            return Ok(p);
        }
        self.fixed_plane(frame, &format!("{label} plane"))
    }

    // Values -------------------------------------------------------------------------------

    /// Property `prop` of `o` as a value and a cadrs expression (`unit` "mm", "deg" or ""):
    /// its bound expression where it has one that translates, else its value.
    pub(crate) fn quantity(&mut self, o: &Object, prop: &str, unit: &str) -> (f64, String) {
        let v = o.f64(prop).unwrap_or(0.0);
        let literal = if unit.is_empty() {
            fmt_num(v)
        } else {
            format!("{} {unit}", fmt_num(v))
        };
        let e = match self.params.bound(self.doc, o, prop) {
            Some(Ok(e)) => e,
            Some(Err(text)) => {
                self.report.notes.push(format!(
                    "{}.{prop}: \"{text}\" has no cadrs counterpart: its value taken",
                    o.label()
                ));
                literal
            }
            None => literal,
        };
        (v, e)
    }

    /// An enumeration property's text (`Type` → "Length"), "" when unset.
    pub(crate) fn enum_text(&self, o: &Object, prop: &str) -> String {
        self.doc
            .enum_text(o, prop)
            .map(|t| t.trim_start_matches('?').to_string())
            .unwrap_or_default()
    }

    // Results and checks --------------------------------------------------------------------

    /// The parts after feature `id`, the result tracked as `into`, for FreeCAD object `name`.
    pub(crate) fn track(&mut self, name: &str, id: FeatureId, into: &Dest) {
        let parts = self.s.parts(self.el);
        let exists = |p: PartId| parts.iter().any(|x| x.id == p);
        let new = parts.iter().find(|p| p.id.feature == id).map(|p| p.id);
        let part = match into {
            Dest::Body(b) => match self.body_part.get(b).copied().filter(|p| exists(*p)) {
                Some(p) => Some(p),
                None => new,
            },
            Dest::Part(p) => Some(*p).filter(|p| exists(*p)).or(new),
            Dest::New => new,
        };
        if let Some(p) = part {
            if let Dest::Body(b) = into {
                self.body_part.insert(b.clone(), p);
                self.part_of.insert(b.clone(), p);
            }
            self.part_of.insert(name.to_string(), p);
            self.owner.insert(p, name.to_string());
        }
        // (a new feature's every part: disjoint regions make several)
        if matches!(into, Dest::New) {
            for x in parts.iter().filter(|x| x.id.feature == id) {
                self.owner.insert(x.id, name.to_string());
            }
        }
    }

    /// The parts holding `name`'s result.
    pub(crate) fn result_parts(&self, name: &str) -> Vec<Part> {
        let Some(p) = self.part_of.get(name) else {
            return Vec::new();
        };
        self.s
            .parts(self.el)
            .into_iter()
            .filter(|x| x.id == *p || self.owner.get(&x.id).is_some_and(|o| o == name))
            .collect()
    }

    /// Whether what `name`'s feature builds is what FreeCAD stored for it.
    pub(crate) fn check(&mut self, name: &str) -> Check {
        let stale = self.obj(name).is_some_and(|o| o.state.is_stale());
        if stale {
            return Check::Unknown;
        }
        let Some(stored) = self.stored(name) else {
            return Check::Unknown;
        };
        let Some(want) = stored.shape else {
            return Check::Unknown;
        };
        let parts = self.result_parts(name);
        let refs: Vec<&Part> = parts.iter().collect();
        let Some(got) = Shape::of_refs(&refs, None) else {
            return Check::Differs("it builds nothing".into());
        };
        if want.agrees(&got) {
            Check::Agrees
        } else if want.close(&got) {
            Check::Close(format!(
                "built by cadrs's kernel; it differs from FreeCAD's shape by {}",
                want.difference(&got)
            ))
        } else if want.sheet != got.sheet {
            Check::Differs(if got.sheet {
                "it builds surfaces where FreeCAD built a solid".into()
            } else {
                "it builds a solid where FreeCAD built surfaces".into()
            })
        } else {
            Check::Differs(format!(
                "it builds {:.3} {} where FreeCAD built {:.3}",
                got.volume,
                if got.sheet { "mm²" } else { "mm³" },
                want.volume
            ))
        }
    }

    /// Adds feature `kind` (the first reading) for `name`, then tries the other readings
    /// until one builds what FreeCAD did. None agreeing: FreeCAD's shape stands in (the
    /// translation kept, suppressed, beside it). `partial` notes what the translation leaves
    /// out.
    pub(crate) fn settle(
        &mut self,
        name: &str,
        base: &str,
        readings: Vec<FeatureKind>,
        into: Dest,
        replaces: Vec<PartId>,
        partial: Option<String>,
    ) -> Result<Outcome, String> {
        let mut readings = readings.into_iter();
        let first = readings.next().ok_or("nothing to build")?;
        let before = (
            self.body_part.clone(),
            self.part_of.clone(),
            self.owner.clone(),
        );
        let id = self.add(name, base, first.clone())?;
        let after_tip = self.after_tip(name);
        let suppressed =
            after_tip || self.obj(name).and_then(|o| o.bool("Suppressed")) == Some(true);
        let mut kept: Option<(FeatureKind, String)> = None;
        let mut close: Option<(FeatureKind, String)> = None;
        let mut errors: Vec<String> = Vec::new();
        let mut kind = Some(first);
        while let Some(k) = kind.take() {
            if self.kind_of(id).as_ref() != Some(&k) {
                self.set_kind(id, k.clone());
            }
            (self.body_part, self.part_of, self.owner) = before.clone();
            let debug = std::env::var_os("CADRS_FREECAD_DEBUG").is_some();
            match self.s.error(self.el, id) {
                Some(e) => {
                    if debug {
                        eprintln!("[freecad] {name}: reading {k:?}\n  error: {e}");
                    }
                    // (FreeCAD's feature changed nothing, as cadrs's reports it does: kept)
                    self.track(name, id, &into);
                    if !suppressed && matches!(self.check(name), Check::Agrees | Check::Close(_)) {
                        return Ok(Outcome::Partial(format!(
                            "it changes nothing in FreeCAD either; cadrs says: {e}"
                        )));
                    }
                    (self.body_part, self.part_of, self.owner) = before.clone();
                    errors.push(e)
                }
                None => {
                    self.track(name, id, &into);
                    if suppressed {
                        break;
                    }
                    let check = if self.no_check {
                        Check::Unknown
                    } else {
                        self.check(name)
                    };
                    if debug {
                        let got = Shape::of(&self.result_parts(name));
                        let want = self.stored(name).and_then(|s| s.shape);
                        eprintln!(
                            "[freecad] {name}: reading {k:?}\n  builds {got:?}\n  FreeCAD {want:?}"
                        );
                    }
                    // (FreeCAD stored a shape cadrs can't read: built, unchecked)
                    let unread = !self.no_check
                        && self.stored(name).is_none()
                        && self.fc.shape_data(name).ok().flatten().is_some();
                    match check {
                        Check::Agrees | Check::Unknown => {
                            let mut notes: Vec<String> = partial.into_iter().collect();
                            if unread {
                                notes.push(
                                    "FreeCAD's shape of it could not be read, so it is not checked"
                                        .into(),
                                );
                            }
                            return Ok(if notes.is_empty() {
                                Outcome::Built
                            } else {
                                Outcome::Partial(notes.join("; "))
                            });
                        }
                        Check::Close(d) => {
                            if close.is_none() {
                                close = Some((k.clone(), d));
                            }
                        }
                        Check::Differs(d) => {
                            if kept.is_none() {
                                kept = Some((k.clone(), d));
                            }
                        }
                    }
                }
            }
            kind = readings.next();
        }
        if suppressed {
            // (FreeCAD's shape of a suppressed feature is its base's: nothing to check)
            let _ = self.s.run(&SetSuppressed {
                element: self.el,
                features: vec![id],
                suppressed: true,
                label: "Suppress".into(),
            });
            (self.body_part, self.part_of, self.owner) = before;
            return Ok(Outcome::Partial(if after_tip {
                "after its body's Tip: suppressed, as FreeCAD leaves it out".into()
            } else {
                "suppressed, as in FreeCAD".into()
            }));
        }
        // None agrees, one comes close: that one, the difference noted.
        if let Some((k, d)) = close {
            if self.kind_of(id).as_ref() != Some(&k) {
                self.set_kind(id, k);
            }
            (self.body_part, self.part_of, self.owner) = before;
            self.track(name, id, &into);
            let mut notes: Vec<String> = partial.into_iter().collect();
            notes.push(d);
            return Ok(Outcome::Partial(notes.join("; ")));
        }
        // None agrees: the first that built (or the first reading) stays, suppressed, and
        // FreeCAD's shape stands in.
        let (k, why) = match kept {
            Some((k, d)) => (k, d),
            None => {
                let e = errors
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "it does not build".into());
                (
                    self.kind_of(id)
                        .unwrap_or(FeatureKind::DeletePart(DeletePartFeature::default())),
                    e,
                )
            }
        };
        self.set_kind(id, k);
        (self.body_part, self.part_of, self.owner) = before;
        let label = self.label_of(name);
        self.rename(id, &format!("{label} (translation)"));
        let _ = self.s.run(&SetSuppressed {
            element: self.el,
            features: vec![id],
            suppressed: true,
            label: "Suppress".into(),
        });
        self.built.remove(name);
        Ok(self.stand_in(name, &why, &into, replaces))
    }

    /// FreeCAD's stored shape of `name` in place of its feature, in error ("error importing
    /// freecad: `why`"), named as the feature is; the parts it replaces (a body's solid
    /// before it, a boolean's inputs) removed.
    pub(crate) fn stand_in(
        &mut self,
        name: &str,
        why: &str,
        into: &Dest,
        mut replaces: Vec<PartId>,
    ) -> Outcome {
        let label = self.label_of(name);
        let bytes = match self.fc.shape_data(name) {
            Ok(Some(b)) if !b.is_empty() => b,
            _ => return Outcome::Skipped(format!("{why} (and FreeCAD kept no shape for it)")),
        };
        let mut x = match ImportFeature::from_file(&format!("{label}.brp"), bytes) {
            Ok(x) => x,
            Err(e) => return Outcome::Skipped(format!("{why} (and its shape doesn't read: {e})")),
        };
        x.import_error = Some(format!("error importing freecad: {why}"));
        let g = self.container_global(name);
        if !g.is_identity(1e-12) {
            x.placement = Some((g.position, g.rotation));
        }
        if let Dest::Body(b) = into
            && let Some(p) = self.body_part.get(b)
        {
            replaces.push(*p);
        }
        let id = match self.add(name, "Import", FeatureKind::Import(x)) {
            Ok(id) => id,
            Err(e) => {
                return Outcome::Skipped(format!("{why} (and its shape doesn't import: {e})"));
            }
        };
        // (a stand-in's part is the body's or the object's from here on)
        let parts = self.s.parts(self.el);
        if let Some(p) = parts.iter().find(|p| p.id.feature == id).map(|p| p.id) {
            if let Dest::Body(b) = into {
                self.body_part.insert(b.clone(), p);
                self.part_of.insert(b.clone(), p);
            }
            self.part_of.insert(name.to_string(), p);
            self.owner.insert(p, name.to_string());
        }
        replaces.retain(|p| parts.iter().any(|x| x.id == *p));
        replaces.dedup();
        if !replaces.is_empty() {
            let _ = self.add_helper(
                &format!("{label}: replaced parts"),
                "Delete part",
                FeatureKind::DeletePart(DeletePartFeature { parts: replaces }),
            );
        }
        Outcome::Failed(why.to_string())
    }

    // The run ------------------------------------------------------------------------------

    /// The objects in an order where each comes after those it uses.
    fn order(&self) -> Vec<&'a Object> {
        let doc = self.doc;
        let skip = [
            "Group",
            "Origin",
            "OriginFeatures",
            "_Body",
            "ExpressionEngine",
        ];
        let mut out: Vec<&'a Object> = Vec::new();
        let mut state: HashMap<&str, u8> = HashMap::new();
        fn visit<'b>(
            o: &'b Object,
            doc: &'b FcDoc,
            skip: &[&str],
            state: &mut HashMap<&'b str, u8>,
            out: &mut Vec<&'b Object>,
        ) {
            if state.get(o.name.as_str()).is_some() {
                return;
            }
            state.insert(&o.name, 1);
            let container = is_container(o);
            for (prop, l) in o.references() {
                if skip.contains(&prop) {
                    continue;
                }
                // (a body comes after its Tip and its base; other containers use nothing)
                if container
                    && !(o.type_name == "PartDesign::Body"
                        && (prop == "Tip" || prop == "BaseFeature"))
                {
                    continue;
                }
                if l.file.is_some() {
                    continue;
                }
                if let Some(d) = doc.object(&l.object) {
                    visit(d, doc, skip, state, out);
                }
            }
            state.insert(&o.name, 2);
            out.push(o);
        }
        for o in &doc.objects {
            visit(o, doc, &skip, &mut state, &mut out);
        }
        out
    }

    fn run(&mut self) -> Result<(), String> {
        // The variables first: every expression names them.
        let vars = self.params.features();
        for v in vars {
            let name = v.name.clone();
            if std::env::var_os("CADRS_FREECAD_DEBUG").is_some() {
                eprintln!("[freecad] variable {v:?}");
            }
            if let Err(e) = self.add_helper(&name, "Variable", FeatureKind::Variable(v)) {
                self.report
                    .notes
                    .push(format!("the variable {name} was not made: {e}"));
            }
        }
        self.report.notes.extend(self.params.problems.clone());
        for o in self.order() {
            self.object(o);
        }
        self.hide();
        // The whole: what FreeCAD stored for what is shown, against what the history builds.
        let parts = self.s.parts(self.el);
        let owners: HashSet<String> = parts
            .iter()
            .filter_map(|p| self.owner.get(&p.id))
            .map(|n| {
                self.body_of(n)
                    .map_or_else(|| n.clone(), |b| b.name.clone())
            })
            .collect();
        let mut shapes = Vec::new();
        let mut owners: Vec<String> = owners.into_iter().collect();
        owners.sort();
        // (what the history builds, measured per object as FreeCAD's shapes are)
        let shown_of = |imp: &Self, p: &Part| {
            imp.owner
                .get(&p.id)
                .map(|n| imp.body_of(n).map_or_else(|| n.clone(), |b| b.name.clone()))
        };
        let mut replayed = Vec::new();
        for n in &owners {
            let group: Vec<Part> = parts
                .iter()
                .filter(|p| shown_of(self, p).as_ref() == Some(n))
                .cloned()
                .collect();
            replayed.extend(Shape::of(&group));
        }
        let loose: Vec<Part> = parts
            .iter()
            .filter(|p| shown_of(self, p).is_none())
            .cloned()
            .collect();
        replayed.extend(Shape::of(&loose));
        for n in owners {
            if let Some(l) = self.link_shapes.get(&n) {
                shapes.extend(l.iter().copied());
            } else if let Some(s) = self.stored(&n).and_then(|s| s.shape) {
                shapes.push(s);
            } else if std::env::var_os("CADRS_FREECAD_DEBUG").is_some() {
                eprintln!(
                    "[freecad] {n}: nothing of FreeCAD's to compare ({:?})",
                    self.stored(&n).map(|s| s.shape)
                );
            }
        }
        if std::env::var_os("CADRS_FREECAD_DEBUG").is_some() {
            for p in &parts {
                eprintln!(
                    "[freecad] part {:?} of {:?}: {:?}",
                    p.name,
                    self.owner.get(&p.id),
                    Shape::of(std::slice::from_ref(p))
                );
            }
            for s in &shapes {
                eprintln!("[freecad] FreeCAD shows {s:?}");
            }
        }
        self.report.exact = combine(&shapes);
        self.report.replayed = combine(&replayed);
        Ok(())
    }

    /// Translates one object.
    fn object(&mut self, o: &'a Object) {
        let name = o.name.as_str();
        let t = o.type_name.as_str();
        if is_container(o)
            || t.starts_with("App::Origin")
            || matches!(t, "App::Plane" | "App::Line" | "App::Point" | "App::VarSet")
            || t.starts_with("Spreadsheet::")
            || t.starts_with("Assembly::Joint")
            || t == "App::TextDocument"
            || t == "App::Annotation"
        {
            if matches!(t, "App::Plane") {
                // (an origin plane: what sketches and mirrors attached to it use)
                let f = Frame::of(&self.global(name));
                if let Some(p) = PlaneRef::ALL.into_iter().find(|p| {
                    let pf = p.frame();
                    dot(sub(pf.origin, f.origin), sub(pf.origin, f.origin)) < 1e-18
                        && (dot(pf.u, f.x) - 1.0).abs() < 1e-12
                        && (dot(pf.v, f.y) - 1.0).abs() < 1e-12
                }) {
                    self.planes.insert(name.to_string(), p);
                }
            }
            if t == "PartDesign::Body" {
                self.body(o);
            }
            return;
        }
        if t == "Sketcher::SketchObject" || t.ends_with("SketchObjectPython") {
            if let Err(e) = self.sketch(name) {
                self.row(name, Outcome::Skipped(e));
            }
            return;
        }
        if self.in_multi_transform(name) {
            return;
        }
        let r = if t.starts_with("PartDesign::") {
            self.partdesign(o)
        } else if t.starts_with("Part::") {
            self.part(o)
        } else if t == "App::Link" || t == "App::LinkElement" {
            self.link(o)
        } else if let Some(l) = o.link("ObjectToGround") {
            // An assembly's grounded joint: what it grounds stays where its link put it, as
            // every part of the Part Studio does.
            Ok(Outcome::Partial(format!(
                "grounds {}, which stays where it is placed",
                self.label_of(&l.object)
            )))
        } else {
            Err(format!("{t} has no cadrs counterpart"))
        };
        let outcome = match r {
            Ok(x) => x,
            Err(why) => {
                // (only what makes a shape stands in; reference geometry is left out)
                let into = match self.body_of(name) {
                    Some(b) => Dest::Body(b.name.clone()),
                    None => Dest::New,
                };
                let replaces = self.consumed(o);
                if self.fc.shape_data(name).ok().flatten().is_some() {
                    self.stand_in(name, &why, &into, replaces)
                } else {
                    Outcome::Skipped(why)
                }
            }
        };
        self.row(name, outcome);
    }

    /// Whether `name` is a feature of a body after its Tip (FreeCAD leaves it out).
    pub(crate) fn after_tip(&self, name: &str) -> bool {
        let Some(body) = self.body_of(name) else {
            return false;
        };
        let Some(tip) = body.link("Tip").map(|l| l.object.clone()) else {
            return false;
        };
        // (the Tip and the features it is built on)
        let mut chain = HashSet::new();
        let mut at = Some(tip);
        while let Some(n) = at {
            if !chain.insert(n.clone()) {
                break;
            }
            at = self
                .obj(&n)
                .and_then(|o| o.link("BaseFeature"))
                .map(|l| l.object.clone())
                .filter(|b| !b.is_empty());
        }
        if chain.contains(name) {
            return false;
        }
        let group: Vec<&str> = body
            .links("Group")
            .iter()
            .map(|l| l.object.as_str())
            .collect();
        let (Some(i), Some(t)) = (
            group.iter().position(|g| *g == name),
            group.iter().position(|g| {
                chain.contains(*g) && body.link("Tip").is_some_and(|l| l.object == *g)
            }),
        ) else {
            return false;
        };
        i > t
            && self
                .obj(name)
                .is_some_and(|o| o.property("BaseFeature").is_some())
    }

    /// Whether `name` is one of a MultiTransform's transformations (it builds them).
    fn in_multi_transform(&self, name: &str) -> bool {
        self.doc.objects.iter().any(|o| {
            o.type_name == "PartDesign::MultiTransform"
                && o.links("Transformations").iter().any(|l| l.object == name)
        })
    }

    /// The parts a Part workbench object takes in (and FreeCAD hides): its inputs.
    pub(crate) fn consumed(&self, o: &Object) -> Vec<PartId> {
        let mut v = Vec::new();
        if self.body_of(&o.name).is_some() {
            return v;
        }
        for prop in ["Base", "Tool", "Shapes", "Source", "Sources"] {
            for l in o.links(prop) {
                if let Some(p) = self.part_of.get(&l.object) {
                    v.push(*p);
                }
            }
            if let Some(l) = o.link(prop)
                && let Some(p) = self.part_of.get(&l.object)
                && !v.contains(p)
            {
                v.push(*p);
            }
        }
        v
    }

    /// A body: after its features, nothing of its own (its BaseFeature started it).
    fn body(&mut self, o: &Object) {
        let name = o.name.clone();
        let tip = o.link("Tip").map(|l| l.object.clone());
        // Features after the Tip: FreeCAD doesn't build them into the body.
        let group: Vec<String> = o.links("Group").iter().map(|l| l.object.clone()).collect();
        if let Some(tip) = &tip
            && let Some(i) = group.iter().position(|g| g == tip)
        {
            let after: Vec<String> = group[i + 1..]
                .iter()
                .filter(|g| {
                    self.obj(g).is_some_and(|x| {
                        x.type_name.starts_with("PartDesign::") && x.link("BaseFeature").is_some()
                    })
                })
                .map(|g| self.label_of(g))
                .collect();
            if !after.is_empty() {
                self.report.notes.push(format!(
                    "{}: {} come after its Tip (FreeCAD leaves them out of the body too)",
                    o.label(),
                    after.join(", ")
                ));
            }
        }
        if let Some(p) = self.body_part.get(&name).copied() {
            self.part_of.insert(name.clone(), p);
            self.owner.insert(p, name);
        }
    }

    /// Removes the parts of objects FreeCAD hides (inputs it keeps, construction).
    fn hide(&mut self) {
        let parts = self.s.parts(self.el);
        let mut gone = Vec::new();
        for p in &parts {
            let Some(owner) = self.owner.get(&p.id) else {
                continue;
            };
            let shown_obj = self
                .body_of(owner)
                .map_or_else(|| owner.clone(), |b| b.name.clone());
            if !self.shown(&shown_obj) {
                gone.push(p.id);
            }
        }
        if !gone.is_empty() {
            let _ = self.add_helper(
                "Hidden in FreeCAD",
                "Delete part",
                FeatureKind::DeletePart(DeletePartFeature { parts: gone }),
            );
        }
    }

    /// Whether `name` is shown, with every container it is in.
    pub(crate) fn shown(&self, name: &str) -> bool {
        let mut n = name.to_string();
        let mut seen = HashSet::new();
        loop {
            let Some(o) = self.obj(&n) else {
                return true;
            };
            if !self.fc.visible(o) {
                return false;
            }
            if !seen.insert(n.clone()) {
                return true;
            }
            match self.container(&n) {
                Some(c) => n = c.name.clone(),
                None => return true,
            }
        }
    }

    /// Removes feature `id` (a reading that is no use).
    pub(crate) fn delete(&mut self, id: FeatureId) {
        let _ = self.s.run(&DeleteFeature {
            element: self.el,
            feature: id,
            label: "Delete".into(),
        });
    }

    /// An Import feature of `name`'s stored shape, as its translation (a plain shape, which
    /// FreeCAD has no history for either).
    pub(crate) fn import_shape(&mut self, name: &str) -> Result<Outcome, String> {
        let label = self.label_of(name);
        let bytes = self
            .fc
            .shape_data(name)
            .map_err(|e| e.to_string())?
            .ok_or("FreeCAD kept no shape for it")?;
        let mut x = ImportFeature::from_file(&format!("{label}.brp"), bytes)?;
        let g = self.container_global(name);
        if !g.is_identity(1e-12) {
            x.placement = Some((g.position, g.rotation));
        }
        let id = self.add(name, "Import", FeatureKind::Import(x))?;
        if let Some(e) = self.s.error(self.el, id) {
            return Err(e);
        }
        self.track(name, id, &Dest::New);
        Ok(Outcome::Built)
    }
}

/// Several shapes' measures together.
fn combine(shapes: &[Shape]) -> Option<Shape> {
    let first = shapes.first()?;
    let mut out = *first;
    for s in &shapes[1..] {
        out.volume += s.volume;
        out.area += s.area;
        out.faces += s.faces;
        out.sheet &= s.sheet;
        for k in 0..3 {
            out.bbox[k] = out.bbox[k].min(s.bbox[k]);
            out.bbox[k + 3] = out.bbox[k + 3].max(s.bbox[k + 3]);
        }
    }
    Some(out)
}
