//! The MFC `CArchive` object stream that holds a SolidWorks feature tree
//! (`Config-N-ResolvedFeatures`), read into a generic tree of objects with named fields.
//!
//! CArchive mechanics (MFC `WriteObject` / `WriteClass`):
//!
//! - `u16 0x0000`: a null object.
//! - `u16 0xFFFF`: a new class (`u16` schema, `u16` name length, the name). The class takes the
//!   next index, then the object the next one, then the object's fields follow.
//! - `u16 0x8000 | k`: a new object of the class with index `k`.
//! - `u16 k` (k < 0x7FFF): a reference to an object already read.
//! - `u16 0x7FFF` + `u32`: the same with a 32-bit index (bit 31 marks a class).
//!
//! Classes and objects share one index sequence. In a modern `ResolvedFeatures` stream it starts
//! at the stream's first `u32`; indices below it belong to the classes and objects of the
//! configuration archive (`Config-0`), which this stream continues. Three of those classes appear
//! here (the feature node, the component, the object list) and are recognised by the role they
//! play ([`Reader::object_as`]). SolidWorks 2011 streams don't write the first index; it is
//! recovered by reading ([`read_resolved_features`]).
//!
//! Each class's field layout is a research result (`classes.rs`); the reader stops with the byte
//! offset at the first thing it can't account for and never scans forward, except over the one
//! undecoded, variable-length block of a displayed dimension ([`Reader::skip_to_object`]).
//!
//! Ported from the EXP-079 reader of *SLDPRT format research* (blussyya; code Apache-2.0).

use std::collections::HashMap;
use std::fmt;

/// A field value.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    U(u64),
    I(i64),
    F(f64),
    S(String),
    /// A new object, by its archive index.
    Obj(u32),
    /// A reference to an object read earlier (or one of `Config-0`'s), by archive index.
    Ref(u32),
    List(Vec<Val>),
    Bytes(Vec<u8>),
}

impl Val {
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Val::U(v) => Some(v),
            Val::I(v) if v >= 0 => Some(v as u64),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Val::U(v) => Some(v as i64),
            Val::I(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Val::F(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::S(s) => Some(s),
            _ => None,
        }
    }
    /// The archive index of the object this names (new or referenced).
    pub fn index(&self) -> Option<u32> {
        match *self {
            Val::Obj(i) | Val::Ref(i) => Some(i),
            _ => None,
        }
    }
    pub fn as_list(&self) -> &[Val] {
        match self {
            Val::List(v) => v,
            _ => &[],
        }
    }
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Val::Bytes(v) => v,
            _ => &[],
        }
    }
}

impl From<u8> for Val {
    fn from(v: u8) -> Self {
        Val::U(v.into())
    }
}
impl From<u16> for Val {
    fn from(v: u16) -> Self {
        Val::U(v.into())
    }
}
impl From<u32> for Val {
    fn from(v: u32) -> Self {
        Val::U(v.into())
    }
}
impl From<i16> for Val {
    fn from(v: i16) -> Self {
        Val::I(v.into())
    }
}
impl From<i32> for Val {
    fn from(v: i32) -> Self {
        Val::I(v.into())
    }
}
impl From<f64> for Val {
    fn from(v: f64) -> Self {
        Val::F(v)
    }
}
impl From<f32> for Val {
    fn from(v: f32) -> Self {
        Val::F(v.into())
    }
}
impl From<String> for Val {
    fn from(v: String) -> Self {
        Val::S(v)
    }
}
impl From<Vec<Val>> for Val {
    fn from(v: Vec<Val>) -> Self {
        Val::List(v)
    }
}
impl From<[f64; 3]> for Val {
    fn from(v: [f64; 3]) -> Self {
        Val::List(v.iter().map(|&x| Val::F(x)).collect())
    }
}

/// An object of the archive: its class, index and fields in the order read.
#[derive(Debug, Clone)]
pub struct Obj {
    pub class: String,
    pub index: u32,
    /// Byte offsets of its tag and of its end.
    pub at: usize,
    pub end: usize,
    pub fields: Vec<(&'static str, Val)>,
}

impl Obj {
    pub fn get(&self, k: &str) -> Option<&Val> {
        self.fields.iter().find(|(n, _)| *n == k).map(|(_, v)| v)
    }
    pub fn u(&self, k: &str) -> Option<u64> {
        self.get(k)?.as_u64()
    }
    pub fn i(&self, k: &str) -> Option<i64> {
        self.get(k)?.as_i64()
    }
    pub fn f(&self, k: &str) -> Option<f64> {
        self.get(k)?.as_f64()
    }
    pub fn s(&self, k: &str) -> Option<&str> {
        self.get(k)?.as_str()
    }
    pub fn obj(&self, k: &str) -> Option<u32> {
        self.get(k)?.index()
    }
    pub fn list(&self, k: &str) -> &[Val] {
        self.get(k).map(Val::as_list).unwrap_or(&[])
    }
    pub fn vec3(&self, k: &str) -> Option<[f64; 3]> {
        let l = self.list(k);
        Some([
            l.first()?.as_f64()?,
            l.get(1)?.as_f64()?,
            l.get(2)?.as_f64()?,
        ])
    }
}

/// Why a read stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum ArchiveError {
    /// A new-object tag of a class index the reader doesn't know.
    UnknownClass { index: u32, at: usize },
    /// A top-level slot that is a reference, not an object.
    TopRef { index: u32, at: usize },
    /// A class the reader has no layout for.
    NoReader { class: String, at: usize },
    /// Anything else: a value that isn't what the layout expects, a truncated stream.
    Other { message: String, at: usize },
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArchiveError::UnknownClass { index, at } => {
                write!(f, "unknown class index {index} at byte {at}")
            }
            ArchiveError::TopRef { index, at } => {
                write!(f, "top-level reference to {index} at byte {at}")
            }
            ArchiveError::NoReader { class, at } => {
                write!(f, "no reader for {class} (object at byte {at})")
            }
            ArchiveError::Other { message, at } => write!(f, "{message} at byte {at}"),
        }
    }
}

pub type Res<T> = Result<T, ArchiveError>;

#[derive(Debug, Clone)]
pub(crate) struct Class {
    pub name: String,
    pub index: u32,
}

/// The archive reader.
pub struct Reader<'a> {
    pub(crate) b: &'a [u8],
    pub(crate) p: usize,
    pub(crate) next: u32,
    pub(crate) start: u32,
    /// Classes of `Config-0`'s archive, named by the role they play here.
    pub(crate) pre: HashMap<u32, &'static str>,
    pub(crate) classes: HashMap<u32, Class>,
    pub(crate) objects: Vec<Obj>,
    pub(crate) by_index: HashMap<u32, usize>,
    /// A SolidWorks 2011 (to 2014) layout.
    pub(crate) legacy: bool,
    /// The SolidWorks version that saved the file (`_MO_VERSION_`; 0 when unknown). Some
    /// layouts change between versions.
    pub(crate) version: u32,
    // Context the layouts depend on (set by an owner for the object it reads next).
    pub(crate) rep_chains: bool,
    pub(crate) pat_rep: bool,
    pub(crate) surf_reps: Option<u32>,
    pub(crate) node_no_state: bool,
    /// Reading the configuration archive (`Config-N`), whose classes lay out differently.
    pub(crate) config0: bool,
    /// The next node is the part document's own (its short form).
    pub(crate) part_node: bool,
    depth: usize,
    top: Vec<u32>,
    top_refs: Vec<u32>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(
        b: &'a [u8],
        start: u32,
        pre: HashMap<u32, &'static str>,
        legacy: bool,
    ) -> Self {
        Self {
            b,
            p: 0,
            next: start,
            start,
            pre,
            classes: HashMap::new(),
            objects: Vec::new(),
            by_index: HashMap::new(),
            legacy,
            version: 0,
            rep_chains: false,
            pat_rep: false,
            surf_reps: None,
            node_no_state: false,
            config0: false,
            part_node: false,
            depth: 0,
            top: Vec::new(),
            top_refs: Vec::new(),
        }
    }

    pub(crate) fn err<T>(&self, message: impl Into<String>) -> Res<T> {
        Err(ArchiveError::Other {
            message: message.into(),
            at: self.p,
        })
    }

    fn need(&self, n: usize) -> Res<()> {
        if self.p + n > self.b.len() {
            return self.err(format!("truncated (need {n} bytes)"));
        }
        Ok(())
    }
    pub(crate) fn u8(&mut self) -> Res<u8> {
        self.need(1)?;
        self.p += 1;
        Ok(self.b[self.p - 1])
    }
    pub(crate) fn u16(&mut self) -> Res<u16> {
        self.need(2)?;
        self.p += 2;
        Ok(u16::from_le_bytes([self.b[self.p - 2], self.b[self.p - 1]]))
    }
    pub(crate) fn u32(&mut self) -> Res<u32> {
        self.need(4)?;
        let s = &self.b[self.p..self.p + 4];
        self.p += 4;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    pub(crate) fn i32(&mut self) -> Res<i32> {
        Ok(self.u32()? as i32)
    }
    pub(crate) fn f64(&mut self) -> Res<f64> {
        self.need(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(&self.b[self.p..self.p + 8]);
        self.p += 8;
        Ok(f64::from_le_bytes(a))
    }
    pub(crate) fn bytes(&mut self, n: usize) -> Res<Vec<u8>> {
        self.need(n)?;
        self.p += n;
        Ok(self.b[self.p - n..self.p].to_vec())
    }
    pub(crate) fn skip(&mut self, n: usize) -> Res<()> {
        self.need(n)?;
        self.p += n;
        Ok(())
    }
    pub(crate) fn vec3(&mut self) -> Res<[f64; 3]> {
        Ok([self.f64()?, self.f64()?, self.f64()?])
    }
    pub(crate) fn peek_u16(&self) -> u16 {
        match self.b.get(self.p..self.p + 2) {
            Some(s) => u16::from_le_bytes([s[0], s[1]]),
            None => 0,
        }
    }
    pub(crate) fn peek_u32_at(&self, at: usize) -> u32 {
        match self.b.get(at..at + 4) {
            Some(s) => u32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            None => 0,
        }
    }
    /// MFC `WriteCount`: u16, or 0xFFFF and a u32.
    pub(crate) fn count(&mut self) -> Res<u32> {
        let n = self.u16()?;
        if n == 0xffff {
            return self.u32();
        }
        Ok(n.into())
    }
    /// An MFC `CString`, ANSI or Unicode (`FF FE FF` and a UTF-16 count).
    pub(crate) fn str(&mut self) -> Res<String> {
        let mut n = u32::from(self.u8()?);
        let mut wide = false;
        if n == 0xff {
            n = self.u16()?.into();
            if n == 0xfffe {
                wide = true;
                n = self.u8()?.into();
                if n == 0xff {
                    n = self.u16()?.into();
                    if n == 0xffff {
                        n = self.u32()?;
                    }
                }
            } else if n == 0xffff {
                n = self.u32()?;
            }
        }
        if n > 1_000_000 {
            return self.err(format!("string of {n} characters"));
        }
        if wide {
            let b = self.bytes(2 * n as usize)?;
            let units: Vec<u16> = b
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return Ok(String::from_utf16_lossy(&units));
        }
        Ok(self
            .bytes(n as usize)?
            .iter()
            .map(|&c| char::from(c))
            .collect())
    }

    /// Sets a field of the object being read.
    pub(crate) fn put(&mut self, id: usize, k: &'static str, v: impl Into<Val>) {
        self.objects[id].fields.push((k, v.into()));
    }

    /// An object whose class may be one of `Config-0`'s not yet named: named by the role it plays.
    pub(crate) fn object_as(&mut self, role: &'static str) -> Res<Val> {
        let t = self.peek_u16();
        if t & 0x8000 != 0 && t != 0xffff {
            let k = u32::from(t & 0x7fff);
            if k < self.start {
                self.pre.entry(k).or_insert(role);
            }
        }
        self.object()
    }

    /// An object: null, a reference, or a new object read by its class's layout.
    pub(crate) fn object(&mut self) -> Res<Val> {
        let at = self.p;
        let tag = self.u16()?;
        if tag == 0 {
            return Ok(Val::Null);
        }
        let class: String;
        if tag == 0xffff {
            let _schema = self.u16()?;
            let len = self.u16()? as usize;
            let name = self.bytes(len)?;
            let valid = !name.is_empty()
                && (name[0].is_ascii_alphabetic() || name[0] == b'_')
                && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_');
            if !valid {
                return Err(ArchiveError::Other {
                    message: "bad class name".into(),
                    at,
                });
            }
            class = String::from_utf8_lossy(&name).into_owned();
            let index = self.next;
            self.next += 1;
            self.classes.insert(
                index,
                Class {
                    name: class.clone(),
                    index,
                },
            );
        } else if tag == 0x7fff {
            let big = self.u32()?;
            if big & 0x8000_0000 == 0 {
                return Ok(Val::Ref(big));
            }
            let k = big & 0x7fff_ffff;
            class = self
                .class_name(k)
                .ok_or(ArchiveError::UnknownClass { index: k, at })?;
        } else if tag & 0x8000 != 0 {
            let k = u32::from(tag & 0x7fff);
            class = self
                .class_name(k)
                .ok_or(ArchiveError::UnknownClass { index: k, at })?;
        } else {
            return Ok(Val::Ref(tag.into()));
        }
        let index = self.next;
        self.next += 1;
        let id = self.objects.len();
        self.objects.push(Obj {
            class: class.clone(),
            index,
            at,
            end: at,
            fields: Vec::new(),
        });
        self.by_index.insert(index, id);
        if self.depth > 200 {
            return self.err("objects nested too deep");
        }
        self.depth += 1;
        let r = match self.config0 {
            true => match self.read_config0_class(&class, id) {
                Some(r) => r,
                None => self.read_class(&class, id, at),
            },
            false => self.read_class(&class, id, at),
        };
        self.depth -= 1;
        r?;
        self.objects[id].end = self.p;
        Ok(Val::Obj(index))
    }

    fn class_name(&self, k: u32) -> Option<String> {
        if let Some(c) = self.classes.get(&k) {
            return Some(c.name.clone());
        }
        if k < self.start {
            return self.pre.get(&k).map(|s| s.to_string());
        }
        None
    }

    /// The object with archive index `i`, if it was read here.
    pub(crate) fn get(&self, i: u32) -> Option<&Obj> {
        self.by_index.get(&i).map(|&id| &self.objects[id])
    }

    /// The undecoded stretch up to the next object of class `name` whose data starts with `sig`:
    /// the one forward search, over a block whose layout varies with geometry (a displayed
    /// dimension's placement). The stretch must hold no class definition, so no object can hide
    /// in it and the index count stays right.
    pub(crate) fn skip_to_object(&mut self, name: &str, sig: &[u8]) -> Res<()> {
        let tag = self
            .classes
            .values()
            .find(|c| c.name == name)
            .map(|c| [(c.index & 0xff) as u8, 0x80 | (c.index >> 8) as u8]);
        let mut def = vec![0xff, 0xff, 1, 0, name.len() as u8, 0];
        def.extend_from_slice(name.as_bytes());
        let b = self.b;
        for p in self.p..b.len().saturating_sub(8) {
            let is_def = b[p..].starts_with(&def);
            let is_tag = tag.is_some_and(|t| b[p] == t[0] && b[p + 1] == t[1]);
            if !is_def && !is_tag {
                continue;
            }
            let body = p + if is_def { def.len() } else { 2 };
            if !b[body.min(b.len())..].starts_with(sig) {
                continue;
            }
            let skipped = &b[self.p..p];
            for q in 0..skipped.len().saturating_sub(5) {
                if skipped[q] == 0xff
                    && skipped[q + 1] == 0xff
                    && skipped[q + 2] == 1
                    && skipped[q + 3] == 0
                    && skipped[q + 5] == 0
                    && skipped.get(q + 6).is_some_and(|&c| c >= 0x41)
                {
                    return Err(ArchiveError::Other {
                        message: "class definition inside a skipped stretch".into(),
                        at: self.p + q,
                    });
                }
            }
            self.p = p;
            return Ok(());
        }
        self.err(format!("no {name} ahead"))
    }
}

/// A feature tree read from a `ResolvedFeatures` stream.
#[derive(Debug, Clone)]
pub struct Archive {
    /// Every object read, in the order read.
    pub objects: Vec<Obj>,
    /// The top-level slots, in order (null slots left out). When the read stopped inside a
    /// top-level object, that object is the last one, partly read.
    pub top: Vec<u32>,
    /// Top-level slots that refer to objects written earlier (a feature in a user folder), or
    /// to `Config-0`'s objects (not read here).
    pub top_refs: Vec<u32>,
    /// The first archive index of the stream.
    pub start: u32,
    pub legacy: bool,
    /// Where the read stopped, when it didn't reach the end.
    pub error: Option<ArchiveError>,
    pub stopped_at: usize,
    /// The classes the stream defines, by index.
    pub classes: Vec<(u32, String)>,
    by_index: HashMap<u32, usize>,
}

impl Archive {
    /// The object with archive index `i`, if it was read here (not one of `Config-0`'s).
    pub fn get(&self, i: u32) -> Option<&Obj> {
        self.by_index.get(&i).map(|&id| &self.objects[id])
    }
    /// The object a value names.
    pub fn resolve(&self, v: Option<&Val>) -> Option<&Obj> {
        self.get(v?.index()?)
    }
    /// The object field `k` of `o` names.
    pub fn field(&self, o: &Obj, k: &str) -> Option<&Obj> {
        self.get(o.obj(k)?)
    }
    pub fn complete(&self) -> bool {
        self.error.is_none()
    }
}

/// Reads a `Config-N-ResolvedFeatures` stream. A modern stream states its first index; a
/// SolidWorks 2011 one doesn't, so it is recovered: a first read with a provisional index above
/// every pre-loaded class stops at the first index it can't place, which must name one of the
/// stream's own classes (or objects); each gives a candidate, and the one that reads furthest wins.
///
/// `version` is the SolidWorks version that saved the file ([`crate::SwDocument::version`]; 0 if
/// unknown): some layouts depend on it.
pub fn read_resolved_features(b: &[u8], version: u32) -> Archive {
    read_resolved_features_with(b, version, None)
}

/// [`read_resolved_features`] with the configuration archive the stream continues
/// ([`crate::config0::read_config0`]): its classes name the ones the stream uses without defining
/// them, and for a SolidWorks 2011 stream, where it ends is the first index.
pub fn read_resolved_features_with(b: &[u8], version: u32, config: Option<&crate::config0::Config0>) -> Archive {
    let modern = b.len() >= 4 && u16::from_le_bytes([b[2], b[3]]) != 0xffff;
    let mut pre: HashMap<u32, &'static str> = HashMap::new();
    // only a configuration archive read to the end: after a misread its indices drift
    if let Some(c) = config.filter(|c| c.complete) {
        for (k, name) in &c.classes {
            pre.insert(*k, crate::config0::class_name(name));
        }
    }
    pre.extend(preloaded_roles(b));
    let run = |start: u32, legacy: bool| run(b, start, &pre, legacy, version);
    if modern {
        let start = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        return run(start, false).0;
    }
    if let Some(c) = config.filter(|c| c.complete) {
        let (a, _) = run(c.next, true);
        if a.complete() {
            return a;
        }
    }
    const S0: u32 = 0x1000;
    let (first, _) = run(S0, true);
    let (k, objects) = match &first.error {
        Some(ArchiveError::UnknownClass { index, .. }) => (*index, false),
        Some(ArchiveError::TopRef { index, .. }) => (*index, true),
        _ => return first,
    };
    let max_pre = pre.keys().copied().max().unwrap_or(0);
    let mut locals: Vec<u32> = first.classes.iter().map(|c| c.0 - S0).collect();
    if objects {
        locals.extend(first.objects.iter().map(|o| o.index - S0));
    }
    locals.sort();
    locals.dedup();
    let mut best: Option<(Archive, usize)> = None;
    for l in locals {
        let Some(s) = k.checked_sub(l) else { continue };
        if s <= max_pre {
            continue;
        }
        let (a, pos) = run(s, true);
        let better = match &best {
            None => true,
            Some((ba, bp)) => {
                (a.complete() && !ba.complete()) || (a.complete() == ba.complete() && pos > *bp)
            }
        };
        if better {
            best = Some((a, pos));
        }
    }
    best.map(|b| b.0).unwrap_or(first)
}

/// `Config-0`'s classes that appear here, found by role: the tag right after the first
/// `moCommentsFolder_c` definition is a new feature node, the one after `moCompFeature_c` a new
/// component, and 37 bytes after `sgPointHandle` an object list.
fn preloaded_roles(b: &[u8]) -> HashMap<u32, &'static str> {
    let mut pre = HashMap::new();
    let mut role = |name: &str, off: usize, label: &'static str| {
        if let Some(i) = crate::container::find(b, name.as_bytes(), 0) {
            let at = i + name.len() + off;
            if let Some(s) = b.get(at..at + 2) {
                let w = u16::from_le_bytes([s[0], s[1]]);
                if w & 0x8000 != 0 && w != 0xffff {
                    pre.insert(u32::from(w & 0x7fff), label);
                }
            }
        }
    };
    role("moCommentsFolder_c", 0, "@node");
    role("moCompFeature_c", 0, "@comp");
    role("sgPointHandle", 37, "@oblist");
    pre
}

fn read_top(r: &mut Reader, modern: bool) -> Res<()> {
    if modern {
        r.p = 4;
    }
    let n = r.u16()?;
    for _ in 0..n {
        if r.p >= r.b.len() {
            break;
        }
        let at = r.p;
        let first = r.objects.len();
        let read = r.object();
        if read.is_err() {
            // a feature that stopped partway is still listed, with what was read of it
            if let Some(o) = r.objects.get(first) {
                r.top.push(o.index);
            }
        }
        match read? {
            Val::Obj(i) => r.top.push(i),
            Val::Null => {}
            // An object written earlier (a feature inside a user folder) comes back as a
            // reference; SolidWorks 2011 streams never have one, so there it means the first
            // index is wrong.
            Val::Ref(index) if modern => r.top_refs.push(index),
            Val::Ref(index) => return Err(ArchiveError::TopRef { index, at }),
            v => return r.err(format!("top-level slot is {v:?}")),
        }
    }
    // the stream ends with a u16 (and sometimes further null slots): zeros are fine
    if r.b.len() - r.p > 2 && r.b[r.p..].iter().any(|&x| x != 0) {
        return r.err(format!("{} unread bytes", r.b.len() - r.p));
    }
    Ok(())
}

fn run(
    b: &[u8],
    start: u32,
    pre: &HashMap<u32, &'static str>,
    legacy: bool,
    version: u32,
) -> (Archive, usize) {
    let mut r = Reader::new(b, start, pre.clone(), legacy);
    r.version = version;
    let error = read_top(&mut r, !legacy).err();
    let pos = r.p;
    let mut classes: Vec<(u32, String)> = r
        .classes
        .values()
        .map(|c| (c.index, c.name.clone()))
        .collect();
    classes.sort();
    (
        Archive {
            objects: r.objects,
            top: r.top,
            top_refs: r.top_refs,
            start,
            legacy,
            error,
            stopped_at: pos,
            classes,
            by_index: r.by_index,
        },
        pos,
    )
}
