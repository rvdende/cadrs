//! Reads SolidWorks documents (`.sldprt`, `.sldasm`): the container and its streams, each
//! configuration's Parasolid body, and the feature tree.
//!
//! The format is undocumented. What is known of it is from *SLDPRT format research* by blussyya,
//! <https://github.com/blussyya/sldprt-format-research>, licensed under CC BY-SA 4.0, and its
//! reference implementation (solidworks-converters and the lab notebook's scripts, Apache-2.0);
//! see `NOTICE`. No SolidWorks or Parasolid code, binaries or SDKs were used.

/// Maps whose iteration order is the same run to run (the reader's choices among equally
/// good readings must not depend on a random hash seed).
pub(crate) mod det {
    pub type HashMap<K, V> = std::collections::HashMap<
        K,
        V,
        std::hash::BuildHasherDefault<std::collections::hash_map::DefaultHasher>,
    >;
}

pub mod appearance;
pub mod archive;
mod classes;
pub mod config0;
pub mod container;
pub mod design_table;
pub mod equations;
pub mod features;
pub mod keywords;
pub mod mates;
pub mod sketch_scan;

use container::{ContainerKind, Streams};

/// A SolidWorks document, its streams read.
#[derive(Debug, Clone)]
pub struct SwDocument {
    pub streams: Streams,
}

/// A configuration of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Configuration {
    /// N of its `Config-N` streams.
    pub n: u32,
    pub name: String,
    /// Active when the file was saved.
    pub active: bool,
}

/// A configuration's Parasolid partition.
#[derive(Debug, Clone)]
pub struct Partition {
    /// The stream it came from, `Contents/Config-N-Partition`.
    pub stream: String,
    /// The configuration number N.
    pub config: u32,
    /// The partition's transmit data (neutral binary), the stream's first section.
    pub data: Vec<u8>,
}

impl SwDocument {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        Ok(Self {
            streams: Streams::read(bytes)?,
        })
    }

    pub fn container(&self) -> ContainerKind {
        self.streams.kind
    }

    /// The `Config-N-Partition` streams, by N.
    pub fn partition_streams(&self) -> Vec<(u32, &str)> {
        let mut out: Vec<(u32, &str)> = self
            .streams
            .names()
            .filter_map(|name| {
                let leaf = name.rsplit('/').next()?;
                let n = leaf.strip_prefix("Config-")?.strip_suffix("-Partition")?;
                Some((n.parse().ok()?, name))
            })
            .collect();
        out.sort();
        out
    }

    /// The document's configurations: (N, name, active) for each `Config-N`, by N. Names come
    /// from `swXmlContents/Features` (each `swConfiguration`'s `swID` is N, and
    /// `swMostRecentConfiguration` marks the one active at the save), else from KeyWords'
    /// `Configuration` entries; files without either (SolidWorks 2011–2014) name them
    /// `Config-N`, the active one told by [`Self::active_config`].
    pub fn configurations(&self) -> Vec<Configuration> {
        let mut out: Vec<Configuration> = Vec::new();
        if let Some(xml) = self
            .streams
            .get("Features")
            .map(|b| String::from_utf8_lossy(b).into_owned())
        {
            for tag in xml.split("<swConfiguration ").skip(1) {
                let tag = tag.split('>').next().unwrap_or("");
                let attr = |k: &str| keywords::xml_attr(tag, k);
                if let (Some(n), Some(name)) =
                    (attr("swID").and_then(|v| v.parse().ok()), attr("swName"))
                {
                    out.push(Configuration {
                        n,
                        name,
                        active: attr("swMostRecentConfiguration").as_deref() == Some("YES"),
                    });
                }
            }
        }
        if out.is_empty() {
            for k in self
                .keywords()
                .into_iter()
                .filter(|k| k.element == "Configuration")
            {
                out.push(Configuration {
                    n: k.id,
                    name: k.name,
                    active: false,
                });
            }
        }
        // the configuration manager (CMgr) names every configuration, the XML only some
        for (n, name) in self.cmgr_names() {
            if !out.iter().any(|c| c.n == n) {
                out.push(Configuration {
                    n,
                    name,
                    active: false,
                });
            }
        }
        // only configurations with a feature tree or a body (others keep just properties)
        let mut ns: Vec<u32> = self
            .streams
            .names()
            .filter_map(|name| {
                let leaf = name.rsplit('/').next()?;
                let rest = leaf.strip_prefix("Config-")?;
                let (n, kind) = rest.split_once('-')?;
                matches!(kind, "Partition" | "ResolvedFeatures").then(|| n.parse().ok())?
            })
            .collect();
        ns.sort_unstable();
        ns.dedup();
        for n in ns {
            if !out.iter().any(|c| c.n == n) {
                out.push(Configuration {
                    n,
                    name: format!("Config-{n}"),
                    active: false,
                });
            }
        }
        out.retain(|c| ns_has(self, c.n));
        out.sort_by_key(|c| c.n);
        if !out.iter().any(|c| c.active) {
            let a = self.active_config();
            for c in &mut out {
                c.active = Some(c.n) == a;
            }
        }
        out
    }

    /// The configurations the configuration manager stream (`Contents/CMgr`) names: each is a
    /// `moPartConfiguration_c` whose node gives its name and, as its id, N. Found by the tag
    /// pair (configuration, node) that comes before every one.
    fn cmgr_names(&self) -> Vec<(u32, String)> {
        let Some(b) = self.streams.get("CMgr") else {
            return Vec::new();
        };
        let u32_at = |at: usize| {
            b.get(at..at + 4)
                .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        };
        // a Unicode string at `at` (FF FE FF, u8 length): (text, end)
        let wide = |at: usize| -> Option<(String, usize)> {
            if b.get(at..at + 3)? != [0xff, 0xfe, 0xff] {
                return None;
            }
            let n = usize::from(*b.get(at + 3)?);
            let units: Vec<u16> = b
                .get(at + 4..at + 4 + 2 * n)?
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            Some((String::from_utf16_lossy(&units), at + 4 + 2 * n))
        };
        let mut pairs: std::collections::HashMap<[u8; 4], usize> = Default::default();
        let mut at = 4;
        while let Some(i) = container::find(b, &[0xff, 0xfe, 0xff], at) {
            at = i + 1;
            let t = &b[i - 4..i];
            if t[1] & 0x80 != 0 && t[3] & 0x80 != 0 && t[1] != 0xff && t[3] != 0xff {
                *pairs.entry([t[0], t[1], t[2], t[3]]).or_default() += 1;
            }
        }
        let Some((tags, _)) = pairs.into_iter().max_by_key(|(_, n)| *n) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // the first configuration has its classes defined in place
        let first = container::find(b, b"moPartConfiguration_c", 0)
            .and_then(|i| container::find(b, b"moNodeName_c", i))
            .map(|i| i + "moNodeName_c".len());
        let mut starts: Vec<usize> = first.into_iter().collect();
        let mut at = 0;
        while let Some(i) = container::find(b, &tags, at) {
            at = i + 1;
            starts.push(i + 4);
        }
        for s in starts {
            let Some((name, end)) = wide(s) else { continue };
            let (Some(_a), Some(flags), Some(id)) = (u32_at(end), u32_at(end + 4), u32_at(end + 8))
            else {
                continue;
            };
            if id < 1_000_000 && flags & 0x4000_0000 != 0 && !out.iter().any(|(n, _)| *n == id) {
                out.push((id, name));
            }
        }
        out
    }

    /// The configuration active when the file was saved: the one whose `Config-N-ModelHeader` is
    /// closest to `Header2` (a copy of it from about SolidWorks 2020 on), else the lowest N.
    pub fn active_config(&self) -> Option<u32> {
        // the configuration the XML marks as the most recent, when it has a partition
        if let Some(xml) = self
            .streams
            .get("Features")
            .map(|b| String::from_utf8_lossy(b).into_owned())
        {
            for tag in xml.split("<swConfiguration ").skip(1) {
                let tag = tag.split('>').next().unwrap_or("");
                if keywords::xml_attr(tag, "swMostRecentConfiguration").as_deref() == Some("YES")
                    && let Some(n) =
                        keywords::xml_attr(tag, "swID").and_then(|v| v.parse::<u32>().ok())
                    && self.partition_streams().iter().any(|p| p.0 == n)
                {
                    return Some(n);
                }
            }
        }
        let parts = self.partition_streams();
        let header = self.streams.get("Header2");
        let mut best = None;
        if let Some(h) = header {
            let mut score = 0.0;
            for &(n, _) in &parts {
                let Some(m) = self.streams.get(&format!("Config-{n}-ModelHeader")) else {
                    continue;
                };
                let c = closeness(m, h);
                if c > score {
                    score = c;
                    best = Some(n);
                }
            }
        }
        best.or(parts.first().map(|p| p.0))
    }

    /// Configuration `config`'s partition: the first section of its `Config-N-Partition` stream
    /// (the sections after it are rollback deltas).
    pub fn partition(&self, config: u32) -> Result<Partition, String> {
        let (_, name) = self
            .partition_streams()
            .into_iter()
            .find(|p| p.0 == config)
            .ok_or_else(|| format!("no partition for configuration {config}"))?;
        let stream = self.streams.streams.get(name).ok_or("stream missing")?;
        let (data, _) = container::section(stream, 0).map_err(|e| format!("{name}: {e}"))?;
        Ok(Partition {
            stream: name.to_string(),
            config,
            data,
        })
    }

    /// The saved configuration's partition.
    pub fn active_partition(&self) -> Result<Partition, String> {
        let n = self
            .active_config()
            .ok_or("the document holds no body (no Config-N-Partition stream)")?;
        self.partition(n)
    }

    /// Configuration `config`'s feature tree (`Config-N-ResolvedFeatures`), read as far as the
    /// reader knows its classes ([`archive::Archive::error`] says where it stopped).
    pub fn feature_archive(&self, config: u32) -> Option<archive::Archive> {
        let version = self.version().unwrap_or(0);
        let Some(b) = self
            .streams
            .get(&format!("Config-{config}-ResolvedFeatures"))
        else {
            // (before 2011 there's no such stream: the tree is in `Config-N` itself, from its
            // comments folder on, read as a 2011 tree is, with a slot count put first)
            let c = self.streams.get(&format!("Config-{config}"))?;
            let def = b"\xff\xff\x01\x00\x12\x00moCommentsFolder_c";
            let at = c.windows(def.len()).position(|w| w == def)?;
            let mut buf = vec![0xff, 0x7f];
            buf.extend_from_slice(&c[at..]);
            return Some(archive::read_resolved_features_with(&buf, version, None));
        };
        let c0 = self.config_archive(config);
        Some(archive::read_resolved_features_with(
            b,
            version,
            c0.as_ref(),
        ))
    }

    /// Configuration `config`'s own archive (`Config-N`), which its feature tree continues.
    pub fn config_archive(&self, config: u32) -> Option<config0::Config0> {
        let b = self.streams.get(&format!("Config-{config}"))?;
        Some(config0::read_config0(b, self.version().unwrap_or(0)))
    }

    /// Configuration `config`'s feature tree, typed ([`features`]).
    pub fn feature_tree(&self, config: u32) -> Option<features::FeatureTree> {
        let a = self.feature_archive(config)?;
        let sketches = self
            .streams
            .get(&format!("Config-{config}"))
            .map(sketch_scan::config_sketches)
            .unwrap_or_default();
        // KeyWords shows the saved configuration's dimensions, in the document's length unit
        if Some(config) != self.active_config() {
            return Some(features::feature_tree_with(&a, &|_, _, _| None, &sketches));
        }
        let unit = self.length_unit();
        let kw = self.keywords();
        let lookup = |id: u32, name: &str, dim: &str| -> Option<f64> {
            let k = kw
                .iter()
                .find(|k| k.id == id && k.name == name)
                .or_else(|| kw.iter().find(|k| k.name == name))?;
            // `#id`: the id KeyWords gives a feature of this name
            if dim == "#id" {
                return Some(f64::from(k.id));
            }
            // `#D1`: the number as written (a count)
            if let Some(dim) = dim.strip_prefix('#') {
                return k
                    .dimensions
                    .iter()
                    .find(|(n, _)| n == dim)?
                    .1
                    .trim()
                    .parse()
                    .ok();
            }
            // as displayed: `10`, `R1` (a radius), `Ø5`, `45°` (an angle, in degrees). A
            // feature whose one dimension is linked (named by its linked value, as an extrude's
            // depth linked to the sheet thickness, "Thickness") has no `D1`: that one is its D1
            let linked = |n: &str| !(n.starts_with('D') && n[1..].parse::<u32>().is_ok());
            let text = match k.dimensions.iter().find(|(n, _)| n == dim) {
                Some(d) => d.1.trim(),
                None if dim == "D1" && k.dimensions.len() == 1 && linked(&k.dimensions[0].0) => {
                    k.dimensions[0].1.trim()
                }
                None => return None,
            };
            let text = text.trim_start_matches(['R', 'Ø', '⌀']);
            if let Some(deg) = text.strip_suffix('°') {
                return deg.trim().parse::<f64>().ok().map(f64::to_radians);
            }
            let v: f64 = text.parse().ok()?;
            Some(v * unit?)
        };
        let mut t = features::feature_tree_with(&a, &lookup, &sketches);
        // each feature's predecessor that isn't a sketch: its id (an advanced hole's sketches
        // are the KeyWords sketches between it and the hole)
        let before: Vec<u32> = (0..t.features.len())
            .map(|i| {
                t.features[..i]
                    .iter()
                    .rev()
                    .find(|g| {
                        !matches!(g.kind, features::FeatureKind::Sketch(_))
                            && g.class != "moProfileFeature_c"
                            && g.id < t.features[i].id
                    })
                    .map_or(0, |g| g.id)
            })
            .collect();
        for (fi, f) in t.features.iter_mut().enumerate() {
            // children not read: KeyWords' (its sketch)
            if f.children.is_empty()
                && let Some(k) = kw
                    .iter()
                    .find(|k| k.id == f.id && k.name == f.name)
                    .or_else(|| kw.iter().find(|k| k.name == f.name))
            {
                f.children = k.children.clone();
            }
            // a feature whose read stopped before its node's id: KeyWords' id for its name
            if f.id == 0
                && !f.name.is_empty()
                && let Some(k) = kw.iter().find(|k| k.name == f.name)
            {
                f.id = k.id;
            }
            // a variable fillet: its radii by KeyWords (`R2`), the smallest above zero
            if f.class == "VarFillet_c"
                && matches!(f.kind, features::FeatureKind::Unknown)
                && let Some(k) = kw
                    .iter()
                    .find(|k| k.id == f.id && k.name == f.name)
                    .or_else(|| kw.iter().find(|k| k.name == f.name))
            {
                let radii: Vec<features::Dimension> = k
                    .dimensions
                    .iter()
                    .filter_map(|(n, t)| {
                        let v: f64 = t.trim().trim_start_matches('R').parse().ok()?;
                        Some(features::Dimension {
                            name: n.clone(),
                            value: v * unit?,
                        })
                    })
                    .collect();
                let least = radii
                    .iter()
                    .filter(|d| d.value > 0.0)
                    .min_by(|a, b| a.value.total_cmp(&b.value))
                    .cloned();
                f.kind = features::FeatureKind::Fillet(features::Fillet {
                    radius: least.as_ref().map_or(0.0, |d| d.value),
                    dimension: least,
                    edges: Vec::new(),
                    variable: true,
                    radii,
                });
            }
            // a feature whose class wasn't read (its read stopped at its first tag): typed by
            // KeyWords' entry of its name, for the kinds sized by their dimensions alone
            if f.class.is_empty()
                && matches!(f.kind, features::FeatureKind::Unknown)
                && let Some(k) = kw.iter().find(|k| k.name == f.name)
            {
                f.id = k.id;
                let dim = |d: &str| {
                    let t = k.dimensions.iter().find(|(n, _)| n == d)?.1.trim();
                    let t = t.trim_start_matches(['R', 'Ø', '⌀']);
                    if let Some(deg) = t.strip_suffix('°') {
                        return Some(features::Dimension {
                            name: d.to_string(),
                            value: deg.trim().parse::<f64>().ok()?.to_radians(),
                        });
                    }
                    Some(features::Dimension {
                        name: d.to_string(),
                        value: t.parse::<f64>().ok()? * unit?,
                    })
                };
                // by KeyWords' element, else its type (localised: the feature kind's name in
                // the language SolidWorks ran in), else the name it was given by default
                let words = format!("{} {}", k.kind, f.name).to_lowercase();
                let has = |ws: &[&str]| ws.iter().any(|w| words.contains(w));
                let kind = match k.element.as_str() {
                    "Extrusion" | "Cut" => {
                        // cut or boss: by the type or the default name
                        let cut = has(&[
                            "cut",
                            "enlèv",
                            "切除",
                            "corte",
                            "schnitt",
                            "taglio",
                            "вырез",
                            "rez",
                        ]);
                        let boss = has(&[
                            "boss",
                            "凸台",
                            "saliente",
                            "aufsatz",
                            "bossage",
                            "base",
                            "выдав",
                        ]);
                        let cut = cut || k.element == "Cut";
                        let boss = boss && k.element != "Cut";
                        // its end condition, where found in its bytes (and it starts at its
                        // sketch's plane)
                        let end = a
                            .skipped
                            .iter()
                            .find(|s| s.name == f.name)
                            .and_then(|s| s.extrude_end.as_ref())
                            .filter(|e| e.from_type.unwrap_or(0) == 0);
                        (cut != boss).then(|| {
                            let u16_at =
                                |x: &[u8], at: usize| u16::from_le_bytes([x[at], x[at + 1]]);
                            match end {
                                Some(e) => features::FeatureKind::Extrude(features::Extrude {
                                    cut,
                                    sketch: None,
                                    end: u16_at(&e.x0, 16),
                                    end2: u16_at(&e.x0, 20),
                                    reversed: e.x0[10] != 0,
                                    from_face: None,
                                    both_directions: e.x0[2] == 0,
                                    depth: e.depth.clone().or_else(|| dim("D1")),
                                    depth2: e
                                        .depth2
                                        .clone()
                                        .or_else(|| (e.x0[2] == 0).then(|| dim("D2")).flatten()),
                                    end_raw: e.x0.clone(),
                                    end_unknown: false,
                                    contours: Vec::new(),
                                    scope: Vec::new(),
                                }),
                                None => features::FeatureKind::Extrude(features::Extrude {
                                    cut,
                                    sketch: None,
                                    end: 0,
                                    end2: 0,
                                    reversed: false,
                                    from_face: None,
                                    both_directions: false,
                                    depth: dim("D1"),
                                    depth2: None,
                                    end_raw: Vec::new(),
                                    end_unknown: true,
                                    contours: Vec::new(),
                                    scope: Vec::new(),
                                }),
                            }
                        })
                    }
                    "HoleWizard" => hole_from_keywords(&kw, k.id, &f.name, unit)
                        .map(features::FeatureKind::Hole),
                    // a sweep: its path from its stretch (the curve reference's sketch)
                    _ if has(&[
                        "sweep",
                        "balayage",
                        "扫描",
                        "barrido",
                        "austragung",
                        "スイープ",
                    ]) =>
                    {
                        let path = a
                            .skipped
                            .iter()
                            .find(|s| s.name == f.name)
                            .and_then(|s| s.curve_obj.as_ref())
                            .and_then(|v| a.get(v.index()?))
                            .and_then(|g| a.get(g.get("profile")?.index()?))
                            .and_then(|p| p.u("feature"))
                            .map(|x| x as u32);
                        Some(features::FeatureKind::Sweep(features::Sweep {
                            cut: has(&["cut", "enlèv", "切除", "corte", "schnitt", "カット"]),
                            path,
                            profile: None,
                            profile_edge: None,
                            circle_diameter: dim("D1"),
                        }))
                    }
                    _ if has(&["import", "输入", "импорт"]) => {
                        Some(features::FeatureKind::ImportedBody)
                    }
                    _ if has(&[
                        "fillet",
                        "congé",
                        "圆角",
                        "verrundung",
                        "redondeo",
                        "raccordo",
                        "скругление",
                    ]) =>
                    {
                        let d = dim("D1");
                        Some(features::FeatureKind::Fillet(features::Fillet {
                            radius: d.as_ref().map_or(0.0, |d| d.value),
                            dimension: d,
                            edges: Vec::new(),
                            variable: false,
                            radii: Vec::new(),
                        }))
                    }
                    _ if has(&["chamfer", "chanfrein", "倒角", "fase", "smusso", "фаска"]) => {
                        Some(features::FeatureKind::Chamfer(features::Chamfer {
                            distance: dim("D1"),
                            second: dim("D2"),
                            edges: Vec::new(),
                        }))
                    }
                    _ if has(&[
                        "lpattern",
                        "répétition linéaire",
                        "répét. linéaire",
                        "线性阵列",
                        "lineares muster",
                        "matriz lineal",
                    ]) =>
                    {
                        // count D1 and spacing D3 (direction 2: D2, D4); its features aren't read
                        let mut counts = Vec::new();
                        let mut spacings = Vec::new();
                        let mut dimensions = Vec::new();
                        for (c, sp) in [("D1", "D3"), ("D2", "D4")] {
                            let n = k
                                .dimensions
                                .iter()
                                .find(|(n, _)| n == c)
                                .and_then(|(_, v)| v.trim().parse::<f64>().ok());
                            if let (Some(n), Some(d)) = (n, dim(sp)) {
                                counts.push(n.round() as u32);
                                spacings.push(d.value);
                                dimensions.push(d);
                            }
                        }
                        Some(features::FeatureKind::LinearPattern(
                            features::LinearPattern {
                                features: Vec::new(),
                                faces: Vec::new(),
                                bodies: Vec::new(),
                                directions: Vec::new(),
                                counts,
                                spacings,
                                dimensions,
                                features_guessed: false,
                            },
                        ))
                    }
                    _ if has(&["mirror", "symétrie", "镜向", "spiegeln", "simetría"]) => {
                        Some(features::FeatureKind::Mirror(features::Mirror {
                            features: Vec::new(),
                            faces: Vec::new(),
                            bodies: Vec::new(),
                            plane: None,
                            features_guessed: false,
                        }))
                    }
                    _ if has(&[
                        "move face",
                        "déplacer la face",
                        "移动面",
                        "fläche verschieben",
                        "mover cara",
                        "sposta faccia",
                    ]) =>
                    {
                        let d = dim("D1");
                        let angle = k
                            .dimensions
                            .iter()
                            .any(|(n, v)| n == "D1" && v.trim().ends_with('°'));
                        Some(features::FeatureKind::MoveFace(features::MoveFace {
                            faces: Vec::new(),
                            distance: if angle { None } else { d.clone() },
                            angle: if angle { d } else { None },
                        }))
                    }
                    _ if has(&[
                        "draft",
                        "dépouille",
                        "拔模",
                        "formschräge",
                        "ángulo de salida",
                        "уклон",
                    ]) =>
                    {
                        Some(features::FeatureKind::Draft(features::Draft {
                            angle: dim("D1"),
                            faces: Vec::new(),
                            neutral: None,
                        }))
                    }
                    _ => None,
                };
                // named by KeyWords' element and type, the class not read
                f.class = format!("({} {}: class not read)", k.element, k.kind);
                if let Some(kind) = kind {
                    f.kind = kind;
                }
            }
            // a chamfer's, fillet's or blind extrude's size its own objects didn't give: KeyWords'
            // (or where the feature was stepped over: what was read of it is a guess)
            let stepped = a.skipped.iter().any(|k| k.name == f.name);
            match &mut f.kind {
                features::FeatureKind::Extrude(x)
                    if (x.depth.is_none()
                        || (stepped && lookup(f.id, &f.name, "D1").is_some()))
                        && matches!(x.end, 0 | 6) =>
                {
                    x.depth = lookup(f.id, &f.name, "D1").map(|value| features::Dimension {
                        name: "D1".into(),
                        value,
                    });
                    // a second direction's depth, when it goes both ways
                    if x.depth2.is_none() && x.both_directions {
                        x.depth2 = lookup(f.id, &f.name, "D2").map(|value| features::Dimension {
                            name: "D2".into(),
                            value,
                        });
                    }
                }
                features::FeatureKind::Chamfer(c) if c.distance.is_none() => {
                    c.distance = lookup(f.id, &f.name, "D1").map(|value| features::Dimension {
                        name: "D1".into(),
                        value,
                    });
                    if c.second.is_none() {
                        c.second = lookup(f.id, &f.name, "D2").map(|value| features::Dimension {
                            name: "D2".into(),
                            value,
                        });
                    }
                }
                // (a radius not read, or read from the wrong bytes: none a part could have)
                features::FeatureKind::Fillet(x)
                    if x.dimension.is_none()
                        && !(1e-7..10.0).contains(&x.radius)
                        && !x.variable =>
                {
                    if let Some(value) = lookup(f.id, &f.name, "D1") {
                        x.radius = value;
                        x.dimension = Some(features::Dimension {
                            name: "D1".into(),
                            value,
                        });
                    }
                }
                _ => {}
            }
            if f.class == "moHoleWzd_c"
                && matches!(f.kind, features::FeatureKind::Unknown)
                && let Some(h) = hole_from_keywords(&kw, f.id, &f.name, unit)
            {
                f.kind = features::FeatureKind::Hole(h);
            }
            // an advanced hole: KeyWords names no children; its profile and position sketches
            // are the ones written inside it (made with it: ids below its own)
            let advanced = f.class == "moAdvHoleWzd_c"
                || kw
                    .iter()
                    .any(|k| k.name == f.name && k.kind == "AdvancedHole");
            if advanced && matches!(f.kind, features::FeatureKind::Unknown) {
                // (one with no inner sketches, as KeyWords' placeholder: KeyWords' sketches with
                // ids between its predecessor's and its own)
                let mut children: Vec<u32> = a
                    .skipped
                    .iter()
                    .filter(|k| k.name == f.name)
                    .flat_map(|k| &k.inner)
                    .filter_map(|i| {
                        kw.iter()
                            .find(|x| x.name == i.name && x.element == "Sketch")
                    })
                    .filter(|x| x.id < f.id)
                    .map(|x| x.id)
                    .collect();
                if children.is_empty() {
                    children = kw
                        .iter()
                        .filter(|x| x.element == "Sketch" && x.id > before[fi] && x.id < f.id)
                        .map(|x| x.id)
                        .collect();
                }
                // (its elements, a stack, aren't decoded: kind Other, its sizes the profile
                // sketch's, no head guessed from them)
                if let Some(mut h) = hole_from_children(&kw, &children, unit) {
                    h.kind = features::HoleKind::Other;
                    h.head_diameter = None;
                    h.head_depth = None;
                    h.head_angle = None;
                    f.kind = features::FeatureKind::Hole(h);
                }
            }
        }
        // a split line whose sketch wasn't read: the sketch right before it
        for i in 1..t.features.len() {
            let before = (matches!(t.features[i - 1].kind, features::FeatureKind::Sketch(_)))
                .then_some(t.features[i - 1].id);
            if let features::FeatureKind::SplitLine(x) = &mut t.features[i].kind
                && x.sketch.is_none()
            {
                x.sketch = before;
            }
        }
        // Insert Bends: a Process-Bends' bends are KeyWords' FlatBend entries (by id, after its
        // own and before the next Process-Bends'); its flat sketch, and a Flatten-Bends' sharp
        // sketch, the feature right after it when that's a sketch
        let mut flat_bends: Vec<&keywords::Keyword> =
            kw.iter().filter(|k| k.kind == "FlatBend").collect();
        flat_bends.sort_by_key(|k| k.id);
        let mut processes: Vec<u32> = t
            .features
            .iter()
            .filter(|f| matches!(f.kind, features::FeatureKind::ProcessBends(_)))
            .map(|f| f.id)
            .collect();
        processes.sort_unstable();
        for i in 0..t.features.len() {
            let next_sketch = t
                .features
                .get(i + 1)
                .filter(|g| {
                    matches!(g.kind, features::FeatureKind::Sketch(_))
                        || g.class == "moProfileFeature_c"
                        || kw.iter().any(|k| k.name == g.name && k.element == "Sketch")
                })
                .map(|g| g.id);
            let id = t.features[i].id;
            match &mut t.features[i].kind {
                features::FeatureKind::FlattenBends(x) => x.sketch = next_sketch,
                features::FeatureKind::ProcessBends(x) => {
                    x.sketch = next_sketch;
                    let until = processes.iter().copied().find(|&p| p > id);
                    x.bends = flat_bends
                        .iter()
                        .filter(|k| k.id > id && until.is_none_or(|u| k.id < u))
                        .map(|k| features::Bend {
                            id: k.id,
                            name: k.name.clone(),
                            angle: lookup(k.id, &k.name, "D4").map(|value| features::Dimension {
                                name: "D4".into(),
                                value,
                            }),
                            direction: None,
                        })
                        .collect();
                }
                _ => {}
            }
        }
        // sketches the read missed: a slot read as another class whose bytes are a sketch's
        // (KeyWords names it a sketch), and sketches swallowed by a stretch stepped over (their
        // start inside it), added after the feature whose stretch held them
        let is_sketch = |name: &str| kw.iter().any(|k| k.name == name && k.element == "Sketch");
        for f in &mut t.features {
            if f.skipped.is_some()
                && !matches!(f.kind, features::FeatureKind::Sketch(_))
                && is_sketch(&f.name)
                && let Some(own) = a
                    .skipped
                    .iter()
                    .find(|k| k.name == f.name)
                    .and_then(|k| k.own_scan.as_ref())
            {
                // its geometry from its bytes, or the configuration's archive (a sketch
                // an equation refers to), with the placement found in its bytes
                let sc = if own.points.len() > 1 {
                    Some(own.clone())
                } else {
                    sketches.iter().find(|(n, _)| *n == f.name).map(|(_, g)| {
                        sketch_scan::ScannedSketch {
                            points: g.points.clone(),
                            segments: g.segments.clone(),
                            segment_ids: g.segment_ids.clone(),
                            ..own.clone()
                        }
                    })
                };
                if let Some(sc) = sc {
                    f.kind = features::FeatureKind::Sketch(features::scanned_sketch(&sc));
                    f.class = "moProfileFeature_c".into();
                }
            }
        }
        let mut inserts: Vec<(usize, features::Feature)> = Vec::new();
        // (an extrude's or revolve's own profile, written first inside it when the feature
        // names no sketch: before it, and its sketch)
        let mut profiles: Vec<(usize, u32)> = Vec::new();
        for k in &a.skipped {
            let Some(at) = t
                .features
                .iter()
                .position(|f| f.name == k.name && !k.name.is_empty())
            else {
                continue;
            };
            let unlinked = t.features[at].children.is_empty()
                && match &t.features[at].kind {
                    features::FeatureKind::Extrude(x) => x.sketch.is_none(),
                    features::FeatureKind::Revolve(x) => x.sketch.is_none(),
                    _ => false,
                };
            for (j, inner) in k.inner.iter().enumerate() {
                if inner.sketch.points.len() <= 1
                    || !is_sketch(&inner.name)
                    || t.features.iter().any(|f| f.name == inner.name)
                    || inserts.iter().any(|(_, f)| f.name == inner.name)
                {
                    continue;
                }
                let Some(kk) = kw.iter().find(|x| x.name == inner.name) else {
                    continue;
                };
                let profile = unlinked && j == 0;
                if profile {
                    profiles.push((at, kk.id));
                }
                inserts.push((
                    if profile { at } else { at + 1 },
                    features::Feature {
                        id: kk.id,
                        name: inner.name.clone(),
                        class: "moProfileFeature_c".into(),
                        flags: 0,
                        children: Vec::new(),
                        kind: features::FeatureKind::Sketch(features::scanned_sketch(
                            &inner.sketch,
                        )),
                        skipped: Some("written inside a stretch stepped over".into()),
                        suppressed: false,
                        mark: None,
                    },
                ));
            }
        }
        for &(at, sketch) in &profiles {
            match &mut t.features[at].kind {
                features::FeatureKind::Extrude(x) => x.sketch = Some(sketch),
                features::FeatureKind::Revolve(x) => x.sketch = Some(sketch),
                _ => {}
            }
        }
        // (stable: inserts at the same place keep their order)
        inserts.sort_by_key(|(at, _)| *at);
        for (at, f) in inserts.into_iter().rev() {
            t.features.insert(at.min(t.features.len()), f);
        }
        // a shared sketch's further use (`Sketch2<3>`), not read or not in the tree: the tree's
        // copy of the sketch it uses, before the feature that refers to it
        let base_of = |name: &str| -> Option<String> {
            let open = name.rfind('<')?;
            let digits = name[open + 1..].strip_suffix('>')?;
            (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
                .then(|| name[..open].to_string())
        };
        let copy_of = |t: &features::FeatureTree, name: &str| -> Option<features::Sketch> {
            let base = base_of(name)?;
            t.features.iter().find_map(|f| match &f.kind {
                features::FeatureKind::Sketch(s) if f.name == base => Some(s.clone()),
                _ => None,
            })
        };
        for i in 0..t.features.len() {
            let f = &t.features[i];
            if matches!(f.kind, features::FeatureKind::Unknown)
                && is_sketch(&f.name)
                && let Some(s) = copy_of(&t, &f.name)
            {
                t.features[i].kind = features::FeatureKind::Sketch(s);
            }
        }
        let mut i = 0;
        while i < t.features.len() {
            let missing: Vec<u32> = t.features[i]
                .children
                .iter()
                .copied()
                .filter(|c| !t.features.iter().any(|f| f.id == *c))
                .collect();
            let mut added = 0;
            for c in missing {
                let Some(k) = kw.iter().find(|k| k.id == c && k.element == "Sketch") else {
                    continue;
                };
                let Some(s) = copy_of(&t, &k.name) else {
                    continue;
                };
                t.features.insert(
                    i,
                    features::Feature {
                        id: c,
                        name: k.name.clone(),
                        class: "moProfileFeature_c".into(),
                        flags: 0,
                        children: Vec::new(),
                        kind: features::FeatureKind::Sketch(s),
                        skipped: Some("a shared sketch's use, not read: its sketch's copy".into()),
                        suppressed: false,
                        mark: None,
                    },
                );
                added += 1;
            }
            i += added + 1;
        }
        // a feature whose children don't name a sketch of the tree (its references resolved to
        // the wrong objects): KeyWords' children
        let sketch_ids: Vec<u32> = t
            .features
            .iter()
            .filter(|f| matches!(f.kind, features::FeatureKind::Sketch(_)))
            .map(|f| f.id)
            .collect();
        for f in &mut t.features {
            let extrudes = matches!(
                f.kind,
                features::FeatureKind::Extrude(_) | features::FeatureKind::Revolve(_)
            );
            if extrudes
                && !f.children.is_empty()
                && !f.children.iter().any(|c| sketch_ids.contains(c))
                && let Some(k) = kw.iter().find(|k| k.id == f.id && k.name == f.name)
                && k.children.iter().any(|c| sketch_ids.contains(c))
            {
                f.children = k.children.clone();
            }
        }
        // patterns and mirrors typed from KeyWords alone (their class not read): their plane
        // and, by the count of their list, the features before them that change the body
        for i in 0..t.features.len() {
            let f = &t.features[i];
            let empty = match &f.kind {
                features::FeatureKind::Mirror(m) => m.features.is_empty(),
                features::FeatureKind::LinearPattern(p) => p.features.is_empty(),
                _ => false,
            };
            if !empty || f.skipped.is_none() {
                continue;
            }
            let Some(k) = a.skipped.iter().find(|k| k.name == f.name) else {
                continue;
            };
            let mark = f.mark;
            let guess: Vec<u32> = match k.pattern_count.filter(|&n| n > 0) {
                Some(n) => {
                    let before: Vec<u32> = t.features[..i]
                        .iter()
                        .rev()
                        .filter(|p| p.mark.is_some() && features::changes_body(p))
                        .filter(|p| mark.is_none_or(|m| p.mark.is_some_and(|pm| pm < m)))
                        .take(n)
                        .map(|p| p.id)
                        .collect();
                    before.into_iter().rev().collect()
                }
                None => Vec::new(),
            };
            let plane = k.plane_ref;
            match &mut t.features[i].kind {
                features::FeatureKind::Mirror(m) => {
                    m.features_guessed = !guess.is_empty();
                    m.features = guess;
                    if m.plane.is_none() {
                        m.plane = plane.map(|(id, stamp)| {
                            features::PlaneReference::Plane(features::FeatureRef { id, stamp })
                        });
                    }
                }
                features::FeatureKind::LinearPattern(p) => {
                    p.features_guessed = !guess.is_empty();
                    p.features = guess;
                }
                _ => {}
            }
        }
        // a plane of a fixed frame (made from nothing: the default planes) that a stream
        // writes after the features using it: moved before the first sketch on it
        let mut i = 0;
        while i < t.features.len() {
            let fixed = matches!(&t.features[i].kind,
                features::FeatureKind::Plane(p) if p.reference.is_none() && p.offset.is_none());
            let id = t.features[i].id;
            let first_use = t.features[..i].iter().position(|g| {
                matches!(&g.kind, features::FeatureKind::Sketch(s)
                    if matches!(s.plane, features::SketchPlane::Plane(r) if r.id == id))
            });
            match first_use {
                Some(u) if fixed && id != 0 => {
                    let p = t.features.remove(i);
                    t.features.insert(u, p);
                    i += 1;
                }
                _ => i += 1,
            }
        }
        Some(t)
    }

    /// The length the document displays lengths in (KeyWords and equations write them in it),
    /// in metres: `SW_UnitsLinear` of `docProps/ISolidWorksInformation.xml` (0 mm, 1 cm, 2 m,
    /// 3 inch, 4 foot, 7 nm, 8 µm, 9 mil).
    pub fn length_unit(&self) -> Option<f64> {
        let code = self.length_unit_xml().or_else(|| self.length_unit_config());
        Some(match code? {
            0 => 0.001,
            1 => 0.01,
            2 => 1.0,
            3 => 0.0254,
            4 => 0.3048,
            7 => 1e-9,
            8 => 1e-6,
            9 => 0.0000254,
            _ => return None,
        })
    }

    /// The length unit's code in the document properties (`SW_UnitsLinear`).
    pub fn length_unit_xml(&self) -> Option<u32> {
        let x = self.streams.get("ISolidWorksInformation.xml")?;
        let x = String::from_utf8_lossy(x);
        let at = x.find("\"SW_UnitsLinear\"")?;
        let rest = &x[at..];
        let v = rest.find("<vt:i4>").map(|i| &rest[i + 7..])?;
        v[..v.find('<')?].trim().parse().ok()
    }

    /// The length unit's code in the configuration's units table: the u16 after the 62-byte
    /// base of the first `moLengthUserUnits_c` of `Config-N` (modern documents; cadmpeg,
    /// sldprt.md §8).
    pub fn length_unit_config(&self) -> Option<u32> {
        if self.streams.get("Contents/Config-0").is_none() && self.streams.get("Config-0").is_none()
        {
            return None;
        }
        let n = self.active_config().unwrap_or(0);
        let b = self
            .streams
            .get(&format!("Config-{n}"))
            .or_else(|| self.streams.get("Config-0"))?;
        let name = b"moLengthUserUnits_c";
        let at = b.windows(name.len()).position(|w| w == name)? + name.len();
        // the base: u32 places, u32, f64, u32, u32, f64, u32 8, u32, u32, u32, f64, 6 bytes
        if b.get(at + 32..at + 36) != Some(&[8, 0, 0, 0]) {
            return None;
        }
        let u = u16::from_le_bytes(b.get(at + 62..at + 64)?.try_into().ok()?);
        (u <= 10).then_some(u32::from(u))
    }

    /// The saved configuration's feature tree.
    pub fn active_feature_tree(&self) -> Option<features::FeatureTree> {
        self.feature_tree(self.active_config().unwrap_or(0))
    }

    /// The part's appearance in configuration `config` (colour, material, lighting;
    /// [`appearance`]).
    pub fn appearance(&self, config: u32) -> Option<appearance::Appearance> {
        appearance::read_appearance(self.streams.get(&format!("Config-{config}"))?)
    }

    /// The bodies of imported bodies and surfaces of configuration `config`
    /// (`Config-N-FeatureBodies/LocalBodies`), each by the name of the feature it belongs to
    /// (`Importée112`) when written: Parasolid sections, in file order; then a derived part's
    /// base body (`Config-N-StockBodies`, unnamed).
    pub fn local_bodies(&self, config: u32) -> Vec<(Option<String>, Vec<u8>)> {
        let name = format!("Config-{config}-FeatureBodies/LocalBodies");
        let mut out: Vec<(Option<String>, Vec<u8>)> = self
            .streams
            .streams
            .iter()
            .find(|(k, _)| k.ends_with(&name))
            .map(|(_, v)| container::named_sections(v))
            .unwrap_or_default();
        // a derived part's base body (`moSavedExtBody_c`, "Stock-<part>"): `Config-N-StockBodies`
        let stock = format!("Config-{config}-StockBodies");
        if let Some((_, v)) = self
            .streams
            .streams
            .iter()
            .find(|(k, _)| k.ends_with(&stock))
        {
            out.extend(container::named_sections(v));
        }
        out
    }

    /// The LocalBodies sections of the imported body or surface feature named `feature`:
    /// those written under its name, or its name and `_<n>` (one per body it holds). The
    /// stream's order isn't the tree's (names sorted as text, or by recency), so a feature's
    /// bodies are found by name, not by counting.
    pub fn local_bodies_of(&self, config: u32, feature: &str) -> Vec<Vec<u8>> {
        self.local_bodies(config)
            .into_iter()
            .filter(|(n, _)| {
                n.as_deref().is_some_and(|n| {
                    n == feature
                        || n.strip_prefix(feature)
                            .and_then(|r| r.strip_prefix('_'))
                            .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
                })
            })
            .map(|(_, b)| b)
            .collect()
    }

    /// The equation manager of configuration `config` (its `Config-N` stream; [`equations`]),
    /// when it has equations.
    pub fn equations(&self, config: u32) -> Option<equations::Equations> {
        equations::read_equations(self.streams.get(&format!("Config-{config}"))?)
    }

    /// The KeyWords index ([`keywords`]); modern files only.
    pub fn keywords(&self) -> Vec<keywords::Keyword> {
        self.keywords_xml()
            .map(|x| keywords::parse_keywords(&x))
            .unwrap_or_default()
    }

    /// The SolidWorks version that last saved the document (the `_MO_VERSION_<n>` stream name:
    /// 4700 for 2011, then 1000 a year, 15000 for 2022).
    pub fn version(&self) -> Option<u32> {
        self.streams
            .names()
            .filter_map(|n| {
                let at = n.find("_MO_VERSION_")? + "_MO_VERSION_".len();
                n[at..].split('/').next()?.parse().ok()
            })
            .max()
            // (2012 and later only: the 2011 layouts are read as version 0)
            .or_else(|| self.history_version().filter(|&v| v >= 5000))
    }

    /// The newest version in the `History` stream's `moVersionHistory_c` (files without a
    /// `_MO_VERSION_` stream, 2011-2017 ones saved in the OLE2 container): each entry's version
    /// is the u32 after an `ff fe ff 00` marker (3800 and 4700 for 2011, 6000 for 2013, 7000
    /// for 2014, 10000 for 2017).
    fn history_version(&self) -> Option<u32> {
        let (_, b) = self
            .streams
            .streams
            .iter()
            .find(|(k, _)| k.rsplit('/').next() == Some("History"))?;
        let end = b
            .windows(19)
            .position(|w| w == b"moDateCodeHistory_c")
            .unwrap_or(b.len());
        let b = &b[..end];
        (0..b.len().saturating_sub(8))
            .filter(|&i| b[i..i + 4] == [0xff, 0xfe, 0xff, 0x00])
            .map(|i| u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]))
            .filter(|v| (1000..100_000).contains(v))
            .max()
    }

    /// An assembly's mates in configuration `config` (`Config-N-MatesList`); empty when it has
    /// none.
    pub fn mates(&self, config: u32) -> Vec<mates::Mate> {
        let name = format!("Config-{config}-MatesList");
        self.streams
            .streams
            .iter()
            .find(|(k, _)| k.rsplit('/').next() == Some(name.as_str()))
            .map(|(_, b)| mates::read_mates(b))
            .unwrap_or_default()
    }

    /// `swXmlContents/KeyWords`, a plain XML index of the feature tree (modern files only).
    pub fn keywords_xml(&self) -> Option<String> {
        self.streams
            .get("KeyWords")
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }

    /// The design table, when the part has one (an embedded Excel workbook; see
    /// [`design_table`]).
    pub fn design_table(&self) -> Option<design_table::DesignTable> {
        design_table::read_design_table(self.streams.get("OleItems")?)
    }

    /// Each configuration's name, by its N (`Config-N`): those [`Self::configurations`] names
    /// (from the XML, KeyWords or the configuration manager). Configurations with streams but
    /// no name anywhere (left from deleted ones) are left out.
    pub fn configuration_names(&self) -> Vec<(u32, String)> {
        self.configurations()
            .into_iter()
            .filter(|c| c.name != format!("Config-{}", c.n))
            .map(|c| (c.n, c.name))
            .collect()
    }
}

/// Whether configuration `n` has a feature tree or a body.
fn ns_has(doc: &SwDocument, n: u32) -> bool {
    doc.streams
        .get(&format!("Config-{n}-ResolvedFeatures"))
        .is_some()
        || doc.streams.get(&format!("Config-{n}-Partition")).is_some()
}

/// Bytes shared at both ends, as a share of the longer one.
fn closeness(a: &[u8], b: &[u8]) -> f64 {
    let n = a.len().min(b.len());
    let p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let q = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(n - p)
        .take_while(|(x, y)| x == y)
        .count();
    (p + q) as f64 / a.len().max(b.len()).max(1) as f64
}

/// A hole wizard's hole from KeyWords: its entry (`HoleWizard`, by id or name) names its profile
/// sketch among its children, whose dimensions size it.
fn hole_from_keywords(
    kw: &[keywords::Keyword],
    id: u32,
    name: &str,
    unit: Option<f64>,
) -> Option<features::Hole> {
    let h = kw
        .iter()
        .find(|k| k.element == "HoleWizard" && k.id == id)
        .or_else(|| {
            kw.iter()
                .find(|k| k.element == "HoleWizard" && k.name == name)
        })?;
    hole_from_children(kw, &h.children, unit)
}

/// A hole from its children's KeyWords: the profile sketch's dimensions (diameters, lengths,
/// angles) tell its kind and sizes.
fn hole_from_children(
    kw: &[keywords::Keyword],
    children: &[u32],
    unit: Option<f64>,
) -> Option<features::Hole> {
    use features::{Dimension, HoleKind};
    // the profile: the child with diameters among its dimensions (else any with dimensions)
    let child = |diameters: bool| {
        children.iter().find_map(|c| {
            let k = kw.iter().find(|k| {
                k.id == *c
                    && !k.dimensions.is_empty()
                    && (!diameters || k.dimensions.iter().any(|(_, v)| v.contains("MOD-DIAM")))
            })?;
            Some((k.id, &k.dimensions))
        })
    };
    let (profile, dims) = child(true).or_else(|| child(false))?;
    // by display: `<MOD-DIAM>` a diameter, `°` an angle, else a length
    let (mut diameters, mut lengths, mut angles) = (Vec::new(), Vec::new(), Vec::new());
    let mut all = Vec::new();
    for (n, text) in dims {
        let t = text.trim();
        let (t, diameter) = match t.strip_prefix("<MOD-DIAM>") {
            Some(r) => (r, true),
            None => (t, false),
        };
        let t = t.trim_start_matches(['Ø', '⌀']);
        let d = if let Some(deg) = t.strip_suffix('°') {
            let d = Dimension {
                name: n.clone(),
                value: deg.trim().parse::<f64>().ok()?.to_radians(),
            };
            angles.push(d.clone());
            d
        } else {
            let d = Dimension {
                name: n.clone(),
                value: t.parse::<f64>().ok()? * unit?,
            };
            if diameter {
                diameters.push(d.clone());
            } else {
                lengths.push(d.clone());
            }
            d
        };
        all.push(d);
    }
    let by = |v: &mut Vec<Dimension>| v.sort_by(|a, b| a.value.total_cmp(&b.value));
    by(&mut diameters);
    by(&mut lengths);
    let (nd, nl, na) = (diameters.len(), lengths.len(), angles.len());
    let kind = match (nd, nl, na) {
        (1, 1, 0 | 1) => HoleKind::Simple,
        (2, 2, 0) => HoleKind::Counterbore,
        (2, 1 | 0, 1) => HoleKind::Countersink,
        (2, 2, 1) => HoleKind::Tapped,
        _ => HoleKind::Other,
    };
    let mut hole = features::Hole {
        kind,
        diameter: diameters.first().cloned(),
        depth: lengths.last().cloned(),
        head_diameter: None,
        head_depth: None,
        head_angle: None,
        profile_sketch: Some(profile),
        dimensions: all,
    };
    match kind {
        HoleKind::Counterbore => {
            hole.head_diameter = diameters.last().cloned();
            hole.head_depth = lengths.first().cloned();
        }
        HoleKind::Countersink => {
            hole.head_diameter = diameters.last().cloned();
            hole.head_angle = angles.first().cloned();
        }
        _ => {}
    }
    Some(hole)
}
