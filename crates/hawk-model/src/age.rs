//! Finding data that has not been modified for a long time.

use crate::{NodeId, Tree};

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

/// Finds the largest units that were last modified before `cutoff` (FILETIME ticks).
pub fn old_entries(_tree: &Tree, _cutoff: u64, _limit: usize) -> OldEntries {
    OldEntries::default()
}
