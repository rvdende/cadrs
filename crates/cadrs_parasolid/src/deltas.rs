//! A partition's rollback history: the deltas transmit SolidWorks stores after a
//! `Config-N-Partition`'s partition section, and its replay to the state at an earlier mark
//! (the body as it was after a feature).
//!
//! Layout (cadmpeg's `siemens_nx.md` §4.2 and `sldprt.md` §3.4): a binary transmit header
//! (`TRANSMIT FILE (deltas)`), a PARTITION node and the current PMARK without status bytes, then
//! sections closed by a terminator (`00 01 00 01`):
//!
//! ```text
//! leading       = node* T
//! map_section   = map_prefix node* T          map_prefix = (index, kind:u16)* null terminal:4
//! pmark_section = pmark+ node* T
//! stream        = leading map_section (pmark_section map_section)* (T | pmark_section) EOF
//! ```
//!
//! Ordinary nodes are written as in a binary transmit, with a status byte after every pointer.
//! The partition is the state at the current mark. The delta of the current mark is the leading
//! section with the first map section; the delta of each PMARK section's last PMARK is that
//! section with the map section after it. A main-line delta is backward: replaying it removes
//! the nodes its map names (made by the change into the mark), adds its leading/PMARK section's
//! nodes back and replaces nodes by its map section's older images, giving the state at the
//! `preceding` mark.

use std::collections::HashMap;

use crate::xt::{self, Node, Reader, SchemaState, Value, XtFile};

/// A partition mark.
#[derive(Debug, Clone, Default)]
pub struct Pmark {
    pub index: usize,
    pub preceding: usize,
    pub first_following: usize,
    pub next_sibling: usize,
    pub prev_sibling: usize,
    pub n_new: u32,
    pub n_del: u32,
    pub n_copy_mod: u32,
    pub delta_key: u32,
    pub forward: bool,
    /// The mark's identifier: what SolidWorks' feature records name.
    pub identifier: u32,
}

/// One mark's change: restored nodes (absent at the mark, present before it), the nodes it
/// created (by index and kind), and older images of nodes present at both.
#[derive(Debug, Clone, Default)]
pub struct Delta {
    pub restored: Vec<Node>,
    pub created: Vec<(usize, u16)>,
    pub older: Vec<Node>,
}

/// A deltas transmit, read.
#[derive(Debug, Clone)]
pub struct Deltas {
    pub header: xt::Header,
    /// PARTITION: its index, current PMARK, highest id.
    pub partition: (usize, usize, u32),
    pub current: Pmark,
    /// Every PMARK, by index.
    pub pmarks: HashMap<usize, Pmark>,
    /// The delta of each mark that has one, by PMARK index.
    pub deltas: HashMap<usize, Delta>,
    /// Node type names declared by the stream.
    pub names: HashMap<u16, String>,
}

type R<T> = Result<T, String>;

fn u32_of(r: &mut Reader) -> R<u32> {
    Ok(r.int('d')? as u32)
}

/// A PMARK's fields (no status bytes), after its type and first-use byte.
fn read_pmark(r: &mut Reader) -> R<Pmark> {
    Ok(Pmark {
        index: r.ptr()?,
        preceding: r.ptr()?,
        first_following: r.ptr()?,
        next_sibling: r.ptr()?,
        prev_sibling: r.ptr()?,
        n_new: u32_of(r)?,
        n_del: u32_of(r)?,
        n_copy_mod: u32_of(r)?,
        delta_key: u32_of(r)?,
        forward: r.byte()? != 0,
        identifier: u32_of(r)?,
    })
}

/// Reads a deltas transmit.
pub fn parse_deltas(raw: &[u8]) -> R<Deltas> {
    let mut r = Reader::new(raw, true);
    let header = xt::read_header(&mut r)?;
    if !header.description.contains("(deltas)") {
        return Err("not a deltas transmit".into());
    }
    let mut st = SchemaState::new();
    st.names.insert(2, "WORKSPACE".into());
    st.names.insert(3, "PARTITION".into());
    st.names.insert(4, "PMARK".into());
    // PARTITION and the current PMARK, each with its first-use byte
    if r.int('n')? != 3 {
        return Err("deltas: no PARTITION first".into());
    }
    if r.byte()? != 0xff {
        return Err("deltas: PARTITION with a schema edit".into());
    }
    let partition = (r.ptr()?, r.ptr()?, u32_of(&mut r)?);
    if r.int('n')? != 4 {
        return Err("deltas: no current PMARK".into());
    }
    if r.byte()? != 0xff {
        return Err("deltas: PMARK with a schema edit".into());
    }
    let current = read_pmark(&mut r)?;
    r.status = true;
    let mut pmarks = HashMap::new();
    pmarks.insert(current.index, current.clone());
    let mut deltas: HashMap<usize, Delta> = HashMap::new();

    // nodes up to a terminator
    let nodes_to_t = |r: &mut Reader, st: &mut SchemaState, first: Option<i64>| -> R<Vec<Node>> {
        let mut out = Vec::new();
        let mut t = match first {
            Some(t) => t,
            None => r.int('n')?,
        };
        loop {
            let start = r.p;
            if t == 1 {
                if r.ptr()? != 0 {
                    return Err(format!("deltas: bad terminator at {start}"));
                }
                return Ok(out);
            }
            if t == 3 || t == 4 {
                return Err(format!("deltas: node kind {t} inside a section at {start}"));
            }
            if t == 2 && !st.names.contains_key(&2) {
                st.names.insert(2, "WORKSPACE".into());
            }
            out.push(read_node_t(r, &header, st, t, start)?);
            t = r.int('n')?;
        }
    };
    let map_prefix = |r: &mut Reader| -> R<Vec<(usize, u16)>> {
        let mut out = Vec::new();
        loop {
            let idx = r.ptr()?;
            if idx == 0 {
                r.bytes(4)?;
                return Ok(out);
            }
            let kind = r.int('n')?;
            out.push((idx, kind as u16));
        }
    };

    // the current mark's delta: leading section, first map section
    let restored = nodes_to_t(&mut r, &mut st, None)?;
    let created = map_prefix(&mut r)?;
    let older = nodes_to_t(&mut r, &mut st, None)?;
    deltas.insert(
        current.index,
        Delta {
            restored,
            created,
            older,
        },
    );
    loop {
        if r.p >= r.buf().len() {
            break;
        }
        let t = r.int('n')?;
        if t == 1 {
            // the final terminator
            r.ptr()?;
            break;
        }
        if t != 4 {
            return Err(format!(
                "deltas: expected a PMARK section, found kind {t} at {}",
                r.p - 2
            ));
        }
        // one or more PMARKs, then nodes up to T
        let mut last = read_pmark(&mut r)?;
        pmarks.insert(last.index, last.clone());
        let mut t = r.int('n')?;
        while t == 4 {
            last = read_pmark(&mut r)?;
            pmarks.insert(last.index, last.clone());
            t = r.int('n')?;
        }
        let restored = nodes_to_t(&mut r, &mut st, Some(t))?;
        if r.p >= r.buf().len() {
            // the initial mark's section at EOF holds no node
            deltas.insert(
                last.index,
                Delta {
                    restored,
                    ..Default::default()
                },
            );
            break;
        }
        let created = map_prefix(&mut r)?;
        let older = nodes_to_t(&mut r, &mut st, None)?;
        deltas.insert(
            last.index,
            Delta {
                restored,
                created,
                older,
            },
        );
    }
    Ok(Deltas {
        header,
        partition,
        current,
        pmarks,
        deltas,
        names: st.names,
    })
}

fn read_node_t(
    r: &mut Reader,
    header: &xt::Header,
    st: &mut SchemaState,
    t: i64,
    start: usize,
) -> R<Node> {
    xt::read_node(r, header, st, t, start)
}

impl Deltas {
    /// The PMARK whose identifier is `mark`.
    pub fn mark(&self, mark: u32) -> Option<&Pmark> {
        self.pmarks.values().find(|p| p.identifier == mark)
    }

    /// The main line's marks, current first, back to the initial mark.
    pub fn main_line(&self) -> Vec<&Pmark> {
        let mut out = Vec::new();
        let mut m = self.pmarks.get(&self.current.index);
        while let Some(p) = m {
            out.push(p);
            if out.len() > self.pmarks.len() {
                break;
            }
            m = self.pmarks.get(&p.preceding);
        }
        out
    }
}

/// The partition as it was at mark `mark` (a PMARK identifier on the main line): the
/// partition's nodes with the backward deltas of every later mark replayed.
pub fn replay(partition: &XtFile, deltas: &Deltas, mark: u32) -> R<XtFile> {
    let mut state: HashMap<usize, Node> = partition
        .nodes
        .iter()
        .map(|n| (n.index, n.clone()))
        .collect();
    let line = deltas.main_line();
    if !line.iter().any(|p| p.identifier == mark) {
        let known: Vec<u32> = line.iter().map(|p| p.identifier).collect();
        return Err(format!(
            "mark {mark} is not on the partition's main line ({known:?})"
        ));
    }
    for p in line {
        if p.identifier == mark {
            break;
        }
        if p.forward {
            return Err(format!(
                "mark {} on the main line has a forward delta",
                p.identifier
            ));
        }
        let Some(d) = deltas.deltas.get(&p.index) else {
            continue;
        };
        for (idx, _) in &d.created {
            state.remove(idx);
        }
        for n in &d.restored {
            state.insert(n.index, n.clone());
        }
        for n in &d.older {
            state.insert(n.index, n.clone());
        }
    }
    let mut nodes: Vec<Node> = state.into_values().collect();
    nodes.sort_by_key(|n| n.index);
    let by_index = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.index, i))
        .collect();
    let mut names = partition.names.clone();
    for (k, v) in &deltas.names {
        names.entry(*k).or_insert_with(|| v.clone());
    }
    Ok(XtFile {
        header: partition.header.clone(),
        nodes,
        by_index,
        names,
    })
}

/// The partition (`partition`, transmit bytes) as it was at `mark`, from its deltas sections.
pub fn partition_at_mark(partition: &[u8], deltas: &[&[u8]], mark: u32) -> R<XtFile> {
    let base = xt::parse(partition)?;
    for d in deltas {
        let ds = parse_deltas(d)?;
        if ds.mark(mark).is_some() {
            return replay(&base, &ds, mark);
        }
    }
    Err(format!("no deltas section holds mark {mark}"))
}

/// Whether a value points at a node (for checks).
pub fn pointers(n: &Node) -> impl Iterator<Item = usize> + '_ {
    n.fields
        .iter()
        .flat_map(|(_, v)| match v {
            Value::Ptr(p) => vec![*p],
            Value::List(l) => l.iter().map(Value::ptr).collect(),
            _ => Vec::new(),
        })
        .filter(|&p| p != 0)
}
