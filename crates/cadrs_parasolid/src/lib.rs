//! Reads Parasolid transmit files: text (`.x_t`), binary (`.x_b`) and the partitions SolidWorks
//! embeds in its documents, and writes their bodies as STEP.
//!
//! Field layouts follow the public *Parasolid XT Format Reference*, with the corrections found
//! by *SLDPRT format research* (blussyya, CC BY-SA 4.0) and its Apache-2.0 reference reader
//! (solidworks-converters, `src/parasolid/`); see `NOTICE`.

pub mod fit;
pub mod geom;
pub mod model;
pub mod resolve;
pub mod step;
pub mod xt;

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
    let file = parse(bytes)?;
    file_to_step(&file, "part")
}

/// [`transmit_to_step`] of a file already read.
pub fn file_to_step(file: &XtFile, name: &str) -> Result<StepOut, String> {
    let hidden = model::hidden_bodies(file);
    let m = model::build(file, &hidden)?;
    let r = resolve::resolve(m, FIT_TOLERANCE)?;
    let (step, bodies) = step::write(&r, name)?;
    let mut notes = Vec::new();
    if !hidden.is_empty() {
        notes.push(format!("{} hidden bodies left out", hidden.len()));
    }
    if r.report.fitted_curves > 0 || r.report.fitted_surfaces > 0 {
        notes.push(format!(
            "{} curves and {} surfaces fitted as B-splines, within {:.1e} mm",
            r.report.fitted_curves,
            r.report.fitted_surfaces,
            r.report.max_error * 1000.0
        ));
    }
    if r.report.tolerant_edges > 0 {
        notes.push(format!(
            "{} tolerant edges written along one face's curve (model tolerance up to {:.1e} mm)",
            r.report.tolerant_edges,
            r.report.max_edge_tolerance * 1000.0
        ));
    }
    Ok(StepOut { step, bodies, names: vec![String::new(); bodies], notes })
}

/// How close a fitted curve or surface must come to the exact one (m).
pub const FIT_TOLERANCE: f64 = 1e-8;
