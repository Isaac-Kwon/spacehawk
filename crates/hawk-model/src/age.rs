//! Finding data that has not been modified for a long time.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::{NodeFlags, NodeId, NodeKind, Tree};

/// FILETIME ticks of one day.
pub const TICKS_PER_DAY: u64 = 864_000_000_000;

/// A file or folder in which nothing was modified for a long time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OldEntry {
    pub id: NodeId,
    /// The latest modification time of the files in it (FILETIME ticks).
    pub newest: u64,
}

/// The result of [`old_entries`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldEntries {
    /// Largest allocated size first. No entry contains another one.
    pub entries: Vec<OldEntry>,
    /// Allocated size of everything that was found, also of what the limit left out.
    pub allocated: u64,
    /// Entries that the limit left out.
    pub omitted: u64,
}

/// State of a folder without files. The same number means "unknown" for a file.
const NO_FILES: u64 = 0;
/// State of a node that is not old, or not known to be. No old file has this time, because
/// the time of an old file is before the cutoff.
const NOT_OLD: u64 = u64::MAX;

/// Finds the largest units that were last modified before `cutoff` (FILETIME ticks).
///
/// A folder is one entry if there are files in it and all of them, however deep, are older
/// than `cutoff`. Of any other folder the old parts are entries of their own. A file with an
/// unknown time, or a folder that could not be read, keeps the folders around it from being
/// entries. The root and the drives of a joined tree are never entries themselves. Links and
/// whatever takes no space are left out, and the times of folders are ignored, because they
/// change whenever an entry is added.
///
/// `limit` is the number of entries to return; the largest are kept. Takes time linear in
/// the size of the tree and eight bytes for each node.
pub fn old_entries(tree: &Tree, cutoff: u64, limit: usize) -> OldEntries {
    let states = states(tree, cutoff);
    let state = |id: NodeId| states.get(id.0 as usize).copied().unwrap_or(NOT_OLD);

    let mut allocated = 0u64;
    let mut found = 0u64;
    // A min-heap: the top is the weakest candidate. Older nodes win ties.
    let mut heap = BinaryHeap::new();
    for id in (0..).take(tree.len()).map(NodeId) {
        let is_old = !matches!(state(id), NO_FILES | NOT_OLD);
        // If the parent is old too, this is part of it or of a unit further up.
        if !is_old
            || tree
                .parent(id)
                .is_some_and(|parent| state(parent) != NOT_OLD)
        {
            continue;
        }
        let size = tree.total_allocated(id);
        if size == 0 {
            continue;
        }
        found += 1;
        allocated = allocated.saturating_add(size);
        let candidate = Reverse((size, Reverse(id)));
        if heap.len() < limit {
            heap.push(candidate);
        } else if let Some(mut weakest) = heap.peek_mut()
            && candidate < *weakest
        {
            *weakest = candidate;
        }
    }

    let entries: Vec<OldEntry> = heap
        .into_sorted_vec()
        .into_iter()
        .map(|Reverse((_, Reverse(id)))| OldEntry {
            id,
            newest: state(id),
        })
        .collect();
    OldEntries {
        omitted: found.saturating_sub(entries.len() as u64),
        entries,
        allocated,
    }
}

/// For every node the latest modification time of its files if all of them are old, else
/// [`NO_FILES`] or [`NOT_OLD`].
fn states(tree: &Tree, cutoff: u64) -> Vec<u64> {
    let mut states = vec![NO_FILES; tree.len()];
    // Children have larger indices than their parents, so in reverse order every folder is
    // complete when it is reached.
    for index in (0..tree.len()).rev() {
        let Ok(id) = u32::try_from(index).map(NodeId) else {
            continue;
        };
        let Some(state) = states.get_mut(index) else {
            continue;
        };
        let parent = tree.parent(id);
        let flags = tree.flags(id);
        if flags.contains(NodeFlags::LINK) {
            // Nothing should be below a link. If there is something, leave it alone.
            if *state != NO_FILES {
                *state = NOT_OLD;
            }
        } else if flags.contains(NodeFlags::UNREADABLE) || is_top(tree, parent) {
            *state = NOT_OLD;
        } else if tree.kind(id) == NodeKind::File {
            let modified = tree.modified(id);
            *state = if modified != 0 && modified < cutoff {
                modified
            } else {
                NOT_OLD
            };
        }
        let state = *state;
        if let Some(sum) = parent.and_then(|parent| states.get_mut(parent.0 as usize)) {
            // `NOT_OLD` is the largest number, so it wins over every time.
            *sum = state.max(*sum);
        }
    }
    states
}

/// Whether a node with this parent is the root, or a drive of a joined tree.
fn is_top(tree: &Tree, parent: Option<NodeId>) -> bool {
    parent.is_none_or(|parent| tree.is_joined() && parent == tree.root())
}

#[cfg(test)]
#[path = "age_tests.rs"]
mod tests;
