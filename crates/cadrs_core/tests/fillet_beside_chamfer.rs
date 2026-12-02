//! Issue #410: a block (150 × 75 × 50) with both end faces chamfered by 10 mm, then one fillet
//! of 10 mm of the long top edge and of the two short edges at its ends that lie between the
//! chamfers. The fixture is the reporter's document
//! (`tests/fixtures/issue410_fillet_beside_chamfer.ron`). At each end two rounds meet that
//! share no face; the long one ended in a flat face across the corner. The kernel's own test
//! has the other radii and checks the volume from the geometry (`cadrs_kernel`'s
//! `tests/issue_reports.rs`).

use cadrs_kernel::SurfaceKind;

#[test]
fn a_long_fillet_and_the_fillets_between_the_end_chamfers_meet_cleanly() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/issue410_fillet_beside_chamfer.ron"
    );
    let doc = cadrs_core::Store::load_path(std::path::Path::new(path))
        .unwrap()
        .document;
    let studio = doc
        .elements
        .iter()
        .find(|e| !e.features().is_empty())
        .unwrap();
    let features = studio.active_features();
    assert_eq!(features.last().unwrap().name, "Fillet 1");
    let before = cadrs_core::rebuild::build(&features[..features.len() - 1]);
    let after = cadrs_core::rebuild::build(&features);
    assert!(after.errors.is_empty(), "{:?}", after.errors);
    assert_eq!((before.parts.len(), after.parts.len()), (1, 1));

    // The chamfered block's fourteen flat faces and the three rounds: no patch and no flat
    // face in the corners where the rounds meet.
    let solid = &after.parts[0].solid;
    let count = |kind| solid.faces.iter().filter(|f| f.kind == Some(kind)).count();
    assert_eq!(
        (
            count(SurfaceKind::Plane),
            count(SurfaceKind::Cylinder),
            solid.faces.len()
        ),
        (14, 3, 17)
    );
    // What the three rounds take off: each alone (2828.503257 the long one, 98.451589 each
    // short one: the kernel's own figures for one edge filleted, not derived here) less what a
    // short one and the long one both take (19.689948 an end, the integral the kernel's test
    // `fillets_with_no_face_in_common_meet_where_they_cross` works out).
    let volume = |b: &cadrs_core::rebuild::Build| b.parts[0].mass.as_ref().unwrap().volume;
    let removed = volume(&before) - volume(&after);
    let want = 2828.503257 + 2.0 * (98.451589 - 19.689948);
    assert!(
        (removed - want).abs() < 0.02,
        "the fillet removes {removed}, expected {want}"
    );
}
