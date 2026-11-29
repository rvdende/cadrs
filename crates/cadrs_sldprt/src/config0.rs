//! The configuration archive (`Config-N`): the MFC archive that `Config-N-ResolvedFeatures`
//! continues. Reading it names the classes the feature tree uses without defining them (the
//! feature node, the component, the object list, the feature data …) and, for SolidWorks 2011
//! files, gives the feature tree's first index.
//!
//! It holds the part document (`moPart_c`): its node, display properties, units, plane
//! defaults, material, document properties, lights, named views, sketch-block manager and PMI
//! marks. Ported from `config0.js` of the EXP-081 reader of *SLDPRT format research* (blussyya;
//! code Apache-2.0). Layouts are written there as field lists (`u32 name`, `f64*4 v`, `str s`,
//! `obj o`, `b12` raw bytes; `11:` only in SolidWorks 2011 files, `22:` only in later ones),
//! which [`Reader::seq`] reads as written.

use crate::det::HashMap;

use crate::archive::{ArchiveError, Reader, Res, Val};

/// What reading a configuration archive gave.
#[derive(Debug, Clone)]
pub struct Config0 {
    /// Every class it defines, by archive index.
    pub classes: HashMap<u32, String>,
    /// The index after its last object: the feature tree's first index.
    pub next: u32,
    /// Whether it read to the last byte.
    pub complete: bool,
    /// Whether its classes can be taken although it didn't read to the end: 60 classes or more
    /// defined before it stopped.
    pub reliable: bool,
    pub error: Option<ArchiveError>,
    pub legacy: bool,
    /// The stream's first index.
    pub start: u32,
}

/// Reads a `Config-N` stream.
///
/// The stream's first index isn't always the same: the archive that wrote it had sometimes
/// given out an index or two before (2 in most parts, 3 or 4 in some, 1 in 2015–2017 ones),
/// and nothing in the stream says which. Each is tried; a complete read wins, otherwise the
/// one that read furthest.
pub fn read_config0(b: &[u8], version: u32) -> Config0 {
    // (a header object first: SolidWorks 2011's layout, and 2015–2017's, whose other objects
    // are written as later versions write them)
    let header = crate::container::find(&b[..b.len().min(40)], b"moHeader_c", 0).is_some();
    let legacy = header && !(8000..11000).contains(&version);
    // (`CADRS_SW_C0_START=<n>` tries only that one, for tracing)
    let forced = std::env::var("CADRS_SW_C0_START")
        .ok()
        .and_then(|s| s.parse::<u32>().ok());
    let starts = match forced {
        Some(s) => vec![s],
        None if legacy => vec![1],
        None => vec![2, 3, 4, 1],
    };
    let mut best: Option<(Config0, usize)> = None;
    for start in starts {
        let (mut c, at) = read_config0_from(b, version, legacy, start);
        // (a read that "completes" defining a handful of classes ran a misread to the end:
        // a 2025 part's from the wrong start)
        if c.complete && c.classes.len() < 12 && b.len() > 4000 {
            c.complete = false;
            c.error = Some(ArchiveError::Other {
                message: "a read to the end with too few classes".into(),
                at: 0,
            });
            continue;
        }
        if c.complete {
            return c;
        }
        if best.as_ref().is_none_or(|(_, a)| at > *a) {
            best = Some((c, at));
        }
    }
    best.map(|(c, _)| c)
        .unwrap_or_else(|| read_config0_from(b, version, legacy, 2).0)
}

fn read_config0_from(b: &[u8], version: u32, legacy: bool, start: u32) -> (Config0, usize) {
    let mut r = Reader::new(b, start, HashMap::default(), legacy);
    r.version = version;
    r.config0 = true;
    let res = r.object();
    let complete = res.is_ok() && r.p == b.len();
    let error = match res {
        Err(e) => Some(e),
        Ok(_) if !complete => Some(ArchiveError::Other {
            message: format!("{} unread bytes", b.len() - r.p),
            at: r.p,
        }),
        Ok(_) => None,
    };
    let at = match &error {
        Some(
            ArchiveError::UnknownClass { at, .. }
            | ArchiveError::TopRef { at, .. }
            | ArchiveError::NoReader { at, .. }
            | ArchiveError::Other { at, .. },
        ) => *at,
        None => r.p,
    };
    let reliable = !complete && r.classes.len() >= 60;
    let c = Config0 {
        classes: r
            .classes
            .iter()
            .map(|(k, c)| (*k, c.name.clone()))
            .collect(),
        next: r.next,
        complete,
        reliable,
        error,
        legacy,
        start,
    };
    (c, at)
}

const UNIT: &str = "u32 unit, u32 a, f64 round, u32 decimals, u32 b, f64 angle, u32*4 c, 22:b14";
const LIGHT: &str =
    "f64*3 v, u32 color, u32 a, u32 b, u32 c, u32 d, str name, b12, f64 e, u32 f, f64 g, u32 h";
const THREADS_HEAD: &str = "u32*3 b, u32 c, u32 d";
const THREADS: &str = "f64 e, f64*3 f, f64*3 g, f64*3 h, f64 k, b16 l, u32 m, b16 n, f64 p, 22:b16 q, 22:str s1, \
                       22:str s2, 22:b28 t, 22:f64*9 rot, 22:u32 u, 22:u32 v, 22:u16 w";
// (visual properties: up to `maps`, then a texture mapping per map, then the rest)
const VISUAL: &str = "u32 color, u32 a, u32 b, str s0, str material, f64*4 v, f64*2 w, u32 maps";
const TEXTURE_MAP: &str = "b104, str texture, b6, f64*2 scale, 9000:u32 t";
// (the tail changes with the version: 2021 adds 104 bytes, 2022 a second u32, 2024 a
// u32 at the end, 2025 drops the 104 bytes and adds a block of 192 bytes and strings)
const VISUAL_REST: &str = "u32*4 d, \
    str appearance, u8 e, u32 color2, f32*4 f0, f32 f1, f32*4 f2, f32 f3, u32 g, f32 h0, f32 h1, f32*3 h2, b12, \
    str texture, u32 color3, f32 k0, f32 k1, str s2, f32*2 k2, u32 m0, u32 m1, f32*11 m2, f32 angle, f32 n0, \
    11:f32 n1, 11:str s5, 11:u32*2 q0, 11:str s6, 11:u32*2 q1, \
    22:f32*2 n1, 22:str s3, 22:u32 p0, \
    14000-19000:str*3 s4, 14000-19000:b92, 14000:str s5, -15000:u32 q0, 15000:u32*2 q0, \
    22:str s6, 22:u32*2 q1, 22:str s7, 22:u32 q2, 22:u32 q3, 22:i32 q4, 11000:u32*2 q5, 10000-11000:u32 q5, 17000:u32 q6, \
    19000:b192, 19000:str*5 s8, 19000:f32 r0, 19000:str*2 s9, 19000:u32*2 r1, 19000:f32*5 r2, \
    19000:str*2 s10, 19000:f32*2 r3, 19000:str*3 s11";

impl Reader<'_> {
    /// Reads fields by a field list (see the module doc). Named scalars are kept on the object.
    /// A 2015–2016 node ends before its state, which the class then holds: 4 bytes.
    fn early_state(&mut self) -> Res<()> {
        if !self.legacy && self.version != 0 && self.version < 10000 {
            self.skip(4)?;
        }
        Ok(())
    }

    fn visual(&mut self, id: usize) -> Res<()> {
        self.seq(id, VISUAL)?;
        let mut maps = self.objects[id].u("maps").unwrap_or(0);
        // (no map count in some 2017 parts: what follows is the rest, its strings in place)
        let str_at = |r: &Self, at: usize| r.b.get(at..at + 3) == Some(&[0xff, 0xfe, 0xff][..]);
        if !self.legacy && maps > 0 && !str_at(self, self.p + 104) && str_at(self, self.p - 4 + 20)
        {
            self.p -= 4;
            maps = 0;
        }
        if !self.legacy && maps <= 8 {
            for _ in 0..maps {
                self.seq(id, TEXTURE_MAP)?;
            }
            // (no u32 at the map's end in some 2020 parts: the string comes 4 bytes sooner)
            if maps > 0
                && self.version >= 9000
                && !str_at(self, self.p + 20)
                && str_at(self, self.p + 16)
            {
                self.p -= 4;
            }
        }
        self.seq(id, "u32*5 c, str s1")?;
        // (a short form in some 2017 parts: no appearance; three u32, a string, two u32, a
        // string, two u32, i32, u32)
        if !self.legacy && !str_at(self, self.p + 16) && str_at(self, self.p + 12) {
            return self.seq(
                id,
                "u32*3 d, str s6, u32*2 q1, str s7, u32*2 q2, i32 q4, u32 q5",
            );
        }
        // (another, in a 2022 part's per-body looks with no appearance: three times two u32
        // and a string, then 20 bytes)
        if !self.legacy && str_at(self, self.p + 8) && str_at(self, self.p + 20) {
            return self.seq(
                id,
                "u32*2 d, str s6, u32*2 q1, str s7, u32*2 q2, str s8, u32*2 q3, i32 q4, u32*2 q5",
            );
        }
        self.seq(id, VISUAL_REST)
    }

    pub(crate) fn seq(&mut self, id: usize, spec: &str) -> Res<()> {
        for f in spec.split(',').map(str::trim).filter(|f| !f.is_empty()) {
            let (only, f) = match f.split_once(':') {
                Some((o, rest)) => (Some(o), rest),
                None => (None, f),
            };
            match only {
                Some("11") if !self.legacy => continue,
                Some("22") if self.legacy => continue,
                // (`N:` from version N on, `-N:` before it, `N-M:` from N to before M; never
                // in 2011 files)
                Some(o) if o.len() > 2 => {
                    let (from, to) = o.split_once('-').unwrap_or((o, ""));
                    let from = from.parse::<u32>().unwrap_or(0);
                    let to = to.parse::<u32>().unwrap_or(u32::MAX);
                    if self.legacy || self.version < from || self.version >= to {
                        continue;
                    }
                }
                _ => {}
            }
            let (ty, name) = match f.split_once(' ') {
                Some((t, n)) => (t, Some(n.trim())),
                None => (f, None),
            };
            let (ty, times) = match ty.split_once('*') {
                Some((t, n)) => (t, n.parse::<usize>().unwrap_or(1)),
                None => (ty, 1),
            };
            let mut vals = Vec::with_capacity(times);
            for _ in 0..times {
                let v = match ty {
                    "u8" => Val::from(self.u8()?),
                    "u16" => Val::from(self.u16()?),
                    "u32" => Val::from(self.u32()?),
                    "i32" => Val::from(self.i32()?),
                    "f32" => Val::from(f64::from(f32::from_bits(self.u32()?))),
                    "f64" => Val::from(self.f64()?),
                    "str" => Val::from(self.str()?),
                    "obj" => self.object()?,
                    t if t.starts_with('b') => {
                        let n: usize = t[1..].parse().map_err(|_| ArchiveError::Other {
                            message: format!("bad field {f}"),
                            at: self.p,
                        })?;
                        self.skip(n)?;
                        Val::Null
                    }
                    _ => return self.err(format!("bad field {f}")),
                };
                vals.push(v);
            }
            if let Some(n) = name {
                let v = if times == 1 {
                    vals.pop().unwrap_or(Val::Null)
                } else {
                    Val::List(vals)
                };
                if !matches!(v, Val::Null) {
                    self.put(id, intern(n), v);
                }
            }
        }
        Ok(())
    }

    /// The configuration archive's classes; `None` for a class it has no layout for.
    pub(crate) fn read_config0_class(&mut self, class: &str, id: usize) -> Option<Res<()>> {
        Some(match class {
            "moNodeName_c" if self.part_node => {
                self.part_node = false;
                self.seq(
                    id,
                    "str name, u32 a, u32 flags, u32 id, u32 b, 10000:str comment, 22:u32 c",
                )
            }
            "moPart_c" => self.part(id),
            "moHeader_c" => (|| {
                for _ in 0..3 {
                    self.object()?;
                }
                self.seq(id, "u32 created, u32 nextId")?;
                // (2012-2014: the external objects next, then the rest not split yet, up to
                // the version and the next object)
                if self.mid() && self.peek_u16() == 0xffff {
                    while self
                        .class_at(self.p)
                        .is_some_and(|c| c.starts_with("moExtObject"))
                    {
                        self.object()?;
                    }
                    let v = self.version;
                    let k = (0..800)
                        .find(|&k| {
                            self.peek_u32_at(self.p + k) == v
                                && self.object_starts_at(self.p + k + 4, false)
                                && self.peek_u16_at(self.p + k + 4) & 0x8000 != 0
                        })
                        .ok_or_else(|| ArchiveError::Other {
                            message: "header: no version".into(),
                            at: self.p,
                        })?;
                    self.skip(k)?;
                    return self.seq(id, "u32 version");
                }
                // (no u16 or stamp in some 2017 parts: the object at once)
                if self.legacy || !self.object_starts_at(self.p, false) {
                    self.seq(id, "u16 a, u32 stampA")?;
                }
                self.object()?;
                self.seq(id, "u32 stampB, u32*2 c, u32 rebuilt, b22, u32 saved")?;
                self.object()?;
                // (2015–2017: u32 0, u32 0, u32 1 and ten f64 first)
                if !self.legacy {
                    self.seq(id, "u32*3 e, f64*10 box")?;
                }
                self.seq(id, "u32 d, u32 version")
            })(),
            "su_CStringArray" => (|| {
                let n = self.count()?;
                for _ in 0..n {
                    self.str()?;
                }
                Ok(())
            })(),
            "moLogs_c" => (|| {
                let n = self.count()?;
                for _ in 0..n {
                    self.object()?;
                }
                self.u32()?;
                let s = self.str()?;
                self.put(id, "name", s);
                Ok(())
            })(),
            "moStamp_c" => self.seq(id, "u32 a, u16 b, u32 time, str what"),
            "moVisualProperties_c" => (|| {
                self.visual(id)?;
                // (2012-2014: 26 bytes more, up to the next class's definition)
                self.mid_to_next_class(48)
            })(),
            // a file a 2017 part derives from: its path and name, 3 bytes, a stamp, two
            // strings, bytes, the configuration's name; then 12 bytes, or 16 and the file it
            // in turn derives from
            "moExtObject_c" if !self.legacy && (10000..11000).contains(&self.version) => (|| {
                let path = self.object()?;
                self.put(id, "path", path);
                let name = self.object()?;
                self.put(id, "name", name);
                self.skip(3)?;
                self.seq(id, "u32 stamp, str s1, str s2")?;
                let str_at =
                    |r: &Self, at: usize| r.b.get(at..at + 3) == Some(&[0xff, 0xfe, 0xff][..]);
                let k = (12..=24)
                    .find(|&k| str_at(self, self.p + k))
                    .ok_or_else(|| ArchiveError::Other {
                        message: "external object: no configuration name".into(),
                        at: self.p,
                    })?;
                self.skip(k)?;
                self.seq(id, "str config")?;
                // (12 bytes; the file it derives from after 16, its 12 and a u32; an external
                // object after 12 is the list's next item)
                let ext =
                    |r: &Self, at: usize| r.class_at(at).is_some_and(|c| c == "moExtObject_c");
                if ext(self, self.p + 16) {
                    self.skip(16)?;
                    let o = self.object()?;
                    self.put(id, "from", o);
                    Ok(())
                } else {
                    self.skip(12)
                }
            })(
            ),
            // (2015: no path string after the stamp; 17 bytes, the configuration's name, 12
            // bytes)
            "moExtObject_c" if !self.legacy && (8000..9000).contains(&self.version) => self.seq(
                id,
                "obj path, obj name, b3, u32 stamp, b17, str config, b12",
            ),
            // the files a 2017 part derives from: u16 n, the n external objects
            "moExtObjectList_c" => (|| {
                let n = self.u16()?;
                let items = self.objects_n(n.into())?;
                self.put(id, "items", items);
                Ok(())
            })(),
            // (a parameter at the part's level, as a sheet-metal part's: its node, the value,
            // u8)
            "moLengthParameter_c" | "moAngleParameter_c" if !self.legacy && self.depth == 2 => {
                (|| {
                    let n = self.object()?;
                    self.put(id, "node", n);
                    let v = self.f64()?;
                    self.put(id, "value", v);
                    self.skip(1)
                })()
            }
            // (the part's list, 2018–2021: 4 bytes after its items)
            "suObList"
                if !self.legacy && (8000..15000).contains(&self.version) && self.depth == 2 =>
            {
                (|| {
                    let n = self.count()?;
                    let items = self.objects_n(n)?;
                    self.put(id, "items", items);
                    self.skip(4)
                })()
            }
            "moUnitsTable_c" => (|| {
                let n = self.count()?;
                for _ in 0..n {
                    self.object()?;
                }
                Ok(())
            })(),
            "moLengthUserUnits_c" => (|| {
                self.seq(id, UNIT)?;
                self.u16()?;
                self.object()?;
                Ok(())
            })(),
            "moAngleUserUnits_c" | "moUnitSysUnits_c" | "moForceUnits_c" | "moPowerUnits_c"
            | "moEnergyUnits_c" | "moTimeUnits_c" => (|| {
                self.seq(id, UNIT)?;
                self.u16()?;
                Ok(())
            })(),
            "moNumberUserUnits_c"
            | "moFloatNumberUserUnits_c"
            | "moSpringConstantUnits_c"
            | "moStressUnits_c"
            | "moGravityUnits_c"
            | "moLinearMotorUnits_c"
            | "moRotaryMotorUnits_c"
            | "moFrequencyUserUnits_c" => self.seq(id, UNIT),
            // a unit and a u32 (2022 on)
            "moPercentUserUnits_c" => self.seq(id, &format!("{UNIT}, u32 percent")),
            "moDensityUnits_c" => (|| {
                self.seq(id, UNIT)?;
                self.seq(id, "u16 mass, u16 length, u8 e")?;
                // (custom mass and length units: their unit objects, when set)
                if !self.legacy {
                    while self.object_starts_at(self.p, false) {
                        self.object()?;
                    }
                }
                self.seq(id, "22:b6 f")
            })(),
            // (with display properties: u16 2, u8, u32, u32 1, then visual properties as the
            // part's, its colour first)
            // (a component inside a picked face or edge, or an equation's, has the feature
            // tree's layout)
            "moUnitComponent_c"
                if self.config0
                    && !self.legacy
                    && !self.inside("moCompFace_c")
                    && !self.inside("moCompEdge_c")
                    && !self.inside("moRelation_c")
                    && !self.inside("moCompSolidBody_c")
                    && !self.inside("moCompSurfaceBody_c")
                    && self.peek_u16_at(self.p) == 2 =>
            {
                // (faces with their own look: per face a u32, its visual properties, the face,
                // and three u32: a kind and an id; then 5 bytes)
                (|| {
                    self.seq(id, "u16 a, u8 b, u32 looks")?;
                    let n = self.objects[id].u("looks").unwrap_or(0);
                    if n > 10_000 {
                        return self.err(format!("{n} face looks"));
                    }
                    for _ in 0..n {
                        let look_at = self.p;
                        self.seq(id, "u32 flag")?;
                        self.visual(id)?;
                        // (the face, where the look's visual properties read a few bytes
                        // short: within 24 bytes)
                        let is_face = |r: &Self, q: usize| {
                            r.class_at(q)
                                .is_some_and(|c| c.starts_with("moComp") || c == "moFaceRef_c")
                        };
                        // (or long: up to 32 bytes back, the nearest)
                        let here = self.p;
                        let mut qs: Vec<usize> =
                            (here.saturating_sub(32).max(look_at + 8)..=here + 24).collect();
                        qs.sort_by_key(|&q| q.abs_diff(here));
                        let Some(q) = qs.into_iter().find(|&q| is_face(self, q)) else {
                            break;
                        };
                        self.p = q;
                        self.object()?;
                        // (u32 1 and the kind, 101–130 (124 in a 2017 part's in-context
                        // faces, 210 in a 2018 part's): where the face's name read long, as a
                        // 2020 part's can, up to 10 bytes back)
                        let trailer = |r: &Self, q: usize| {
                            r.peek_u32_at(q) == 1 && (101..=255).contains(&r.peek_u32_at(q + 4))
                        };
                        if !trailer(self, self.p)
                            && let Some(d) = [2, 4, 6, 8, 10]
                                .into_iter()
                                .find(|&d| self.p >= d && trailer(self, self.p - d))
                        {
                            self.p -= d;
                        }
                        self.seq(id, "u32 c, u32 kind, u32 face")?;
                    }
                    self.skip(5)
                })()
            }
            "moUnitComponent_c"
                if self.config0
                    && !self.inside("moCompFace_c")
                    && !self.inside("moCompEdge_c")
                    && !self.inside("moRelation_c")
                    && !self.inside("moCompSolidBody_c")
                    && !self.inside("moCompSurfaceBody_c") =>
            {
                self.seq(id, "u32 a, u32 b, u16 c")
            }
            "gcCurvatureObject_c" => self.seq(id, "f64*5 v, b8 filetime"),
            "moTransRefPlaneData_c" if self.legacy => (|| {
                self.seq(
                    id,
                    "u32 a, u32 b, u32 color, u32 color2, u32 c, u32 d, u8 e, f64*6 size, b24, f64 f, b24, \
                     f64 g, f64 tol, u32 h, b4 i",
                )?;
                // (2012-2014: 14 bytes more)
                self.mid_to_next_class(48)
            })(),
            "moTransRefPlaneData_c" => (|| {
                // (faces with their own look: an index and visual properties each)
                self.seq(
                    id,
                    "u32 a, u32 b, u32 color, u32 color2, u32 c, u32 d, u8 e, f64*6 size, b24, f64 f, \
                     u32 faces",
                )?;
                let n = self.objects[id].u("faces").unwrap_or(0);
                if n > 10_000 {
                    return self.err(format!("{n} faces with a look"));
                }
                for _ in 0..n {
                    self.u32()?;
                    self.object()?;
                }
                // (a 2018 part: then u32 n and the n faces with a look of their own, an index and
                // the visual properties each; then bytes up to the next object)
                if self
                    .class_at(self.p + 8)
                    .is_some_and(|c| c == "moVisualProperties_c")
                {
                    let n = self.u32()?;
                    if n > 100_000 {
                        return self.err(format!("{n} faces with a look"));
                    }
                    for _ in 0..n {
                        self.u32()?;
                        self.object()?;
                    }
                    // (then as the others, but u16 n and n named faces, a name and the face
                    // each, where the others hold a u16)
                    // (16 or 20 bytes before them: where a name follows the count)
                    let named = |r: &Self, k: usize| {
                        let n = r.peek_u16_at(r.p + k + 20);
                        n > 0
                            && n < 10_000
                            && r.b.get(r.p + k + 22..r.p + k + 25) == Some(&[0xff, 0xfe, 0xff][..])
                    };
                    if let Some(k) = [20, 16, 18, 22].into_iter().find(|&k| named(self, k)) {
                        self.skip(k)?;
                        self.seq(id, "f64 g, f64 tol, u32 h")?;
                        // (u16 n and the faces, by name: each name then its faces; read on
                        // while a name or a face follows)
                        self.u16()?;
                        loop {
                            if self.b.get(self.p..self.p + 3) == Some(&[0xff, 0xfe, 0xff][..]) {
                                self.str()?;
                            } else if self.object_starts_at(self.p, false)
                                && self.class_at(self.p).is_some_and(|c| c == "moFaceRef_c")
                            {
                                self.object()?;
                            } else {
                                break;
                            }
                        }
                    }
                    let k = (0..=200)
                        .find(|&k| self.object_starts_at(self.p + k, false))
                        .unwrap_or(0);
                    return self.skip(k);
                }
                self.seq(id, "b20, f64 g, f64 tol, u32 h, u16 i, u32 pat1, u32 pat2")?;
                // 92 bytes (2022), 82 in 2018: the length after which the next object starts;
                // longer for an imported body, which names its file and format (up to the next
                // class definition then)
                // (2 in a 2018 part, where a hatch's class definition follows)
                let def_at = |r: &Self, k: usize| {
                    r.b.get(r.p + k..r.p + k + 2) == Some(&[0xff, 0xff][..])
                        && r.object_starts_at(r.p + k, false)
                };
                let short = [2].into_iter().filter(|&k| def_at(self, k));
                let k = short
                    .chain([92, 82, 84, 86, 88, 90, 94, 96, 80, 78])
                    .chain(60..=200)
                    .find(|&k| self.object_starts_at(self.p + k, false))
                    .or_else(|| {
                        let end = self.next_class_def();
                        (end - self.p <= 4096).then_some(end - self.p)
                    })
                    .unwrap_or(92);
                self.skip(k)
            })(),
            "gcXhatch_c" => self.seq(
                id,
                "str name, f64 angle, f64 scale, f64 c, u32 d, 11000:i32*2 e, 11000:u32 f",
            ),
            "moMaterial_c" => (|| {
                self.object()?;
                self.u8()?;
                // (a null model-data pointer, then u32 n bodies, u32 1 and their looks:
                // 2022-2023)
                if !self.legacy
                    && self.peek_u16() == 0
                    && (1..100_000).contains(&self.peek_u32_at(self.p + 2))
                    && self.peek_u32_at(self.p + 6) == 1
                {
                    return self.model_data(id, 2);
                }
                Ok(())
            })(),
            "moDensityParameter_c" => (|| {
                if self.object()? == Val::Null {
                    self.seq(
                        id,
                        "u32 a, u32 flags, i32 id, 22:u32 b, 10000:str comment, u16 d",
                    )?;
                    // (and the u32 in 2012-2014)
                    if self.mid() {
                        self.seq(id, "u32 b")?;
                    }
                }
                let v = self.f64()?;
                self.put(id, "value", v);
                Ok(())
            })(),
            "uoModelData_c" => self.model_data(id, 6),
            "moAtom_c" => (|| {
                // (a named atom's name is a node name holding the fields an unnamed one has
                // after its null)
                let named =
                    !self.legacy && self.class_at(self.p).is_some_and(|c| c == "moNodeName_c");
                self.part_node = named;
                self.object()?;
                self.part_node = false;
                if !named {
                    self.seq(
                        id,
                        "u32 a, u32 flags, i32 id, u32 b, 10000:str s, 22:u32 c0",
                    )?;
                    // (and the last u32 in 2012-2014)
                    if self.mid() {
                        self.seq(id, "u32 c0")?;
                    }
                }
                self.seq(
                    id,
                    "u32*2 c, u32 kind, u32 d, u32 n1, u32 n2, \
                     u32*3 e, u32 f, i32 g, u32 h, u32 k, u32 m, u32 six",
                )?;
                // (no u32 before these in some 2020 atoms: the 6 came 4 bytes sooner, an inner
                // atom after it)
                if !self.legacy
                    && !named
                    && self.objects[id].u("six") != Some(6)
                    && self.peek_u32_at(self.p - 8) == 6
                    && self.class_at(self.p - 4).is_some_and(|c| c == "moAtom_c")
                {
                    self.p -= 4;
                }
                // (kind 102: an inner atom, when there is one, holds the rest)
                if self.objects[id].u("kind") == Some(102)
                    && (self.legacy || self.object_starts_at(self.p, true))
                {
                    self.object()?;
                    return Ok(());
                }
                // (an atom holding another: the inner atom, which ends the outer's data)
                if self.class_at(self.p).is_some_and(|c| c == "moAtom_c") {
                    let inner = self.object()?;
                    self.put(id, "inner", inner);
                    return Ok(());
                }
                self.seq(id, "u32 version, u32 lastId, u32 count")?;
                let n = self.objects[id].u("count").unwrap_or(0) & 0xffff;
                // (n records of 32 bytes: u32 id, u32 a, …; 28 when a is 0)
                for _ in 0..n {
                    let short = self.peek_u32_at(self.p + 4) == 0;
                    self.skip(if short { 28 } else { 32 })?;
                }
                Ok(())
            })(),
            "moPrtExplViewManager_c" => (|| {
                self.feature(id)?;
                // (54 bytes; fewer in some parts, where it's the archive's last object and its
                // tail ends with the stream)
                let rem = self.b.len() - self.p;
                if !self.legacy && (8..54).contains(&rem) {
                    return self.skip(rem);
                }
                self.seq(id, "b8 a, i32*2 b, u16 c, u32 d, u32 e, b16 f, u32 g, b8 h")
            })(),
            "moAmbientLight_c" => (|| {
                self.feature(id)?;
                self.early_state()?;
                self.seq(id, LIGHT)
            })(),
            "moDirectionLight_c" => (|| {
                self.feature(id)?;
                self.early_state()?;
                self.seq(id, LIGHT)?;
                self.seq(id, "f64 lon, f64 lat")?;
                // 16 bytes; 14 in some (2018) parts: the next object says
                let light =
                    |r: &Self, at: usize| r.class_at(at).is_some_and(|c| c.ends_with("Light_c"));
                let k = if !self.legacy && !light(self, self.p + 16) && light(self, self.p + 14) {
                    14
                } else {
                    16
                };
                self.skip(k)
            })(),
            // a point light (2019): a light's bytes, then its position and a feature block
            // not split yet, up to the next object of a class read so far or declared there
            "moPointLight_c" => (|| {
                self.feature(id)?;
                self.early_state()?;
                self.seq(id, LIGHT)?;
                let k = (0..800)
                    .find(|&k| self.class_at(self.p + k).is_some())
                    .ok_or_else(|| ArchiveError::Other {
                        message: "point light: no next object".into(),
                        at: self.p,
                    })?;
                // (the last light of the environment folder: its node's remainder comes before
                // that object, its empty string 47 bytes in, then the tail)
                let q = self.p + k;
                let tail = [0xff, 0xfe, 0xff, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00];
                let end = (self.p + 47..q)
                    .rev()
                    .find(|&i| self.b.get(i..i + tail.len()) == Some(&tail[..]))
                    .map_or(q, |i| i - 47);
                self.p = end;
                Ok(())
            })(),
            "moEnvFolder_c" => (|| {
                self.feature(id)?;
                self.seq(id, "-10000:u32 a, 11000:u32 a, u16 b")
            })(),
            "moView_c" => self.view(id),
            "moAnnotationView_c" => (|| {
                self.view(id)?;
                self.seq(id, "b26 a, u32 b, 10000:u16 c")?;
                // (not in the sketch blocks' views of a 2018 part)
                if self.version < 12000 && self.inside("moSketchBlockMgr_c") {
                    return Ok(());
                }
                self.seq(id, "11000:i32 d, 11000:u32 e, 11000:i32*2 f")
            })(),
            // the equations: u16 n and the n relations, then (and in a layout not decoded, in
            // place of them) the units objects among its bytes up to the next class definition
            "moRelMgr_c" => (|| {
                let rel = |r: &Self| r.class_at(r.p + 2).is_some_and(|c| c == "moRelation_c");
                if rel(self) {
                    let n = self.u16()?;
                    let l = self.objects_n(n.into())?;
                    self.put(id, "relations", l);
                }
                // (then the manager's own bytes, up to the next class definition)
                self.rel_mgr()?;
                // (a byte short of it in 2012-2014)
                self.mid_to_next_class(4)
            })(),
            // an equation: its text, 6 bytes, the two sides, 8 bytes, the units, 12 bytes
            "moRelation_c" => (|| {
                self.seq(id, "str text, b6")?;
                let l = self.object()?;
                self.put(id, "lhs", l);
                let r = self.object()?;
                self.put(id, "rhs", r);
                self.seq(id, "b8, str units, b12")
            })(),
            // a side: u16 n, its n terms, the side's text, u32, u32, the relation (a reference)
            "moRelEquationSide_c" => (|| {
                let n = self.u16()?;
                if n > 10_000 {
                    return self.err(format!("{n} terms"));
                }
                let l = self.objects_n(n.into())?;
                self.put(id, "terms", l);
                self.seq(id, "str text, u32 a, u32 b")?;
                self.object()?;
                Ok(())
            })(),
            // terms: an operator or a number (text, 16 bytes); a global variable (u16, its
            // reference, text, 16 bytes); a dimension (u32, its reference, text, 16 bytes)
            "moRelOperator_c" | "moRelValue_c" => self.seq(id, "str text, b16"),
            // (a file property, "Width@Default": as a global variable)
            "moRelGlobalVar_c" | "moRelFileProperty_c" => (|| {
                self.u16()?;
                let r = self.object()?;
                self.put(id, "var", r);
                self.seq(id, "str text, b16")
            })(),
            "moRelDimension_c" => (|| {
                self.u32()?;
                let r = self.object()?;
                self.put(id, "dim", r);
                self.seq(id, "str text, b16")
            })(),
            "moGlobalVarRefWrapper_c" | "moCustomPropRefWrapper_c" => (|| {
                let r = self.object()?;
                self.put(id, "var", r);
                Ok(())
            })(),
            // the variable: its component, a version block (two i32 −12345), its value as text
            "moCompGlobalVar_c" => (|| {
                let c = self.object()?;
                self.put(id, "comp", c);
                self.skip_to_after_marks()?;
                self.seq(id, "str value")
            })(),
            // the property: its component, its name, a version block
            "moCompCustomProperty_c" => (|| {
                let c = self.object()?;
                self.put(id, "comp", c);
                self.skip_to_after_marks()
            })(),
            // the dimension: its value (metres or radians), its handle, a version block
            "moDimRefWrapper_c" => (|| {
                self.seq(id, "f64 value")?;
                let h = self.object()?;
                self.put(id, "handle", h);
                self.skip_to_after_marks()
            })(),
            "moFeatColorTab_c" => self.seq(id, "u32 a, u16 b, u32 c, b8 d"),
            "moSketchBlockMgr_c" => (|| {
                self.node_no_state = true;
                self.feature(id)?;
                self.seq(id, "b16 guid, u32 a, u32 b, b6 c")?;
                // (24 bytes more before the list in a 2017 part with sketch blocks, whose list
                // holds their views: where the list starts, within 80 bytes)
                if !self.object_starts_at(self.p, true)
                    && let Some(k) = (1..80).find(|&k| self.object_starts_at(self.p + k, false))
                {
                    self.skip(k)?;
                }
                self.object()?;
                self.seq(id, "u32 nextNumber, u32 d, 22:u32 n")?;
                let n = self.objects[id].u("n").unwrap_or(0);
                self.skip(4 * n as usize)?;
                // (26 bytes in 2015–2018)
                let early = !self.legacy && self.version != 0 && self.version < 12000;
                self.skip(if early { 26 } else { 30 })?;
                // (then, in a 2018 part with blocks, u32, u32 k and k block records (an id and a
                // u16), then bytes up to the next object, within 80)
                // (2 bytes on, in some)
                if !self.legacy && !self.object_starts_at(self.p, false) {
                    for o in [0, 2] {
                        let k = self.peek_u32_at(self.p + o + 4) as usize;
                        if self.peek_u32_at(self.p + o) == 1
                            && (1..100_000).contains(&k)
                            && let Some(d) = (0..80)
                                .find(|&d| self.object_starts_at(self.p + o + 8 + 6 * k + d, false))
                        {
                            return self.skip(o + 8 + 6 * k + d);
                        }
                    }
                }
                Ok(())
            })(),
            "moPMarkRecord_c" => self.pmark_config(id),
            // (no threads: 27 bytes in 2019, 31 in 2022, 39 in 2023, then the next object)
            "moCThreadRefMgr_c" if !self.legacy && self.no_threads().is_some() => {
                let k = self.no_threads().unwrap_or(0);
                self.skip(k)
            }
            "moCThreadRefMgr_c" => self.seq(id, &format!("b19 a, {THREADS_HEAD}, {THREADS}")),
            _ => return None,
        })
    }

    /// The length of a thread manager with no threads: zeros and small numbers up to the next
    /// object.
    fn no_threads(&self) -> Option<usize> {
        [31, 27, 39, 35, 43].into_iter().find(|&k| {
            self.object_starts_at(self.p + k, false)
                && self
                    .b
                    .get(self.p..self.p + k)
                    .is_some_and(|s| s.iter().all(|&c| c < 4))
        })
    }

    fn view(&mut self, id: usize) -> Res<()> {
        let n = self.str()?;
        self.put(id, "name", n);
        if self.u8()? != 0 {
            self.skip(72)?;
        }
        self.seq(
            id,
            "f64*3 t, f64 s, f64*3 t2, u16 a, f64 scale, b3 b, i32 c, f64 d, u32 e, u32 number, \
             -10000:b8, 10000-15000:b28, 15000:b32",
        )
    }

    fn pmark_config(&mut self, id: usize) -> Res<()> {
        // (k records of an id and a u16, then n features)
        self.seq(id, "u32 version, u32 b, u32 k")?;
        let k = self.objects[id].u("k").unwrap_or(0);
        if k > 10_000 {
            return self.err(format!("{k} mark records"));
        }
        self.skip(6 * k as usize)?;
        self.seq(id, "u32 n")?;
        let n = self.objects[id].u("n").unwrap_or(0);
        for _ in 0..n {
            self.feature(id)?;
        }
        let threads = format!("{THREADS_HEAD}, u16 x, {THREADS}");
        if self.legacy {
            return self.seq(id, &format!("b7 a, {threads}"));
        }
        self.seq(id, "u32 c2, u32 d, u32 e, u32 f, b16 g")?;
        self.object()?;
        self.seq(id, "u32 h, str s1, str s2")?;
        // (then the threads, which hold no objects: a few u32, per thread two ids and its data,
        // then up to 8 bytes. How many threads and where the u32 sit varies, so where a read
        // of one thread doesn't end at the next object, the bytes up to the next class
        // definition are stepped over.)
        if self.objects[id].u("version").unwrap_or(0) >= 4 {
            let at = self.p;
            let one: Res<bool> = (|| {
                self.seq(id, &format!("b11 a, {THREADS_HEAD}, u16 x, {THREADS}"))?;
                Ok(self.object_starts_at(self.p, false))
            })();
            if !matches!(one, Ok(true)) {
                self.p = at;
                let end = self.next_class_def();
                self.skip(end - at)?;
            }
        } else if !self.legacy && !self.object_starts_at(self.p, false) {
            // (version 3, a 2018 part's: 23 bytes, up to the next class definition)
            let end = self.next_class_def();
            if end - self.p <= 64 {
                self.skip(end - self.p)?;
            }
        }
        Ok(())
    }

    /// The part document: its node and members, named views, then whatever else it holds.
    /// In a 2012-2014 configuration, past bytes not split yet up to the next class's definition
    /// within `max` bytes (where no object starts here).
    fn mid_to_next_class(&mut self, max: usize) -> Res<()> {
        if self.mid()
            && self.peek_u16() != 0xffff
            && let Some(k) = (1..=max).find(|&k| {
                self.peek_u16_at(self.p + k) == 0xffff && self.class_at(self.p + k).is_some()
            })
        {
            self.skip(k)?;
        }
        Ok(())
    }

    /// A `uoModelData_c` object's bytes, or (`lead` 2, after a null pointer to one) the
    /// material's bytes that follow it: `lead` zero bytes, u32 n, the bodies' looks.
    fn model_data(&mut self, id: usize, lead: usize) -> Res<()> {
        // (a 2018 part with bodies of their own look: 6 bytes, u32 n and the n bodies'
        // looks, an index and visual properties each, then as the others from their
        // 28th byte)
        let n = self.peek_u32_at(self.p + lead);
        if !self.legacy
            && (1..100_000).contains(&n)
            && self.peek_u32_at(self.p + lead + 4) == 1
            && self
                .b
                .get(self.p..self.p + lead)
                .is_some_and(|z| z.iter().all(|&x| x == 0))
        {
            self.skip(lead + 4)?;
            // (each: u32, visual properties, the body, then its faces' ids and bytes up
            // to the next look, found by its two strings)
            let look_at = |r: &Self, q: usize| {
                r.b.get(q + 16..q + 19) == Some(&[0xff, 0xfe, 0xff][..])
                    && r.b.get(q + 20..q + 23) == Some(&[0xff, 0xfe, 0xff][..])
            };
            for i in 0..n {
                self.u32()?;
                self.visual(id)?;
                if self.object_starts_at(self.p, false) {
                    self.object()?;
                }
                if i + 1 < n {
                    let k = (0..96)
                        .find(|&k| look_at(self, self.p + k))
                        .ok_or_else(|| ArchiveError::Other {
                            message: "model data: no next body's look".into(),
                            at: self.p,
                        })?;
                    self.skip(k)?;
                } else {
                    // (the last one's ids: u32 k and k ids, i32 −1, 8 bytes, u32 k and
                    // k ids; where the body's read ended a few bytes short, found by
                    // the −1)
                    // (or a few bytes long: within 8 bytes either way)
                    let ids_at = |r: &Self, q: usize| {
                        let k = r.peek_u32_at(q) as usize;
                        (1..=64).contains(&k) && r.peek_u32_at(q + 4 + 4 * k) == u32::MAX
                    };
                    let here = self.p;
                    if let Some(q) = (here.saturating_sub(8)..=here + 8)
                        .min_by_key(|&q| q.abs_diff(here))
                        .filter(|_| !ids_at(self, here))
                        .and_then(|_| {
                            let mut qs: Vec<usize> = (here.saturating_sub(8)..=here + 8).collect();
                            qs.sort_by_key(|&q| q.abs_diff(here));
                            qs.into_iter().find(|&q| ids_at(self, q))
                        })
                    {
                        self.p = q;
                    }
                    let k = self.u32()?;
                    self.skip(4 * k.min(10_000) as usize + 4 + 8)?;
                    let k = self.u32()?;
                    self.skip(4 * k.min(10_000) as usize)?;
                }
            }
            // (then the model data's own bytes, fewer than the others': up to the
            // next object)
            if let Some(k) = (0..=80).find(|&k| self.object_starts_at(self.p + k, false)) {
                return self.skip(k);
            }
        }
        self.seq(id, "b28, 11000:b4, u32 a, u32*2 b, u32 c, u32 d")?;
        // (no atom after it, in a 2018 part: the atom's own block follows instead, a
        // version, last id, count and 32 bytes per entry)
        let v = self.peek_u32_at(self.p);
        if !self.legacy
            && !self.object_starts_at(self.p, false)
            && (8000..=20000).contains(&v)
            && self.peek_u32_at(self.p + 8) & 0xffff < 1000
        {
            self.seq(id, "u32 version, u32 lastId, u32 count")?;
            let n = self.objects[id].u("count").unwrap_or(0) & 0xffff;
            self.skip(32 * n as usize)?;
        }
        Ok(())
    }

    fn part(&mut self, id: usize) -> Res<()> {
        // (2011 and 2015–2017: u32, then the header object)
        if self.legacy || self.class_at(self.p + 4).is_some_and(|c| c == "moHeader_c") {
            self.seq(id, "u32 a")?;
            self.object()?;
        } else {
            self.seq(id, "u32 a, 22:u32 b, 22:u32 version")?;
        }
        self.part_node = true;
        // (13 objects, and any parameters at the part's level among them: a sheet-metal
        // part's)
        let mut n = 0;
        while n < 13 {
            let o = self.object()?;
            if !matches!(
                self.class_of(&o),
                Some("moLengthParameter_c" | "moAngleParameter_c")
            ) {
                n += 1;
            }
        }
        // (2017–2021: the part's list, when it's null, is still followed by its 4 bytes)
        if (10000..15000).contains(&self.version)
            && !self.object_starts_at(self.p, false)
            && self.b.get(self.p..self.p + 4) == Some(&[0, 0, 0, 0][..])
            && self.object_starts_at(self.p + 4, false)
        {
            self.skip(4)?;
        }
        self.object()?;
        loop {
            let t = self.peek_u16();
            let named =
                t == 0xffff && self.b.get(self.p + 6..self.p + 14) == Some(&b"moView_c"[..]);
            let known = self
                .classes
                .values()
                .find(|c| c.name == "moView_c")
                .is_some_and(|c| u32::from(t) == (0x8000 | c.index));
            if !named && !known {
                break;
            }
            self.object()?;
        }
        self.seq(id, "u8 b, u32 c, u32 d")?;
        for _ in 0..3 {
            self.object()?;
        }
        // (only objects: a reference or a null here is a misread's leftover)
        while self.p < self.b.len() {
            // (zero bytes before the next object in some 2018 parts: up to 16)
            if !self.legacy
                && !self.object_starts_at(self.p, false)
                && let Some(k) = (1..=16).find(|&k| {
                    self.b
                        .get(self.p..self.p + k)
                        .is_some_and(|z| z.iter().all(|&x| x == 0))
                        && self.object_starts_at(self.p + k, false)
                })
            {
                self.skip(k)?;
            }
            if !self.object_starts_at(self.p, false) {
                // (2021-2023: the part's own node data (2022: thread data) after the last object, and the view
                // classes defined in it (moAnnotationView_c, moPrtExplViewManager_c): the
                // classes before are known, and the features stream says where it starts)
                if !self.legacy && self.version >= 13000 {
                    self.p = self.b.len();
                    break;
                }
                return self.err("not an object");
            }
            self.object()?;
        }
        Ok(())
    }

    /// Document properties: not split yet. Steps over the bytes up to the next class definition,
    /// reading the length-unit objects its style records embed where they sit, and the
    /// parameters among them (a sheet-metal part's thickness: a new parameter, its new node and
    /// name).
    fn rel_mgr(&mut self) -> Res<()> {
        let tag_of = |r: &Self, name: &str| {
            r.classes
                .values()
                .find(|c| c.name == name)
                .map(|c| 0x8000 | c.index)
        };
        let tag = tag_of(self, "moLengthUserUnits_c");
        let node = tag_of(self, "moNodeName_c");
        let params = [
            tag_of(self, "moLengthParameter_c"),
            tag_of(self, "moAngleParameter_c"),
        ];
        let end = self.next_class_def();
        let mut p = self.p;
        while p + 2 < end {
            let w = u32::from(u16::from_le_bytes([self.b[p], self.b[p + 1]]));
            if params.contains(&Some(w))
                && node.is_some_and(|n| u32::from(self.peek_u16_at(p + 2)) == n)
                && self.b.get(p + 4..p + 7) == Some(&[0xff, 0xfe, 0xff][..])
            {
                self.p = p;
                self.object()?;
                p = self.p;
                continue;
            }
            if Some(w) == tag {
                let u = self.peek_u32_at(p + 2);
                let one = self.peek_u32_at(p + 6);
                let f = self
                    .b
                    .get(p + 10..p + 18)
                    .map(|s| f64::from_le_bytes(s.try_into().unwrap()))
                    .unwrap_or(f64::NAN);
                if u < 16 && one <= 1 && f.is_finite() && f > 0.0 && f < 1e3 {
                    self.p = p;
                    self.object()?;
                    p = self.p;
                    continue;
                }
            }
            p += 1;
        }
        self.p = end;
        Ok(())
    }

    /// Past a version block of an equation's term: its two i32 −12345 (within 1024 bytes, no
    /// class definition before them), then up to the string after them.
    fn skip_to_after_marks(&mut self) -> Res<()> {
        const TWO: [u8; 8] = [0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff];
        // (a dimension's display data before it: some 300 bytes)
        let end = self.b.len().min(self.p + 1024);
        let q = crate::container::find(&self.b[..end], &TWO, self.p)
            .filter(|&q| crate::archive::class_defs_in(&self.b[self.p..q]).is_empty())
            .ok_or_else(|| ArchiveError::Other {
                message: "equation term: no version block".into(),
                at: self.p,
            })?;
        let s = crate::container::find(
            &self.b[..self.b.len().min(q + 64)],
            &[0xff, 0xfe, 0xff],
            q + 8,
        )
        .ok_or_else(|| ArchiveError::Other {
            message: "equation term: no string after the version block".into(),
            at: q,
        })?;
        self.skip(s - self.p)
    }

    /// The offset of the next class definition (`FF FF`, schema, a name), or the end.
    pub(crate) fn next_class_def(&self) -> usize {
        let b = self.b;
        let mut i = self.p;
        while i + 7 <= b.len() {
            if b[i] == 0xff
                && b[i + 1] == 0xff
                && b[i + 2] <= 9
                && b[i + 3] == 0
                && (5..=0x40).contains(&b[i + 4])
                && b[i + 5] == 0
            {
                let n = b[i + 4] as usize;
                if let Some(name) = b.get(i + 6..i + 6 + n)
                    && (name[0].is_ascii_alphabetic() || name[0] == b'_')
                    && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    return i;
                }
            }
            i += 1;
        }
        b.len()
    }
}

/// Field names for [`Reader::seq`]: each name is allocated once for the program's life.
fn intern(s: &str) -> &'static str {
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut m = NAMES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(&k) = m.get(s) {
        return k;
    }
    let k: &'static str = Box::leak(s.to_string().into_boxed_str());
    m.insert(s.to_string(), k);
    k
}

/// A class name as a `&'static str` (the reader's role map holds them).
pub(crate) fn class_name(s: &str) -> &'static str {
    intern(s)
}
