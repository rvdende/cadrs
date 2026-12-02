//! A tree of boxes over the parts on screen, so a pick asks about the parts near it and not
//! about every part (issue 400: a pointer move went through every instance of an assembly
//! several times over, and made a solid of each one its ray came near).
//!
//! The tree is of the parts' boxes alone ([`cadrs_core::SolidRef::bounds`], which a placement
//! has without being made). It is asked with a test on a box: every part whose box passes, and
//! whose every box above it passes, is given. The same tests the picks made on each part
//! ([`cadrs_core::solid::line_hits_box`], `near_on_screen`) are made on the boxes above them,
//! so what a pick finds is what it found before.

use cadrs_core::solid::Bounds;

/// Parts in a leaf.
const LEAF: usize = 8;

#[derive(Debug, Clone)]
struct Node {
    bounds: Bounds,
    /// The largest of the boxes in it, across (its diagonal).
    largest: f64,
    /// A leaf: its first item and how many; else its two children.
    first: u32,
    count: u32,
    leaf: bool,
}

/// The tree: each item is a part's place in the list it was built from, and its box.
#[derive(Debug, Default, Clone)]
pub struct PartTree {
    nodes: Vec<Node>,
    items: Vec<(u32, Bounds)>,
}

/// A box's size across: its diagonal.
pub fn across((lo, hi): &Bounds) -> f64 {
    ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt()
}

fn around(items: &[(u32, Bounds)]) -> Bounds {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for (_, (a, b)) in items {
        for i in 0..3 {
            lo[i] = lo[i].min(a[i]);
            hi[i] = hi[i].max(b[i]);
        }
    }
    (lo, hi)
}

impl PartTree {
    /// A tree over `items`: (a part's place in its list, its box).
    pub fn build(mut items: Vec<(u32, Bounds)>) -> Self {
        let mut nodes = Vec::with_capacity(items.len() / (LEAF / 2) + 1);
        if !items.is_empty() {
            let n = items.len();
            Self::split(&mut nodes, &mut items, 0, n);
        }
        Self { nodes, items }
    }

    /// Makes the node of `items[from..to]` (and those under it); its place in `nodes`.
    fn split(nodes: &mut Vec<Node>, items: &mut [(u32, Bounds)], from: usize, to: usize) -> u32 {
        let at = nodes.len();
        let bounds = around(&items[from..to]);
        let largest = items[from..to]
            .iter()
            .map(|(_, b)| across(b))
            .fold(0.0, f64::max);
        nodes.push(Node {
            bounds,
            largest,
            first: from as u32,
            count: (to - from) as u32,
            leaf: true,
        });
        if to - from > LEAF {
            // Halved across its longest side, by the boxes' middles.
            let (lo, hi) = bounds;
            let axis = (0..3)
                .max_by(|a, b| (hi[*a] - lo[*a]).total_cmp(&(hi[*b] - lo[*b])))
                .unwrap_or(0);
            let mid = (to - from) / 2;
            items[from..to].select_nth_unstable_by(mid, |a, b| {
                (a.1.0[axis] + a.1.1[axis]).total_cmp(&(b.1.0[axis] + b.1.1[axis]))
            });
            let left = Self::split(nodes, items, from, from + mid);
            let right = Self::split(nodes, items, from + mid, to);
            nodes[at] = Node {
                bounds,
                largest,
                first: left,
                count: right,
                leaf: false,
            };
        }
        at as u32
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Gives the items `boxes` names (by their part's place) those boxes, and every node the
    /// box of what is under it now. The tree keeps its make-up: parts that moved far are
    /// found in boxes that grew, until it is built again.
    pub fn refit(&mut self, boxes: &[(u32, Bounds)]) {
        if boxes.is_empty() {
            return;
        }
        let new: std::collections::HashMap<u32, Bounds> = boxes.iter().copied().collect();
        for (part, b) in &mut self.items {
            if let Some(n) = new.get(part) {
                *b = *n;
            }
        }
        // (A node's children come after it: from the last node back, each is made of
        // children that are done.)
        for at in (0..self.nodes.len()).rev() {
            let n = self.nodes[at].clone();
            let (bounds, largest) = if n.leaf {
                let items = &self.items[n.first as usize..(n.first + n.count) as usize];
                (
                    around(items),
                    items.iter().map(|(_, b)| across(b)).fold(0.0, f64::max),
                )
            } else {
                let (a, b) = (&self.nodes[n.first as usize], &self.nodes[n.count as usize]);
                let (mut lo, mut hi) = a.bounds;
                for i in 0..3 {
                    lo[i] = lo[i].min(b.bounds.0[i]);
                    hi[i] = hi[i].max(b.bounds.1[i]);
                }
                ((lo, hi), a.largest.max(b.largest))
            };
            self.nodes[at].bounds = bounds;
            self.nodes[at].largest = largest;
        }
    }

    /// Boxes that hold every item between them, each round at most `most` items near each
    /// other (a node's box where it has no more than that, else its children's): a few
    /// thousand boxes for a million parts.
    pub fn boxes(&self, most: usize) -> Vec<Bounds> {
        if self.nodes.is_empty() {
            return Vec::new();
        }
        // How many items are under each node (a node's children come after it).
        let mut count = vec![0usize; self.nodes.len()];
        for at in (0..self.nodes.len()).rev() {
            let n = &self.nodes[at];
            count[at] = if n.leaf {
                n.count as usize
            } else {
                count[n.first as usize] + count[n.count as usize]
            };
        }
        let mut out = Vec::new();
        let mut stack = vec![0usize];
        while let Some(at) = stack.pop() {
            let n = &self.nodes[at];
            if n.leaf || count[at] <= most {
                if count[at] > 0 {
                    out.push(n.bounds);
                }
            } else {
                stack.push(n.first as usize);
                stack.push(n.count as usize);
            }
        }
        out
    }

    /// The box round every item (`None` for an empty tree).
    pub fn bounds(&self) -> Option<Bounds> {
        self.nodes.first().map(|n| n.bounds)
    }

    /// The items whose boxes pass `test`, in no order: a box that fails takes everything in
    /// it with it, so `test` must pass a box whenever it passes a box inside it.
    pub fn passing(&self, test: impl Fn(&Bounds) -> bool) -> Vec<u32> {
        self.passing_from(0.0, test)
    }

    /// [`Self::passing`], of the items at least `size` across ([`across`]): a part too small
    /// on screen to show its edges is not come to at all.
    pub fn passing_from(&self, size: f64, test: impl Fn(&Bounds) -> bool) -> Vec<u32> {
        self.passing_sized(|b, largest| largest >= size && test(b))
    }

    /// The items whose box and size across pass `test`, which is asked of a node with the
    /// largest size of anything in it: it must pass a box, at a size, whenever it passes a
    /// box inside it at a size no larger. (How large a part has to be to show its edges
    /// depends, in perspective, on how near its box is.)
    pub fn passing_sized(&self, test: impl Fn(&Bounds, f64) -> bool) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = Vec::with_capacity(64);
        if !self.nodes.is_empty() {
            stack.push(0);
        }
        while let Some(n) = stack.pop() {
            let node = &self.nodes[n as usize];
            if !test(&node.bounds, node.largest) {
                continue;
            }
            if node.leaf {
                let (first, count) = (node.first as usize, node.count as usize);
                out.extend(
                    self.items[first..first + count]
                        .iter()
                        .filter(|(_, b)| test(b, across(b)))
                        .map(|(i, _)| *i),
                );
            } else {
                stack.push(node.first);
                stack.push(node.count);
            }
        }
        out
    }
}

/// Where the line `origin + t·dir` enters the box (the least `t` inside it), if it passes
/// through it.
pub fn line_enters(origin: [f64; 3], dir: [f64; 3], (lo, hi): &Bounds) -> Option<f64> {
    let (mut t0, mut t1) = (f64::NEG_INFINITY, f64::INFINITY);
    for i in 0..3 {
        if dir[i].abs() < 1e-15 {
            if origin[i] < lo[i] || origin[i] > hi[i] {
                return None;
            }
        } else {
            let (a, b) = ((lo[i] - origin[i]) / dir[i], (hi[i] - origin[i]) / dir[i]);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
    }
    (t0 <= t1).then_some(t0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of unit boxes, 3 apart: `n` each way.
    fn grid(n: usize) -> Vec<(u32, Bounds)> {
        let mut out = Vec::new();
        for i in 0..n * n * n {
            let (x, y, z) = (i % n, (i / n) % n, i / (n * n));
            let lo = [x as f64 * 3.0, y as f64 * 3.0, z as f64 * 3.0];
            out.push((i as u32, (lo, [lo[0] + 1.0, lo[1] + 1.0, lo[2] + 1.0])));
        }
        out
    }

    #[test]
    fn the_tree_gives_what_asking_every_box_gives() {
        let items = grid(9);
        let tree = PartTree::build(items.clone());
        assert_eq!(tree.len(), 729);
        // Lines through the grid, along an axis and askew.
        for (o, d) in [
            ([0.5, 0.5, -10.0], [0.0, 0.0, 1.0]),
            ([-5.0, 3.4, 6.2], [1.0, 0.0, 0.0]),
            ([-4.0, -3.0, -2.0], [0.6, 0.5, 0.62]),
            ([100.0, 100.0, 100.0], [0.0, 1.0, 0.0]),
        ] {
            let test = |b: &Bounds| cadrs_core::solid::line_hits_box(o, d, b);
            let mut got = tree.passing(test);
            got.sort_unstable();
            let want: Vec<u32> = items
                .iter()
                .filter(|(_, b)| test(b))
                .map(|(i, _)| *i)
                .collect();
            assert_eq!(got, want, "{o:?} {d:?}");
        }
        // The first line goes up the first column: nine boxes, entered one after another.
        let column = tree
            .passing(|b| cadrs_core::solid::line_hits_box([0.5, 0.5, -10.0], [0.0, 0.0, 1.0], b));
        assert_eq!(column.len(), 9);
        let enters = line_enters([0.5, 0.5, -10.0], [0.0, 0.0, 1.0], &items[81].1);
        assert_eq!(enters, Some(13.0));
        assert_eq!(
            line_enters([5.0, 5.0, -10.0], [0.0, 0.0, 1.0], &items[0].1),
            None
        );
    }

    #[test]
    fn only_the_boxes_large_enough_are_come_to() {
        // Every tenth box is ten times the size.
        let mut items = grid(6);
        for (i, (lo, hi)) in &mut items {
            if *i % 10 == 0 {
                *hi = [lo[0] + 10.0, lo[1] + 10.0, lo[2] + 10.0];
            }
        }
        let tree = PartTree::build(items.clone());
        let mut got = tree.passing_from(5.0, |_| true);
        got.sort_unstable();
        let want: Vec<u32> = (0..216).filter(|i| i % 10 == 0).collect();
        assert_eq!(got, want);
        assert_eq!(tree.passing_from(0.0, |_| true).len(), 216);
        assert!(tree.passing_from(100.0, |_| true).is_empty());
        assert!((across(&([0.0; 3], [3.0, 4.0, 12.0])) - 13.0).abs() < 1e-12);
    }

    #[test]
    fn groups_of_boxes_hold_every_box() {
        let items = grid(6);
        let tree = PartTree::build(items.clone());
        let holds = |outer: &Bounds, inner: &Bounds| {
            (0..3).all(|i| outer.0[i] <= inner.0[i] && inner.1[i] <= outer.1[i])
        };
        for most in [1, 8, 32, 1000] {
            let boxes = tree.boxes(most);
            // Every item is in one of them, and together they are the tree's box.
            for (_, b) in &items {
                assert!(boxes.iter().any(|g| holds(g, b)), "most {most}");
            }
            let around = boxes.iter().fold(boxes[0], |(mut lo, mut hi), (a, b)| {
                for i in 0..3 {
                    lo[i] = lo[i].min(a[i]);
                    hi[i] = hi[i].max(b[i]);
                }
                (lo, hi)
            });
            assert_eq!(Some(around), tree.bounds(), "most {most}");
        }
        // Fewer boxes the more each may hold; one for all of them.
        assert!(tree.boxes(8).len() > tree.boxes(32).len());
        assert_eq!(tree.boxes(1000).len(), 1);
        assert!(tree.boxes(8).len() <= 216);
        assert!(PartTree::default().boxes(8).is_empty());
    }

    #[test]
    fn a_moved_box_is_found_where_it_is_now() {
        let items = grid(6);
        let mut tree = PartTree::build(items.clone());
        let whole = tree.bounds().unwrap();
        // Box 100 goes far away.
        let far = ([500.0, 500.0, 500.0], [501.0, 501.0, 501.0]);
        tree.refit(&[(100, far)]);
        let inside = |b: &Bounds, p: [f64; 3]| (0..3).all(|i| b.0[i] <= p[i] && p[i] <= b.1[i]);
        let at_far = tree.passing(|b| inside(b, [500.5, 500.5, 500.5]));
        assert_eq!(at_far, vec![100]);
        // And no longer where it was.
        let (lo, hi) = items[100].1;
        let mid = [0, 1, 2].map(|i| (lo[i] + hi[i]) / 2.0);
        assert!(!tree.passing(|b| inside(b, mid)).contains(&100));
        // The others are where they were, and the tree's box holds them all.
        let mut all = tree.passing(|_| true);
        all.sort_unstable();
        assert_eq!(all, (0..216).collect::<Vec<u32>>());
        let grown = tree.bounds().unwrap();
        assert_eq!(grown.0, whole.0);
        assert_eq!(grown.1, far.1);
        // Put back: as it was.
        tree.refit(&[(100, items[100].1)]);
        assert_eq!(tree.bounds(), Some(whole));
        // (A part the tree doesn't have changes nothing.)
        tree.refit(&[(9999, far)]);
        assert_eq!(tree.bounds(), Some(whole));
        assert_eq!(PartTree::default().bounds(), None);
    }

    #[test]
    fn an_empty_tree_gives_nothing() {
        let tree = PartTree::build(Vec::new());
        assert!(tree.is_empty());
        assert!(tree.passing(|_| true).is_empty());
        // One box, and a few (a leaf alone).
        let tree = PartTree::build(grid(1));
        assert_eq!(tree.passing(|_| true), [0]);
    }
}
