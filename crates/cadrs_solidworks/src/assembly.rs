//! SolidWorks assemblies (`.sldasm`) as cadrs documents: each part file the assembly uses as a
//! Part Studio (with its history, [`crate::import_part_into`]), each subassembly as an Assembly
//! tab, and the assembly's instances placed where SolidWorks has them.
//!
//! An assembly keeps no geometry. `swXmlContents/COMPINSTANCETREE` (plain XML) lists the files
//! it uses (`swFile`: id, type, path), the models (`swModel`: a file in a configuration) and,
//! inside each assembly's model, its instances (`swReference`: the model used, suppressed,
//! hidden, and `swTransform`). The parts' files are found beside the assembly, by name.
//!
//! `swTransform` is 16 numbers, a 4×4 matrix in row-vector form (metres): `p' = p R + t`, the
//! rotation's rows first (each padded with a 0), the translation in the last row. Mates are in
//! `Config-N-MatesList`, not read yet: the instances are placed and fixed where SolidWorks
//! solved them.

use std::collections::HashMap;

use cadrs_core::assembly::commands::InsertInstance;
use cadrs_core::assembly::{Instance, InstanceId, Pose};
use cadrs_core::commands::{AddElement, NewElementKind};
use cadrs_core::document::Document;
use cadrs_core::ids::ElementId;
use cadrs_core::library::DocumentMeta;

use crate::report::ImportReport;
use crate::{Imported, Studio, stem_of};

/// A file the assembly uses.
#[derive(Debug, Clone)]
pub struct SwFile {
    pub id: u32,
    pub assembly: bool,
    pub path: String,
}

/// An instance in an assembly.
#[derive(Debug, Clone)]
pub struct SwReference {
    pub name: String,
    /// The model (`swModel` id) it is.
    pub model: u32,
    pub suppressed: bool,
    pub hidden: bool,
    pub transform: [f64; 16],
}

/// A file in a configuration; an assembly's lists its instances.
#[derive(Debug, Clone)]
pub struct SwModel {
    pub id: u32,
    pub name: String,
    pub file: u32,
    pub configuration: String,
    /// Its configuration's number (the `N` of its `Config-N-…` streams).
    pub configuration_id: u32,
    pub references: Vec<SwReference>,
}

/// An assembly's instance tree.
#[derive(Debug, Clone, Default)]
pub struct InstanceTree {
    pub files: Vec<SwFile>,
    pub models: Vec<SwModel>,
    /// The model of the configuration last active (`swMostRecentConfiguration`): its
    /// placements are the ones SolidWorks solved last.
    pub active_model: Option<u32>,
}

impl InstanceTree {
    /// Reads `COMPINSTANCETREE`.
    pub fn parse(xml: &str) -> Self {
        let mut tree = InstanceTree::default();
        let mut open: Option<usize> = None;
        for tag in tags(xml) {
            let (name, closing, self_closing) = (tag.name, tag.closing, tag.self_closing);
            match name {
                "swFile" if !closing => {
                    tree.files.push(SwFile {
                        id: tag.num("id").unwrap_or(0),
                        assembly: tag.attr("swDocType") == Some("ASSEMBLY"),
                        path: tag.text("swPath").unwrap_or_default(),
                    });
                }
                "swModel" if closing => open = None,
                "swModel" => {
                    tree.models.push(SwModel {
                        id: tag.num("id").unwrap_or(0),
                        name: tag.text("swName").unwrap_or_default(),
                        file: tag.num("swFileRef").unwrap_or(0),
                        configuration: tag.text("swConfigurationName").unwrap_or_default(),
                        configuration_id: tag.num("swConfigurationId").unwrap_or(0),
                        references: Vec::new(),
                    });
                    if !self_closing {
                        open = Some(tree.models.len() - 1);
                    }
                }
                "swConfiguration"
                    if !closing && tag.attr("swMostRecentConfiguration") == Some("YES") =>
                {
                    tree.active_model = tag.num("swModelRef");
                }
                "swReference" if !closing => {
                    let mut transform = [0.0; 16];
                    let nums: Vec<f64> = tag
                        .attr("swTransform")
                        .unwrap_or_default()
                        .split_whitespace()
                        .filter_map(|x| x.parse().ok())
                        .collect();
                    if nums.len() == 16 {
                        transform.copy_from_slice(&nums);
                    } else {
                        transform = IDENTITY;
                    }
                    let r = SwReference {
                        name: tag
                            .text("swComponentName")
                            .or_else(|| tag.text("swName"))
                            .unwrap_or_default(),
                        model: tag.num("swModelRef").unwrap_or(0),
                        suppressed: tag.attr("swSuppressed") == Some("YES"),
                        hidden: tag.attr("swHidden") == Some("YES"),
                        transform,
                    };
                    if let Some(m) = open {
                        tree.models[m].references.push(r);
                    }
                }
                _ => {}
            }
        }
        tree
    }

    fn file(&self, id: u32) -> Option<&SwFile> {
        self.files.iter().find(|f| f.id == id)
    }

    fn model(&self, id: u32) -> Option<&SwModel> {
        self.models.iter().find(|m| m.id == id)
    }
}

const IDENTITY: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// A SolidWorks instance transform as a cadrs pose (Z up, mm).
pub fn pose_of(t: &[f64; 16]) -> Pose {
    // p' = p R + t (row vectors): as column vectors p' = Rᵀ p + t. Then into cadrs's space,
    // C (x, y, z) = (x, −z, y): rotation C Rᵀ Cᵀ, translation C t.
    let r = |i: usize, j: usize| t[i * 4 + j];
    let rt = [
        [r(0, 0), r(1, 0), r(2, 0)],
        [r(0, 1), r(1, 1), r(2, 1)],
        [r(0, 2), r(1, 2), r(2, 2)],
    ];
    let c = [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]];
    let mul = |a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]| {
        let mut m = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        m
    };
    let ct = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]];
    let rotation = mul(&mul(&c, &rt), &ct);
    let tr = [t[12], t[13], t[14]];
    Pose {
        rotation,
        translation: [tr[0] * 1000.0, -tr[2] * 1000.0, tr[1] * 1000.0],
    }
}

/// Imports the SolidWorks assembly `bytes` (file `file_name`): `resolve` gives the bytes of a
/// file it uses, by its file name (`part.SLDPRT`), or `None` if it isn't there.
pub fn import_assembly(
    bytes: &[u8],
    file_name: &str,
    resolve: &dyn Fn(&str) -> Option<Vec<u8>>,
    user: &str,
    now: i64,
) -> Result<Imported, String> {
    let sw = cadrs_sldprt::SwDocument::read(bytes)?;
    let xml = sw
        .streams
        .get("COMPINSTANCETREE")
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .ok_or("the assembly has no instance tree (COMPINSTANCETREE)")?;
    let tree = InstanceTree::parse(&xml);
    let stem = stem_of(file_name, "SolidWorks assembly");
    let mut s = Studio::new(Document::empty(stem.clone()));
    let mut report = ImportReport {
        file_name: file_name.to_string(),
        ..Default::default()
    };
    // The top assembly: the model whose file is this one (else the one no other uses).
    let used: std::collections::HashSet<u32> = tree
        .models
        .iter()
        .flat_map(|m| m.references.iter().map(|r| r.model))
        .collect();
    let top = tree
        .active_model
        .and_then(|a| tree.model(a))
        .filter(|m| !m.references.is_empty())
        .or_else(|| {
            tree.models
                .iter()
                .filter(|m| !m.references.is_empty() && !used.contains(&m.id))
                .find(|m| {
                    tree.file(m.file)
                        .is_some_and(|f| stem_of(&f.path, "") == stem)
                })
        })
        .or_else(|| {
            tree.models
                .iter()
                .find(|m| !m.references.is_empty() && !used.contains(&m.id))
        })
        .ok_or("the assembly lists no instances")?
        .clone();
    // A virtual component's part is kept inside the assembly (`VirtualComp/<name>`), not
    // beside it.
    let with_virtual = |name: &str| {
        resolve(name).or_else(|| {
            let stem = stem_of(name, "");
            let base = stem.split('^').next().unwrap_or(&stem);
            sw.streams
                .streams
                .iter()
                .find(|(k, _)| k.strip_prefix("VirtualComp/") == Some(base))
                .map(|(_, v)| v.clone())
        })
    };
    // The mates of the top assembly's configuration (a file may keep only some
    // configurations' lists: then the lowest one's).
    let mut mates = sw.mates(top.configuration_id);
    if mates.is_empty() {
        mates = (0..64)
            .map(|n| sw.mates(n))
            .find(|m| !m.is_empty())
            .unwrap_or_default();
    }
    let mut cx = Cx {
        s: &mut s,
        tree: &tree,
        resolve: &with_virtual,
        top: (top.id, mates),
        parts: HashMap::new(),
        assemblies: HashMap::new(),
        report: &mut report,
    };
    cx.assembly(&top, &stem)?;
    Ok(Imported {
        doc: s.doc,
        meta: DocumentMeta::new(user, now),
        report,
    })
}

struct Cx<'a> {
    s: &'a mut Studio,
    tree: &'a InstanceTree,
    resolve: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    /// The top assembly's model and its mates (replayed once its instances are placed).
    top: (u32, Vec<cadrs_sldprt::mates::Mate>),
    /// A part file (by name) → its Part Studio (`None`: it could not be imported).
    parts: HashMap<String, Option<ElementId>>,
    /// An assembly model → its Assembly tab.
    assemblies: HashMap<u32, ElementId>,
    report: &'a mut ImportReport,
}

impl Cx<'_> {
    /// The Assembly tab of assembly model `m`, made with its instances.
    fn assembly(&mut self, m: &SwModel, name: &str) -> Result<ElementId, String> {
        if let Some(&el) = self.assemblies.get(&m.id) {
            return Ok(el);
        }
        let el = ElementId::new();
        self.s
            .run(&AddElement {
                id: el,
                kind: NewElementKind::Assembly,
                name: Some(name.to_string()),
                after: None,
            })
            .map_err(|e| e.to_string())?;
        self.assemblies.insert(m.id, el);
        let mut counts: HashMap<ElementId, u32> = HashMap::new();
        let mut placed: Vec<crate::mates::Placed> = Vec::new();
        let mut numbers: HashMap<String, u32> = HashMap::new();
        for r in &m.references {
            let Some(model) = self.tree.model(r.model).cloned() else {
                self.report
                    .notes
                    .push(format!("{}: its model is not listed", r.name));
                continue;
            };
            let Some(file) = self.tree.file(model.file).cloned() else {
                self.report
                    .notes
                    .push(format!("{}: its file is not listed", r.name));
                continue;
            };
            let pose = pose_of(&r.transform);
            let (source, parts) = if file.assembly || !model.references.is_empty() {
                let sub = self.assembly(&model, &stem_of(&file.path, &model.name))?;
                (
                    cadrs_core::assembly::InstanceSource::Assembly { element: sub },
                    Vec::new(),
                )
            } else {
                let Some(studio) = self.part(&file.path) else {
                    continue;
                };
                let parts = self.s.parts(studio).iter().map(|p| p.id).collect();
                (
                    cadrs_core::assembly::InstanceSource::Studio {
                        element: studio,
                        board: None,
                    },
                    parts,
                )
            };
            let n = counts.entry(source.element()).or_default();
            *n += 1;
            let id = InstanceId::new();
            if let cadrs_core::assembly::InstanceSource::Studio { element, .. } = source {
                let k = numbers.entry(r.name.clone()).or_default();
                *k += 1;
                placed.push(crate::mates::Placed {
                    id,
                    studio: element,
                    pose,
                    name: r.name.clone(),
                    number: *k,
                });
            }
            let mut instance = Instance::new(id, source, pose);
            instance.index = *n;
            instance.parts = parts;
            instance.suppressed = r.suppressed;
            instance.hidden = r.hidden;
            // Fixed where SolidWorks solved it; the mates free the instances they move.
            instance.fixed = true;
            if let Err(e) = self.s.run(&InsertInstance {
                element: el,
                instance,
            }) {
                self.report.notes.push(format!("{}: {e}", r.name));
            }
        }
        // Its mates: the top assembly's are in this file, a subassembly's in its own.
        let mates = if m.id == self.top.0 {
            std::mem::take(&mut self.top.1)
        } else {
            self.tree
                .file(m.file)
                .map(|f| {
                    f.path
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or(&f.path)
                        .to_string()
                })
                .and_then(|leaf| (self.resolve)(&leaf))
                .and_then(|b| cadrs_sldprt::SwDocument::read(&b).ok())
                .map(|d| {
                    let mates = d.mates(m.configuration_id);
                    if mates.is_empty() {
                        (0..64)
                            .map(|n| d.mates(n))
                            .find(|x| !x.is_empty())
                            .unwrap_or_default()
                    } else {
                        mates
                    }
                })
                .unwrap_or_default()
        };
        crate::mates::replay(self.s, el, &mates, &placed, self.report);
        Ok(el)
    }

    /// The Part Studio of the part file at `path` (a SolidWorks path), imported on first use.
    fn part(&mut self, path: &str) -> Option<ElementId> {
        let leaf = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        if let Some(e) = self.parts.get(&leaf) {
            return *e;
        }
        let out = match (self.resolve)(&leaf) {
            None => {
                self.report
                    .notes
                    .push(format!("{leaf}: not found beside the assembly"));
                None
            }
            Some(bytes) => {
                match crate::import_part_into(self.s, &bytes, &leaf) {
                    Ok(p) => {
                        self.report
                            .features
                            .extend(p.report.features.into_iter().map(|mut f| {
                                f.name = format!("{leaf}: {}", f.name);
                                f
                            }));
                        if !p.report.matches {
                            self.report.notes.push(format!("{leaf}: its history does not build the part; the saved body is used"));
                        }
                        Some(p.element)
                    }
                    Err(e) => {
                        self.report.notes.push(format!("{leaf}: {e}"));
                        None
                    }
                }
            }
        };
        self.parts.insert(leaf, out);
        out
    }
}

/// An XML tag: its name and attributes.
struct Tag<'a> {
    name: &'a str,
    body: &'a str,
    closing: bool,
    self_closing: bool,
}

impl<'a> Tag<'a> {
    fn attr(&self, key: &str) -> Option<&'a str> {
        let pat = format!(" {key}=\"");
        let i = self.body.find(&pat)? + pat.len();
        let rest = &self.body[i..];
        Some(&rest[..rest.find('"')?])
    }

    /// An attribute with XML's entities replaced.
    fn text(&self, key: &str) -> Option<String> {
        Some(
            self.attr(key)?
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        )
    }

    fn num(&self, key: &str) -> Option<u32> {
        self.attr(key)?.parse().ok()
    }
}

fn tags(xml: &str) -> impl Iterator<Item = Tag<'_>> {
    let mut rest = xml;
    std::iter::from_fn(move || {
        loop {
            let lt = rest.find('<')?;
            let gt = lt + rest[lt..].find('>')?;
            let body = &rest[lt + 1..gt];
            rest = &rest[gt + 1..];
            if body.starts_with('?') || body.starts_with('!') {
                continue;
            }
            let closing = body.starts_with('/');
            let self_closing = body.ends_with('/');
            let inner = body.trim_start_matches('/').trim_end_matches('/');
            let name = inner.split_whitespace().next().unwrap_or("");
            return Some(Tag {
                name,
                body: inner,
                closing,
                self_closing,
            });
        }
    })
}

/// The bytes of the file called `name` in `dir` (ignoring case, as Windows does), if there is one.
#[cfg(not(target_arch = "wasm32"))]
pub fn find_beside(dir: &std::path::Path, name: &str) -> Option<Vec<u8>> {
    let exact = dir.join(name);
    if exact.is_file() {
        return std::fs::read(exact).ok();
    }
    let lower = name.to_lowercase();
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        (e.file_name().to_string_lossy().to_lowercase() == lower)
            .then(|| std::fs::read(e.path()).ok())
            .flatten()
    })
}
