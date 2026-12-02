//! `cadrs-freecad <file.FCStd>…`: imports each FreeCAD document with its history and prints
//! what became of each object, and whether the history builds what FreeCAD stored.

fn main() {
    let mut files = 0;
    let mut builds = 0;
    let (mut built, mut standing, mut total) = (0, 0, 0);
    for path in std::env::args().skip(1) {
        files += 1;
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        match cadrs_freecad::import(&path, &bytes) {
            Ok(i) => {
                print!("{}", i.report.text());
                built += i.report.count(|o| {
                    matches!(
                        o,
                        cadrs_freecad::Outcome::Built | cadrs_freecad::Outcome::Partial(_)
                    )
                });
                standing += i
                    .report
                    .count(|o| matches!(o, cadrs_freecad::Outcome::Failed(_)));
                total += i.report.rows.len();
                if i.report.matches() {
                    builds += 1;
                }
            }
            Err(e) => println!("{path}: {e}"),
        }
    }
    println!(
        "{builds} of {files} files: the history builds the design; {built} of {total} objects translated, {standing} standing in as FreeCAD's shape"
    );
}
