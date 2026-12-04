//! `faces_at <file.ron> <step> [part]`: each face of the parts after that step, with its kind,
//! area, loops and box (to compare with Onshape's bodydetails at that rollback).
use cadrs_core::document::Feature;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a dumped feature list");
    let n: usize = args.next().and_then(|s| s.parse().ok()).expect("a step");
    let only: Option<usize> = args.next().and_then(|s| s.parse().ok());
    let text = std::fs::read_to_string(&path).expect("readable");
    let features: Vec<Feature> = ron::from_str(&text).expect("a feature list");
    let b = cadrs_core::rebuild::build(&features[..n]);
    for (i, p) in b.parts.iter().enumerate() {
        if only.is_some_and(|o| o != i) {
            continue;
        }
        let total: f64 = p.solid.faces.iter().filter_map(|f| f.area).sum();
        println!("part {i}: {} faces, area {total:.1}", p.solid.faces.len());
        for f in &p.solid.faces {
            let pts = || f.loops.iter().flatten();
            let lo: Vec<f64> = (0..3)
                .map(|k| pts().map(|q| q[k]).fold(f64::MAX, f64::min))
                .collect();
            let hi: Vec<f64> = (0..3)
                .map(|k| pts().map(|q| q[k]).fold(f64::MIN, f64::max))
                .collect();
            println!(
                "  {:?} {:>8.1} loops {} {:.1?} {:.1?}",
                f.kind,
                f.area.unwrap_or(f64::NAN),
                f.loops.len(),
                lo,
                hi
            );
        }
    }
}
