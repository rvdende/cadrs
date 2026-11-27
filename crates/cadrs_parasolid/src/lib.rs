//! Reads Parasolid transmit files: text (`.x_t`), binary (`.x_b`) and the partitions SolidWorks
//! embeds in its documents, and writes their bodies as STEP.
//!
//! Field layouts follow the public *Parasolid XT Format Reference*, with the corrections found
//! by *SLDPRT format research* (blussyya, CC BY-SA 4.0) and its Apache-2.0 reference reader
//! (solidworks-converters, `src/parasolid/`); see `NOTICE`.
