//! 3MF files (`.3mf`): read as triangle meshes for Import.
//!
//! A 3MF file is a zip package whose model part (`3D/3dmodel.model`, or the part the package's
//! relationships name) is XML: `<resources>` holds `<object>`s, each a `<mesh>` (vertices and
//! triangles of vertex indices) or `<components>` (other objects, each with a transform), and
//! `<build>` lists the `<item>`s that are printed, each an object with a transform.
//!
//! [`read`] returns one [`GlbMesh`] per mesh a build item reaches, placed by the transforms on
//! the way to it, in millimetres (the model's `unit` applied), named after its object, and in
//! its object's base material colour if it has one. A file without a build takes every object
//! that is not a component of another.

use crate::glb::GlbMesh;
use crate::import::Triangle;
use std::collections::HashMap;
use std::io::Read;

/// The most a model part may unpack to, and the most triangles read.
const MAX_MODEL_BYTES: u64 = 1 << 30;
/// How deep components may nest (a file that names itself would otherwise never end).
const MAX_DEPTH: usize = 16;

/// Whether the bytes are a 3MF package: a zip with a 3D model part.
pub fn is_3mf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        && zip::ZipArchive::new(std::io::Cursor::new(bytes)).is_ok_and(|z| {
            z.file_names()
                .flatten()
                .any(|n| n.to_ascii_lowercase().ends_with(".model"))
        })
}

/// A row-major 3 x 4 affine transform as 3MF writes it: `x' = x m[0] + y m[3] + z m[6] + m[9]`.
type Affine = [f64; 12];

const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

fn apply(m: &Affine, p: [f64; 3]) -> [f64; 3] {
    [
        p[0] * m[0] + p[1] * m[3] + p[2] * m[6] + m[9],
        p[0] * m[1] + p[1] * m[4] + p[2] * m[7] + m[10],
        p[0] * m[2] + p[1] * m[5] + p[2] * m[8] + m[11],
    ]
}

/// `inner` then `outer`.
fn then(inner: &Affine, outer: &Affine) -> Affine {
    let mut out = [0.0; 12];
    for r in 0..4 {
        for c in 0..3 {
            let mut v = 0.0;
            for k in 0..3 {
                v += inner[r * 3 + k] * outer[k * 3 + c];
            }
            if r == 3 {
                v += outer[9 + c];
            }
            out[r * 3 + c] = v;
        }
    }
    out
}

fn transform_of(node: roxmltree::Node) -> Result<Affine, String> {
    let Some(t) = node.attribute("transform") else {
        return Ok(IDENTITY);
    };
    let v: Vec<f64> = t
        .split_ascii_whitespace()
        .map(|x| x.parse::<f64>().map_err(|_| format!("transform {t:?}")))
        .collect::<Result<_, _>>()?;
    v.try_into()
        .map_err(|_| format!("transform {t:?}: twelve numbers expected"))
}

enum Object {
    Mesh {
        name: Option<String>,
        triangles: Vec<Triangle>,
        color: Option<[f32; 4]>,
    },
    Components(Vec<(String, Affine)>),
}

fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, tag: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(tag))
}

/// `#RRGGBB` or `#RRGGBBAA` (sRGB) as linear RGBA, as [`GlbMesh::color`] is.
fn color_of(s: &str) -> Option<[f32; 4]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 && h.len() != 8 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    let lin = |b: u8| crate::glb::srgb_to_linear(b as f32 / 255.0);
    Some([
        lin(byte(0)?),
        lin(byte(2)?),
        lin(byte(4)?),
        if h.len() == 8 {
            byte(6)? as f32 / 255.0
        } else {
            1.0
        },
    ])
}

/// The meshes of a `.3mf` file's build, in mm.
pub fn read(bytes: &[u8]) -> Result<Vec<GlbMesh>, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("not a 3MF file: {e}"))?;
    // The model part: the one the package's relationships name, else the first `.model`.
    let named = (0..zip.len()).find_map(|i| {
        let mut rels = String::new();
        let mut f = zip.by_index(i).ok()?;
        if f.name().ok()?.to_ascii_lowercase() != "_rels/.rels" {
            return None;
        }
        f.by_ref().take(1 << 20).read_to_string(&mut rels).ok()?;
        let doc = roxmltree::Document::parse(&rels).ok()?;
        doc.descendants()
            .filter(|n| n.has_tag_name("Relationship"))
            .filter(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/3dmodel")))
            .find_map(|n| n.attribute("Target"))
            .map(|t| t.trim_start_matches('/').to_string())
    });
    let names: Vec<String> = zip.file_names().flatten().map(|n| n.into_owned()).collect();
    let part = named
        .and_then(|t| names.iter().find(|n| n.eq_ignore_ascii_case(&t)).cloned())
        .or_else(|| {
            names
                .iter()
                .find(|n| n.to_ascii_lowercase().ends_with(".model"))
                .cloned()
        })
        .ok_or("the 3MF file has no 3D model")?;
    let mut xml = String::new();
    zip.by_name(&part)
        .map_err(|e| e.to_string())?
        .take(MAX_MODEL_BYTES)
        .read_to_string(&mut xml)
        .map_err(|e| format!("the 3MF file's model: {e}"))?;
    let doc = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            nodes_limit: u32::MAX,
            ..Default::default()
        },
    )
    .map_err(|e| format!("the 3MF file's model: {e}"))?;
    let model = doc.root_element();
    if !model.has_tag_name("model") {
        return Err("the 3MF file's model has no <model>".into());
    }
    let scale = match model.attribute("unit").unwrap_or("millimeter") {
        "micron" => 0.001,
        "millimeter" => 1.0,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        u => return Err(format!("the 3MF file's unit {u:?} is not one 3MF has")),
    };
    let number = |n: roxmltree::Node, a: &str| -> Result<f64, String> {
        n.attribute(a)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("a <{}> without a number for {a}", n.tag_name().name()))
    };
    // Base materials' colours: (group id, index) -> colour.
    let mut materials: HashMap<(String, usize), [f32; 4]> = HashMap::new();
    let mut objects: HashMap<String, Object> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for res in model.children().filter(|c| c.has_tag_name("resources")) {
        for group in res.children().filter(|c| c.has_tag_name("basematerials")) {
            let Some(id) = group.attribute("id") else {
                continue;
            };
            for (i, base) in group
                .children()
                .filter(|c| c.has_tag_name("base"))
                .enumerate()
            {
                if let Some(c) = base.attribute("displaycolor").and_then(color_of) {
                    materials.insert((id.to_string(), i), c);
                }
            }
        }
        for o in res.children().filter(|c| c.has_tag_name("object")) {
            let id = o
                .attribute("id")
                .ok_or("an <object> without an id")?
                .to_string();
            // Supports and other helpers are not the model.
            if !matches!(
                o.attribute("type").unwrap_or("model"),
                "model" | "solidsupport"
            ) {
                continue;
            }
            let object = if let Some(mesh) = child(o, "mesh") {
                let mut points: Vec<[f64; 3]> = Vec::new();
                for v in child(mesh, "vertices")
                    .into_iter()
                    .flat_map(|v| v.children())
                    .filter(|c| c.has_tag_name("vertex"))
                {
                    points.push([
                        number(v, "x")? * scale,
                        number(v, "y")? * scale,
                        number(v, "z")? * scale,
                    ]);
                }
                let mut triangles: Vec<Triangle> = Vec::new();
                for t in child(mesh, "triangles")
                    .into_iter()
                    .flat_map(|v| v.children())
                    .filter(|c| c.has_tag_name("triangle"))
                {
                    let corner = |a: &str| -> Result<[f64; 3], String> {
                        t.attribute(a)
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .and_then(|i| points.get(i).copied())
                            .ok_or_else(|| format!("a <triangle> whose {a} is not a vertex"))
                    };
                    triangles.push([corner("v1")?, corner("v2")?, corner("v3")?]);
                }
                let color = o.attribute("pid").and_then(|pid| {
                    let i = o.attribute("pindex")?.parse::<usize>().ok()?;
                    materials.get(&(pid.to_string(), i)).copied()
                });
                Object::Mesh {
                    name: o
                        .attribute("name")
                        .filter(|n| !n.trim().is_empty())
                        .map(str::to_string),
                    triangles,
                    color,
                }
            } else if let Some(cs) = child(o, "components") {
                let mut parts = Vec::new();
                for c in cs.children().filter(|c| c.has_tag_name("component")) {
                    let of = c
                        .attribute("objectid")
                        .ok_or("a <component> without an objectid")?;
                    let mut m = transform_of(c)?;
                    for v in &mut m[9..] {
                        *v *= scale;
                    }
                    parts.push((of.to_string(), m));
                }
                Object::Components(parts)
            } else {
                continue;
            };
            order.push(id.clone());
            objects.insert(id, object);
        }
    }
    // What is built: the build's items, else every object no other is made of.
    let mut items: Vec<(String, Affine)> = Vec::new();
    for b in model.children().filter(|c| c.has_tag_name("build")) {
        for i in b.children().filter(|c| c.has_tag_name("item")) {
            let of = i
                .attribute("objectid")
                .ok_or("an <item> without an objectid")?;
            let mut m = transform_of(i)?;
            for v in &mut m[9..] {
                *v *= scale;
            }
            items.push((of.to_string(), m));
        }
    }
    if items.is_empty() {
        let used: std::collections::HashSet<&String> = objects
            .values()
            .flat_map(|o| match o {
                Object::Components(c) => c.iter().map(|(id, _)| id).collect(),
                Object::Mesh { .. } => Vec::new(),
            })
            .collect();
        items = order
            .iter()
            .filter(|id| !used.contains(id))
            .map(|id| (id.clone(), IDENTITY))
            .collect();
    }
    let mut out: Vec<GlbMesh> = Vec::new();
    let mut stack: Vec<(String, Affine, usize)> =
        items.into_iter().rev().map(|(id, m)| (id, m, 0)).collect();
    while let Some((id, m, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            return Err("the 3MF file's components nest too deep".into());
        }
        match objects.get(&id) {
            None => return Err(format!("the 3MF file builds object {id}, which it lacks")),
            Some(Object::Components(parts)) => {
                for (of, inner) in parts.iter().rev() {
                    stack.push((of.clone(), then(inner, &m), depth + 1));
                }
            }
            Some(Object::Mesh {
                name,
                triangles,
                color,
            }) => {
                if triangles.is_empty() {
                    continue;
                }
                out.push(GlbMesh {
                    name: name
                        .clone()
                        .unwrap_or_else(|| format!("Object {}", out.len() + 1)),
                    triangles: triangles
                        .iter()
                        .map(|t| [apply(&m, t[0]), apply(&m, t[1]), apply(&m, t[2])])
                        .collect(),
                    color: *color,
                });
            }
        }
    }
    if out.is_empty() {
        return Err("the 3MF file has no mesh".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A 3MF package with this model part.
    pub(crate) fn package(model: &str) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("[Content_Types].xml", o).unwrap();
        z.write_all(b"<Types/>").unwrap();
        z.start_file("_rels/.rels", o).unwrap();
        z.write_all(
            br#"<Relationships><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#,
        )
        .unwrap();
        z.start_file("3D/3dmodel.model", o).unwrap();
        z.write_all(model.as_bytes()).unwrap();
        z.finish().unwrap().into_inner()
    }

    /// A tetrahedron with legs of 1 along the axes (volume 1/6).
    const TETRA: &str = r#"<mesh><vertices>
        <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/>
        <vertex x="0" y="1" z="0"/><vertex x="0" y="0" z="1"/>
      </vertices><triangles>
        <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/>
        <triangle v1="0" v2="3" v3="2"/><triangle v1="1" v2="2" v3="3"/>
      </triangles></mesh>"#;

    fn volume(t: &[Triangle]) -> f64 {
        t.iter()
            .map(|[a, b, c]| {
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.0
            })
            .sum()
    }

    #[test]
    fn a_mesh_in_its_unit_and_colour() {
        let file = package(&format!(
            r##"<?xml version="1.0"?><model unit="inch" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
            <resources><basematerials id="5"><base name="Red" displaycolor="#FF0000"/></basematerials>
            <object id="1" type="model" name="Wedge" pid="5" pindex="0">{TETRA}</object></resources>
            <build><item objectid="1"/></build></model>"##
        ));
        assert!(is_3mf(&file));
        let m = read(&file).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].name, "Wedge");
        assert_eq!(m[0].color, Some([1.0, 0.0, 0.0, 1.0]));
        assert!((volume(&m[0].triangles) - 25.4f64.powi(3) / 6.0).abs() < 1e-6);
    }

    #[test]
    fn components_and_items_place_their_objects() {
        // Object 2 is object 1 twice, the second 5 along x; the build places it 10 up.
        let file = package(&format!(
            r#"<model unit="millimeter"><resources>
            <object id="1">{TETRA}</object>
            <object id="2"><components>
              <component objectid="1"/>
              <component objectid="1" transform="1 0 0 0 1 0 0 0 1 5 0 0"/>
            </components></object></resources>
            <build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 0 10"/></build></model>"#
        ));
        let m = read(&file).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].triangles[0][0], [0.0, 0.0, 10.0]);
        assert_eq!(m[1].triangles[0][0], [5.0, 0.0, 10.0]);
        assert_eq!(m[1].name, "Object 2");
    }

    #[test]
    fn a_quarter_turn_about_z() {
        // 3MF's rows are the images of x, y and z: x -> y, y -> -x.
        let file = package(&format!(
            r#"<model><resources><object id="1">{TETRA}</object></resources>
            <build><item objectid="1" transform="0 1 0 -1 0 0 0 0 1 0 0 0"/></build></model>"#
        ));
        let m = read(&file).unwrap();
        // The second vertex (1, 0, 0) is the third corner of the first triangle.
        assert_eq!(m[0].triangles[0][2], [0.0, 1.0, 0.0]);
        assert!((volume(&m[0].triangles) - 1.0 / 6.0).abs() < 1e-12);
    }

    #[test]
    fn what_is_not_a_3mf_says_so() {
        assert!(!is_3mf(b"solid x"));
        assert!(read(b"PK\x03\x04nothing").is_err());
        let file = package(r#"<model unit="furlong"><resources/></model>"#);
        assert!(read(&file).unwrap_err().contains("furlong"));
        let file = package(
            r#"<model><resources><object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/></vertices>
            <triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources></model>"#,
        );
        assert!(read(&file).unwrap_err().contains("not a vertex"));
    }
}
