//! Facts about one entry: what its attributes mean, and what a folder holds.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::ext::stats_of;
use crate::{ExtensionStat, NodeFlags, NodeId, NodeKind, Tree};

/// A Windows file attribute worth telling the user about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attribute {
    ReadOnly,
    Hidden,
    System,
    Archive,
    Temporary,
    Sparse,
    Compressed,
    Encrypted,
    /// Some or all of the content is not on this computer.
    OnlineOnly,
    /// To be kept on this computer.
    Pinned,
    /// May be replaced by an online-only placeholder.
    Unpinned,
    ReparsePoint,
    NotIndexed,
}

impl Attribute {
    /// Every attribute with the bits of which any one means it, in the order shown.
    pub const ALL: [(Self, u32); 13] = [
        (Self::ReadOnly, 0x1),
        (Self::Hidden, 0x2),
        (Self::System, 0x4),
        (Self::Archive, 0x20),
        (Self::Temporary, 0x100),
        (Self::Sparse, 0x200),
        (Self::Compressed, 0x800),
        (Self::Encrypted, 0x4000),
        // Offline, recall on open and recall on data access, as in the scanners.
        (Self::OnlineOnly, 0x1000 | 0x4_0000 | 0x40_0000),
        (Self::Pinned, 0x8_0000),
        (Self::Unpinned, 0x10_0000),
        (Self::ReparsePoint, 0x400),
        (Self::NotIndexed, 0x2000),
    ];
}

/// The attributes in a set of `FILE_ATTRIBUTE_*` bits. The bits for a folder and for a file
/// without any attribute, and unknown ones, are left out.
pub fn decode_attributes(bits: u32) -> Vec<Attribute> {
    Attribute::ALL
        .into_iter()
        .filter(|&(_, mask)| bits & mask != 0)
        .map(|(attribute, _)| attribute)
        .collect()
}

/// What is in a folder, at any depth. The numbers of files and folders are in the tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderFacts {
    /// The file that was modified last. Links and files with an unknown time do not count,
    /// and neither do folders, because their times change whenever an entry is added.
    pub newest: Option<NodeId>,
    /// The largest files, in the order of [`Tree::largest_files`].
    pub largest: Vec<NodeId>,
    /// The largest extensions, in the order of [`Tree::extension_stats`].
    pub extensions: Vec<ExtensionStat>,
}

/// Finds out what is in `folder`, with up to `limit` files and extensions. Takes time linear
/// in the number of entries in it, whatever the size of the tree. Empty for a file.
pub fn folder_facts(tree: &Tree, folder: NodeId, limit: usize) -> FolderFacts {
    let mut newest: Option<(u64, NodeId)> = None;
    // A min-heap: the top is the weakest candidate. Older nodes win ties.
    let mut heap = BinaryHeap::new();
    for id in files_in(tree, folder) {
        let modified = tree.modified(id);
        if modified > newest.map_or(0, |(time, _)| time)
            && !tree.flags(id).contains(NodeFlags::LINK)
        {
            newest = Some((modified, id));
        }
        let candidate = Reverse((tree.own_allocated(id), tree.own_logical(id), Reverse(id)));
        if heap.len() < limit {
            heap.push(candidate);
        } else if let Some(mut weakest) = heap.peek_mut()
            && candidate < *weakest
        {
            *weakest = candidate;
        }
    }
    let mut extensions = stats_of(tree, files_in(tree, folder));
    extensions.truncate(limit);
    FolderFacts {
        newest: newest.map(|(_, id)| id),
        largest: heap
            .into_sorted_vec()
            .into_iter()
            .map(|Reverse((_, _, Reverse(id)))| id)
            .collect(),
        extensions,
    }
}

/// The files below `folder`.
fn files_in(tree: &Tree, folder: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(tree.first_child(folder), move |&id| after(tree, folder, id))
        .filter(|&id| tree.kind(id) == NodeKind::File)
}

/// The entry after `id` when going through `folder`, each folder before what is in it.
fn after(tree: &Tree, folder: NodeId, id: NodeId) -> Option<NodeId> {
    if let Some(child) = tree.first_child(id) {
        return Some(child);
    }
    let mut current = id;
    while current != folder {
        if let Some(sibling) = tree.next_sibling(current) {
            return Some(sibling);
        }
        current = tree.parent(current)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewNode;
    use crate::names::wide;
    use crate::synth::{Rng, generate};

    /// The same facts from whole lists, for every folder of a random tree.
    #[test]
    fn agrees_with_a_naive_search() {
        for seed in 0..12 {
            let tree = generate(seed, 400);
            let mut rng = Rng::new(seed);
            let ids = || (0..tree.len()).map(|index| NodeId(u32::try_from(index).expect("small")));
            for folder in ids().filter(|&id| tree.kind(id) == NodeKind::Dir) {
                let limit = usize::try_from(rng.below(15)).expect("small");
                let mut files: Vec<NodeId> = ids()
                    .filter(|&id| tree.kind(id) == NodeKind::File)
                    .filter(|&id| tree.ancestors(id).contains(&folder))
                    .collect();
                let facts = folder_facts(&tree, folder, limit);

                let time = |id: NodeId| tree.modified(id);
                let newest = files.iter().map(|&id| time(id)).max();
                assert_eq!(facts.newest.map(time), newest, "seed {seed}, {folder:?}");

                let mut extensions = Vec::new();
                for stat in tree.extension_stats() {
                    let of_it: Vec<NodeId> = files
                        .iter()
                        .copied()
                        .filter(|&id| {
                            let name = tree.name_lossy(id);
                            let extension = name.split_once('.').map_or("", |(_, rest)| rest);
                            extension == stat.extension
                        })
                        .collect();
                    if !of_it.is_empty() {
                        extensions.push(ExtensionStat {
                            extension: stat.extension,
                            files: of_it.len() as u64,
                            logical: of_it.iter().map(|&id| tree.own_logical(id)).sum(),
                            allocated: of_it.iter().map(|&id| tree.own_allocated(id)).sum(),
                        });
                    }
                }
                extensions.sort_by_key(|stat| {
                    let size = Reverse((stat.allocated, stat.logical));
                    (size, stat.extension.clone())
                });
                extensions.truncate(limit);
                assert_eq!(facts.extensions, extensions, "seed {seed}, {folder:?}");

                files.sort_by_key(|&id| {
                    (Reverse((tree.own_allocated(id), tree.own_logical(id))), id)
                });
                files.truncate(limit);
                assert_eq!(facts.largest, files, "seed {seed}, {folder:?}");
            }
        }
    }

    #[test]
    fn the_root_has_what_the_whole_tree_has() {
        let tree = generate(5, 3000);
        let facts = folder_facts(&tree, tree.root(), 10);
        assert_eq!(
            facts.largest,
            tree.largest_files(10, &crate::Filter::default())
        );
        assert_eq!(facts.extensions, tree.extension_stats()[..10]);
    }

    #[test]
    fn leaves_out_neighbours_and_the_times_of_links_and_folders() {
        let mut tree = Tree::new(&wide("root"));
        let root = tree.root();
        let mut add = |parent, name: &str, kind, flags, modified| {
            let node = NewNode {
                name: &wide(name),
                kind,
                flags,
                logical: 1,
                allocated: 1,
                modified,
                created: 0,
                attributes: 0,
            };
            tree.add_child(parent, &node).expect("add")
        };
        let none = NodeFlags::default();
        let folder = add(root, "a", NodeKind::Dir, none, 90);
        add(root, "b", NodeKind::File, none, 99);
        let empty = add(folder, "empty", NodeKind::Dir, none, 95);
        let old = add(folder, "old", NodeKind::File, none, 10);
        let link = add(folder, "link", NodeKind::File, NodeFlags::LINK, 50);
        let unknown = add(folder, "unknown", NodeKind::File, none, 0);

        let facts = folder_facts(&tree, folder, 10);
        assert_eq!(facts.newest, Some(old));
        assert_eq!(facts.largest, [old, link, unknown]);
        for nothing in [empty, old, NodeId(999)] {
            let facts = folder_facts(&tree, nothing, 10);
            assert_eq!(facts, FolderFacts::default());
        }
    }

    #[test]
    fn names_attributes() {
        assert_eq!(decode_attributes(0), []);
        // A folder, and a file without attributes.
        assert_eq!(decode_attributes(0x10), []);
        assert_eq!(decode_attributes(0x80), []);
        assert_eq!(
            decode_attributes(0x1 | 0x2 | 0x4 | 0x20),
            [
                Attribute::ReadOnly,
                Attribute::Hidden,
                Attribute::System,
                Attribute::Archive
            ]
        );
        for online in [0x1000, 0x4_0000, 0x40_0000, 0x40_1000] {
            assert_eq!(decode_attributes(online), [Attribute::OnlineOnly]);
        }
        assert_eq!(decode_attributes(u32::MAX).len(), Attribute::ALL.len());
        for (attribute, bits) in Attribute::ALL {
            assert_eq!(decode_attributes(bits), [attribute]);
        }
    }
}
