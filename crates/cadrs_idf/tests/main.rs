//! cadrs_idf's integration tests as one program: every file here is a module of it, so
//! a test build links one executable instead of one per file. Run one file's tests with
//! `cargo test -r -p cadrs_idf --test idf <file>::`.

mod fixtures;
mod prop_roundtrip;
