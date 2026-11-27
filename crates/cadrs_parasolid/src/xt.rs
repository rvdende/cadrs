//! The transmit reader: text (`.x_t`) and neutral binary (`.x_b`, and the partitions SolidWorks
//! embeds), with the schema-edit scripts against base schema 13006, every node up to the
//! terminator. An unknown schema stops the read with an error; nothing is skipped or guessed.
//!
//! Layouts are the public *Parasolid XT Format Reference*'s (2006), as corrected by SLDPRT
//! format research on its corpus (see `NOTICE`).

use std::collections::HashMap;
use std::sync::Arc;

/// A field value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Char(char),
    Bool(bool),
    /// A node index (0 = null).
    Ptr(usize),
    /// `v`, `h` (3), `i` (2) and `b` (6) reals.
    Reals(Vec<f64>),
    Str(String),
    List(Vec<Value>),
}

impl Value {
    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }
    pub fn real(&self) -> Option<f64> {
        match self {
            Value::Real(r) => Some(*r),
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }
    pub fn ptr(&self) -> usize {
        match self {
            Value::Ptr(p) => *p,
            _ => 0,
        }
    }
    pub fn char(&self) -> Option<char> {
        match self {
            Value::Char(c) => Some(*c),
            _ => None,
        }
    }
    pub fn bool(&self) -> bool {
        matches!(self, Value::Bool(true))
    }
    pub fn vec3(&self) -> Option<[f64; 3]> {
        match self {
            Value::Reals(v) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        }
    }
    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(v) => v,
            _ => &[],
        }
    }
    pub fn string(&self) -> Option<String> {
        match self {
            Value::Str(s) => Some(s.clone()),
            Value::List(v) => v.iter().map(Value::char).collect(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: Arc<str>,
    pub kind: char,
    /// `None` for a variable count (`*`).
    pub count: Option<usize>,
    pub transmit: bool,
}

/// One node: its type, index and fields by name.
#[derive(Debug, Clone)]
pub struct Node {
    pub type_id: u16,
    pub index: usize,
    pub fields: Vec<(Arc<str>, Value)>,
}

static NULL: Value = Value::Null;

impl Node {
    /// The field `name`, or [`Value::Null`].
    pub fn get(&self, name: &str) -> &Value {
        self.fields
            .iter()
            .find(|(k, _)| &**k == name)
            .map(|(_, v)| v)
            .unwrap_or(&NULL)
    }
    pub fn ptr(&self, name: &str) -> usize {
        self.get(name).ptr()
    }
    pub fn real(&self, name: &str) -> f64 {
        self.get(name).real().unwrap_or(0.0)
    }
    pub fn int(&self, name: &str) -> i64 {
        self.get(name).int().unwrap_or(0)
    }
    pub fn vec3(&self, name: &str) -> Option<[f64; 3]> {
        self.get(name).vec3()
    }
    /// The sense character as ±1 (`-` is −1).
    pub fn sense(&self) -> f64 {
        if self.get("sense").char() == Some('-') {
            -1.0
        } else {
            1.0
        }
    }
    /// A list of pointers (a `p:*` or `p:2` field).
    pub fn ptrs(&self, name: &str) -> Vec<usize> {
        match self.get(name) {
            Value::List(v) => v.iter().map(Value::ptr).collect(),
            Value::Ptr(p) => vec![*p],
            _ => Vec::new(),
        }
    }
    pub fn reals(&self, name: &str) -> Vec<f64> {
        match self.get(name) {
            Value::List(v) => v.iter().map(|x| x.real().unwrap_or(0.0)).collect(),
            Value::Reals(v) => v.clone(),
            Value::Real(r) => vec![*r],
            _ => Vec::new(),
        }
    }
    pub fn ints(&self, name: &str) -> Vec<i64> {
        match self.get(name) {
            Value::List(v) => v.iter().map(|x| x.int().unwrap_or(0)).collect(),
            Value::Int(i) => vec![*i],
            _ => Vec::new(),
        }
    }
    /// The `h`-vectors of a `h:*` field.
    pub fn vecs(&self, name: &str) -> Vec<[f64; 3]> {
        self.get(name)
            .list()
            .iter()
            .filter_map(Value::vec3)
            .collect()
    }
}

/// The transmit header.
#[derive(Debug, Clone)]
pub struct Header {
    pub schema: String,
    pub description: String,
    /// Written in a base schema itself (13006 or 9008), with no edit scripts.
    pub is_base: bool,
    pub version: u32,
    pub little_endian: bool,
    pub binary: bool,
}

/// A transmit file, read.
#[derive(Debug, Clone)]
pub struct XtFile {
    pub header: Header,
    pub nodes: Vec<Node>,
    pub by_index: HashMap<usize, usize>,
    /// Node type names, base and declared by the file.
    pub names: HashMap<u16, String>,
}

impl XtFile {
    pub fn node(&self, index: usize) -> Option<&Node> {
        self.by_index.get(&index).map(|&i| &self.nodes[i])
    }
    pub fn name(&self, type_id: u16) -> &str {
        self.names.get(&type_id).map(String::as_str).unwrap_or("?")
    }
    pub fn of_type(&self, type_id: u16) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(move |n| n.type_id == type_id)
    }
    /// Node counts by name, for reports.
    pub fn census(&self) -> std::collections::BTreeMap<String, usize> {
        let mut out = std::collections::BTreeMap::new();
        for n in &self.nodes {
            *out.entry(self.name(n.type_id).to_string()).or_insert(0) += 1;
        }
        out
    }
}

pub const BODY: u16 = 12;
pub const SHELL: u16 = 13;
pub const FACE: u16 = 14;
pub const LOOP: u16 = 15;
pub const EDGE: u16 = 16;
pub const FIN: u16 = 17;
pub const VERTEX: u16 = 18;
pub const REGION: u16 = 19;
pub const ATTRIBUTE: u16 = 81;

fn spec(s: &str) -> Vec<Field> {
    s.split(' ')
        .map(|x| {
            let mut it = x.split(':');
            let name = it.next().unwrap();
            let kind = it.next().unwrap().chars().next().unwrap();
            let count = match it.next() {
                None => Some(1),
                Some("*") => None,
                Some(n) => Some(n.parse().unwrap()),
            };
            Field {
                name: name.into(),
                kind,
                count,
                transmit: true,
            }
        })
        .collect()
}

const GEOM: &str =
    "node_id:d attributes_groups:p owner:p next:p previous:p geometric_owner:p sense:c";

fn base_spec(t: u16) -> Option<String> {
    let g = |rest: &str| format!("{GEOM} {rest}");
    Some(match t {
        // WORKSPACE, in deltas streams
        2 => "ws:c:*".into(),
        12 => "highest_node_id:d attributes_groups:p attribute_chains:p surface:p curve:p point:p key:p res_size:f res_linear:f ref_instance:p next:p previous:p state:u owner:p body_type:u nom_geom_state:u shell:p boundary_surface:p boundary_curve:p boundary_point:p region:p edge:p vertex:p".into(),
        13 => "node_id:d attributes_groups:p body:p next:p face:p edge:p vertex:p region:p front_face:p".into(),
        14 => "node_id:d attributes_groups:p tolerance:f next:p previous:p loop:p shell:p surface:p sense:c next_on_surface:p previous_on_surface:p next_front:p previous_front:p front_shell:p".into(),
        15 => "node_id:d attributes_groups:p fin:p face:p next:p".into(),
        16 => "node_id:d attributes_groups:p tolerance:f fin:p previous:p next:p curve:p next_on_curve:p previous_on_curve:p owner:p".into(),
        17 => "attributes_groups:p loop:p forward:p backward:p vertex:p other:p edge:p curve:p next_at_vx:p sense:c".into(),
        18 => "node_id:d attributes_groups:p fin:p previous:p next:p point:p tolerance:f owner:p".into(),
        19 => "node_id:d attributes_groups:p body:p next:p previous:p shell:p type:c".into(),
        29 => "node_id:d attributes_groups:p owner:p next:p previous:p pvec:v".into(),
        30 => g("pvec:v direction:v"),
        31 => g("centre:v normal:v x_axis:v radius:f"),
        32 => g("centre:v normal:v x_axis:v major_radius:f minor_radius:f"),
        38 => g("surface:p:2 chart:p start:p end:p"),
        40 => "base_parameter:f base_scale:f chart_count:d chordal_error:f angular_error:f parameter_error:f:2 hvec:h:*".into(),
        41 => "type:c hvec:h:*".into(),
        45 => "vertices:f:*".into(),
        50 => g("pvec:v normal:v x_axis:v"),
        51 => g("pvec:v axis:v radius:f x_axis:v"),
        52 => g("pvec:v axis:v radius:f sin_half_angle:f cos_half_angle:f x_axis:v"),
        53 => g("centre:v radius:f axis:v x_axis:v"),
        54 => g("centre:v axis:v major_radius:f minor_radius:f x_axis:v"),
        56 => g("blend_type:c surface:p:2 spine:p range:f:2 thumb_weight:f:2 boundary:p:2 start:p end:p"),
        59 => g("boundary:n blend:p"),
        60 => g("check:c true_offset:l surface:p offset:f scale:f"),
        67 => g("section:p sweep:v scale:f"),
        68 => g("profile:p base:v axis:v start:v end:v start_param:f end_param:f x_axis:v scale:f"),
        70 => "node_id:d owner:p next:p previous:p list_type:d list_length:d block_length:d size_of_entry:d list_block:p".into(),
        74 => "n_entries:d next_block:p entries:p:*".into(),
        79 => "string:c:*".into(),
        80 => "next:p identifier:p type_id:d actions:u:8 field_names:p legal_owners:l:14 fields:u:*".into(),
        81 => "node_id:d definition:p owner:p next:p previous:p next_of_type:p previous_of_type:p fields:p:*".into(),
        82 => "values:d:*".into(),
        83 => "values:f:*".into(),
        84 => "values:c:*".into(),
        98 => "values:w:*".into(),
        85 | 86 | 87 | 89 => "values:v:*".into(),
        88 => "values:d:*".into(),
        100 => "node_id:d owner:p next:p previous:p rotation_matrix:f:9 translation_vector:v scale:f flag:d perspective_vector:v".into(),
        163 => "axis_pt:v axis_dir:v hand:c turns:i pitch:f gap:f tol:f".into(),
        184 => "axis_pt:v axis_dir:v point:v hand:c turns:i pitch:f tol:f".into(),
        101 => "assembly:p attribute:p body:p transform:p surface:p curve:p point:p alive:l attrib_def:p highest_id:d current_id:d".into(),
        124 | 134 => g("nurbs:p data:p"),
        125 => "original_uint:i original_vint:i extended_uint:i extended_vint:i self_int:u original_u_start:c original_u_end:c original_v_start:c original_v_end:c extended_u_start:c extended_u_end:c extended_v_start:c extended_v_end:c analytic_form_type:c swept_form_type:c spun_form_type:c blend_form_type:c analytic_form:p swept_form:p spun_form:p blend_form:p".into(),
        126 => "u_periodic:l v_periodic:l u_degree:n v_degree:n n_u_vertices:d n_v_vertices:d u_knot_type:u v_knot_type:u n_u_knots:d n_v_knots:d rational:l u_closed:l v_closed:l surface_form:u vertex_dim:n bspline_vertices:p u_knot_mult:p v_knot_mult:p u_knots:p v_knots:p".into(),
        127 => "mult:n:*".into(),
        128 => "knots:f:*".into(),
        133 => g("basis_curve:p point_1:v point_2:v parm_1:f parm_2:f"),
        135 => "self_int:u analytic_form:p".into(),
        136 => "degree:n n_vertices:d vertex_dim:n n_knots:d knot_type:u periodic:l closed:l rational:l curve_form:u bspline_vertices:p knot_mult:p knots:p".into(),
        137 => g("surface:p b_curve:p original:p tolerance_to_original:f"),
        141 => "owner:p next:p previous:p shared_geometry:p".into(),
        _ => return None,
    })
}

/// Files written in schema 13006 itself carry LIST with more fields than later edit scripts use.
fn base_file_spec(t: u16) -> Option<&'static str> {
    (t == 70).then_some("node_id:d owner:p next:p previous:p list_type:d list_length:d block_length:d size_of_entry:d list_block:p current_block:p current_position:d finished:l")
}

/// Schema 9008 (Parasolid 9), where it differs.
fn v9_spec(t: u16) -> Option<&'static str> {
    Some(match t {
        12 => {
            "highest_node_id:d attributes_groups:p attribute_chains:p surface:p curve:p point:p key:p res_size:f res_linear:f ref_instance:p next:p previous:p state:u owner:p body_type:u shell:p boundary_surface:p boundary_curve:p boundary_point:p region:p edge:p vertex:p"
        }
        17 => "loop:p forward:p backward:p vertex:p other:p edge:p curve:p next_at_vx:p sense:c",
        80 => "next:p identifier:p type_id:d actions:u:8 legal_owners:l:13 fields:u:*",
        102 => "string:c:*",
        _ => return None,
    })
}

fn base_names() -> HashMap<u16, String> {
    [
        (12, "BODY"),
        (13, "SHELL"),
        (14, "FACE"),
        (15, "LOOP"),
        (16, "EDGE"),
        (17, "FIN"),
        (18, "VERTEX"),
        (19, "REGION"),
        (29, "POINT"),
        (30, "LINE"),
        (31, "CIRCLE"),
        (32, "ELLIPSE"),
        (38, "INTERSECTION"),
        (40, "CHART"),
        (41, "LIMIT"),
        (45, "BSPLINE_VERTICES"),
        (50, "PLANE"),
        (51, "CYLINDER"),
        (52, "CONE"),
        (53, "SPHERE"),
        (54, "TORUS"),
        (56, "BLENDED_EDGE"),
        (59, "BLEND_BOUND"),
        (60, "OFFSET_SURF"),
        (67, "SWEPT_SURF"),
        (68, "SPUN_SURF"),
        (70, "LIST"),
        (74, "POINTER_LIS_BLOCK"),
        (79, "ATT_DEF_ID"),
        (80, "ATTRIB_DEF"),
        (81, "ATTRIBUTE"),
        (82, "INT_VALUES"),
        (83, "REAL_VALUES"),
        (84, "CHAR_VALUES"),
        (85, "POINT_VALUES"),
        (86, "VECTOR_VALUES"),
        (87, "AXIS_VALUES"),
        (88, "TAG_VALUES"),
        (89, "DIRECTION_VALUES"),
        (98, "UNICODE_VALUES"),
        (100, "TRANSFORM"),
        (101, "WORLD"),
        (102, "KEY"),
        (124, "B_SURFACE"),
        (125, "SURFACE_DATA"),
        (126, "NURBS_SURF"),
        (127, "KNOT_MULT"),
        (128, "KNOT_SET"),
        (133, "TRIMMED_CURVE"),
        (134, "B_CURVE"),
        (135, "CURVE_DATA"),
        (136, "NURBS_CURVE"),
        (137, "SP_CURVE"),
        (141, "GEOMETRIC_OWNER"),
        (163, "HELIX_SU_FORM"),
        (184, "HELIX_CU_FORM"),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_string()))
    .collect()
}

pub(crate) struct Reader<'a> {
    pub(crate) raw: &'a [u8],
    /// Text: the file without line breaks.
    text: Vec<u8>,
    binary: bool,
    le: bool,
    pub(crate) p: usize,
    /// A deltas stream: every pointer field is followed by a status byte, and a vector of kind
    /// `h` holds eleven reals.
    pub(crate) status: bool,
}

type R<T> = Result<T, String>;

const NULL_REAL: f64 = -3.14158e13;
const NULL_INT: i64 = -32764;

impl Reader<'_> {
    pub(crate) fn buf(&self) -> &[u8] {
        if self.binary { self.raw } else { &self.text }
    }
    fn need(&self, n: usize) -> R<()> {
        if self.p + n > self.buf().len() {
            return Err(format!("truncated at {}", self.p));
        }
        Ok(())
    }
    pub(crate) fn byte(&mut self) -> R<u8> {
        self.need(1)?;
        let b = self.buf()[self.p];
        self.p += 1;
        Ok(b)
    }
    fn chr(&mut self) -> R<char> {
        Ok(char::from(self.byte()?))
    }
    pub(crate) fn bytes(&mut self, n: usize) -> R<&[u8]> {
        self.need(n)?;
        let s = self.p;
        self.p += n;
        Ok(if self.binary {
            &self.raw[s..s + n]
        } else {
            &self.text[s..s + n]
        })
    }
    fn i16(&mut self) -> R<i64> {
        let b = self.bytes(2)?;
        let a = [b[0], b[1]];
        Ok(if self.le {
            i16::from_le_bytes(a)
        } else {
            i16::from_be_bytes(a)
        } as i64)
    }
    fn i32(&mut self) -> R<i64> {
        let b = self.bytes(4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Ok(if self.le {
            i32::from_le_bytes(a)
        } else {
            i32::from_be_bytes(a)
        } as i64)
    }
    fn f64(&mut self) -> R<f64> {
        let b = self.bytes(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(if self.le {
            f64::from_le_bytes(a)
        } else {
            f64::from_be_bytes(a)
        })
    }
    /// A text token up to the next space (consumed).
    fn token(&mut self) -> R<String> {
        let s = &self.text[self.p..];
        let n = s.iter().position(|&c| c == b' ').unwrap_or(s.len());
        if n == 0 {
            return Err(format!("number expected at {}", self.p));
        }
        let t = String::from_utf8_lossy(&s[..n]).into_owned();
        self.p += n;
        if self.p < self.text.len() {
            self.p += 1;
        }
        Ok(t)
    }
    /// A number of kind `u l n w d f`; `None` for the null value.
    fn num(&mut self, kind: char) -> R<Option<f64>> {
        if !self.binary {
            if self.text.get(self.p) == Some(&b'?') {
                self.p += 1;
                return Ok(None);
            }
            let t = self.token()?;
            let v: f64 = if kind == 'f' {
                t.parse().map_err(|_| format!("invalid real {t:?}"))?
            } else {
                t.parse::<i64>()
                    .map_err(|_| format!("invalid integer {t:?}"))? as f64
            };
            return Ok(Some(v));
        }
        let v = match kind {
            'u' | 'l' => self.byte()? as f64,
            'n' | 'w' => self.i16()? as f64,
            'd' => self.i32()? as f64,
            'f' => {
                let f = self.f64()?;
                if f == NULL_REAL {
                    return Ok(None);
                }
                return Ok(Some(f));
            }
            _ => return Err(format!("numeric kind {kind}")),
        };
        if v as i64 == NULL_INT && kind != 'f' {
            return Ok(None);
        }
        Ok(Some(v))
    }
    pub(crate) fn int(&mut self, kind: char) -> R<i64> {
        self.num(kind)?
            .map(|v| v as i64)
            .ok_or_else(|| format!("null where a count is expected at {}", self.p))
    }
    pub(crate) fn ptr(&mut self) -> R<usize> {
        if !self.binary {
            let v = self.int('d')?;
            return usize::try_from(v).map_err(|_| "negative pointer".to_string());
        }
        let r = self.i16()?;
        if r == 0 {
            return Err("invalid pointer code".into());
        }
        if r > 0 {
            return Ok(r as usize - 1);
        }
        let q = self.i16()?;
        if q <= 0 {
            return Err("invalid long pointer".into());
        }
        Ok((q * 32767 - r - 1) as usize)
    }
    fn string(&mut self, n: usize) -> R<String> {
        if n > 1_000_000 {
            return Err("string length".into());
        }
        let mut out = String::new();
        let mut count = 0;
        while count < n {
            let mut c = self.chr()?;
            if !self.binary && c == '\\' {
                c = self.chr()?;
                match c {
                    '0' => out.push('\0'),
                    'n' => out.push('\r'),
                    'r' => out.push('\n'),
                    '\\' => out.push('\\'),
                    '9' => {
                        out.push_str("         ");
                        count += 8;
                    }
                    _ => return Err(format!("unknown escape \\{c}")),
                }
            } else {
                out.push(c);
            }
            count += 1;
        }
        if count != n {
            return Err("escape crosses a string boundary".into());
        }
        Ok(out)
    }
    fn short_string(&mut self) -> R<String> {
        let n = self.int(if self.binary { 'u' } else { 'd' })?;
        self.string(n as usize)
    }
    fn value(&mut self, kind: char) -> R<Value> {
        Ok(match kind {
            'p' => {
                let p = self.ptr()?;
                if self.status {
                    self.byte()?;
                }
                Value::Ptr(p)
            }
            'c' => Value::Char(self.chr()?),
            'l' => {
                if self.binary {
                    match self.byte()? {
                        0 => Value::Bool(false),
                        1 => Value::Bool(true),
                        b => return Err(format!("logical value {b}")),
                    }
                } else {
                    match self.chr()? {
                        'F' => Value::Bool(false),
                        'T' => Value::Bool(true),
                        c => return Err(format!("logical value {c:?}")),
                    }
                }
            }
            'v' | 'h' | 'i' | 'b' => {
                if !self.binary && self.text.get(self.p) == Some(&b'?') {
                    self.p += 1;
                    return Ok(Value::Null);
                }
                let n = match kind {
                    'i' => 2,
                    'b' => 6,
                    'h' if self.status => 11,
                    _ => 3,
                };
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.num('f')?.unwrap_or(f64::NAN));
                }
                if n == 11 {
                    v.truncate(3);
                }
                Value::Reals(v)
            }
            'f' => self.num('f')?.map(Value::Real).unwrap_or(Value::Null),
            _ => self
                .num(kind)?
                .map(|v| Value::Int(v as i64))
                .unwrap_or(Value::Null),
        })
    }
    /// A field descriptor of a new or inserted field.
    fn field(&mut self) -> R<Field> {
        let name = self.short_string()?;
        let ptr_class = self.int('n')?;
        let n = self.ptr()?;
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("invalid field name {name:?}"));
        }
        let mut kind = 'p';
        if ptr_class == 0 {
            let k = self.short_string()?;
            let mut cs = k.chars();
            kind = match (cs.next(), cs.next()) {
                (Some(c), None) if "uclnwdpfivbh".contains(c) => c,
                _ => return Err(format!("field kind {k:?}")),
            };
        }
        let transmit = if n == 1 {
            self.value('l')?.bool()
        } else {
            true
        };
        Ok(Field {
            name: name.into(),
            kind,
            count: match n {
                0 => Some(1),
                1 => None,
                n => Some(n),
            },
            transmit,
        })
    }
}

fn find(hay: &[u8], pat: &[u8]) -> Option<usize> {
    hay.windows(pat.len()).position(|w| w == pat)
}

/// Whether `bytes` look like a text transmit file (rather than binary).
pub fn is_text(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"PS\0\0") || bytes.first() == Some(&b'B') && !bytes.starts_with(b"**") {
        return false;
    }
    let Some(end) = find(bytes, b"**END_OF_HEADER") else {
        return bytes
            .iter()
            .take(4096)
            .all(|&c| c == b'\n' || c == b'\r' || (32..127).contains(&c));
    };
    // After the header line: text starts with `T`, binary with `PS\0\0`.
    let after = bytes[end..]
        .iter()
        .position(|&c| c == b'\n')
        .map(|i| end + i + 1);
    match after {
        Some(a) => !bytes[a..].starts_with(b"PS"),
        None => true,
    }
}

/// Reads a transmit file, text or binary (sniffed).
pub fn parse(bytes: &[u8]) -> Result<XtFile, String> {
    parse_as(bytes, !is_text(bytes))
}

pub fn parse_as(raw: &[u8], binary: bool) -> Result<XtFile, String> {
    let mut r = Reader::new(raw, binary);
    let header = read_header(&mut r)?;
    let mut st = SchemaState::new();
    let mut nodes = Vec::new();
    let mut by_index = HashMap::new();
    loop {
        if nodes.len() > 5_000_000 {
            return Err("node limit".into());
        }
        let start = r.p;
        let t = r.int('n')?;
        if t == 1 {
            if r.ptr()? != 0 {
                return Err("nonzero terminator".into());
            }
            break;
        }
        let node = read_node(&mut r, &header, &mut st, t, start)?;
        if node.index == 0 || by_index.contains_key(&node.index) {
            return Err(format!(
                "invalid or repeated node index {} at {start}",
                node.index
            ));
        }
        by_index.insert(node.index, nodes.len());
        nodes.push(node);
    }
    if r.p != r.buf().len() {
        // Trailing bytes after the terminator: tolerated (some writers pad), but only whitespace or zeros.
        if r.buf()[r.p..].iter().any(|&c| c != 0 && c != b' ') {
            return Err(format!("trailing content at {}", r.p));
        }
    }
    Ok(XtFile {
        header,
        nodes,
        by_index,
        names: st.names,
    })
}

/// Node types' field lists and names, as a file declares them on first use.
pub(crate) struct SchemaState {
    pub(crate) names: HashMap<u16, String>,
    schemas: HashMap<u16, Vec<Field>>,
}

impl SchemaState {
    pub(crate) fn new() -> Self {
        Self {
            names: base_names(),
            schemas: HashMap::new(),
        }
    }
}

impl<'a> Reader<'a> {
    pub(crate) fn new(raw: &'a [u8], binary: bool) -> Self {
        let text = if binary {
            Vec::new()
        } else {
            raw.iter()
                .copied()
                .filter(|&c| c != b'\r' && c != b'\n')
                .collect()
        };
        Reader {
            raw,
            text,
            binary,
            le: false,
            p: 0,
            status: false,
        }
    }
}

/// The transmit header, up to the first node.
pub(crate) fn read_header(r: &mut Reader) -> Result<Header, String> {
    let (raw, binary) = (r.raw, r.binary);
    let marker = b"**END_OF_HEADER";
    let description = if binary && find(raw, marker).is_none() && raw.first() == Some(&b'B') {
        // Bare binary (Parasolid 9): `B`, then everything little-endian.
        r.le = true;
        r.p = 1;
        let dl = r.int('d')?;
        r.string(dl as usize)?
    } else {
        if binary {
            match find(raw, marker) {
                Some(at) => {
                    let nl = raw[at..]
                        .iter()
                        .position(|&c| c == b'\n')
                        .ok_or("unterminated banner")?;
                    r.p = at + nl + 1;
                }
                None if raw.starts_with(b"PS\0\0") => r.p = 0,
                None => return Err("missing banner".into()),
            }
            if r.bytes(4)? != b"PS\0\0" {
                return Err("neutral binary magic".into());
            }
        } else {
            let at = find(&r.text, marker).ok_or("missing banner")?;
            r.p = at + marker.len();
            while r.text.get(r.p) == Some(&b'*') {
                r.p += 1;
            }
            if r.chr()? != 'T' {
                return Err("text magic".into());
            }
        }
        let dl = r.int(if binary { 'n' } else { 'd' })?;
        r.string(dl as usize)?
    };
    let sl = r.int('d')?;
    let schema = r.string(sl as usize)?;
    let parts: Vec<&str> = schema.split('_').collect();
    let is_base =
        parts.len() == 3 && parts[0] == "SCH" && (parts[2] == "13006" || parts[2] == "9008");
    let later = parts.len() == 4 && parts[0] == "SCH" && parts[3] == "13006";
    if !is_base && !later {
        return Err(format!("unsupported schema {schema}"));
    }
    let version: u32 = if is_base {
        parts[2].parse().unwrap()
    } else {
        13006
    };
    if !is_base {
        r.int('n')?; // max node types
    }
    if r.int('d')? != 0 {
        return Err("nonzero userfield size".into());
    }
    Ok(Header {
        schema,
        description,
        is_base,
        version,
        little_endian: r.le,
        binary,
    })
}

/// One node after its type `t`: its schema on first use, then its count, index and fields.
pub(crate) fn read_node(
    r: &mut Reader,
    header: &Header,
    st: &mut SchemaState,
    t: i64,
    start: usize,
) -> Result<Node, String> {
    let (is_base, version) = (header.is_base, header.version);
    let t = u16::try_from(t).map_err(|_| format!("node type {t} at {start}"))?;
    if let std::collections::hash_map::Entry::Vacant(slot) = st.schemas.entry(t) {
        let v9 = if version == 9008 { v9_spec(t) } else { None };
        let base = base_spec(t).map(|s| spec(&s)).or_else(|| v9.map(spec));
        if is_base && base.is_none() {
            return Err(format!(
                "node type {t} is not in the base schema (at {start})"
            ));
        }
        let declared = if is_base { 255 } else { r.int('u')? };
        let from_base = if let Some(s) = v9 {
            Some(spec(s))
        } else if is_base && base_file_spec(t).is_some() {
            base_file_spec(t).map(spec)
        } else {
            base.clone()
        };
        let mut fields = Vec::new();
        match base {
            None => {
                if declared == 255 {
                    return Err(format!("no base schema for node type {t} at {start}"));
                }
                let name = r.short_string()?;
                let _description = r.short_string()?;
                if name.is_empty()
                    || !name
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                {
                    return Err(format!("malformed new type {t} at {start}"));
                }
                st.names.insert(t, name);
                for _ in 0..declared {
                    fields.push(r.field()?);
                }
            }
            Some(base) => {
                if declared == 255 {
                    fields = from_base.unwrap();
                } else {
                    let mut cursor = 0;
                    loop {
                        match r.chr()? {
                            'Z' => break,
                            op @ ('C' | 'D') => {
                                let f = base
                                    .get(cursor)
                                    .ok_or_else(|| format!("base exhausted for type {t}"))?;
                                if op == 'C' {
                                    fields.push(f.clone());
                                }
                                cursor += 1;
                            }
                            'I' | 'A' => fields.push(r.field()?),
                            op => return Err(format!("unknown schema edit {op:?} for type {t}")),
                        }
                    }
                    if cursor != base.len() || fields.len() as i64 != declared {
                        return Err(format!("schema count for type {t}"));
                    }
                }
            }
        }
        slot.insert(fields);
    }
    let fields = st.schemas[&t].clone();
    let length = if fields.iter().any(|f| f.count.is_none()) {
        let l = r.int('d')?;
        if !(0..=10_000_000).contains(&l) {
            return Err(format!("variable length {l}"));
        }
        l as usize
    } else {
        0
    };
    // the node's own index carries no status byte
    let index = r.ptr()?;
    let mut values = Vec::with_capacity(fields.len());
    for f in &fields {
        let n = f.count.unwrap_or(length);
        let v = if f.count.is_none() && !f.transmit {
            Value::Null
        } else if f.kind == 'c' && f.count.is_none() {
            Value::Str(r.string(n)?)
        } else if f.count != Some(1) {
            let mut l = Vec::with_capacity(n);
            for _ in 0..n {
                l.push(r.value(f.kind)?);
            }
            Value::List(l)
        } else {
            r.value(f.kind)?
        };
        values.push((f.name.clone(), v));
    }
    Ok(Node {
        type_id: t,
        index,
        fields: values,
    })
}
