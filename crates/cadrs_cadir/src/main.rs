//! `cadrs-cadir <file>…`: imports each file's design history through cadmpeg and prints what
//! became of each feature, and whether the history builds the saved body.

fn main() {
    let mut files = 0;
    let mut builds = 0;
    let (mut built, mut total) = (0, 0);
    for path in std::env::args().skip(1) {
        files += 1;
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        match cadrs_cadir::import(&path, &bytes) {
            Ok(i) => {
                print!("{}", i.report.text());
                built += i
                    .report
                    .count(|o| !matches!(o, cadrs_cadir::Outcome::Skipped(_)));
                total += i.report.rows.len();
                if i.report.matches() {
                    builds += 1;
                }
            }
            Err(e) => println!("{path}: {e}"),
        }
    }
    println!(
        "{builds} of {files} files: the history builds the part; {built} of {total} features built"
    );
}
