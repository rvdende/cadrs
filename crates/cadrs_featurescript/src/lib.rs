//! FeatureScript, Onshape's modelling language, run on cadrs's kernel.
//!
//! [`syntax`] reads a script, [`interp`] runs it, [`stdlib`] and [`context`] are the standard
//! library: the part that is arithmetic, and the part that models (`op…`, `ev…`, `q…`, `sk…`).
//!
//! ```
//! use cadrs_featurescript::{run, Value};
//! let out = run(r#"function(context is Context, queries) {
//!     fCuboid(context, makeId("box"), { "corner1" : vector(0, 0, 0) * millimeter,
//!                                       "corner2" : vector(10, 20, 30) * millimeter });
//!     return evVolume(context, { "entities" : qCreatedBy(makeId("box"), EntityType.BODY) })
//!         / millimeter ^ 3;
//! }"#).unwrap();
//! assert!(matches!(out.value, Value::Num(v) if (v - 6000.0).abs() < 1e-6));
//! ```

pub mod context;
pub mod interp;
pub mod query;
pub mod stdlib;
pub mod syntax;
pub mod value;

pub use interp::{Interp, RunError};
pub use syntax::SyntaxError;
pub use value::Value;

/// Why a script didn't run.
#[derive(Debug, Clone)]
pub enum Error {
    Syntax(SyntaxError),
    Run(RunError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Syntax(e) => write!(f, "line {}: {}", e.line, e.message),
            Error::Run(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

/// A script that ran: what it returned, and the interpreter with the bodies it made.
pub struct Run {
    pub value: Value,
    pub interp: Interp,
}

/// Runs a script: the one function Onshape's `evalFeatureScript` takes (called with a new
/// context and no queries), or a module, whose constants are evaluated.
pub fn run(source: &str) -> Result<Run, Error> {
    let parsed = syntax::parse(source).map_err(Error::Syntax)?;
    let mut interp = Interp::new();
    let loaded = interp.load(&parsed).map_err(Error::Run)?;
    let value = match loaded {
        f @ Value::Function(_) => interp
            .call(&f, vec![Value::Context, Value::map([])], 0)
            .map_err(Error::Run)?,
        other => other,
    };
    Ok(Run { value, interp })
}
