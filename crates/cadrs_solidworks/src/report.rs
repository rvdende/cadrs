//! What an import did, feature by feature.

use std::fmt;

use crate::Shape;

/// How one SolidWorks feature came across.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureOutcome {
    /// Replayed as cadrs features.
    Full,
    /// Replayed, but with something left out or approximated (see the notes).
    Partial,
    /// Not replayed: why.
    Skipped(String),
    /// Not replayed (why), SolidWorks' body after it stands in for it and the features
    /// before it (those are kept, suppressed), and the replay goes on from there.
    StandIn(String),
    /// Nothing to replay (folders, the origin, annotations).
    Ignored,
}

#[derive(Debug, Clone)]
pub struct FeatureReport {
    pub name: String,
    /// SolidWorks' type of it ("Extrusion", "Fillet", the archive class).
    pub kind: String,
    pub outcome: FeatureOutcome,
    pub notes: Vec<String>,
}

/// The import of one part.
#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub file_name: String,
    /// The SolidWorks release that saved it.
    pub saved_by: Option<String>,
    /// The part's material as SolidWorks names it, and the cadrs library material given.
    pub material: Option<(String, Option<String>)>,
    pub features: Vec<FeatureReport>,
    /// The shape of the body SolidWorks saved, as imported.
    pub exact: Option<Shape>,
    /// The shape the replayed history builds.
    pub replayed: Option<Shape>,
    /// The replay builds the saved body: the document is the history alone.
    pub matches: bool,
    /// Problems with the file as a whole.
    pub notes: Vec<String>,
}

impl ImportReport {
    /// Features SolidWorks' body stands in for.
    pub fn stand_ins(&self) -> usize {
        self.count(|o| matches!(o, FeatureOutcome::StandIn(_)))
    }

    pub fn count(&self, f: impl Fn(&FeatureOutcome) -> bool) -> usize {
        self.features.iter().filter(|r| f(&r.outcome)).count()
    }
}

impl fmt::Display for ImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.file_name)?;
        if let Some(v) = &self.saved_by {
            writeln!(f, "  saved by {v}")?;
        }
        let shape = |s: &Option<Shape>| match s {
            Some(s) => format!(
                "{:.3} mm³, {} faces, box {:.3} {:.3} {:.3} .. {:.3} {:.3} {:.3}",
                s.volume, s.faces, s.bbox[0], s.bbox[1], s.bbox[2], s.bbox[3], s.bbox[4], s.bbox[5]
            ),
            None => "no solid".into(),
        };
        if let Some((sw, ours)) = &self.material {
            match ours {
                Some(m) => writeln!(f, "  material:    {sw} (as {m})")?,
                None => writeln!(f, "  material:    {sw} (no cadrs equivalent: not assigned)")?,
            }
        }
        writeln!(f, "  exact body:  {}", shape(&self.exact))?;
        writeln!(f, "  history:     {}", shape(&self.replayed))?;
        writeln!(
            f,
            "  {}",
            if self.matches && self.stand_ins() > 0 {
                "the history builds the part, SolidWorks' body standing in where a feature isn't replayed"
            } else if self.matches {
                "the history builds the part"
            } else {
                "the history does not build the part: the exact body is kept beside it"
            }
        )?;
        for r in &self.features {
            let outcome = match &r.outcome {
                FeatureOutcome::Full => "ok".to_string(),
                FeatureOutcome::Partial => "partial".to_string(),
                FeatureOutcome::Skipped(why) => format!("SKIPPED: {why}"),
                FeatureOutcome::StandIn(why) => format!("SolidWorks' body stands in: {why}"),
                FeatureOutcome::Ignored => continue,
            };
            writeln!(f, "  {:<28} {:<22} {outcome}", r.name, r.kind)?;
            for n in &r.notes {
                writeln!(f, "      {n}")?;
            }
        }
        for n in &self.notes {
            writeln!(f, "  note: {n}")?;
        }
        Ok(())
    }
}
