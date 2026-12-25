//! Writing a tree as CSV or JSON.
//!
//! Rows are written while walking the tree, parents before their children, so the extra
//! memory depends only on how deep the folders are nested.
//!
//! **CSV** follows RFC 4180: a header, CRLF line ends, and quotes where they are needed. A
//! text that a spreadsheet could take for a formula gets an apostrophe in front. A text that
//! starts with an apostrophe gets another one, so removing one leading apostrophe always
//! gives the original back.
//!
//! **JSON** is one object: `format`, `version`, `estimated` and the array `entries`, with one
//! entry per line and the same fields as the CSV columns.
//!
//! Windows names need not be valid UTF-16. In both formats each invalid unit is shown as
//! U+FFFD in `path` and the row has the flag `invalid-utf16`. In JSON such an entry has the
//! extra field `path_utf16`, the exact path as an array of UTF-16 code units.
//!
//! Unknown times are empty in CSV and `null` in JSON, as is the file count of a file.

use std::io::{self, BufWriter, Write};

use crate::format::filetime_iso8601;
use crate::names::{decode_wtf8, lossy_wtf8};
use crate::{Filter, NodeFlags, NodeId, NodeKind, Tree};

/// Bytes collected before they are passed on.
const BUFFER: usize = 1 << 16;

const HEADER: &str = "path,kind,allocated,logical,files,modified,created,attributes,flags\r\n";

const FLAG_NAMES: [(NodeFlags, &str); 10] = [
    (NodeFlags::LINK, "link"),
    (NodeFlags::REPARSE_OTHER, "reparse-point"),
    (NodeFlags::ONLINE_ONLY, "online-only"),
    (NodeFlags::SPARSE, "sparse"),
    (NodeFlags::COMPRESSED, "compressed"),
    (NodeFlags::UNREADABLE, "unreadable"),
    (NodeFlags::ESTIMATED, "estimated"),
    (NodeFlags::RESIDENT_GUESS, "resident-guess"),
    (NodeFlags::ENTRIES_MISSING, "entries-missing"),
    (NodeFlags::ENTRIES_LOST, "entries-lost"),
];

/// What to export and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOptions {
    /// Leave out files. Cannot be combined with a filter.
    pub folders_only: bool,
    /// Export only this node and everything below it.
    pub root: Option<NodeId>,
    /// Export only the matching files. Folders are then left out, because their totals would
    /// include files that do not match.
    pub filter: Option<Filter>,
    /// The allocated sizes of the scan are estimates. Marks the folders, whose totals are
    /// then estimates too; every file carries its own flag.
    pub estimated: bool,
    /// Start a CSV file with a byte order mark. Without it Excel misreads names that are not
    /// ASCII. JSON never has one.
    pub bom: bool,
    /// Placed between the names of a path.
    pub separator: char,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            folders_only: false,
            root: None,
            filter: None,
            estimated: false,
            bom: true,
            separator: '\\',
        }
    }
}

/// Writes the tree as CSV. Fails with `InvalidInput` if the options contradict each other
/// or the tree.
pub fn write_csv(tree: &Tree, options: &ExportOptions, out: &mut dyn Write) -> io::Result<()> {
    check(tree, options)?;
    let mut out = BufWriter::with_capacity(BUFFER, out);
    if options.bom {
        out.write_all("\u{FEFF}".as_bytes())?;
    }
    out.write_all(HEADER.as_bytes())?;
    for_each_row(tree, options, |row| {
        csv_text(&mut out, &lossy_wtf8(row.path))?;
        write!(
            out,
            ",{},{},{},",
            row.kind(),
            tree.total_allocated(row.id),
            tree.total_logical(row.id)
        )?;
        if let Some(files) = row.files() {
            write!(out, "{files}")?;
        }
        write!(
            out,
            ",{},{},{},",
            filetime_iso8601(tree.modified(row.id)).unwrap_or_default(),
            filetime_iso8601(tree.created(row.id)).unwrap_or_default(),
            tree.attributes(row.id)
        )?;
        for (index, flag) in row.flags().enumerate() {
            let space = if index == 0 { "" } else { " " };
            write!(out, "{space}{flag}")?;
        }
        out.write_all(b"\r\n")
    })?;
    out.flush()
}

/// Writes the tree as JSON. Fails with `InvalidInput` if the options contradict each other
/// or the tree.
pub fn write_json(tree: &Tree, options: &ExportOptions, out: &mut dyn Write) -> io::Result<()> {
    check(tree, options)?;
    let mut out = BufWriter::with_capacity(BUFFER, out);
    write!(
        out,
        "{{\"format\":\"spacehawk-export\",\"version\":1,\"estimated\":{},\"entries\":[",
        options.estimated
    )?;
    let mut first = true;
    for_each_row(tree, options, |row| {
        let start = if first { "\n" } else { ",\n" };
        out.write_all(start.as_bytes())?;
        first = false;
        out.write_all(b"{\"path\":")?;
        json_text(&mut out, &lossy_wtf8(row.path))?;
        if !row.is_valid_utf16() {
            out.write_all(b",\"path_utf16\":[")?;
            for (index, unit) in decode_wtf8(row.path).into_iter().enumerate() {
                let comma = if index == 0 { "" } else { "," };
                write!(out, "{comma}{unit}")?;
            }
            out.write_all(b"]")?;
        }
        write!(
            out,
            ",\"kind\":\"{}\",\"allocated\":{},\"logical\":{},\"files\":",
            row.kind(),
            tree.total_allocated(row.id),
            tree.total_logical(row.id)
        )?;
        match row.files() {
            Some(files) => write!(out, "{files}")?,
            None => out.write_all(b"null")?,
        }
        for (key, ticks) in [
            ("modified", tree.modified(row.id)),
            ("created", tree.created(row.id)),
        ] {
            match filetime_iso8601(ticks) {
                Some(time) => write!(out, ",\"{key}\":\"{time}\"")?,
                None => write!(out, ",\"{key}\":null")?,
            }
        }
        write!(
            out,
            ",\"attributes\":{},\"flags\":[",
            tree.attributes(row.id)
        )?;
        for (index, flag) in row.flags().enumerate() {
            let comma = if index == 0 { "" } else { "," };
            write!(out, "{comma}\"{flag}\"")?;
        }
        out.write_all(b"]}")
    })?;
    out.write_all(b"\n]}\n")?;
    out.flush()
}

fn check(tree: &Tree, options: &ExportOptions) -> io::Result<()> {
    let problem = if options.folders_only && options.filter.is_some() {
        "a filter selects files, so it cannot be combined with exporting only folders"
    } else if options.root.is_some_and(|id| id.0 as usize >= tree.len()) {
        "the entry to export does not exist"
    } else {
        return Ok(());
    };
    Err(io::Error::new(io::ErrorKind::InvalidInput, problem))
}

/// One entry to write.
struct Row<'a> {
    tree: &'a Tree,
    id: NodeId,
    /// The full path in the stored (WTF-8) form.
    path: &'a [u8],
    /// Whether folder totals are estimates.
    estimated: bool,
}

impl Row<'_> {
    fn is_folder(&self) -> bool {
        self.tree.kind(self.id) == NodeKind::Dir
    }

    fn kind(&self) -> &'static str {
        if self.is_folder() { "folder" } else { "file" }
    }

    /// The number of files below a folder.
    fn files(&self) -> Option<u64> {
        self.is_folder().then(|| self.tree.file_count(self.id))
    }

    fn is_valid_utf16(&self) -> bool {
        std::str::from_utf8(self.path).is_ok()
    }

    fn flags(&self) -> impl Iterator<Item = &'static str> {
        let mut flags = self.tree.flags(self.id);
        if self.estimated && self.is_folder() {
            flags = flags.union(NodeFlags::ESTIMATED);
        }
        let invalid = (!self.is_valid_utf16()).then_some("invalid-utf16");
        FLAG_NAMES
            .into_iter()
            .filter(move |&(flag, _)| flags.contains(flag))
            .map(|(_, name)| name)
            .chain(invalid)
    }
}

/// Calls `write` for every selected node, parents first and siblings in their order.
fn for_each_row(
    tree: &Tree,
    options: &ExportOptions,
    mut write: impl FnMut(&Row<'_>) -> io::Result<()>,
) -> io::Result<()> {
    let matcher = options.filter.as_ref().map(Filter::matcher);
    let start = options.root.unwrap_or_else(|| tree.root());

    let mut separator = [0_u8; 4];
    let separator: &[u8] = options.separator.encode_utf8(&mut separator).as_bytes();
    // The root of several joined scans is a label, not a folder.
    let is_label = |id: NodeId| tree.is_joined() && id == tree.root();
    let push = |path: &mut Vec<u8>, id: NodeId| {
        if is_label(id) {
            return;
        }
        // A root such as `C:\` already ends with a separator.
        if !path.is_empty() && !path.ends_with(separator) {
            path.extend_from_slice(separator);
        }
        path.extend_from_slice(tree.name_bytes(id));
    };

    let mut above: Vec<NodeId> =
        std::iter::successors(tree.parent(start), |&id| tree.parent(id)).collect();
    above.reverse();
    let mut path = Vec::new();
    for id in above {
        push(&mut path, id);
    }

    // The length of `path` before each open folder was added to it.
    let mut open: Vec<usize> = Vec::new();
    let mut current = start;
    loop {
        let is_folder = tree.kind(current) == NodeKind::Dir;
        let selected = match &matcher {
            Some(matcher) => !is_folder && matcher.matches(tree, current),
            None => is_folder || !options.folders_only,
        };
        if is_folder || selected {
            let before = path.len();
            push(&mut path, current);
            if selected && !is_label(current) {
                write(&Row {
                    tree,
                    id: current,
                    path: &path,
                    estimated: options.estimated,
                })?;
            }
            if let Some(child) = tree.first_child(current) {
                open.push(before);
                current = child;
                continue;
            }
            path.truncate(before);
        }
        // On to the next sibling, of this node or of the closest folder above that has one.
        loop {
            if current == start {
                return Ok(());
            }
            if let Some(next) = tree.next_sibling(current) {
                current = next;
                break;
            }
            let (Some(parent), Some(before)) = (tree.parent(current), open.pop()) else {
                return Ok(());
            };
            path.truncate(before);
            current = parent;
        }
    }
}

/// Writes a text cell, disarmed and quoted as far as needed.
fn csv_text(out: &mut impl Write, text: &str) -> io::Result<()> {
    // Excel also accepts the full-width forms of the operators in East Asian locales.
    let disarm = text.starts_with([
        '=', '+', '-', '@', '\t', '\r', '\n', '\'', '\u{FF1D}', '\u{FF0B}', '\u{FF0D}', '\u{FF20}',
    ]);
    // Semicolons and tabs separate cells in some locales, and outer spaces may be dropped.
    let quote = text.contains(['"', ',', ';', '\t', '\r', '\n'])
        || text.starts_with(' ')
        || text.ends_with(' ');
    if quote {
        out.write_all(b"\"")?;
    }
    if disarm {
        out.write_all(b"'")?;
    }
    for (index, part) in text.split('"').enumerate() {
        if index > 0 {
            out.write_all(b"\"\"")?;
        }
        out.write_all(part.as_bytes())?;
    }
    if quote {
        out.write_all(b"\"")?;
    }
    Ok(())
}

/// Writes a JSON string with its quotes.
fn json_text(out: &mut impl Write, text: &str) -> io::Result<()> {
    out.write_all(b"\"")?;
    let must_escape = |c: char| c < ' ' || c == '"' || c == '\\' || c == '\u{7F}';
    for part in text.split_inclusive(must_escape) {
        let (plain, special) = match part.char_indices().next_back() {
            Some((at, c)) if must_escape(c) => (part.get(..at).unwrap_or_default(), Some(c)),
            _ => (part, None),
        };
        out.write_all(plain.as_bytes())?;
        match special {
            Some(c @ ('"' | '\\')) => write!(out, "\\{c}")?,
            Some(c) => write!(out, "\\u{:04x}", u32::from(c))?,
            None => {}
        }
    }
    out.write_all(b"\"")
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
