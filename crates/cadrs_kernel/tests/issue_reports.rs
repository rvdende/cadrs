//! Bugs reported on GitHub, rebuilt from their descriptions, each with the cases round it: the
//! report's own shape is one point of a family (a count, a size, a way of building the same
//! body), and the family is what is tested. Expected values are closed forms, or identities
//! between results that must agree (a body shells alike however it was built; a cut by one
//! joined tool is the cut by its pieces).
//!
//! - #300: a part pattern's pins that overlap one another, cut from a ring one by one and
//!   joined.
//! - #297: a shell of a body whose end is a full round.
//! - #299: a fillet beside a chamfer, smaller than it, its size and larger.
//! - #380: a surface's walls with rounded corners, a Fill across them, the two joined and the
//!   rim between them rounded.
//! - #379: that surface thickened, inwards and outwards, however it was built.
//! - #409: a torus with a slot cut through one side, the slot filled by one cut face extruded
//!   up to the other, and the two joined: slots from narrow to wider than the torus's hole.
//! - #482: a tapered cylinder lofted between two circles, its rims rounded and shelled, against
//!   the same cylinder extruded and drafted.
//! - #515: the foot of a post on a plate whose walls are tangent to the post, rounded; and the
//!   foot of a stadium post and the floor of a stadium pocket, whose own flat sides are no such
//!   walls.
//!
//! A test that fails today is `#[ignore]`d with the gap it waits on, as the springrep suites'.

use std::f64::consts::PI;

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::native::topo::CheckLevel;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Vector2, Vector3};

/// The outline `curves` on `plane`, extruded by `h`.
fn prism(k: &mut NativeKernel, plane: Plane, curves: Vec<Curve2>, h: f64) -> BodyId {
    let region = Region {
        outer: Loop { curves },
        holes: vec![],
        source: None,
    };
    k.extrude(&Profile::new(plane, vec![region]), Extent::Blind(h))
        .unwrap()
        .bodies[0]
}

fn line(a: Point2<f64>, b: Point2<f64>) -> Curve2 {
    Curve2::Line { a, b, source: None }
}

/// The polygon through `pts` on Top, extruded by `h`.
fn polygon(k: &mut NativeKernel, pts: &[(f64, f64)], h: f64) -> BodyId {
    let c: Vec<Point2<f64>> = pts.iter().map(|&(x, y)| Point2::new(x, y)).collect();
    let curves = (0..c.len())
        .map(|i| line(c[i], c[(i + 1) % c.len()]))
        .collect();
    prism(k, Plane::top(), curves, h)
}

/// The circle of radius `r` about `c` on `plane`, extruded by `h`.
fn rod(k: &mut NativeKernel, plane: Plane, c: (f64, f64), r: f64, h: f64) -> BodyId {
    let circle = Curve2::Circle {
        center: Point2::new(c.0, c.1),
        radius: r,
        source: None,
    };
    prism(k, plane, vec![circle], h)
}

/// The flat face of `b` whose outward normal is `n`.
fn face(k: &NativeKernel, b: BodyId, n: Vector3<f64>) -> FaceId {
    k.faces(b)
        .unwrap()
        .into_iter()
        .find(|f| f.plane.is_some_and(|pl| pl.normal.dot(&n) > 1.0 - 1e-9))
        .expect("a face that way")
        .id
}

fn volume(k: &NativeKernel, b: BodyId) -> f64 {
    k.mass_properties(b).unwrap().volume
}

fn area(k: &NativeKernel, b: BodyId) -> f64 {
    k.mass_properties(b).unwrap().surface_area
}

/// `b` passes the full check (loops, orientation, faces crossing each other).
#[track_caller]
fn sound(k: &NativeKernel, b: BodyId, what: &str) {
    let found = k.get(b).unwrap().check_with(CheckLevel::Full);
    assert!(found.is_empty(), "{what}: {found:?}");
}

#[track_caller]
fn close(got: f64, want: f64, tol: f64, what: &str) {
    assert!(
        (got - want).abs() <= tol,
        "{what}: got {got}, expected {want} ± {tol}"
    );
}

/// Simpson's rule over [a, b] in `n` (even) steps.
fn integral(f: impl Fn(f64) -> f64, a: f64, b: f64, n: usize) -> f64 {
    let h = (b - a) / n as f64;
    let inner: f64 = (1..n)
        .map(|i| f(a + h * i as f64) * if i % 2 == 1 { 4.0 } else { 2.0 })
        .sum();
    (f(a) + inner + f(b)) * h / 3.0
}

// ---------------------------------------------------------------------------------------------
// #300: a circular part pattern's pins (the seed and its copies), Remove, from a ring.

/// The ring's radii and height, and the height of the pins' axes.
const RING: (f64, f64, f64) = (40.0, 30.0, 20.0);
const PIN_Z: f64 = 10.0;
/// The pins reach this far from the ring's axis (past its outside).
const PIN_END: f64 = 50.0;

/// A ring about Z, and the pins of a circular pattern of `count`: a rod of radius `a` along +X
/// from x = `start` out through the ring's wall (the seed, first) and its copies turned about
/// Z by 360°/`count` each. (A part pattern's Remove cuts with the seed and the copies.)
fn ring_and_pins(count: usize, start: f64, a: f64) -> (NativeKernel, BodyId, Vec<BodyId>) {
    let (ro, ri, h) = RING;
    let mut k = NativeKernel::new();
    let outer = rod(&mut k, Plane::top(), (0.0, 0.0), ro, h);
    let bore = rod(&mut k, Plane::top(), (0.0, 0.0), ri, h);
    let ring = k.boolean(BoolOp::Subtract, outer, &[bore]).unwrap().bodies[0];
    // The Right plane moved out along X: sketch x is model Y, sketch y is model Z.
    let right = Plane {
        origin: Point3::new(start, 0.0, 0.0),
        x_dir: Vector3::y_axis(),
        normal: Vector3::x_axis(),
    };
    let seed = rod(&mut k, right, (0.0, PIN_Z), a, PIN_END - start);
    let z = Axis {
        origin: Point3::origin(),
        dir: Vector3::z_axis(),
    };
    let pins = std::iter::once(seed)
        .chain((1..count).map(|i| {
            let turn = Motion::rotation(&z, 2.0 * PI * i as f64 / count as f64);
            k.transform_motion(seed, &turn).unwrap().bodies[0]
        }))
        .collect();
    (k, ring, pins)
}

/// What a pin of radius `a` takes out of the ring's wall: over the pin's section (y = a sin φ
/// across, a cos φ up and down), the wall's thickness along the pin there,
/// √(Ro² − y²) − √(Ri² − y²).
fn pin_hole(a: f64) -> f64 {
    let (ro, ri, _) = RING;
    integral(
        |phi| {
            let y = a * phi.sin();
            let wall = (ro * ro - y * y).sqrt() - (ri * ri - y * y).sqrt();
            2.0 * a * a * phi.cos().powi(2) * wall
        },
        -PI / 2.0,
        PI / 2.0,
        2000,
    )
}

/// The pins as tools one by one (as a part pattern's Remove has them), and joined into one body
/// first (as its Add and Intersect join them): the same cut, each hole the closed form; and the
/// union and intersection with the joined body account for every bit of volume
/// (|A ∪ B| + |A ∩ B| = |A| + |B|). `skip` leaves one pin out (a skipped instance).
fn pins_cut_the_ring(count: usize, start: f64, a: f64, skip: Option<usize>) {
    let (mut k, ring, mut pins) = ring_and_pins(count, start, a);
    if let Some(i) = skip {
        pins.remove(i);
    }
    let what = format!("{count} round less {skip:?}, from x = {start}, radius {a}");
    let holes = pins.len() as f64 * pin_hole(a);
    let v_ring = volume(&k, ring);
    let tol = 1e-6 * v_ring;

    let apart = k.boolean(BoolOp::Subtract, ring, &pins).unwrap().bodies[0];
    sound(&k, apart, &what);
    close(volume(&k, apart), v_ring - holes, tol, &what);

    let joined = match pins[..] {
        [one] => one,
        _ => {
            let u = k.boolean(BoolOp::Union, pins[0], &pins[1..]).unwrap();
            assert_eq!(u.bodies.len(), 1, "{what}: the pins as one body");
            u.bodies[0]
        }
    };
    sound(&k, joined, &what);
    let v_joined = volume(&k, joined);

    let cut = k.boolean(BoolOp::Subtract, ring, &[joined]);
    let cut = cut
        .unwrap_or_else(|e| panic!("{what}: ring − pins: {e}"))
        .bodies[0];
    sound(&k, cut, &what);
    close(volume(&k, cut), v_ring - holes, tol, &what);
    close(
        area(&k, cut),
        area(&k, apart),
        1e-6 * area(&k, apart),
        &what,
    );
    assert_eq!(
        k.faces(cut).unwrap().len(),
        k.faces(apart).unwrap().len(),
        "{what}: the same faces either way"
    );

    let both = k.boolean(BoolOp::Union, ring, &[joined]);
    let both = both
        .unwrap_or_else(|e| panic!("{what}: ring ∪ pins: {e}"))
        .bodies[0];
    sound(&k, both, &what);
    close(volume(&k, both), v_ring + v_joined - holes, tol, &what);

    let common = k.boolean(BoolOp::Intersect, ring, &[joined]);
    let common = common.unwrap_or_else(|e| panic!("{what}: ring ∩ pins: {e}"));
    let v_common: f64 = common.bodies.iter().map(|b| volume(&k, *b)).sum();
    close(v_common, holes, tol, &what);
}

/// Issue #300's family: the pins meet at the ring's axis (the pin sketched on a plane through
/// it and extruded outward), where each overlaps its neighbours. All of them, and all but the
/// seed.
#[test]
fn pins_patterned_from_the_axis_cut_a_ring() {
    for count in [2, 3, 5, 6, 8, 12] {
        pins_cut_the_ring(count, 0.0, 4.0, None);
        pins_cut_the_ring(count, 0.0, 4.0, Some(0));
    }
}

/// Four round, but the pins start short of the axis: their ends just clear of each other (5),
/// touching along a line (4), and overlapping by a sliver (3).
#[test]
fn four_pins_that_stop_short_of_the_axis_cut_a_ring() {
    for start in [5.0, 4.0, 3.0] {
        pins_cut_the_ring(4, start, 4.0, None);
        pins_cut_the_ring(4, start, 4.0, Some(0));
    }
}

/// Four round from the axis: joined, a cross of two rods of one radius.
#[test]
fn four_pins_from_the_axis_cut_a_ring() {
    pins_cut_the_ring(4, 0.0, 4.0, None);
    pins_cut_the_ring(4, 0.0, 3.0, None);
}

/// Three of the four: they join into a T (the two on one line into one rod, the third meeting
/// it square, all of one radius, so the T's two rods cross in two half ellipses that touch),
/// and the T as a tool leaves the boolean an open shell, for Remove, Add and Intersect alike.
/// (The same pins as three tools cut it, which is how a part pattern's Remove has them.)
#[test]
fn three_of_four_pins_from_the_axis_cut_a_ring() {
    pins_cut_the_ring(4, 0.0, 4.0, Some(0));
    pins_cut_the_ring(4, 0.0, 3.0, Some(0));
}

// ---------------------------------------------------------------------------------------------
// #297: a shell of a body whose end is a full round.

/// A bar along X, `l` long, `w` wide at x = 0 and `h` high, its sides leaning in by `d` each
/// over its length.
const BAR: (f64, f64, f64) = (30.0, 10.0, 8.0);

/// The radius of the round touching the bar's end (x = l) and both sides, and the unit normal
/// of the side at low y: ρ(len − d) = l(w/2 − d), from the distance of the round's centre
/// (l − ρ, w/2) to that side.
fn end_round(d: f64) -> (f64, Vector3<f64>) {
    let (l, w, _) = BAR;
    let len = l.hypot(d);
    (
        l * (w / 2.0 - d) / (len - d),
        Vector3::new(d, -l, 0.0) / len,
    )
}

/// The bar with a square end, to be rounded.
fn square_bar(k: &mut NativeKernel, d: f64) -> BodyId {
    let (l, w, h) = BAR;
    polygon(k, &[(0.0, 0.0), (l, d), (l, w - d), (0.0, w)], h)
}

/// The bar's end rounded by a full round between its sides.
fn bar_by_full_round(k: &mut NativeKernel, d: f64) -> BodyId {
    let b = square_bar(k, d);
    let (_, n) = end_round(d);
    let (low, high) = (face(k, b, n), face(k, b, Vector3::new(n.x, -n.y, 0.0)));
    let end = face(k, b, Vector3::x());
    k.full_round(b, low, end, high).unwrap().bodies[0]
}

/// The same bar from a sketch of its outline: three lines and the tangent arc.
fn bar_by_arc(k: &mut NativeKernel, d: f64) -> BodyId {
    let (l, w, h) = BAR;
    let (rho, n) = end_round(d);
    let c = Point2::new(l - rho, w / 2.0);
    let low = Point2::new(c.x + rho * n.x, c.y + rho * n.y);
    let high = Point2::new(low.x, w - low.y);
    let arc = Curve2::Arc {
        center: c,
        radius: rho,
        start_angle: n.y.atan2(n.x),
        sweep: 2.0 * (-n.y).atan2(n.x),
        source: None,
    };
    let (o, top) = (Point2::new(0.0, 0.0), Point2::new(0.0, w));
    let curves = vec![line(o, low), arc, line(high, top), line(top, o)];
    prism(k, Plane::top(), curves, h)
}

/// The straight bar's end rounded by filleting its two upright edges there by half its width.
fn bar_by_fillets(k: &mut NativeKernel) -> BodyId {
    let (l, w, _) = BAR;
    let b = square_bar(k, 0.0);
    let upright: Vec<EdgeId> = k
        .edges(b)
        .unwrap()
        .iter()
        .filter(|e| (e.start.x - l).abs() < 1e-9 && (e.end.x - l).abs() < 1e-9)
        .filter(|e| (e.start.z - e.end.z).abs() > 1e-9)
        .map(|e| e.id)
        .collect();
    assert_eq!(upright.len(), 2);
    k.fillet_with(b, &upright, &FilletSpec::radius(w / 2.0))
        .unwrap()
        .bodies[0]
}

fn shell_spec(open: FaceId, t: f64, sharp: bool, outward: bool) -> ShellSpec {
    ShellSpec {
        remove: vec![open],
        thickness: t,
        outward,
        hollow: false,
        sharp,
        nothing_hollowed: NothingHollowed::default(),
    }
}

/// The bar's flat faces by name: the two the round's axis pierces, the one opposite the round
/// and the two the round runs into.
fn bar_openings(d: f64) -> [(&'static str, Vector3<f64>); 5] {
    let (_, n) = end_round(d);
    [
        ("top", Vector3::z()),
        ("bottom", -Vector3::z()),
        ("back", -Vector3::x()),
        ("low side", n),
        ("high side", Vector3::new(n.x, -n.y, 0.0)),
    ]
}

/// The rounded outward shell of a leaning bar opened at its back fails today however the bar
/// was made ([`a_rounded_outward_shell_of_a_leaning_round_bar_opens_at_its_back`]).
fn waits(d: f64, opening: &str, sharp: bool, outward: bool) -> bool {
    d > 0.0 && opening == "back" && !sharp && outward
}

/// Issue #297: two parts of the same outside shape, one extruded with its round end sketched,
/// one rounded by a full round; the first shelled and the second did not. Whichever way the
/// bar's end was made (full round, sketched arc, two fillets of half its width), with straight
/// or leaning sides, it is one shape: every shell of it builds, sound, to the same volume and
/// area, whichever face is opened, inward or outward, sharp or rounded.
#[test]
fn a_round_ended_bar_shells_alike_however_its_end_was_made() {
    let (l, w, h) = BAR;
    let t = 0.8;
    for lean in [0.0, 0.1, 0.25] {
        let d = lean * w / 2.0;
        let mut k = NativeKernel::new();
        let mut bars = vec![
            ("full round", bar_by_full_round(&mut k, d)),
            ("arc", bar_by_arc(&mut k, d)),
        ];
        if d == 0.0 {
            bars.push(("fillets", bar_by_fillets(&mut k)));
        }
        let (v0, a0) = (volume(&k, bars[0].1), area(&k, bars[0].1));
        for &(made, b) in &bars {
            let what = format!("lean {lean}, by {made}");
            sound(&k, b, &what);
            assert_eq!(
                k.faces(b).unwrap().len(),
                6,
                "{what}: one face for the round"
            );
            close(volume(&k, b), v0, 1e-9 * v0, &what);
            close(area(&k, b), a0, 1e-9 * a0, &what);
        }
        for (opening, n) in bar_openings(d) {
            for (sharp, outward) in [(true, false), (false, false), (true, true), (false, true)] {
                if waits(d, opening, sharp, outward) {
                    continue;
                }
                let mut first: Option<(f64, f64, usize)> = None;
                for &(made, b) in &bars {
                    let what = format!(
                        "lean {lean}, by {made}, open {opening}, sharp {sharp}, outward {outward}"
                    );
                    let open = face(&k, b, n);
                    let r = k.shell_with(b, &shell_spec(open, t, sharp, outward));
                    let s = r.unwrap_or_else(|e| panic!("{what}: {e}")).bodies[0];
                    sound(&k, s, &what);
                    let got = (volume(&k, s), area(&k, s), k.faces(s).unwrap().len());
                    let want = *first.get_or_insert(got);
                    close(got.0, want.0, 1e-7 * want.0, &what);
                    close(got.1, want.1, 1e-7 * want.1, &what);
                    assert_eq!(got.2, want.2, "{what}: faces");
                    if !outward {
                        assert!(got.0 < v0, "{what}: nothing was hollowed");
                    }
                }
                // The straight bar's inward shells by hand: the bar less its cavity, the
                // outline inset by t (its round's radius r − t) under the walls that stay.
                if d == 0.0 && !outward {
                    let r = w / 2.0;
                    let round = PI * (r - t) * (r - t) / 2.0;
                    let cavity = match opening {
                        "top" | "bottom" => ((l - r - t) * (w - 2.0 * t) + round) * (h - t),
                        "back" => ((l - r) * (w - 2.0 * t) + round) * (h - 2.0 * t),
                        _ => continue,
                    };
                    let got = first.expect("shelled").0;
                    close(got, v0 - cavity, 1e-9 * v0, &format!("open {opening}"));
                }
            }
        }
    }
}

/// Found beside #297: the walls of a leaning round-ended bar grown outward with rounded
/// corners, the face opposite the round removed. The sharp shell of it builds; the rounded one
/// leaves its boolean an open shell, whether the round was a full round or a sketched arc.
#[test]
fn a_rounded_outward_shell_of_a_leaning_round_bar_opens_at_its_back() {
    let (_, w, _) = BAR;
    for lean in [0.1, 0.25] {
        let d = lean * w / 2.0;
        let mut k = NativeKernel::new();
        let b = bar_by_arc(&mut k, d);
        let back = face(&k, b, -Vector3::x());
        let sharp = k.shell_with(b, &shell_spec(back, 0.8, true, true)).unwrap();
        let rounded = k
            .shell_with(b, &shell_spec(back, 0.8, false, true))
            .unwrap();
        sound(&k, rounded.bodies[0], "rounded");
        // Rounding the outside takes a little off the sharp corners, no more.
        let (vs, vr) = (volume(&k, sharp.bodies[0]), volume(&k, rounded.bodies[0]));
        assert!(vr < vs && vr > 0.95 * vs, "lean {lean}: {vr} of {vs}");
    }
}

// ---------------------------------------------------------------------------------------------
// #299: a fillet beside a chamfer.

/// A block from the origin, and the chamfer `c` of its top edge at x = l (along Y).
const BLOCK: (f64, f64, f64) = (40.0, 30.0, 20.0);

fn chamfered_block(k: &mut NativeKernel, spec: ChamferSpec) -> BodyId {
    let (l, w, h) = BLOCK;
    let b = polygon(k, &[(0.0, 0.0), (l, 0.0), (l, w), (0.0, w)], h);
    let edge = k
        .edges(b)
        .unwrap()
        .into_iter()
        .find(|e| (e.mid - Point3::new(l, w / 2.0, h)).norm() < 1e-9)
        .expect("the top edge at x = l")
        .id;
    k.chamfer(b, &[edge], spec).unwrap().bodies[0]
}

/// How far a fillet of radius `r` between two square faces stands off one of them at `u` from
/// the other, written over the angle φ round its arc: u = r(1 − cos φ), the gap r(1 − sin φ).
/// `along(u)` is the body's length along the edge there; the fillet removes ∫ gap · along du.
fn square_fillet(r: f64, along: impl Fn(f64) -> f64, from: f64, to: f64) -> f64 {
    integral(
        |phi| {
            let u = r * (1.0 - phi.cos());
            r * (1.0 - phi.sin()) * along(u) * r * phi.sin()
        },
        from,
        to,
        2000,
    )
}

/// What a fillet of radius `r` removes along an edge of the block chamfered by `c`, by where
/// the edge's middle is. Every edge is between two flat faces, so the fillet is a cylinder cut
/// off by the faces at its ends, and what it removes is its section (the corner less the
/// quarter disc) times the body's length along the edge at each point of the section.
fn fillet_removes(mid: Point3<f64>, c: f64, r: f64) -> f64 {
    let (l, w, h) = BLOCK;
    let at = |v: f64, x: f64| (v - x).abs() < 1e-9;
    let plain = |len: f64| (1.0 - PI / 4.0) * r * r * len;
    // An edge that runs `len` to the face the chamfer cut, and there meets the chamfer: at `u`
    // from that face the body goes on `u` further under the chamfer, until the chamfer's top
    // edge (`u` = c), past which it has its full length (a fillet larger than the chamfer runs
    // on over the face beyond it). The integral is split at that corner.
    let up_to_the_chamfer = |len: f64| {
        let along = |u: f64| len - c + u.min(c);
        let corner = if r > c {
            (1.0 - c / r).acos()
        } else {
            PI / 2.0
        };
        square_fillet(r, along, 0.0, corner) + square_fillet(r, along, corner, PI / 2.0)
    };
    let (on_chamfer_x, on_chamfer_z) = (at(mid.x, l - c / 2.0), at(mid.z, h - c / 2.0));
    if at(mid.x, l - c) && at(mid.z, h) || at(mid.x, l) && at(mid.z, h - c) {
        // The chamfer's two long edges: faces at 135°, so the contacts are r·tan(π/8) from the
        // edge and the arc turns π/4.
        r * r * ((PI / 8.0).tan() - PI / 8.0) * w
    } else if on_chamfer_x && on_chamfer_z {
        // The chamfer's two short edges, on the side faces: the side face widens by the depth
        // into it at both ends (the top and the face x = l, each at 45° to the edge).
        square_fillet(r, |u| c * 2f64.sqrt() + 2.0 * u, 0.0, PI / 2.0)
    } else if at(mid.x, l) && !at(mid.z, 0.0) {
        up_to_the_chamfer(h)
    } else if at(mid.z, h) && !at(mid.x, 0.0) {
        up_to_the_chamfer(l)
    } else if at(mid.x, 0.0) && (at(mid.y, 0.0) || at(mid.y, w)) {
        plain(h)
    } else if at(mid.y, w / 2.0) {
        plain(w)
    } else {
        plain(l)
    }
}

/// Issue #299: "a simple fillet fails when added to an edge that has a chamfer larger than the
/// fillet" (a 5 mm chamfer: R6 built, R4 did not). Every edge of the chamfered block, one at a
/// time, with fillets smaller than the chamfer, of its size and larger, the chamfer given as a
/// distance and as a distance and 45°: each builds, sound, and removes its closed form. (The
/// fillets of the edges that end at the chamfer end on it when they are smaller, and run on
/// over the face past it when they are larger.)
#[test]
fn a_fillet_beside_a_chamfer_of_any_size() {
    for c in [5.0, 7.0] {
        let specs = [
            ChamferSpec::EqualDistance(c),
            ChamferSpec::DistanceAngle {
                distance: c,
                angle: PI / 4.0,
            },
        ];
        for spec in specs {
            let mut k = NativeKernel::new();
            let b = chamfered_block(&mut k, spec);
            let (l, w, h) = BLOCK;
            let v0 = volume(&k, b);
            close(v0, l * w * h - c * c / 2.0 * w, 1e-6, "the chamfer");
            let edges = k.edges(b).unwrap();
            assert_eq!(edges.len(), 15);
            for r in [1.0, 4.0, 5.0, 6.0, 7.0, 8.0] {
                for e in &edges {
                    let what = format!("{spec:?}, R{r} on the edge at {:.1?}", e.mid.coords);
                    let f = k.fillet_with(b, &[e.id], &FilletSpec::radius(r));
                    let f = f.unwrap_or_else(|err| panic!("{what}: {err}")).bodies[0];
                    sound(&k, f, &what);
                    close(v0 - volume(&k, f), fillet_removes(e.mid, c, r), 1e-6, &what);
                }
            }
        }
    }
}

/// Beside #299: the two edges of a side face that end at the chamfer, either side of its short
/// edge there (the upright one at x = l and the top one), filleted together. Their fillets'
/// contacts on the side face cross when 2r > c: the two then share what both would remove,
/// the corner where at `u` from one face and `t` from the other (u + t > c, under the chamfer)
/// the smaller gap is taken once. Apart (2r ≤ c) they remove what each removes alone.
#[test]
fn fillets_either_side_of_a_chamfers_end_share_their_overlap() {
    let (l, _, h) = BLOCK;
    let c = 5.0;
    let mut k = NativeKernel::new();
    let b = chamfered_block(&mut k, ChamferSpec::EqualDistance(c));
    let v0 = volume(&k, b);
    let edges = k.edges(b).unwrap();
    let at = |p: Point3<f64>| {
        let e = edges.iter().find(|e| (e.mid - p).norm() < 1e-9);
        e.expect("an edge there").clone()
    };
    let upright = at(Point3::new(l, 0.0, (h - c) / 2.0));
    let top = at(Point3::new((l - c) / 2.0, 0.0, h));
    for r in [1.0, 2.5, 4.0] {
        let what = format!("R{r}");
        let f = k.fillet_with(b, &[upright.id, top.id], &FilletSpec::radius(r));
        let f = f.unwrap_or_else(|err| panic!("{what}: {err}")).bodies[0];
        sound(&k, f, &what);
        let gap = |t: f64| r - (r * r - (r - t) * (r - t)).sqrt();
        // Over t from c/2 to r, the gap at t (the smaller of the two for u < t) times the
        // width of u there, t − (c − t); twice, for u > t.
        let shared = if 2.0 * r > c {
            2.0 * integral(|t| gap(t) * (2.0 * t - c), c / 2.0, r, 2000)
        } else {
            0.0
        };
        let alone = fillet_removes(upright.mid, c, r) + fillet_removes(top.mid, c, r);
        close(v0 - volume(&k, f), alone - shared, 1e-6, &what);
    }
}

// ---------------------------------------------------------------------------------------------
// #380

/// The walls of a tray: the rectangle `w` × `d` about the origin on Top, extruded `h` as a
/// surface (four faces, open above and below).
fn tray_walls(k: &mut NativeKernel, w: f64, d: f64, h: f64) -> BodyId {
    let c = [
        Point2::new(-w / 2.0, -d / 2.0),
        Point2::new(w / 2.0, -d / 2.0),
        Point2::new(w / 2.0, d / 2.0),
        Point2::new(-w / 2.0, d / 2.0),
    ];
    let region = Region {
        outer: Loop {
            curves: (0..4).map(|i| line(c[i], c[(i + 1) % 4])).collect(),
        },
        holes: vec![],
        source: None,
    };
    let profile = Profile::new(Plane::top(), vec![region]);
    let spec = ExtrudeSpec {
        body: BodyKind::Surface,
        ..ExtrudeSpec::blind(Vector3::z_axis(), h)
    };
    k.extrude_with(&profile, &spec).unwrap().bodies[0]
}

/// Issue #380: "Fillet fails on surface geometry". A rectangle extruded as a surface, its four
/// upright edges rounded (R), a Fill across the walls' top edges, the two surfaces joined, and
/// the rim between the lid and the walls rounded (r): the last fillet said "Only edges between
/// two faces can be blended", for the join had left the lid beside the walls, not on them. The
/// first fillet's faces ended on curves fitted through points of their arcs, which the lid
/// took for its boundary and the join then found crossing the walls' true circles.
///
/// Over sizes of the tray and both rounds: the corner rounds end on exact arcs, the join leaves
/// no free edge round the lid, and the rim's round builds, sound, with its closed-form area:
/// the walls up to the round (their rounded outline's length by h − r), the round (a quarter
/// tube along the straights, a quarter of a torus's outer half round the corners) and the lid
/// inside it.
#[test]
fn a_lid_filled_across_rounded_walls_joins_them_and_its_rim_rounds() {
    for (w, d, h, big, small) in [
        (150.0, 75.0, 20.0, 20.0, 6.0),
        (150.0, 75.0, 20.0, 20.0, 1.0),
        (40.0, 40.0, 10.0, 5.0, 2.0),
        (60.0, 30.0, 25.0, 12.0, 8.0),
    ] {
        let what = format!("{w} × {d} × {h}, corners R{big}, rim R{small}");
        let mut k = NativeKernel::new();
        let walls = tray_walls(&mut k, w, d, h);
        let upright: Vec<EdgeId> = k
            .edges(walls)
            .unwrap()
            .iter()
            .filter(|e| e.start_tangent.z.abs() > 0.5)
            .map(|e| e.id)
            .collect();
        assert_eq!(upright.len(), 4, "{what}");
        let walls = k
            .fillet_with(walls, &upright, &FilletSpec::radius(big))
            .unwrap_or_else(|e| panic!("{what}: the corners: {e}"))
            .bodies[0];
        // The rounds' ends are arcs of their cylinders' circles, not curves near them.
        let edges = k.edges(walls).unwrap();
        for e in &edges {
            assert!(
                matches!(e.curve, CurveKind::Line | CurveKind::Circle),
                "{what}: the edge at {:.3?} is {:?}",
                e.mid.coords,
                e.curve
            );
        }
        let top: Vec<FillCurve> = edges
            .iter()
            .filter(|e| (e.start.z - h).abs() < 1e-9 && (e.end.z - h).abs() < 1e-9)
            .map(|e| FillCurve::Edge {
                body: walls,
                edge: e.id,
            })
            .collect();
        assert_eq!(top.len(), 8, "{what}");
        let lid = k
            .fill(&FillSpec {
                curves: top,
                source: 2,
            })
            .unwrap_or_else(|e| panic!("{what}: the fill: {e}"))
            .bodies[0];
        let outline = 2.0 * (w - 2.0 * big) + 2.0 * (d - 2.0 * big) + 2.0 * PI * big;
        let plan = w * d - (4.0 - PI) * big * big;
        close(area(&k, lid), plan, 1e-6, &what);
        let tray = k
            .boolean(BoolOp::Union, walls, &[lid])
            .unwrap_or_else(|e| panic!("{what}: the join: {e}"))
            .bodies[0];
        sound(&k, tray, &what);
        close(area(&k, tray), outline * h + plan, 1e-6, &what);
        // The lid is sewn to the walls all round: the only free edges left are the walls' feet.
        let edges = k.edges(tray).unwrap();
        let rim: Vec<&EdgeInfo> = edges
            .iter()
            .filter(|e| (e.mid.z - h).abs() < 1e-9)
            .collect();
        assert_eq!(rim.len(), 8, "{what}: the edges round the lid");
        for e in &edges {
            let free = e.faces.iter().any(|f| f.is_none());
            assert_eq!(
                free,
                e.mid.z.abs() < 1e-9,
                "{what}: the edge at {:.3?} has faces {:?}",
                e.mid.coords,
                e.faces
            );
        }
        // One straight edge of the rim picked, as in the report: the round runs on round it.
        let pick = rim
            .iter()
            .find(|e| e.curve == CurveKind::Line && (e.mid.y + d / 2.0).abs() < 1e-9)
            .expect("the rim's front edge");
        let round = k
            .fillet_with(tray, &[pick.id], &FilletSpec::radius(small))
            .unwrap_or_else(|e| panic!("{what}: the rim: {e}"))
            .bodies[0];
        sound(&k, round, &what);
        let straights = 2.0 * (w - 2.0 * big) + 2.0 * (d - 2.0 * big);
        let inner = big - small;
        let want = outline * (h - small)
            + PI / 2.0 * small * straights
            + 2.0 * PI * small * (inner * PI / 2.0 + small)
            + ((w - 2.0 * small) * (d - 2.0 * small) - (4.0 - PI) * inner * inner);
        close(area(&k, round), want, 1e-6, &what);
        assert_eq!(k.faces(round).unwrap().len(), 17, "{what}");
    }
}

// ---------------------------------------------------------------------------------------------
// #379

/// The upright edges of `b` that lie between two faces.
fn upright_edges(k: &NativeKernel, b: BodyId) -> Vec<EdgeId> {
    k.edges(b)
        .unwrap()
        .iter()
        .filter(|e| {
            e.curve == CurveKind::Line
                && e.start_tangent.z.abs() > 0.5
                && e.faces.iter().all(|f| f.is_some())
        })
        .map(|e| e.id)
        .collect()
}

/// How a rounded tray's surface is put together.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TrayOrder {
    /// The walls' corners rounded, then the lid filled and joined to them (#380's document).
    CornersThenLid,
    /// The lid filled and joined to the walls, then the corners rounded (#379's document, with
    /// the walls the join's first surface).
    LidThenCorners,
    /// As `LidThenCorners`, the lid the join's first surface: the tray faces the other way.
    LidAsTarget,
}

/// The surface of a tray `w` × `d` × `h`, open below: its corners rounded `big` and the rim
/// between its lid and walls `small`.
fn rounded_tray(k: &mut NativeKernel, order: TrayOrder, [w, d, h, big, small]: [f64; 5]) -> BodyId {
    let mut walls = tray_walls(k, w, d, h);
    if order == TrayOrder::CornersThenLid {
        let upright = upright_edges(k, walls);
        walls = k
            .fillet_with(walls, &upright, &FilletSpec::radius(big))
            .unwrap()
            .bodies[0];
    }
    let top: Vec<FillCurve> = k
        .edges(walls)
        .unwrap()
        .iter()
        .filter(|e| (e.start.z - h).abs() < 1e-9 && (e.end.z - h).abs() < 1e-9)
        .map(|e| FillCurve::Edge {
            body: walls,
            edge: e.id,
        })
        .collect();
    let lid = k
        .fill(&FillSpec {
            curves: top,
            source: 2,
        })
        .unwrap()
        .bodies[0];
    let joined = match order {
        TrayOrder::LidAsTarget => k.boolean(BoolOp::Union, lid, &[walls]),
        _ => k.boolean(BoolOp::Union, walls, &[lid]),
    };
    let mut tray = joined.unwrap().bodies[0];
    if order != TrayOrder::CornersThenLid {
        let upright = upright_edges(k, tray);
        assert_eq!(upright.len(), 4, "{order:?}");
        tray = k
            .fillet_with(tray, &upright, &FilletSpec::radius(big))
            .unwrap()
            .bodies[0];
    }
    let edges = k.edges(tray).unwrap();
    let pick = edges
        .iter()
        .find(|e| {
            e.curve == CurveKind::Line
                && (e.mid.z - h).abs() < 1e-9
                && (e.mid.y + d / 2.0).abs() < 1e-9
        })
        .expect("the rim's front edge");
    k.fillet_with(tray, &[pick.id], &FilletSpec::radius(small))
        .unwrap()
        .bodies[0]
}

/// The volume of the solid tray `w` × `d` × `h` (corners `big`, rim `small`): its plan by its
/// height, less what the rim's round takes off, the gap between a square corner and its
/// quarter circle along the straights and (by Pappus) round the corners.
fn solid_tray_volume([w, d, h, big, small]: [f64; 5]) -> f64 {
    let plan = w * d - (4.0 - PI) * big * big;
    let straights = 2.0 * (w - 2.0 * big) + 2.0 * (d - 2.0 * big);
    let gap = (1.0 - PI / 4.0) * small * small;
    plan * h - straights * gap - 2.0 * PI * ((big - small) * gap + small.powi(3) / 6.0)
}

/// The tray `t` outside (or, negative, inside) the tray `dims`.
fn tray_beside([w, d, h, big, small]: [f64; 5], t: f64) -> [f64; 5] {
    [w + 2.0 * t, d + 2.0 * t, h + t, big + t, small + t]
}

/// Issue #379: "Thicken surface produces incorrect geometry". The rounded tray's surface
/// thickened inwards came out with a whole ring at each corner of the inner rim. Moved in,
/// the faces' new edges are found where their surfaces meet, and a corner's torus only
/// touches the rounds it runs on into: the curve found between two tangent surfaces was open,
/// and its long way round taken for the arc, so the exact inset failed and the solid was made
/// up face by face, wrongly. The arcs of tangent pairs are now moved with their faces.
///
/// Over the three ways of building the surface and sizes of it, thickened each way: one
/// sound solid of 35 faces, its volume the difference of the tray's and the tray `t` inside
/// or outside it, as the solid tray shelled without its foot has it.
#[test]
fn a_rounded_tray_thickens_alike_however_it_was_built() {
    for (dims, t) in [
        ([150.0, 75.0, 20.0, 20.0, 6.0], 5.0),
        ([150.0, 75.0, 20.0, 20.0, 6.0], 2.0),
        ([60.0, 40.0, 25.0, 12.0, 4.0], 3.0),
        ([60.0, 40.0, 25.0, 12.0, 6.0], 3.0),
    ] {
        trays_thicken(dims, t);
    }
}

/// Beside #379: a rim's round larger than what the corner's leaves inside it (R8 on corners of
/// R12: the corner's torus is a spindle, its tube wider than its ring). The exact inset doesn't
/// apply and the solid is made up face by face, from each face's slab: a slab's end on a closed
/// surface was once built as all of that surface but the face (its loops run the wrong way
/// round for the way it faced).
#[test]
fn a_tray_with_spindle_corners_thickens_alike_however_it_was_built() {
    trays_thicken([60.0, 40.0, 25.0, 12.0, 8.0], 3.0);
    trays_thicken([60.0, 40.0, 25.0, 12.0, 8.0], 1.0);
}

/// The tray `dims` built each way and thickened `t` each way: see
/// [`a_rounded_tray_thickens_alike_however_it_was_built`].
fn trays_thicken(dims: [f64; 5], t: f64) {
    {
        let inside = solid_tray_volume(dims) - solid_tray_volume(tray_beside(dims, -t));
        let outside = solid_tray_volume(tray_beside(dims, t)) - solid_tray_volume(dims);
        for order in [
            TrayOrder::CornersThenLid,
            TrayOrder::LidThenCorners,
            TrayOrder::LidAsTarget,
        ] {
            let mut k = NativeKernel::new();
            let tray = rounded_tray(&mut k, order, dims);
            let mut got = Vec::new();
            for (along, against) in [(t, 0.0), (0.0, t)] {
                let what = format!("{dims:?} {order:?}, {along} along and {against} against");
                let spec = ThickenSpec {
                    bodies: vec![tray],
                    faces: vec![],
                    profiles: vec![],
                    along,
                    against,
                    sharp: false,
                    source: 9,
                };
                let solid = k
                    .thicken_surfaces(&spec)
                    .unwrap_or_else(|e| panic!("{what}: {e}"))
                    .bodies[0];
                sound(&k, solid, &what);
                assert_eq!(k.faces(solid).unwrap().len(), 35, "{what}");
                got.push((volume(&k, solid), what));
            }
            // (Which side a surface's normals point to follows from how it was joined.)
            got.sort_by(|a, b| a.0.total_cmp(&b.0));
            close(got[0].0, inside, 1e-6 * inside, &got[0].1);
            close(got[1].0, outside, 1e-6 * outside, &got[1].1);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// #409: a torus, a slot cut through one side of it, the slot filled again and the two joined.

/// The torus's major and minor radii: its hole is 40 mm across.
const TORUS: (f64, f64) = (30.0, 10.0);

/// The torus about Z with the slot |x| < `w`, y > 0 cut through it, and the fill: the cut face
/// at x = −`w` extruded up to the one at x = `w` (the report's Extrude, New, Up to face). Also
/// the area of one cut face, and of all the slot's faces on the torus: the two cut faces and,
/// for a slot wider than the hole, what its end at y = 0 cut (inside the fill's flat side while
/// `w` is under the major radius).
fn slotted_torus(k: &mut NativeKernel, w: f64) -> (BodyId, BodyId, f64, f64) {
    let (major, minor) = TORUS;
    // Front: sketch x is model X, sketch y is model Z.
    let front = Plane {
        origin: Point3::origin(),
        x_dir: Vector3::x_axis(),
        normal: -Vector3::y_axis(),
    };
    let circle = Curve2::Circle {
        center: Point2::new(-major, 0.0),
        radius: minor,
        source: None,
    };
    let region = Region {
        outer: Loop {
            curves: vec![circle],
        },
        holes: vec![],
        source: None,
    };
    let z = Axis {
        origin: Point3::origin(),
        dir: Vector3::z_axis(),
    };
    let torus = k
        .revolve(&Profile::new(front, vec![region]), z, 2.0 * PI)
        .unwrap()
        .bodies[0];
    // The report's rectangle on Top, 50 mm long from the axis, extruded 25 mm symmetric.
    let c = [(-w, 50.0), (w, 50.0), (w, 0.0), (-w, 0.0)].map(|(x, y)| Point2::new(x, y));
    let outline = Region {
        outer: Loop {
            curves: (0..4).map(|i| line(c[i], c[(i + 1) % 4])).collect(),
        },
        holes: vec![],
        source: None,
    };
    let slot = k
        .extrude(
            &Profile::new(Plane::top(), vec![outline]),
            Extent::Symmetric(25.0),
        )
        .unwrap()
        .bodies[0];
    let ring = k.boolean(BoolOp::Subtract, torus, &[slot]).unwrap().bodies[0];
    sound(k, ring, &format!("the slotted torus, w = {w}"));
    // The whole torus is 2π²Rr²; a slot through all of one side takes under half of it.
    let whole = 2.0 * PI * PI * major * minor * minor;
    close(volume(k, torus), whole, 1e-9 * whole, "the torus's volume");
    let left = volume(k, ring) / whole;
    assert!(
        left > 0.5 && left < 1.0,
        "the slot takes {}, w = {w}",
        1.0 - left
    );
    // The cut faces: the ring's faces on x = ±w.
    let cut = |k: &NativeKernel, sign: f64| -> Vec<FaceInfo> {
        k.faces(ring)
            .unwrap()
            .into_iter()
            .filter(|f| {
                f.plane.is_some_and(|pl| {
                    pl.normal.x.abs() > 1.0 - 1e-9 && (pl.origin.x - sign * w).abs() < 1e-6
                })
            })
            .collect()
    };
    let (from, to) = (cut(k, -1.0), cut(k, 1.0));
    assert_eq!(
        (from.len(), to.len()),
        (1, 1),
        "one cut face a side, w = {w}"
    );
    let plane = from[0].plane.unwrap();
    let spec = ExtrudeSpec {
        end: ExtrudeEnd::UpToFace {
            body: ring,
            face: to[0].id,
            offset: 0.0,
        },
        faces: vec![FaceInput {
            body: ring,
            face: from[0].id,
            source: 1,
        }],
        ..ExtrudeSpec::blind(Vector3::x_axis(), 1.0)
    };
    let fill = k
        .extrude_with(&Profile::new(plane, vec![]), &spec)
        .unwrap()
        .bodies[0];
    sound(k, fill, &format!("the fill, w = {w}"));
    let flat: Vec<f64> = k
        .faces(ring)
        .unwrap()
        .iter()
        .filter(|f| f.plane.is_some())
        .map(|f| f.area)
        .collect();
    // The two cut faces, and past the hole's width the two slivers the slot's end cut.
    let want = if w > major - minor { 4 } else { 2 };
    assert_eq!(flat.len(), want, "the slot's faces, w = {w}");
    (ring, fill, from[0].area, flat.iter().sum())
}

/// The slot filled and joined, either part first: one sound body, of the parts' volumes
/// together, whose skin is theirs less the slot's faces and what covers them on the fill.
fn a_filled_slot_joins(w: f64) {
    for fill_first in [false, true] {
        let mut k = NativeKernel::new();
        let (ring, fill, cut, slot) = slotted_torus(&mut k, w);
        let what = format!("w = {w}, fill first {fill_first}");
        // Volumes and areas are integrated to about 1e-10 of themselves.
        let v0 = volume(&k, ring);
        close(
            volume(&k, fill),
            cut * 2.0 * w,
            1e-9 * v0,
            &format!("the fill's volume, {what}"),
        );
        let (v, a) = (
            volume(&k, ring) + volume(&k, fill),
            area(&k, ring) + area(&k, fill) - 2.0 * slot,
        );
        let (target, tool) = if fill_first {
            (fill, ring)
        } else {
            (ring, fill)
        };
        let joined = k
            .boolean(BoolOp::Union, target, &[tool])
            .unwrap_or_else(|e| panic!("the union, {what}: {e}"))
            .bodies;
        assert_eq!(joined.len(), 1, "one body, {what}");
        sound(&k, joined[0], &format!("the joined body, {what}"));
        close(
            volume(&k, joined[0]),
            v,
            1e-9 * v,
            &format!("volume, {what}"),
        );
        // Past the major radius the slot's end cuts more than the fill's flat side covers:
        // the skin is no simple sum there.
        if w > TORUS.0 {
            continue;
        }
        close(area(&k, joined[0]), a, 1e-9 * a, &format!("area, {what}"));
        // No cut face is left: the torus and the fill's wall, and past the hole's width (at
        // it the cut face only touches the slot's end) the fill's flat side at the axis.
        let flat = k
            .faces(joined[0])
            .unwrap()
            .iter()
            .filter(|f| f.plane.is_some())
            .count();
        assert_eq!(
            flat,
            usize::from(w > TORUS.0 - TORUS.1),
            "flat faces, {what}"
        );
    }
}

/// The report: the 30 mm slot that joined, and the 38 mm one, just under the hole's 40 mm,
/// that didn't.
#[test]
fn a_slot_through_a_torus_filled_and_joined() {
    for w in [15.0, 19.0] {
        a_filled_slot_joins(w);
    }
}

/// Round the report: narrow slots, and ones ever closer to the hole's width, where the cut
/// faces' outlines come to a point at the hole.
#[test]
fn slots_up_to_a_torus_hole_filled_and_joined() {
    for w in [2.0, 10.0, 17.5, 19.5, 19.9, 19.99, 19.999] {
        a_filled_slot_joins(w);
    }
}

/// Slots as wide as the hole and wider: each cut face reaches across the hole to the slot's
/// end at the axis, and the fill's flat side there covers the slivers the slot's end cut.
#[test]
fn slots_wider_than_a_torus_hole_filled_and_joined() {
    for w in [20.0, 20.001, 21.0, 25.0, 29.0, 30.0, 35.0] {
        a_filled_slot_joins(w);
    }
}

// ---------------------------------------------------------------------------------------------
// #410: a block's long edge filleted together with the edges between the chamfers of its ends.

/// The reporter's block (150 × 75 × 50 about the origin's X and Y, on z = 0), the four edges
/// of each end face (x = ±75) chamfered by `c`.
fn ends_chamfered_block(k: &mut NativeKernel, c: f64) -> BodyId {
    let b = polygon(
        k,
        &[(-75.0, -37.5), (75.0, -37.5), (75.0, 37.5), (-75.0, 37.5)],
        50.0,
    );
    let edges: Vec<EdgeId> = k
        .edges(b)
        .unwrap()
        .into_iter()
        .filter(|e| e.mid.x.abs() > 75.0 - 1e-9)
        .map(|e| e.id)
        .collect();
    assert_eq!(edges.len(), 8);
    k.chamfer(b, &edges, ChamferSpec::EqualDistance(c))
        .unwrap()
        .bodies[0]
}

/// The volume both rounds of #410's corner at x < 0 take off: the long edge's (top and front)
/// and that of the edge between the top and front chamfers `c` of the end, of radius `r`.
/// Integrated over the short round's section (the wedge between the chamfers, 120° wide, up to
/// the ball's contacts and outside the ball), in cells of `r`/`n`: the length, of the line
/// along the edge through each cell, that lies in the solid and in the long round (within `r`
/// of the top and of the front, outside its cylinder).
fn rounds_overlap(c: f64, r: f64, n: usize) -> f64 {
    // Where the four faces meet, the short edge's direction, and across it: into the solid
    // midway between the chamfers, and square to that.
    let p = Point3::new(c - 75.0, -37.5, 50.0);
    let along = Vector3::new(-1.0, 1.0, -1.0).normalize();
    let inward = Vector3::new(2.0, 1.0, -1.0).normalize();
    let across = Vector3::new(0.0, 1.0, 1.0).normalize();
    // The short round's axis and contacts, from the edge.
    let (axis, contact) = (2.0 * r / 3f64.sqrt(), r / (2.0 * 3f64.sqrt()));
    // The long round's axis.
    let (yc, zc) = (r - 37.5, 50.0 - r);
    let h = r / n as f64;
    let mut sum = 0.0;
    for i in 0..(contact / h).ceil() as usize {
        let a = (i as f64 + 0.5) * h;
        let wide = a * 3f64.sqrt();
        for j in 0..(2.0 * wide / h).ceil() as usize {
            let b = -wide + (j as f64 + 0.5) * h;
            if a > contact || b > wide || (a - axis).powi(2) + b * b <= r * r {
                continue;
            }
            let q = p + inward * a + across * b;
            // The stretch of q + s·along past the end face, under the top and behind the
            // front, within r of each.
            let (mut s0, mut s1) = (f64::NEG_INFINITY, f64::INFINITY);
            for (at, d, lo, hi) in [
                (q.x, along.x, -75.0, f64::INFINITY),
                (q.y, along.y, -37.5, yc),
                (q.z, along.z, zc, 50.0),
            ] {
                let (x, y) = ((lo - at) / d, (hi - at) / d);
                s0 = s0.max(x.min(y));
                s1 = s1.min(x.max(y));
            }
            if s1 <= s0 {
                continue;
            }
            // Less its stretch inside the long round's cylinder.
            let (u, v) = (q.y - yc, q.z - zc);
            let (qa, qb, qc) = (
                along.y.powi(2) + along.z.powi(2),
                u * along.y + v * along.z,
                u * u + v * v - r * r,
            );
            let disc = qb * qb - qa * qc;
            let inside = if disc > 0.0 {
                let (x, y) = ((-qb - disc.sqrt()) / qa, (-qb + disc.sqrt()) / qa);
                (y.min(s1) - x.max(s0)).max(0.0)
            } else {
                0.0
            };
            sum += (s1 - s0 - inside) * h * h;
        }
    }
    sum
}

/// #410: the long top edge of a block filleted together with the short edges at its ends that
/// lie between the chamfers of the end faces. At each end two rounds meet that share no face
/// (the long one lies between the top and the front, the short one between two chamfers): each
/// takes off what it takes off alone, and they meet where their cylinders cross. The corner was
/// a creased patch between sections set back along the edges (a radius of 5), or the rounds
/// stopped at a flat face across the corner (10, the reporter's).
#[test]
fn fillets_with_no_face_in_common_meet_where_they_cross() {
    for (c, r) in [(10.0, 10.0), (10.0, 5.0), (10.0, 2.0), (6.0, 4.0)] {
        let mut k = NativeKernel::new();
        let b = ends_chamfered_block(&mut k, c);
        let edges = k.edges(b).unwrap();
        let at = |x: f64, y: f64, z: f64| {
            edges
                .iter()
                .find(|e| (e.mid - Point3::new(x, y, z)).norm() < 1e-6)
                .expect("an edge there")
                .id
        };
        let long = at(0.0, -37.5, 50.0);
        let m = c / 2.0;
        let left = at(m - 75.0, m - 37.5, 50.0 - m);
        let right = at(75.0 - m, m - 37.5, 50.0 - m);
        let v0 = volume(&k, b);
        let mut removes = |set: &[EdgeId]| {
            let f = k
                .fillet_with(b, set, &FilletSpec::radius(r))
                .unwrap()
                .bodies[0];
            sound(
                &k,
                f,
                &format!("chamfer {c}, radius {r}, {} edges", set.len()),
            );
            (v0 - volume(&k, f), f)
        };
        let (v_long, _) = removes(&[long]);
        let (v_left, _) = removes(&[left]);
        let (v_right, _) = removes(&[right]);
        close(v_left, v_right, 1e-9 * v0, "the two ends' rounds");
        let (v_two, _) = removes(&[long, left]);
        let (v_all, f) = removes(&[long, left, right]);
        // Nothing but the block's faces and the three rounds, each a cylinder of the radius:
        // no patch and no flat face in the corners.
        let faces = k.faces(f).unwrap();
        let what = format!("chamfer {c}, radius {r}");
        let planes = faces
            .iter()
            .filter(|f| f.kind == SurfaceKind::Plane)
            .count();
        let rounds: Vec<_> = faces
            .iter()
            .filter(|f| f.kind == SurfaceKind::Cylinder)
            .collect();
        assert_eq!((planes, rounds.len(), faces.len()), (14, 3, 17), "{what}");
        for f in &rounds {
            close(f.radius.expect("a cylinder's radius"), r, 1e-9, &what);
        }
        // Together they take off what each takes off alone, less what both do. (The overlap
        // is integrated by the midpoint rule, its cells cut off square at the section's edges:
        // good to about 2e-4 of itself at this size of cell, where the kernel's volumes, of
        // planes and cylinders, are closed forms.)
        let both = rounds_overlap(c, r, 1000);
        let tol = 1e-3 * both;
        close(v_two, v_long + v_left - both, tol, &what);
        close(
            v_all,
            v_long + v_left + v_right - 2.0 * both,
            2.0 * tol,
            &what,
        );
    }
}

/// #410's block with one end's top edge and front edge cut off by planes: the top's from `a`
/// along the top to `b` down the end, the front's from `a` along the front to `d` in from it
/// across the end. Both pass through the long edge `a` from the end, where four faces meet.
fn end_cut_aslant(k: &mut NativeKernel, a: f64, b: f64, d: f64) -> BodyId {
    let block = polygon(
        k,
        &[(-75.0, -37.5), (75.0, -37.5), (75.0, 37.5), (-75.0, 37.5)],
        50.0,
    );
    // A triangle on the far side of the line from p to q (left of it), well past both.
    let beyond = |p: Point2<f64>, q: Point2<f64>| {
        let along = q - p;
        let out = Vector2::new(-along.y, along.x);
        let (p, q) = (p - along * 3.0, q + along * 3.0);
        vec![line(p, q), line(q, p + out * 9.0), line(p + out * 9.0, p)]
    };
    // Sketched on the plane y = −60 looking along +Y: its y axis is −Z.
    let side = Plane {
        origin: Point3::new(0.0, -60.0, 0.0),
        x_dir: Vector3::x_axis(),
        normal: Vector3::y_axis(),
    };
    let top = prism(
        k,
        side,
        beyond(Point2::new(a - 75.0, -50.0), Point2::new(-75.0, b - 50.0)),
        120.0,
    );
    let under = Plane {
        origin: Point3::new(0.0, 0.0, -10.0),
        ..Plane::top()
    };
    let front = prism(
        k,
        under,
        beyond(Point2::new(a - 75.0, -37.5), Point2::new(-75.0, d - 37.5)),
        70.0,
    );
    k.boolean(BoolOp::Subtract, block, &[top, front])
        .unwrap()
        .bodies[0]
}

/// #410 with the corner out of square: the end's top and front edges cut off at other angles
/// (the two rounds' axes then don't meet, and their cylinders cross in a curve that is no
/// ellipse; the edges turn more or less there), and rounds sized by their width (so of two
/// radii, the long edge's faces being square and the short edge's 120° apart). Whatever the
/// turn, the corner is the two cylinders crossing: no other face, and less taken off than the
/// rounds take alone, more than either does.
#[test]
fn fillets_with_no_face_in_common_cross_out_of_square() {
    let width = |w: f64| FilletSpec {
        size: FilletSize::Width(w),
        ..FilletSpec::radius(1.0)
    };
    for (cut, spec, what) in [
        (
            Some((10.0, 12.5, 10.0)),
            FilletSpec::radius(5.0),
            "12.5 down",
        ),
        (Some((10.0, 10.0, 14.0)), FilletSpec::radius(5.0), "14 in"),
        (
            Some((8.0, 5.0, 12.0)),
            FilletSpec::radius(3.0),
            "5 down, 12 in",
        ),
        (
            Some((6.0, 14.0, 13.0)),
            FilletSpec::radius(3.0),
            "14 down, 13 in",
        ),
        (None, width(6.0), "width 6"),
    ] {
        let mut k = NativeKernel::new();
        let b = match cut {
            Some((a, b, d)) => end_cut_aslant(&mut k, a, b, d),
            None => ends_chamfered_block(&mut k, 10.0),
        };
        let flat = k.faces(b).unwrap().len();
        let edges = k.edges(b).unwrap();
        let long = edges
            .iter()
            .find(|e| (e.mid.y + 37.5).abs() < 1e-9 && (e.mid.z - 50.0).abs() < 1e-9)
            .expect("the long edge")
            .id;
        // The edge between the top's cut and the front's at x < 0: aslant to all three axes,
        // by the top and the front.
        let short = edges
            .iter()
            .find(|e| {
                (e.end - e.start).iter().all(|x| x.abs() > 1.0)
                    && e.mid.x < 0.0
                    && e.mid.y < 0.0
                    && e.mid.z > 25.0
            })
            .expect("the edge between the cuts")
            .id;
        let v0 = volume(&k, b);
        let mut removes = |set: &[EdgeId]| {
            let f = k
                .fillet_with(b, set, &spec)
                .unwrap_or_else(|e| panic!("{what}, {} edges: {e}", set.len()))
                .bodies[0];
            sound(&k, f, what);
            (v0 - volume(&k, f), f)
        };
        let (v_long, _) = removes(&[long]);
        let (v_short, _) = removes(&[short]);
        let (v_both, f) = removes(&[long, short]);
        let faces = k.faces(f).unwrap();
        let count = |kind| faces.iter().filter(|f| f.kind == kind).count();
        assert_eq!(
            (
                count(SurfaceKind::Plane),
                count(SurfaceKind::Cylinder),
                faces.len()
            ),
            (flat, 2, flat + 2),
            "{what}"
        );
        assert!(
            v_both < v_long + v_short && v_both > v_long + 0.5 * v_short,
            "{what}: {v_both} of {v_long} and {v_short}"
        );
    }
}

/// Opposite edges of a pyramid rounded (they meet at its apex, with no face in common, at a
/// right angle or so): as #410's, each round takes off what it takes off alone and the two
/// cross in a crease over the apex. The pyramid's five faces and two cylinders.
#[test]
fn opposite_edges_of_a_pyramid_rounded_cross_over_its_apex() {
    use cadrs_kernel::native::draw::Shape;
    let mut k = NativeKernel::new();
    let s = k.wedge(10.0, 7.0, 10.0, [5.0, 5.0, 5.0, 5.0]).unwrap();
    let Shape::Body(b) = k.tscale(&s, 0.0, 0.0, 0.0, 5.0).unwrap() else {
        unreachable!()
    };
    let apex = Point3::new(25.0, 35.0, 25.0);
    let edges = k.edges(b).unwrap();
    let to = |x: f64, z: f64| {
        let mid = apex + (Point3::new(x, 0.0, z) - apex) * 0.5;
        edges
            .iter()
            .find(|e| (e.mid - mid).norm() < 1e-6)
            .expect("an edge to the apex")
            .id
    };
    let (one, other) = (to(0.0, 0.0), to(50.0, 50.0));
    let v0 = volume(&k, b);
    let r = 2.5;
    let mut removes = |set: &[EdgeId]| {
        let f = k
            .fillet_with(b, set, &FilletSpec::radius(r))
            .unwrap()
            .bodies[0];
        sound(&k, f, "a pyramid");
        (v0 - volume(&k, f), f)
    };
    let (v_one, _) = removes(&[one]);
    let (v_other, _) = removes(&[other]);
    close(v_one, v_other, 1e-9 * v0, "opposite edges");
    let (v_both, f) = removes(&[one, other]);
    let faces = k.faces(f).unwrap();
    let count = |kind| faces.iter().filter(|f| f.kind == kind).count();
    assert_eq!(
        (
            count(SurfaceKind::Plane),
            count(SurfaceKind::Cylinder),
            faces.len()
        ),
        (5, 2, 7)
    );
    for f in faces.iter().filter(|f| f.kind == SurfaceKind::Cylinder) {
        close(f.radius.expect("a cylinder's radius"), r, 1e-9, "a pyramid");
    }
    assert!(
        v_both < v_one + v_other && v_both > v_one,
        "{v_both} of {v_one} and {v_other}"
    );
}

// ---------------------------------------------------------------------------------------------
// #482: a tapered cylinder by a loft between two circles, rounded and shelled.

/// The circle of radius `r` about the Z axis at height `z`.
fn disc(z: f64, r: f64) -> Profile {
    let circle = Curve2::Circle {
        center: Point2::new(0.0, 0.0),
        radius: r,
        source: None,
    };
    let plane = Plane {
        origin: Point3::new(0.0, 0.0, z),
        ..Plane::top()
    };
    Profile::new(
        plane,
        vec![Region {
            outer: Loop {
                curves: vec![circle],
            },
            holes: vec![],
            source: None,
        }],
    )
}

/// The frustum from radius `r0` at z = 0 to `r1` at z = `h`, lofted between its end circles.
fn frustum_by_loft(k: &mut NativeKernel, r0: f64, r1: f64, h: f64) -> BodyId {
    let spec = LoftSpec {
        body: BodyKind::Solid,
        sections: vec![
            LoftSection::Profile(disc(0.0, r0)),
            LoftSection::Profile(disc(h, r1)),
        ],
        start: LoftEnd::default(),
        end: LoftEnd::default(),
        source: 0,
    };
    k.loft_with(&spec).unwrap().bodies[0]
}

/// The same frustum as a cylinder of radius `r0` extruded by `h` and its wall drafted.
fn frustum_by_draft(k: &mut NativeKernel, r0: f64, r1: f64, h: f64) -> BodyId {
    let b = prism(
        k,
        Plane::top(),
        disc(0.0, r0).regions[0].outer.curves.clone(),
        h,
    );
    if r0 == r1 {
        return b;
    }
    let wall: Vec<FaceId> = k
        .faces(b)
        .unwrap()
        .into_iter()
        .filter(|f| f.plane.is_none())
        .map(|f| f.id)
        .collect();
    let spec = DraftSpec {
        faces: wall,
        angle: ((r0 - r1) / h).atan(),
        pull: Vector3::z_axis(),
        neutral: Point3::origin(),
        neutral_normal: None,
        tangent_propagation: true,
    };
    k.draft(b, &spec).unwrap().bodies[0]
}

/// Issue #482: a tapered cylinder lofted between two circles, its rims filleted, didn't shell
/// ("the moved faces no longer meet at a corner"); extruded and drafted, it did. The loft's rims
/// were the circles' B-splines, the draft's circles. However the frustum was made (narrowing,
/// widening, or a cylinder), with no rim, its bottom or both rounded, it is one shape: every
/// shell of it builds, sound, to the same volume, opened at its top or bottom, inward or out.
#[test]
fn a_lofted_frustum_rounds_and_shells_as_the_drafted_one() {
    let (r0, h, round, t) = (20.0, 40.0, 3.0, 2.0);
    for r1 in [15.0, 20.0, 24.0] {
        for rounded in ["none", "bottom", "both"] {
            for (open, n) in [("top", Vector3::z()), ("bottom", -Vector3::z())] {
                for outward in [false, true] {
                    let mut k = NativeKernel::new();
                    let mut got: Option<f64> = None;
                    for made in ["draft", "loft"] {
                        let what = format!(
                            "r1 {r1}, by {made}, rounded {rounded}, open {open}, outward {outward}"
                        );
                        let b = if made == "loft" {
                            frustum_by_loft(&mut k, r0, r1, h)
                        } else {
                            frustum_by_draft(&mut k, r0, r1, h)
                        };
                        sound(&k, b, &what);
                        let rims: Vec<EdgeId> = k
                            .edges(b)
                            .unwrap()
                            .iter()
                            .filter(|e| (e.start - e.end).norm() < 1e-9)
                            .filter(|e| rounded == "both" || e.start.z.abs() < 1e-9)
                            .map(|e| e.id)
                            .collect();
                        let b = if rounded == "none" {
                            b
                        } else {
                            k.fillet_with(b, &rims, &FilletSpec::radius(round))
                                .unwrap_or_else(|e| panic!("{what}: fillet: {e}"))
                                .bodies[0]
                        };
                        let s = k
                            .shell_with(b, &shell_spec(face(&k, b, n), t, true, outward))
                            .unwrap_or_else(|e| panic!("{what}: {e}"))
                            .bodies[0];
                        sound(&k, s, &what);
                        let v = volume(&k, s);
                        let want = *got.get_or_insert(v);
                        close(v, want, 1e-7 * want, &what);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// #515: the foot of a post on a plate whose side walls are tangent to the post.

/// A plate `h` thick round two posts (radius `ra` at the origin, `rb` at (0, `d`)), its walls
/// the posts' common tangents, the posts standing `up` above z = 0, their seams at the angle
/// `seam` from X.
fn posts_on_a_plate(k: &mut NativeKernel, [ra, rb, d, h, up]: [f64; 5], seam: f64) -> BodyId {
    let (s, c) = ((ra - rb) / d, (1.0 - ((ra - rb) / d).powi(2)).sqrt());
    let outline = [
        (ra * c, ra * s),
        (rb * c, d + rb * s),
        (-rb * c, d + rb * s),
        (-ra * c, ra * s),
    ];
    let plate = polygon(k, &outline, h);
    let mut post = |y: f64, r: f64| {
        let turned = Plane {
            origin: Point3::new(0.0, y, 0.0),
            x_dir: nalgebra::Unit::new_normalize(Vector3::new(seam.cos(), seam.sin(), 0.0)),
            ..Plane::top()
        };
        rod(k, turned, (0.0, 0.0), r, up)
    };
    let (a, b) = (post(0.0, ra), post(d, rb));
    k.boolean(BoolOp::Union, plate, &[a, b]).unwrap().bodies[0]
}

/// What a fillet of radius `r` adds round the foot of a post of radius `a`, over the `sweep` of
/// it between two walls tangent to the post: at `rho` from the axis each wall takes
/// acos(a/rho) off the sweep.
fn foot_between_tangent_walls(a: f64, sweep: f64, r: f64) -> f64 {
    // rho = a + r·u², smooth at the post, where the walls' part grows as a square root.
    integral(
        |u| {
            let x = r * u * u;
            let rho = a + x;
            let height = r - (r * r - (r - x) * (r - x)).max(0.0).sqrt();
            height * rho * (sweep - 2.0 * (a / rho).acos()) * 2.0 * r * u
        },
        0.0,
        1.0,
        20_000,
    )
}

/// Issue #515: the fillet round the foot ran on past the plate's walls as a fin in the air. It
/// ends flush with them, wherever the post's seam is: clear of the foot, at either end of it, or
/// in it (near an end, the fillet's end running back past it).
#[test]
fn a_foot_between_walls_tangent_to_its_post_rounds_flush_with_them() {
    let dims @ [ra, rb, d, h, _]: [f64; 5] = [30.0, 15.0, 80.0, 14.1, 48.58];
    let lean = ((ra - rb) / d).asin();
    for (at, a, sweep) in [(0.0, ra, PI - 2.0 * lean), (d, rb, PI + 2.0 * lean)] {
        for seam in [0.0, lean, 0.5 * PI, PI - lean, -0.5 * PI] {
            for r in [0.5, 2.0, 5.0, 8.0] {
                let what = format!("post of radius {a}, seam at {seam}, r {r}");
                let mut k = NativeKernel::new();
                let b = posts_on_a_plate(&mut k, dims, seam);
                let foot: Vec<EdgeId> = k
                    .edges(b)
                    .unwrap()
                    .iter()
                    .filter(|e| {
                        let m = e.mid;
                        (m.z - h).abs() < 1e-6 && (m.x.hypot(m.y - at) - a).abs() < 1e-6
                    })
                    .map(|e| e.id)
                    .collect();
                assert!(!foot.is_empty(), "{what}: no foot");
                let want = foot_between_tangent_walls(a, sweep, r);
                // A conic as round as the circle, which the blend tool builds (not yet where the
                // seam splits the foot).
                if foot.len() == 1 {
                    let rho = 0.5f64.sqrt() / (1.0 + 0.5f64.sqrt());
                    let spec = FilletSpec {
                        profile: FilletProfile::Conic { rho },
                        ..FilletSpec::radius(r)
                    };
                    let f = k
                        .fillet_with(b, &foot, &spec)
                        .unwrap_or_else(|e| panic!("{what}, conic: {e}"))
                        .bodies[0];
                    sound(&k, f, &what);
                    let added = volume(&k, f) - volume(&k, b);
                    close(added, want, 1e-5 * want, &format!("{what}, conic"));
                }
                let f = k
                    .fillet_with(b, &foot, &FilletSpec::radius(r))
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                sound(&k, f.bodies[0], &what);
                let added = volume(&k, f.bodies[0]) - volume(&k, b);
                close(added, want, 1e-6 * want, &what);
                for (_, o) in &f.history.generated {
                    assert!(
                        matches!(o, Origin::FromEdge { body, edge } if *body == b && foot.contains(edge)),
                        "{what}: a face from {o:?}"
                    );
                }
            }
        }
    }
}

/// The outline of a post symmetric about X and Y, its sides upright where it crosses X.
#[derive(Debug, Clone, Copy)]
enum PostOutline {
    /// An ellipse of semi-axes `a` along X and `b` along Y, its seam at the parameter `seam`.
    Ellipse { a: f64, b: f64, seam: f64 },
    /// A cubic spline over y > 0 and its mirror image: `a` from the centre along X, `3b/4` of
    /// its poles' height `b` along Y.
    Spline { a: f64, b: f64 },
    /// The same as one closed spline, starting at the side.
    Closed { a: f64, b: f64 },
}

impl PostOutline {
    fn curves(self) -> Vec<Curve2> {
        match self {
            Self::Ellipse { a, b, seam } => vec![Curve2::EllipseArc {
                center: Point2::origin(),
                major_radius: a,
                minor_radius: b,
                rotation: 0.0,
                start: seam,
                sweep: 2.0 * PI,
                source: None,
            }],
            Self::Closed { a, b } => vec![Curve2::Spline {
                degree: 3,
                knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 2.0],
                poles: [
                    (a, 0.0),
                    (a, b),
                    (-a, b),
                    (-a, 0.0),
                    (-a, -b),
                    (a, -b),
                    (a, 0.0),
                ]
                .map(|(x, y)| Point2::new(x, y))
                .to_vec(),
                weights: vec![],
                source: None,
            }],
            Self::Spline { a, b } => [1.0, -1.0]
                .map(|s| Curve2::Bezier {
                    poles: [(s * a, 0.0), (s * a, s * b), (-s * a, s * b), (-s * a, 0.0)]
                        .map(|(x, y)| Point2::new(x, y)),
                    source: None,
                })
                .to_vec(),
        }
    }

    /// Half its width along X.
    fn half_width(self) -> f64 {
        match self {
            Self::Ellipse { a, .. } | Self::Spline { a, .. } | Self::Closed { a, .. } => a,
        }
    }

    /// Its point and derivative at `t`, from the side (0) to the top (1).
    fn at(self, t: f64) -> (Vector2<f64>, Vector2<f64>) {
        match self {
            Self::Ellipse { a, b, .. } => {
                let (s, c) = (0.5 * PI * t).sin_cos();
                (
                    Vector2::new(a * c, b * s),
                    Vector2::new(-a * s, b * c) * (0.5 * PI),
                )
            }
            Self::Spline { a, b } | Self::Closed { a, b } => {
                let (t, u) = (0.5 * t, 1.0 - 0.5 * t);
                (
                    Vector2::new(
                        a * (u * u * (u + 3.0 * t) - t * t * (t + 3.0 * u)),
                        3.0 * b * t * u,
                    ),
                    Vector2::new(-6.0 * a * t * u, 1.5 * b * (u - t)),
                )
            }
        }
    }

    /// What a fillet of radius `r` adds round its foot over y > 0, between walls at its sides.
    fn foot(self, r: f64) -> f64 {
        let a = self.half_width();
        // The length within the walls of the outline's offset by `x`: the outline's own from
        // where the offset meets the wall, and x for each radian it turns.
        let within = |x: f64| {
            let off = |t: f64| {
                let (p, d) = self.at(t);
                p.x + x * d.y / d.norm()
            };
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..60 {
                let m = 0.5 * (lo + hi);
                if off(m) > a { lo = m } else { hi = m }
            }
            let d = self.at(lo).1;
            let length = integral(|t| self.at(t).1.norm(), lo, 1.0, 200);
            2.0 * (length + x * d.y.atan2(-d.x))
        };
        // x = r·u², as in [`foot_between_tangent_walls`].
        integral(
            |u| {
                let x = r * u * u;
                let height = r - (r * r - (r - x) * (r - x)).max(0.0).sqrt();
                height * within(x) * 2.0 * r * u
            },
            0.0,
            1.0,
            2_000,
        )
    }
}

/// The fillet of radius `r` round the foot of a post of this outline, on a plate whose walls are
/// tangent to its sides, ends flush with them.
fn a_foot_rounds_flush(outline: PostOutline, r: f64) {
    let what = format!("{outline:?}, r {r}");
    let (a, h) = (outline.half_width(), 14.0);
    let mut k = NativeKernel::new();
    let plate = polygon(&mut k, &[(a, 0.0), (a, 80.0), (-a, 80.0), (-a, 0.0)], h);
    let post = prism(&mut k, Plane::top(), outline.curves(), 48.0);
    let b = k.boolean(BoolOp::Union, plate, &[post]).unwrap().bodies[0];
    let foot: Vec<EdgeId> = k
        .edges(b)
        .unwrap()
        .iter()
        .filter(|e| (e.mid.z - h).abs() < 1e-6 && e.curve != CurveKind::Line)
        .map(|e| e.id)
        .collect();
    assert!(!foot.is_empty(), "{what}: no foot");
    let f = k
        .fillet_with(b, &foot, &FilletSpec::radius(r))
        .unwrap_or_else(|e| panic!("{what}: {e}"))
        .bodies[0];
    sound(&k, f, &what);
    let want = outline.foot(r);
    close(volume(&k, f) - volume(&k, b), want, 1e-4 * want, &what);
}

#[test]
fn a_foot_between_walls_tangent_to_an_elliptical_post_rounds_flush_with_them() {
    for (a, b) in [(30.0, 20.0), (20.0, 30.0)] {
        for seam in [0.0, 0.5 * PI, PI, -0.5 * PI] {
            for r in [2.0, 5.0] {
                a_foot_rounds_flush(PostOutline::Ellipse { a, b, seam }, r);
            }
        }
    }
}

#[test]
fn a_foot_between_walls_tangent_to_a_spline_post_rounds_flush_with_them() {
    for (a, b) in [(30.0, 30.0), (20.0, 40.0)] {
        for r in [2.0, 5.0] {
            a_foot_rounds_flush(PostOutline::Spline { a, b }, r);
            a_foot_rounds_flush(PostOutline::Closed { a, b }, r);
        }
    }
}

#[test]
#[ignore = "a seam leaves a piece of the foot shorter than the fillet's end runs back over, and the pieces (B-splines) aren't joined"]
fn a_foot_of_an_elliptical_post_split_by_its_seam_near_a_wall_rounds_flush() {
    for seam in [0.1, PI - 0.1] {
        a_foot_rounds_flush(
            PostOutline::Ellipse {
                a: 30.0,
                b: 20.0,
                seam,
            },
            5.0,
        );
    }
}

/// A stadium on Top: half circles of radius `a` about the origin and (0, `l`), joined by lines.
fn stadium(a: f64, l: f64) -> Vec<Curve2> {
    let p = |x: f64, y: f64| Point2::new(x, y);
    let arc = |y: f64, start_angle: f64| Curve2::Arc {
        center: p(0.0, y),
        radius: a,
        start_angle,
        sweep: PI,
        source: None,
    };
    vec![
        line(p(a, 0.0), p(a, l)),
        arc(l, 0.0),
        line(p(-a, l), p(-a, 0.0)),
        arc(0.0, PI),
    ]
}

/// What a fillet of radius `r` adds in the corner between a floor and the wall on a stadium
/// (radius `a`, straights `l`) all the way round, the fillet `side` of the wall (1 outside it,
/// −1 inside).
fn stadium_corner(a: f64, l: f64, r: f64, side: f64) -> f64 {
    let height = |x: f64| r - (r * r - (r - x) * (r - x)).max(0.0).sqrt();
    let ring = integral(|x| height(x) * 2.0 * PI * (a + side * x), 0.0, r, 200_000);
    ring + 2.0 * l * r * r * (1.0 - PI / 4.0)
}

/// A conic as round as the circle between faces at a right angle, which the blend tool builds.
fn round_conic(r: f64) -> FilletSpec {
    let rho = 0.5f64.sqrt() / (1.0 + 0.5f64.sqrt());
    FilletSpec {
        profile: FilletProfile::Conic { rho },
        ..FilletSpec::radius(r)
    }
}

/// The edges of `b` at height `z` round a stadium of radius `a` and straights `l`.
fn stadium_rim(k: &NativeKernel, b: BodyId, z: f64, a: f64, l: f64) -> Vec<EdgeId> {
    k.edges(b)
        .unwrap()
        .iter()
        .filter(|e| {
            let m = e.mid;
            (m.z - z).abs() < 1e-6 && m.x.abs() < a + 1e-6 && m.y > -a - 1e-6 && m.y < l + a + 1e-6
        })
        .map(|e| e.id)
        .collect()
}

/// A post's own flat side, which its foot runs on along after an arc, is no wall to cut the
/// fill at (#515's cut took it for one, and a conic fillet lost the fill beyond it).
#[test]
fn the_foot_of_a_stadium_post_rounds_whole_past_its_flat_sides() {
    let (a, l, h) = (10.0, 30.0, 10.0);
    for r in [2.0, 4.0] {
        for (name, spec) in [("round", FilletSpec::radius(r)), ("conic", round_conic(r))] {
            let what = format!("stadium post, {name}, r {r}");
            let mut k = NativeKernel::new();
            let plate = polygon(
                &mut k,
                &[(-50.0, -50.0), (50.0, -50.0), (50.0, 80.0), (-50.0, 80.0)],
                h,
            );
            let post = prism(&mut k, Plane::top(), stadium(a, l), 40.0);
            let b = k.boolean(BoolOp::Union, plate, &[post]).unwrap().bodies[0];
            let foot = stadium_rim(&k, b, h, a, l);
            assert_eq!(foot.len(), 4, "{what}: the foot");
            let f = k
                .fillet_with(b, &foot, &spec)
                .unwrap_or_else(|e| panic!("{what}: {e}"))
                .bodies[0];
            sound(&k, f, &what);
            let want = stadium_corner(a, l, r, 1.0);
            close(volume(&k, f) - volume(&k, b), want, 1e-5 * want, &what);
        }
    }
}

/// The same inside a pocket: its floor's rim rounded, also as tight as the pocket's ends, where
/// each end's fill is a quarter ball.
#[test]
fn the_floor_of_a_stadium_pocket_rounds_whole_past_its_flat_walls() {
    let (a, l, floor) = (3.0, 12.0, 3.0);
    for r in [1.0, 3.0] {
        for (name, spec) in [("round", FilletSpec::radius(r)), ("conic", round_conic(r))] {
            let what = format!("stadium pocket, {name}, r {r}");
            let mut k = NativeKernel::new();
            let block = polygon(
                &mut k,
                &[(-20.0, -20.0), (20.0, -20.0), (20.0, 30.0), (-20.0, 30.0)],
                8.0,
            );
            let at = Plane {
                origin: Point3::new(0.0, 0.0, floor),
                ..Plane::top()
            };
            let pocket = prism(&mut k, at, stadium(a, l), 8.0);
            let b = k
                .boolean(BoolOp::Subtract, block, &[pocket])
                .unwrap()
                .bodies[0];
            let rim = stadium_rim(&k, b, floor, a, l);
            assert_eq!(rim.len(), 4, "{what}: the floor's rim");
            let f = k
                .fillet_with(b, &rim, &spec)
                .unwrap_or_else(|e| panic!("{what}: {e}"))
                .bodies[0];
            sound(&k, f, &what);
            let want = stadium_corner(a, l, r, -1.0);
            close(volume(&k, f) - volume(&k, b), want, 1e-5 * want, &what);
        }
    }
}

/// The outline through `corners` (anticlockwise) with corner k rounded to `radii[k]`, each arc
/// tangent to the two sides there and turning the way they turn.
fn rounded_polygon(corners: &[(f64, f64)], radii: &[f64]) -> Vec<Curve2> {
    let n = corners.len();
    let at = |k: usize| Vector2::new(corners[k % n].0, corners[k % n].1);
    let dir = |k: usize| (at(k + 1) - at(k)).normalize();
    // Where corner k's arc leaves the side before it and joins the side after, its centre and
    // its turn.
    let round = |k: usize| {
        let r = radii[k % n];
        let (a, b) = (dir(k + n - 1), dir(k));
        let turn = a.perp(&b).atan2(a.dot(&b));
        let t = r * (0.5 * turn.abs()).tan();
        let leave = at(k) - a * t;
        let centre = leave + Vector2::new(-a.y, a.x) * r * turn.signum();
        (leave, at(k) + b * t, centre, turn)
    };
    (0..n)
        .flat_map(|k| {
            let (leave, join, centre, turn) = round(k);
            let from = leave - centre;
            [
                Curve2::Arc {
                    center: centre.into(),
                    radius: radii[k],
                    start_angle: from.y.atan2(from.x),
                    sweep: turn,
                    source: None,
                },
                line(join.into(), round(k + 1).0.into()),
            ]
        })
        .collect()
}

/// brep-bench's fillet/l-pocket-floor-round-as-tight-as-its-corners: an L-shaped pocket's floor
/// rounded to the radius of its five convex corners, round a re-entrant corner of radius 3. The
/// blend tool builds it, and #515's cut took the pocket's flat walls for end walls.
#[test]
fn the_floor_of_an_l_pocket_rounds_as_tight_as_its_corners() {
    let mut k = NativeKernel::new();
    let block = polygon(
        &mut k,
        &[(-20.0, -20.0), (20.0, -20.0), (20.0, 20.0), (-20.0, 20.0)],
        8.0,
    );
    let outline = rounded_polygon(
        &[
            (-12.0, -12.0),
            (12.0, -12.0),
            (12.0, 0.0),
            (0.0, 0.0),
            (0.0, 12.0),
            (-12.0, 12.0),
        ],
        &[1.0, 1.0, 1.0, 3.0, 1.0, 1.0],
    );
    let at = Plane {
        origin: Point3::new(0.0, 0.0, 3.0),
        ..Plane::top()
    };
    let pocket = prism(&mut k, at, outline, 5.0);
    let b = k
        .boolean(BoolOp::Subtract, block, &[pocket])
        .unwrap()
        .bodies[0];
    let rim: Vec<EdgeId> = k
        .edges(b)
        .unwrap()
        .iter()
        .filter(|e| (e.mid.z - 3.0).abs() < 1e-6)
        .map(|e| e.id)
        .collect();
    assert_eq!(rim.len(), 12, "the floor's rim");
    let f = k
        .fillet_with(b, &rim, &FilletSpec::radius(1.0))
        .unwrap()
        .bodies[0];
    sound(&k, f, "L pocket");
    let want = 10700.0 - 38.0 * PI / 3.0 - 0.5 * PI * PI;
    close(volume(&k, f), want, 1e-6 * want, "L pocket");
}

/// CADEvolve 5080's rib: a wall 0.5 thick with its four upright edges rounded 0.3. The two
/// fillets on each narrow side run past one another and meet in a ridge, as Parasolid has them
/// (Onshape, 2026-12-05); the kernel refused them as too large for the face between.
#[test]
fn fillets_wider_than_the_face_between_them_cut_one_another() {
    let (w, d, h, r) = (0.5_f64, 1.0, 20.0, 0.3_f64);
    let mut k = DefaultKernel::new();
    let wall = k
        .primitive(&Primitive::Box {
            min: Point3::origin(),
            max: Point3::new(w, d, h),
        })
        .unwrap()
        .bodies[0];
    let upright: Vec<EdgeId> = k
        .edges(wall)
        .unwrap()
        .into_iter()
        .filter(|e| (e.end - e.start).cross(&Vector3::z()).norm() < 1e-9)
        .map(|e| e.id)
        .collect();
    assert_eq!(upright.len(), 4);
    let rounded = k.fillet(wall, &upright, r).unwrap().bodies[0];
    // A corner's fillet takes (1 − π/4) r²; two on a narrow side both take the strip between
    // their centres under the lower of their arcs.
    let corner = (1.0 - std::f64::consts::FRAC_PI_4) * r * r;
    let t = r - w / 2.0;
    let under = r * t - 0.5 * (t * (r * r - t * t).sqrt() + r * r * (t / r).asin());
    let section = w * d - 4.0 * corner + 2.0 * 2.0 * under;
    let v = k.mass_properties(rounded).unwrap().volume;
    assert!((v - section * h).abs() < 1e-9, "{v} vs {}", section * h);
    // Two flat sides, two ends, four fillets.
    assert_eq!(k.faces(rounded).unwrap().len(), 8);
}

/// CADEvolve 191: a sphere's cap with its rim chamfered. The rim's old circle stayed in the
/// body's arrays, used by no face, and was listed as an edge of the part.
#[test]
fn a_chamfered_rim_leaves_no_edge_without_faces() {
    let mut k = DefaultKernel::new();
    let ball = k
        .primitive(&Primitive::Sphere {
            center: Point3::origin(),
            radius: 12.0,
            axis: Vector3::z_axis(),
            seam: Vector3::x_axis(),
        })
        .unwrap()
        .bodies[0];
    let slab = k
        .primitive(&Primitive::Box {
            min: Point3::new(-12.0, -12.0, 8.0),
            max: Point3::new(12.0, 12.0, 12.0),
        })
        .unwrap()
        .bodies[0];
    let cap = k.boolean(BoolOp::Intersect, ball, &[slab]).unwrap().bodies[0];
    let rim: Vec<EdgeId> = k
        .edges(cap)
        .unwrap()
        .into_iter()
        .filter(|e| e.faces[0] != e.faces[1] && e.faces[1].is_some())
        .map(|e| e.id)
        .collect();
    assert_eq!(rim.len(), 1);
    let opts = ChamferOpts::new(ChamferSpec::EqualDistance(0.5));
    let cut = k.chamfer_with(cap, &rim, &opts).unwrap().bodies[0];
    assert!(k.edges(cut).unwrap().iter().all(|e| e.faces[0].is_some()));
    // (Onshape's volume for this cap, as `cadquery::tests::chamfered_sphere_rims_as_parasolid`.)
    let v = k.mass_properties(cut).unwrap().volume;
    assert!((v - 531.1410166167934).abs() < 1e-6, "{v}");
}

/// CADEvolve 3424: a ball half in a block's side, its poles on the side and its seam in the
/// half that shows. The half's round face came in two, either side of the seam, each with a
/// pole edge of its own at either pole.
#[test]
fn half_a_ball_through_its_poles_has_one_round_face() {
    let mut k = DefaultKernel::new();
    let ball = k
        .primitive(&Primitive::Sphere {
            center: Point3::new(3.0, 1.0, 0.5),
            radius: 0.5,
            axis: Vector3::z_axis(),
            seam: Vector3::x_axis(),
        })
        .unwrap()
        .bodies[0];
    let block = k
        .primitive(&Primitive::Box {
            min: Point3::new(-3.0, 0.0, 0.0),
            max: Point3::new(3.0, 3.0, 2.0),
        })
        .unwrap()
        .bodies[0];
    let joined = k.boolean(BoolOp::Union, block, &[ball]).unwrap().bodies[0];
    assert_eq!(k.faces(joined).unwrap().len(), 7);
    let m = k.mass_properties(joined).unwrap();
    let half = std::f64::consts::PI / 12.0;
    assert!((m.volume - (36.0 + half)).abs() < 1e-9, "{}", m.volume);
    let bump = k.boolean(BoolOp::Subtract, ball, &[block]).unwrap().bodies[0];
    assert_eq!(k.faces(bump).unwrap().len(), 2);
}

/// CADEvolve 4138: a ball with a hole down through its pole, cut in two across its middle and
/// joined again. Its round face's two pieces are one face as they lie, their seams end to end.
#[test]
fn a_holed_ball_s_halves_join_into_one_round_face() {
    let mut k = DefaultKernel::new();
    let ball = k
        .primitive(&Primitive::Sphere {
            center: Point3::origin(),
            radius: 10.0,
            axis: Vector3::z_axis(),
            seam: Vector3::x_axis(),
        })
        .unwrap()
        .bodies[0];
    let drill = k
        .primitive(&Primitive::Cylinder {
            base: Point3::new(0.0, 0.0, 0.0),
            axis: Vector3::z_axis(),
            radius: 1.0,
            height: 20.0,
        })
        .unwrap()
        .bodies[0];
    let holed = k.boolean(BoolOp::Subtract, ball, &[drill]).unwrap().bodies[0];
    let faces = k.faces(holed).unwrap().len();
    let volume = k.mass_properties(holed).unwrap().volume;
    let above = k
        .primitive(&Primitive::Box {
            min: Point3::new(-20.0, -20.0, 5.0),
            max: Point3::new(20.0, 20.0, 20.0),
        })
        .unwrap()
        .bodies[0];
    let top = k
        .boolean(BoolOp::Intersect, holed, &[above])
        .unwrap()
        .bodies[0];
    let bottom = k.boolean(BoolOp::Subtract, holed, &[above]).unwrap().bodies[0];
    let joined = k.boolean(BoolOp::Union, top, &[bottom]).unwrap().bodies[0];
    let kinds: Vec<_> = k
        .faces(joined)
        .unwrap()
        .iter()
        .map(|f| (f.kind, f.area))
        .collect();
    assert_eq!(kinds.len(), faces, "{kinds:?}");
    let v = k.mass_properties(joined).unwrap().volume;
    assert!((v - volume).abs() < 1e-6 * volume, "{v} vs {volume}");
}

/// CADEvolve 3648: an elliptic window half a millimetre wide cut into a dome of radius 12
/// across its seam. The seam's quarter circle was sampled every 1.2 mm against the window's
/// side, both its crossings fell between two samples, and the cut left an open shell.
#[test]
fn a_narrow_elliptic_window_across_a_ball_s_seam_is_cut() {
    let mut k = DefaultKernel::new();
    let ball = k
        .primitive(&Primitive::Sphere {
            center: Point3::origin(),
            radius: 12.0,
            axis: Vector3::z_axis(),
            seam: Vector3::x_axis(),
        })
        .unwrap()
        .bodies[0];
    // (A dome: a whole ball would be turned to put its seam elsewhere.)
    let below = k
        .primitive(&Primitive::Box {
            min: Point3::new(-13.0, -13.0, -13.0),
            max: Point3::new(13.0, 13.0, 0.0),
        })
        .unwrap()
        .bodies[0];
    let ball = k.boolean(BoolOp::Subtract, ball, &[below]).unwrap().bodies[0];
    // (On the plane tangent to the dome at 15° up its seam, cut a millimetre in.)
    let up = 15f64.to_radians();
    let out = Vector3::new(up.cos(), 0.0, up.sin());
    let window = Profile::new(
        Plane {
            origin: Point3::from(out * 12.0),
            x_dir: Vector3::y_axis(),
            normal: nalgebra::Unit::new_normalize(-out),
        },
        vec![Region {
            outer: Loop {
                curves: vec![Curve2::Ellipse {
                    center: Point2::origin(),
                    major_radius: 0.5,
                    minor_radius: 0.25,
                    rotation: 0.0,
                    source: None,
                }],
            },
            holes: vec![],
            source: None,
        }],
    );
    let cutter = k.extrude(&window, Extent::Blind(1.0)).unwrap().bodies[0];
    let before = k.mass_properties(ball).unwrap().volume;
    let cut = k.boolean(BoolOp::Subtract, ball, &[cutter]).unwrap().bodies[0];
    let taken = before - k.mass_properties(cut).unwrap().volume;
    // (The window's prism less the sliver between the tangent plane and the ball.)
    let prism = std::f64::consts::PI * 0.5 * 0.25;
    assert!(taken < prism && taken > prism - 0.01, "{taken}");
    assert_eq!(k.faces(cut).unwrap().len(), 4);
}
