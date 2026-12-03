//! The basics, crossed: each simple shape built every way a person builds it (extruded,
//! revolved, lofted, swept, extruded and drafted), each copy then rounded or chamfered or left,
//! then shelled (inward or outward, opened at its top or bottom, or hollowed), cut or joined.
//! Every combination must build, sound, and every way of building the same shape must give the
//! same volume: a combination that works one way and not another is a bug however the shape was
//! made (#482: a lofted frustum, rounded, didn't shell where the drafted one did).
//!
//! The failures are gathered and reported together, so one run shows every combination that
//! breaks.

use std::f64::consts::TAU;

use cadrs_kernel::native::kernel::NativeKernel;
use cadrs_kernel::native::topo::CheckLevel;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Unit, Vector3};

/// A combination slower than this (seconds) is named on stderr: these are a person's first
/// models. (Not a failure: the tests share the machine with every other, so times vary.)
const SLOW: f64 = 2.0;
/// A combination with no result after this (seconds) hangs, and fails.
const HANG: f64 = 60.0;

/// The height of every shape (z from 0 to H).
const H: f64 = 30.0;

fn line(a: (f64, f64), b: (f64, f64)) -> Curve2 {
    Curve2::Line {
        a: Point2::new(a.0, a.1),
        b: Point2::new(b.0, b.1),
        source: None,
    }
}

fn polygon(pts: &[(f64, f64)]) -> Vec<Curve2> {
    (0..pts.len())
        .map(|i| line(pts[i], pts[(i + 1) % pts.len()]))
        .collect()
}

fn circle(r: f64) -> Vec<Curve2> {
    vec![Curve2::Circle {
        center: Point2::new(0.0, 0.0),
        radius: r,
        source: None,
    }]
}

fn profile(plane: Plane, curves: Vec<Curve2>) -> Profile {
    Profile::new(
        plane,
        vec![Region {
            outer: Loop { curves },
            holes: vec![],
            source: None,
        }],
    )
}

/// The plane parallel to Top at height `z`.
fn level(z: f64) -> Plane {
    Plane {
        origin: Point3::new(0.0, 0.0, z),
        ..Plane::top()
    }
}

/// The Front plane: sketch x is model X, sketch y is model Z.
fn front() -> Plane {
    Plane {
        origin: Point3::origin(),
        x_dir: Vector3::x_axis(),
        normal: Unit::new_normalize(-Vector3::y()),
    }
}

fn z_axis() -> Axis {
    Axis {
        origin: Point3::origin(),
        dir: Vector3::z_axis(),
    }
}

fn extrude(k: &mut NativeKernel, curves: Vec<Curve2>) -> Result<BodyId> {
    Ok(k.extrude(&profile(Plane::top(), curves), Extent::Blind(H))?
        .bodies[0])
}

fn loft(k: &mut NativeKernel, bottom: Vec<Curve2>, top: Vec<Curve2>) -> Result<BodyId> {
    let spec = LoftSpec {
        body: BodyKind::Solid,
        sections: vec![
            LoftSection::Profile(profile(level(0.0), bottom)),
            LoftSection::Profile(profile(level(H), top)),
        ],
        start: LoftEnd::default(),
        end: LoftEnd::default(),
        source: 0,
    };
    Ok(k.loft_with(&spec)?.bodies[0])
}

/// The outline in Front's (x, z) turned a whole way about Z.
fn revolve(k: &mut NativeKernel, outline: &[(f64, f64)]) -> Result<BodyId> {
    Ok(
        k.revolve(&profile(front(), polygon(outline)), z_axis(), TAU)?
            .bodies[0],
    )
}

/// The outline swept up Z by H along a sketched line.
fn sweep(k: &mut NativeKernel, curves: Vec<Curve2>) -> Result<BodyId> {
    let spec = SweepSpec {
        body: BodyKind::Solid,
        path: vec![PathCurve::Sketch {
            plane: front(),
            curve: line((0.0, 0.0), (0.0, H)),
        }],
        control: SweepControl::default(),
        faces: vec![],
        corners: SweepCorners::default(),
    };
    Ok(k.sweep_with(&profile(Plane::top(), curves), &spec)?.bodies[0])
}

/// The cylinder of radius `r0` extruded and its wall drafted to radius `r1` at the top.
fn drafted(k: &mut NativeKernel, r0: f64, r1: f64) -> Result<BodyId> {
    let b = extrude(k, circle(r0))?;
    let wall: Vec<FaceId> = k
        .faces(b)?
        .into_iter()
        .filter(|f| f.plane.is_none())
        .map(|f| f.id)
        .collect();
    let spec = DraftSpec {
        faces: wall,
        angle: ((r0 - r1) / H).atan(),
        pull: Vector3::z_axis(),
        neutral: Point3::origin(),
        neutral_normal: None,
        tangent_propagation: true,
    };
    Ok(k.draft(b, &spec)?.bodies[0])
}

/// A shape and the ways to build it.
type Way = (&'static str, fn(&mut NativeKernel) -> Result<BodyId>);

const BOX: (f64, f64) = (15.0, 10.0);
const R: f64 = 15.0;
const R_TOP: f64 = 11.0;
/// How far a tapered block's sides lean in over its height.
const INSET: f64 = 3.0;

fn rect() -> Vec<Curve2> {
    let (a, b) = BOX;
    polygon(&[(-a, -b), (a, -b), (a, b), (-a, b)])
}

fn shapes() -> Vec<(&'static str, Vec<Way>)> {
    vec![
        (
            "block",
            vec![
                ("extrude", |k| extrude(k, rect())),
                ("loft", |k| loft(k, rect(), rect())),
                ("sweep", |k| sweep(k, rect())),
            ],
        ),
        (
            "cylinder",
            vec![
                ("extrude", |k| extrude(k, circle(R))),
                ("revolve", |k| {
                    revolve(k, &[(0.0, 0.0), (R, 0.0), (R, H), (0.0, H)])
                }),
                ("loft", |k| loft(k, circle(R), circle(R))),
                ("sweep", |k| sweep(k, circle(R))),
            ],
        ),
        (
            "frustum",
            vec![
                ("draft", |k| drafted(k, R, R_TOP)),
                ("revolve", |k| {
                    revolve(k, &[(0.0, 0.0), (R, 0.0), (R_TOP, H), (0.0, H)])
                }),
                ("loft", |k| loft(k, circle(R), circle(R_TOP))),
            ],
        ),
        (
            "widening frustum",
            vec![
                ("draft", |k| drafted(k, R_TOP, R)),
                ("revolve", |k| {
                    revolve(k, &[(0.0, 0.0), (R_TOP, 0.0), (R, H), (0.0, H)])
                }),
                ("loft", |k| loft(k, circle(R_TOP), circle(R))),
            ],
        ),
        (
            "tapered block",
            vec![
                ("draft", |k| {
                    let b = extrude(k, rect())?;
                    let sides: Vec<FaceId> = k
                        .faces(b)?
                        .into_iter()
                        .filter(|f| f.plane.is_some_and(|p| p.normal.z.abs() < 0.5))
                        .map(|f| f.id)
                        .collect();
                    let spec = DraftSpec {
                        faces: sides,
                        angle: (INSET / H).atan(),
                        pull: Vector3::z_axis(),
                        neutral: Point3::origin(),
                        neutral_normal: None,
                        tangent_propagation: false,
                    };
                    Ok(k.draft(b, &spec)?.bodies[0])
                }),
                ("loft", |k| {
                    let (a, b) = (BOX.0 - INSET, BOX.1 - INSET);
                    loft(k, rect(), polygon(&[(-a, -b), (a, -b), (a, b), (-a, b)]))
                }),
            ],
        ),
        (
            "unevenly tapered block",
            vec![("loft", |k| {
                let (a, b) = (BOX.0 * 0.7, BOX.1 * 0.7);
                loft(k, rect(), polygon(&[(-a, -b), (a, -b), (a, b), (-a, b)]))
            })],
        ),
    ]
}

/// The edges on the plane z = `z` (both ends there, and the middle: a cap's rim, not a seam).
fn edges_at(k: &NativeKernel, b: BodyId, z: f64) -> Vec<EdgeId> {
    k.edges(b)
        .unwrap()
        .iter()
        .filter(|e| (e.start.z - z).abs() < 1e-6 && (e.end.z - z).abs() < 1e-6)
        .map(|e| e.id)
        .collect()
}

/// The straight edges up the sides (a block's corners; none on a round body).
fn upright_edges(k: &NativeKernel, b: BodyId) -> Vec<EdgeId> {
    let faces = k.faces(b).unwrap();
    let flat_sides = faces
        .iter()
        .filter(|f| f.plane.is_some_and(|p| p.normal.z.abs() < 0.99))
        .count();
    if flat_sides == 0 {
        return vec![];
    }
    k.edges(b)
        .unwrap()
        .iter()
        .filter(|e| e.start.z.abs() < 1e-6 && (e.end.z - H).abs() < 1e-6)
        .chain(
            k.edges(b)
                .unwrap()
                .iter()
                .filter(|e| e.end.z.abs() < 1e-6 && (e.start.z - H).abs() < 1e-6),
        )
        .map(|e| e.id)
        .collect()
}

const MODIFIERS: &[&str] = &[
    "none",
    "fillet top",
    "fillet top and bottom",
    "fillet uprights",
    "fillet all",
    "chamfer top",
    "chamfer top and bottom",
];

fn modify(k: &mut NativeKernel, b: BodyId, m: &str) -> Result<Option<BodyId>> {
    let top = edges_at(k, b, H);
    let both: Vec<EdgeId> = top.iter().chain(&edges_at(k, b, 0.0)).copied().collect();
    let up = upright_edges(k, b);
    let all: Vec<EdgeId> = both.iter().chain(&up).copied().collect();
    let fillet = FilletSpec::radius(2.0);
    let chamfer = ChamferSpec::EqualDistance(1.5);
    let r = match m {
        "none" => return Ok(Some(b)),
        "fillet top" => k.fillet_with(b, &top, &fillet)?,
        "fillet top and bottom" => k.fillet_with(b, &both, &fillet)?,
        "fillet uprights" if up.is_empty() => return Ok(None),
        "fillet uprights" => k.fillet_with(b, &up, &fillet)?,
        "fillet all" if up.is_empty() => return Ok(None),
        "fillet all" => k.fillet_with(b, &all, &fillet)?,
        "chamfer top" => k.chamfer(b, &top, chamfer)?,
        "chamfer top and bottom" => k.chamfer(b, &both, chamfer)?,
        _ => unreachable!(),
    };
    Ok(Some(r.bodies[0]))
}

const FINISHES: &[&str] = &[
    "none",
    "shell open top",
    "shell open bottom",
    "shell open top outward",
    "shell open top rounded",
    "shell hollow",
    "cut a hole",
    "cut a pocket",
    "join a block",
];

/// The flat face whose outward normal is `n`.
fn face_toward(k: &NativeKernel, b: BodyId, n: Vector3<f64>) -> Result<FaceId> {
    k.faces(b)?
        .into_iter()
        .find(|f| f.plane.is_some_and(|p| p.normal.dot(&n) > 1.0 - 1e-9))
        .map(|f| f.id)
        .ok_or(KernelError::Unsupported("no face that way"))
}

fn block(k: &mut NativeKernel, x: (f64, f64), y: (f64, f64), z: (f64, f64)) -> Result<BodyId> {
    let pl = level(z.0);
    let curves = polygon(&[(x.0, y.0), (x.1, y.0), (x.1, y.1), (x.0, y.1)]);
    Ok(k.extrude(&profile(pl, curves), Extent::Blind(z.1 - z.0))?
        .bodies[0])
}

fn finish(k: &mut NativeKernel, b: BodyId, f: &str) -> Result<BodyId> {
    let t = 1.5;
    let shell = |remove: Vec<FaceId>, outward: bool, sharp: bool, hollow: bool| ShellSpec {
        remove,
        thickness: t,
        outward,
        hollow,
        sharp,
        nothing_hollowed: NothingHollowed::default(),
    };
    let r = match f {
        "none" => return Ok(b),
        "shell open top" => {
            let top = face_toward(k, b, Vector3::z())?;
            k.shell_with(b, &shell(vec![top], false, true, false))?
        }
        "shell open bottom" => {
            let bottom = face_toward(k, b, -Vector3::z())?;
            k.shell_with(b, &shell(vec![bottom], false, true, false))?
        }
        "shell open top outward" => {
            let top = face_toward(k, b, Vector3::z())?;
            k.shell_with(b, &shell(vec![top], true, true, false))?
        }
        "shell open top rounded" => {
            let top = face_toward(k, b, Vector3::z())?;
            k.shell_with(b, &shell(vec![top], true, false, false))?
        }
        "shell hollow" => k.shell_with(b, &shell(vec![], false, true, true))?,
        "cut a hole" => {
            let pin = k
                .extrude(
                    &Profile::new(
                        level(-5.0),
                        vec![Region {
                            outer: Loop {
                                curves: vec![Curve2::Circle {
                                    center: Point2::new(4.0, 2.0),
                                    radius: 2.5,
                                    source: None,
                                }],
                            },
                            holes: vec![],
                            source: None,
                        }],
                    ),
                    Extent::Blind(H + 10.0),
                )?
                .bodies[0];
            k.boolean(BoolOp::Subtract, b, &[pin])?
        }
        "cut a pocket" => {
            let tool = block(k, (-4.0, 4.0), (-3.0, 3.0), (H - 6.0, H + 5.0))?;
            k.boolean(BoolOp::Subtract, b, &[tool])?
        }
        "join a block" => {
            let tool = block(k, (5.0, 25.0), (-3.0, 3.0), (H / 4.0, 3.0 * H / 4.0))?;
            k.boolean(BoolOp::Union, b, &[tool])?
        }
        _ => unreachable!(),
    };
    match r.bodies.as_slice() {
        [one] => Ok(*one),
        many => Err(KernelError::InvalidResult {
            op: "basics",
            why: format!("{} bodies", many.len()),
        }),
    }
}

/// What one combination came to: its volume, None when it doesn't apply (a modifier for
/// edges the shape hasn't), or what went wrong.
type Outcome = std::result::Result<Option<f64>, String>;

/// One combination, built in a kernel of its own.
fn run(build: fn(&mut NativeKernel) -> Result<BodyId>, m: &str, f: &str) -> Outcome {
    let mut k = NativeKernel::new();
    let made = (|| -> Result<Option<BodyId>> {
        let b = build(&mut k)?;
        let Some(b) = modify(&mut k, b, m)? else {
            return Ok(None);
        };
        finish(&mut k, b, f).map(Some)
    })();
    let b = match made {
        Ok(Some(b)) => b,
        Ok(None) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let found = k.get(b).unwrap().check_with(CheckLevel::Full);
    if !found.is_empty() {
        return Err(format!("not sound: {found:?}"));
    }
    let v = k.mass_properties(b).map_err(|e| e.to_string())?.volume;
    if !(v > 0.0) {
        return Err(format!("volume {v}"));
    }
    Ok(Some(v))
}

/// [`run`] on a thread of its own, given up on (and left running) after [`HANG`] seconds: a
/// combination that hangs is reported with the rest instead of stopping the test.
fn run_timed(
    build: fn(&mut NativeKernel) -> Result<BodyId>,
    m: &'static str,
    f: &'static str,
    what: &str,
) -> Outcome {
    let (tx, rx) = std::sync::mpsc::channel();
    let started = web_time::Instant::now();
    std::thread::spawn(move || {
        let out = std::panic::catch_unwind(|| run(build, m, f))
            .unwrap_or_else(|_| Err("panicked".into()));
        let _ = tx.send(out);
    });
    match rx.recv_timeout(std::time::Duration::from_secs_f64(HANG)) {
        Ok(out) => {
            let took = started.elapsed().as_secs_f64();
            if took > SLOW {
                eprintln!("slow: {what}: {took:.1} s");
            }
            out
        }
        Err(_) => Err(format!("hangs (no result in {HANG} s)")),
    }
}

/// What a combination is known to do today, to be fixed: it fails (and must keep failing: one
/// that passes is taken off the list), or hangs (not run).
#[derive(Clone, Copy, PartialEq)]
enum Known {
    Fails,
    Hangs,
}

/// The known gaps: shape, way ("*" for every way), modifier, finish.
const KNOWN: &[(&str, &str, &str, &str, Known)] = &[
    // A block with sloped sides, its top and bottom rims rounded, doesn't shell: inward the
    // moved faces "no longer meet at a corner", outward a slab's p-curves don't close.
    (
        "tapered block",
        "*",
        "fillet top and bottom",
        "shell open top",
        Known::Fails,
    ),
    (
        "tapered block",
        "*",
        "fillet top and bottom",
        "shell open bottom",
        Known::Fails,
    ),
    (
        "tapered block",
        "*",
        "fillet top and bottom",
        "shell open top outward",
        Known::Fails,
    ),
    (
        "tapered block",
        "*",
        "fillet top and bottom",
        "shell open top rounded",
        Known::Fails,
    ),
    (
        "tapered block",
        "*",
        "fillet top and bottom",
        "shell hollow",
        Known::Fails,
    ),
    (
        "unevenly tapered block",
        "*",
        "fillet top and bottom",
        "shell open top",
        Known::Fails,
    ),
    (
        "unevenly tapered block",
        "*",
        "fillet top and bottom",
        "shell open bottom",
        Known::Fails,
    ),
    (
        "unevenly tapered block",
        "*",
        "fillet top and bottom",
        "shell open top outward",
        Known::Fails,
    ),
    (
        "unevenly tapered block",
        "*",
        "fillet top and bottom",
        "shell open top rounded",
        Known::Fails,
    ),
    (
        "unevenly tapered block",
        "*",
        "fillet top and bottom",
        "shell hollow",
        Known::Fails,
    ),
    // Its top rim rounded and shelled outward, it hangs.
    (
        "unevenly tapered block",
        "*",
        "fillet top",
        "shell open top outward",
        Known::Hangs,
    ),
    (
        "unevenly tapered block",
        "*",
        "fillet top",
        "shell open top rounded",
        Known::Hangs,
    ),
    // Every edge rounded and shelled outward, the boolean leaves an open shell.
    (
        "unevenly tapered block",
        "*",
        "fillet all",
        "shell open top outward",
        Known::Fails,
    ),
    (
        "unevenly tapered block",
        "*",
        "fillet all",
        "shell open top rounded",
        Known::Fails,
    ),
    // Chamfered and shelled outward with rounded corners: a tube round a tighter edge.
    (
        "unevenly tapered block",
        "*",
        "chamfer top",
        "shell open top rounded",
        Known::Fails,
    ),
    (
        "unevenly tapered block",
        "*",
        "chamfer top and bottom",
        "shell open top rounded",
        Known::Fails,
    ),
];

fn known(shape: &str, way: &str, m: &str, f: &str) -> Option<Known> {
    KNOWN
        .iter()
        .find(|k| k.0 == shape && (k.1 == "*" || k.1 == way) && k.2 == m && k.3 == f)
        .map(|k| k.4)
}

/// Every way of building `shape`, every modifier and every finish: each builds, sound, and the
/// ways agree on the volume ([`KNOWN`] gaps aside). `CADRS_BASICS_TRACE` names each combination
/// as it starts.
fn check_shape(shape: &str) {
    let ways = shapes()
        .into_iter()
        .find(|s| s.0 == shape)
        .expect("a shape")
        .1;
    let trace = std::env::var_os("CADRS_BASICS_TRACE").is_some();
    let mut failures: Vec<String> = Vec::new();
    let mut ran = 0;
    for &m in MODIFIERS {
        for &f in FINISHES {
            let mut first: Option<(&str, f64)> = None;
            for &(way, build) in &ways {
                let what = format!("{shape} by {way}, {m}, then {f}");
                let gap = known(shape, way, m, f);
                if gap == Some(Known::Hangs) {
                    continue;
                }
                if trace {
                    eprintln!("{what} …");
                }
                ran += 1;
                let out = run_timed(build, m, f, &what);
                if gap == Some(Known::Fails) {
                    if out.is_ok() {
                        failures.push(format!(
                            "{what}: a known failure now passes (take it off KNOWN)"
                        ));
                    }
                    continue;
                }
                let v = match out {
                    Ok(Some(v)) => v,
                    Ok(None) => continue,
                    Err(e) => {
                        failures.push(format!("{what}: {e}"));
                        continue;
                    }
                };
                match first {
                    None => first = Some((way, v)),
                    Some((w0, v0)) => {
                        if (v - v0).abs() > 1e-6 * v0 {
                            failures.push(format!(
                                "{what}: volume {v}, by {w0} {v0} ({:+e})",
                                (v - v0) / v0
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {ran} combinations failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn a_block_every_way() {
    check_shape("block");
}

#[test]
fn a_cylinder_every_way() {
    check_shape("cylinder");
}

#[test]
fn a_frustum_every_way() {
    check_shape("frustum");
}

#[test]
fn a_widening_frustum_every_way() {
    check_shape("widening frustum");
}

#[test]
fn a_tapered_block_every_way() {
    check_shape("tapered block");
}

#[test]
fn an_unevenly_tapered_block_every_way() {
    check_shape("unevenly tapered block");
}
