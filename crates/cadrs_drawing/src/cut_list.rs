//! A frame's cut list as a table on a sheet (#318): the Part Studio's frame members, alike ones
//! counted together (`cadrs_core::frame::cut_list`), as the Cut list panel lists them: Item,
//! Qty, Profile, Length and the two end cuts' angles. The table keeps its Part Studio and the
//! studio's dependency hash its rows were made at, so a drawing shows it out of date when the
//! frame changes, and Update gives it the new rows, as a BOM table's.
//!
//! The table is laid out as a BOM table is ([`crate::assembly::bom_table`]): a header row, its
//! columns sized to their text; it moves, resizes and formats like any table.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::assembly::{BomData, BomOrder, BomRowData, BomType};
use crate::style::DrawingStyle;
use crate::table::{Corner, Table};

/// P2 on the sheet (mm).
type P2 = [f64; 2];

/// A cut list table's source: the Part Studio, the studio's hash the rows were made at, the
/// column headers and the rows' cells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CutListData {
    /// The Part Studio (a document element's UUID).
    pub studio: Uuid,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// The studio's dependency hash the rows were made at (P3C.6).
    #[serde(default)]
    pub source_hash: u64,
    /// The words it was written in (the app's language when it was placed), which an update
    /// writes its new rows in too.
    #[serde(default)]
    pub words: CutListWords,
    /// The length unit its rows are in (its symbol): the drawing's when they were made; a
    /// table in another unit than the drawing's is out of date.
    #[serde(default = "mm")]
    pub unit: String,
}

fn mm() -> String {
    "mm".into()
}

/// The cut list's column headers in English (`{unit}`: the drawing's length unit).
pub const COLUMNS: [&str; 6] = [
    "Item",
    "Qty",
    "Profile",
    "Length ({unit})",
    "Angle 1",
    "Angle 2",
];

/// The words of a cut list table: its column headers ([`COLUMNS`]'s, translated) and a bent
/// member's length (`{length} (bent)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CutListWords {
    pub columns: Vec<String>,
    pub bent: String,
}

impl Default for CutListWords {
    fn default() -> Self {
        Self {
            columns: COLUMNS.iter().map(|c| c.to_string()).collect(),
            bent: "{length} (bent)".into(),
        }
    }
}

impl CutListWords {
    /// The column headers, lengths in `unit` (its symbol, "mm" or "in").
    pub fn headers(&self, unit: &str) -> Vec<String> {
        self.columns
            .iter()
            .map(|c| c.replace("{unit}", unit))
            .collect()
    }

    /// A bent member's length (`length` along its path).
    pub fn bent(&self, length: &str) -> String {
        self.bent.replace("{length}", length)
    }
}

impl CutListData {
    /// As BOM data, to lay the table out the same way.
    fn as_bom(&self) -> BomData {
        BomData {
            assembly: self.studio,
            kind: BomType::default(),
            order: BomOrder::TopToBottom,
            columns: self.columns.clone(),
            rows: self
                .rows
                .iter()
                .enumerate()
                .map(|(i, cells)| BomRowData {
                    item: (i + 1).to_string(),
                    depth: 0,
                    quantity: 0,
                    occurrences: Vec::new(),
                    owner: String::new(),
                    cells: cells.clone(),
                })
                .collect(),
            source_hash: self.source_hash,
        }
    }
}

/// A new cut list table of `data`, its fixed corner `fixed` at `at`.
pub fn cut_list_table(data: CutListData, fixed: Corner, at: P2, style: &DrawingStyle) -> Table {
    let mut t = crate::assembly::bom_table(data.as_bom(), fixed, at, style);
    t.bom = None;
    t.cut_list = Some(data);
    t
}

/// Table `t` with the rows of `data` (an update): its place, fixed corner, text height and row
/// height stay, and its column widths when the columns are the same.
pub fn refreshed_cut_list_table(t: &Table, data: CutListData, style: &DrawingStyle) -> Table {
    let mut as_bom = t.clone();
    as_bom.bom = t.cut_list.as_ref().map(CutListData::as_bom);
    let mut out = crate::assembly::refreshed_bom_table(&as_bom, data.as_bom(), style);
    out.bom = None;
    out.cut_list = Some(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(rows: usize) -> CutListData {
        CutListData {
            studio: Uuid::from_u128(3),
            columns: CutListWords::default().headers("mm"),
            rows: (0..rows)
                .map(|i| {
                    vec![
                        (i + 1).to_string(),
                        "2".into(),
                        "Square tube 40x40x3".into(),
                        "500".into(),
                        "45°".into(),
                        "45°".into(),
                    ]
                })
                .collect(),
            source_hash: 7,
            words: CutListWords::default(),
            unit: "mm".into(),
        }
    }

    #[test]
    fn a_cut_list_s_words_are_its_language_s_and_its_unit_the_drawing_s() {
        let fr = CutListWords {
            columns: vec![
                "Repère".into(),
                "Qté".into(),
                "Profil".into(),
                "Longueur ({unit})".into(),
                "Angle 1".into(),
                "Angle 2".into(),
            ],
            bent: "{length} (cintré)".into(),
        };
        assert_eq!(fr.headers("in")[3], "Longueur (in)");
        assert_eq!(fr.bent("694.2"), "694.2 (cintré)");
        assert_eq!(CutListWords::default().headers("mm")[3], "Length (mm)");
    }

    #[test]
    fn a_cut_list_is_a_header_and_its_rows() {
        let style = DrawingStyle::default();
        let t = cut_list_table(data(3), Corner::TopRight, [400.0, 280.0], &style);
        assert!(t.bom.is_none());
        assert_eq!(t.n_rows(), 4);
        assert!(t.header_row);
        assert_eq!(t.cells[0][3].plain_text(), "Length (mm)");
        assert_eq!(t.cells[2][2].plain_text(), "Square tube 40x40x3");
        // Its profile column is wide enough for the profile's name.
        assert!(t.cols[2] > t.cols[1]);
        // An update keeps its place and widths, and takes the new rows.
        let u = refreshed_cut_list_table(&t, data(1), &style);
        assert_eq!(
            (u.at, u.fixed, u.cols.clone()),
            (t.at, t.fixed, t.cols.clone())
        );
        assert_eq!(u.n_rows(), 2);
        assert_eq!(u.cut_list.as_ref().unwrap().rows.len(), 1);
    }
}
