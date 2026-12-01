//! What the documentation says about a tool, for the tool's toolbar button (#377): once the
//! pointer has stayed on the button, its tooltip grows into a card with the tool's section of
//! the book (`docs/src/features/`), so the book is where a tool is described once, for the site
//! and for the app.
//!
//! - A page is read as **entries**, in order: each heading with the start of its section (its
//!   first paragraphs and list), and each row of a table whose first cell names tools in bold
//!   (the sketch tools and constraints), with the row's last cell under the column's heading.
//! - A button's entry is its dialog's section ([`crate::help::PAGES`], by the button's name),
//!   else the entry named as the button's tooltip is in English, looked for in the pages its
//!   toolbar is about ([`pages_for`]).
//! - A button whose menu opens under the pointer has no card (the menu is there): the menu's
//!   items have them instead, beside the menu, each its own tool's, or what is said of the
//!   button when the item has no section of its own (`cadrs_ui::tooltip`).
//! - **Languages**: an entry is found in the English book, then shown from the book in the
//!   interface's language if [`BOOKS`] has one whose page has the same entries in the same
//!   order (the entry at the same place), else in English. A translated book is therefore a copy
//!   of the pages with the text translated and the structure kept: no ids to maintain, and a
//!   page that has drifted falls back to English as a whole (a test says which).

use std::sync::OnceLock;

/// A page of a book: its path without `.md`, and its text.
type Page = (&'static str, &'static str);

/// The pages that describe tools, by language (the interface's codes). English is the source;
/// a translation goes beside it as `docs/<code>/src/features/…` with a line here.
const BOOKS: &[(&str, &[Page])] = &[(
    "en",
    &[
        (
            "features/sketch",
            include_str!("../../../docs/src/features/sketch.md"),
        ),
        (
            "features/part-studio",
            include_str!("../../../docs/src/features/part-studio.md"),
        ),
        (
            "features/more-part-studio",
            include_str!("../../../docs/src/features/more-part-studio.md"),
        ),
        (
            "features/sheet-metal",
            include_str!("../../../docs/src/features/sheet-metal.md"),
        ),
        (
            "features/assembly",
            include_str!("../../../docs/src/features/assembly.md"),
        ),
        (
            "features/drawing",
            include_str!("../../../docs/src/features/drawing.md"),
        ),
        (
            "features/pcb-studio",
            include_str!("../../../docs/src/features/pcb-studio.md"),
        ),
        (
            "features/cam-studio",
            include_str!("../../../docs/src/features/cam-studio.md"),
        ),
        (
            "features/variable-studio",
            include_str!("../../../docs/src/features/variable-studio.md"),
        ),
        (
            "features/render-studio",
            include_str!("../../../docs/src/features/render-studio.md"),
        ),
        (
            "concepts/window",
            include_str!("../../../docs/src/concepts/window.md"),
        ),
    ],
)];

/// The buttons whose section isn't named as their tooltip is: (the button's name, its page and
/// anchor). A button that holds several tools shows the first's; one whose tooltip is a
/// sentence, the section about what it does.
const BUTTONS: &[(&str, &str)] = &[
    ("pattern", "features/part-studio#linear-pattern"),
    ("sheet-metal-menu-finish", "features/sheet-metal#finish"),
    ("variable", "features/variable-studio#variable"),
    ("asm-variable", "features/variable-studio#variable"),
    (
        "display-states",
        "features/assembly#create-part-studio-in-context",
    ),
    (
        "variable-studio-insert",
        "features/variable-studio#insert-variable-studio",
    ),
    (
        "drawing-update",
        "features/drawing#update-from-this-workspace",
    ),
    ("document-share", "concepts/window#share"),
    ("feature-list-toggle", "concepts/window#feature-list"),
    (
        "update-all-references",
        "concepts/window#update-all-references",
    ),
    ("view-cube-roll-left", "concepts/window#view-ball"),
    ("view-cube-roll-right", "concepts/window#view-ball"),
];

/// About this much of a section is shown (characters of its source): its first paragraph
/// always, then what follows while it fits.
const BUDGET: usize = 640;

/// One thing a page describes.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    /// What it is called, in lower case: a heading's text, or the bold names of a table row.
    names: Vec<String>,
    /// A heading's anchor in the built book ([`slug`]); `None` for a table row.
    anchor: Option<String>,
    /// The detail to show ([`cadrs_ui::Tooltip::detail`]'s text); empty when the section starts
    /// with neither a paragraph nor a list.
    text: String,
}

/// The anchor mdBook gives a heading: lower case, spaces to `-`, only letters, digits, `-` and
/// `_` kept.
pub fn slug(heading: &str) -> String {
    heading
        .trim()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c.to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

/// A heading line's text (`## Extrude` → `Extrude`).
fn heading(line: &str) -> Option<&str> {
    let text = line.trim_start_matches('#');
    (text.len() < line.len())
        .then(|| text.strip_prefix(' '))
        .flatten()
}

/// A table row's cells.
fn cells(line: &str) -> Vec<&str> {
    let line = line.trim().trim_start_matches('|').trim_end_matches('|');
    line.split('|').map(str::trim).collect()
}

/// The `**bold**` parts of a cell.
fn bold(cell: &str) -> Vec<String> {
    cell.split("**")
        .enumerate()
        .filter(|(i, s)| i % 2 == 1 && !s.is_empty())
        .map(|(_, s)| s.to_lowercase())
        .collect()
}

/// Whether a cell holds only a shortcut's keys (or nothing).
fn only_keys(cell: &str) -> bool {
    let mut rest = cell;
    while let Some(open) = rest.find("<kbd>") {
        let Some(close) = rest[open..].find("</kbd>") else {
            break;
        };
        if !rest[..open].chars().all(|c| c == '+' || c.is_whitespace()) {
            return false;
        }
        rest = &rest[open + close + "</kbd>".len()..];
    }
    rest.trim().is_empty()
}

/// A page's entries, in the page's order.
fn entries(page: &str) -> Vec<Entry> {
    let lines: Vec<&str> = page.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(title) = heading(line) {
            let end = lines[i + 1..]
                .iter()
                .position(|l| heading(l).is_some())
                .map_or(lines.len(), |n| i + 1 + n);
            out.push(Entry {
                names: vec![title.trim().to_lowercase()],
                anchor: Some(slug(title)),
                text: excerpt(&lines[i + 1..end]),
            });
        } else if line.trim_start().starts_with('|')
            && lines
                .get(i + 1)
                .is_some_and(|l| l.trim_start().starts_with("| ---"))
        {
            // A table: its rows that name tools, each with its other cells under their
            // columns' headings.
            let columns = cells(line);
            i += 2;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                let row = cells(lines[i]);
                let names = row.first().map(|c| bold(c)).unwrap_or_default();
                if row.len() >= 2 && !names.is_empty() {
                    // (A column of shortcuts says nothing the tooltip's keycaps don't.)
                    let text: Vec<String> = row
                        .iter()
                        .zip(&columns)
                        .skip(1)
                        .filter(|(cell, _)| !only_keys(cell))
                        .map(|(cell, column)| format!("**{column}:** {cell}"))
                        .collect();
                    out.push(Entry {
                        names,
                        anchor: None,
                        text: text.join("\n\n"),
                    });
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    out
}

/// The start of a section: its paragraphs up to its first list, then the list's items, as far
/// as [`BUDGET`] goes (a list cut short ends in "…"). It stops at a table, or at a paragraph
/// after the list.
fn excerpt(body: &[&str]) -> String {
    // (item?, text) blocks: lines up to a blank one, a list item with its continuation lines.
    let mut blocks: Vec<(bool, String)> = Vec::new();
    let mut open = false;
    for line in body {
        let l = line.trim();
        if l.starts_with('|') || l.starts_with("```") || l.starts_with('<') || l.starts_with('!') {
            break;
        }
        if l.is_empty() {
            open = false;
        } else if let Some(item) = l.strip_prefix("- ") {
            blocks.push((true, item.to_string()));
            open = true;
        } else if open && let Some((_, last)) = blocks.last_mut() {
            last.push(' ');
            last.push_str(l);
        } else {
            // A paragraph after the list belongs to what comes next.
            if blocks.iter().any(|(item, _)| *item) {
                break;
            }
            blocks.push((false, l.to_string()));
            open = true;
        }
    }
    let mut out = String::new();
    let mut used = 0;
    for (k, (item, text)) in blocks.iter().enumerate() {
        if k > 0 && used + text.len() > BUDGET {
            if *item {
                out.push_str("\n- …");
            }
            break;
        }
        used += text.len();
        if k > 0 {
            out.push_str(if *item { "\n" } else { "\n\n" });
        }
        if *item {
            out.push_str("- ");
        }
        out.push_str(text);
    }
    out
}

/// Every book, read once: (language, its pages' (path, entries)).
type Books = Vec<(&'static str, Vec<(&'static str, Vec<Entry>)>)>;

fn books() -> &'static Books {
    static ALL: OnceLock<Books> = OnceLock::new();
    ALL.get_or_init(|| {
        BOOKS
            .iter()
            .map(|(code, pages)| {
                (
                    *code,
                    pages.iter().map(|(p, text)| (*p, entries(text))).collect(),
                )
            })
            .collect()
    })
}

fn page_in<'a>(books: &'a Books, code: &str, page: &str) -> Option<&'a [Entry]> {
    let (_, pages) = books.iter().find(|(c, _)| *c == code)?;
    pages
        .iter()
        .find(|(p, _)| *p == page)
        .map(|(_, e)| e.as_slice())
}

/// The pages a button's tool is described in, in the order to look: a sketch tool's
/// (`sketch-…`) only in Sketches, where **Mirror** and **Offset** are the sketch's; each
/// studio's toolbar in its studio's page; the window's own buttons in The document window; a
/// mate's and the assembly toolbar's in Assemblies first; the rest in the Part Studio's pages
/// first.
fn pages_for(button: &str) -> &'static [&'static str] {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| button.starts_with(p));
    if button.starts_with("sketch-") {
        &["features/sketch"]
    } else if button.starts_with("drawing-") {
        &["features/drawing", "concepts/window"]
    } else if starts(&["pcb-", "sch-", "sym-", "fp-", "eda-"]) {
        &["features/pcb-studio", "concepts/window"]
    } else if button.starts_with("cam-") {
        &["features/cam-studio"]
    } else if button.starts_with("variable-studio-") {
        &["features/variable-studio"]
    } else if button.starts_with("render-toolbar-") {
        &["features/render-studio"]
    } else if starts(&["panel-", "view-", "document-", "feature-", "instance-"])
        || button == "render-mode"
    {
        &["concepts/window", "features/cam-studio"]
    } else if button.starts_with("mate-")
        || button.starts_with("assembly-")
        || button.ends_with("-relation")
    {
        &[
            "features/assembly",
            "features/part-studio",
            "features/more-part-studio",
        ]
    } else {
        &[
            "features/part-studio",
            "features/more-part-studio",
            "features/sheet-metal",
            "features/assembly",
            "concepts/window",
        ]
    }
}

/// A tooltip's name for its tool, in lower case: without its shortcut ("Line (L)"), what it
/// says after a colon ("Offset (O): pick curves, …") or a trailing "…".
fn label(tooltip: &str) -> String {
    let t = tooltip.split(" (").next().unwrap_or(tooltip);
    let t = t.split(':').next().unwrap_or(t);
    t.trim().trim_end_matches('…').trim().to_lowercase()
}

/// Where a button's entry is in the English book: (page, index in the page).
fn find(button: &str, tooltip: &str) -> Option<(&'static str, usize)> {
    let all = books();
    // Its own section ([`BUTTONS`]), else its dialog's, where the "?" of the dialog leads.
    let own = BUTTONS.iter().find(|(b, _)| *b == button).map(|(_, p)| *p);
    if let Some(link) = own.or_else(|| crate::help::page_of(button)) {
        let (page, anchor) = link.split_once('#').unwrap_or((link, ""));
        let page = page.trim_end_matches(".html");
        if let Some((path, entries)) = all
            .iter()
            .find(|(c, _)| *c == "en")
            .and_then(|(_, pages)| pages.iter().find(|(p, _)| *p == page))
        {
            // No anchor: the page itself, whose title comes first.
            let at = if anchor.is_empty() {
                Some(0)
            } else {
                entries
                    .iter()
                    .position(|e| e.anchor.as_deref() == Some(anchor))
            };
            if let Some(at) = at {
                return Some((path, at));
            }
        }
    }
    let names = called(&label(&cadrs_ui::i18n::english_of(tooltip)));
    pages_for(button).iter().find_map(|page| {
        let entries = page_in(all, "en", page)?;
        // A tool named in a table before a section of the same name (the table says what the
        // tool does; a section what the page has to say around it).
        let at = names.iter().find_map(|name| {
            entries
                .iter()
                .position(|e| e.anchor.is_none() && e.names.contains(name))
                .or_else(|| entries.iter().position(|e| e.names.contains(name)))
        })?;
        Some((*page, at))
    })
}

/// What the book calls the tool a toolbar calls `name` (lower case, English), most likely
/// first: the name itself; a mate or relation by its type ("revolute mate" is the Mate table's
/// **Revolute**); and the sections whose headings word it otherwise.
fn called(name: &str) -> Vec<String> {
    const SECTIONS: &[(&str, &str)] = &[
        ("use", "using edges"),
        ("dimension", "dimensions"),
        ("construction", "construction geometry"),
        ("frame trim", "frame trim and cut list"),
        ("cut list", "frame trim and cut list"),
        ("relations", "relation"),
    ];
    let mut out = vec![name.to_string()];
    for suffix in [" mate", " relation"] {
        if let Some(kind) = name.strip_suffix(suffix) {
            out.push(kind.to_string());
        }
    }
    out.extend(
        SECTIONS
            .iter()
            .filter(|(tool, _)| *tool == name)
            .map(|(_, section)| section.to_string()),
    );
    out
}

/// The detail for the tooltip of the toolbar button `button` whose tooltip reads `tooltip`
/// ([`cadrs_ui::TooltipDetails`]): its entry in the interface's language where that book has
/// the page with the same entries, else in English, and where the entry is in the book on
/// the site (the card's "?"); `None` for a button the book doesn't describe.
pub fn detail(button: &str, tooltip: &str) -> Option<cadrs_ui::ToolDetail> {
    let (page, at) = find(button, tooltip)?;
    let all = books();
    let english = page_in(all, "en", page)?;
    let code = cadrs_ui::i18n::language();
    let text = page_in(all, code, page)
        .filter(|own| same_shape(own, english))
        .map(|own| &own[at].text)
        .filter(|t| !t.is_empty())
        .unwrap_or(&english[at].text);
    (!text.is_empty()).then(|| cadrs_ui::ToolDetail {
        text: text.clone(),
        link: Some(link(page, english, at)),
    })
}

/// The address of entry `at` of `page` in the book on the site: its heading's anchor, or for a
/// table's row the heading the table is under.
fn link(page: &str, entries: &[Entry], at: usize) -> String {
    let anchor = entries[..=at]
        .iter()
        .rev()
        .find_map(|e| e.anchor.as_deref());
    // (A page's title is its top: no anchor needed.)
    let first = entries.iter().find_map(|e| e.anchor.as_deref());
    match anchor.filter(|a| Some(*a) != first) {
        Some(a) => format!("{}{page}.html#{a}", crate::help::DOCS),
        None => format!("{}{page}.html", crate::help::DOCS),
    }
}

/// Whether a translated page has the English page's entries: as many, headings where it has
/// headings and rows where it has rows (naming as many tools), so the entry at a place is the
/// same one.
fn same_shape(own: &[Entry], english: &[Entry]) -> bool {
    own.len() == english.len()
        && own.iter().zip(english).all(|(a, b)| {
            a.anchor.is_some() == b.anchor.is_some() && a.names.len() == b.names.len()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A button's text.
    fn detail(button: &str, tooltip: &str) -> Option<String> {
        super::detail(button, tooltip).map(|d| d.text)
    }

    #[test]
    fn a_detail_links_to_its_section_of_the_book() {
        let link = |b, t| super::detail(b, t).and_then(|d| d.link).unwrap();
        assert_eq!(
            link("extrude", "Extrude (Shift+E)"),
            "https://cadrs.net/docs/features/part-studio.html#extrude"
        );
        // A table's row: the section the table is in.
        let line = link("sketch-line", "Line (L)");
        assert!(
            line.starts_with("https://cadrs.net/docs/features/sketch.html#"),
            "{line}"
        );
        // The page itself.
        assert_eq!(
            link("sketch", "Sketch (Shift+S)"),
            "https://cadrs.net/docs/features/sketch.html"
        );
    }

    #[test]
    fn a_feature_is_its_section_and_a_sketch_tool_its_row() {
        let extrude = detail("extrude", "Extrude (Shift+E)").unwrap();
        assert!(
            extrude.starts_with(
                "Extrude sweeps sketch regions or flat faces straight out of their plane."
            ),
            "{extrude}"
        );
        // Its options follow as a list, cut where the card would get long.
        assert!(
            extrude.contains("\n- **Faces and sketch regions to extrude**"),
            "{extrude}"
        );
        assert!(extrude.len() < BUDGET + 200, "{}", extrude.len());
        let line = detail("sketch-line", "Line (L)").unwrap();
        assert!(
            line.starts_with("**How it draws:** Click, click, click"),
            "{line}"
        );
        // The constraints' button names the one it holds.
        let coincident = detail("sketch-constraints", "Coincident (I)").unwrap();
        assert!(
            coincident.starts_with("**Takes:** Two points"),
            "{coincident}"
        );
        // A mate is its type's row; a relation's has both its other columns.
        let revolute = detail("mate-revolute", "Revolute mate").unwrap();
        assert_eq!(revolute, "**Allows:** Turning about Z.");
        let screw = detail("screw-relation", "Screw relation").unwrap();
        assert!(
            screw.starts_with("**Mates:** One Cylindrical mate")
                && screw.contains("\n\n**Field:**"),
            "{screw}"
        );
        // A tool the book has a section about under another wording.
        let dimension = detail("sketch-dimension", "Dimension (D)").unwrap();
        assert!(dimension.starts_with("**Dimension** ("), "{dimension}");
        assert!(only_keys("<kbd>Shift</kbd>+<kbd>O</kbd>") && only_keys(""));
        assert!(!only_keys("Two points, or <kbd>Esc</kbd>"));
        // A tooltip that says more after a colon is still its tool's.
        assert!(
            detail(
                "sketch-offset",
                "Offset (O): pick curves, then click empty space or press Enter"
            )
            .is_some()
        );
        assert_eq!(detail("no-such-button", "No such tool"), None);
    }

    /// Every button given a section by name has it, with something to show.
    #[test]
    fn every_named_section_is_in_the_book() {
        for (button, link) in BUTTONS {
            let d = super::detail(button, "")
                .unwrap_or_else(|| panic!("{button}: {link} isn't in the book, or is empty"));
            let anchor = link.split_once('#').map(|(_, a)| a).unwrap_or("");
            assert!(
                d.link.as_deref().is_some_and(|l| l.ends_with(anchor)),
                "{button}: {:?}",
                d.link
            );
        }
    }

    /// The other studios' toolbars and the window's own buttons, by what their tooltips say.
    #[test]
    fn every_studio_has_its_page() {
        for (button, tooltip, page) in [
            ("drawing-dimension", "Dimension (D)", "features/drawing"),
            ("drawing-line", "Line", "features/drawing"),
            ("cam-tb-toolpath", "Create toolpath", "features/cam-studio"),
            (
                "cam-tb-preview",
                "Preview operation: back plot, verify and simulate",
                "features/cam-studio",
            ),
            (
                "panel-machine-builder",
                "Machine Builder: set this assembly up as a machine for CAM",
                "features/cam-studio",
            ),
            ("pcb-route", "Route tracks (X)", "features/pcb-studio"),
            ("sch-wire", "Add a wire (W)", "features/pcb-studio"),
            ("view-measure", "Measure", "concepts/window"),
            ("document-history", "History", "concepts/window"),
            ("panel-cut-list", "Cut list", "concepts/window"),
            (
                "insert",
                "Insert parts and assemblies (I)",
                "features/assembly",
            ),
            ("explode", "Explode", "features/assembly"),
            ("variable", "Variable", "features/variable-studio"),
            (
                "render-toolbar-capture",
                "Use the model's current view as the camera",
                "features/render-studio",
            ),
        ] {
            let d = super::detail(button, tooltip).unwrap_or_else(|| panic!("{button}: no detail"));
            assert!(
                d.link.as_deref().is_some_and(|l| l.contains(page)),
                "{button}: {:?}",
                d.link
            );
        }
    }

    /// The sketch's Mirror and the Part Studio's are two tools with one name: each button gets
    /// its own page's.
    #[test]
    fn a_name_two_pages_have_is_the_toolbars_own() {
        let part = detail("mirror", "Mirror").unwrap();
        assert!(part.starts_with("Mirror copies parts"), "{part}");
        let sketch = detail("sketch-mirror", "Mirror").unwrap();
        assert!(sketch.contains("mirror line"), "{sketch}");
    }

    #[test]
    fn a_section_is_cut_at_a_table_and_after_its_list() {
        let body = [
            "",
            "First paragraph,",
            "on two lines.",
            "",
            "- **One**: an item",
            "  that goes on.",
            "- Two.",
            "",
            "Something else.",
            "",
            "- Not this.",
        ];
        assert_eq!(
            excerpt(&body),
            "First paragraph, on two lines.\n- **One**: an item that goes on.\n- Two."
        );
        assert_eq!(excerpt(&["", "| A | B |", "| --- | --- |"]), "");
        // The first block is kept whole; items that don't fit become "…".
        let long = "x".repeat(BUDGET);
        let body = [long.as_str(), "", "- An item."];
        assert_eq!(excerpt(&body), format!("{long}\n- …"));
    }

    /// A translated book's page must keep the English page's entries, or the whole page shows
    /// in English: this says which pages have drifted.
    #[test]
    fn translated_pages_have_the_english_entries() {
        let all = books();
        for (code, pages) in all.iter().filter(|(c, _)| *c != "en") {
            for (page, own) in pages {
                let english = page_in(all, "en", page)
                    .unwrap_or_else(|| panic!("{code}: {page} isn't a page of the English book"));
                assert!(
                    same_shape(own, english),
                    "{code}: docs page {page} has other headings or table rows than English's"
                );
            }
        }
    }

    /// Which toolbar tools the book says nothing about (printed, to see what to write next),
    /// and that most have their text.
    #[test]
    fn most_toolbar_tools_have_a_detail() {
        let catalog = include_str!("../../cadrs_ui/locales/en.ftl");
        let (mut with, mut without) = (0, Vec::new());
        for line in catalog.lines() {
            let Some((key, text)) = line.split_once(" = ") else {
                continue;
            };
            // The Part Studio toolbar's tools are named after their keys; the sketch toolbar's
            // are found by what their tooltips say.
            let button = if let Some(tool) = key.strip_prefix("shell-tool-") {
                tool.to_string()
            } else if let Some(tool) = key.strip_prefix("sketch-toolbar-") {
                format!("sketch-{tool}")
            } else if key.starts_with("sketch-tool-") || key.starts_with("sketch-constraint-") {
                "sketch-tool".to_string()
            } else {
                continue;
            };
            if detail(&button, text).is_some() {
                with += 1;
            } else {
                without.push(format!("{key} ({text})"));
            }
        }
        println!("no detail for: {}", without.join(", "));
        assert!(
            with >= 60,
            "{with} with a detail, {} without",
            without.len()
        );
    }
}
