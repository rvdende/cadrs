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

use crate::det::HashMap;
use std::fmt;

/// `CADRS_SW_PLAN_DEBUG=1` prints the step-over planner's decisions (each stop, the stretch
/// ends it tried and the one taken, index deltas changed), to stderr.
fn plan_debug() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CADRS_SW_PLAN_DEBUG").is_some())
}

/// `CADRS_SW_TRACE=1` prints every object as it is read (class, index, offsets), to stderr.
fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CADRS_SW_TRACE").is_some())
}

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
    /// Stretches stepped over: the archive indices they held and the classes defined in them.
    pub(crate) skipped_defs: Vec<(u32, u32, Vec<String>)>,
    /// The depth of the chain reader reading a rep chain flat, and the rep whose child it reads
    /// next ([`Reader::chain_object`]).
    pub(crate) chain_depth: Option<usize>,
    pub(crate) pending_child: Option<usize>,
    /// Lengths of blocks that vary between versions, as settled in this file (fitted length →
    /// this file's).
    pub(crate) flex: HashMap<usize, usize>,
    /// Reading the configuration archive (`Config-N`), whose classes lay out differently.
    pub(crate) config0: bool,
    /// The next node is the part document's own (its short form).
    pub(crate) part_node: bool,
    pub(crate) depth: usize,
    /// A display dimension's tail taken at its own length (no flex): 2016 angular dimensions.
    pub(crate) exact_tail: bool,
    /// Added to a display dimension's tail length taken exactly (2015 distance dimensions).
    pub(crate) tail_adjust: isize,
    top: Vec<u32>,
    top_refs: Vec<u32>,
    /// Top-level slots to step over when their read stops: slot → (resume at, indices skipped).
    plan: Vec<(usize, usize, u32)>,
    skipped: Vec<Skip>,
    failed_slot: Option<usize>,
    /// Each top-level object's partition mark, by the first feature-data record in its bytes.
    top_marks: HashMap<u32, u32>,
    /// The class index of the feature-data records (`moPMarkRecord_c`), named or inferred.
    pub(crate) mark_class: Option<u32>,
    /// Each top-level object's bytes (start, end), read or stepped over.
    top_spans: HashMap<u32, (usize, usize)>,
    /// Feature starts [`Self::skip_to_next_feature`] may not stop at (nested features, found
    /// by a read that ran out of slots), and where it did stop.
    pub(crate) forbid: Vec<usize>,
    jumps: Vec<usize>,
    /// Where each top-level slot read started (slot, byte).
    slot_starts: Vec<(usize, usize)>,
    /// How many trial reads were kept ([`Self::read_kept`]).
    kept: usize,
    /// Subtracted from a class tag's index while a trial read inside a stepped-over stretch
    /// runs: classes that were defined inside earlier stretches carry the index the reader had
    /// counted to there, short of the file's by the objects it couldn't count.
    pub(crate) class_shift: u32,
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
            classes: HashMap::default(),
            objects: Vec::new(),
            by_index: HashMap::default(),
            legacy,
            version: 0,
            rep_chains: false,
            pat_rep: false,
            surf_reps: None,
            node_no_state: false,
            flex: HashMap::default(),
            chain_depth: None,
            pending_child: None,
            skipped_defs: Vec::new(),
            config0: false,
            part_node: false,
            depth: 0,
            exact_tail: false,
            tail_adjust: 0,
            top: Vec::new(),
            top_refs: Vec::new(),
            plan: Vec::new(),
            skipped: Vec::new(),
            failed_slot: None,
            top_marks: HashMap::default(),
            mark_class: None,
            top_spans: HashMap::default(),
            forbid: Vec::new(),
            jumps: Vec::new(),
            slot_starts: Vec::new(),
            kept: 0,
            class_shift: 0,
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
    pub(crate) fn peek_u16_at(&self, at: usize) -> u16 {
        match self.b.get(at..at + 2) {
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
            } else if let Some(k) = self.unnamed_shifted() {
                // (in a shifted trial read, an archive class not named here: the role's)
                self.classes.insert(
                    k,
                    Class {
                        name: role.to_string(),
                        index: k,
                    },
                );
            }
        }
        self.object()
    }

    /// A class tag's index as the reader numbers it: less the trial read's shift, for the
    /// archive's own classes (not the preloaded ones).
    pub(crate) fn shifted(&self, k: u32) -> u32 {
        if self.class_shift > 0 && k >= self.start + self.class_shift {
            k - self.class_shift
        } else {
            k
        }
    }

    /// In a shifted trial read, the next tag's class when it is one of the archive's own that
    /// no definition read names (its index as the reader numbers it).
    pub(crate) fn unnamed_shifted(&self) -> Option<u32> {
        let t = self.peek_u16();
        let k = self.shifted(u32::from(t & 0x7fff));
        (self.class_shift > 0
            && t & 0x8000 != 0
            && t != 0xffff
            && k >= self.start
            && self.class_name(k).is_none())
        .then_some(k)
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
            let k = self.shifted(u32::from(tag & 0x7fff));
            match self.class_name(k) {
                Some(c) => class = c,
                None => return self.object_of_skipped_class(k, at),
            }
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
        if self.depth > 400 {
            return self.err("objects nested too deep");
        }
        if trace() {
            eprintln!(
                "{:indent$}> {class} #{index} @{at}",
                "",
                indent = self.depth * 2
            );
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
        if trace() {
            eprintln!(
                "{:indent$}< {class} #{index} {}",
                "",
                match &r {
                    Ok(()) => format!("end {}", self.p),
                    Err(e) => e.to_string(),
                },
                indent = self.depth * 2
            );
        }
        r?;
        self.objects[id].end = self.p;
        Ok(Val::Obj(index))
    }

    pub(crate) fn class_name(&self, k: u32) -> Option<String> {
        if let Some(c) = self.classes.get(&k) {
            return Some(c.name.clone());
        }
        if k < self.start {
            return self.pre.get(&k).map(|s| s.to_string());
        }
        None
    }

    /// Whether a new object starts at `at`: a class definition with a valid name, or a
    /// new-object tag of a class the reader knows (`null` also accepts a null object).
    pub(crate) fn object_starts_at(&self, at: usize, null: bool) -> bool {
        let Some(s) = self.b.get(at..at + 2) else {
            return false;
        };
        let t = u16::from_le_bytes([s[0], s[1]]);
        if t == 0 {
            return null;
        }
        if t == 0xffff {
            let Some(h) = self.b.get(at + 2..at + 6) else {
                return false;
            };
            let n = usize::from(u16::from_le_bytes([h[2], h[3]]));
            return h[1] == 0
                && (1..=64).contains(&n)
                && self.b.get(at + 6..at + 6 + n).is_some_and(|name| {
                    (name[0].is_ascii_alphabetic() || name[0] == b'_')
                        && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
                });
        }
        t & 0x8000 != 0
            && t != 0xffff
            && self
                .class_name(self.shifted(u32::from(t & 0x7fff)))
                .is_some()
    }

    /// The class of the object starting at `at` (a class definition or a new-object tag of a
    /// class the reader knows), if one does.
    pub(crate) fn class_at(&self, at: usize) -> Option<String> {
        if !self.object_starts_at(at, false) {
            return None;
        }
        let t = u16::from_le_bytes([self.b[at], self.b[at + 1]]);
        if t == 0xffff {
            let n = usize::from(u16::from_le_bytes([self.b[at + 4], self.b[at + 5]]));
            return Some(String::from_utf8_lossy(&self.b[at + 6..at + 6 + n]).into_owned());
        }
        self.class_name(self.shifted(u32::from(t & 0x7fff)))
    }

    /// A new object of class `k` that no definition read so far names. When `k` falls in the
    /// indices of a stretch the reader stepped over, its class is one of the classes defined in
    /// that stretch: each is tried, and the first that reads is kept.
    fn object_of_skipped_class(&mut self, k: u32, at: usize) -> Res<Val> {
        let names: Vec<String> = self
            .skipped_defs
            .iter()
            .filter(|(lo, hi, _)| (*lo..*hi).contains(&k))
            .flat_map(|(_, _, n)| n.iter().cloned())
            .filter(|n| !self.classes.values().any(|c| &c.name == n))
            .collect();
        for name in names {
            let cp = self.checkpoint();
            self.p = at;
            self.classes.insert(
                k,
                Class {
                    name: name.clone(),
                    index: k,
                },
            );
            match self.object() {
                Ok(v) if self.p > at => return Ok(v),
                _ => {
                    self.rollback(cp);
                    self.classes.remove(&k);
                }
            }
        }
        Err(ArchiveError::UnknownClass { index: k, at })
    }

    /// Steps over the rest of a top-level feature whose tail isn't decoded: to the next
    /// feature's start, within `max` bytes and with no class definition in between (so no
    /// object of a new class hides there).
    pub(crate) fn skip_to_next_feature(&mut self, max: usize) -> Res<()> {
        // (the lowest such index: the map's order is not fixed)
        let node = self
            .pre
            .iter()
            .filter(|(_, v)| **v == "@node" || **v == "moNodeName_c")
            .map(|(k, _)| *k)
            .min();
        let Some(node) = node else {
            return self.err("no feature-node class to find the next feature by");
        };
        let mut to = next_feature_start(self.b, self.p.saturating_sub(2), node);
        while let Some(t) = to.filter(|t| self.forbid.contains(t)) {
            to = next_feature_start(self.b, t + 1, node);
        }
        let to = to.filter(|&t| t >= self.p && t <= self.p + max);
        let end_of_stream = self.b.len().saturating_sub(self.p) <= 64
            && self.b[self.p..].iter().filter(|&&x| x != 0).count() <= 4;
        match to {
            Some(t) if class_defs(&self.b[self.p..t]).is_empty() => {
                self.p = t;
                self.jumps.push(t);
                Ok(())
            }
            // no feature follows at all, and no class is defined in the rest: it is this
            // (last) feature's tail
            None if next_feature_start(self.b, self.p, node).is_none()
                && class_defs(&self.b[self.p..]).is_empty() =>
            {
                self.p = self.b.len();
                Ok(())
            }
            _ if end_of_stream => {
                self.p = self.b.len();
                Ok(())
            }
            _ => self.err("no next feature in reach"),
        }
    }

    /// The dimension, or the reference where the chain leaves the objects read here (to a
    /// parameter of the configuration's archive).
    fn dimension_or_ref(&self, v: Option<&Val>) -> Result<crate::features::Dimension, Option<Val>> {
        let mut v = v.ok_or(None)?.clone();
        for _ in 0..6 {
            let o = self.get(v.index().ok_or(None)?).ok_or(Some(v.clone()))?;
            match o.class.as_str() {
                "moLengthParameter_c" | "moAngleParameter_c" | "moIntegerParameter_c" => {
                    let value = o
                        .f("value")
                        .or_else(|| o.u("value").map(|x| x as f64))
                        .ok_or(None)?;
                    let name = o
                        .obj("node")
                        .and_then(|n| self.get(n))
                        .and_then(|n| n.s("name"))
                        .unwrap_or("")
                        .to_string();
                    return Ok(crate::features::Dimension { name, value });
                }
                _ => {
                    v = ["handle", "dim", "param"]
                        .iter()
                        .find_map(|k| o.get(k))
                        .ok_or(None)?
                        .clone();
                }
            }
        }
        Err(None)
    }

    /// An extrude's end condition in `b[from..to]`, a stretch stepped over: an object of
    /// `moEndSpec_c` (by its definition, or its tag when the class is known) read and then
    /// rolled back. When its dimensions don't read, the 24 bytes it opens with alone.
    fn scan_end_spec(&mut self, from: usize, to: usize) -> Option<ScannedEnd> {
        const NAME: &str = "moEndSpec_c";
        let span = &self.b[from..to];
        // (object start, data start, the class index guessed for its tag)
        let mut starts: Vec<(usize, usize, Option<u32>)> = Vec::new();
        let mut i = 0;
        while let Some(q) = crate::container::find_at(span, NAME.as_bytes(), i) {
            i = q + 1;
            if q >= 6
                && span[q - 6] == 0xff
                && span[q - 5] == 0xff
                && usize::from(span[q - 2]) == NAME.len()
            {
                starts.push((from + q - 6, from + q + NAME.len(), None));
            }
        }
        let known = self
            .classes
            .values()
            .find(|c| c.name == NAME)
            .map(|c| c.index);
        // the class is known; or it was defined in a stretch stepped over, whose indices hold
        // its index: each is tried, and only an object that reads whole is kept
        let guesses: Vec<u32> = match known {
            Some(_) => Vec::new(),
            None => self
                .skipped_defs
                .iter()
                .filter(|(lo, hi, names)| hi - lo <= 2000 && names.iter().any(|n| n == NAME))
                .flat_map(|(lo, hi, _)| *lo..*hi)
                .filter(|k| !self.classes.contains_key(k))
                .collect(),
        };
        for (k, guess) in known
            .map(|k| (k, None))
            .into_iter()
            .chain(guesses.into_iter().map(|k| (k, Some(k))))
        {
            let tag = [(k & 0xff) as u8, 0x80 | (k >> 8) as u8];
            let mut i = 0;
            while let Some(q) = crate::container::find_at(span, &tag, i) {
                i = q + 1;
                starts.push((from + q, from + q + 2, guess));
            }
        }
        starts.sort_unstable();
        let plausible = |x: &[u8]| {
            let u = |a: usize| u16::from_le_bytes([x[a], x[a + 1]]);
            x.len() == 24 && u(16) <= 10 && u(20) <= 10 && x[10] <= 1 && x[2] <= 1
        };
        let mut fallback = None;
        for (start, data, guess) in starts {
            let Some(x0) = self.b.get(data..data + 24).map(<[u8]>::to_vec) else {
                continue;
            };
            if !plausible(&x0) {
                continue;
            }
            let cp = self.checkpoint();
            // everything else a read can change, so the read leaves no trace
            let saved = (
                self.classes.clone(),
                self.by_index.clone(),
                self.flex.clone(),
                (
                    self.rep_chains,
                    self.pat_rep,
                    self.surf_reps,
                    self.node_no_state,
                ),
                (
                    self.chain_depth,
                    self.pending_child,
                    self.part_node,
                    self.depth,
                ),
                (self.top_refs.clone(), self.top.len(), self.failed_slot),
            );
            if let Some(k) = guess {
                self.classes.insert(
                    k,
                    Class {
                        name: NAME.into(),
                        index: k,
                    },
                );
            }
            self.p = start;
            let read = self.object();
            let out = match &read {
                Ok(v) => v
                    .index()
                    .and_then(|i| self.get(i))
                    .filter(|o| o.class == NAME)
                    .map(|o| {
                        let (d, d2) = (o.get("dim").cloned(), o.get("dim2").cloned());
                        let (depth, depth_ref) = match self.dimension_or_ref(d.as_ref()) {
                            Ok(x) => (Some(x), None),
                            Err(r) => (None, r),
                        };
                        let (depth2, depth2_ref) = match self.dimension_or_ref(d2.as_ref()) {
                            Ok(x) => (Some(x), None),
                            Err(r) => (None, r),
                        };
                        ScannedEnd {
                            x0: x0.clone(),
                            depth,
                            depth2,
                            depth_ref,
                            depth2_ref,
                            from_type: None,
                        }
                    }),
                Err(_) => None,
            };
            self.rollback(cp);
            let (classes, by_index, flex, a, b, c) = saved;
            self.classes = classes;
            self.by_index = by_index;
            self.flex = flex;
            (
                self.rep_chains,
                self.pat_rep,
                self.surf_reps,
                self.node_no_state,
            ) = a;
            (
                self.chain_depth,
                self.pending_child,
                self.part_node,
                self.depth,
            ) = b;
            self.top_refs = c.0;
            self.top.truncate(c.1);
            self.failed_slot = c.2;
            match out {
                Some(e) if (e.depth.is_some() || e.depth_ref.is_some()) => {
                    fallback = Some(e);
                    break;
                }
                Some(e) => fallback = fallback.or(Some(e)),
                None if guess.is_some() => {}
                None => {
                    fallback = fallback.or(Some(ScannedEnd {
                        x0,
                        depth: None,
                        depth2: None,
                        depth_ref: None,
                        depth2_ref: None,
                        from_type: None,
                    }))
                }
            }
        }
        let from_type = self.first_u32_of(from, to, "moFromEndSpec_c");
        fallback.map(|e| ScannedEnd { from_type, ..e })
    }

    /// The u32 an object of class `name` opens with, for its first object in `b[from..to]`
    /// (by definition, or by tag when the class is known).
    fn first_u32_of(&self, from: usize, to: usize, name: &str) -> Option<u32> {
        let span = &self.b[from..to];
        let mut at = Vec::new();
        if let Some(q) = crate::container::find_at(span, name.as_bytes(), 0)
            && q >= 6
            && span[q - 6] == 0xff
            && span[q - 5] == 0xff
        {
            at.push(from + q + name.len());
        }
        if let Some(k) = self
            .classes
            .values()
            .find(|c| c.name == name)
            .map(|c| c.index)
        {
            let tag = [(k & 0xff) as u8, 0x80 | (k >> 8) as u8];
            if let Some(q) = crate::container::find_at(span, &tag, 0) {
                at.push(from + q + 2);
            }
        }
        at.into_iter()
            .min()
            .and_then(|a| self.b.get(a..a + 4))
            .map(|x| u32::from_le_bytes(x.try_into().unwrap()))
    }

    /// The mark of the first feature-data record (`moPMarkRecord_c`) in `b[from..to]`: its tag
    /// (a class pre-loaded from `Config-N`), u32 mark, 44 bytes (mostly zeros), entries.
    fn scan_mark(&self, from: usize, to: usize) -> Option<u32> {
        self.scan_mark_at(from, to).map(|(m, _, _)| m)
    }

    /// [`Self::scan_mark`], with where the record starts and its class index.
    fn scan_mark_at(&self, from: usize, to: usize) -> Option<(u32, usize, u32)> {
        // named while reading (an owner reads its record as one), else inferred
        let k = self
            .pre
            .iter()
            .filter(|(_, v)| **v == "moPMarkRecord_c")
            .map(|(k, _)| *k)
            .min()
            .or(self.mark_class)?;
        let tag = [(k & 0xff) as u8, 0x80 | (k >> 8) as u8];
        let span = &self.b[from..to.min(self.b.len())];
        let u32_at = |a: usize| {
            span.get(a..a + 4)
                .map(|x| u32::from_le_bytes(x.try_into().unwrap()))
        };
        let mut i = 0;
        while let Some(q) = crate::container::find_at(span, &tag, i) {
            i = q + 1;
            let (Some(mark), Some(mid)) = (u32_at(q + 2), span.get(q + 6..q + 50)) else {
                break;
            };
            // the 44 bytes after the mark are zeros but for a few (a fillet's, a chamfer's)
            if (1..1_000_000).contains(&mark) && mid.iter().filter(|&&x| x != 0).count() <= 12 {
                return Some((mark, from + q, k));
            }
        }
        None
    }

    /// Reads one object at `at` on trial and keeps what it read: the reader is put back as it
    /// was, and the objects read are added under indices of their own (from `0x7e00_0000`, so
    /// no later read can take them), references among them rewritten. Returns the object.
    fn read_kept(&mut self, at: usize) -> Option<Val> {
        let first = self.objects.len();
        let next = self.next;
        let (val, objects) = self.speculate(|r| {
            r.p = at;
            let v = r.object().ok()?;
            Some((v, r.objects[first..].to_vec()))
        })?;
        let base = 0x7e00_0000 + self.kept as u32 * 0x1_0000;
        self.kept += 1;
        let remap = |v: &Val| -> Val {
            fn walk(v: &Val, next: u32, base: u32) -> Val {
                match v {
                    Val::Obj(i) if *i >= next => Val::Obj(base + (i - next)),
                    Val::Ref(i) if *i >= next => Val::Ref(base + (i - next)),
                    Val::List(l) => Val::List(l.iter().map(|x| walk(x, next, base)).collect()),
                    x => x.clone(),
                }
            }
            walk(v, next, base)
        };
        for mut o in objects {
            if o.index < next {
                continue;
            }
            o.index = base + (o.index - next);
            for f in &mut o.fields {
                f.1 = remap(&f.1);
            }
            let id = self.objects.len();
            self.by_index.insert(o.index, id);
            self.objects.push(o);
        }
        Some(remap(&val))
    }

    /// A line reference (`moLineRef_w`, a pattern's direction) in a stretch stepped over,
    /// kept: its entity a model edge (`moCompEdge_c`), read with the class-index shift that
    /// names it so (the stretch's class tags can be ahead of the reader's count).
    fn read_line_ref(&mut self, at: usize) -> Option<Val> {
        // the entity's tag, after the reference's own class definition or tag
        let t = u16::from_le_bytes(self.b.get(at..at + 2)?.try_into().ok()?);
        let ent = if t == 0xffff {
            at + 6
                + usize::from(u16::from_le_bytes(
                    self.b.get(at + 4..at + 6)?.try_into().ok()?,
                ))
        } else {
            at + 2
        };
        let e = u16::from_le_bytes(self.b.get(ent..ent + 2)?.try_into().ok()?);
        if e & 0x8000 == 0 || e == 0xffff {
            return None;
        }
        let k = u32::from(e & 0x7fff);
        let shift = (0..=k.min(400))
            .find(|&d| self.class_name(k - d).is_some_and(|c| c == "moCompEdge_c"))?;
        self.class_shift = shift;
        let v = self.read_kept(at);
        self.class_shift = 0;
        let v = v?;
        // (kept only when its entity read as the edge)
        let ok = match &v {
            Val::Obj(i) => self
                .get(*i)
                .and_then(|o| o.get("ent").cloned())
                .is_some_and(|x| self.class_of(&x) == Some("moCompEdge_c")),
            _ => false,
        };
        ok.then_some(v)
    }

    /// Runs `f` and then puts the reader back exactly as it was (position, objects, classes
    /// and every piece of reading context), so a trial read leaves no trace.
    fn speculate<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let cp = self.checkpoint();
        let saved = (
            self.classes.clone(),
            self.by_index.clone(),
            self.flex.clone(),
            (
                self.rep_chains,
                self.pat_rep,
                self.surf_reps,
                self.node_no_state,
            ),
            (
                self.chain_depth,
                self.pending_child,
                self.part_node,
                self.depth,
            ),
            (self.top_refs.clone(), self.top.len(), self.failed_slot),
        );
        let out = f(self);
        self.rollback(cp);
        let (classes, by_index, flex, a, b, c) = saved;
        self.classes = classes;
        self.by_index = by_index;
        self.flex = flex;
        (
            self.rep_chains,
            self.pat_rep,
            self.surf_reps,
            self.node_no_state,
        ) = a;
        (
            self.chain_depth,
            self.pending_child,
            self.part_node,
            self.depth,
        ) = b;
        self.top_refs = c.0;
        self.top.truncate(c.1);
        self.failed_slot = c.2;
        out
    }

    /// The features a pattern or mirror stepped over patterns: after its feature-data record
    /// (found by [`Self::scan_mark_at`]) comes the list of the features, read on trial and
    /// resolved to their feature ids (the objects read before it).
    fn scan_pattern_features(&mut self, from: usize, to: usize) -> (Vec<u32>, Option<usize>) {
        let Some((_, q, k)) = self.scan_mark_at(from, to) else {
            return (Vec::new(), None);
        };
        let oblist = self
            .pre
            .iter()
            .filter(|(_, v)| **v == "@oblist")
            .map(|(k, _)| *k)
            .min();
        // the list's count from the bytes: a record without entries is 68 bytes (tag, mark,
        // 44 bytes, u32 0, 14 bytes), then the list's tag and a u16 count
        let raw_count = {
            let b = self.b;
            let u32_at = |a: usize| {
                b.get(a..a + 4)
                    .map(|x| u32::from_le_bytes(x.try_into().unwrap()))
            };
            let u16_at = |a: usize| b.get(a..a + 2).map(|x| u16::from_le_bytes([x[0], x[1]]));
            // the list's tag: a new object (its class pre-loaded); its items references
            let l = q + 68;
            let new_object = u16_at(l).is_some_and(|t| t & 0x8000 != 0 && t != 0xffff);
            (u32_at(q + 50) == Some(0) && new_object)
                .then(|| u16_at(l + 2))
                .flatten()
                .map(usize::from)
                .filter(|&n| {
                    n < 1000
                        && (0..n).all(|i| {
                            u16_at(l + 4 + 2 * i).is_some_and(|x| x & 0x8000 == 0 && x != 0)
                        })
                })
        };
        if oblist.is_none() {
            return (Vec::new(), raw_count);
        }
        self.speculate(|r| {
            r.pre.insert(k, "moPMarkRecord_c");
            r.p = q;
            if r.object_as("moPMarkRecord_c").is_err() {
                return (Vec::new(), raw_count);
            }
            let Ok(list) = r.object_as("@oblist") else {
                return (Vec::new(), raw_count);
            };
            let items: Vec<u32> = list
                .index()
                .and_then(|i| r.get(i))
                .map(|l| l.list("items").iter().filter_map(Val::index).collect())
                .unwrap_or_default();
            let n = items.len();
            let ids: Vec<u32> = items
                .into_iter()
                .filter_map(|i| r.get(i).and_then(|o| o.u("id")).map(|x| x as u32))
                .collect();
            (if ids.len() == n { ids } else { Vec::new() }, Some(n))
        })
    }

    /// A revolve stepped over: from its feature-data record on, read on trial (the record, 9
    /// bytes, a list, 8 bytes, the axis, the end condition): the axis (a sketch entity of
    /// another sketch) and the end condition's bytes and angles.
    fn scan_revolve(&mut self, from: usize, to: usize) -> Option<ScannedRevolve> {
        // what the axis and end condition give
        let finish = |r: &Self, axis: Option<Val>, end: Option<Val>| {
            let axis = axis
                .and_then(|a| a.index())
                .and_then(|i| r.get(i))
                .and_then(|a| a.get("ent").cloned())
                .and_then(|e| r.sketch_entity_ref(&e));
            let end = end
                .and_then(|e| e.index())
                .and_then(|i| r.get(i))
                .filter(|o| o.class == "moRevEndSpec_c");
            let (x0, d, d2) = match end {
                Some(o) => (
                    o.get("x0")
                        .map(|x| x.as_bytes().to_vec())
                        .unwrap_or_default(),
                    o.get("dim").cloned(),
                    o.get("dim2").cloned(),
                ),
                None => (Vec::new(), None, None),
            };
            ScannedRevolve {
                axis,
                end_raw: x0,
                angle: d.and_then(|d| r.dimension_or_ref(Some(&d)).ok()),
                angle2: d2.and_then(|d| r.dimension_or_ref(Some(&d)).ok()),
            }
        };
        let by_record = self.scan_mark_at(from, to).and_then(|(_, q, k)| {
            self.speculate(|r| {
                r.pre.insert(k, "moPMarkRecord_c");
                r.p = q;
                r.object_as("moPMarkRecord_c").ok()?;
                r.skip(9).ok()?;
                r.object().ok()?;
                r.skip(8).ok()?;
                let axis = r.object().ok()?;
                let end = r.object().ok();
                Some(finish(r, Some(axis), end))
            })
        });
        if by_record.as_ref().is_some_and(|s| s.axis.is_some()) {
            return by_record;
        }
        // (a revolve whose record wasn't found, or read: one written after its sketch and a
        // cosmetic thread, in a stream that defines the record's class only there) the first
        // line reference that the end condition follows, at once or after up to 8 zero bytes
        // (4 in a 2024 part)
        let end_after = |r: &Self, p: usize| {
            (0..=8usize).step_by(2).find(|&g| {
                r.b.get(p..p + g).is_some_and(|z| z.iter().all(|&x| x == 0))
                    && r.class_at(p + g).is_some_and(|c| c == "moRevEndSpec_c")
            })
        };
        let at = (from..to.min(self.b.len())).find_map(|p| {
            if !self.class_at(p).is_some_and(|c| c == "moLineRef_w") {
                return None;
            }
            self.speculate(|r| {
                r.p = p;
                r.object().ok()?;
                end_after(r, r.p).map(|g| (p, g))
            })
        });
        match at {
            Some((p, g)) => self.speculate(|r| {
                r.p = p;
                let axis = r.object().ok()?;
                r.skip(g).ok()?;
                let end = r.object().ok();
                Some(finish(r, Some(axis), end))
            }),
            None => by_record,
        }
    }

    /// A split line's face references in a stretch stepped over: after its feature-data
    /// record, u32 n and n faces (the faces it makes, each named by a split-line rep), then
    /// u16 n and the n references (the faces split), each kept. The stretch's class tags can
    /// be ahead of the reader's count: read with the shift that names its first face's class.
    fn scan_split_faces(&mut self, from: usize, to: usize) -> Vec<Val> {
        let Some((_, q, k)) = self.scan_mark_at(from, to) else {
            return Vec::new();
        };
        let read = |r: &mut Self| -> Option<(Vec<usize>, Option<u32>)> {
            r.pre.insert(k, "moPMarkRecord_c");
            r.p = q;
            r.object_as("moPMarkRecord_c").ok()?;
            let n = r.u32().ok()?;
            // the first face's tag: the shift that names it a face
            let t = u32::from(r.peek_u16() & 0x7fff);
            let shift = (0..=t.min(400)).find(|&d| {
                r.class_name(t - d).is_some_and(|c| {
                    matches!(
                        c.as_str(),
                        "moFaceRef_c" | "moCompFace_c" | "moPLineSurfIdRep_c"
                    )
                })
            });
            r.class_shift = shift.unwrap_or(0);
            r.objects_n(n).ok()?;
            let n = r.u16().ok()?;
            let mut at = Vec::new();
            for _ in 0..n {
                at.push(r.p);
                r.object().ok()?;
            }
            Some((at, shift))
        };
        let got = self.speculate(|r| {
            let v = read(r);
            r.class_shift = 0;
            v
        });
        let Some((starts, shift)) = got else {
            return Vec::new();
        };
        self.class_shift = shift.unwrap_or(0);
        let kept = starts
            .into_iter()
            .filter_map(|p| self.read_kept(p))
            .collect();
        self.class_shift = 0;
        kept
    }

    /// A sketch entity of another sketch, by its component (`moCompSketchEntHandle_c`: the
    /// feature, its stamp, the entity's handle), as the feature tree reads it.
    fn sketch_entity_ref(&self, v: &Val) -> Option<crate::features::External> {
        use crate::features::{External, FeatureRef, SkEntity};
        let ent = self.get(v.index()?)?;
        if ent.class != "moCompSketchEntHandle_c" {
            return Some(External::Other {
                class: ent.class.clone(),
            });
        }
        let feature = FeatureRef {
            id: ent.u("feature")? as u32,
            stamp: ent.u("stamp").unwrap_or(0) as u32,
        };
        let entity = ent
            .get("handle")
            .and_then(|h| h.index())
            .and_then(|i| self.get(i))
            .and_then(|h| {
                let id = h.u("id")?;
                Some(match h.class.as_str() {
                    "sgPointHandle" => SkEntity::Point(id as usize),
                    "sgLineHandle" => SkEntity::Line(id as usize),
                    "sgArcHandle" => SkEntity::Arc(id as usize),
                    _ => SkEntity::Other(id as u32),
                })
            });
        Some(External::SketchEntity {
            feature,
            entity,
            name: None,
        })
    }

    /// The reader's position and counts, to try a reading and undo it ([`Self::rollback`]).
    pub(crate) fn checkpoint(&self) -> (usize, u32, usize, HashMap<u32, &'static str>) {
        (self.p, self.next, self.objects.len(), self.pre.clone())
    }

    pub(crate) fn rollback(&mut self, c: (usize, u32, usize, HashMap<u32, &'static str>)) {
        let (p, next, n, pre) = c;
        self.p = p;
        self.next = next;
        self.objects.truncate(n);
        // (objects added under indices of their own, placeholders and kept trial reads, stay)
        self.by_index.retain(|k, _| *k < next || *k >= 0x7e00_0000);
        self.classes.retain(|k, _| *k < next);
        self.pre = pre;
    }

    /// The index of a pre-loaded class a new-object tag at the reader's position names, when
    /// that class has no name yet.
    pub(crate) fn unnamed_preloaded(&self) -> Option<u32> {
        let t = self.peek_u16();
        let k = u32::from(t & 0x7fff);
        (t & 0x8000 != 0 && t != 0xffff && k < self.start && self.class_name(k).is_none())
            .then_some(k)
    }

    /// Skips a block whose length varies between versions: the first of `lens` (the file's own
    /// version's first) after which an object starts; the first length when none fits.
    pub(crate) fn skip_before_object(&mut self, lens: &[usize], null: bool) -> Res<usize> {
        let n = lens
            .iter()
            .copied()
            .find(|&n| self.object_starts_at(self.p + n, null))
            .unwrap_or(lens[0]);
        self.skip(n)?;
        Ok(n)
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
    /// Top-level features stepped over (their reads stopped; the read went on after them).
    pub skipped: Vec<Skip>,
    /// The top-level slot whose read stopped, when [`Self::error`] is inside one.
    pub failed_slot: Option<usize>,
    /// Each top-level object's partition mark, found by the first feature-data record
    /// (`moPMarkRecord_c`) in its bytes, read or stepped over.
    pub top_marks: HashMap<u32, u32>,
    /// Each top-level object's bytes in the stream (start, end), read or stepped over.
    pub top_spans: HashMap<u32, (usize, usize)>,
    /// Where reads of undecoded tails jumped to the next feature.
    pub(crate) jumps: Vec<usize>,
    /// Where each top-level slot read started (slot, byte).
    pub(crate) slot_starts: Vec<(usize, usize)>,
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
pub fn read_resolved_features_with(
    b: &[u8],
    version: u32,
    config: Option<&crate::config0::Config0>,
) -> Archive {
    let modern = b.len() >= 4 && u16::from_le_bytes([b[2], b[3]]) != 0xffff;
    let mut pre: HashMap<u32, &'static str> = HashMap::default();
    // only a configuration archive read to the end (or stopping late, its classes defined
    // before: modern streams only, whose own first index is stated): after a misread its
    // indices drift
    if let Some(c) = config.filter(|c| c.complete || (c.reliable && modern)) {
        for (k, name) in &c.classes {
            pre.insert(*k, crate::config0::class_name(name));
        }
    }
    pre.extend(preloaded_roles(b));
    let run = |start: u32, legacy: bool| run(b, start, &pre, legacy, version);
    if modern {
        let start = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        return read_with_skips(b, start, &pre, false, version);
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
    match best {
        Some((a, _)) if !a.complete() => read_with_skips(b, a.start, &pre, true, version),
        Some((a, _)) => a,
        None => first,
    }
}

/// `Config-0`'s classes that appear here, found by role: the tag right after the first
/// `moCommentsFolder_c` definition is a new feature node, the one after `moCompFeature_c` a new
/// component, and 37 bytes after `sgPointHandle` an object list.
fn preloaded_roles(b: &[u8]) -> HashMap<u32, &'static str> {
    let mut pre = HashMap::default();
    let mut role = |name: &str, off: usize, label: &'static str| {
        if let Some(i) = crate::container::find(b, name.as_bytes(), 0) {
            let at = i + name.len() + off;
            if let Some(s) = b.get(at..at + 2) {
                let w = u16::from_le_bytes([s[0], s[1]]);
                // (a list's tag is followed by a plausible count)
                let list_ok = label != "@oblist"
                    || b.get(at + 2..at + 4)
                        .is_some_and(|c| u16::from_le_bytes([c[0], c[1]]) < 10_000);
                if w & 0x8000 != 0 && w != 0xffff && list_ok {
                    pre.insert(u32::from(w & 0x7fff), label);
                    return true;
                }
            }
        }
        false
    };
    role("moCommentsFolder_c", 0, "@node");
    role("moCompFeature_c", 0, "@comp");
    // (24 bytes after it in 2016 parts)
    if !role("sgPointHandle", 37, "@oblist") {
        role("sgPointHandle", 24, "@oblist");
    }
    pre
}

/// The class index of the feature-data records (`moPMarkRecord_c`, a class pre-loaded from
/// `Config-N`): named by `pre`, else the pre-loaded index (below `start`) whose objects look
/// like records (a mark from 1, then 44 bytes, mostly zeros) and whose marks rise through the
/// stream, at least two of them and nine in ten rising.
fn mark_class(b: &[u8], start: u32, pre: &HashMap<u32, &'static str>) -> Option<u32> {
    if let Some(k) = pre
        .iter()
        .filter(|(_, v)| **v == "moPMarkRecord_c")
        .map(|(k, _)| *k)
        .min()
    {
        return Some(k);
    }
    let mut seen: HashMap<u32, Vec<u32>> = HashMap::default();
    for q in 0..b.len().saturating_sub(50) {
        let w = u16::from_le_bytes([b[q], b[q + 1]]);
        if w & 0x8000 == 0 || w == 0xffff {
            continue;
        }
        let k = u32::from(w & 0x7fff);
        if k == 0 || k >= start {
            continue;
        }
        let mark = u32::from_le_bytes(b[q + 2..q + 6].try_into().unwrap());
        let zeros = b[q + 6..q + 50].iter().filter(|&&x| x == 0).count();
        if (1..1_000_000).contains(&mark) && zeros >= 32 {
            seen.entry(k).or_default().push(mark);
        }
    }
    seen.into_iter()
        .filter(|(_, m)| {
            let rising = m.windows(2).filter(|w| w[1] > w[0]).count();
            m.len() >= 2 && rising * 10 >= (m.len() - 1) * 9
        })
        .max_by_key(|(_, m)| m.len())
        .map(|(k, _)| k)
}

impl Reader<'_> {
    /// Steps over the stretch a plan gives after slot `slot` (its end past where the read is),
    /// its indices counted, its class definitions noted.
    fn step_planned(&mut self, slot: usize) {
        // (never over a feature: where one starts in the stretch, the read goes on to it)
        let node = self
            .pre
            .iter()
            .filter(|(_, v)| **v == "@node")
            .map(|(k, _)| *k)
            .min();
        if let Some(&(_, to, delta)) = self.plan.iter().find(|p| p.0 == slot)
            && to > self.p
            && !node.is_some_and(|n| {
                self.p >= 2 && next_feature_start(self.b, self.p - 2, n).is_some_and(|q| q < to)
            })
        {
            let names = class_defs(&self.b[self.p..to]);
            self.skipped_defs
                .push((self.next, self.next + delta, names));
            self.p = to;
            self.next += delta;
        }
    }
}

fn read_top(r: &mut Reader, modern: bool) -> Res<()> {
    if modern {
        r.p = 4;
    }
    r.mark_class = mark_class(r.b, r.start, &r.pre);
    let n = r.u16()?;
    // (a 2012-2014 stream's count covers only its first slots: the rest follow while objects
    // do)
    let mid = !modern && (5000..8000).contains(&r.version);
    for slot in 0.. {
        if r.p >= r.b.len() {
            break;
        }
        // (past the count, also where a feature plainly starts next: a slot a step-over took
        // for a nested feature's left the count one short)
        let feature_next = r
            .pre
            .iter()
            .filter(|(_, v)| **v == "@node")
            .map(|(k, _)| *k)
            .min()
            .is_some_and(|node| next_feature_start(r.b, r.p, node) == Some(r.p));
        if slot >= n as usize && !(mid && r.object_starts_at(r.p, false)) && !feature_next {
            break;
        }
        let at = r.p;
        r.slot_starts.push((slot, at));
        let first = r.objects.len();
        let read = r.object();
        if let Err(e) = &read {
            // a feature that stopped partway is still listed, with what was read of it
            let partial = r.objects.get(first).map(|o| {
                (
                    o.index,
                    o.class.clone(),
                    o.s("name").unwrap_or("").to_string(),
                )
            });
            if let Some((index, _, _)) = &partial {
                r.top.push(*index);
            }
            if let Some(&(_, to, delta)) = r.plan.iter().find(|p| p.0 == slot) {
                let (index, class, mut name) = partial.unwrap_or((0, String::new(), String::new()));
                // a read that stopped before the node's name: the first string in the
                // feature's opening bytes (its node's name)
                if name.is_empty() {
                    let head = &r.b[at..to.min(at + 96)];
                    if let Some(q) = crate::container::find_at(head, &[0xff, 0xfe, 0xff], 0)
                        && let Some((s, _)) = crate::equations::counted_string(r.b, at + q)
                    {
                        name = s;
                    }
                }
                // a feature whose read stopped at its first tag (its class unknown) but whose
                // name was found: listed all the same, as an object of no class with its name
                // (the tree types it by KeyWords)
                let mut index = index;
                if index == 0 && !name.is_empty() {
                    index = 0x7f00_0000 + r.skipped.len() as u32;
                    let id = r.objects.len();
                    r.objects.push(Obj {
                        class: String::new(),
                        index,
                        at,
                        end: to,
                        fields: vec![("name", Val::S(name.clone()))],
                    });
                    r.by_index.insert(index, id);
                    r.top.push(index);
                }
                r.skipped.push(Skip {
                    slot,
                    index,
                    class,
                    name,
                    error: e.clone(),
                    from: at,
                    to,
                    delta,
                    resumed: 0,
                    sketch: None,
                    extrude_end: None,
                    mark: None,
                    plane: None,
                    axis: None,
                    pattern_features: Vec::new(),
                    pattern_count: None,
                    plane_ref: None,
                    plane_obj: None,
                    direction_obj: None,
                    revolve: None,
                    own_scan: None,
                    inner: Vec::new(),
                    faces_obj: Vec::new(),
                    curve_obj: None,
                    circle_obj: None,
                });
                // a sweep's path (its curve reference) and circle (a model edge)
                if r.skipped
                    .last()
                    .is_some_and(|k| matches!(k.class.as_str(), "moSweep_c" | "moSweepCut_c" | ""))
                {
                    let first_of = |r: &Reader, name: &str| {
                        (at..to).find(|&p| r.class_at(p).is_some_and(|c| c == name))
                    };
                    let path = first_of(r, "moGeneralCurveRef_w").and_then(|q| r.read_kept(q));
                    let circle = first_of(r, "moCircleRef_w")
                        .and_then(|q| r.read_line_ref(q).or_else(|| r.read_kept(q)));
                    if let Some(k) = r.skipped.last_mut() {
                        k.curve_obj = path;
                        k.circle_obj = circle;
                    }
                }
                if r.skipped.last().is_some_and(|k| k.class == "moPLine_c") {
                    let faces = r.scan_split_faces(at, to);
                    if let Some(k) = r.skipped.last_mut() {
                        k.faces_obj = faces;
                    }
                }
                if r.skipped
                    .last()
                    .is_some_and(|k| matches!(k.class.as_str(), "moRevolution_c" | "moRevCut_c"))
                {
                    let rv = r.scan_revolve(at, to);
                    if let Some(k) = r.skipped.last_mut() {
                        k.revolve = rv;
                    }
                }
                if r.skipped.last().is_some_and(|k| {
                    matches!(
                        k.class.as_str(),
                        "moCirPattern_c" | "moLPattern_c" | "moMirrorPattern_c" | ""
                    )
                }) {
                    let (fs, n) = r.scan_pattern_features(at, to);
                    let planes: Vec<u32> = r
                        .top
                        .iter()
                        .filter_map(|&i| r.get(i))
                        .filter(|o| o.class == "moRefPlane_c")
                        .filter_map(|o| o.u("id").map(|x| x as u32))
                        .collect();
                    let plane = crate::sketch_scan::scan_plane_ref(&r.b[at..to], &planes);
                    // a mirror's plane component: the first after its feature-data record
                    let pattern = r.skipped.last().is_some_and(|k| k.class == "moLPattern_c");
                    let first_of = |r: &Reader, from: usize, names: &[&str]| {
                        (from..to)
                            .find(|&p| r.class_at(p).is_some_and(|c| names.contains(&c.as_str())))
                    };
                    let record = r.scan_mark_at(at, to).map(|(_, q, _)| q);
                    let plane_obj = if pattern {
                        None
                    } else {
                        record
                            .and_then(|q| first_of(r, q, &["moCompRefPlane_c", "moCompFace_c"]))
                            .and_then(|start| r.read_kept(start))
                    };
                    // a linear pattern's first direction: its line reference (a model edge or a
                    // sketch line)
                    let direction_obj = if pattern {
                        first_of(r, at, &["moLineRef_w"]).and_then(|start| r.read_line_ref(start))
                    } else {
                        None
                    };
                    if let Some(k) = r.skipped.last_mut() {
                        k.pattern_features = fs;
                        k.pattern_count = n;
                        k.plane_ref = plane;
                        k.plane_obj = plane_obj;
                        k.direction_obj = direction_obj;
                    }
                }
                if r.skipped.last().is_some_and(|k| k.class == "moRefAxis_c") {
                    let span = &r.b[at..to];
                    let how = class_defs(span)
                        .into_iter()
                        .find(|n| {
                            n.ends_with("AxisData_c") || n.contains("Axis") && n != "moRefAxis_c"
                        })
                        .unwrap_or_default();
                    let axis = crate::sketch_scan::scan_axis(span).map(|(s, e, d)| (s, e, d, how));
                    if let Some(k) = r.skipped.last_mut() {
                        k.axis = axis;
                    }
                }
                if r.skipped.last().is_some_and(|k| k.class == "moRefPlane_c") {
                    let p = crate::sketch_scan::scan_plane(&r.b[at..to]);
                    if let Some(k) = r.skipped.last_mut() {
                        k.plane = p;
                    }
                }
                if index != 0 {
                    r.top_spans.insert(index, (at, to));
                }
                let mark = r.scan_mark(at, to);
                if let Some(k) = r.skipped.last_mut() {
                    k.mark = mark;
                }
                if r.skipped.last().is_some_and(|k| {
                    // (also a feature whose class wasn't read: KeyWords may say it's one)
                    matches!(
                        k.class.as_str(),
                        "moExtrusion_c" | "moICE_c" | "moCut_c" | ""
                    )
                }) {
                    let end = r.scan_end_spec(at, to);
                    if let Some(k) = r.skipped.last_mut() {
                        k.extrude_end = end;
                    }
                }
                {
                    let planes: Vec<u32> = r
                        .top
                        .iter()
                        .filter_map(|&i| r.get(i))
                        .filter(|o| o.class == "moRefPlane_c")
                        .filter_map(|o| o.u("id").map(|x| x as u32))
                        .collect();
                    let tag = |n: &str| {
                        r.classes
                            .values()
                            .filter(|c| c.name == n)
                            .map(|c| c.index)
                            .min()
                    };
                    let tags = crate::sketch_scan::ClassTags {
                        comp_ref_plane: tag("moCompRefPlane_c"),
                        face_ref_pln_data: tag("moFaceRefPlnData_c"),
                    };
                    // the features starting inside the stretch
                    let node = r
                        .pre
                        .iter()
                        .filter(|(_, v)| **v == "@node")
                        .map(|(k, _)| *k)
                        .min();
                    let mut starts = Vec::new();
                    if let Some(node) = node {
                        let mut p = at + 2;
                        while let Some(q) = next_feature_start(r.b, p, node).filter(|&q| q < to) {
                            starts.push(q);
                            p = q + 1;
                        }
                    }
                    let mut inner = Vec::new();
                    for (j, &q) in starts.iter().enumerate() {
                        let e = starts.get(j + 1).copied().unwrap_or(to);
                        let head = &r.b[q..e.min(q + 96)];
                        let Some(name) = crate::container::find_at(head, &[0xff, 0xfe, 0xff], 0)
                            .and_then(|h| crate::equations::counted_string(r.b, q + h))
                            .map(|(n, _)| n)
                            .filter(|n| !n.is_empty())
                        else {
                            continue;
                        };
                        let sketch = crate::sketch_scan::scan_sketch(&r.b[q..e], &planes, &tags);
                        inner.push(InnerFeature {
                            from: q,
                            to: e,
                            name,
                            sketch,
                        });
                    }
                    let own_end = starts.first().copied().unwrap_or(to);
                    let profile = r.skipped.last().is_some_and(|k| {
                        k.class == "moProfileFeature_c" || k.class == "mo3DProfileFeature_c"
                    });
                    let scanned = crate::sketch_scan::scan_sketch(
                        &r.b[at..if profile { to } else { own_end }],
                        &planes,
                        &tags,
                    );
                    if let Some(k) = r.skipped.last_mut() {
                        if profile {
                            k.sketch = Some(scanned);
                        } else {
                            k.own_scan = Some(scanned);
                        }
                        k.inner = inner;
                    }
                }
                let stop = match e {
                    ArchiveError::UnknownClass { at, .. }
                    | ArchiveError::NoReader { at, .. }
                    | ArchiveError::Other { at, .. }
                    | ArchiveError::TopRef { at, .. } => *at,
                };
                let names = class_defs(&r.b[stop.min(to)..to]);
                r.skipped_defs.push((r.next, r.next + delta, names));
                r.p = to;
                r.next += delta;
                if let Some(sk) = r.skipped.last_mut() {
                    sk.resumed = r.next;
                }
                continue;
            }
            r.failed_slot = Some(slot);
        }
        match read? {
            Val::Obj(i) => {
                r.top.push(i);
                r.top_spans.insert(i, (at, r.p));
                if let Some(m) = r.scan_mark(at, r.p) {
                    r.top_marks.insert(i, m);
                }
                // a planned step over a slot that read: what follows it up to the plan's end
                // (a feature written nested in it) is stepped over, its indices counted
                if let Some(&(_, to, delta)) = r.plan.iter().find(|p| p.0 == slot)
                    && to > r.p
                {
                    let from = r.p;
                    let names = class_defs(&r.b[from..to]);
                    r.skipped_defs.push((r.next, r.next + delta, names));
                    // the nested feature (a class definition and its node's name at the
                    // stretch's start): listed after the one it is written in, as a feature
                    // stepped over, its class and name as written
                    let class = (r.peek_u16_at(from) == 0xffff)
                        .then(|| {
                            let n = usize::from(r.peek_u16_at(from + 4));
                            String::from_utf8(r.b.get(from + 6..from + 6 + n)?.to_vec()).ok()
                        })
                        .flatten();
                    let name = crate::container::find_at(
                        &r.b[from..to.min(from + 96)],
                        &[0xff, 0xfe, 0xff],
                        0,
                    )
                    .and_then(|h| crate::equations::counted_string(r.b, from + h))
                    .map(|(n, _)| n)
                    .filter(|n| !n.is_empty());
                    if let (Some(class), Some(name)) = (class, name) {
                        let index = 0x7f00_0000 + r.skipped.len() as u32;
                        let id = r.objects.len();
                        r.objects.push(Obj {
                            class: class.clone(),
                            index,
                            at: from,
                            end: to,
                            fields: vec![("name", Val::S(name.clone()))],
                        });
                        r.by_index.insert(index, id);
                        r.top.push(index);
                        r.top_spans.insert(index, (from, to));
                        let mark = r.scan_mark(from, to);
                        r.skipped.push(Skip {
                            slot,
                            index,
                            class,
                            name,
                            error: ArchiveError::Other {
                                message: "written inside the feature before it".into(),
                                at: from,
                            },
                            from,
                            to,
                            delta,
                            resumed: r.next + delta,
                            sketch: None,
                            extrude_end: None,
                            mark,
                            plane: None,
                            axis: None,
                            pattern_features: Vec::new(),
                            pattern_count: None,
                            plane_ref: None,
                            plane_obj: None,
                            direction_obj: None,
                            revolve: None,
                            own_scan: None,
                            inner: Vec::new(),
                            faces_obj: Vec::new(),
                            curve_obj: None,
                            circle_obj: None,
                        });
                        // what a stepped-over feature of its class gets: a sketch's scan, an
                        // extrude's end condition, a revolve's axis and angle
                        let class = r
                            .skipped
                            .last()
                            .map(|k| k.class.clone())
                            .unwrap_or_default();
                        match class.as_str() {
                            "moProfileFeature_c" => {
                                let planes: Vec<u32> = r
                                    .top
                                    .iter()
                                    .filter_map(|&i| r.get(i))
                                    .filter(|o| o.class == "moRefPlane_c")
                                    .filter_map(|o| o.u("id").map(|x| x as u32))
                                    .collect();
                                let tag = |n: &str| {
                                    r.classes
                                        .values()
                                        .filter(|c| c.name == n)
                                        .map(|c| c.index)
                                        .min()
                                };
                                let tags = crate::sketch_scan::ClassTags {
                                    comp_ref_plane: tag("moCompRefPlane_c"),
                                    face_ref_pln_data: tag("moFaceRefPlnData_c"),
                                };
                                let sc =
                                    crate::sketch_scan::scan_sketch(&r.b[from..to], &planes, &tags);
                                if let Some(k) = r.skipped.last_mut() {
                                    k.sketch = Some(sc);
                                }
                            }
                            "moExtrusion_c" | "moICE_c" | "moCut_c" => {
                                let e = r.scan_end_spec(from, to);
                                if let Some(k) = r.skipped.last_mut() {
                                    k.extrude_end = e;
                                }
                            }
                            "moRevolution_c" | "moRevCut_c" => {
                                let rv = r.scan_revolve(from, to);
                                if let Some(k) = r.skipped.last_mut() {
                                    k.revolve = rv;
                                }
                            }
                            _ => {}
                        }
                    }
                    r.p = to;
                    r.next += delta;
                }
            }
            // (a null slot or a reference with a planned step after it: the stream's rest up to
            // the plan's end, the last slot's undecoded tail)
            Val::Null => r.step_planned(slot),
            // An object written earlier (a feature inside a user folder) comes back as a
            // reference; SolidWorks 2011 streams never have one, so there it means the first
            // index is wrong.
            Val::Ref(index) if modern => {
                r.top_refs.push(index);
                r.step_planned(slot);
            }
            Val::Ref(index) => return Err(ArchiveError::TopRef { index, at }),
            v => return r.err(format!("top-level slot is {v:?}")),
        }
    }
    // the stream ends with a u16 (and sometimes further null slots): zeros are fine
    // (a few bytes after the last slot are the stream's trailer)
    if r.b.len() - r.p > 8 && r.b[r.p..].iter().any(|&x| x != 0) {
        r.failed_slot = None;
        return r.err(format!("{} unread bytes", r.b.len() - r.p));
    }
    Ok(())
}

/// A top-level feature the reader stepped over: its read stopped (`error`), and reading went on
/// at the next feature's start (`to`), taking the skipped bytes to hold `delta` archive indices
/// (the count that read furthest).
#[derive(Debug, Clone, PartialEq)]
pub struct Skip {
    pub slot: usize,
    /// The feature's archive index, class and name (as far as read).
    pub index: u32,
    pub class: String,
    pub name: String,
    pub error: ArchiveError,
    pub from: usize,
    pub to: usize,
    pub delta: u32,
    /// The archive index the read resumed at.
    pub resumed: u32,
    /// For a sketch: its geometry found by record signature in the bytes stepped over
    /// ([`crate::sketch_scan`]).
    pub sketch: Option<crate::sketch_scan::ScannedSketch>,
    /// For an extrude: its end condition (`moEndSpec_c`), read from the bytes stepped over.
    pub extrude_end: Option<ScannedEnd>,
    /// The partition mark after the feature: the first feature-data record
    /// (`moPMarkRecord_c`, by its tag) in the bytes stepped over.
    pub mark: Option<u32>,
    /// For a plane: its frame found by signature in the bytes stepped over
    /// ([`crate::sketch_scan::scan_plane`]).
    pub plane: Option<crate::sketch_scan::FaceFrame>,
    /// For a reference axis: its points, direction and data class
    /// ([`crate::sketch_scan::scan_axis`]).
    pub axis: Option<ScannedAxis>,
    /// For a pattern or mirror: the features it patterns (feature ids), read on trial; and
    /// how many its list holds (when they don't resolve: indices drifted over stretches
    /// stepped over).
    pub pattern_features: Vec<u32>,
    pub pattern_count: Option<usize>,
    /// For a mirror (or a feature whose class wasn't read): a plane it refers to, by signature
    /// (id, stamp).
    pub plane_ref: Option<(u32, u32)>,
    /// For a mirror: its plane's component (a `moCompRefPlane_c` or `moCompFace_c`), read on
    /// trial and kept.
    pub plane_obj: Option<Val>,
    /// For a linear pattern: its first direction's reference (a `moLineRef_w` or
    /// `moCompEdge_c`), read on trial and kept.
    pub direction_obj: Option<Val>,
    /// For a revolve: its axis and end condition, read on trial.
    pub revolve: Option<ScannedRevolve>,
    /// A sketch scan of a stepped-over feature of another class, up to the first feature inside
    /// it (a slot read as another class whose bytes are a sketch's).
    pub own_scan: Option<crate::sketch_scan::ScannedSketch>,
    /// Features that start inside the stretch (written in place, or swallowed by it): their
    /// start, end (the next start or the stretch's end), name and a sketch scan of their bytes.
    pub inner: Vec<InnerFeature>,
    /// A split line's face references (kept objects), read after its feature-data record.
    pub faces_obj: Vec<Val>,
    /// A sweep's curve reference (its path) and circle reference (a model edge), kept.
    pub curve_obj: Option<Val>,
    pub circle_obj: Option<Val>,
}

/// A feature that starts inside a stretch stepped over.
#[derive(Debug, Clone, PartialEq)]
pub struct InnerFeature {
    pub from: usize,
    pub to: usize,
    pub name: String,
    pub sketch: crate::sketch_scan::ScannedSketch,
}

/// A revolve's axis and end condition found in the bytes stepped over.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedRevolve {
    pub axis: Option<crate::features::External>,
    pub end_raw: Vec<u8>,
    pub angle: Option<crate::features::Dimension>,
    pub angle2: Option<crate::features::Dimension>,
}

/// A reference axis found in the bytes stepped over: start, end, unit direction, data class.
pub type ScannedAxis = ([f64; 3], [f64; 3], [f64; 3], String);

/// An extrude's end condition found in the bytes stepped over: the 24 bytes it opens with and
/// its two depths, when they read.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedEnd {
    pub x0: Vec<u8>,
    pub depth: Option<crate::features::Dimension>,
    pub depth2: Option<crate::features::Dimension>,
    /// When a depth leads out of this stream (to a parameter of the configuration's archive):
    /// the reference to resolve there.
    pub depth_ref: Option<Val>,
    pub depth2_ref: Option<Val>,
    /// Where it starts (`moFromEndSpec_c`'s type, 0 the sketch plane), when found.
    pub from_type: Option<u32>,
}

/// The names of the class definitions in `b`, in order.
pub(crate) fn class_defs_in(b: &[u8]) -> Vec<String> {
    class_defs(b)
}

/// The names of the class definitions in `b`, in order.
fn class_defs(b: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 7 <= b.len() {
        if b[i] == 0xff && b[i + 1] == 0xff && b[i + 3] == 0 && b[i + 5] == 0 {
            let n = usize::from(b[i + 4]);
            if let Some(name) = b.get(i + 6..i + 6 + n)
                && n >= 3
                && (name[0].is_ascii_alphabetic() || name[0] == b'_')
                && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                out.push(String::from_utf8_lossy(name).into_owned());
                i += 6 + n;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The feature id in the node of the feature that starts at `t` (a start
/// [`next_feature_start`] found).
fn node_id_at(b: &[u8], t: usize, node: u32) -> Option<u32> {
    let pat = [
        (node & 0xff) as u8,
        0x80 | (node >> 8) as u8,
        0xff,
        0xfe,
        0xff,
    ];
    let i = crate::container::find_at(&b[..b.len().min(t + 96)], &pat, t)?;
    let n = usize::from(*b.get(i + 5)?);
    let at = i + 6 + 2 * n;
    b.get(at + 8..at + 12)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The start of the next feature at or after `from`: a new object of the feature-node class
/// (`node`) followed by a Unicode name, behind its feature's class tag or class definition.
fn next_feature_start(b: &[u8], from: usize, node: u32) -> Option<usize> {
    let pat = [
        (node & 0xff) as u8,
        0x80 | (node >> 8) as u8,
        0xff,
        0xfe,
        0xff,
    ];
    let mut q = from + 2;
    while let Some(i) = crate::container::find(b, &pat, q) {
        q = i + 1;
        // a feature's node has a real id after its name, a dimension's short node −1
        let n = usize::from(*b.get(i + 5).unwrap_or(&0));
        let at = i + 6 + 2 * n;
        let id = b
            .get(at + 8..at + 12)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
        if !id.is_some_and(|id| id < 1_000_000) {
            continue;
        }
        for len in 1..=0x40usize {
            let Some(d) = i.checked_sub(6 + len) else {
                break;
            };
            if d >= from
                && b[d] == 0xff
                && b[d + 1] == 0xff
                && b[d + 3] == 0
                && b[d + 4] as usize == len
                && b[d + 5] == 0
            {
                return Some(d);
            }
        }
        if i >= from + 2 && b[i - 1] & 0x80 != 0 && b[i - 1] != 0xff {
            return Some(i - 2);
        }
    }
    None
}

/// Reads from `start`, stepping over top-level features whose read stops: each is skipped to the
/// next feature's start, with the index offset (0–40) that then reads furthest.
/// A hole wizard's record follows its children (its profile and position sketches, a cosmetic
/// thread), and can lie past where the read stopped: a stepped-over hole with no mark takes the
/// first record after it whose mark is above every mark before it and no feature's yet, when no
/// feature starts between the read's stop and that record.
/// Sketches stepped over before the tree's planes were read (a stream that writes the planes
/// after the features): their plane reference found again with the planes read by the end.
fn late_planes(a: &mut Archive, b: &[u8]) {
    // the tree's planes, with where each is written (a hidden plane, id −1, is none of them)
    let planes: Vec<(u32, usize)> = a
        .objects
        .iter()
        .filter(|o| o.class == "moRefPlane_c")
        .filter_map(|o| o.u("id").map(|x| (x as u32, o.at)))
        .filter(|&(id, _)| id != 0 && id != u32::MAX)
        .collect();
    // only planes written after the sketch (the ones its read couldn't know)
    let find = |from: usize, to: usize| {
        let ids: Vec<u32> = planes
            .iter()
            .filter(|&&(_, at)| at >= to)
            .map(|&(id, _)| id)
            .collect();
        if ids.is_empty() {
            return None;
        }
        b.get(from..to.min(b.len()))
            .and_then(|s| crate::sketch_scan::scan_plane_ref(s, &ids))
    };
    for k in &mut a.skipped {
        if let Some(sc) = k.sketch.as_mut()
            && sc.plane.is_none()
            && sc.points.len() > 1
        {
            sc.plane = find(k.from, k.to);
        }
        for inner in &mut k.inner {
            if inner.sketch.plane.is_none() && inner.sketch.points.len() > 1 {
                inner.sketch.plane = find(inner.from, inner.to);
            }
        }
    }
}

fn hole_marks(a: &mut Archive, b: &[u8], pre: &HashMap<u32, &'static str>) {
    let Some(k) = pre
        .iter()
        .filter(|(_, v)| **v == "moPMarkRecord_c")
        .map(|(k, _)| *k)
        .min()
        .or_else(|| mark_class(b, a.start, pre))
    else {
        return;
    };
    let Some(node) = pre
        .iter()
        .filter(|(_, v)| **v == "@node")
        .map(|(k, _)| *k)
        .min()
    else {
        return;
    };
    let tag = [(k & 0xff) as u8, 0x80 | (k >> 8) as u8];
    let records: Vec<(u32, usize)> = {
        let mut out = Vec::new();
        let mut i = 0;
        while let Some(q) = crate::container::find_at(b, &tag, i) {
            i = q + 1;
            let (Some(m), Some(mid)) = (
                b.get(q + 2..q + 6)
                    .map(|x| u32::from_le_bytes(x.try_into().unwrap())),
                b.get(q + 6..q + 50),
            ) else {
                break;
            };
            if (1..1_000_000).contains(&m) && mid.iter().filter(|&&x| x != 0).count() <= 12 {
                out.push((m, q));
            }
        }
        out
    };
    let mut assigned: Vec<u32> = a.top_marks.values().copied().collect();
    assigned.extend(a.skipped.iter().filter_map(|s| s.mark));
    let stop = a.stopped_at;
    for j in 0..a.skipped.len() {
        let s = &a.skipped[j];
        if s.mark.is_some() || !s.class.contains("HoleWzd") {
            continue;
        }
        let before = a
            .top_spans
            .iter()
            .filter(|(_, (from, _))| *from < s.from)
            .filter_map(|(i, _)| a.top_marks.get(i))
            .chain(
                a.skipped
                    .iter()
                    .filter(|o| o.from < s.from)
                    .filter_map(|o| o.mark.as_ref()),
            )
            .copied()
            .max()
            .unwrap_or(0);
        let Some(&(m, q)) = records
            .iter()
            .find(|(m, q)| *q > s.from && *m > before && !assigned.contains(m))
        else {
            continue;
        };
        if q > stop && next_feature_start(b, stop, node).is_some_and(|t| t < q) {
            continue;
        }
        a.skipped[j].mark = Some(m);
        assigned.push(m);
    }
}

/// Whether a read ran out of top-level slots with the stream's rest unread (a feature nested
/// in another taken for the next top-level one).
fn ran_out(a: &Archive) -> bool {
    matches!(&a.error, Some(ArchiveError::Other { message, .. }) if message.ends_with("unread bytes"))
        && a.failed_slot.is_none()
}

/// The read with features stepped over where reads stop ([`plan_reads`]). When it runs out of
/// slots, a jump to "the next feature" landed on a nested one: it is read again with that
/// jump's target forbidden (each of the last four tried, latest first), keeping what reads best.
fn read_with_skips(
    b: &[u8],
    start: u32,
    pre: &HashMap<u32, &'static str>,
    legacy: bool,
    version: u32,
) -> Archive {
    let mut forbid: Vec<usize> = Vec::new();
    let mut best = plan_reads(b, start, pre, legacy, version, &forbid, &[]);
    let beats = |a: &Archive, b: &Archive| {
        (ran_out(b) && !ran_out(a))
            || (ran_out(a) == ran_out(b)
                && ((a.complete() && !b.complete())
                    || (!b.complete() && a.stopped_at > b.stopped_at)))
    };
    for _ in 0..3 {
        if !ran_out(&best) {
            break;
        }
        let mut improved: Option<(Archive, Vec<usize>)> = None;
        for &t in best
            .jumps
            .iter()
            .rev()
            .filter(|t| !forbid.contains(t))
            .take(4)
        {
            let mut f = forbid.clone();
            f.push(t);
            let a = plan_reads(b, start, pre, legacy, version, &f, &[]);
            let current = improved.as_ref().map_or(&best, |x| &x.0);
            if beats(&a, current) {
                improved = Some((a, f));
            }
        }
        let Some((a, f)) = improved else { break };
        best = a;
        forbid = f;
    }
    // a feature written nested in the one before it, read as a top-level slot without a jump:
    // the one before it and it stepped over together, up to the next feature start (for each
    // of the last six slots, latest first)
    if ran_out(&best)
        && let Some(node) = pre
            .iter()
            .filter(|(_, v)| **v == "@node")
            .map(|(k, _)| *k)
            .min()
    {
        // slots where a feature started (not null slots or references)
        let starts: Vec<(usize, usize)> = best
            .slot_starts
            .iter()
            .copied()
            .filter(|&(_, at)| next_feature_start(b, at, node) == Some(at))
            .collect();
        let mut improved: Option<Archive> = None;
        for w in starts.windows(2).rev().take(6) {
            let ((prev, from), (_, x)) = (w[0], w[1]);
            let Some(to) = next_feature_start(b, x + 1, node) else {
                continue;
            };
            let defs = class_defs(&b[from..to]).len() as u32;
            let mut pick: Option<(usize, u32)> = None;
            for delta in defs..=defs + 40 {
                let (a, _) = run_plan_forbid(
                    b,
                    start,
                    pre,
                    legacy,
                    version,
                    &[(prev, to, delta)],
                    &forbid,
                );
                if pick.is_none_or(|(s, _)| a.stopped_at > s) {
                    pick = Some((a.stopped_at, delta));
                }
            }
            let Some((_, delta)) = pick else { continue };
            let a = plan_reads(
                b,
                start,
                pre,
                legacy,
                version,
                &forbid,
                &[(prev, to, delta)],
            );
            let current = improved.as_ref().unwrap_or(&best);
            if beats(&a, current) {
                let done = !ran_out(&a);
                improved = Some(a);
                if done {
                    break;
                }
            }
        }
        if let Some(a) = improved {
            best = a;
        }
    }
    hole_marks(&mut best, b, pre);
    late_planes(&mut best, b);
    best
}

/// How good a read with an index delta changed is: complete first; then one that gets past
/// `past` (where the read stopped before); among those, one that keeps the top-level slot count
/// (doesn't run out of slots with the stream's rest unread: a nested feature or a misread tail
/// taken for top-level slots); only then how far it gets. (Stretch ends are still compared by
/// how far they read: there, a read that runs out sends the plan to its fallback, which reads
/// further in some parts.)
fn rank(a: &Archive, past: usize) -> (bool, bool, bool, usize) {
    let complete = a.complete();
    let on = complete || a.stopped_at > past;
    (
        complete,
        on,
        !on || !ran_out(a),
        if complete { 0 } else { a.stopped_at },
    )
}

/// Whether a step over slot `slot` up to `to` with the index delta read `a` took fits the
/// stream: where a feature's class is defined at `to`, it takes the index the read resumed at,
/// and the later uses of that class's tag are features of it, each followed by its node. Most
/// of them followed by something else (another class's data) means the stretch held more
/// indices than the delta gives.
fn delta_fits(b: &[u8], a: &Archive, slot: usize, to: usize, node: u32) -> bool {
    if b.get(to..to + 2) != Some(&[0xff, 0xff][..]) {
        return true;
    }
    let Some(k) = a.skipped.iter().find(|k| k.slot == slot) else {
        return true;
    };
    let i = k.resumed;
    if i >= 0x7fff {
        return true;
    }
    let tag = [(i & 0xff) as u8, 0x80 | (i >> 8) as u8];
    let node_tag = [(node & 0xff) as u8, 0x80 | (node >> 8) as u8];
    // (each use's next 4 bytes: the same ones after most is another class's object, not
    // chance bytes in data)
    let mut after: HashMap<[u8; 4], usize> = HashMap::default();
    let mut features = 0;
    let mut uses = 0;
    for q in to + 2..b.len().saturating_sub(6) {
        if b[q] == tag[0] && b[q + 1] == tag[1] {
            uses += 1;
            if b[q + 2] == node_tag[0] && b[q + 3] == node_tag[1] {
                features += 1;
            }
            *after
                .entry([b[q + 2], b[q + 3], b[q + 4], b[q + 5]])
                .or_default() += 1;
        }
    }
    let same = after.values().copied().max().unwrap_or(0);
    !(uses >= 4 && features == 0 && 4 * same >= 3 * uses)
}

fn plan_reads(
    b: &[u8],
    start: u32,
    pre: &HashMap<u32, &'static str>,
    legacy: bool,
    version: u32,
    forbid: &[usize],
    initial: &[(usize, usize, u32)],
) -> Archive {
    let node = pre
        .iter()
        .filter(|(_, v)| **v == "@node")
        .map(|(k, _)| *k)
        .min();
    let mut plan: Vec<(usize, usize, u32)> = initial.to_vec();
    let (mut best, _) = run_plan_forbid(b, start, pre, legacy, version, &plan, forbid);
    let Some(node) = node else { return best };
    for _ in 0..64 {
        if best.complete() {
            break;
        }
        // A skipped stretch can hold far more objects than the offsets tried. The next failure
        // tells: a new object of class index k that the read gave index j (a class defined
        // after the last skip) means the skip held k − j more indices.
        if let (Some(ArchiveError::UnknownClass { index: k, .. }), Some(last), Some(entry)) =
            (&best.error, best.skipped.last(), plan.last().copied())
        {
            let mut cands: Vec<u32> = best
                .classes
                .iter()
                .filter(|(j, _)| *j >= last.resumed && *k > *j && *k - *j <= 5000 && *k < 30000)
                .map(|(j, _)| entry.2 + (k - j))
                .collect();
            cands.sort_unstable();
            cands.dedup();
            let mut better: Option<(Archive, u32)> = None;
            let mut queue: Vec<u32> = cands.into_iter().take(80).collect();
            let mut qi = 0;
            while qi < queue.len() {
                let d = queue[qi];
                qi += 1;
                let mut p = plan.clone();
                *p.last_mut().unwrap() = (entry.0, entry.1, d);
                let (a, _) = run_plan_forbid(b, start, pre, legacy, version, &p, forbid);
                // (one the stream contradicts: passed over, the few after it tried instead)
                if !delta_fits(b, &a, entry.0, entry.1, node) {
                    for e in d + 1..=d + 3 {
                        if !queue.contains(&e) {
                            queue.push(e);
                        }
                    }
                    continue;
                }
                let past = best.stopped_at;
                // (a delta that only moves the stop a few bytes, the same failure a little
                // further on, isn't taken: 16 bytes at least, unless it completes the read)
                let beats = |x: &Archive, y: &Archive| {
                    rank(x, past) > rank(y, past)
                        && (std::env::var_os("CADRS_SW_AB").is_none()
                            || x.complete()
                            || x.stopped_at >= y.stopped_at + 16)
                };
                if beats(&a, better.as_ref().map(|b| &b.0).unwrap_or(&best)) {
                    better = Some((a, d));
                }
            }
            if let Some((a, d)) = better {
                if plan_debug() {
                    eprintln!(
                        "plan: delta of {:?} -> {d} (stop {} -> {})",
                        entry, best.stopped_at, a.stopped_at
                    );
                }
                plan.last_mut().unwrap().2 = d;
                best = a;
                continue;
            }
        }
        if plan_debug() {
            eprintln!("plan: error {:?} slot {:?}", best.error, best.failed_slot);
        }
        // (the slots ran out with the stream's rest unread: the last slot's undecoded tail runs
        // to the next feature's start, else (none) to the stream's end)
        let slot = match best.failed_slot {
            Some(s) => s,
            None if ran_out(&best)
                && let Some(&(s, _)) = best.slot_starts.last()
                && !plan.iter().any(|p| p.0 == s) =>
            {
                s
            }
            None => break,
        };
        // where the stretch ends: the next feature start; but one nested in the feature that
        // stopped (written where it is first referred to) is no top-level slot, and the read
        // taking it as one runs out of slots, leaving the stream's rest unread: then the next
        // start after it (up to two more), the first whose read doesn't run out (else the one
        // that reads furthest)
        let class_at_slot =
            best.slot_starts
                .iter()
                .find(|(s, _)| *s == slot)
                .and_then(|&(_, at)| {
                    let t = u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]);
                    if t == 0xffff {
                        let n = usize::from(u16::from_le_bytes([*b.get(at + 4)?, *b.get(at + 5)?]));
                        return String::from_utf8(b.get(at + 6..at + 6 + n)?.to_vec()).ok();
                    }
                    let k = u32::from(t & 0x7fff);
                    best.classes
                        .iter()
                        .find(|(j, _)| *j == k)
                        .map(|(_, c)| c.clone())
                        .or_else(|| pre.get(&k).map(|c| c.to_string()))
                });
        // a hole wizard's profile and position sketches, and a helix's sketch (made before it:
        // lower ids), are written inside it: no start of one ends its stretch
        let hole_id = matches!(
            class_at_slot.as_deref(),
            Some("moHoleWzd_c" | "moAdvHoleWzd_c" | "moHelix_c")
        )
        .then(|| {
            // (its node's id from the bytes: the read that stopped in it kept no fields)
            let at = best.slot_starts.iter().find(|(s, _)| *s == slot)?.1;
            node_id_at(b, at, node)
        })
        .flatten();
        let mut starts = Vec::new();
        let mut from = best.stopped_at;
        while starts.len() < 3 {
            let Some(t) = next_feature_start(b, from, node) else {
                break;
            };
            from = t + 1;
            if let Some(h) = hole_id
                && node_id_at(b, t, node).is_some_and(|id| id < h)
            {
                continue;
            }
            starts.push(t);
        }
        // (no feature after it: the last feature's rest runs to the stream's end)
        if starts.is_empty() {
            if best.stopped_at < b.len() {
                starts.push(b.len());
            } else {
                break;
            }
        }
        // a sketch holds no feature of its own: its stretch ends at the next feature start (a
        // later one would step over a top-level feature, as an extrude after a sketch whose
        // read stopped early)
        if class_at_slot.as_deref() == Some("moProfileFeature_c") {
            starts.truncate(1);
        }
        let better = |a: &Archive, f: &Archive| {
            (a.complete() && !f.complete())
                || (a.complete() == f.complete() && !f.complete() && a.stopped_at > f.stopped_at)
        };
        let mut found: Option<(Archive, usize, u32)> = None;
        for &to in &starts {
            let mut here: Option<(Archive, usize, u32)> = None;
            // the stretch holds at least an index per class it defines
            let defs = class_defs(&b[best.stopped_at.min(to)..to]).len() as u32;
            // (deltas the stream contradicts are passed over; when the usual range holds only
            // those, further ones are tried)
            let mut rejected = false;
            for delta in defs..=defs + 80 {
                if delta > defs + 40 && !(rejected && here.is_none()) {
                    break;
                }
                let mut p = plan.clone();
                p.push((slot, to, delta));
                let (a, _) = run_plan_forbid(b, start, pre, legacy, version, &p, forbid);
                if !delta_fits(b, &a, slot, to, node) {
                    rejected = true;
                    continue;
                }
                if here.as_ref().is_none_or(|f| better(&a, &f.0)) {
                    here = Some((a, to, delta));
                }
                if here.as_ref().is_some_and(|f| f.0.complete()) {
                    break;
                }
            }
            let Some(h) = here else { continue };
            // a read that gets past the stretch and doesn't run out of slots: taken
            if !ran_out(&h.0) && (h.0.complete() || h.0.stopped_at > to) {
                found = Some(h);
                break;
            }
            if found.as_ref().is_none_or(|f| better(&h.0, &f.0)) {
                found = Some(h);
            }
        }
        let Some((a, to, delta)) = found else {
            if plan_debug() {
                eprintln!("plan: slot {slot}: no end found (starts {starts:?})");
            }
            break;
        };
        if !a.complete() && a.stopped_at <= to {
            if plan_debug() {
                eprintln!(
                    "plan: slot {slot}: the best end {to} (delta {delta}) reads only to {} ({:?})",
                    a.stopped_at, a.error
                );
            }
            break;
        }
        if plan_debug() {
            eprintln!(
                "plan: slot {slot} ({class_at_slot:?}) stop {} starts {starts:?} -> to {to} delta {delta} (stop {})",
                best.stopped_at, a.stopped_at
            );
        }
        plan.push((slot, to, delta));
        best = a;
    }
    best
}

fn run_plan(
    b: &[u8],
    start: u32,
    pre: &HashMap<u32, &'static str>,
    legacy: bool,
    version: u32,
    plan: &[(usize, usize, u32)],
) -> (Archive, usize) {
    run_plan_forbid(b, start, pre, legacy, version, plan, &[])
}

fn run_plan_forbid(
    b: &[u8],
    start: u32,
    pre: &HashMap<u32, &'static str>,
    legacy: bool,
    version: u32,
    plan: &[(usize, usize, u32)],
    forbid: &[usize],
) -> (Archive, usize) {
    let mut r = Reader::new(b, start, pre.clone(), legacy);
    r.version = version;
    r.plan = plan.to_vec();
    r.forbid = forbid.to_vec();
    finish(r, start, legacy)
}

fn run(
    b: &[u8],
    start: u32,
    pre: &HashMap<u32, &'static str>,
    legacy: bool,
    version: u32,
) -> (Archive, usize) {
    run_plan(b, start, pre, legacy, version, &[])
}

fn finish(mut r: Reader, start: u32, legacy: bool) -> (Archive, usize) {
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
            skipped: r.skipped,
            failed_slot: r.failed_slot,
            top_marks: r.top_marks,
            top_spans: r.top_spans,
            jumps: r.jumps,
            slot_starts: r.slot_starts,
            by_index: r.by_index,
        },
        pos,
    )
}
