//! **Part numbering** (A20.11, issue #495): the scheme **Generate** gives parts and assemblies
//! their part numbers by. It is the person's, not a document's: one running number shared by
//! every document they number, so a number once given is never given again, whichever
//! document it went to and however many times cadrs has started since. It is kept beside the
//! preferences, in `<store root>/part_numbering.ron`, and set in Preferences › Assembly › Part
//! numbers.
//!
//! A number is the running number zero-padded to [`NumberingScheme::digits`], with a prefix
//! and a suffix: one pair for parts (and an assembly's items), another for assemblies. Either
//! may be empty, so "1042", "PRT-001042", "001042-A" and "ASM-001042-A" are all schemes.
//!
//! Nothing is shared with other people: two people's counters are their own (a team counter
//! would need a ledger every member writes to). Within a document, a number already on one of
//! its parts is skipped ([`crate::properties::GenerateMissingPartNumbers`]).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The file the scheme lives in, in the document store's root.
pub const PART_NUMBERING_FILE: &str = "part_numbering.ron";

/// The most digits a number is padded to.
pub const MAX_DIGITS: u8 = 12;

/// What is put before and after the running number.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Affixes {
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
}

impl Affixes {
    pub fn new(prefix: &str, suffix: &str) -> Self {
        Self {
            prefix: prefix.into(),
            suffix: suffix.into(),
        }
    }
}

/// Which affixes a number takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberKind {
    /// A part, or an assembly's item.
    Part,
    Assembly,
}

/// The person's part numbering scheme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberingScheme {
    #[serde(default = "default_part_affixes")]
    pub parts: Affixes,
    #[serde(default = "default_part_affixes")]
    pub assemblies: Affixes,
    /// The running number is zero-padded to this many digits (0: not padded).
    #[serde(default = "default_digits")]
    pub digits: u8,
    /// The next running number to give. It only goes up.
    #[serde(default = "default_next")]
    pub next: u64,
}

fn default_part_affixes() -> Affixes {
    Affixes::new("PRT-", "")
}

fn default_digits() -> u8 {
    6
}

fn default_next() -> u64 {
    1
}

impl Default for NumberingScheme {
    fn default() -> Self {
        Self {
            parts: default_part_affixes(),
            assemblies: default_part_affixes(),
            digits: default_digits(),
            next: default_next(),
        }
    }
}

impl NumberingScheme {
    pub fn affixes(&self, kind: NumberKind) -> &Affixes {
        match kind {
            NumberKind::Part => &self.parts,
            NumberKind::Assembly => &self.assemblies,
        }
    }

    /// The part number for running number `n`.
    pub fn format(&self, kind: NumberKind, n: u64) -> String {
        let a = self.affixes(kind);
        format!(
            "{}{:0width$}{}",
            a.prefix,
            n,
            a.suffix,
            width = self.digits.min(MAX_DIGITS) as usize
        )
    }

    /// The file in a store root.
    pub fn path(root: &Path) -> PathBuf {
        root.join(PART_NUMBERING_FILE)
    }

    /// Reads the scheme from a store root; the default when there is no file or it can't be
    /// read.
    pub fn load(root: &Path) -> Self {
        cadrs_fs::read_to_string(Self::path(root))
            .ok()
            .and_then(|s| ron::from_str::<Self>(&s).ok())
            .map(|mut s| {
                s.next = s.next.max(1);
                s.digits = s.digits.min(MAX_DIGITS);
                s
            })
            .unwrap_or_default()
    }

    /// Writes the scheme into a store root.
    pub fn save(&self, root: &Path) -> io::Result<()> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(io::Error::other)?;
        cadrs_fs::create_dir_all(root)?;
        let path = Self::path(root);
        let tmp = path.with_extension("tmp");
        cadrs_fs::write(&tmp, text)?;
        cadrs_fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_take_their_kinds_affixes() {
        let mut s = NumberingScheme::default();
        assert_eq!(s.format(NumberKind::Part, 12), "PRT-000012");
        assert_eq!(s.format(NumberKind::Assembly, 12), "PRT-000012");
        s.parts = Affixes::new("", "");
        s.assemblies = Affixes::new("ASM-", "-A");
        s.digits = 0;
        assert_eq!(s.format(NumberKind::Part, 1042), "1042");
        assert_eq!(s.format(NumberKind::Assembly, 7), "ASM-7-A");
        s.parts = Affixes::new("", "-P");
        s.digits = 4;
        assert_eq!(s.format(NumberKind::Part, 7), "0007-P");
    }

    #[test]
    fn the_scheme_is_kept_in_the_store_root() {
        let dir = std::env::temp_dir().join(format!("cadrs-numbering-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(NumberingScheme::load(&dir), NumberingScheme::default());
        let s = NumberingScheme {
            parts: Affixes::new("P", ""),
            assemblies: Affixes::new("A", "-X"),
            digits: 3,
            next: 1043,
        };
        s.save(&dir).unwrap();
        assert_eq!(NumberingScheme::load(&dir), s);
        // A file with only some fields reads the rest as the defaults.
        std::fs::write(NumberingScheme::path(&dir), "(next: 9)").unwrap();
        let partial = NumberingScheme::load(&dir);
        assert_eq!(partial.next, 9);
        assert_eq!(partial.parts, Affixes::new("PRT-", ""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
