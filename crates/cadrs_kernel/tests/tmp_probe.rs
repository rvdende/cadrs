//! Temporary: writes an SMLib model to STEP for an outside check (removed after).
use crate::smlib_common::*;

#[test]
#[ignore]
fn probe() {
    let file = std::env::var("PROBE_FILE").unwrap();
    let out = std::env::var("PROBE_OUT").unwrap();
    let m = model("fillets", &file).unwrap();
    std::fs::write(
        &out,
        cadrs_kernel::native::step::write("part", &[(&m.body, "part")], &[]),
    )
    .unwrap();
    let ranges: Vec<(usize, usize)> = std::env::var("PROBE_RANGES")
        .unwrap_or_default()
        .split(',')
        .filter(|x| !x.is_empty())
        .map(|x| {
            let (a, b) = x.split_once('-').unwrap();
            (a.parse().unwrap(), b.parse().unwrap())
        })
        .collect();
    let include = std::env::var("PROBE_INCLUDE").is_ok_and(|x| x == "true");
    let pts = edge_points(&m, &ranges, include);
    let txt: String = pts
        .iter()
        .map(|p| format!("{} {} {}\n", p.x, p.y, p.z))
        .collect();
    std::fs::write(format!("{out}.mids"), txt).unwrap();
    eprintln!(
        "wrote {out}: {} faces, {} edges",
        m.body.faces.len(),
        m.body.edges.len()
    );
}
