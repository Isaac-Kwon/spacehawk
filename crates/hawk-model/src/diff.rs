//! Comparing two snapshots of the same place.

use std::fmt;

use crate::snapshot::Snapshot;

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

/// The differences between two snapshots, as a tree.
#[derive(Debug, Clone)]
pub struct Diff {
    /// One of the snapshots has estimated sizes and the other exact ones, so differences
    /// may come from the way of scanning alone.
    pub mixed_accuracy: bool,
    /// A scan was incomplete, so missing entries may still exist.
    pub incomplete: bool,
}

impl Diff {
    pub fn compare(before: &Snapshot, after: &Snapshot) -> Result<Self, DiffError> {
        Ok(Self {
            mixed_accuracy: before.info.estimated != after.info.estimated,
            incomplete: !(before.info.complete && after.info.complete),
        })
    }

    pub fn root(&self) -> DiffId {
        DiffId(0)
    }

    /// `None` if there is no such entry, as for every function below.
    pub fn entry(&self, _id: DiffId) -> Option<DiffEntry> {
        None
    }

    pub fn parent(&self, _id: DiffId) -> Option<DiffId> {
        None
    }

    /// The name in UTF-16; empty for [`DiffKind::SmallFiles`].
    pub fn name_wide(&self, _id: DiffId) -> Vec<u16> {
        Vec::new()
    }

    /// The names from the root to the entry, as [`Tree::path_components`] gives them. For
    /// [`DiffKind::SmallFiles`] those of its folder.
    ///
    /// [`Tree::path_components`]: crate::Tree::path_components
    pub fn path_components(&self, _id: DiffId) -> Vec<Vec<u16>> {
        Vec::new()
    }

    /// The entries of a folder that differ, or that hold something that differs, largest
    /// absolute change first.
    pub fn children(&self, _id: DiffId) -> Vec<DiffId> {
        Vec::new()
    }
}
