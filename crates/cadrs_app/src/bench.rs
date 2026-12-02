//! The app's side of `tools/benchmark` (issue 400): a script command that opens an assembly of
//! any size ([`cadrs_core::samples::bench`]) and says how long the things the app does with a
//! document take at that size, before a frame is drawn.
//!
//! `bench-assembly <instances> [kinds=<1…6>] [nest=<instances per module>] [holes=<0…15>]
//! [mates=chain:<length>|loops]` opens the document on its assembly (`holes`: small holes
//! through every part, for parts of hundreds to thousands of triangles; `mates`: revolute
//! mates between neighbouring instances, in chains or in closed loops of four). `bench-times`, with the same arguments, opens nothing and prints a line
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
//! instead ([`studio`]); `bench-edit` then changes its first plate's thickness, as an edit of
//! a dimension does ([`edit`]): the rebuild that follows is the frames' to measure.
//!
//! `bench-made <when>` prints what the open scene costs at that moment ([`made`]).
//!
//! `bench-array <n> [flexible]`, with an Assembly tab open, adds a tab of `n` instances of
//! that assembly ([`array`]): a rig set up once (a robot, with its mates) placed many times,
//! each instance rigid, or flexible so it is posed by itself. One undo step.
//!
//! `bench-export <file> <arguments of bench-assembly>` writes the document as a `.cadrs`
//! file instead of opening it ([`export`]): one to open by hand (`cadrs <file>`, or dropped
//! on the documents page) and try the same assembly oneself.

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
            Some(("holes", v)) => spec.holes = number(v)?.min(bench::HOLES_MOST),
            Some(("mates", v)) => {
                spec.mates = match v.split_once(':') {
                    Some(("chain", n)) => bench::Mates::Chains(number(n)?.max(2)),
                    None if v == "loops" => bench::Mates::Loops,
                    None if v == "none" => bench::Mates::None,
                    _ => return Err(format!("{word:?}: chain:<length>, loops or none")),
                }
            }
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
    // (As the store and a package write it: `cadrs_core::store::pretty_config`.)
    let text = ron::ser::to_string_pretty(&doc, cadrs_core::store::pretty_config(&doc, 0));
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

/// `bench-array <n> [flexible]`: a new Assembly tab, right of the open one, with `n`
/// instances of the open assembly in a square grid a quarter more than its size apart, and
/// opens it. `flexible`: each instance flexible (its mates act in the new tab, so each is
/// posed by itself); otherwise rigid (it moves as one, as its own tab has it). The instances
/// are of the assembly, not copies: a change to it shows in every one. One undo step.
pub fn array(world: &mut World, args: &str) -> Result<(), String> {
    use cadrs_core::assembly::{Instance, InstanceId, InstanceSource, Pose};
    use cadrs_core::commands::{AddElement, NewElementKind};
    let mut words = args.split_whitespace();
    let n: usize = words
        .next()
        .ok_or("how many instances?")?
        .replace('_', "")
        .parse()
        .map_err(|e| format!("{e}"))?;
    let flexible = match words.next() {
        None => false,
        Some("flexible") => true,
        Some(other) => return Err(format!("{other:?}: flexible, or nothing")),
    };
    let doc = world
        .get_resource::<crate::ActiveDocument>()
        .ok_or("no document is open")?;
    let source = doc
        .active_element()
        .filter(|e| e.assembly_model().is_some())
        .ok_or("open the Assembly tab to place")?;
    // Its size as shown, for how far apart its instances stand.
    let cache = world.resource::<crate::parts::PartCache>();
    let reach = cache
        .shown_bounds()
        .filter(|_| cache.assembly == Some(source.id))
        .map_or(1000.0, |(lo, hi)| (hi[0] - lo[0]).max(hi[1] - lo[1]));
    let pitch = (reach * 1.25).max(10.0);
    let side = (n as f64).sqrt().ceil().max(1.0) as usize;
    let id = cadrs_core::ElementId::new();
    let mut commands: Vec<Box<dyn cadrs_core::Command>> = vec![Box::new(AddElement {
        id,
        kind: NewElementKind::Assembly,
        name: Some(format!("{n} × {}", source.name)),
        after: Some(source.id),
    })];
    for i in 0..n {
        let mut instance = Instance::new(
            InstanceId::new(),
            InstanceSource::Assembly { element: source.id },
            Pose::translation([(i % side) as f64 * pitch, (i / side) as f64 * pitch, 0.0]),
        );
        instance.flexible = flexible;
        commands.push(Box::new(cadrs_core::assembly::commands::InsertInstance {
            element: id,
            instance,
        }));
    }
    let batch = cadrs_core::command::Batch {
        label: format!("Place {n} instances"),
        scope: cadrs_core::command::Scope::Whole,
        commands,
    };
    let mut doc = world.resource_mut::<crate::ActiveDocument>();
    doc.execute(&batch).map_err(|e| e.to_string())?;
    doc.active = Some(id);
    println!("bench array: {n} instances");
    Ok(())
}

/// `bench-export <file> …`: the benchmark's document (`…` as `bench-assembly` takes it) as a
/// `.cadrs` file, as Export writes one.
pub fn export(world: &mut World, args: &str) -> Result<(), String> {
    let (path, spec) = args
        .trim()
        .split_once(char::is_whitespace)
        .ok_or("a file, then the assembly: bench-export <file> <instances> …")?;
    let spec = parse(spec)?;
    let doc = bench::document(spec);
    let store = &world
        .get_resource::<crate::DocumentStore>()
        .ok_or("no document store")?
        .0;
    let meta = cadrs_core::DocumentMeta::new("benchmark", 0);
    let path = std::path::Path::new(path);
    if cadrs_fs::exists(path) {
        cadrs_fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    cadrs_core::native::export(path, &doc, &meta, store)?;
    println!("bench exported: {}", path.display());
    Ok(())
}

/// `bench-made <when>`: how many of an assembly's placements have been made into solids of
/// their own so far ([`cadrs_core::parts::PLACEMENTS_MADE`]): looking at an assembly should
/// make few, the ones under the pointer and the ones touched.
///
/// Also: the memory held now; how many parts are drawn in batches
/// ([`crate::part_batches`]), how many triangles the view draws of them and how much the
/// batches hold in GPU buffers; and how many mates don't hold.
pub fn made(world: &mut World, when: &str) {
    let n = cadrs_core::parts::PLACEMENTS_MADE.load(std::sync::atomic::Ordering::Relaxed);
    info!("bench made {when}: {n} parts");
    println!("bench made {when}: {n} parts");
    // The memory held now (Linux: the resident pages of `/proc/self/statm`), where the peak
    // the benchmark reports for the whole run doesn't say when.
    if let Some(mb) = resident_mb() {
        println!("bench memory {when}: {mb:.0} MB");
    }
    let view = crate::part_batches::main_view(world);
    if let Some(batches) = world.get_resource::<crate::part_batches::PartBatches>() {
        println!("bench batched {when}: {} parts", batches.held());
        println!(
            "bench buffers {when}: {:.1} MB",
            batches.gpu_bytes() as f64 / 1e6
        );
        if let Some(view) = view {
            let scene = batches.scene();
            let draws = scene.draws(&view, batches.setting(), batches.coarser());
            println!("bench drawn {when}: {} triangles", scene.triangles(&draws));
        }
    }
    if let Some(e) = world.get_resource::<crate::assembly::mates_list::MateErrors>() {
        println!("bench unsatisfied {when}: {} mates", e.unsatisfied.len());
    }
}

/// `bench-edit`: changes the first variable of the open Part Studio (a plate's thickness, in
/// [`studio`]'s) by a millimetre, as one undo step: an edit of a dimension, whose rebuild the
/// frames after it measure.
pub fn edit(world: &mut World) -> Result<(), String> {
    use cadrs_core::document::FeatureKind;
    let doc = world
        .get_resource::<crate::ActiveDocument>()
        .ok_or("no document is open")?;
    let el = doc.active_element().ok_or("no tab is open")?;
    let feature = el
        .features()
        .iter()
        .find(|f| matches!(f.kind, FeatureKind::Variable(_)))
        .ok_or("the Part Studio has no variable")?;
    let name = feature.name.trim_start_matches('#').to_string();
    let mut changed = feature.clone();
    changed.kind = FeatureKind::Variable(cadrs_core::variables::VariableFeature::length(
        &name,
        &format!("{} mm", cadrs_core::samples::scale::THICKNESS + 1.0),
    ));
    let cmd = cadrs_core::commands::ReplaceFeature {
        element: el.id,
        feature: changed,
        label: "Edit thickness".into(),
    };
    if crate::assembly::run(world, &cmd) {
        Ok(())
    } else {
        Err("the edit failed".into())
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
                kinds: 2,
                nest: 1000,
                ..Spec::flat(1_000_000)
            })
        );
        assert_eq!(
            parse("500 holes=8 mates=chain:10"),
            Ok(Spec {
                holes: 8,
                mates: bench::Mates::Chains(10),
                ..Spec::flat(500)
            })
        );
        assert_eq!(
            parse("9 mates=loops").map(|s| s.mates),
            Ok(bench::Mates::Loops)
        );
        assert_eq!(parse("9 holes=99").map(|s| s.holes), Ok(bench::HOLES_MOST));
        assert!(parse("9 mates=ropes").is_err());
        assert!(parse("kinds=2").is_err());
        assert!(parse("10 speed=3").is_err());
    }
}
