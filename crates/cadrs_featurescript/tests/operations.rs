//! The standard library's operations on shapes whose measures are known in closed form.

use cadrs_featurescript::{Value, run};

/// What the script returns, as a number.
fn number(body: &str) -> f64 {
    let source = format!(
        "function(context is Context, queries) {{
            const MM = millimeter;
            const bodies = function(id) {{ return qCreatedBy(id, EntityType.BODY); }};
            const volume = function(id) {{
                return evVolume(context, {{ \"entities\" : bodies(id) }}) / MM ^ 3;
            }};
            {body}
        }}"
    );
    match run(&source) {
        Ok(r) => match r.value {
            Value::Num(n) => n,
            other => panic!("returned {other}"),
        },
        Err(e) => panic!("{e}"),
    }
}

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} vs {b}");
}

const SQUARE: &str = r#"
    const square = function(id, z, half) {
        var sk = newSketchOnPlane(context, id, { "sketchPlane" :
            plane(vector(0, 0, z) * MM, vector(0, 0, 1), vector(1, 0, 0)) });
        const c = [vector(-half, -half), vector(half, -half), vector(half, half), vector(-half, half)];
        for (var i = 0; i < 4; i += 1)
            skLineSegment(sk, "l" ~ i, { "start" : c[i] * MM, "end" : c[(i + 1) % 4] * MM });
        skSolve(sk);
        return qSketchRegion(id, false);
    };
"#;

#[test]
fn a_loft_between_two_squares_is_a_frustum() {
    // Squares of 10 and 4, 6 apart: h (a² + ab + b²) / 3.
    let v = number(&format!(
        r#"{SQUARE}
        const a = square(makeId("a"), 0, 5);
        const b = square(makeId("b"), 6, 2);
        opLoft(context, makeId("loft"), {{ "profileSubqueries" : [a, b], "bodyType" : ToolBodyType.SOLID }});
        return volume(makeId("loft"));"#
    ));
    close(v, 6.0 * (100.0 + 40.0 + 16.0) / 3.0, 1e-9);
}

#[test]
fn a_sweep_along_a_polyline_is_a_prism() {
    let v = number(&format!(
        r#"{SQUARE}
        const a = square(makeId("a"), 0, 1);
        opPolyline(context, makeId("path"), {{ "points" : [vector(0, 0, 0) * MM, vector(0, 0, 25) * MM] }});
        opSweep(context, makeId("sweep"), {{ "profiles" : a,
            "path" : qCreatedBy(makeId("path"), EntityType.EDGE) }});
        return volume(makeId("sweep"));"#
    ));
    close(v, 4.0 * 25.0, 1e-9);
}

#[test]
fn a_sweep_along_a_sketched_arc_is_part_of_a_torus() {
    // A square of 2 swept a quarter turn at radius 10 about the y axis (Pappus): 4 · 10 · π/2.
    let v = number(&format!(
        r#"{SQUARE}
        const a = square(makeId("a"), 0, 1);
        var sk = newSketchOnPlane(context, makeId("p"), {{ "sketchPlane" :
            plane(vector(0, 0, 0) * MM, vector(0, -1, 0), vector(1, 0, 0)) }});
        const s = sqrt(0.5) * 10;
        skArc(sk, "arc", {{ "start" : vector(0, 0) * MM, "mid" : vector(10 - s, s) * MM,
                           "end" : vector(10, 10) * MM }});
        skSolve(sk);
        opSweep(context, makeId("sweep"), {{ "profiles" : a,
            "path" : qCreatedBy(makeId("p"), EntityType.EDGE) }});
        return volume(makeId("sweep"));"#
    ));
    close(v, 4.0 * 10.0 * std::f64::consts::FRAC_PI_2, 1e-6);
}

#[test]
fn a_fit_spline_goes_through_its_points() {
    // A region closed by a spline over a chord: its area between the chord's polygon through
    // the points and that of the circle they lie on.
    let a = number(
        r#"
        var sk = newSketchOnPlane(context, makeId("s"), { "sketchPlane" :
            plane(vector(0, 0, 0) * MM, vector(0, 0, 1), vector(1, 0, 0)) });
        var pts = [];
        for (var i = 0; i <= 8; i += 1)
            pts = append(pts, vector(10 * cos(i * 22.5 * degree), 10 * sin(i * 22.5 * degree)) * MM);
        skFitSpline(sk, "spline", { "points" : pts });
        skLineSegment(sk, "chord", { "start" : vector(-10, 0) * MM, "end" : vector(10, 0) * MM });
        skSolve(sk);
        opExtrude(context, makeId("e"), { "entities" : qSketchRegion(makeId("s"), false),
            "direction" : vector(0, 0, 1), "endBound" : BoundingType.BLIND, "endDepth" : 1 * MM });
        return volume(makeId("e"));"#,
    );
    let polygon = 8.0 * 0.5 * 100.0 * (22.5_f64).to_radians().sin();
    let half_disc = 50.0 * std::f64::consts::PI;
    assert!(a > polygon && (a - half_disc).abs() < 0.05, "{a}");
}

#[test]
fn a_sketch_s_curves_are_its_edges() {
    let n = number(
        r#"
        var sk = newSketchOnPlane(context, makeId("s"), { "sketchPlane" :
            plane(vector(0, 0, 0) * MM, vector(0, 0, 1), vector(1, 0, 0)) });
        skLineSegment(sk, "a", { "start" : vector(0, 0) * MM, "end" : vector(3, 4) * MM });
        skCircle(sk, "c", { "center" : vector(0, 0) * MM, "radius" : 1 * MM });
        skSolve(sk);
        const edges = qCreatedBy(makeId("s"), EntityType.EDGE);
        return size(evaluateQuery(context, edges)) * 100
            + evLength(context, { "entities" : edges }) / MM;"#,
    );
    close(n, 200.0 + 5.0 + std::f64::consts::TAU, 1e-3);
}
