//! `swXmlContents/KeyWords` (SolidWorks 2015 and later): a plain XML index of the feature tree,
//! with every feature's id, name and type and some dimension values in display units
//! (`Boss-Extrude1 {D1=10}`, `Fillet1 {D1=R1}`, `Chamfer1 {D1=1, D2=45°}`).

/// One entry of the index.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyword {
    /// The XML element (`Extrusion`, `Sketch`, `Feature` …).
    pub element: String,
    pub id: u32,
    pub name: String,
    pub kind: String,
    /// Dimensions as written (display units, e.g. `"10"`, `"R1"`, `"45°"`).
    pub dimensions: Vec<(String, String)>,
    /// The ids of the entries it is made of (`DissectableChildren`: a hole wizard's profile
    /// sketch and position sketch).
    pub children: Vec<u32>,
}

/// Parses the index (entries in file order).
pub fn parse_keywords(xml: &str) -> Vec<Keyword> {
    let mut out: Vec<Keyword> = Vec::new();
    let mut rest = xml;
    let mut open: Option<usize> = None;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[..gt];
        rest = &rest[gt + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            if name != "Dimension" {
                open = None;
            }
            continue;
        }
        let self_closing = tag.ends_with('/');
        let tag = tag.trim_end_matches('/');
        let element = tag.split_whitespace().next().unwrap_or("").to_string();
        if element == "Dimension" {
            let name = attr(tag, "Name").unwrap_or_default();
            let end = rest.find('<').unwrap_or(rest.len());
            let value = unescape(rest[..end].trim());
            if let Some(i) = open {
                out[i].dimensions.push((name, value));
            }
            continue;
        }
        let Some(id) = attr(tag, "id").and_then(|s| s.parse().ok()) else {
            continue;
        };
        if element == "Keywords" {
            continue;
        }
        out.push(Keyword {
            element,
            id,
            name: attr(tag, "Name").unwrap_or_default(),
            kind: attr(tag, "Type").unwrap_or_default(),
            dimensions: Vec::new(),
            children: attr(tag, "DissectableChildren")
                .map(|c| c.split(',').filter_map(|x| x.trim().parse().ok()).collect())
                .unwrap_or_default(),
        });
        open = (!self_closing).then_some(out.len() - 1);
    }
    out
}

/// The value of attribute `name` in an XML start tag's text.
pub fn xml_attr(tag: &str, name: &str) -> Option<String> {
    attr(&format!(" {tag}"), name)
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)? + key.len();
    let end = tag[at..].find('"')? + at;
    Some(unescape(&tag[at..end]))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}
