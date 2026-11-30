//! cadrs_pcb's integration tests as one program: every file here is a module of it, so
//! a test build links one executable instead of one per file. Run one file's tests with
//! `cargo test -r -p cadrs_pcb --test pcb <file>::`.

mod component_documents;
mod create_assembly;
mod geometry;
mod sample;
mod sync;
