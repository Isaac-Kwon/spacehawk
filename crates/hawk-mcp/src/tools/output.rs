//! Building results: safe names, sizes, and lists that do not get too large.

use std::fmt::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use hawk_model::format::{filetime_iso8601, human_bytes};
use hawk_model::json::Json;
use hawk_model::{NodeFlags, NodeId, NodeKind, Tree, names};
use hawk_scan::ScanResult;

/// The most bytes of JSON for all lists of a result together.
const LISTS_LIMIT: usize = 180_000;
/// The most characters of a client's text that a message repeats.
const QUOTE_LIMIT: usize = 100;
/// The same for the path of a folder that exists, which the client may want to use.
const PATH_LIMIT: usize = 1000;
/// The most characters of a whole message.
const MESSAGE_LIMIT: usize = 5000;
/// FILETIME ticks from 1601 to 1970.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// The current time in FILETIME ticks; 0, meaning unknown, if the clock is before 1970.
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_nanos() / 100).ok())
        .and_then(|ticks| ticks.checked_add(UNIX_EPOCH_TICKS))
        .unwrap_or(0)
}

/// Replaces what could hide or rearrange text: control characters, line separators, and
/// characters that are invisible or change the direction of writing.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if is_deceptive(c) { '\u{FFFD}' } else { c })
        .collect()
}

/// A message for the client, cleaned and not longer than it has to be.
pub(super) fn message(text: &str) -> String {
    let mut start: String = text.chars().take(MESSAGE_LIMIT).collect();
    if start.len() < text.len() {
        start.push('…');
    }
    clean(&start)
}

fn is_deceptive(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{AD}'
                | '\u{61C}'
                | '\u{34F}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FFA0}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                // Variation selectors and tags, which can carry a hidden text. FE0E and FE0F
                // are common in names with emoji.
                | '\u{FE00}'..='\u{FE0D}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// The start of a text of the client or the disk in quotes, for a message.
pub(super) fn quoted(text: &str) -> String {
    quoted_start(text, QUOTE_LIMIT)
}

pub(super) fn quoted_path(path: &str) -> String {
    quoted_start(path, PATH_LIMIT)
}

fn quoted_start(text: &str, limit: usize) -> String {
    let mut start: String = text.chars().take(limit).collect();
    if start.len() < text.len() {
        start.push('…');
    }
    format!("\"{}\"", clean(&start))
}

/// Backslashes for a path of Windows, on every system.
fn separator(tree: &Tree) -> char {
    let has_backslash = tree.name_lossy(tree.root()).contains(['\\', ':']);
    if has_backslash {
        '\\'
    } else {
        std::path::MAIN_SEPARATOR
    }
}

pub(super) fn path_of(tree: &Tree, id: NodeId) -> String {
    clean(&tree.path_lossy(id, separator(tree)))
}

/// A path from its names, the first of which may end with a separator.
pub(super) fn join_path(tree: &Tree, components: &[Vec<u16>]) -> String {
    let separator = separator(tree);
    let mut path = String::new();
    for name in components {
        if !path.is_empty() && !path.ends_with(separator) {
            path.push(separator);
        }
        path.push_str(&clean(&names::lossy(name)));
    }
    path
}

/// `part` of `whole` in percent with one decimal.
pub(super) fn percent(part: u64, whole: u64) -> f64 {
    let tenths = u128::from(part) * 1000 / u128::from(whole.max(1));
    tenths as f64 / 10.0
}

/// The length of the JSON text in bytes.
pub(super) fn json_len(json: &Json) -> usize {
    struct Counter(usize);
    impl Write for Counter {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.0 = self.0.saturating_add(text.len());
            Ok(())
        }
    }
    let mut counter = Counter(0);
    // Counting never fails.
    let _ = write!(counter, "{json}");
    counter.0
}

/// How much the lists of a result may still take.
pub(super) struct Room(usize);

impl Room {
    pub(super) fn new() -> Self {
        Self(LISTS_LIMIT)
    }

    /// As many of the rows as there is room for, and whether some had to be left out.
    fn fill(&mut self, rows: impl IntoIterator<Item = Json>) -> (Vec<Json>, bool) {
        let mut taken = Vec::new();
        for row in rows {
            // One more for the comma.
            let Some(left) = self.0.checked_sub(json_len(&row).saturating_add(1)) else {
                return (taken, true);
            };
            self.0 = left;
            taken.push(row);
        }
        (taken, false)
    }
}

/// A JSON object being put together.
#[derive(Default)]
pub(super) struct Fields(Vec<(String, Json)>);

impl Fields {
    /// What every result about a scan begins with.
    pub(super) fn about(result: &ScanResult) -> Self {
        let tree = &result.tree;
        Self::default()
            .with("scanned", path_of(tree, tree.root()))
            .with("estimated", result.estimated)
            .with("skipped_folders", result.skipped.len())
    }

    pub(super) fn with(mut self, key: &str, value: impl Into<Json>) -> Self {
        self.0.push((key.to_string(), value.into()));
        self
    }

    /// Adds `<name>_bytes` and the readable `<name>_human`.
    pub(super) fn size(self, name: &str, bytes: u64) -> Self {
        self.with(&format!("{name}_bytes"), bytes)
            .with(&format!("{name}_human"), human_bytes(bytes))
    }

    /// Adds a time, or null if it is unknown.
    pub(super) fn time(self, key: &str, ticks: u64) -> Self {
        self.with(key, filetime_iso8601(ticks))
    }

    /// Adds a list and how many of `total` entries are not in it.
    pub(super) fn list(
        self,
        room: &mut Room,
        key: &str,
        rows: impl IntoIterator<Item = Json>,
        total: u64,
    ) -> Self {
        let (rows, is_cut) = room.fill(rows);
        let omitted = total.saturating_sub(rows.len() as u64);
        let fields = self.with(key, rows).with("omitted", omitted);
        if is_cut {
            fields.with(
                "cut",
                "The list ends early because the result would get too large. Narrow the request.",
            )
        } else {
            fields
        }
    }

    /// Adds sentences about the result, if there are any.
    pub(super) fn notes(self, notes: Vec<String>) -> Self {
        if notes.is_empty() {
            return self;
        }
        let notes: Vec<Json> = notes.into_iter().map(Json::from).collect();
        self.with("notes", notes)
    }

    /// Adds sizes, counts, time and flags of a file or folder.
    pub(super) fn node(self, tree: &Tree, id: NodeId) -> Self {
        let mut fields = match tree.kind(id) {
            NodeKind::File => self.with("kind", "file"),
            NodeKind::Dir => self.with("kind", "folder"),
        }
        .size("allocated", tree.total_allocated(id))
        .with("logical_bytes", tree.total_logical(id));
        if tree.kind(id) == NodeKind::Dir {
            fields = fields
                .with("files", tree.file_count(id))
                .with("folders", tree.dir_count(id));
        }
        fields = fields.time("modified", tree.modified(id));
        let flags = flags(tree.flags(id));
        if flags.is_empty() {
            fields
        } else {
            fields.with("flags", flags)
        }
    }

    pub(super) fn json(self) -> Json {
        Json::Object(self.0)
    }
}

/// The flags that tell something about an entry. That sizes are estimated is said once for
/// the whole result.
fn flags(flags: NodeFlags) -> Vec<Json> {
    [
        (NodeFlags::LINK, "link"),
        (NodeFlags::REPARSE_OTHER, "reparse_point"),
        (NodeFlags::ONLINE_ONLY, "online_only"),
        (NodeFlags::SPARSE, "sparse"),
        (NodeFlags::COMPRESSED, "compressed"),
        (NodeFlags::UNREADABLE, "unreadable"),
        (NodeFlags::HARD_LINK, "hard_link"),
        (NodeFlags::ENTRIES_MISSING, "entries_missing"),
        (NodeFlags::ENTRIES_LOST, "entries_lost"),
    ]
    .into_iter()
    .filter(|&(flag, _)| flags.contains(flag))
    .map(|(_, name)| name.into())
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deceptive_characters_are_replaced() {
        assert_eq!(
            clean("a\u{202E}b\n\u{200B}\u{1B}\u{E0041}\u{85}.txt"),
            "a\u{FFFD}b\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}.txt"
        );
        assert_eq!(clean("보고서 é 日本 ☺️.txt"), "보고서 é 日本 ☺️.txt");
        assert_eq!(quoted("a\n"), "\"a\u{FFFD}\"");
        assert_eq!(quoted(&"é".repeat(101)).chars().count(), 103);
    }

    #[test]
    fn lists_end_when_the_room_is_used_up() {
        let mut room = Room::new();
        let rows = (0..500).map(|_| Json::from("x".repeat(1000)));
        let json = Fields::default()
            .list(&mut room, "entries", rows, 600)
            .json();
        let Some(Json::Array(entries)) = json.get("entries") else {
            panic!("no list");
        };
        // 1000 characters, two quotes and a comma.
        assert_eq!(entries.len(), LISTS_LIMIT / 1003);
        let omitted = 600 - entries.len();
        assert_eq!(json.get("omitted"), Some(&omitted.into()));
        assert!(json.get("cut").is_some());
        assert!(json_len(&json) < LISTS_LIMIT + 1000);
        assert_eq!(json_len(&json), json.to_string().len());

        // Nothing fits any more, but short lists are complete.
        let json = Fields::default().list(&mut Room::new(), "e", [Json::Null], 1);
        assert_eq!(json.json().to_string(), r#"{"e":[null],"omitted":0}"#);
    }

    #[test]
    fn percentages_have_one_decimal() {
        assert_eq!(percent(1, 3), 33.3);
        assert_eq!(percent(0, 0), 0.0);
        assert_eq!(percent(u64::MAX, u64::MAX), 100.0);
    }
}
