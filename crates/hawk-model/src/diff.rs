//! Comparing two snapshots of the same place.

use std::cmp::{Ordering, Reverse};
use std::fmt;

use crate::ext::lower_into;
use crate::names::{decode_wtf8, lossy_wtf8};
use crate::snapshot::Snapshot;
use crate::{NodeFlags, NodeId, NodeKind};

/// "No entry". Never used as a real index.
const NONE: u32 = u32::MAX;

/// An entry of a [`Diff`]. The root is 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DiffId(pub u32);

/// What an entry of a [`Diff`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Folder,
    File,
    /// The files of the folder above it that are too small to be listed one by one.
    SmallFiles,
}

/// In which snapshots an entry exists. A file that is missing may also have been one of the
/// small files there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Both,
    OnlyBefore,
    OnlyAfter,
}

/// Allocated sizes of one entry before and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffEntry {
    pub kind: DiffKind,
    pub presence: Presence,
    pub before: u64,
    pub after: u64,
}

impl DiffEntry {
    /// The growth in bytes, negative if it shrank.
    pub fn change(&self) -> i64 {
        i64::try_from(i128::from(self.after) - i128::from(self.before)).unwrap_or(
            if self.after > self.before {
                i64::MAX
            } else {
                i64::MIN
            },
        )
    }
}

/// Why two snapshots cannot be compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffError {
    /// They are of different drives or folders.
    DifferentRoots,
    TooLarge,
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DifferentRoots => "the snapshots are of different places",
            Self::TooLarge => "the comparison would be too large",
        })
    }
}

impl std::error::Error for DiffError {}

/// A stored entry. Its name goes from `name` to the name of the next entry.
#[derive(Debug, Clone)]
struct Record {
    before: u64,
    after: u64,
    /// Always smaller than the entry's own index; `NONE` for the root.
    parent: u32,
    name: u32,
    /// The place of its children in `Diff::order`.
    first_child: u32,
    child_count: u32,
    kind: DiffKind,
    presence: Presence,
}

/// The differences between two snapshots, as a tree.
///
/// Entries are matched by name within their folder. Exact names are matched first, then
/// the remaining ones without regard to case, by the lower-case form of each character.
/// Windows compares by a table of upper-case forms instead, which differs for a few
/// characters only (such as the Kelvin sign). Every entry is matched at most once, so two
/// names that differ only by case both survive. Folders and files are never matched with
/// each other: a name that was a file and is a folder now gives two entries. Links are
/// not entered and count as files.
///
/// Only the root, the entries that differ and the folders above them are stored. Sizes
/// that belong to a folder itself count in its totals and have no entry of their own.
#[derive(Debug, Clone)]
pub struct Diff {
    /// One of the snapshots has estimated sizes and the other exact ones, so differences
    /// may come from the way of scanning alone.
    pub mixed_accuracy: bool,
    /// A scan was incomplete, so missing entries may still exist.
    pub incomplete: bool,
    entries: Vec<Record>,
    names: Vec<u8>,
    /// All entries but the root, grouped by folder and in the order of `children`.
    order: Vec<u32>,
}

impl Diff {
    /// Compares two snapshots of the same place. The roots may differ in case and in a
    /// trailing separator. The label of a joined tree does not matter; its drives are
    /// matched by name, and at least one must be in both.
    pub fn compare(before: &Snapshot, after: &Snapshot) -> Result<Self, DiffError> {
        if !same_place(before, after) {
            return Err(DiffError::DifferentRoots);
        }
        let mut comparison = Comparison {
            before,
            after,
            folders: Vec::new(),
            diff: Self {
                mixed_accuracy: before.info.estimated != after.info.estimated,
                incomplete: !(before.info.complete && after.info.complete),
                entries: Vec::new(),
                names: Vec::new(),
                order: Vec::new(),
            },
        };
        comparison.run()?;
        let mut diff = comparison.diff;
        diff.sort_children()?;
        Ok(diff)
    }

    pub fn root(&self) -> DiffId {
        DiffId(0)
    }

    /// The number of entries, including the root.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Always false: there is at least the root. Without differences it is the only one.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn record(&self, id: DiffId) -> Option<&Record> {
        self.entries.get(id.0 as usize)
    }

    /// `None` if there is no such entry, as for every function below.
    pub fn entry(&self, id: DiffId) -> Option<DiffEntry> {
        self.record(id).map(|record| DiffEntry {
            kind: record.kind,
            presence: record.presence,
            before: record.before,
            after: record.after,
        })
    }

    pub fn parent(&self, id: DiffId) -> Option<DiffId> {
        let parent = self.record(id)?.parent;
        (parent != NONE).then_some(DiffId(parent))
    }

    fn name_bytes(&self, id: u32) -> &[u8] {
        let index = id as usize;
        let Some(record) = self.entries.get(index) else {
            return &[];
        };
        let end = index
            .checked_add(1)
            .and_then(|next| self.entries.get(next))
            .map_or(self.names.len(), |next| next.name as usize);
        self.names
            .get(record.name as usize..end)
            .unwrap_or_default()
    }

    /// The name in UTF-16, the later one if only its case changed; empty for
    /// [`DiffKind::SmallFiles`].
    pub fn name_wide(&self, id: DiffId) -> Vec<u16> {
        decode_wtf8(self.name_bytes(id.0))
    }

    /// The names from the root to the entry, as [`Tree::path_components`] gives them. For
    /// [`DiffKind::SmallFiles`] those of its folder.
    ///
    /// [`Tree::path_components`]: crate::Tree::path_components
    pub fn path_components(&self, id: DiffId) -> Vec<Vec<u16>> {
        let mut path = Vec::new();
        let mut current = Some(id);
        while let Some(id) = current {
            if let Some(record) = self.record(id)
                && record.kind != DiffKind::SmallFiles
            {
                path.push(self.name_wide(id));
            }
            current = self.parent(id);
        }
        path.reverse();
        path
    }

    /// The entries of a folder that differ, or that hold something that differs, largest
    /// absolute change first, then by name.
    pub fn children(&self, id: DiffId) -> Vec<DiffId> {
        let Some(record) = self.record(id) else {
            return Vec::new();
        };
        self.order
            .iter()
            .skip(record.first_child as usize)
            .take(record.child_count as usize)
            .map(|&child| DiffId(child))
            .collect()
    }

    /// Appends an entry.
    fn push(&mut self, parent: u32, name: &[u8], entry: DiffEntry) -> Result<u32, DiffError> {
        let id = index(self.entries.len())?;
        self.entries.push(Record {
            before: entry.before,
            after: entry.after,
            parent,
            name: index(self.names.len())?,
            first_child: 0,
            child_count: 0,
            kind: entry.kind,
            presence: entry.presence,
        });
        self.names.extend_from_slice(name);
        Ok(id)
    }

    /// Fills in the children of every entry.
    fn sort_children(&mut self) -> Result<(), DiffError> {
        let mut keys = Vec::with_capacity(self.entries.len());
        for (id, record) in self.entries.iter().enumerate().skip(1) {
            let change = record.before.abs_diff(record.after);
            keys.push((record.parent, Reverse(change), index(id)?));
        }
        keys.sort_unstable_by(|a, b| {
            (a.0, a.1)
                .cmp(&(b.0, b.1))
                .then_with(|| self.name_bytes(a.2).cmp(self.name_bytes(b.2)))
                .then_with(|| a.2.cmp(&b.2))
        });
        self.order.reserve_exact(keys.len());
        for (parent, _, id) in keys {
            let place = index(self.order.len())?;
            if let Some(record) = self.entries.get_mut(parent as usize) {
                if record.child_count == 0 {
                    record.first_child = place;
                }
                record.child_count += 1;
            }
            self.order.push(id);
        }
        Ok(())
    }
}

/// A length as an index that is not `NONE`.
fn index(length: usize) -> Result<u32, DiffError> {
    u32::try_from(length)
        .ok()
        .filter(|&index| index != NONE)
        .ok_or(DiffError::TooLarge)
}

fn same_place(before: &Snapshot, after: &Snapshot) -> bool {
    let (a, b) = (&before.tree, &after.tree);
    if a.is_joined() != b.is_joined() {
        return false;
    }
    if !a.is_joined() {
        return place_key(a.name_bytes(a.root())) == place_key(b.name_bytes(b.root()));
    }
    let drives = |snapshot: &Snapshot| -> Vec<Vec<u8>> {
        let tree = &snapshot.tree;
        let ids = tree.children(tree.root()).into_iter();
        ids.map(|id| place_key(tree.name_bytes(id))).collect()
    };
    let (a, b) = (drives(before), drives(after));
    (a.is_empty() && b.is_empty()) || a.iter().any(|drive| b.contains(drive))
}

/// The form in which names that differ only by case are equal.
fn case_key(name: &[u8]) -> Vec<u8> {
    // A name that is not valid Unicode has no readable form that is its own.
    if name.is_ascii() || std::str::from_utf8(name).is_err() {
        return name.to_ascii_lowercase();
    }
    let mut key = String::new();
    lower_into(&lossy_wtf8(name), &mut key);
    key.into_bytes()
}

/// [`case_key`] of a root path, without trailing separators.
fn place_key(name: &[u8]) -> Vec<u8> {
    let mut key = case_key(name);
    while matches!(key.last(), Some(b'\\' | b'/')) {
        key.pop();
    }
    key
}

/// A folder that can be entered, not a link.
fn is_folder(snapshot: &Snapshot, id: NodeId) -> bool {
    let tree = &snapshot.tree;
    tree.kind(id) == NodeKind::Dir && !tree.flags(id).contains(NodeFlags::LINK)
}

/// The size an entry is compared by.
fn size(snapshot: &Snapshot, id: NodeId) -> u64 {
    if is_folder(snapshot, id) {
        snapshot.tree.total_allocated(id)
    } else {
        snapshot.tree.own_allocated(id)
    }
}

/// The sum of the small files of a folder, if it has any.
fn small_files(snapshot: &Snapshot, folder: NodeId) -> Option<u64> {
    let small = &snapshot.small;
    let place = small.binary_search_by_key(&folder, |s| s.folder).ok()?;
    small.get(place).map(|s| s.allocated)
}

fn presence<T>(before: Option<T>, after: Option<T>) -> Presence {
    match (before, after) {
        (Some(_), None) => Presence::OnlyBefore,
        (None, Some(_)) => Presence::OnlyAfter,
        _ => Presence::Both,
    }
}

/// The same entry in both snapshots, or in one of them.
type Pair = (Option<NodeId>, Option<NodeId>);

/// A folder to compare.
#[derive(Clone, Copy)]
struct Folder {
    pair: Pair,
    /// Index into `Comparison::folders`.
    parent: u32,
    /// Its entry; `NONE` as long as nothing in it is known to differ.
    entry: u32,
}

struct Comparison<'a> {
    before: &'a Snapshot,
    after: &'a Snapshot,
    /// All folders found so far, parents first.
    folders: Vec<Folder>,
    diff: Diff,
}

impl<'a> Comparison<'a> {
    fn run(&mut self) -> Result<(), DiffError> {
        self.folders.push(Folder {
            pair: (Some(self.before.tree.root()), Some(self.after.tree.root())),
            parent: NONE,
            entry: NONE,
        });
        self.entry_of(0)?;
        let mut next = 0;
        while let Some(&Folder { pair, .. }) = self.folders.get(next as usize) {
            self.compare_small(next, pair)?;
            for child in self.match_children(pair, next == 0) {
                self.compare_child(next, child)?;
            }
            next += 1;
        }
        Ok(())
    }

    fn compare_small(&mut self, folder: u32, pair: Pair) -> Result<(), DiffError> {
        let before = pair.0.and_then(|id| small_files(self.before, id));
        let after = pair.1.and_then(|id| small_files(self.after, id));
        let entry = DiffEntry {
            kind: DiffKind::SmallFiles,
            presence: presence(before, after),
            before: before.unwrap_or(0),
            after: after.unwrap_or(0),
        };
        if entry.before != entry.after {
            let parent = self.entry_of(folder)?;
            self.diff.push(parent, &[], entry)?;
        }
        Ok(())
    }

    fn compare_child(&mut self, parent: u32, pair: Pair) -> Result<(), DiffError> {
        let entry = self.describe(pair);
        let differs = entry.before != entry.after;
        if entry.kind == DiffKind::Folder {
            // A folder in one snapshot only, without any size, holds nothing to report.
            if differs || entry.presence == Presence::Both {
                let folder = index(self.folders.len())?;
                self.folders.push(Folder {
                    pair,
                    parent,
                    entry: NONE,
                });
                if differs {
                    self.entry_of(folder)?;
                }
            }
        } else if differs {
            let parent = self.entry_of(parent)?;
            let name = self.name(pair);
            self.diff.push(parent, name, entry)?;
        }
        Ok(())
    }

    fn describe(&self, pair: Pair) -> DiffEntry {
        let folder = pair.0.is_some_and(|id| is_folder(self.before, id))
            || pair.1.is_some_and(|id| is_folder(self.after, id));
        DiffEntry {
            kind: if folder {
                DiffKind::Folder
            } else {
                DiffKind::File
            },
            presence: presence(pair.0, pair.1),
            before: pair.0.map_or(0, |id| size(self.before, id)),
            after: pair.1.map_or(0, |id| size(self.after, id)),
        }
    }

    fn name(&self, pair: Pair) -> &'a [u8] {
        match pair {
            (_, Some(id)) => self.after.tree.name_bytes(id),
            (Some(id), None) => self.before.tree.name_bytes(id),
            (None, None) => &[],
        }
    }

    /// The entry of a folder, made now if it has none, with those of the folders above.
    fn entry_of(&mut self, folder: u32) -> Result<u32, DiffError> {
        let mut missing = Vec::new();
        let mut entry = NONE;
        let mut current = folder;
        while let Some(found) = self.folders.get(current as usize) {
            entry = found.entry;
            if entry != NONE {
                break;
            }
            missing.push(current);
            current = found.parent;
        }
        for place in missing.into_iter().rev() {
            let Some(pair) = self.folders.get(place as usize).map(|f| f.pair) else {
                continue;
            };
            let (name, described) = (self.name(pair), self.describe(pair));
            entry = self.diff.push(entry, name, described)?;
            if let Some(folder) = self.folders.get_mut(place as usize) {
                folder.entry = entry;
            }
        }
        Ok(entry)
    }

    /// The children of a folder, each with its counterpart if there is one.
    fn match_children(&self, folder: Pair, is_root: bool) -> Vec<Pair> {
        let (old, new) = (&self.before.tree, &self.after.tree);
        let mut before = folder.0.map_or_else(Vec::new, |id| old.children(id));
        let mut after = folder.1.map_or_else(Vec::new, |id| new.children(id));
        let old_key = |id: NodeId| (is_folder(self.before, id), old.name_bytes(id));
        let new_key = |id: NodeId| (is_folder(self.after, id), new.name_bytes(id));

        // Two scans mostly list a folder in the same order, which saves sorting.
        let same = before
            .iter()
            .zip(&after)
            .take_while(|&(&a, &b)| old_key(a) == new_key(b))
            .count();
        let mut pairs: Vec<Pair> = before
            .drain(..same)
            .zip(after.drain(..same))
            .map(|(a, b)| (Some(a), Some(b)))
            .collect();

        before.sort_unstable_by(|&a, &b| (old_key(a), a).cmp(&(old_key(b), b)));
        after.sort_unstable_by(|&a, &b| (new_key(a), a).cmp(&(new_key(b), b)));
        let (before, after) = pair_up(
            before,
            after,
            |&a, &b| old_key(a).cmp(&new_key(b)),
            |a, b| pairs.push((Some(a), Some(b))),
        );

        // The names that are left, without case. In a joined tree the entries below the
        // root are drives.
        let drives = is_root && old.is_joined();
        let fold = |ids: Vec<NodeId>, key: &dyn Fn(NodeId) -> (bool, Vec<u8>)| {
            let mut keyed: Vec<_> = ids.into_iter().map(|id| (key(id), id)).collect();
            // The order by exact name decides between names that differ only by case.
            keyed.sort_by(|a, b| a.0.cmp(&b.0));
            keyed
        };
        let key = |(folder, name): (bool, &[u8])| {
            (
                folder,
                if drives {
                    place_key(name)
                } else {
                    case_key(name)
                },
            )
        };
        let (mut before, mut after) = if before.is_empty() || after.is_empty() {
            (before, after)
        } else {
            let (before, after) = pair_up(
                fold(before, &|id| key(old_key(id))),
                fold(after, &|id| key(new_key(id))),
                |a, b| a.0.cmp(&b.0),
                |a, b| pairs.push((Some(a.1), Some(b.1))),
            );
            let ids = |keyed: Vec<(_, NodeId)>| keyed.into_iter().map(|(_, id)| id).collect();
            (ids(before), ids(after))
        };
        pairs.extend(before.drain(..).map(|id| (Some(id), None)));
        pairs.extend(after.drain(..).map(|id| (None, Some(id))));
        pairs
    }
}

/// Hands equal items of two sorted lists to `matched`, each item at most once, and returns
/// the items without a counterpart, still sorted.
fn pair_up<T>(
    a: Vec<T>,
    b: Vec<T>,
    compare: impl Fn(&T, &T) -> Ordering,
    mut matched: impl FnMut(T, T),
) -> (Vec<T>, Vec<T>) {
    let (mut only_a, mut only_b) = (Vec::new(), Vec::new());
    let (mut a, mut b) = (a.into_iter().peekable(), b.into_iter().peekable());
    while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
        match compare(x, y) {
            Ordering::Less => only_a.extend(a.next()),
            Ordering::Greater => only_b.extend(b.next()),
            Ordering::Equal => {
                if let (Some(x), Some(y)) = (a.next(), b.next()) {
                    matched(x, y);
                }
            }
        }
    }
    only_a.extend(a);
    only_b.extend(b);
    (only_a, only_b)
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
