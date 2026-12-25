//! Selecting files by name, extension, size and date.

use crate::ext::{extension_of, lower_into};
use crate::names::lossy_wtf8;
use crate::{NodeId, Tree};

/// Which files to show. The default matches everything; every set field must match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Part of the name, ignoring case.
    pub name_contains: Option<String>,
    /// The extension, ignoring case, with or without the dot; `""` means none.
    pub extension: Option<String>,
    /// Smallest own allocated size, inclusive.
    pub min_size: Option<u64>,
    /// Largest own allocated size, inclusive.
    pub max_size: Option<u64>,
    /// Earliest modification time (FILETIME ticks), inclusive.
    pub modified_after: Option<u64>,
    /// Latest modification time (FILETIME ticks), inclusive.
    pub modified_before: Option<u64>,
}

impl Filter {
    /// Whether the node passes the filter. A node with an unknown modification time
    /// fails any date bound.
    pub fn matches(&self, tree: &Tree, id: NodeId) -> bool {
        self.matcher().matches(tree, id)
    }

    /// The filter with its texts lower-cased once, for testing many nodes.
    pub(crate) fn matcher(&self) -> Matcher<'_> {
        Matcher {
            filter: self,
            name: self.name_contains.as_deref().map(lower),
            extension: self
                .extension
                .as_deref()
                .map(|e| lower(e.strip_prefix('.').unwrap_or(e))),
        }
    }
}

fn lower(text: &str) -> String {
    let mut out = String::new();
    lower_into(text, &mut out);
    out
}

pub(crate) struct Matcher<'a> {
    filter: &'a Filter,
    name: Option<String>,
    extension: Option<String>,
}

impl Matcher<'_> {
    pub(crate) fn matches(&self, tree: &Tree, id: NodeId) -> bool {
        let size = tree.own_allocated(id);
        if self.filter.min_size.is_some_and(|min| size < min)
            || self.filter.max_size.is_some_and(|max| size > max)
        {
            return false;
        }
        let after = self.filter.modified_after;
        let before = self.filter.modified_before;
        if after.is_some() || before.is_some() {
            let modified = tree.modified(id);
            if modified == 0
                || after.is_some_and(|a| modified < a)
                || before.is_some_and(|b| modified > b)
            {
                return false;
            }
        }
        if let Some(wanted) = &self.extension {
            let found = lossy_wtf8(extension_of(tree.name_bytes(id)));
            if lower(&found) != *wanted {
                return false;
            }
        }
        match &self.name {
            Some(part) => lower(&lossy_wtf8(tree.name_bytes(id))).contains(part.as_str()),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::wide;
    use crate::{NewNode, NodeFlags, NodeKind};

    fn add(tree: &mut Tree, name: &str, size: u64, modified: u64) -> NodeId {
        let root = tree.root();
        tree.add_child(
            root,
            &NewNode {
                name: &wide(name),
                kind: NodeKind::File,
                flags: NodeFlags::default(),
                logical: size,
                allocated: size,
                modified,
                created: 0,
                attributes: 0,
            },
        )
        .expect("add")
    }

    #[test]
    fn largest_files_applies_every_field() {
        let mut tree = Tree::new(&wide("root"));
        let movie = add(&mut tree, "Holiday.MP4", 900, 50);
        let notes = add(&mut tree, "notes.txt", 100, 10);
        let report = add(&mut tree, "보고서.TXT", 300, 30);
        let bare = add(&mut tree, ".gitignore", 5, 0);
        let find = |filter: Filter| tree.largest_files(10, &filter);

        assert_eq!(find(Filter::default()), [movie, report, notes, bare]);
        let by_name = Filter {
            name_contains: Some("HOLI".to_string()),
            ..Filter::default()
        };
        assert_eq!(find(by_name), [movie]);
        let by_extension = Filter {
            extension: Some(".Txt".to_string()),
            ..Filter::default()
        };
        assert_eq!(find(by_extension), [report, notes]);
        let none = Filter {
            extension: Some(String::new()),
            ..Filter::default()
        };
        assert_eq!(find(none), [bare]);
        let by_size = Filter {
            min_size: Some(100),
            max_size: Some(300),
            ..Filter::default()
        };
        assert_eq!(find(by_size), [report, notes]);
        let by_date = Filter {
            modified_after: Some(30),
            modified_before: Some(50),
            ..Filter::default()
        };
        assert_eq!(find(by_date), [movie, report]);
        let until = Filter {
            modified_before: Some(20),
            ..Filter::default()
        };
        assert_eq!(find(until), [notes]);
        assert_eq!(tree.largest_files(2, &Filter::default()), [movie, report]);
        assert!(tree.largest_files(0, &Filter::default()).is_empty());
    }
}
