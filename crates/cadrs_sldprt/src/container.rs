//! The two containers a SolidWorks document comes in, and the streams inside them.
//!
//! - **Modern** (SolidWorks 2015 and later; bytes 4..8 are `00 00 00 04`): a ZIP archive in
//!   disguise. After an 8-byte file header come local headers at ZIP's field positions (but with
//!   a per-file signature), raw DEFLATE data, a central directory and an end record. Stored
//!   offsets count from byte 8, stream names are rotated left by `byte 7 & 7` bits, and filler
//!   that imitates headers and end records sits between the real ones. The real end record is
//!   the one that sits exactly where its own directory offset and size say the directory ends,
//!   and whose directory walks consistently.
//! - **Legacy** (SolidWorks 2011 to 2014): a Microsoft compound file (OLE2 / CFB), names in
//!   plain UTF-16, data mostly compressed in a frame of its own ([`sections`]).
//!
//! Layout from *SLDPRT format research* by blussyya (CC BY-SA 4.0), §1 "The container", and
//! its Apache-2.0 reference reader (solidworks-converters, `src/container/`).

use std::collections::BTreeMap;
use std::io::Read;

/// The bound on any one stream or decompressed payload.
pub const MAX_STREAM: usize = 128 << 20;

/// Which container a document came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    Modern,
    Ole,
}

/// A document's named streams, decompressed (modern) or raw (OLE).
#[derive(Debug, Clone)]
pub struct Streams {
    pub kind: ContainerKind,
    pub streams: BTreeMap<String, Vec<u8>>,
}

impl Streams {
    /// Whether `bytes` look like a SolidWorks document: the modern archive's marker at bytes
    /// 4..8, or an OLE compound file holding a `Config-0-Partition` or `Contents` stream name.
    pub fn is_container(bytes: &[u8]) -> bool {
        if bytes.len() >= 30 && bytes[4..8] == [0, 0, 0, 4] {
            // `Contents/`, each byte rotated as the names are.
            let marker = [0x34, 0xf6, 0xe6, 0x47, 0x56, 0xe6, 0x47, 0x37, 0xf2];
            return find(&bytes[..bytes.len().min(4096)], &marker, 0).is_some();
        }
        bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
            && Self::read(bytes).is_ok_and(|s| s.names().any(|n| n.ends_with("-Partition")))
    }

    /// Reads every stream of a SolidWorks document.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
            return Ok(Self {
                kind: ContainerKind::Ole,
                streams: ole_streams(bytes)?,
            });
        }
        if bytes.len() >= 30 && bytes[4..8] == [0, 0, 0, 4] {
            return Ok(Self {
                kind: ContainerKind::Modern,
                streams: modern_streams(bytes)?,
            });
        }
        Err(
            "not a SolidWorks document (neither a SolidWorks archive nor an OLE compound file)"
                .into(),
        )
    }

    /// The stream called `name`, or whose path ends in `/name`.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        if let Some(s) = self.streams.get(name) {
            return Some(s);
        }
        self.streams
            .iter()
            .find(|(k, _)| k.rsplit('/').next() == Some(name))
            .map(|(_, v)| v.as_slice())
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.streams.keys().map(String::as_str)
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]) as usize)
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

/// CRC-32 (IEEE), as ZIP checks a stream.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn inflate_raw(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    if expected > MAX_STREAM {
        return Err(format!("a stream states {expected} bytes"));
    }
    let mut out = Vec::with_capacity(expected);
    flate2::read::DeflateDecoder::new(data)
        .take(MAX_STREAM as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("DEFLATE: {e}"))?;
    Ok(out)
}

/// A zlib stream (RFC 1950), its Adler-32 checked.
pub(crate) fn inflate_zlib(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    if expected > MAX_STREAM {
        return Err(format!("a chunk states {expected} bytes"));
    }
    let mut out = Vec::with_capacity(expected);
    flate2::read::ZlibDecoder::new(data)
        .take(MAX_STREAM as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("zlib: {e}"))?;
    Ok(out)
}

const BASE: usize = 8;

struct Entry {
    name: String,
    crc: u32,
    packed: usize,
    size: usize,
    data_start: usize,
}

/// Walks `count` central records from `p`; `None` as soon as one doesn't fit.
fn walk_directory(b: &[u8], mut p: usize, count: usize, end: usize) -> Option<Vec<Entry>> {
    let key = u32::from(b[7] & 7);
    let (mut csig, mut lsig) = (0, 0);
    let mut out = Vec::with_capacity(count);
    for k in 0..count {
        if p + 46 > end {
            return None;
        }
        let sig = u32_at(b, p)?;
        if k == 0 {
            csig = sig;
        } else if sig != csig {
            return None;
        }
        if u16_at(b, p + 6)? != 20 || u16_at(b, p + 10)? != 8 {
            return None;
        }
        let name_len = u16_at(b, p + 28)?;
        let rec_end = p + 46 + name_len + u16_at(b, p + 30)? + u16_at(b, p + 32)?;
        if rec_end > end {
            return None;
        }
        let h = u32_at(b, p + 42)? + BASE;
        if h + 30 + name_len > b.len() {
            return None;
        }
        let ls = u32_at(b, h)?;
        if k == 0 {
            lsig = ls;
        } else if ls != lsig {
            return None;
        }
        // The local header repeats the record's CRC, sizes and name.
        if u32_at(b, h + 14)? != u32_at(b, p + 16)?
            || u32_at(b, h + 18)? != u32_at(b, p + 20)?
            || u32_at(b, h + 22)? != u32_at(b, p + 24)?
            || u16_at(b, h + 26)? != name_len
        {
            return None;
        }
        if b[h + 30..h + 30 + name_len] != b[p + 46..p + 46 + name_len] {
            return None;
        }
        let name: String = b[p + 46..p + 46 + name_len]
            .iter()
            .map(|&c| char::from(c.rotate_left(key)))
            .collect();
        let data_start = h + 30 + name_len + u16_at(b, h + 28)?;
        let packed = u32_at(b, p + 20)?;
        if data_start + packed > b.len() {
            return None;
        }
        out.push(Entry {
            name,
            crc: u32_at(b, p + 16)? as u32,
            packed,
            size: u32_at(b, p + 24)?,
            data_start,
        });
        p = rec_end;
    }
    Some(out)
}

/// The directory: the end record that sits exactly at `8 + offset + size` and whose records walk.
fn read_directory(b: &[u8]) -> Option<Vec<Entry>> {
    if b.len() < BASE + 22 {
        return None;
    }
    for at in (BASE..=b.len() - 22).rev() {
        if b[at + 4..at + 8] != [0, 0, 0, 0] || b[at + 20..at + 22] != [0, 0] {
            continue;
        }
        let count = u16_at(b, at + 8)?;
        if count == 0 || count != u16_at(b, at + 10)? {
            continue;
        }
        let (size, off) = (u32_at(b, at + 12)?, u32_at(b, at + 16)?);
        if BASE + off + size != at {
            continue;
        }
        if let Some(entries) = walk_directory(b, BASE + off, count, at) {
            return Some(entries);
        }
    }
    None
}

fn modern_streams(b: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let entries = read_directory(b).ok_or("the SolidWorks archive has no readable directory")?;
    let mut out = BTreeMap::new();
    for e in entries {
        if e.size == 0 || out.contains_key(&e.name) {
            continue;
        }
        let data = inflate_raw(&b[e.data_start..e.data_start + e.packed], e.size)
            .map_err(|err| format!("stream {}: {err}", e.name))?;
        if data.len() != e.size {
            return Err(format!("stream {}: wrong inflated size", e.name));
        }
        if crc32(&data) != e.crc {
            return Err(format!("stream {}: CRC-32 mismatch", e.name));
        }
        out.insert(e.name, data);
    }
    Ok(out)
}

/// The streams of an OLE2 compound file ([MS-CFB]), versions 3 and 4, read strictly.
fn ole_streams(b: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    // an embedded compound file can end partway through its last sector: pad it
    let padded;
    let b = if b.len() >= 512 && b.len() % 512 != 0 {
        let ss = 1usize << u16_at(b, 30).unwrap_or(9).min(12);
        let mut v = b.to_vec();
        v.resize(b.len().div_ceil(ss) * ss, 0);
        padded = v;
        &padded[..]
    } else {
        b
    };
    const END: usize = 0xffff_fffe;
    const FREE: usize = 0xffff_ffff;
    let bad = |m: &str| format!("OLE: {m}");
    let u = |at: usize| u32_at(b, at).ok_or_else(|| bad("truncated header"));
    let h = |at: usize| u16_at(b, at).ok_or_else(|| bad("truncated header"));
    if b.len() < 512 {
        return Err(bad("truncated header"));
    }
    let version = h(26)?;
    let shift = h(30)?;
    if h(28)? != 0xfffe || !((version == 3 && shift == 9) || (version == 4 && shift == 12)) {
        return Err(bad("unsupported header"));
    }
    let ss = 1usize << shift;
    let sectors = b.len() / ss - 1;
    let sector = |i: usize| -> Result<&[u8], String> {
        if i >= sectors {
            return Err(bad("sector out of range"));
        }
        Ok(&b[(i + 1) * ss..(i + 2) * ss])
    };
    let words = |s: &[u8]| -> Vec<usize> {
        (0..s.len() / 4)
            .map(|i| u32_at(s, i * 4).unwrap())
            .collect()
    };

    let mut ids: Vec<usize> = (0..109).map(|i| u(76 + i * 4)).collect::<Result<_, _>>()?;
    ids.retain(|&i| i != FREE);
    let mut next = u(68)?;
    let difat = u(72)?;
    for _ in 0..difat {
        let w = words(sector(next)?);
        ids.extend(w[..w.len() - 1].iter().copied().filter(|&x| x != FREE));
        next = w[w.len() - 1];
    }
    if ids.len() != u(44)? {
        return Err(bad("FAT sector count"));
    }
    let mut fat = Vec::new();
    for id in ids {
        fat.extend(words(sector(id)?));
    }
    let chain = |start: usize,
                 table: &[usize],
                 unit: usize,
                 get: &dyn Fn(usize) -> Result<Vec<u8>, String>,
                 size: Option<usize>|
     -> Result<Vec<u8>, String> {
        if size.is_some_and(|s| s > MAX_STREAM) {
            return Err(bad("stream too large"));
        }
        let mut out = Vec::new();
        let mut i = start;
        let mut steps = 0;
        while i != END {
            if i >= table.len() || steps > table.len() {
                return Err(bad("broken or cyclic chain"));
            }
            out.extend(get(i)?);
            if out.len() > MAX_STREAM + unit {
                return Err(bad("chain too long"));
            }
            i = table[i];
            steps += 1;
        }
        if let Some(s) = size {
            if out.len() < s {
                return Err(bad("chain shorter than its stream"));
            }
            out.truncate(s);
        }
        Ok(out)
    };
    let big = |i: usize| sector(i).map(<[u8]>::to_vec);
    let directory = chain(u(48)?, &fat, ss, &big, None)?;

    struct Dir {
        name: String,
        kind: u8,
        start: usize,
        size: usize,
    }
    let mut entries = Vec::new();
    for o in (0..directory.len().saturating_sub(127)).step_by(128) {
        let d = &directory[o..o + 128];
        let kind = d[66];
        if kind == 0 {
            continue;
        }
        let len = u16_at(d, 64).unwrap();
        if !(2..=64).contains(&len) || len % 2 != 0 {
            return Err(bad("directory name"));
        }
        let units: Vec<u16> = (0..(len - 2) / 2)
            .map(|k| u16_at(d, k * 2).unwrap() as u16)
            .collect();
        let lo = u32_at(d, 120).unwrap();
        let hi = if version == 4 {
            u32_at(d, 124).unwrap()
        } else {
            0
        };
        entries.push(Dir {
            name: String::from_utf16_lossy(&units),
            kind,
            start: u32_at(d, 116).unwrap(),
            // `usize` is 32 bits in a page: a size past it can't be read there anyway.
            size: usize::try_from(((hi as u64) << 32) | lo as u64).unwrap_or(usize::MAX),
        });
    }
    let root = entries
        .iter()
        .find(|e| e.kind == 5)
        .ok_or_else(|| bad("no root"))?;
    let mini = chain(root.start, &fat, ss, &big, Some(root.size))?;
    let mfat = words(&chain(u(60)?, &fat, ss, &big, Some(u(64)? * ss))?);
    let small = |i: usize| {
        mini.get(i * 64..(i + 1) * 64)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| bad("mini sector out of range"))
    };
    let mut out = BTreeMap::new();
    for e in entries.iter().filter(|e| e.kind == 2) {
        let data = if e.size == 0 {
            Vec::new()
        } else if e.size >= 4096 {
            chain(e.start, &fat, ss, &big, Some(e.size))?
        } else {
            chain(e.start, &mfat, 64, &small, Some(e.size))?
        };
        out.entry(e.name.clone()).or_insert(data);
    }
    Ok(out)
}

/// The GUID every Parasolid section (and the legacy compressed frame) carries.
pub const SECTION_GUID: [u8; 16] = [
    0x23, 0x1d, 0xd5, 0x71, 0xda, 0x81, 0x48, 0xa2, 0xa8, 0x58, 0x98, 0xb2, 0x1b, 0x89, 0xef, 0x99,
];

/// A section of a partition stream: `u32 size | GUID | chunks | 8 zero bytes`, each chunk
/// `u32 inflated | u32 compressed | zlib`. Returns the joined payload and the section's end.
pub fn section(b: &[u8], pos: usize) -> Result<(Vec<u8>, usize), String> {
    let size = u32_at(b, pos).ok_or("section cut short")?;
    if b.get(pos + 4..pos + 20) != Some(&SECTION_GUID[..]) {
        return Err("no section GUID".into());
    }
    let end = pos + 4 + size;
    if end > b.len() || size < 24 {
        return Err(format!("section claims {size} bytes"));
    }
    let chunks_end = end - 8;
    let mut p = pos + 20;
    let mut out = Vec::new();
    while p < chunks_end {
        let full = u32_at(b, p).ok_or("chunk header")?;
        let packed = u32_at(b, p + 4).ok_or("chunk header")?;
        if packed == 0 || p + 8 + packed > chunks_end {
            return Err("chunk length".into());
        }
        if out.len() + full > MAX_STREAM {
            return Err("section too large".into());
        }
        let z = inflate_zlib(&b[p + 8..p + 8 + packed], full)?;
        if z.len() != full {
            return Err("chunk inflated length".into());
        }
        out.extend(z);
        p += 8 + packed;
    }
    if b[chunks_end..end].iter().any(|&x| x != 0) {
        return Err("section tail not zero".into());
    }
    Ok((out, end))
}

/// Every section chained from `pos` until the stream ends or a frame doesn't validate.
pub fn sections(b: &[u8], mut pos: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while pos + 28 <= b.len() {
        match section(b, pos) {
            Ok((data, end)) => {
                out.push(data);
                pos = end;
            }
            Err(_) => break,
        }
    }
    out
}

/// Every section embedded anywhere in `b` (streams with other data between sections).
pub fn embedded_sections(b: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(g) = find(b, &SECTION_GUID, from) {
        from = g + 1;
        if g < 4 {
            continue;
        }
        if let Ok((data, _)) = section(b, g - 4) {
            out.push(data);
        }
    }
    out
}

/// [`embedded_sections`], each with the name written before it (the feature's or body's name,
/// a counted string: `Importée112` in `LocalBodies`), when one is.
pub fn named_sections(b: &[u8]) -> Vec<(Option<String>, Vec<u8>)> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut prev_end = 0;
    while let Some(g) = find(b, &SECTION_GUID, from) {
        from = g + 1;
        if g < 4 {
            continue;
        }
        if let Ok((data, end)) = section(b, g - 4) {
            // the last counted string between the previous section and this one
            let head = &b[prev_end.min(g - 4)..g - 4];
            let mut name = None;
            let mut i = 0;
            while let Some(q) = find_at(head, &[0xff, 0xfe, 0xff], i) {
                i = q + 1;
                if let Some((t, _)) = crate::equations::counted_string(head, q)
                    && !t.is_empty()
                {
                    name = Some(t);
                }
            }
            out.push((name, data));
            prev_end = end;
        }
    }
    out
}

/// Where `pat` first occurs in `b` at or after `from`.
pub fn find_at(b: &[u8], pat: &[u8], from: usize) -> Option<usize> {
    find(b, pat, from)
}

/// Where `pat` first occurs in `b`.
pub fn find_bytes_at(b: &[u8], pat: &[u8]) -> Option<usize> {
    find(b, pat, 0)
}

/// Whether `pat` occurs in `b`.
pub fn find_bytes(b: &[u8], pat: &[u8]) -> bool {
    find(b, pat, 0).is_some()
}

pub(crate) fn find(b: &[u8], pat: &[u8], from: usize) -> Option<usize> {
    if pat.is_empty() || b.len() < pat.len() {
        return None;
    }
    (from..=b.len() - pat.len()).find(|&i| &b[i..i + pat.len()] == pat)
}
