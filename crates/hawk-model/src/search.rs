//! Finding files and folders by name or path.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::ext::lower_into;
use crate::names::lossy_wtf8;
use crate::{NodeId, NodeKind, Tree};

/// How many entries are tested between two looks at whether the search is still wanted.
const CANCEL_INTERVAL: u32 = 4096;

/// What is typed to search, as words that must all match. Upper and lower case are the same.
///
/// Spaces separate words, except between double quotes. `*` stands for any characters, also
/// none, and `?` for one character; as neither can be part of a Windows name, they keep this
/// meaning in quotes.
///
/// - A word is compared with the name: it matches any part of the name, or with `*` or `?`
///   the whole name.
/// - A word with `\` or `/` is compared with the path below the scanned root, which is seen
///   as `\folder\name`. It matches any part of that path, so `\foo` finds what begins with
///   "foo", `foo\` finds what is anywhere in a folder whose name ends in "foo", and `\foo\`
///   what is in the folder "foo". With `*` or `?` it must match the whole path, where `*`
///   also stands for `\`: `src\*.rs` finds the files in the topmost "src", `*\src\*.rs`
///   those in every "src".
/// - A word that begins with the path of the scanned root, such as `C:\Users` in a scan of
///   `C:\`, must match from the beginning of the path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// In lower case, with `\` for every `/`. None is empty.
    words: Vec<String>,
}

impl Query {
    /// Reads a line of text. Every text is a query; a missing second quote is added.
    pub fn parse(text: &str) -> Query {
        let mut words = Vec::new();
        let mut word = String::new();
        let mut in_quotes = false;
        for c in text.chars() {
            match c {
                '"' => in_quotes = !in_quotes,
                c if c.is_whitespace() && !in_quotes => words.push(std::mem::take(&mut word)),
                '/' => word.push('\\'),
                c => word.push(c),
            }
        }
        words.push(word);
        words.retain(|word| !word.is_empty());
        for word in &mut words {
            *word = lower(word);
        }
        Query { words }
    }

    /// Whether there is nothing to search for. Such a query finds nothing.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
}

/// Which entries to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kinds {
    #[default]
    All,
    Files,
    Folders,
}

impl Kinds {
    fn include(self, kind: NodeKind) -> bool {
        match self {
            Self::All => true,
            Self::Files => kind == NodeKind::File,
            Self::Folders => kind == NodeKind::Dir,
        }
    }
}

/// The result of [`search`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The largest matches: by allocated size, then by logical size, then in the order of
    /// the tree. For a folder these are the sizes of everything in it.
    pub entries: Vec<NodeId>,
    /// All matching files, also those that the limit left out.
    pub files: u64,
    /// All matching folders, also those that the limit left out.
    pub folders: u64,
    /// The allocated size of all matches. A match inside a matching folder adds nothing,
    /// because the folder contains it.
    pub allocated: u64,
}

impl Found {
    /// The number of all matches.
    pub fn count(&self) -> u64 {
        self.files.saturating_add(self.folders)
    }
}

/// Finds the files and folders that match `query` and returns the `limit` largest.
///
/// The root and the drives of a joined tree are never found. `is_outdated` is asked now and
/// then; when it says yes, the search ends with `None`.
///
/// Takes time in proportion to the names in the tree, or to the paths if a word of the query
/// needs them, and memory in proportion to `limit` and the depth of the tree.
pub fn search(
    tree: &Tree,
    query: &Query,
    kinds: Kinds,
    limit: usize,
    is_outdated: &dyn Fn() -> bool,
) -> Option<Found> {
    let mut found = Found::default();
    if query.is_empty() {
        return Some(found);
    }
    let matcher = Matcher::new(tree, query);
    let needs_path = !matcher.paths.is_empty();
    let mut name = String::new();
    // The lower-case path of the open folder, if a word needs it.
    let mut path = String::new();
    // A min-heap: the top is the weakest candidate. Older nodes win ties.
    let mut heap = BinaryHeap::new();
    let mut until_check = CANCEL_INTERVAL;
    // The folders from the root to the current entry. No recursion, as folders may be nested
    // deeper than the call stack allows.
    let mut open = vec![Level {
        next: tree.first_child(tree.root()),
        path_length: 0,
        in_match: false,
        is_top: tree.is_joined(),
    }];
    while let Some(level) = open.last_mut() {
        let Some(id) = level.next else {
            open.pop();
            continue;
        };
        level.next = tree.next_sibling(id);
        let (path_length, in_match, is_top) = (level.path_length, level.in_match, level.is_top);

        until_check -= 1;
        if until_check == 0 {
            if is_outdated() {
                return None;
            }
            until_check = CANCEL_INTERVAL;
        }

        let kind = tree.kind(id);
        let is_wanted = !is_top && kinds.include(kind);
        if is_wanted || needs_path {
            lower_into(&lossy_wtf8(tree.name_bytes(id)), &mut name);
        }
        if needs_path {
            path.truncate(path_length);
            // The name of a drive in a joined tree ends with a separator.
            if !path.ends_with('\\') {
                path.push('\\');
            }
            path.push_str(&name);
        }
        let matches = is_wanted && matcher.matches(&name, &path);
        if matches {
            match kind {
                NodeKind::File => found.files += 1,
                NodeKind::Dir => found.folders += 1,
            }
            let allocated = tree.total_allocated(id);
            if !in_match {
                found.allocated = found.allocated.saturating_add(allocated);
            }
            let candidate = Reverse((allocated, tree.total_logical(id), Reverse(id)));
            if heap.len() < limit {
                heap.push(candidate);
            } else if let Some(mut weakest) = heap.peek_mut()
                && candidate < *weakest
            {
                *weakest = candidate;
            }
        }
        if let Some(child) = tree.first_child(id) {
            open.push(Level {
                next: Some(child),
                path_length: path.len(),
                in_match: in_match || matches,
                is_top: false,
            });
        }
    }
    found.entries = heap
        .into_sorted_vec()
        .into_iter()
        .map(|Reverse((_, _, Reverse(id)))| id)
        .collect();
    Some(found)
}

/// A folder whose entries are being tested.
struct Level {
    /// The next entry to test.
    next: Option<NodeId>,
    /// The length of the path of the folder.
    path_length: usize,
    /// The folder or one above it matches.
    in_match: bool,
    /// The entries are the drives of a joined tree.
    is_top: bool,
}

/// The words of a query, prepared for one tree.
struct Matcher {
    names: Vec<Test>,
    /// Compared with `\folder\name`.
    paths: Vec<Test>,
}

enum Test {
    Contains(String),
    StartsWith(String),
    Wildcards(Vec<char>),
}

impl Matcher {
    fn new(tree: &Tree, query: &Query) -> Matcher {
        // In a joined tree the paths below the root begin with the drives already.
        let root = if tree.is_joined() {
            String::new()
        } else {
            lower(&tree.name_lossy(tree.root())).replace('/', "\\")
        };
        let root = root.trim_end_matches('\\');
        let (mut names, mut paths) = (Vec::new(), Vec::new());
        for word in &query.words {
            if !word.contains('\\') {
                names.push(if has_wildcards(word) {
                    Test::Wildcards(pattern(word))
                } else {
                    Test::Contains(word.clone())
                });
                continue;
            }
            let below_root = word
                .strip_prefix(root)
                .filter(|rest| !root.is_empty() && rest.starts_with('\\'));
            let word = below_root.unwrap_or(word);
            paths.push(if has_wildcards(word) {
                // The paths begin with a separator, which nobody would type.
                let whole = if word.starts_with(['\\', '*']) {
                    pattern(word)
                } else {
                    pattern(&format!("\\{word}"))
                };
                Test::Wildcards(whole)
            } else if below_root.is_some() {
                Test::StartsWith(word.to_string())
            } else {
                Test::Contains(word.to_string())
            });
        }
        Matcher { names, paths }
    }

    fn matches(&self, name: &str, path: &str) -> bool {
        self.names.iter().all(|test| test.matches(name))
            && self.paths.iter().all(|test| test.matches(path))
    }
}

impl Test {
    fn matches(&self, text: &str) -> bool {
        match self {
            Self::Contains(part) => text.contains(part.as_str()),
            Self::StartsWith(start) => text.starts_with(start.as_str()),
            Self::Wildcards(pattern) => matches_wildcards(pattern, text),
        }
    }
}

fn lower(text: &str) -> String {
    let mut out = String::new();
    lower_into(text, &mut out);
    out
}

fn has_wildcards(word: &str) -> bool {
    word.contains(['*', '?'])
}

/// The characters of a pattern. Several `*` in a row mean the same as one.
fn pattern(word: &str) -> Vec<char> {
    let mut pattern: Vec<char> = word.chars().collect();
    pattern.dedup_by(|a, b| *a == '*' && *b == '*');
    pattern
}

/// Whether the whole text matches a pattern with `*` and `?`.
///
/// After a mismatch only the last `*` has to take one more character: what an earlier one
/// takes makes no difference once the part behind it was found. So this needs at most as many
/// steps as the length of the pattern times that of the text.
fn matches_wildcards(pattern: &[char], text: &str) -> bool {
    let mut rest = text.chars();
    let mut at = 0;
    // The position behind the last `*`, and the text from where it was tried last.
    let mut retry: Option<(usize, std::str::Chars<'_>)> = None;
    loop {
        if pattern.get(at) == Some(&'*') {
            at += 1;
            if at == pattern.len() {
                return true;
            }
            retry = Some((at, rest.clone()));
            continue;
        }
        let fits = match (pattern.get(at), rest.next()) {
            (None, None) => return true,
            // The text is too short, whatever the last `*` takes.
            (Some(_), None) => return false,
            (Some(&wanted), Some(c)) => wanted == '?' || wanted == c,
            (None, Some(_)) => false,
        };
        if fits {
            at += 1;
            continue;
        }
        let Some((behind, from)) = &mut retry else {
            return false;
        };
        from.next();
        at = *behind;
        rest = from.clone();
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
