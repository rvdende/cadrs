//! Lists the streams of the OLE compound file inside a part's `OleItems`.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let item = doc.streams.get("OleItems").unwrap();
    let at = cadrs_sldprt::container::find_bytes_at(
        item,
        &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1],
    )
    .unwrap();
    match cadrs_sldprt::container::Streams::read(&item[at..]) {
        Ok(ole) => {
            for (k, v) in &ole.streams {
                println!("{k:?} {} bytes {:02x?}", v.len(), &v[..v.len().min(8)]);
            }
        }
        Err(e) => println!("OLE at {at}: {e}"),
    }
}
