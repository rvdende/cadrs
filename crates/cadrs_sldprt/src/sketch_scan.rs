//! Sketch geometry by record signature: the fallback for a sketch whose full decode stopped (a
//! layout of a version not fitted yet).
//!
//! Every sketch point and segment record starts with an attribute block whose first bytes are
//! a marker: `FF FF 1F 00 03` (SolidWorks 2022), `FF FF 07 00 01` (2011) or `FF FF 1F 00 01`
//! (versions in between). The block is 35 bytes, one object slot, and a tail (27 bytes, 19 in
//! 2011) ending in f64 1.0 (and, from 2012, eight zero bytes). After it:
//!
//! - a point: u16 kind (0x1e, 0x1f for the Origin's point, 0x12/0x16/0x1a for some tied to other
//!   geometry), f64 x, f64 y (metres);
//! - a segment: u16 start, u16 end, u16 a (0 = construction), u16 b, f64 −1.0, u32 type (0 line,
//!   1 arc, 0x10000/0x20000 flag bits; −1 a clockwise arc), and for an arc u16 centre. Start, end and centre index
//!   the sketch's points in the order they were written.
//!
//! From the EXP-079 `sketch-scan.js` of *SLDPRT format research* (blussyya; code Apache-2.0)
//! and the sketch markers of cadmpeg (Apache-2.0). The sketch's plane is the last component in
//! its bytes that names a plane feature, followed by its placement (u16, u32, has-rotation,
//! the 3×3 rotation).

/// A sketch's geometry as found by the scan (metres, sketch coordinates).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScannedSketch {
    /// (id, x, y, kind, tied to outside geometry).
    pub points: Vec<(u32, f64, f64, u16, bool)>,
    /// (start, end, construction, arc centre) as point indices.
    pub segments: Vec<(usize, usize, bool, Option<usize>)>,
    /// Each segment's id and curve identifier (the u32s 4 and 8 bytes before its marker).
    pub segment_ids: Vec<(i32, u32)>,
    /// A 3D sketch's points: (id, model-space position, metres); its segments index them.
    pub points3d: Vec<(u32, [f64; 3])>,
    /// The plane feature (id, stamp) and the placement rotation, when found.
    pub plane: Option<(u32, u32)>,
    pub rotation: Option<[[f64; 3]; 3]>,
    /// For a sketch on a face: its hidden plane's origin, normal and rotation (model space,
    /// metres).
    pub face_frame: Option<FaceFrame>,
    /// A face sketch's placement as the full decode reads it: the rotation (when stored) and
    /// the offset (metres).
    pub placement: Option<Placement>,
}

/// A plane reference found: (plane feature id, stamp) and the rotation stored with it.
type PlaneHit = ((u32, u32), Option<[[f64; 3]; 3]>);

/// A placement: the rotation (when stored) and the offset (metres).
pub type Placement = (Option<[[f64; 3]; 3]>, [f64; 3]);

/// A face sketch's hidden plane: origin, normal, and rotation when stored.
pub type FaceFrame = ([f64; 3], [f64; 3], Option<[[f64; 3]; 3]>);

/// Where objects of the classes the scan looks for start: their tags (class index known) or
/// definitions.
#[derive(Debug, Clone, Default)]
pub struct ClassTags {
    pub comp_ref_plane: Option<u32>,
    pub face_ref_pln_data: Option<u32>,
}

fn object_starts(b: &[u8], name: &str, index: Option<u32>) -> Vec<usize> {
    let mut out = Vec::new();
    // a definition: FF FF, schema, length, name; the object's data follows
    let mut from = 0;
    while let Some(i) = crate::container::find_at(b, name.as_bytes(), from) {
        from = i + 1;
        if i >= 6 && b[i - 6] == 0xff && b[i - 5] == 0xff && usize::from(b[i - 2]) == name.len() {
            out.push(i + name.len());
        }
    }
    if let Some(k) = index {
        let tag = [(k & 0xff) as u8, 0x80 | (k >> 8) as u8];
        let mut from = 0;
        while let Some(i) = crate::container::find_at(b, &tag, from) {
            from = i + 1;
            out.push(i + 2);
        }
    }
    out.sort_unstable();
    out
}

const MARKERS: [[u8; 5]; 3] = [
    [0xff, 0xff, 0x1f, 0x00, 0x03],
    [0xff, 0xff, 0x07, 0x00, 0x01],
    [0xff, 0xff, 0x1f, 0x00, 0x01],
];

/// A 2D sketch point record's kind: 0x1e mostly, 0x1f, and 0x12, 0x16 and 0x1a for points
/// tied to other geometry (a big sketch of 2024 holds all of them). The segments index every
/// one, so a kind left out shifts the points of all after it.
fn point_kind(k: u16) -> bool {
    k & !0x1f == 0 && k & 0x12 == 0x12
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn f64_at(b: &[u8], at: usize) -> Option<f64> {
    b.get(at..at + 8)
        .map(|s| f64::from_le_bytes(s.try_into().unwrap()))
}

/// A 3D sketch point's x, y, z at `a` (metres): finite, under 100 m, and each zero or a
/// normal number (a 2D sketch's tail bytes that happen to hold 0x0e give denormals).
fn point3d_at(b: &[u8], a: usize) -> Option<[f64; 3]> {
    let p = [f64_at(b, a)?, f64_at(b, a + 8)?, f64_at(b, a + 16)?];
    p.iter()
        .all(|v| *v == 0.0 || (v.is_normal() && v.abs() > 1e-12 && v.abs() < 100.0))
        .then_some(p)
}

/// Scans one sketch's bytes. `plane_ids` are the ids of the tree's plane features.
pub fn scan_sketch(b: &[u8], plane_ids: &[u32], tags: &ClassTags) -> ScannedSketch {
    let mut out = ScannedSketch::default();
    let mut short_tail: Option<bool> = None;
    let mut i = 0;
    while i + 5 <= b.len() {
        let Some(m) = MARKERS.iter().position(|m| b[i..].starts_with(m)) else {
            i += 1;
            continue;
        };
        // the bytes after the block: null object slot, else up to the tail's f64 1.0
        // the tail: 19 bytes in 2011 files, 27 later (also after the older marker, in 2022
        // parts): the one a point or segment record follows
        let record_at = |a: usize| {
            u16_at(b, a).is_some_and(point_kind)
                || (u16_at(b, a) == Some(0x0e) && point3d_at(b, a + 2).is_some())
                || f64_at(b, a + 8) == Some(-1.0)
        };
        // which tail: the one a record follows (2015 parts have the short one after the newer
        // marker too); a block with an object after it tells by what earlier blocks had
        let legacy = if u16_at(b, i + 35) == Some(0) {
            let l = if record_at(i + 37 + 27) {
                false
            } else if record_at(i + 37 + 19) {
                true
            } else {
                m == 1
            };
            short_tail = Some(l);
            l
        } else {
            short_tail.unwrap_or(m == 1)
        };
        let tail = if legacy { 19 } else { 27 };
        let after = if u16_at(b, i + 35) == Some(0) {
            i + 37 + tail
        } else {
            let pat: &[u8] = if legacy {
                &[0, 0, 0, 0, 0, 0, 0xf0, 0x3f]
            } else {
                &[0, 0, 0, 0, 0, 0, 0xf0, 0x3f, 0, 0, 0, 0, 0, 0, 0, 0]
            };
            match crate::container::find_at(&b[..b.len().min(i + 4000)], pat, i + 37) {
                Some(t) => t + pat.len(),
                None => {
                    i += 5;
                    continue;
                }
            }
        };
        let ext = u16_at(b, i + 35) != Some(0);
        // a segment first: one whose start is point 30 or 31 has 0x1e or 0x1f where a point
        // has its kind
        let segment = f64_at(b, after + 8) == Some(-1.0);
        match u16_at(b, after) {
            Some(k) if !segment && point_kind(k) => {
                if let (Some(x), Some(y)) = (f64_at(b, after + 2), f64_at(b, after + 10))
                    && x.is_finite()
                    && y.is_finite()
                    && x.abs() < 100.0
                    && y.abs() < 100.0
                {
                    let id = i.checked_sub(4).and_then(|p| u32_at(b, p)).unwrap_or(0);
                    out.points.push((id, x, y, k, ext));
                }
            }
            // a 3D sketch's point: kind 0x0e, then x, y, z (model space)
            Some(0x0e) if !segment => {
                if let Some(p) = point3d_at(b, after + 2) {
                    let id = i.checked_sub(4).and_then(|p| u32_at(b, p)).unwrap_or(0);
                    out.points3d.push((id, p));
                }
            }
            _ if segment => {
                let (s, e, a) = (u16_at(b, after), u16_at(b, after + 2), u16_at(b, after + 4));
                let t = u32_at(b, after + 16).unwrap_or(0);
                if let (Some(s), Some(e), Some(a)) = (s, e, a) {
                    // (an arc's type is 1, or u32 −1 in some: then its centre is a point too)
                    let centre = (t & 0xffff == 1 || t == u32::MAX)
                        .then(|| u16_at(b, after + 20))
                        .flatten()
                        .filter(|&c| t != u32::MAX || (c != s && usize::from(c) < 4096))
                        .map(usize::from);
                    // (a is 0 for construction geometry, and also for some that isn't: the
                    // first byte of the attributes' tail says, 4 for a segment, 8 more for a
                    // construction one, 1 more for one tied to outside geometry)
                    let construction = a == 0 && !(!ext && b.get(i + 37) == Some(&4));
                    // (a clockwise arc, type −1: its ends swapped, so that it runs
                    // counter-clockwise from start to end as the others do)
                    let (s, e) = if centre.is_some() && t == u32::MAX {
                        (e, s)
                    } else {
                        (s, e)
                    };
                    out.segments
                        .push((usize::from(s), usize::from(e), construction, centre));
                    let id = i
                        .checked_sub(4)
                        .and_then(|p| u32_at(b, p))
                        .map_or(0, |x| x as i32);
                    let curve = i.checked_sub(8).and_then(|p| u32_at(b, p)).unwrap_or(0);
                    out.segment_ids.push((id, curve));
                }
            }
            _ => {}
        }
        i = after.max(i + 5);
    }
    out.placement = placement(b);
    // a face sketch's hidden plane by its frame's signature, when its class isn't known: the
    // first plane frame whose normal is the placement's (a column of its rotation)
    if let Some((Some(r), _)) = out.placement
        && let Some((o, n, rot)) = scan_plane(b)
    {
        let col = |k: usize| [r[0][k], r[1][k], r[2][k]];
        let parallel = (0..3).any(|k| {
            let c = col(k);
            ((c[0] * n[0] + c[1] * n[1] + c[2] * n[2]).abs() - 1.0).abs() < 1e-9
        });
        if parallel {
            out.face_frame = Some((o, n, rot));
        }
    }
    // a sketch on a face: its hidden plane's data (the last one): origin, normal, has-rotation,
    // the rotation
    for at in object_starts(b, "moFaceRefPlnData_c", tags.face_ref_pln_data) {
        let v = |k: usize| f64_at(b, at + 8 * k);
        let (Some(o0), Some(o1), Some(o2), Some(n0), Some(n1), Some(n2)) =
            (v(0), v(1), v(2), v(3), v(4), v(5))
        else {
            continue;
        };
        let normal = [n0, n1, n2];
        let len = (n0 * n0 + n1 * n1 + n2 * n2).sqrt();
        if (len - 1.0).abs() > 1e-6
            || [o0, o1, o2]
                .iter()
                .any(|x| !x.is_finite() || x.abs() > 100.0)
        {
            continue;
        }
        let rot = match b.get(at + 48) {
            Some(1) => {
                let r: Vec<f64> = (0..9).filter_map(|k| f64_at(b, at + 49 + 8 * k)).collect();
                (r.len() == 9).then(|| [[r[0], r[1], r[2]], [r[3], r[4], r[5]], [r[6], r[7], r[8]]])
            }
            _ => None,
        };
        out.face_frame = Some(([o0, o1, o2], normal, rot));
    }
    // the plane: the last plane component naming a plane feature: sixteen ff bytes, a pad,
    // u32 id and stamp; then u16, u32, has-rotation and the rotation
    let ff = [0xffu8; 16];
    let plane_at = |q: usize| -> Option<PlaneHit> {
        for pad in [20usize, 16, 24] {
            let at = q + 16 + pad;
            let (Some(id), Some(stamp)) = (u32_at(b, at), u32_at(b, at + 4)) else {
                continue;
            };
            if plane_ids.contains(&id) && stamp > 0 {
                let r = at + 8 + 6;
                let mut rotation = None;
                if b.get(r) == Some(&1) {
                    let v: Vec<f64> = (0..9).filter_map(|k| f64_at(b, r + 1 + 8 * k)).collect();
                    if v.len() == 9 && v.iter().all(|x| x.abs() <= 1.0 + 1e-9) {
                        rotation =
                            Some([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]]);
                    }
                }
                return Some(((id, stamp), rotation));
            }
        }
        None
    };
    for c in object_starts(b, "moCompRefPlane_c", tags.comp_ref_plane) {
        let Some(q) = crate::container::find_at(&b[..b.len().min(c + 120)], &ff, c) else {
            continue;
        };
        if let Some((p, r)) = plane_at(q) {
            out.plane = Some(p);
            out.rotation = r;
        }
    }
    // the component's class unknown (pre-loaded from Config-N): any such run naming a plane;
    // not for a sketch on a face (its placement found), whose bytes name other planes
    if out.plane.is_none() && out.placement.is_none() && out.face_frame.is_none() {
        let mut from = 0;
        while let Some(q) = crate::container::find_at(b, &ff, from) {
            // the run's last sixteen bytes
            let mut e = q + 16;
            while b.get(e) == Some(&0xff) {
                e += 1;
            }
            from = e;
            if let Some((p, r)) = plane_at(e - 16) {
                out.plane = Some(p);
                out.rotation = r;
            }
        }
    }
    out
}

/// One placement at `p`: u8 has-rotation, the rotation (9 f64, orthonormal), the offset, the
/// scale 1.0. Returns the rotation, offset and the end.
fn one_placement(b: &[u8], p: usize) -> Option<(Placement, usize)> {
    let flag = *b.get(p)?;
    let (rot, at) = match flag {
        0 => (None, p + 1),
        1 => {
            let v: Vec<f64> = (0..9).filter_map(|k| f64_at(b, p + 1 + 8 * k)).collect();
            if v.len() != 9 {
                return None;
            }
            let r = [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]];
            let dot = |a: [f64; 3], c: [f64; 3]| a[0] * c[0] + a[1] * c[1] + a[2] * c[2];
            for i in 0..3 {
                for j in 0..3 {
                    let want = if i == j { 1.0 } else { 0.0 };
                    if (dot(r[i], r[j]) - want).abs() > 1e-6 {
                        return None;
                    }
                }
            }
            (Some(r), p + 73)
        }
        _ => return None,
    };
    let o: Vec<f64> = (0..3).filter_map(|k| f64_at(b, at + 8 * k)).collect();
    if o.len() != 3 || o.iter().any(|x| !x.is_finite() || x.abs() > 100.0) {
        return None;
    }
    if f64_at(b, at + 24) != Some(1.0) {
        return None;
    }
    Some(((rot, [o[0], o[1], o[2]]), at + 32))
}

/// A face sketch's placement: the last one followed (after 3 bytes) by its second placement,
/// as the full decode reads them.
fn placement(b: &[u8]) -> Option<Placement> {
    let one = [0, 0, 0, 0, 0, 0, 0xf0, 0x3f];
    let mut best = None;
    let mut single = None;
    let mut from = 0;
    while let Some(q) = crate::container::find_at(b, &one, from) {
        from = q + 1;
        // the scale of a first placement ends at q + 8; the flag is 33 or 105 bytes before
        for back in [33usize, 105] {
            let Some(p) = (q + 8).checked_sub(back) else {
                continue;
            };
            let Some(((rot, off), end)) = one_placement(b, p) else {
                continue;
            };
            if end != q + 8 || (rot.is_some()) != (back == 105) {
                continue;
            }
            if one_placement(b, end + 3).is_some() {
                best = Some((rot, off));
            } else if rot.is_some()
                && (u32_at(b, end + 3) == Some(4)
                    || (u32_at(b, end + 3).is_some_and(|n| (1..64).contains(&n))
                        && u32_at(b, end + 7) == Some(0xffff_fff9)))
            {
                // a 2016 part: no second placement, 3 bytes and u32 4 (as after a plane
                // sketch's; in a 2018 part's inserted features a small number and u32 −7); taken only
                // with a rotation,
                // and when no pair is found
                single = Some((rot, off));
            }
        }
    }
    best.or(single)
}

/// Sketches written in a configuration's own archive (`Config-N`): where the equation manager
/// refers to a sketch's dimension first, the dimension's handles, and with them the whole
/// sketch, are written there, followed by the dimension's name token (`"D1@Sketch3"`). Each is
/// scanned between the token before it and its name token, and named by that token's feature
/// (the first block of records for each).
pub fn config_sketches(b: &[u8]) -> Vec<(String, ScannedSketch)> {
    let mut out: Vec<(String, ScannedSketch)> = Vec::new();
    let mut prev = 0;
    let mut from = 0;
    while let Some(q) = crate::container::find_at(b, &[0xff, 0xfe, 0xff], from) {
        from = q + 1;
        let Some((t, e)) = crate::equations::counted_string(b, q) else {
            continue;
        };
        // a bare name token: "dimension@feature", nothing after the closing quote
        let Some(name) = t.strip_prefix('"').and_then(|x| x.strip_suffix('"')) else {
            continue;
        };
        let Some((_, feature)) = name.split_once('@') else {
            continue;
        };
        if name.contains('"') {
            continue;
        }
        let region = &b[prev..q];
        prev = e;
        if out.iter().any(|(f, _)| f == feature) {
            continue;
        }
        let sc = scan_sketch(region, &[], &ClassTags::default());
        if sc.points.len() > 1 {
            out.push((feature.to_string(), sc));
        }
    }
    out
}

/// A plane's frame found by signature in a plane feature's bytes (`moRefPlane_c` stepped
/// over): origin (finite, within 100 m), unit normal, has-rotation and, when set, an
/// orthonormal rotation that has the normal as a row; the first such frame.
pub fn scan_plane(b: &[u8]) -> Option<crate::sketch_scan::FaceFrame> {
    let unit = |v: [f64; 3]| ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 1.0).abs() < 1e-9;
    let v3 = |at: usize| -> Option<[f64; 3]> {
        Some([f64_at(b, at)?, f64_at(b, at + 8)?, f64_at(b, at + 16)?])
    };
    for p in 0..b.len().saturating_sub(49) {
        let (Some(o), Some(n)) = (v3(p), v3(p + 24)) else {
            break;
        };
        if !unit(n) || o.iter().any(|x| !x.is_finite() || x.abs() > 100.0) {
            continue;
        }
        // not a run of zeros or of denormals read as numbers
        if o.iter().chain(&n).any(|x| *x != 0.0 && x.abs() < 1e-30) {
            continue;
        }
        // not two rows of a rotation (a unit origin square to the normal)
        if unit(o) && (o[0] * n[0] + o[1] * n[1] + o[2] * n[2]).abs() < 1e-9 {
            continue;
        }
        let rot = match b[p + 48] {
            0 => None,
            1 => {
                let (Some(r0), Some(r1), Some(r2)) = (v3(p + 49), v3(p + 73), v3(p + 97)) else {
                    continue;
                };
                let dot = |a: [f64; 3], c: [f64; 3]| a[0] * c[0] + a[1] * c[1] + a[2] * c[2];
                let rows = [r0, r1, r2];
                let ortho = (0..3).all(|i| {
                    (0..3)
                        .all(|j| (dot(rows[i], rows[j]) - f64::from(u8::from(i == j))).abs() < 1e-6)
                });
                let has_normal = rows.iter().any(|r| (dot(*r, n).abs() - 1.0).abs() < 1e-9);
                if !ortho || !has_normal {
                    continue;
                }
                Some(rows)
            }
            _ => continue,
        };
        return Some((o, n, rot));
    }
    None
}

/// A reference axis found by signature in its feature's bytes (`moRefAxis_c`): two points, the
/// extents along the axis from a base point (adding up to the distance between the points), 0,
/// then ±1.0. Returns the points and the unit direction from
/// the first to the second.
pub fn scan_axis(b: &[u8]) -> Option<([f64; 3], [f64; 3], [f64; 3])> {
    let v3 = |at: usize| -> Option<[f64; 3]> {
        Some([f64_at(b, at)?, f64_at(b, at + 8)?, f64_at(b, at + 16)?])
    };
    for p in 0..b.len().saturating_sub(96) {
        let (Some(p0), Some(p1), Some(v), Some(d)) = (v3(p), v3(p + 24), v3(p + 48), v3(p + 72))
        else {
            break;
        };
        if p0
            .iter()
            .chain(&p1)
            .any(|x| !x.is_finite() || x.abs() > 100.0)
        {
            continue;
        }
        let e = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let len = (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
        if len < 1e-9 {
            continue;
        }
        // the extents along the axis (from a base point) add up to its length
        if (v[0].abs() + v[1].abs() - len).abs() < 1e-12 && v[2] == 0.0 && d[0].abs() == 1.0 {
            return Some((p0, p1, [e[0] / len, e[1] / len, e[2] / len]));
        }
    }
    None
}

/// A plane reference in a feature's bytes (a mirror's plane): sixteen `ff` bytes, a pad of 20,
/// 16 or 24, then the plane feature's id (one of `plane_ids`) and a non-zero stamp; the last.
pub fn scan_plane_ref(b: &[u8], plane_ids: &[u32]) -> Option<(u32, u32)> {
    let ff = [0xffu8; 16];
    let mut out = None;
    let mut from = 0;
    while let Some(q) = crate::container::find_at(b, &ff, from) {
        let mut e = q + 16;
        while b.get(e) == Some(&0xff) {
            e += 1;
        }
        from = e;
        for pad in [20usize, 16, 24] {
            let at = e + pad;
            if let (Some(id), Some(stamp)) = (u32_at(b, at), u32_at(b, at + 4))
                && plane_ids.contains(&id)
                && stamp > 0
            {
                out = Some((id, stamp));
                break;
            }
        }
    }
    out
}
