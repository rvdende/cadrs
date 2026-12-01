//! A part's design table: an Excel workbook embedded as an OLE item.
//!
//! `Contents/OleItems` holds an MFC `CRectItem` header and then an OLE compound file (the
//! embedded object). Its `Package` stream is the workbook as an .xlsx package (a ZIP):
//! `xl/worksheets/sheet1.xml` holds the cells and `xl/sharedStrings.xml` their strings. The
//! sheet SolidWorks writes: A1 the title ("Design Table for: <part>"), row 2 the parameter
//! names from column B (`D1@Cut-Extrude1`, `$STATE@Feature`, …), and one row per
//! configuration from row 3: its name in column A, its values after it (in the document's
//! display units).

use std::io::Read;

use crate::container::{self, Streams};

/// A design table's parameters and rows.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignTable {
    /// The title cell (A1).
    pub title: String,
    /// The parameter of each value column (row 2, from column B).
    pub parameters: Vec<String>,
    /// Each configuration's row: its name and its values, one per parameter (empty when the
    /// cell is).
    pub rows: Vec<(String, Vec<String>)>,
}

/// Reads the design table in an `OleItems` stream, if it holds one.
pub fn read_design_table(ole_items: &[u8]) -> Option<DesignTable> {
    let at =
        container::find_bytes_at(ole_items, &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])?;
    let ole = Streams::read(&ole_items[at..]).ok()?;
    let zip = ole
        .streams
        .values()
        .find(|v| v.starts_with(b"PK\x03\x04"))?;
    let files = zip_files(zip);
    let file = |name: &str| {
        files
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d.as_str())
    };
    let strings = file("xl/sharedStrings.xml")
        .map(shared_strings)
        .unwrap_or_default();
    let sheet = file("xl/worksheets/sheet1.xml")?;
    let cells = sheet_cells(sheet, &strings);
    let cell = |col: usize, row: usize| {
        cells
            .iter()
            .find(|c| c.0 == col && c.1 == row)
            .map(|c| c.2.clone())
    };
    let title = cell(0, 1).unwrap_or_default();
    let last_col = cells
        .iter()
        .filter(|c| c.1 == 2)
        .map(|c| c.0)
        .max()
        .unwrap_or(0);
    let parameters: Vec<String> = (1..=last_col)
        .map(|c| cell(c, 2).unwrap_or_default())
        .collect();
    let last_row = cells.iter().map(|c| c.1).max().unwrap_or(0);
    let rows = (3..=last_row)
        .filter_map(|r| {
            let name = cell(0, r)?;
            Some((
                name,
                (1..=last_col)
                    .map(|c| cell(c, r).unwrap_or_default())
                    .collect(),
            ))
        })
        .collect();
    Some(DesignTable {
        title,
        parameters,
        rows,
    })
}

/// The files of a ZIP, by its local headers (stored or DEFLATE), as text.
fn zip_files(zip: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut p = 0;
    let u16a = |i: usize| {
        zip.get(i..i + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]) as usize)
    };
    let u32a = |i: usize| {
        zip.get(i..i + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
    };
    while zip.get(p..p + 4) == Some(b"PK\x03\x04") {
        let (Some(method), Some(csize), Some(nlen), Some(xlen)) =
            (u16a(p + 8), u32a(p + 18), u16a(p + 26), u16a(p + 28))
        else {
            break;
        };
        let name = String::from_utf8_lossy(zip.get(p + 30..p + 30 + nlen).unwrap_or_default())
            .into_owned();
        let start = p + 30 + nlen + xlen;
        let Some(data) = zip.get(start..start + csize) else {
            break;
        };
        let mut text = String::new();
        if method == 8 {
            let _ = flate2::read::DeflateDecoder::new(data)
                .take(container::MAX_STREAM as u64)
                .read_to_string(&mut text);
        } else {
            text = String::from_utf8_lossy(data).into_owned();
        }
        out.push((name, text));
        p = start + csize;
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The shared strings (`<si>` entries, their `<t>` texts joined).
fn shared_strings(xml: &str) -> Vec<String> {
    xml.split("<si>")
        .skip(1)
        .map(|si| {
            let si = si.split("</si>").next().unwrap_or("");
            let mut text = String::new();
            for t in si.split("<t").skip(1) {
                let t = t.split_once('>').map(|x| x.1).unwrap_or("");
                text.push_str(&unescape(t.split("</t>").next().unwrap_or("")));
            }
            text
        })
        .collect()
}

/// The sheet's cells: (column from 0, row from 1, text).
fn sheet_cells(xml: &str, strings: &[String]) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    for c in xml.split("<c ").skip(1) {
        let (head, body) = match c.split_once('>') {
            Some((h, b)) if !h.ends_with('/') => (h, b),
            _ => continue,
        };
        let attr = |k: &str| crate::keywords::xml_attr(head, k);
        let Some(r) = attr("r") else { continue };
        let col_letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        let Ok(row) = r[col_letters.len()..].parse::<usize>() else {
            continue;
        };
        let col = col_letters.bytes().fold(0usize, |a, c| {
            a * 26 + usize::from(c.to_ascii_uppercase() - b'A' + 1)
        }) - 1;
        let v = body
            .split("<v>")
            .nth(1)
            .and_then(|v| v.split("</v>").next())
            .map(unescape);
        let inline = body
            .split("<t>")
            .nth(1)
            .and_then(|t| t.split("</t>").next())
            .map(unescape);
        let text = match attr("t").as_deref() {
            Some("s") => v
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| strings.get(i).cloned()),
            Some("inlineStr") => inline,
            _ => v,
        };
        if let Some(t) = text {
            out.push((col, row, t));
        }
    }
    out
}
