//! Runs a FeatureScript file and prints what it returned and the bodies it left:
//! `cargo run -r -p cadrs_featurescript --example fs -- part.fs [--topology] [--step out.step]`.

use cadrs_kernel::Kernel;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: fs <file.fs> [--topology] [--step <out.step>]");
        std::process::exit(2);
    };
    let source = std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(2);
    });
    // The interpreter recurses with the script.
    let run = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || run(&source, &args))
        .unwrap()
        .join();
    if run.is_err() {
        std::process::exit(1);
    }
}

fn run(source: &str, args: &[String]) {
    let out = match cadrs_featurescript::run(source) {
        Ok(out) => out,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for line in &out.interp.output {
        println!("{line}");
    }
    println!("{}", out.value);
    let k = &out.interp.context.kernel;
    let bodies = out.interp.context.bodies_left();
    for (i, b) in bodies.iter().enumerate() {
        let Ok(m) = k.mass_properties(*b) else {
            continue;
        };
        let (faces, edges) = (
            k.faces(*b).unwrap_or_default(),
            k.edges(*b).unwrap_or_default(),
        );
        println!(
            "body {i}: volume {:.9} mm³, area {:.9} mm², {} faces, {} edges",
            m.volume,
            m.surface_area,
            faces.len(),
            edges.len()
        );
        if args.iter().any(|a| a == "--loops")
            && let Ok(body) = k.get(*b)
        {
            for (i, f) in body
                .faces()
                .iter()
                .enumerate()
                .filter(|(_, f)| f.loops.len() > 1)
            {
                println!("  face {i} has {} loops", f.loops.len());
            }
            println!(
                "  {} shells, {} solids",
                body.shells().len(),
                body.solids().len()
            );
        }
        if args.iter().any(|a| a == "--topology") {
            for f in &faces {
                println!(
                    "  face {} {:?} area {:.6} at ({:.4}, {:.4}, {:.4})",
                    f.id.0, f.kind, f.area, f.center.x, f.center.y, f.center.z
                );
            }
            for e in &edges {
                println!(
                    "  edge {} {:?} length {:.6} ({:.4}, {:.4}, {:.4}) to ({:.4}, {:.4}, {:.4}) faces {:?}",
                    e.id.0,
                    e.curve,
                    e.length,
                    e.start.x,
                    e.start.y,
                    e.start.z,
                    e.end.x,
                    e.end.y,
                    e.end.z,
                    e.faces.map(|f| f.map(|f| f.0))
                );
            }
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--step")
        && let Some(path) = args.get(i + 1)
    {
        match k.export_step(&bodies) {
            Ok(step) => std::fs::write(path, step).unwrap(),
            Err(e) => eprintln!("STEP: {e}"),
        }
    }
}
