//! The plane reference a byte range of a stream holds (the sketch scan's): `sw_planeref <file>
//! <stream> <from> <to> <plane ids,…>`.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&a[1]).unwrap()).unwrap();
    let s = doc.streams.get(&a[2]).expect("no such stream");
    let (from, to): (usize, usize) = (a[3].parse().unwrap(), a[4].parse().unwrap());
    let ids: Vec<u32> = a[5].split(',').map(|x| x.parse().unwrap()).collect();
    println!(
        "{:?}",
        cadrs_sldprt::sketch_scan::scan_plane_ref(&s[from..to.min(s.len())], &ids)
    );
}
