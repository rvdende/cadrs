//! The sketch tools' examples: drawn, not built. A pane is the lines on screen at a point of the
//! tool's use (0 to 1): what is in the sketch, what the tool is drawing as the pointer moves,
//! the pointer itself. They are seen from above, in the sketch's own colours.
//!
//! - A drawing tool (Line, Rectangle, Circle, Arc, Polygon, Bézier, Point) is shown being used:
//!   the pointer goes from click to click and the curve follows it.
//! - An editing tool (Fillet, Trim, Offset, Mirror, Construction, Use, Dimension) is shown on a
//!   small sketch: before, and what the tool makes of it.
//! - A constraint is two curves moving into the relation it keeps.

use std::f64::consts::{PI, TAU};

use super::{Example, Ghost, Ink, Line, Pane};

type P = [f64; 2];

/// The buttons that have a drawn example: the sketch toolbar's, and each constraint (the
/// constraints' button names the one it holds, see [`super::key`]).
pub const TOOLS: &[&str] = &[
    "sketch-line",
    "sketch-rectangle",
    "sketch-circle",
    "sketch-arc",
    "sketch-polygon",
    "sketch-spline",
    "sketch-point",
    "sketch-construction",
    "sketch-fillet",
    "sketch-trim",
    "sketch-offset",
    "sketch-mirror",
    "sketch-dimension",
    "sketch-use",
    "sketch-constraint-coincident",
    "sketch-constraint-concentric",
    "sketch-constraint-parallel",
    "sketch-constraint-tangent",
    "sketch-constraint-horizontal",
    "sketch-constraint-vertical",
    "sketch-constraint-perpendicular",
    "sketch-constraint-equal",
    "sketch-constraint-midpoint",
    "sketch-constraint-symmetric",
];

pub fn example(tool: &str) -> Option<Example> {
    let panes = match tool {
        "sketch-line" => vec![pane(&[], line)],
        "sketch-rectangle" => vec![
            pane(&["sketch-tool-corner-rectangle"], |x| rectangle(x, false)),
            pane(&["sketch-tool-center-rectangle"], |x| rectangle(x, true)),
        ],
        "sketch-circle" => vec![
            pane(&["sketch-tool-center-circle"], center_circle),
            pane(&["sketch-tool-3-point-circle"], three_point_circle),
        ],
        "sketch-arc" => vec![
            pane(&["sketch-tool-3-point-arc"], three_point_arc),
            pane(&["sketch-tool-tangent-arc"], tangent_arc),
            pane(&["sketch-tool-center-arc"], center_arc),
        ],
        "sketch-polygon" => vec![
            pane(&["sketch-tool-inscribed-polygon"], |x| polygon(x, true)),
            pane(&["sketch-tool-circumscribed-polygon"], |x| {
                polygon(x, false)
            }),
        ],
        "sketch-spline" => vec![pane(&[], bezier)],
        "sketch-point" => vec![pane(&[], point)],
        "sketch-construction" => vec![pane(&[], construction)],
        "sketch-fillet" => vec![pane(&[], fillet)],
        "sketch-trim" => vec![pane(&[], trim)],
        "sketch-offset" => vec![pane(&[], offset)],
        "sketch-mirror" => vec![pane(&[], mirror)],
        "sketch-dimension" => vec![pane(&[], dimension)],
        "sketch-use" => vec![pane(&[], use_edges)],
        "sketch-constraint-coincident" => vec![pane(&[], coincident)],
        "sketch-constraint-concentric" => vec![pane(&[], concentric)],
        "sketch-constraint-parallel" => vec![pane(&[], |x| turned(x, 0.0, false))],
        "sketch-constraint-perpendicular" => vec![pane(&[], |x| turned(x, PI / 2.0, false))],
        "sketch-constraint-horizontal" => vec![pane(&[], |x| turned(x, 0.0, true))],
        "sketch-constraint-vertical" => vec![pane(&[], |x| turned(x, PI / 2.0, true))],
        "sketch-constraint-tangent" => vec![pane(&[], tangent)],
        "sketch-constraint-equal" => vec![pane(&[], equal)],
        "sketch-constraint-midpoint" => vec![pane(&[], midpoint)],
        "sketch-constraint-symmetric" => vec![pane(&[], symmetric)],
        _ => return None,
    };
    Some(Example {
        panes,
        focus: [0.0; 3],
        span: 62.0,
        flat: true,
    })
}

fn pane(caption: &'static [&'static str], draw: fn(f64) -> Vec<Line>) -> Pane {
    Pane {
        caption,
        base: Vec::new(),
        steps: 1,
        at: Box::new(|_, _| Some(Vec::new())),
        lines: Box::new(draw),
        ghost: Ghost::None,
        motion: None,
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing

fn stroke(points: &[P], ink: Ink) -> Line {
    Line {
        points: points.iter().map(|p| [p[0], p[1], 0.0]).collect(),
        ink,
    }
}

fn seg(a: P, b: P, ink: Ink) -> Line {
    stroke(&[a, b], ink)
}

fn closed(points: &[P], ink: Ink) -> Line {
    let mut all = points.to_vec();
    all.extend(points.first().copied());
    stroke(&all, ink)
}

/// The points of an arc about `c` from angle `a0` to `a1` (radians, either way round).
fn arc_points(c: P, r: f64, a0: f64, a1: f64) -> Vec<P> {
    let n = (((a1 - a0).abs() / TAU * 64.0).ceil() as usize).max(2);
    (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f64 / n as f64;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

fn arc(c: P, r: f64, a0: f64, a1: f64, ink: Ink) -> Line {
    stroke(&arc_points(c, r, a0, a1), ink)
}

fn ring(c: P, r: f64, ink: Ink) -> Line {
    arc(c, r, 0.0, TAU, ink)
}

/// A sketch point: a small square.
fn dot(at: P) -> Line {
    const S: f64 = 0.9;
    closed(
        &[
            [at[0] - S, at[1] - S],
            [at[0] + S, at[1] - S],
            [at[0] + S, at[1] + S],
            [at[0] - S, at[1] + S],
        ],
        Ink::Sketch,
    )
}

/// The pointer: an arrow with its tip at `at`.
fn pointer(at: P) -> Line {
    let shape: [P; 7] = [
        [0.0, 0.0],
        [0.0, -6.4],
        [1.5, -4.9],
        [2.6, -7.2],
        [3.6, -6.7],
        [2.5, -4.5],
        [4.6, -4.4],
    ];
    let moved: Vec<P> = shape.iter().map(|p| [at[0] + p[0], at[1] + p[1]]).collect();
    closed(&moved, Ink::Pointer)
}

fn lerp(a: P, b: P, x: f64) -> P {
    [a[0] + (b[0] - a[0]) * x, a[1] + (b[1] - a[1]) * x]
}

fn mix(a: f64, b: f64, x: f64) -> f64 {
    a + (b - a) * x
}

/// How far `x` is through the part of the motion from `from` to `to` (0 to 1).
fn phase(x: f64, from: f64, to: f64) -> f64 {
    ((x - from) / (to - from)).clamp(0.0, 1.0)
}

/// The start of the polyline `points` up to the fraction `f` of its length, and where it ends.
fn partial(points: &[P], f: f64) -> (Vec<P>, P) {
    let lengths: Vec<f64> = points
        .windows(2)
        .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt())
        .collect();
    let mut left = lengths.iter().sum::<f64>() * f.clamp(0.0, 1.0);
    let mut out = vec![points[0]];
    for (w, len) in points.windows(2).zip(&lengths) {
        if left >= *len {
            out.push(w[1]);
            left -= len;
        } else {
            let head = lerp(w[0], w[1], if *len > 0.0 { left / len } else { 0.0 });
            out.push(head);
            return (out, head);
        }
    }
    let head = *out.last().unwrap_or(&points[0]);
    (out, head)
}

// ---------------------------------------------------------------------------------------------
// Drawing tools

/// Line: click, click, click: each click ends a line and starts the next.
fn line(x: f64) -> Vec<Line> {
    let clicks: [P; 4] = [[-19.0, -7.0], [-6.0, 9.0], [7.0, -6.0], [19.0, 7.0]];
    let (drawn, head) = partial(&clicks, x);
    let mut out = vec![stroke(&drawn, Ink::Sketch)];
    // The points clicked so far.
    out.extend(drawn[..drawn.len() - 1].iter().map(|p| dot(*p)));
    if x >= 1.0 {
        out.push(dot(head));
    }
    out.push(pointer(head));
    out
}

/// Rectangle: a click for a corner (or the centre), another for the opposite corner.
fn rectangle(x: f64, from_center: bool) -> Vec<Line> {
    let (first, last): (P, P) = if from_center {
        ([0.0, 0.0], [17.0, 10.0])
    } else {
        ([-17.0, 10.0], [17.0, -10.0])
    };
    let at = lerp(first, last, x.max(0.03));
    let other = if from_center {
        [2.0 * first[0] - at[0], 2.0 * first[1] - at[1]]
    } else {
        first
    };
    let mut out = vec![closed(
        &[other, [at[0], other[1]], at, [other[0], at[1]]],
        Ink::Sketch,
    )];
    out.push(dot(first));
    out.push(pointer(at));
    out
}

/// Center point circle: a click for the centre, another for a point on the circle.
fn center_circle(x: f64) -> Vec<Line> {
    let r = mix(1.0, 13.0, x);
    let at = [r * 0.8, r * 0.6];
    vec![
        ring([0.0, 0.0], r, Ink::Sketch),
        dot([0.0, 0.0]),
        pointer(at),
    ]
}

/// The circle through three points: its centre and radius.
fn circle_through(a: P, b: P, c: P) -> (P, f64) {
    let d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
    let sq = |p: P| p[0] * p[0] + p[1] * p[1];
    let cx = (sq(a) * (b[1] - c[1]) + sq(b) * (c[1] - a[1]) + sq(c) * (a[1] - b[1])) / d;
    let cy = (sq(a) * (c[0] - b[0]) + sq(b) * (a[0] - c[0]) + sq(c) * (b[0] - a[0])) / d;
    let r = ((a[0] - cx).powi(2) + (a[1] - cy).powi(2)).sqrt();
    ([cx, cy], r)
}

/// 3 point circle: two clicks, then the circle through them and the pointer.
fn three_point_circle(x: f64) -> Vec<Line> {
    let (a, b): (P, P) = ([-11.0, -6.0], [9.0, -9.0]);
    let third = lerp([10.0, -6.0], [3.0, 12.0], phase(x, 0.3, 1.0));
    let mut out = vec![dot(a)];
    if x < 0.3 {
        let at = lerp(a, b, phase(x, 0.0, 0.3));
        out.push(seg(a, at, Ink::Construction));
        out.push(pointer(at));
    } else {
        let (c, r) = circle_through(a, b, third);
        out.push(dot(b));
        out.push(ring(c, r, Ink::Sketch));
        out.push(pointer(third));
    }
    out
}

/// 3 point arc: its two ends, then a point it passes through.
fn three_point_arc(x: f64) -> Vec<Line> {
    let (a, b): (P, P) = ([-15.0, -6.0], [15.0, -6.0]);
    if x < 0.35 {
        let at = lerp(a, b, phase(x, 0.0, 0.35));
        return vec![dot(a), seg(a, at, Ink::Construction), pointer(at)];
    }
    let mid: P = [0.0, mix(-4.0, 11.0, phase(x, 0.35, 1.0))];
    let (c, r) = circle_through(a, mid, b);
    let angle = |p: P| (p[1] - c[1]).atan2(p[0] - c[0]);
    // From `b` round through `mid` to `a`, counter-clockwise.
    let (a0, mut a1) = (angle(b), angle(a));
    if a1 < a0 {
        a1 += TAU;
    }
    vec![arc(c, r, a0, a1, Ink::Sketch), dot(a), dot(b), pointer(mid)]
}

/// Tangent arc: from the end of a line, leaving it along its direction.
fn tangent_arc(x: f64) -> Vec<Line> {
    let (a, b): (P, P) = ([-18.0, -8.0], [-2.0, -8.0]);
    // An arc about a centre straight above the line's end.
    let r = 10.0;
    let c: P = [b[0], b[1] + r];
    let sweep = mix(0.15, 2.4, x);
    let points = arc_points(c, r, -PI / 2.0, -PI / 2.0 + sweep);
    let head = *points.last().unwrap_or(&b);
    vec![
        seg(a, b, Ink::Sketch),
        dot(a),
        dot(b),
        stroke(&points, Ink::Sketch),
        pointer(head),
    ]
}

/// Center point arc: the centre, where it starts, then how far it goes round.
fn center_arc(x: f64) -> Vec<Line> {
    let c: P = [0.0, -4.0];
    let r = 13.0;
    let start: P = [c[0] + r, c[1]];
    if x < 0.3 {
        let at = lerp(c, start, phase(x, 0.0, 0.3));
        return vec![dot(c), seg(c, at, Ink::Construction), pointer(at)];
    }
    let sweep = mix(0.1, 2.6, phase(x, 0.3, 1.0));
    let points = arc_points(c, r, 0.0, sweep);
    let head = *points.last().unwrap_or(&start);
    vec![
        dot(c),
        dot(start),
        seg(c, head, Ink::Construction),
        stroke(&points, Ink::Sketch),
        pointer(head),
    ]
}

/// Polygon: a click for the centre, another for a corner (inscribed: the construction circle
/// goes through the corners) or a side's middle (circumscribed: it touches the sides).
fn polygon(x: f64, inscribed: bool) -> Vec<Line> {
    const SIDES: usize = 6;
    let circle = mix(1.5, 12.0, x);
    let corner = if inscribed {
        circle
    } else {
        circle / (PI / SIDES as f64).cos()
    };
    let start = if inscribed { 0.0 } else { PI / SIDES as f64 };
    let corners: Vec<P> = (0..SIDES)
        .map(|i| {
            let a = start + TAU * i as f64 / SIDES as f64;
            [corner * a.cos(), corner * a.sin()]
        })
        .collect();
    vec![
        ring([0.0, 0.0], circle, Ink::Construction),
        closed(&corners, Ink::Sketch),
        dot([0.0, 0.0]),
        pointer([circle, 0.0]),
    ]
}

/// A cubic Bézier curve's points.
fn cubic(p: [P; 4]) -> Vec<P> {
    (0..=40)
        .map(|i| {
            let t = i as f64 / 40.0;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            [
                w[0] * p[0][0] + w[1] * p[1][0] + w[2] * p[2][0] + w[3] * p[3][0],
                w[0] * p[0][1] + w[1] * p[1][1] + w[2] * p[2][1] + w[3] * p[3][1],
            ]
        })
        .collect()
}

/// Bézier curve: clicks place its control points; the curve leans toward each as it comes.
fn bezier(x: f64) -> Vec<Line> {
    let control: [P; 4] = [[-18.0, -8.0], [-9.0, 11.0], [8.0, -12.0], [18.0, 8.0]];
    let (placed, head) = partial(&control, x);
    // The control points so far, the last one under the pointer.
    let mut p = [head; 4];
    for (k, q) in placed.iter().enumerate().take(4) {
        p[k] = *q;
    }
    let mut out = vec![
        stroke(&placed, Ink::Construction),
        stroke(&cubic(p), Ink::Sketch),
    ];
    out.extend(placed[..placed.len() - 1].iter().map(|q| dot(*q)));
    out.push(pointer(head));
    out
}

/// Point: a click places one.
fn point(x: f64) -> Vec<Line> {
    let places: [P; 3] = [[-12.0, -5.0], [2.0, 7.0], [13.0, -3.0]];
    let mut path = vec![[-20.0, 6.0]];
    path.extend(places);
    let (gone, head) = partial(&path, x);
    let mut out: Vec<Line> = gone[1..gone.len() - 1].iter().map(|p| dot(*p)).collect();
    if x >= 1.0 {
        out.push(dot(head));
    }
    out.push(pointer(head));
    out
}

// ---------------------------------------------------------------------------------------------
// Editing tools

/// Construction: the picked curves become construction geometry (and back).
fn construction(x: f64) -> Vec<Line> {
    let ink = if x < 0.5 {
        Ink::Accent
    } else {
        Ink::Construction
    };
    let at = lerp([16.0, -12.0], [4.0, 3.0], phase(x, 0.0, 0.4));
    vec![
        closed(
            &[[-16.0, -9.0], [16.0, -9.0], [16.0, 9.0], [-16.0, 9.0]],
            Ink::Sketch,
        ),
        seg([-16.0, -9.0], [16.0, 9.0], ink),
        pointer(at),
    ]
}

/// Sketch fillet: a corner rounded, with a growing radius.
fn fillet(x: f64) -> Vec<Line> {
    let corner: P = [12.0, 10.0];
    let (a, b): (P, P) = ([-16.0, 10.0], [12.0, -11.0]);
    let r = mix(0.5, 11.0, x);
    // A right angle: the arc starts `r` from the corner along each line.
    let c: P = [corner[0] - r, corner[1] - r];
    vec![
        seg(a, [corner[0] - r, corner[1]], Ink::Sketch),
        seg([corner[0], corner[1] - r], b, Ink::Sketch),
        arc(c, r, 0.0, PI / 2.0, Ink::Sketch),
        dot(a),
        dot(b),
        pointer([corner[0] - r * 0.3, corner[1] - r * 0.3]),
    ]
}

/// Trim: the piece of a curve under the pointer, up to where other curves cross it, is taken
/// away.
fn trim(x: f64) -> Vec<Line> {
    let at = lerp([14.0, -13.0], [0.0, 1.0], phase(x, 0.0, 0.45));
    let mut out = vec![
        seg([-9.0, -12.0], [-9.0, 12.0], Ink::Sketch),
        seg([9.0, -12.0], [9.0, 12.0], Ink::Sketch),
        seg([-19.0, 0.0], [-9.0, 0.0], Ink::Sketch),
        seg([9.0, 0.0], [19.0, 0.0], Ink::Sketch),
    ];
    // The piece between the two uprights: picked, then gone.
    if x < 0.62 {
        let ink = if x > 0.4 { Ink::Accent } else { Ink::Sketch };
        out.push(seg([-9.0, 0.0], [9.0, 0.0], ink));
    }
    out.push(pointer(at));
    out
}

/// Offset: a copy of the picked curves a distance away, which grows.
fn offset(x: f64) -> Vec<Line> {
    let d = mix(0.5, 6.0, x);
    // A slot: two lines and two half circles; its offset is the same with a bigger radius.
    let slot = |r: f64, ink: Ink| {
        let mut points = arc_points([8.0, 0.0], r, -PI / 2.0, PI / 2.0);
        points.extend(arc_points([-8.0, 0.0], r, PI / 2.0, 3.0 * PI / 2.0));
        closed(&points, ink)
    };
    vec![
        slot(6.0, Ink::Sketch),
        slot(6.0 + d, Ink::Accent),
        pointer([8.0 + (6.0 + d) * 0.7, (6.0 + d) * 0.7]),
    ]
}

/// Mirror: the picked curves copied to the other side of a mirror line.
fn mirror(x: f64) -> Vec<Line> {
    let shape: [P; 5] = [
        [-18.0, -9.0],
        [-5.0, -9.0],
        [-5.0, 0.0],
        [-11.0, 9.0],
        [-18.0, 9.0],
    ];
    let mut loop_points = shape.to_vec();
    loop_points.push(shape[0]);
    let mirrored: Vec<P> = loop_points.iter().map(|p| [-p[0], p[1]]).collect();
    let (copy, _) = partial(&mirrored, phase(x, 0.25, 1.0));
    vec![
        closed(&shape, Ink::Sketch),
        seg([0.0, -14.0], [0.0, 14.0], Ink::Construction),
        stroke(&copy, Ink::Accent),
        pointer(lerp([8.0, -14.0], [0.5, 3.0], phase(x, 0.0, 0.25))),
    ]
}

/// A dimension between the uprights at `x0` and `x1`, drawn `y` up: its extension lines, its
/// line and its arrowheads.
fn dimension_lines(x0: f64, x1: f64, from: f64, y: f64) -> Vec<Line> {
    let head = |x: f64, s: f64| {
        stroke(
            &[[x + 2.4 * s, y + 1.0], [x, y], [x + 2.4 * s, y - 1.0]],
            Ink::Pointer,
        )
    };
    vec![
        seg([x0, from + 1.0], [x0, y + 1.5], Ink::Construction),
        seg([x1, from + 1.0], [x1, y + 1.5], Ink::Construction),
        seg([x0, y], [x1, y], Ink::Pointer),
        head(x0, 1.0),
        head(x1, -1.0),
    ]
}

/// Dimension: a dimension placed on a rectangle's side, then its value changed: the sketch
/// follows.
fn dimension(x: f64) -> Vec<Line> {
    // Placed while the first half runs; then the width goes from 22 to 34.
    let w = mix(22.0, 34.0, phase(x, 0.55, 1.0));
    let (x0, x1) = (-17.0, -17.0 + w);
    let mut out = vec![closed(
        &[[x0, -11.0], [x1, -11.0], [x1, 3.0], [x0, 3.0]],
        Ink::Sketch,
    )];
    let y = mix(3.0, 10.0, phase(x, 0.1, 0.45));
    if x > 0.1 {
        out.extend(dimension_lines(x0, x1, 3.0, y));
    }
    out.push(pointer([mix(x0, x1, 0.5), y]));
    out
}

/// Use: a part's edges (dark, behind) copied into the sketch as curves.
fn use_edges(x: f64) -> Vec<Line> {
    let edges: Vec<P> = vec![
        [-17.0, -10.0],
        [17.0, -10.0],
        [17.0, 2.0],
        [5.0, 10.0],
        [-17.0, 10.0],
        [-17.0, -10.0],
    ];
    let (used, head) = partial(&edges, x);
    vec![
        stroke(&edges, Ink::Pointer),
        ring([-7.0, 0.0], 4.0, Ink::Pointer),
        stroke(&used, Ink::Accent),
        pointer(head),
    ]
}

// ---------------------------------------------------------------------------------------------
// Constraints: two curves moving into the relation

/// Coincident: two points become one.
fn coincident(x: f64) -> Vec<Line> {
    let meet: P = [0.0, 2.0];
    let (a, b) = (lerp([-5.0, -4.0], meet, x), lerp([6.0, 8.0], meet, x));
    vec![
        seg([-18.0, -8.0], a, Ink::Sketch),
        seg(b, [18.0, -6.0], Ink::Sketch),
        dot(a),
        dot(b),
    ]
}

/// Concentric: two circles get one centre.
fn concentric(x: f64) -> Vec<Line> {
    let c = lerp([9.0, 5.0], [-3.0, 0.0], x);
    vec![
        ring([-3.0, 0.0], 12.0, Ink::Sketch),
        dot([-3.0, 0.0]),
        ring(c, 5.0, Ink::Sketch),
        dot(c),
    ]
}

/// Parallel, Perpendicular (`alone` false: to the line below), Horizontal, Vertical (`alone`):
/// a line turns to the angle `to`.
fn turned(x: f64, to: f64, alone: bool) -> Vec<Line> {
    let angle = mix(to + 0.55, to, x);
    let (c, half): (P, f64) = (if alone { [0.0, 0.0] } else { [0.0, 4.0] }, 13.0);
    let d = [half * angle.cos(), half * angle.sin()];
    let (a, b): (P, P) = ([c[0] - d[0], c[1] - d[1]], [c[0] + d[0], c[1] + d[1]]);
    let mut out = vec![seg(a, b, Ink::Sketch), dot(a), dot(b)];
    if !alone {
        out.push(seg([-17.0, -10.0], [17.0, -10.0], Ink::Sketch));
    }
    out
}

/// Tangent: a line comes to touch a circle.
fn tangent(x: f64) -> Vec<Line> {
    let r = 8.0;
    let y = mix(r + 6.0, r, x);
    vec![
        ring([0.0, 0.0], r, Ink::Sketch),
        seg([-18.0, y], [18.0, y], Ink::Sketch),
    ]
}

/// Equal: two lines get the same length.
fn equal(x: f64) -> Vec<Line> {
    let len = mix(12.0, 28.0, x);
    vec![
        seg([-14.0, 6.0], [14.0, 6.0], Ink::Sketch),
        seg([-14.0, -6.0], [-14.0 + len, -6.0], Ink::Sketch),
        dot([-14.0, 6.0]),
        dot([14.0, 6.0]),
        dot([-14.0, -6.0]),
        dot([-14.0 + len, -6.0]),
    ]
}

/// Midpoint: a point goes to the middle of a line.
fn midpoint(x: f64) -> Vec<Line> {
    let at = lerp([11.0, 9.0], [0.0, -4.0], x);
    vec![
        seg([-16.0, -4.0], [16.0, -4.0], Ink::Sketch),
        seg(at, [14.0, 12.0], Ink::Sketch),
        dot(at),
    ]
}

/// Symmetric: two points become mirror images about a line.
fn symmetric(x: f64) -> Vec<Line> {
    let left: P = [-10.0, 3.0];
    let right = lerp([14.0, -7.0], [10.0, 3.0], x);
    vec![
        seg([0.0, -14.0], [0.0, 14.0], Ink::Construction),
        seg([-3.0, -11.0], left, Ink::Sketch),
        seg([3.0, -11.0], right, Ink::Sketch),
        dot(left),
        dot(right),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every drawn example has lines at every point of its motion, inside its pane, and they
    /// change.
    #[test]
    fn every_drawn_example_draws() {
        for tool in TOOLS {
            let e = example(tool).unwrap_or_else(|| panic!("{tool} has no example"));
            assert!(e.flat && (1..=3).contains(&e.panes.len()), "{tool}");
            for pane in &e.panes {
                let (first, last) = ((pane.lines)(0.0), (pane.lines)(1.0));
                assert_ne!(first, last, "{tool}: nothing changes");
                for x in [0.0, 0.2, 0.5, 0.8, 1.0] {
                    let lines = (pane.lines)(x);
                    assert!(!lines.is_empty(), "{tool} at {x}");
                    for p in lines.iter().flat_map(|l| &l.points) {
                        assert!(
                            p.iter().all(|c| c.is_finite())
                                && p[0].abs() < 26.0
                                && p[1].abs() < 22.0,
                            "{tool} at {x}: {p:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_circle_goes_through_its_three_points() {
        let (c, r) = circle_through([1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]);
        assert!(c[0].abs() < 1e-12 && c[1].abs() < 1e-12 && (r - 1.0).abs() < 1e-12);
        let (half, head) = partial(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], 0.75);
        assert_eq!(half.len(), 3);
        assert_eq!(head, [10.0, 5.0]);
    }
}
