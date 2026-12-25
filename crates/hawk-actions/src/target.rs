//! What the scan knew about an item to delete.

use std::ops::Range;
use std::sync::Arc;

use hawk_model::{NodeFlags, NodeId, NodeKind, Tree};

/// Folders with more entries than this are not deleted, to bound time and memory.
const MAX_CONTENTS: usize = 2_000_000;

/// An item of a scan, with everything needed to recognize it on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The full path in UTF-16.
    pub path: Vec<u16>,
    pub is_dir: bool,
    /// A symbolic link or junction.
    pub is_link: bool,
    /// Logical size; for a folder that of everything in it.
    pub size: u64,
    /// FILETIME ticks; 0 if unknown, and then the item is refused.
    pub created: u64,
    /// FILETIME ticks; 0 if unknown, and then the item is refused.
    pub modified: u64,
    pub attributes: u32,
    /// Allocated size, for display. It cannot be checked against the disk.
    pub allocated: u64,
    /// 1 for a file; for a folder the number of files in it.
    pub files: u64,
    /// For a folder, every entry below it. `None` if the scan could not read all of it or
    /// there are too many; the folder is then refused.
    pub contents: Option<Arc<Contents>>,
}

impl Target {
    /// Takes an item from a scan. For a folder this copies the names, sizes and times of
    /// everything in it, so call it off the UI thread for large folders.
    pub fn from_tree(tree: &Tree, id: NodeId) -> Target {
        let is_dir = tree.kind(id) == NodeKind::Dir;
        Target {
            path: full_path(tree, id),
            is_dir,
            is_link: tree.flags(id).contains(NodeFlags::LINK),
            size: tree.total_logical(id),
            created: tree.created(id),
            modified: tree.modified(id),
            attributes: tree.attributes(id),
            allocated: tree.total_allocated(id),
            files: if is_dir { tree.file_count(id) } else { 1 },
            contents: is_dir
                .then(|| Contents::from_tree(tree, id))
                .flatten()
                .map(Arc::new),
        }
    }

    /// The path for display; invalid UTF-16 is replaced.
    pub fn path_lossy(&self) -> String {
        String::from_utf16_lossy(&self.path)
    }
}

/// The names from the last one that is a whole path (`C:\`, or the folder scanned)
/// downwards. A tree joined from several drives has a synthetic root above those.
fn full_path(tree: &Tree, id: NodeId) -> Vec<u16> {
    const BACKSLASH: u16 = b'\\' as u16;
    const COLON: u16 = b':' as u16;
    let names = tree.path_components(id);
    let start = names
        .iter()
        .rposition(|name| matches!(name.as_slice(), [_, COLON, BACKSLASH, ..]))
        .unwrap_or(0);
    let mut path: Vec<u16> = Vec::new();
    for name in names.iter().skip(start) {
        if path.last().is_some_and(|&last| last != BACKSLASH) {
            path.push(BACKSLASH);
        }
        path.extend_from_slice(name);
    }
    path
}

/// Everything below a folder as the scan saw it.
#[derive(Debug, PartialEq, Eq)]
pub struct Contents {
    /// Breadth first, so that the entries of one folder are adjacent, sorted by name.
    items: Vec<Known>,
    top: Range<usize>,
}

/// One entry below a folder.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Known {
    pub(crate) name: Box<[u16]>,
    pub(crate) is_dir: bool,
    pub(crate) is_link: bool,
    pub(crate) size: u64,
    pub(crate) created: u64,
    pub(crate) modified: u64,
    pub(crate) attributes: u32,
    /// Where the entries of this folder are.
    pub(crate) children: Range<usize>,
}

impl Contents {
    fn from_tree(tree: &Tree, root: NodeId) -> Option<Self> {
        if tree.flags(root).contains(NodeFlags::UNREADABLE) {
            return None;
        }
        let mut ids = Vec::new();
        let mut items = Vec::new();
        let top = append(tree, root, &mut ids, &mut items)?;
        let mut next = 0;
        while let Some(&id) = ids.get(next) {
            if tree.kind(id) == NodeKind::Dir {
                let children = append(tree, id, &mut ids, &mut items)?;
                if let Some(item) = items.get_mut(next) {
                    item.children = children;
                }
            }
            next += 1;
        }
        Some(Self { items, top })
    }

    pub(crate) fn items(&self) -> &[Known] {
        &self.items
    }

    pub(crate) fn top(&self) -> Range<usize> {
        self.top.clone()
    }

    pub(crate) fn slice(&self, range: Range<usize>) -> &[Known] {
        self.items.get(range).unwrap_or_default()
    }
}

/// Appends the children of `parent`; `None` if the contents cannot be used.
fn append(
    tree: &Tree,
    parent: NodeId,
    ids: &mut Vec<NodeId>,
    items: &mut Vec<Known>,
) -> Option<Range<usize>> {
    let mut children: Vec<(Vec<u16>, NodeId)> = tree
        .children(parent)
        .into_iter()
        .map(|id| (tree.name_wide(id), id))
        .collect();
    children.sort_unstable();
    let start = items.len();
    if start.checked_add(children.len())? > MAX_CONTENTS {
        return None;
    }
    for (name, id) in children {
        let flags = tree.flags(id);
        if flags.contains(NodeFlags::UNREADABLE) {
            return None;
        }
        ids.push(id);
        items.push(Known {
            name: name.into_boxed_slice(),
            is_dir: tree.kind(id) == NodeKind::Dir,
            is_link: flags.contains(NodeFlags::LINK),
            size: tree.own_logical(id),
            created: tree.created(id),
            modified: tree.modified(id),
            attributes: tree.attributes(id),
            children: 0..0,
        });
    }
    Some(start..items.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use hawk_model::NewNode;
    use hawk_model::names::wide;
    use hawk_platform::fs::attr;

    use super::*;

    pub(crate) fn node(name: &[u16], kind: NodeKind, size: u64) -> NewNode<'_> {
        NewNode {
            name,
            kind,
            flags: NodeFlags::default(),
            logical: size,
            allocated: size,
            modified: 5,
            created: 4,
            attributes: match kind {
                NodeKind::Dir => attr::DIRECTORY,
                NodeKind::File => attr::ARCHIVE,
            },
        }
    }

    /// A target file of 10 bytes at `path`.
    pub(crate) fn file_target(path: &str) -> Target {
        let (folder, name) = path.rsplit_once('\\').expect("a full path");
        let mut tree = Tree::new(&wide(&format!(r"{folder}\")));
        let name = wide(name);
        let id = tree
            .add_child(tree.root(), &node(&name, NodeKind::File, 10))
            .expect("add");
        Target::from_tree(&tree, id)
    }

    #[test]
    fn copies_a_folder_and_its_contents() {
        let mut tree = Tree::new(&wide(r"C:\"));
        let (dir, b, a, sub) = (wide("dir"), wide("b"), wide("a"), wide("sub"));
        let dir = tree
            .add_child(tree.root(), &node(&dir, NodeKind::Dir, 0))
            .expect("dir");
        tree.add_child(dir, &node(&b, NodeKind::File, 2))
            .expect("b");
        let sub = tree
            .add_child(dir, &node(&sub, NodeKind::Dir, 0))
            .expect("sub");
        tree.add_child(sub, &node(&a, NodeKind::File, 3))
            .expect("a");
        let target = Target::from_tree(&tree, dir);
        assert_eq!(target.path_lossy(), r"C:\dir");
        assert_eq!((target.size, target.files), (5, 2));
        let contents = target.contents.as_ref().expect("contents");
        let top = contents.slice(contents.top());
        assert_eq!(top.len(), 2);
        let last = top.last().expect("sub");
        assert_eq!(&*last.name, wide("sub").as_slice());
        let inner = contents.slice(last.children.clone());
        assert_eq!(inner.first().map(|item| item.size), Some(3));

        tree.set_flags(sub, NodeFlags::UNREADABLE);
        assert_eq!(Target::from_tree(&tree, dir).contents, None);
    }

    #[test]
    fn skips_a_synthetic_root_above_the_drives() {
        let mut tree = Tree::new(&wide("Computer"));
        let (drive, name) = (wide(r"D:\"), wide("x"));
        let drive = tree
            .add_child(tree.root(), &node(&drive, NodeKind::Dir, 0))
            .expect("drive");
        let id = tree
            .add_child(drive, &node(&name, NodeKind::File, 1))
            .expect("x");
        assert_eq!(Target::from_tree(&tree, id).path_lossy(), r"D:\x");
        assert_eq!(Target::from_tree(&tree, drive).path_lossy(), r"D:\");
    }
}
