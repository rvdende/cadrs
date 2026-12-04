//! The mono style's drawings of the solid icons ([`Def::mono`]): what each tool does as a plain
//! line drawing, for people who find the shaded icons too busy to tell apart.
//!
//! House style: drawn as the line icons are, in ink alone at their stroke width on the 24-unit
//! grid, inside 2.5..21.5. One idea an icon, in as few strokes as say it: a flat or simple
//! isometric outline of what the tool makes, with an arrow where it moves something and dashes
//! (`DASHED`) for what was there before or is only a reference. Nothing smaller than 2 units.
//! A filled shape is `fill = INK`.
//!
//! A solid icon without a drawing here is shown in the mono style by its shaded drawing's
//! outlines, which is busier: give every icon of a toolbar one.

use crate::common::*;

/// A reference or what was there before.
const DASHED: &str = r#"stroke-dasharray="1.2 3.2""#;
/// A lighter line, for a second idea beside the main shape.
const LIGHT: &str = r#"stroke-width="1.3""#;
const FILLED: &str = r#"stroke="none""#;

/// An open arrowhead at `tip`, pointing along `dir` (any length), its barbs `size` long.
fn head(tip: P, dir: P, size: f64) -> String {
    let l = (dir.0 * dir.0 + dir.1 * dir.1).sqrt();
    let (ux, uy) = (dir.0 / l, dir.1 / l);
    let barb = |s: f64| {
        (
            tip.0 - (ux * 0.72 - s * uy * 0.7) * size,
            tip.1 - (uy * 0.72 + s * ux * 0.7) * size,
        )
    };
    polyline(&[barb(1.0), tip, barb(-1.0)], "")
}

/// A straight arrow from `a` to its head at `b`.
fn arrow_to(a: P, b: P) -> Vec<String> {
    els![seg(a, b, ""), head(b, (b.0 - a.0, b.1 - a.1), 3.6)]
}

/// A horizontal rhombus: a flat face seen from above and to the side.
fn rhombus(cx: f64, cy: f64, rx: f64, ry: f64) -> [P; 4] {
    [(cx - rx, cy), (cx, cy - ry), (cx + rx, cy), (cx, cy + ry)]
}

/// A cube's outline: its silhouette and the three edges that meet at its near corner.
fn cube(cx: f64, cy: f64, r: f64) -> Vec<String> {
    let (w, h) = (r * 0.87, r * 0.5);
    els![
        poly(
            &[
                (cx, cy - r),
                (cx + w, cy - h),
                (cx + w, cy + h),
                (cx, cy + r),
                (cx - w, cy + h),
                (cx - w, cy - h),
            ],
            "",
            ""
        ),
        polyline(&[(cx - w, cy - h), (cx, cy), (cx + w, cy - h)], ""),
        line(cx, cy, cx, cy + r, ""),
    ]
}

/// A gear's outline: `teeth` teeth between the radii `ri` and `ro`, turned by `turn` degrees.
fn gear_outline(cx: f64, cy: f64, teeth: usize, ro: f64, ri: f64, turn: f64) -> String {
    let pitch = 360.0 / teeth as f64;
    let mut ps = Vec::new();
    for i in 0..teeth {
        let a = turn + i as f64 * pitch;
        for (da, r) in [(-0.31, ri), (-0.18, ro), (0.18, ro), (0.31, ri)] {
            let t = (a + da * pitch).to_radians();
            ps.push((cx + r * t.cos(), cy + r * t.sin()));
        }
    }
    poly(&ps, "", "")
}

/// An arc of a circle from `from` to `to` degrees (clockwise on screen from the right, as SVG
/// turns), with an arrowhead at `to`.
fn turn_arrow(cx: f64, cy: f64, r: f64, from: f64, to: f64, size: f64) -> Vec<String> {
    let at = |d: f64| {
        let t = d.to_radians();
        (cx + r * t.cos(), cy + r * t.sin())
    };
    let n = 24;
    let ps: Vec<P> = (0..=n)
        .map(|i| at(from + (to - from) * i as f64 / n as f64))
        .collect();
    let t = to.to_radians();
    let s = if to > from { 1.0 } else { -1.0 };
    els![
        polyline(&ps, ""),
        head(at(to), (-t.sin() * s, t.cos() * s), size)
    ]
}

/// A line with an arrowhead at each end.
fn both_ways(a: P, b: P) -> Vec<String> {
    els![
        seg(a, b, ""),
        head(a, (a.0 - b.0, a.1 - b.1), 2.8),
        head(b, (b.0 - a.0, b.1 - a.1), 2.8),
    ]
}

// ---------------------------------------------------------------------------------------------
// Part Studio

pub fn extrude() -> Vec<String> {
    // A flat profile, and the way it is pulled.
    els![
        poly(&rhombus(12.0, 17.0, 9.0, 4.0), "", ""),
        arrow_to((12.0, 17.0), (12.0, 3.2)),
    ]
}

pub fn revolve() -> Vec<String> {
    // A half profile beside its axis, and the half the turn adds.
    els![
        path("M12 5.5 A6.5 6.5 0 0 1 12 18.5", "", ""),
        path("M12 5.5 A6.5 6.5 0 0 0 12 18.5", "", DASHED),
        line(12.0, 2.5, 12.0, 21.5, ""),
    ]
}

pub fn sweep() -> Vec<String> {
    // A profile, and the path it runs along.
    els![
        circle(6.0, 17.5, 3.5, "", ""),
        path("M9.3 16.3 C16 15 12.5 7.5 19.5 5", "", ""),
        head((19.5, 5.0), (2.6, -1.0), 3.4),
    ]
}

pub fn loft() -> Vec<String> {
    // Two profiles of different sizes, and the sides between them.
    els![
        ellipse(12.0, 17.5, 8.5, 3.2, "", ""),
        ellipse(12.0, 5.5, 4.0, 1.9, "", ""),
        line(3.6, 17.0, 8.1, 5.9, ""),
        line(20.4, 17.0, 15.9, 5.9, ""),
    ]
}

pub fn thicken() -> Vec<String> {
    // A curved sheet given a thickness.
    els![
        path("M3 14.5 Q12 6 21 14.5 V19.5 Q12 11 3 19.5 Z", "", ""),
        line(12.0, 7.4, 12.0, 2.8, ""),
        head((12.0, 2.8), (0.0, -1.0), 3.0),
    ]
}

pub fn enclose() -> Vec<String> {
    // Faces that close into a solid: the cube, its inner edges still open.
    let (cx, cy, r) = (12.0, 12.0, 9.0);
    let (w, h) = (r * 0.87, r * 0.5);
    els![
        poly(
            &[
                (cx, cy - r),
                (cx + w, cy - h),
                (cx + w, cy + h),
                (cx, cy + r),
                (cx - w, cy + h),
                (cx - w, cy - h),
            ],
            "",
            ""
        ),
        polyline(&[(cx - w, cy - h), (cx, cy), (cx + w, cy - h)], DASHED),
        line(cx, cy, cx, cy + r, DASHED),
    ]
}

pub fn fillet() -> Vec<String> {
    // A corner rounded, the sharp one it was dashed.
    els![
        path("M5 21 V16 A11 11 0 0 1 16 5 H21", "", ""),
        polyline(&[(5.0, 11.5), (5.0, 5.0), (11.5, 5.0)], DASHED),
    ]
}

pub fn chamfer() -> Vec<String> {
    // A corner cut off, the sharp one it was dashed.
    els![
        polyline(&[(5.0, 21.0), (5.0, 16.0), (16.0, 5.0), (21.0, 5.0)], ""),
        polyline(&[(5.0, 11.5), (5.0, 5.0), (11.5, 5.0)], DASHED),
    ]
}

pub fn draft() -> Vec<String> {
    // A wall leaning from the upright it was.
    els![
        poly(
            &[(8.5, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0)],
            "",
            ""
        ),
        line(4.0, 16.5, 4.0, 4.0, DASHED),
    ]
}

pub fn rib() -> Vec<String> {
    // A wall and a floor, and the web between them.
    els![
        polyline(&[(4.0, 3.5), (4.0, 20.0), (20.5, 20.0)], ""),
        line(4.0, 7.0, 17.0, 20.0, ""),
        line(4.0, 13.5, 10.5, 20.0, LIGHT),
    ]
}

pub fn shell() -> Vec<String> {
    // A block hollowed from its top: its walls in section.
    els![path("M3.5 5 V20 H20.5 V5 H16 V15.5 H8 V5 Z", "", "")]
}

pub fn sketch_3d() -> Vec<String> {
    // A path through space over the axes it is drawn in (dashed).
    els![
        polyline(&[(12.0, 14.0), (12.0, 3.5)], DASHED),
        polyline(&[(12.0, 14.0), (3.0, 19.0)], DASHED),
        polyline(&[(12.0, 14.0), (21.0, 19.0)], DASHED),
        polyline(&[(5.0, 15.5), (9.0, 7.5), (15.5, 11.5), (19.0, 5.0)], ""),
    ]
}

pub fn dome() -> Vec<String> {
    // A cylinder whose top rises in a dome.
    els![
        path("M4 13 V18.5 A8 2.5 0 0 0 20 18.5 V13", "", ""),
        ellipse(12.0, 13.0, 8.0, 2.5, "", LIGHT),
        path("M4 13 A8 8.5 0 0 1 20 13", "", ""),
    ]
}

pub fn wrap() -> Vec<String> {
    // A cylinder with a patch on its front, its edges following the curved side.
    els![
        ellipse(12.0, 5.0, 7.0, 2.2, "", ""),
        path("M5 5 V18.5 A7 2.2 0 0 0 19 18.5 V5", "", ""),
        path("M8.5 9.5 Q12 11.6 15.5 9.5 V15 Q12 17.1 8.5 15 Z", "", ""),
    ]
}

pub fn hole() -> Vec<String> {
    // A plate with a hole through its top.
    els![
        poly(&rhombus(12.0, 10.5, 9.5, 5.0), "", ""),
        polyline(
            &[
                (2.5, 10.5),
                (2.5, 14.5),
                (12.0, 19.5),
                (21.5, 14.5),
                (21.5, 10.5)
            ],
            ""
        ),
        line(12.0, 15.5, 12.0, 19.5, ""),
        ellipse(12.0, 10.5, 4.0, 2.1, "", ""),
    ]
}

pub fn thread() -> Vec<String> {
    // A shaft and its thread's turns.
    els![
        rect(7.5, 3.5, 9.0, 17.0, 1.0, "", ""),
        line(7.5, 9.0, 16.5, 6.0, LIGHT),
        line(7.5, 13.0, 16.5, 10.0, LIGHT),
        line(7.5, 17.0, 16.5, 14.0, LIGHT),
        line(9.5, 20.5, 16.5, 18.0, LIGHT),
    ]
}

pub fn gear() -> Vec<String> {
    // Eight teeth round a bore.
    els![
        gear_outline(12.0, 12.0, 8, 9.3, 6.6, 0.0),
        circle(12.0, 12.0, 2.6, "", "")
    ]
}

pub fn frame() -> Vec<String> {
    // A square tube: its end, and its length running back.
    els![
        rect(3.0, 10.0, 10.0, 10.0, 0.0, "", ""),
        rect(6.0, 13.0, 4.0, 4.0, 0.0, "", LIGHT),
        polyline(&[(3.0, 10.0), (11.0, 3.5), (21.0, 3.5), (13.0, 10.0)], ""),
        polyline(&[(21.0, 3.5), (21.0, 13.5), (13.0, 20.0)], ""),
    ]
}

pub fn frame_trim() -> Vec<String> {
    // Two members meeting at a mitre.
    els![
        path("M3.5 20.5 V3.5 H20.5 V9.5 H9.5 V20.5 Z", "", ""),
        line(3.5, 3.5, 9.5, 9.5, ""),
    ]
}

pub fn cut_list_feature() -> Vec<String> {
    // A table of the pieces to cut.
    els![
        rect(3.5, 4.0, 17.0, 16.0, 1.5, "", ""),
        line(3.5, 9.3, 20.5, 9.3, ""),
        line(3.5, 14.6, 20.5, 14.6, LIGHT),
        line(9.5, 4.0, 9.5, 20.0, LIGHT),
    ]
}

pub fn linear_pattern() -> Vec<String> {
    // One shape repeated along a line.
    els![
        rect(2.5, 5.0, 5.0, 6.0, 0.0, "", ""),
        rect(9.5, 5.0, 5.0, 6.0, 0.0, "", ""),
        rect(16.5, 5.0, 5.0, 6.0, 0.0, "", ""),
        arrow_to((3.0, 17.5), (21.0, 17.5)),
    ]
}

pub fn scale_pattern() -> Vec<String> {
    // One shape repeated in place, each copy larger, standing on one base.
    els![
        rect(9.5, 13.0, 5.0, 5.0, 0.0, "", ""),
        rect(7.0, 9.5, 10.0, 8.5, 0.0, "", ""),
        rect(4.0, 5.5, 16.0, 12.5, 0.0, "", ""),
    ]
}

pub fn circular_pattern() -> Vec<String> {
    // One shape repeated round a centre.
    let mut out = vec![circle(12.0, 12.0, 1.3, INK, FILLED)];
    for i in 0..6 {
        let t = (i as f64 * 60.0 - 90.0).to_radians();
        out.push(circle(
            12.0 + 7.3 * t.cos(),
            12.0 + 7.3 * t.sin(),
            2.3,
            "",
            "",
        ));
    }
    out
}

pub fn boolean() -> Vec<String> {
    // Two shapes that overlap.
    els![
        circle(9.0, 9.5, 6.3, "", ""),
        rect(10.5, 10.5, 10.5, 10.5, 1.0, "", ""),
    ]
}

pub fn split() -> Vec<String> {
    // A block parted in two by a cut.
    els![
        path("M10 5.5 H3.5 V18.5 H10", "", ""),
        path("M14 5.5 H20.5 V18.5 H14", "", ""),
        line(12.0, 2.5, 12.0, 21.5, DASHED),
    ]
}

pub fn transform() -> Vec<String> {
    // A body, and the four ways it can go.
    els![
        rect(9.5, 9.5, 5.0, 5.0, 0.0, "", ""),
        line(12.0, 7.0, 12.0, 2.8, ""),
        head((12.0, 2.8), (0.0, -1.0), 2.8),
        line(12.0, 17.0, 12.0, 21.2, ""),
        head((12.0, 21.2), (0.0, 1.0), 2.8),
        line(7.0, 12.0, 2.8, 12.0, ""),
        head((2.8, 12.0), (-1.0, 0.0), 2.8),
        line(17.0, 12.0, 21.2, 12.0, ""),
        head((21.2, 12.0), (1.0, 0.0), 2.8),
    ]
}

pub fn composite_part() -> Vec<String> {
    // Two bodies kept as one part.
    els![
        rect(3.5, 11.0, 8.5, 9.5, 0.0, "", ""),
        rect(12.0, 3.5, 8.5, 9.5, 0.0, "", ""),
    ]
}

pub fn publish_geometry() -> Vec<String> {
    // A body, and the arrow that sends its references on.
    els![
        rect(2.5, 9.5, 11.0, 11.0, 0.0, "", ""),
        line(10.0, 14.0, 20.0, 4.0, ""),
        head((20.5, 3.5), (1.0, -1.0), 3.2),
    ]
}

pub fn plane() -> Vec<String> {
    // A plane, and the one it is offset from below it.
    els![
        poly(&rhombus(12.0, 9.0, 9.5, 5.0), "", ""),
        polyline(
            &[
                (8.2, 12.0),
                (2.5, 15.0),
                (12.0, 20.0),
                (21.5, 15.0),
                (15.8, 12.0)
            ],
            ""
        ),
    ]
}

pub fn mate_connector() -> Vec<String> {
    // A point with a direction: a ring and the cross through it.
    els![
        circle(12.0, 12.0, 5.2, "", ""),
        circle(12.0, 12.0, 1.3, INK, FILLED),
        line(12.0, 2.5, 12.0, 6.8, ""),
        line(12.0, 17.2, 12.0, 21.5, ""),
        line(2.5, 12.0, 6.8, 12.0, ""),
        line(17.2, 12.0, 21.5, 12.0, ""),
    ]
}

pub fn custom_feature() -> Vec<String> {
    // Braces round a plus: a feature of one's own.
    els![
        path(
            "M8.5 4 C6.5 4 6.5 5 6.5 7 V9.5 C6.5 11 5.5 12 4 12 C5.5 12 6.5 13 6.5 14.5 V17 C6.5 19 6.5 20 8.5 20",
            "",
            ""
        ),
        path(
            "M15.5 4 C17.5 4 17.5 5 17.5 7 V9.5 C17.5 11 18.5 12 20 12 C18.5 12 17.5 13 17.5 14.5 V17 C17.5 19 17.5 20 15.5 20",
            "",
            ""
        ),
        line(12.0, 9.5, 12.0, 14.5, ""),
        line(9.5, 12.0, 14.5, 12.0, ""),
    ]
}

pub fn measure() -> Vec<String> {
    // A ruler.
    let mut out = vec![poly(
        &[(3.0, 16.0), (16.0, 3.0), (21.0, 8.0), (8.0, 21.0)],
        "",
        "",
    )];
    for (i, t) in [0.2, 0.4, 0.6, 0.8].into_iter().enumerate() {
        let (x, y) = (3.0 + 13.0 * t, 16.0 - 13.0 * t);
        let l = if i % 2 == 1 { 2.6 } else { 1.7 };
        out.push(line(x, y, x + l, y + l, LIGHT));
    }
    out
}

pub fn section_view() -> Vec<String> {
    // A body cut open: the cut, and the hatched face it leaves.
    els![
        path("M12 5 H4 V19 H12", "", ""),
        line(12.0, 2.5, 12.0, 21.5, ""),
        line(12.0, 9.0, 16.0, 5.0, LIGHT),
        line(12.0, 14.0, 20.0, 6.0, LIGHT),
        line(12.0, 19.0, 20.0, 11.0, LIGHT),
        line(16.5, 19.0, 20.0, 15.5, LIGHT),
    ]
}

pub fn mass_properties() -> Vec<String> {
    // The centre-of-mass mark.
    els![
        circle(12.0, 12.0, 8.5, "", ""),
        path("M12 12 V3.5 A8.5 8.5 0 0 1 20.5 12 Z", INK, FILLED),
        path("M12 12 V20.5 A8.5 8.5 0 0 1 3.5 12 Z", INK, FILLED),
    ]
}

pub fn part() -> Vec<String> {
    cube(12.0, 12.0, 9.3)
}

pub fn sketch() -> Vec<String> {
    // A pencil, and the line it draws.
    els![
        path("M15.5 3.5 L20 8 L9 19 L4 20 L5 15 Z", "", ""),
        line(13.0, 6.0, 17.5, 10.5, ""),
        line(13.0, 20.5, 20.5, 20.5, ""),
    ]
}

pub fn surface() -> Vec<String> {
    // A curved patch with no thickness.
    els![
        path("M3 14 Q10 12.5 13 4.5 L21 9.5 Q18 17.5 11 19.5 Z", "", ""),
        path("M7 16.8 Q14 15 17 7", "", LIGHT),
    ]
}

// ---------------------------------------------------------------------------------------------
// Mates

pub fn mate_fastened() -> Vec<String> {
    // Two parts bolted together.
    els![
        rect(3.5, 4.0, 17.0, 6.5, 0.0, "", ""),
        rect(3.5, 13.5, 17.0, 6.5, 0.0, "", ""),
        line(9.0, 7.5, 9.0, 16.5, ""),
        line(15.0, 7.5, 15.0, 16.5, ""),
    ]
}

pub fn mate_revolute() -> Vec<String> {
    // A pin, and the turn about it.
    els![
        circle(12.0, 12.0, 2.8, "", ""),
        turn_arrow(12.0, 12.0, 8.3, 20.0, 310.0, 3.4),
    ]
}

pub fn mate_slider() -> Vec<String> {
    // A block on a rail, and the way it slides.
    els![
        line(2.5, 18.5, 21.5, 18.5, ""),
        rect(8.0, 10.0, 8.0, 8.5, 0.0, "", ""),
        line(4.5, 5.0, 19.5, 5.0, ""),
        head((4.5, 5.0), (-1.0, 0.0), 2.8),
        head((19.5, 5.0), (1.0, 0.0), 2.8),
    ]
}

pub fn mate_planar() -> Vec<String> {
    // A plane, and the two ways a part slides on it.
    els![
        poly(&rhombus(12.0, 12.0, 9.5, 6.5), "", ""),
        line(7.5, 12.0, 16.5, 12.0, LIGHT),
        line(12.0, 9.0, 12.0, 15.0, LIGHT),
    ]
}

pub fn mate_cylindrical() -> Vec<String> {
    // A shaft, free to slide along its axis and to turn.
    els![
        ellipse(9.5, 6.0, 5.5, 2.3, "", ""),
        path("M4 6 V18 A5.5 2.3 0 0 0 15 18 V6", "", ""),
        line(19.5, 5.5, 19.5, 18.5, ""),
        head((19.5, 5.5), (0.0, -1.0), 2.8),
        head((19.5, 18.5), (0.0, 1.0), 2.8),
    ]
}

pub fn mate_pin_slot() -> Vec<String> {
    // A pin in a slot.
    els![
        rect(2.8, 7.5, 18.4, 9.0, 4.5, "", ""),
        circle(8.0, 12.0, 2.0, INK, FILLED),
    ]
}

pub fn mate_ball() -> Vec<String> {
    // A ball in its socket.
    els![
        circle(12.0, 9.0, 4.8, "", ""),
        path("M4.5 10.5 A7.6 7.6 0 0 0 19.5 10.5", "", ""),
        line(12.0, 17.5, 12.0, 21.5, ""),
    ]
}

pub fn mate_parallel() -> Vec<String> {
    // Two faces kept parallel.
    els![
        line(3.5, 18.5, 13.5, 3.5, ""),
        line(10.5, 20.5, 20.5, 5.5, ""),
    ]
}

pub fn mate_tangent() -> Vec<String> {
    // A round face touching a flat one.
    els![
        circle(10.5, 14.0, 6.5, "", ""),
        line(2.5, 7.5, 21.5, 7.5, ""),
    ]
}

pub fn mate_width() -> Vec<String> {
    // A part kept midway between two faces.
    els![
        line(3.5, 3.5, 3.5, 20.5, ""),
        line(20.5, 3.5, 20.5, 20.5, ""),
        rect(9.5, 7.5, 5.0, 9.0, 0.0, "", ""),
        line(5.5, 12.0, 7.5, 12.0, LIGHT),
        line(16.5, 12.0, 18.5, 12.0, LIGHT),
    ]
}

// ---------------------------------------------------------------------------------------------
// Sheet metal: a sheet is one line where it is seen edge on.

pub fn sheet_metal_model() -> Vec<String> {
    // A sheet with a wall bent up from it.
    els![
        poly(
            &[(3.0, 14.5), (11.0, 10.5), (21.0, 15.5), (13.0, 19.5)],
            "",
            ""
        ),
        polyline(&[(11.0, 10.5), (11.0, 3.5), (21.0, 8.5), (21.0, 15.5)], ""),
    ]
}

pub fn sheet_metal_finish() -> Vec<String> {
    // The bent sheet, done.
    els![
        path("M3 19.5 H11 Q15 19.5 15 15.5 V11", "", ""),
        polyline(&[(12.5, 5.5), (15.5, 8.5), (21.0, 3.0)], ""),
    ]
}

pub fn sheet_metal_flange() -> Vec<String> {
    // A wall raised from a sheet's edge.
    els![
        path("M3 19.5 H13 Q17.5 19.5 17.5 15 V11.5", "", ""),
        arrow_to((17.5, 8.5), (17.5, 2.8)),
    ]
}

pub fn sheet_metal_hem() -> Vec<String> {
    // An edge folded back on itself.
    els![path("M3 17.5 H16 A3.75 3.75 0 0 0 16 10 H7.5", "", "")]
}

pub fn sheet_metal_tab() -> Vec<String> {
    // A sheet with a tab on its edge.
    els![path(
        "M3.5 20.5 V10 H8.5 V3.5 H15.5 V10 H20.5 V20.5 Z",
        "",
        ""
    )]
}

pub fn sheet_metal_bend() -> Vec<String> {
    // A flat sheet bent up from where it lay.
    els![
        polyline(&[(3.0, 19.0), (11.0, 19.0), (18.0, 6.5)], ""),
        line(14.5, 19.0, 21.5, 19.0, DASHED),
    ]
}

pub fn sheet_metal_jog() -> Vec<String> {
    // A sheet stepped by two bends.
    els![polyline(
        &[(3.0, 18.0), (8.5, 18.0), (15.5, 6.5), (21.0, 6.5)],
        ""
    )]
}

pub fn sheet_metal_form() -> Vec<String> {
    // A shape pressed into a sheet.
    els![
        path(
            "M3 14 H7 C9.5 14 9.5 6 12 6 C14.5 6 14.5 14 17 14 H21",
            "",
            ""
        ),
        arrow_to((12.0, 21.2), (12.0, 11.5)),
    ]
}

pub fn sheet_metal_loft() -> Vec<String> {
    // A sheet rolled between two profiles, its seam down the front.
    els![
        ellipse(12.0, 5.5, 4.0, 1.9, "", ""),
        path("M3.5 17.3 A8.5 3.2 0 0 0 20.5 17.3", "", ""),
        line(3.6, 17.0, 8.1, 5.9, ""),
        line(20.4, 17.0, 15.9, 5.9, ""),
        line(12.0, 10.0, 12.0, 18.0, DASHED),
    ]
}

pub fn sheet_metal_make_joint() -> Vec<String> {
    // Two walls brought together at a corner.
    els![
        rect(3.0, 15.5, 12.0, 4.5, 0.0, "", ""),
        rect(15.0, 3.5, 4.5, 16.5, 0.0, "", ""),
    ]
}

pub fn sheet_metal_modify_joint() -> Vec<String> {
    // A joint between two walls, and the room to change it.
    els![
        rect(3.0, 15.5, 9.5, 4.5, 0.0, "", ""),
        rect(15.0, 3.5, 4.5, 16.5, 0.0, "", ""),
        both_ways((4.0, 9.0), (11.5, 9.0)),
    ]
}

pub fn sheet_metal_corner() -> Vec<String> {
    // Where two bends meet: the corner's relief.
    els![
        polyline(&[(3.5, 20.5), (3.5, 10.5), (8.0, 10.5)], ""),
        polyline(&[(10.5, 8.0), (10.5, 3.5), (20.5, 3.5)], ""),
        circle(10.5, 10.5, 2.6, "", ""),
    ]
}

pub fn sheet_metal_bend_relief() -> Vec<String> {
    // A slot cut beside a bend.
    els![
        path("M3.5 4 H20.5 V20 H13.5 V11.5 H10.5 V20 H3.5 Z", "", ""),
        line(15.5, 11.5, 20.5, 11.5, DASHED),
    ]
}

pub fn sheet_metal_corner_break() -> Vec<String> {
    // A sheet's sharp corner taken off.
    els![
        path("M4 20 V4 H13.5 L20 10.5 V20 Z", "", ""),
        polyline(&[(16.5, 4.0), (20.0, 4.0), (20.0, 7.5)], DASHED),
    ]
}

// ---------------------------------------------------------------------------------------------
// Assemblies

pub fn relations() -> Vec<String> {
    // Two rings linked.
    els![
        circle(8.5, 12.0, 5.5, "", ""),
        circle(15.5, 12.0, 5.5, "", "")
    ]
}

pub fn gear_relation() -> Vec<String> {
    // Two gears in mesh.
    els![
        gear_outline(8.3, 14.7, 7, 5.6, 3.9, 0.0),
        gear_outline(17.2, 6.8, 5, 4.2, 2.8, 20.0),
    ]
}

pub fn rack_pinion() -> Vec<String> {
    // A pinion on its rack.
    let mut rack = vec![(2.5, 20.5)];
    for k in 0..4 {
        let x = 3.0 + k as f64 * 4.6;
        rack.extend([(x, 20.5), (x + 1.0, 17.6), (x + 2.6, 17.6), (x + 3.6, 20.5)]);
    }
    rack.push((21.5, 20.5));
    els![
        gear_outline(12.0, 9.5, 7, 6.6, 4.7, 90.0 / 7.0),
        circle(12.0, 9.5, 1.3, INK, FILLED),
        polyline(&rack, ""),
    ]
}

pub fn screw_relation() -> Vec<String> {
    // A screw: a turn that moves it along.
    els![
        rect(4.0, 3.5, 7.5, 17.0, 1.0, "", ""),
        line(4.0, 9.0, 11.5, 6.5, LIGHT),
        line(4.0, 13.5, 11.5, 11.0, LIGHT),
        line(4.0, 18.0, 11.5, 15.5, LIGHT),
        arrow_to((18.0, 20.0), (18.0, 4.0)),
    ]
}

pub fn linear_relation() -> Vec<String> {
    // Two travels from one start, one a multiple of the other.
    els![
        line(3.5, 4.0, 3.5, 20.0, ""),
        arrow_to((3.5, 8.0), (12.5, 8.0)),
        arrow_to((3.5, 16.0), (21.0, 16.0)),
    ]
}

pub fn group() -> Vec<String> {
    // Two parts held as one.
    els![
        rect(3.0, 3.0, 18.0, 18.0, 2.5, "", DASHED),
        rect(6.5, 6.5, 5.0, 5.0, 0.0, "", ""),
        rect(12.5, 12.5, 5.0, 5.0, 0.0, "", ""),
    ]
}

pub fn replicate() -> Vec<String> {
    // One part copied to every place like its own.
    els![
        circle(6.0, 12.0, 3.2, "", ""),
        circle(18.0, 5.3, 2.4, "", ""),
        circle(18.0, 12.0, 2.4, "", ""),
        circle(18.0, 18.7, 2.4, "", ""),
        line(9.0, 10.5, 15.5, 6.5, LIGHT),
        line(9.3, 12.0, 15.4, 12.0, LIGHT),
        line(9.0, 13.5, 15.5, 17.5, LIGHT),
    ]
}

pub fn explode() -> Vec<String> {
    // Parts drawn apart along a line.
    els![
        poly(&rhombus(9.5, 5.5, 7.0, 2.8), "", ""),
        poly(&rhombus(9.5, 12.0, 7.0, 2.8), "", ""),
        poly(&rhombus(9.5, 18.5, 7.0, 2.8), "", ""),
        both_ways((20.0, 4.0), (20.0, 20.0)),
    ]
}

pub fn named_positions() -> Vec<String> {
    // A marked place.
    els![
        path(
            "M12 21 C12 21 5.5 14.5 5.5 9.5 A6.5 6.5 0 0 1 18.5 9.5 C18.5 14.5 12 21 12 21 Z",
            "",
            ""
        ),
        circle(12.0, 9.5, 2.3, "", ""),
    ]
}

pub fn display_states() -> Vec<String> {
    // What is shown, and the list of ways to show it.
    els![
        path(
            "M3 8.5 C6.5 3.5 17.5 3.5 21 8.5 C17.5 13.5 6.5 13.5 3 8.5 Z",
            "",
            ""
        ),
        circle(12.0, 8.5, 2.2, INK, FILLED),
        line(5.0, 17.0, 19.0, 17.0, ""),
        line(8.0, 20.8, 16.0, 20.8, ""),
    ]
}

pub fn assembly_properties() -> Vec<String> {
    // An assembly and what is known of it.
    els![
        cube(8.0, 12.0, 6.0),
        line(16.5, 7.5, 21.0, 7.5, ""),
        line(16.5, 12.0, 21.0, 12.0, ""),
        line(16.5, 16.5, 21.0, 16.5, ""),
    ]
}

pub fn bill_of_materials() -> Vec<String> {
    // Numbered items, a line each.
    let mut out = Vec::new();
    for y in [6.0, 12.0, 18.0] {
        out.push(circle(5.5, y, 2.0, "", ""));
        out.push(line(10.5, y, 20.5, y, ""));
    }
    out
}

pub fn standard_content() -> Vec<String> {
    // A bolt.
    els![
        rect(5.5, 3.5, 13.0, 5.5, 1.0, "", ""),
        path("M9.5 9 V19 L12 21 L14.5 19 V9", "", ""),
        line(9.5, 13.0, 14.5, 13.0, LIGHT),
        line(9.5, 16.5, 14.5, 16.5, LIGHT),
    ]
}

pub fn machine_builder() -> Vec<String> {
    // A gantry and its spindle.
    els![
        polyline(&[(4.0, 20.5), (4.0, 5.0), (20.0, 5.0), (20.0, 20.5)], ""),
        rect(9.5, 5.0, 5.0, 6.0, 0.0, "", ""),
        line(12.0, 11.0, 12.0, 15.0, ""),
        line(8.0, 20.5, 16.0, 20.5, ""),
    ]
}

pub fn machine_tool_mount() -> Vec<String> {
    // A spindle nose and the tool in it.
    els![
        rect(7.5, 3.0, 9.0, 7.5, 1.0, "", ""),
        poly(
            &[(9.0, 10.5), (15.0, 10.5), (13.3, 15.5), (10.7, 15.5)],
            "",
            ""
        ),
        line(12.0, 15.5, 12.0, 21.0, ""),
    ]
}

pub fn machine_table_mount() -> Vec<String> {
    // A table with its slots, on its base.
    els![
        rect(3.0, 8.0, 18.0, 5.5, 0.0, "", ""),
        line(8.0, 8.0, 8.0, 10.5, LIGHT),
        line(12.0, 8.0, 12.0, 10.5, LIGHT),
        line(16.0, 8.0, 16.0, 10.5, LIGHT),
        polyline(&[(7.0, 13.5), (7.0, 20.0), (17.0, 20.0), (17.0, 13.5)], ""),
    ]
}

pub fn machine_axis_linear() -> Vec<String> {
    // A carriage, and the line it travels.
    els![
        both_ways((2.8, 16.5), (21.2, 16.5)),
        rect(8.5, 5.0, 7.0, 7.0, 0.0, "", ""),
    ]
}

pub fn machine_axis_rotary() -> Vec<String> {
    // A turn about a centre.
    els![
        circle(12.0, 12.0, 1.5, INK, FILLED),
        turn_arrow(12.0, 12.0, 8.3, -60.0, 240.0, 3.4),
    ]
}

pub fn machine_axis_flip() -> Vec<String> {
    // One way, and the other.
    els![
        arrow_to((4.0, 8.0), (20.0, 8.0)),
        arrow_to((20.0, 16.0), (4.0, 16.0)),
    ]
}

pub fn machine_jog() -> Vec<String> {
    // A handwheel.
    els![
        circle(12.0, 12.0, 8.8, "", ""),
        circle(12.0, 12.0, 2.2, "", ""),
        circle(12.0, 6.3, 1.5, INK, FILLED),
    ]
}

pub fn machine_home() -> Vec<String> {
    // Home.
    els![
        polyline(&[(3.0, 11.5), (12.0, 3.5), (21.0, 11.5)], ""),
        polyline(&[(5.5, 10.0), (5.5, 20.5), (18.5, 20.5), (18.5, 10.0)], ""),
        polyline(
            &[(10.0, 20.5), (10.0, 14.5), (14.0, 14.5), (14.0, 20.5)],
            ""
        ),
    ]
}

pub fn machine_actuator() -> Vec<String> {
    // A cylinder and its rod.
    els![
        rect(3.0, 8.0, 11.5, 8.0, 1.0, "", ""),
        line(10.5, 8.0, 10.5, 16.0, LIGHT),
        line(14.5, 12.0, 20.5, 12.0, ""),
        line(20.5, 8.5, 20.5, 15.5, ""),
    ]
}

pub fn machine_tool_change() -> Vec<String> {
    // One tool put away for the next.
    els![
        rect(3.5, 3.5, 5.0, 8.5, 0.0, "", ""),
        line(6.0, 12.0, 6.0, 20.5, ""),
        rect(15.5, 3.5, 5.0, 8.5, 0.0, "", ""),
        line(18.0, 12.0, 18.0, 20.5, ""),
        arrow_to((9.0, 17.0), (15.0, 17.0)),
    ]
}

pub fn assembly() -> Vec<String> {
    // Parts put together.
    els![
        cube(12.0, 7.6, 4.7),
        cube(7.4, 15.6, 4.7),
        cube(16.6, 15.6, 4.7),
    ]
}

pub fn assembly_rigid() -> Vec<String> {
    // Parts held as one body.
    els![
        cube(7.4, 14.5, 4.7),
        cube(16.6, 14.5, 4.7),
        polyline(&[(7.4, 7.0), (7.4, 4.0), (16.6, 4.0), (16.6, 7.0)], ""),
    ]
}

pub fn part_studio() -> Vec<String> {
    // A part on the bench.
    els![cube(12.0, 10.5, 8.0), line(4.0, 21.0, 20.0, 21.0, "")]
}

pub fn material_library() -> Vec<String> {
    // Books on a shelf.
    els![
        rect(3.5, 4.0, 4.5, 16.5, 0.0, "", ""),
        rect(9.5, 4.0, 4.5, 16.5, 0.0, "", ""),
        poly(
            &[(15.5, 6.5), (19.0, 5.6), (21.5, 19.0), (18.0, 20.0)],
            "",
            ""
        ),
    ]
}

pub fn feature_studio() -> Vec<String> {
    // Code.
    els![
        polyline(&[(8.0, 7.0), (3.0, 12.0), (8.0, 17.0)], ""),
        polyline(&[(16.0, 7.0), (21.0, 12.0), (16.0, 17.0)], ""),
        line(13.5, 4.5, 10.5, 19.5, ""),
    ]
}

pub fn variable_studio() -> Vec<String> {
    // (x): a named value.
    els![
        path("M7 3.5 Q2.5 12 7 20.5", "", ""),
        path("M17 3.5 Q21.5 12 17 20.5", "", ""),
        line(9.5, 8.8, 14.5, 15.2, ""),
        line(14.5, 8.8, 9.5, 15.2, ""),
    ]
}

pub fn cam_studio() -> Vec<String> {
    // A cutter in the pocket it is cutting.
    els![
        rect(9.8, 2.5, 4.4, 14.0, 0.0, "", ""),
        path("M9.8 13 H3 V20.5 H21 V13 H14.2", "", ""),
    ]
}

pub fn pcb_studio() -> Vec<String> {
    // A board, two pads and the track between them.
    els![
        rect(3.0, 4.5, 18.0, 15.0, 1.5, "", ""),
        polyline(&[(7.5, 15.0), (7.5, 11.5), (10.5, 8.5), (16.5, 8.5)], ""),
        circle(7.5, 15.0, 1.5, INK, FILLED),
        circle(16.5, 8.5, 1.5, INK, FILLED),
        circle(16.0, 15.0, 1.6, "", LIGHT),
    ]
}

pub fn render_studio() -> Vec<String> {
    // A lit ball.
    els![
        circle(12.0, 12.0, 8.8, "", ""),
        path("M7 10.5 A5.5 5.5 0 0 1 10.5 7", "", ""),
    ]
}

pub fn board_3d() -> Vec<String> {
    // A board seen in the round, a part on it.
    els![
        poly(&rhombus(12.0, 10.5, 9.5, 5.0), "", ""),
        polyline(
            &[
                (2.5, 10.5),
                (2.5, 13.5),
                (12.0, 18.5),
                (21.5, 13.5),
                (21.5, 10.5)
            ],
            ""
        ),
        line(12.0, 15.5, 12.0, 18.5, ""),
        poly(&rhombus(12.0, 10.5, 3.8, 2.0), "", ""),
    ]
}

// ---------------------------------------------------------------------------------------------
// Machining

pub fn cam_insert() -> Vec<String> {
    // A body brought in.
    els![
        cube(10.0, 13.5, 7.5),
        line(19.0, 2.8, 19.0, 8.2, ""),
        line(16.3, 5.5, 21.7, 5.5, ""),
    ]
}

pub fn cam_job() -> Vec<String> {
    // A job sheet.
    els![
        rect(4.5, 4.5, 15.0, 16.5, 1.5, "", ""),
        path("M9 4.5 V2.8 H15 V4.5", "", ""),
        line(8.0, 10.0, 16.0, 10.0, ""),
        line(8.0, 13.8, 16.0, 13.8, ""),
        line(8.0, 17.6, 13.0, 17.6, ""),
    ]
}

pub fn cam_machine() -> Vec<String> {
    // A mill from the side: its column, head, spindle and table.
    els![
        path("M20.5 20.5 V3.5 H7 V9 H15 V20.5", "", ""),
        line(10.0, 9.0, 10.0, 13.0, ""),
        rect(4.0, 15.5, 11.0, 2.5, 0.0, "", ""),
        line(3.0, 20.5, 21.5, 20.5, ""),
    ]
}

pub fn cam_machine_assembly() -> Vec<String> {
    // A machine made of an assembly's parts.
    els![
        polyline(&[(10.5, 20.5), (10.5, 6.0), (21.0, 6.0), (21.0, 20.5)], ""),
        line(15.8, 6.0, 15.8, 12.5, ""),
        cube(5.5, 16.0, 3.9),
    ]
}

pub fn cam_router() -> Vec<String> {
    // A gantry over a wide table.
    els![
        rect(2.5, 16.5, 19.0, 4.0, 0.0, "", ""),
        polyline(&[(5.0, 16.5), (5.0, 5.0), (19.0, 5.0), (19.0, 16.5)], ""),
        rect(10.0, 5.0, 4.0, 5.5, 0.0, "", ""),
        line(12.0, 10.5, 12.0, 14.0, ""),
    ]
}

pub fn cam_laser() -> Vec<String> {
    // A head and its beam on the sheet.
    els![
        poly(&[(7.5, 3.0), (16.5, 3.0), (14.0, 9.0), (10.0, 9.0)], "", ""),
        line(12.0, 11.0, 12.0, 18.5, DASHED),
        line(3.0, 19.5, 21.0, 19.5, ""),
        line(8.5, 16.5, 6.5, 14.5, LIGHT),
        line(15.5, 16.5, 17.5, 14.5, LIGHT),
    ]
}

pub fn cam_plasma() -> Vec<String> {
    // A torch and its arc.
    els![
        poly(
            &[
                (8.5, 3.0),
                (15.5, 3.0),
                (15.5, 7.0),
                (12.0, 10.0),
                (8.5, 7.0)
            ],
            "",
            ""
        ),
        polyline(
            &[(12.0, 11.5), (10.0, 14.0), (14.0, 15.5), (12.0, 18.5)],
            ""
        ),
        line(3.0, 19.5, 21.0, 19.5, ""),
    ]
}

pub fn cam_waterjet() -> Vec<String> {
    // A nozzle and its jet.
    els![
        rect(10.0, 3.0, 4.0, 7.0, 0.0, "", ""),
        line(12.0, 11.5, 12.0, 18.0, ""),
        line(10.5, 12.0, 8.0, 17.5, LIGHT),
        line(13.5, 12.0, 16.0, 17.5, LIGHT),
        line(3.0, 19.5, 21.0, 19.5, ""),
    ]
}

pub fn cam_setup() -> Vec<String> {
    // The work's zero and its three axes.
    els![
        arrow_to((6.0, 18.0), (6.0, 3.5)),
        arrow_to((6.0, 18.0), (20.5, 18.0)),
        arrow_to((6.0, 18.0), (14.5, 9.5)),
    ]
}

pub fn cam_workholding() -> Vec<String> {
    // A vice: two jaws on the work.
    els![
        rect(3.0, 8.5, 4.5, 12.0, 0.0, "", ""),
        rect(16.5, 8.5, 4.5, 12.0, 0.0, "", ""),
        rect(7.5, 11.5, 9.0, 6.0, 0.0, "", LIGHT),
        line(2.5, 20.5, 21.5, 20.5, ""),
    ]
}

pub fn cam_stock() -> Vec<String> {
    // The block a part is cut from, the part inside it.
    els![
        rect(3.5, 5.0, 17.0, 14.5, 0.0, "", ""),
        path("M7.5 15.5 V9 H12 V12 H16.5 V15.5 Z", "", LIGHT),
    ]
}

pub fn cam_tool() -> Vec<String> {
    // An end mill: its shank and flutes.
    els![
        rect(10.0, 2.5, 4.0, 7.0, 0.0, "", ""),
        rect(8.5, 9.5, 7.0, 11.5, 0.0, "", ""),
        line(8.5, 14.5, 15.5, 11.5, LIGHT),
        line(8.5, 19.0, 15.5, 16.0, LIGHT),
    ]
}

pub fn cam_drill() -> Vec<String> {
    // A drill and its point.
    els![
        path("M9 3 V16.5 L12 21 L15 16.5 V3 Z", "", ""),
        line(9.0, 9.5, 15.0, 6.5, LIGHT),
        line(9.0, 14.5, 15.0, 11.5, LIGHT),
    ]
}

pub fn cam_tool_form() -> Vec<String> {
    // A cutter wider than its shank.
    els![
        rect(10.5, 2.5, 3.0, 11.0, 0.0, "", ""),
        rect(5.5, 13.5, 13.0, 7.0, 1.0, "", ""),
    ]
}

pub fn cam_tool_taper_ball() -> Vec<String> {
    // A cutter tapering to a round end.
    els![path("M8 3 H16 L14 17.5 A2 2.6 0 0 1 10 17.5 Z", "", "")]
}

pub fn cam_tool_lollipop() -> Vec<String> {
    // A ball on a thin neck.
    els![
        rect(10.8, 2.5, 2.4, 10.0, 0.0, "", ""),
        circle(12.0, 16.5, 4.3, "", ""),
    ]
}

pub fn cam_tool_barrel() -> Vec<String> {
    // A cutter with a bellied side.
    els![
        rect(10.5, 2.5, 3.0, 6.5, 0.0, "", ""),
        path(
            "M9.5 9 H14.5 Q18.5 15 14.5 20.5 H9.5 Q5.5 15 9.5 9 Z",
            "",
            ""
        ),
    ]
}

pub fn cam_work_plane() -> Vec<String> {
    // A tilted plane and the tool's direction to it.
    els![
        poly(
            &[(3.0, 13.5), (13.5, 8.0), (21.0, 14.0), (10.5, 19.5)],
            "",
            ""
        ),
        arrow_to((12.0, 13.8), (16.0, 3.2)),
    ]
}
