//! What an Onshape import used to lose (#446): variables, an extrude up to a vertex and with a
//! start offset to one, a full round fillet, a feature pattern, a solid loft to a point,
//! Enclose, and a fillet's conic or curvature section and width.
//!
//! The fixture (`tests/fixtures/import_gaps`) is an Onshape Part Studio drawn for this test:
//!
//! - `#side` = 30 mm, `#count` = 3 and `#tall` = `#side/3`;
//! - **Box**: a 30 x 20 rectangle (its length dimensioned `#side`) extruded `#tall*2`, then
//!   **Round**, a full round fillet over its top between its two long sides;
//! - **Post**: a r 5 circle extruded up to a top corner of the box (20 mm);
//! - **Raised**: a r 5 circle extruded 5 mm from a start offset up to that corner;
//! - **Peg**: a r 3 x 10 mm cylinder, and **Pegs**, a linear pattern of that feature, `#count`
//!   of them `#side/2` apart along the box's first edge;
//! - **Pyramid**: a solid loft from a 20 x 20 square to a point 30 mm above its edge;
//! - **Enclosed**: three surfaces (**Tube**, a square extruded as a surface, and **Floor** and
//!   **Lid**, a line each extruded across its ends) made the 20 mm cube they close;
//! - three 20 x 20 x 10 blocks with one upright edge filleted: **Curvature** (radius 4 mm,
//!   magnitude 0.5), **Conic** (radius 4 mm, rho 0.6) and **By width** (3 mm). The first two
//!   also hold a circular radius of 2 mm, which Onshape keeps but doesn't use;
//! - **Plate** (20 x 20 x 6) joined with **Wedge** (a triangle 8 high against the plate's
//!   start face, their undersides in one plane), and the upright edge between that face and
//!   the wedge's slanted side filleted 2 mm (**Between plate and wedge**). Onshape names the
//!   edge by the plate's cap and the wedge's side; the joined underside has the wedge's cap
//!   and a side of the plate in it, and is not the plate's cap;
//! - **Block turned** (20 x 10 x 5 at x 500) copied a quarter turn about its upright edge at
//!   (520, 0) (**Turned**). Onshape turns it clockwise seen from above, to x 520 to 530 and
//!   y 0 to 20; the other way round it would lie at y -20 to 0. Which way is the edge's
//!   direction, which the document doesn't hold: the import tries both against the vertices
//!   of Onshape's finished model (`bodydetails.json`, cut down to them);
//! - three surfaces extruded 10 mm and thickened 1 mm: **Shade**, the four sides of a 20 mm
//!   square at x 600 drawn anticlockwise, thickened the opposite way, which is inwards (it
//!   stays within the square, 760 mm3); **Fin a**, a line drawn towards +x at y 0, which
//!   thickens to y -1; and **Fin b**, one drawn towards -x at y 10, which thickens to y 11.
//!   Onshape's side of an extruded curve faces the curve's direction crossed with the
//!   extrude's;
//! - a Variable Studio, **Sizes**, with `#thick` = 2 mm ("Stock") and `#wide` = `#thick*3`, and
//!   **Plank**, a 20 x 10 rectangle at x 700 extruded `#wide + #thick` (8 mm);
//! - **Oval**: an ellipse at (760, 10), its major axis along (0.6, 0.8), dimensioned 16 mm
//!   along it and 6 mm across, extruded 5 mm;
//! - **Sketch silhouette**, on the Front plane: a line drawn at x 64.9 from z 4 to 12 and made
//!   the silhouette of the Post's side (a r 5 cylinder at x 60), which Onshape puts at x 65
//!   and leaves as long as it was, and a second line from its end.
//!
//! The volumes are Onshape's own (`massproperties`), in mm3. Its `document.json` and
//! `elements.json` are cut down to what the importer reads.

use cadrs_core::document::{EndType, Feature, FeatureKind};
use cadrs_onshape::raw::RawDocument;
use cadrs_onshape::{Options, import_document};

/// What Onshape's parts measure, in the order they are made.
const ONSHAPE: [(&str, f64); 19] = [
    ("Box, rounded", 10712.388980384689),
    ("Post", 1570.7963267948971),
    ("Raised", 392.69908169872497),
    ("Peg", 282.7433388230814),
    ("Peg 2", 282.7433388230814),
    ("Peg 3", 282.7433388230814),
    ("Pyramid", 4000.0),
    ("Enclosed", 7999.999999999996),
    ("Curvature", 3973.861416968524),
    ("Conic", 3981.344449962836),
    ("By width", 3990.3429173528903),
    ("Joined", 2848.1917241584447),
    ("Block turned", 1000.0000000000008),
    ("Turned", 1000.0000000000017),
    ("Shade", 760.0000000000009),
    ("Fin a", 200.0000000000002),
    ("Fin b", 200.00000000000003),
    ("Plank", 1600.0000000000016),
    ("Oval", 377.0452088066208),
];

struct Imported {
    doc: cadrs_core::Document,
    features: Vec<Feature>,
    /// What the import said about each feature, by name.
    notes: Vec<(String, Vec<String>)>,
    build: cadrs_core::rebuild::Build,
}

impl Imported {
    fn feature(&self, name: &str) -> &Feature {
        self.features
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} imported"))
    }

    /// Nothing said about the feature: it came whole.
    fn whole(&self, name: &str) {
        let notes: Vec<&String> = self
            .notes
            .iter()
            .filter(|(n, _)| n == name)
            .flat_map(|(_, n)| n)
            .collect();
        assert!(notes.is_empty(), "{name} came whole: {notes:?}");
    }
}

fn imported() -> Imported {
    let raw = RawDocument {
        dir: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import_gaps"),
        id: "1878b21b1200c4068877962e".into(),
        name: "Import gaps".into(),
    };
    let imported = import_document(&raw, "test", &Options::default());
    let studio = imported
        .doc
        .elements
        .iter()
        .find(|e| !e.features().is_empty())
        .expect("a Part Studio");
    // (As the app builds it: with the Variable Studio's variables the features name.)
    let build = cadrs_core::rebuild::Rebuilder::new().rebuild(&studio.active_features());
    assert!(build.errors.is_empty(), "it rebuilds: {:?}", build.errors);
    Imported {
        doc: imported.doc.clone(),
        features: studio.features().to_vec(),
        notes: imported
            .report
            .elements
            .iter()
            .flat_map(|e| e.features.iter())
            .map(|f| (f.name.clone(), f.notes.clone()))
            .collect(),
        build,
    }
}

#[test]
fn the_parts_measure_what_onshape_s_do() {
    let got = imported();
    // (The surfaces the last three were thickened from are parts too.)
    let volumes: Vec<f64> = got
        .build
        .parts
        .iter()
        .filter(|p| p.kind == cadrs_core::PartKind::Solid)
        .map(|p| p.solid.volume())
        .collect();
    assert_eq!(volumes.len(), ONSHAPE.len(), "a part for each of Onshape's");
    for ((name, onshape), ours) in ONSHAPE.iter().zip(&volumes) {
        // (A mesh's volume: a cylinder's facets are a little inside it. The fillets take 9.7
        // to 26.1 mm3 off their blocks, so they are held to 1 mm3.)
        let within = if *onshape < 4000.0 && *onshape > 3900.0 {
            1.0
        } else if *name == "Joined" {
            // Its fillet adds 0.19 mm3; one on the wrong edge would take 13.8 off.
            0.05
        } else {
            0.01 * onshape
        };
        assert!(
            (ours - onshape).abs() < within,
            "{name}: Onshape's is {onshape:.1} mm3, ours {ours:.1}"
        );
    }
}

#[test]
fn variables_come_as_variables_and_fields_follow_them() {
    let got = imported();
    let variable = |name: &str| match &got.feature(name).kind {
        FeatureKind::Variable(v) => (v.name.clone(), v.expr.clone(), v.value),
        other => panic!("{name} is a variable, not {other:?}"),
    };
    assert_eq!(variable("#side"), ("side".into(), "30 mm".into(), 30.0));
    assert_eq!(variable("#count"), ("count".into(), "3".into(), 3.0));
    assert_eq!(variable("#tall"), ("tall".into(), "#side/3".into(), 10.0));
    for name in ["#side", "#count", "#tall"] {
        got.whole(name);
    }
    // The box's depth is Onshape's expression, and the pattern's count and distance.
    let FeatureKind::Extrude(box_) = &got.feature("Box").kind else {
        panic!("Box is an extrude");
    };
    assert_eq!((box_.depth_expr.as_str(), box_.depth), ("#tall*2", 20.0));
    let FeatureKind::Pattern(pegs) = &got.feature("Pegs").kind else {
        panic!("Pegs is a pattern");
    };
    let text = format!("{pegs:?}");
    assert!(text.contains("\"#side/2\""), "the distance: {text}");
    assert!(text.contains("\"#count\""), "the count: {text}");
    // The sketch's dimension too.
    let FeatureKind::Sketch(s) = &got.feature("Sketch box").kind else {
        panic!("Sketch box is a sketch");
    };
    assert!(
        s.geometry.expressions.iter().any(|(_, e)| e == "#side"),
        "the length dimension follows #side: {:?}",
        s.geometry.expressions
    );
}

#[test]
fn a_variable_studio_comes_as_one_and_part_studios_follow_it() {
    let got = imported();
    let sizes = got
        .doc
        .elements
        .iter()
        .find(|e| e.name == "Sizes")
        .expect("the Variable Studio's tab");
    let studio = cadrs_core::variable_studio::studio_of(sizes).expect("a Variable Studio");
    let rows: Vec<(&str, &str, f64, &str)> = studio
        .variables
        .iter()
        .map(|r| {
            (
                r.var.name.as_str(),
                r.var.expr.as_str(),
                r.var.value,
                r.var.description.as_str(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("thick", "2 mm", 2.0, "Stock"),
            ("wide", "#thick*3", 6.0, "")
        ]
    );
    // The plank's depth is the formula, at the value the studio gives it.
    got.whole("Plank");
    let FeatureKind::Extrude(plank) = &got.feature("Plank").kind else {
        panic!("Plank is an extrude");
    };
    assert_eq!(
        (plank.depth_expr.as_str(), plank.depth),
        ("#wide + #thick", 8.0)
    );
}

#[test]
fn an_ellipse_comes_with_its_axis_dimensions() {
    use cadrs_sketch::{CurveKind, DimensionKind};
    let got = imported();
    got.whole("Sketch oval");
    got.whole("Oval");
    let FeatureKind::Sketch(s) = &got.feature("Sketch oval").kind else {
        panic!("a sketch");
    };
    let g = &s.geometry;
    let (curve, center, major, minor) = g
        .curves
        .iter()
        .find_map(|(id, c)| match c.kind {
            CurveKind::Ellipse {
                center,
                major,
                minor,
            } => Some((id, center, major, minor)),
            _ => None,
        })
        .expect("an ellipse");
    let (c, m) = (g.points[center].pos, g.points[major].pos);
    assert!(
        (c.x - 760.0).abs() < 1e-6 && (c.y - 10.0).abs() < 1e-6,
        "{c:?}"
    );
    assert!(
        (m.x - 764.8).abs() < 1e-6 && (m.y - 16.4).abs() < 1e-6,
        "the end of its major axis: {m:?}"
    );
    assert!((minor - 3.0).abs() < 1e-9, "{minor}");
    let mut axes: Vec<(bool, f64)> = g
        .dimensions
        .iter()
        .filter_map(|(_, d)| match d.kind {
            DimensionKind::EllipseRadius { curve: on, major } if on == curve => {
                Some((major, d.value))
            }
            _ => None,
        })
        .collect();
    axes.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert!(
        matches!(axes[..], [(false, across), (true, along)]
            if (across - 6.0).abs() < 1e-9 && (along - 16.0).abs() < 1e-9),
        "{axes:?}"
    );
}

#[test]
fn a_line_along_a_silhouette_follows_the_face() {
    use cadrs_sketch::constraint::ConstraintOf;
    use cadrs_sketch::{CurveKind, Link};
    let got = imported();
    got.whole("Sketch silhouette");
    let FeatureKind::Sketch(s) = &got.feature("Sketch silhouette").kind else {
        panic!("a sketch");
    };
    let g = &s.geometry;
    // The silhouette is in the sketch, linked to the Post's side.
    let post = got.feature("Post").id.0;
    assert!(
        g.constraints.values().any(|c| matches!(
            c,
            ConstraintOf::Use(_, Link::Silhouette { feature, .. }) if *feature == post
        )),
        "{:?}",
        g.constraints.values().collect::<Vec<_>>()
    );
    // The line lies on it, as long as it was drawn.
    let upright = g
        .curves
        .values()
        .filter(|c| !c.construction)
        .find_map(|c| match c.kind {
            CurveKind::Line { a, b } => {
                let (a, b) = (g.points[a].pos, g.points[b].pos);
                ((a.x - b.x).abs() < 1e-6).then_some((a, b))
            }
            _ => None,
        })
        .expect("the upright line");
    let (low, high) = (upright.0.y.min(upright.1.y), upright.0.y.max(upright.1.y));
    assert!(
        (upright.0.x.abs() - 65.0).abs() < 1e-6
            && (low - 4.0).abs() < 1e-6
            && (high - 12.0).abs() < 1e-6,
        "{upright:?}"
    );
}

#[test]
fn extrude_ends_at_a_vertex() {
    let got = imported();
    let FeatureKind::Extrude(post) = &got.feature("Post").kind else {
        panic!("Post is an extrude");
    };
    assert_eq!(post.end, EndType::UpToVertex);
    got.whole("Post");
    // A start offset up to a vertex is a blind one to its height, said so.
    let FeatureKind::Extrude(raised) = &got.feature("Raised").kind else {
        panic!("Raised is an extrude");
    };
    assert_eq!(raised.start_offset.as_ref().map(|o| o.value), Some(20.0));
}

#[test]
fn enclose_makes_the_solid_its_surfaces_close() {
    let got = imported();
    got.whole("Enclosed");
    let FeatureKind::Enclose(x) = &got.feature("Enclosed").kind else {
        panic!("Enclosed is an Enclose");
    };
    assert_eq!(x.parts.len(), 3, "the tube, the floor and the lid");
    assert!(!x.keep_tools);
    // The surfaces are used up: only solids are left.
    assert!(
        got.build
            .parts
            .iter()
            .all(|p| p.kind == cadrs_core::PartKind::Solid)
    );
}

#[test]
fn a_fillet_keeps_its_section_and_measurement() {
    use cadrs_core::applied::{FilletControl, FilletMeasurement};
    let got = imported();
    let fillet = |name: &str| {
        got.whole(name);
        match &got.feature(name).kind {
            FeatureKind::Fillet(x) => x.clone(),
            other => panic!("{name} is a fillet, not {other:?}"),
        }
    };
    // A conic's or curvature's radius is its own (4 mm), not the circular one's (2 mm).
    let x = fillet("Curvature");
    assert_eq!(
        (x.control, x.size, x.magnitude),
        (FilletControl::Curvature, 4.0, 0.5)
    );
    let x = fillet("Conic");
    assert_eq!((x.control, x.size, x.rho), (FilletControl::Conic, 4.0, 0.6));
    let x = fillet("By width");
    assert_eq!(
        (x.control, x.measurement, x.size),
        (FilletControl::Distance, FilletMeasurement::Width, 3.0)
    );
}

#[test]
fn an_edge_between_a_cap_and_a_side_is_found_on_joined_parts() {
    let got = imported();
    got.whole("Between plate and wedge");
    let FeatureKind::Fillet(x) = &got.feature("Between plate and wedge").kind else {
        panic!("a fillet");
    };
    assert_eq!(x.entities.len(), 1, "the one edge: {:?}", x.entities);
}

#[test]
fn a_rotation_about_an_edge_turns_the_way_onshape_s_did() {
    let got = imported();
    got.whole("Turned");
    lies(&got, 13, [520.0, 0.0, 0.0, 530.0, 20.0, 5.0]);
}

/// The `n`th solid lies in Onshape's box (low corner, then high).
fn lies(got: &Imported, n: usize, onshape: [f64; 6]) {
    let part = got
        .build
        .parts
        .iter()
        .filter(|p| p.kind == cadrs_core::PartKind::Solid)
        .nth(n)
        .expect("the part");
    let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
    for v in &part.solid.vertices {
        for k in 0..3 {
            low[k] = low[k].min(v.point[k]);
            high[k] = high[k].max(v.point[k]);
        }
    }
    for (ours, onshape) in low.iter().chain(&high).zip(onshape) {
        assert!(
            (ours - onshape).abs() < 1e-6,
            "{}: it lies from {low:?} to {high:?}",
            ONSHAPE[n].0
        );
    }
}

#[test]
fn a_thickened_surface_grows_to_the_side_onshape_s_did() {
    let got = imported();
    for name in ["Shade", "Fin a", "Fin b"] {
        got.whole(name);
    }
    lies(&got, 14, [600.0, 0.0, 0.0, 620.0, 20.0, 10.0]);
    lies(&got, 15, [650.0, -1.0, 0.0, 670.0, 0.0, 10.0]);
    lies(&got, 16, [650.0, 10.0, 0.0, 670.0, 11.0, 10.0]);
}

#[test]
fn full_round_pattern_and_loft_come_whole() {
    let got = imported();
    for name in ["Round", "Pegs", "Pyramid"] {
        got.whole(name);
    }
    let FeatureKind::Fillet(round) = &got.feature("Round").kind else {
        panic!("Round is a fillet");
    };
    assert!(format!("{round:?}").contains("FullRound"), "{round:?}");
    let FeatureKind::Loft(loft) = &got.feature("Pyramid").kind else {
        panic!("Pyramid is a loft");
    };
    assert!(
        matches!(
            loft.profiles.last(),
            Some(cadrs_core::advanced::LoftProfile::SketchPoint { .. })
        ),
        "its last profile is the point: {:?}",
        loft.profiles
    );
}
