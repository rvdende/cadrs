//! The app's side of `tools/benchmark` (issue 400): a script command that opens an assembly of
//! any size ([`cadrs_core::samples::bench`]) and says how long the things the app does with a
//! document take at that size, before a frame is drawn.
//!
//! `bench-assembly <instances> [kinds=<1…6>] [nest=<instances per module>]` opens the document
//! on its assembly. `bench-times`, with the same arguments, opens nothing and prints a line
//! `bench <what>: <ms> ms` (and logs it) for each of:
//!
//! - **build**: making the document;
//! - **occurrences**: flattening the assembly into the parts it shows, as every view of it does;
//! - **clone**: a copy of the document, which an undo step keeps two of;
//! - **save**: writing the document as it is stored (pretty RON), and its size as `save size`;
//! - **load**: reading it back.
//!
//! The frames after that are the scenario's to measure (`MeasureStart`/`MeasureEnd`).
//!
//! `bench-studio <parts> [holes=<n>]` opens a Part Studio of that many plates with holes
//! instead ([`studio`]).

use bevy::prelude::*;
use cadrs_core::samples::bench::{self, Spec};

/// `bench-assembly`'s arguments.
pub fn parse(args: &str) -> Result<Spec, String> {
    let mut spec = Spec::flat(0);
    let mut count = None;
    for word in args.split_whitespace() {
        let number = |v: &str| {
            v.replace('_', "")
                .parse::<usize>()
                .map_err(|e| format!("{word:?}: {e}"))
        };
        match word.split_once('=') {
            Some(("kinds", v)) => spec.kinds = number(v)?.clamp(1, bench::KINDS),
            Some(("nest", v)) => spec.nest = number(v)?,
            Some((key, _)) => return Err(format!("unknown argument {key:?}")),
            None => count = Some(number(word)?),
        }
    }
    spec.instances = count.ok_or("how many instances?")?;
    Ok(spec)
}

fn report(what: &str, since: web_time::Instant) {
    let ms = since.elapsed().as_secs_f64() * 1000.0;
    info!("bench {what}: {ms:.2} ms");
    println!("bench {what}: {ms:.2} ms");
}

/// `bench-times`: how long the document's own operations take at this size (nothing is
/// opened, so a scenario can time the opening by itself afterwards).
pub fn times(spec: Spec) {
    let t = web_time::Instant::now();
    let doc = bench::document(spec);
    report("build", t);

    if let Some(asm) = doc.element(bench::ASSEMBLY).map(|e| &e.assembly) {
        let t = web_time::Instant::now();
        let shown = cadrs_core::assembly::structure::occurrences(&doc, asm);
        report("occurrences", t);
        println!("bench shown: {} parts", shown.len());
    }

    let t = web_time::Instant::now();
    let copy = doc.clone();
    report("clone", t);
    drop(copy);

    let t = web_time::Instant::now();
    let text = ron::ser::to_string_pretty(&doc, ron::ser::PrettyConfig::default());
    report("save", t);
    if let Ok(text) = text {
        println!("bench save size: {:.1} MB", text.len() as f64 / 1e6);
        let t = web_time::Instant::now();
        let back = ron::from_str::<cadrs_core::Document>(&text);
        report("load", t);
        if let Err(e) = back {
            warn!("bench: the document doesn't read back: {e}");
        }
    }
}

/// `bench-assembly`: opens the benchmark's assembly, on its Assembly tab.
pub fn assembly(world: &mut World, spec: Spec) {
    let mut active = crate::ActiveDocument::new(bench::document(spec));
    active.active = Some(bench::ASSEMBLY);
    world.insert_resource(active);
}

/// `bench-made <when>`: how many of an assembly's placements have been made into solids of
/// their own so far ([`cadrs_core::parts::PLACEMENTS_MADE`]): looking at an assembly should
/// make few, the ones under the pointer and the ones touched.
pub fn made(when: &str) {
    let n = cadrs_core::parts::PLACEMENTS_MADE.load(std::sync::atomic::Ordering::Relaxed);
    info!("bench made {when}: {n} parts");
    println!("bench made {when}: {n} parts");
    // The memory held now (Linux: the resident pages of `/proc/self/statm`), where the peak
    // the benchmark reports for the whole run doesn't say when.
    if let Some(mb) = resident_mb() {
        println!("bench memory {when}: {mb:.0} MB");
    }
}

/// The memory the process holds now, in MB, where the system says (Linux).
fn resident_mb() -> Option<f64> {
    let statm = cadrs_fs::read_to_string(std::path::Path::new("/proc/self/statm")).ok()?;
    let pages: f64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096.0 / 1e6)
}

/// `bench-studio <parts> [holes=<n>]`: opens a Part Studio of that many plates, each with `holes`
/// pockets ([`cadrs_core::samples::scale::studio_features`]: 3 + 2 per hole features a plate).
/// The rebuild is the frames' to measure: the document is open when it has finished.
pub fn studio(world: &mut World, args: &str) -> Result<(), String> {
    let (mut parts, mut holes) = (None, 4usize);
    for word in args.split_whitespace() {
        let number = |v: &str| {
            v.replace('_', "")
                .parse::<usize>()
                .map_err(|e| format!("{word:?}: {e}"))
        };
        match word.split_once('=') {
            Some(("holes", v)) => holes = number(v)?,
            Some((key, _)) => return Err(format!("unknown argument {key:?}")),
            None => parts = Some(number(word)?),
        }
    }
    let parts = parts.ok_or("how many parts?")?;
    let t = web_time::Instant::now();
    let mut doc = cadrs_core::Document::empty(format!("Benchmark ({parts} parts)"));
    let mut studio = cadrs_core::document::Element::part_studio("Plates");
    if let cadrs_core::document::ElementKind::PartStudio { features, .. } = &mut studio.kind {
        *features = cadrs_core::samples::scale::studio_features(parts, holes);
        println!("bench shown: {parts} parts");
        println!("bench features: {} features", features.len());
    }
    doc.elements.push(studio);
    report("build", t);
    let t = web_time::Instant::now();
    world.insert_resource(crate::ActiveDocument::new(doc));
    report("open", t);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_are_a_count_and_options() {
        assert_eq!(parse("1000"), Ok(Spec::flat(1000)));
        assert_eq!(
            parse("1_000_000 kinds=2 nest=1000"),
            Ok(Spec {
                instances: 1_000_000,
                kinds: 2,
                nest: 1000
            })
        );
        assert!(parse("kinds=2").is_err());
        assert!(parse("10 speed=3").is_err());
    }
}
