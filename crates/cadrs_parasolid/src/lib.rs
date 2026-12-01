//! Reads Parasolid transmit files: text (`.x_t`), binary (`.x_b`) and the partitions SolidWorks
//! embeds in its documents, and writes their bodies as STEP.
//!
//! Field layouts follow the public *Parasolid XT Format Reference*, with the corrections found
//! by *SLDPRT format research* (blussyya, CC BY-SA 4.0) and its Apache-2.0 reference reader
//! (solidworks-converters, `src/parasolid/`); see `NOTICE`.

pub mod appearance;
pub mod deltas;
pub mod fit;
pub mod geom;
pub mod model;
mod par;
pub mod resolve;
pub mod step;
pub mod xt;

pub use appearance::{Appearances, BodyLook, FaceLook};
pub use deltas::partition_at_mark;
pub use xt::{Node, Value, XtFile, parse};

/// What [`transmit_to_step`] makes.
#[derive(Debug, Clone, Default)]
pub struct StepOut {
    /// The STEP file (AP214, lengths in millimetres).
    pub step: String,
    /// Solid bodies written.
    pub bodies: usize,
    /// Each body's name, when the file gives one (else empty).
    pub names: Vec<String>,
    /// What was approximated or left out, for the import report.
    pub notes: Vec<String>,
}

/// Whether `bytes` look like Parasolid transmit data: a text or binary transmit file (with or
/// without its header) or a partition SolidWorks embeds.
pub fn is_transmit(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let has = |pat: &[u8]| head.windows(pat.len()).any(|w| w == pat);
    has(b"**PARASOLID")
        || has(b"**END_OF_HEADER")
        || bytes.starts_with(b"PS\0\0")
        || (has(b"TRANSMIT FILE") && (bytes.starts_with(b"T") || bytes.starts_with(b"B")))
}

/// Reads any transmit data (`.x_t`, `.x_b` or a SolidWorks partition) and writes its solid
/// bodies (hidden ones left out) as exact STEP.
pub fn transmit_to_step(bytes: &[u8]) -> Result<StepOut, String> {
    transmit_to_step_with(bytes, false)
}

/// [`transmit_to_step`], with the bodies SolidWorks hides (BODY_IN_LIGHTWEIGHT_PERM = 0: an
/// imported body a later feature used up) written too when `include_hidden`.
pub fn transmit_to_step_with(bytes: &[u8], include_hidden: bool) -> Result<StepOut, String> {
    let file = parse(bytes)?;
    files_to_step(std::slice::from_ref(&file), "part", include_hidden)
}

/// Several pieces of transmit data (a SolidWorks partition and the bodies stored beside it in
/// `LocalBodies`) written as one STEP file; hidden bodies left out of each.
pub fn transmits_to_step(parts: &[&[u8]]) -> Result<StepOut, String> {
    let files = parts
        .iter()
        .map(|b| parse(b))
        .collect::<Result<Vec<_>, _>>()?;
    files_to_step(&files, "part", false)
}

/// [`transmit_to_step`] of a file already read.
pub fn file_to_step(file: &XtFile, name: &str) -> Result<StepOut, String> {
    files_to_step(std::slice::from_ref(file), name, false)
}

fn files_to_step(files: &[XtFile], name: &str, include_hidden: bool) -> Result<StepOut, String> {
    let mut resolved = Vec::new();
    let mut hidden_count = 0;
    let mut report = resolve::Report::default();
    for file in files {
        let hidden = if include_hidden {
            Default::default()
        } else {
            model::hidden_bodies(file)
        };
        hidden_count += hidden.len();
        let m = model::build(file, &hidden)?;
        let r = resolve::resolve(m, FIT_TOLERANCE)?;
        report.fitted_curves += r.report.fitted_curves;
        report.fitted_surfaces += r.report.fitted_surfaces;
        if r.report.max_error > report.max_error {
            report.max_error = r.report.max_error;
            report.worst = r.report.worst.clone();
        }
        report.tolerant_edges += r.report.tolerant_edges;
        report.max_edge_tolerance = report.max_edge_tolerance.max(r.report.max_edge_tolerance);
        report.chart_edges += r.report.chart_edges;
        resolved.push(r);
    }
    let (step, names) = step::write_many(&resolved, name)?;
    let bodies = names.len();
    let mut notes = Vec::new();
    if hidden_count > 0 {
        notes.push(format!("{hidden_count} hidden bodies left out"));
    }
    if report.chart_edges > 0 {
        notes.push(format!(
            "{} intersection edges written through Parasolid's chart points (approximate)",
            report.chart_edges
        ));
    }
    if report.fitted_curves > 0 || report.fitted_surfaces > 0 {
        notes.push(format!(
            "{} curves and {} surfaces fitted as B-splines, within {:.1e} mm (worst: {})",
            report.fitted_curves,
            report.fitted_surfaces,
            report.max_error * 1000.0,
            report.worst
        ));
    }
    if report.tolerant_edges > 0 {
        notes.push(format!(
            "{} tolerant edges written along one face's curve (model tolerance up to {:.1e} mm)",
            report.tolerant_edges,
            report.max_edge_tolerance * 1000.0
        ));
    }
    Ok(StepOut {
        step,
        bodies,
        names,
        notes,
    })
}

/// The bodies' names and colours, and the faces with colours of their own (each by a point on
/// it), of any transmit data; hidden bodies left out, bodies in the file's order.
pub fn appearances(transmit: &[u8]) -> Result<Appearances, String> {
    appearances_of(&parse(transmit)?)
}

/// [`appearances`] of a file already read (a partition replayed to a mark, say).
pub fn appearances_of(file: &XtFile) -> Result<Appearances, String> {
    let hidden = model::hidden_bodies(file);
    let m = model::build(file, &hidden)?;
    let r = resolve::resolve(m, FIT_TOLERANCE)?;
    appearance::of_resolved(&r)
}

/// How close a fitted curve or surface must come to the exact one (m).
pub const FIT_TOLERANCE: f64 = 1e-8;
