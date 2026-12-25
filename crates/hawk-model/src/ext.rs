//! Totals per file extension.

use std::collections::HashMap;

use crate::names::lossy_wtf8;
use crate::{NodeId, Tree};

/// The files of one extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStat {
    /// Lower case, without the dot; empty for files with no extension.
    pub extension: String,
    pub files: u64,
    pub logical: u64,
    pub allocated: u64,
}

/// The part after the last dot. A dot at the very start of a name does not begin an
/// extension, so `.gitignore` has none.
pub(crate) fn extension_of(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&byte| byte == b'.') {
        Some(dot) if dot > 0 => name.get(dot + 1..).unwrap_or_default(),
        _ => &[],
    }
}

/// Replaces `out` with the lower-case form of `text`.
pub(crate) fn lower_into(text: &str, out: &mut String) {
    out.clear();
    out.extend(text.chars().flat_map(char::to_lowercase));
}

impl Tree {
    /// Totals per extension over all files, largest allocated size first.
    pub fn extension_stats(&self) -> Vec<ExtensionStat> {
        stats_of(self, self.file_ids())
    }
}

/// Totals per extension over `files`, largest allocated size first.
pub(crate) fn stats_of(tree: &Tree, files: impl Iterator<Item = NodeId>) -> Vec<ExtensionStat> {
    let mut totals: HashMap<String, ExtensionStat> = HashMap::new();
    let mut key = String::new();
    for id in files {
        lower_into(&lossy_wtf8(extension_of(tree.name_bytes(id))), &mut key);
        let logical = tree.own_logical(id);
        let allocated = tree.own_allocated(id);
        // The key is copied only the first time an extension is seen.
        if let Some(stat) = totals.get_mut(&key) {
            stat.files += 1;
            stat.logical = stat.logical.saturating_add(logical);
            stat.allocated = stat.allocated.saturating_add(allocated);
        } else {
            totals.insert(
                key.clone(),
                ExtensionStat {
                    extension: key.clone(),
                    files: 1,
                    logical,
                    allocated,
                },
            );
        }
    }
    let mut stats: Vec<ExtensionStat> = totals.into_values().collect();
    stats.sort_by(|a, b| {
        (b.allocated, b.logical)
            .cmp(&(a.allocated, a.logical))
            .then_with(|| a.extension.cmp(&b.extension))
    });
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::wide;
    use crate::{NewNode, NodeFlags, NodeKind};

    #[test]
    fn finds_extensions() {
        assert_eq!(extension_of(b"a.tar.gz"), b"gz");
        assert_eq!(extension_of(b".gitignore"), b"");
        assert_eq!(extension_of(b"name."), b"");
        assert_eq!(extension_of(b"name"), b"");
        assert_eq!(extension_of(b""), b"");
    }

    #[test]
    fn groups_files_ignoring_case_and_folders() {
        let mut tree = Tree::new(&wide("root"));
        let root = tree.root();
        let entries = [
            ("a.LOG", NodeKind::File, 10, 4096),
            ("b.log", NodeKind::File, 20, 4096),
            ("big.bin", NodeKind::File, 9000, 12_288),
            ("readme", NodeKind::File, 1, 0),
            ("folder.log", NodeKind::Dir, 0, 0),
        ];
        for (name, kind, logical, allocated) in entries {
            tree.add_child(
                root,
                &NewNode {
                    name: &wide(name),
                    kind,
                    flags: NodeFlags::default(),
                    logical,
                    allocated,
                    modified: 0,
                    created: 0,
                    attributes: 0,
                },
            )
            .expect("add");
        }
        let stat = |extension: &str, files, logical, allocated| ExtensionStat {
            extension: extension.to_string(),
            files,
            logical,
            allocated,
        };
        assert_eq!(
            tree.extension_stats(),
            [
                stat("bin", 1, 9000, 12_288),
                stat("log", 2, 30, 8192),
                stat("", 1, 1, 0),
            ]
        );
    }
}
