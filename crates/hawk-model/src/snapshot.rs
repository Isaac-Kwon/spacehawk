//! A scan reduced to what a later comparison needs, and its file format.

use std::fmt;
use std::io::{self, Read, Write};

use crate::{ModelError, NodeId, Tree};

/// Files with a smaller allocated size are kept only as a sum per folder.
pub const SMALL_FILE: u64 = 1 << 20;
/// Extension of snapshot files, without the dot.
pub const EXTENSION: &str = "hawksnap";

/// Facts about the scan behind a snapshot. The root path is the name of the tree's root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotInfo {
    /// When it was taken (FILETIME ticks).
    pub taken: u64,
    /// Allocated sizes are estimates of the directory walker.
    pub estimated: bool,
    /// The scan was not cancelled and skipped no folder.
    pub complete: bool,
}

/// The files of a folder that are below [`SMALL_FILE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmallFiles {
    pub folder: NodeId,
    pub files: u64,
    pub logical: u64,
    pub allocated: u64,
}

/// A reduced scan. In `tree`, the sizes of the small files belong to the own share of
/// their folder, so every folder has the same totals as in the original tree.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub info: SnapshotInfo,
    pub tree: Tree,
    /// Ordered by folder, at most one for each.
    pub small: Vec<SmallFiles>,
}

/// Why a snapshot could not be read.
#[derive(Debug)]
pub enum SnapshotError {
    Io(io::Error),
    /// Not a snapshot, or of a newer version.
    Unsupported,
    /// The contents contradict themselves.
    Damaged(&'static str),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Unsupported => f.write_str("not a snapshot of a known version"),
            Self::Damaged(what) => write!(f, "damaged snapshot: {what}"),
        }
    }
}

impl std::error::Error for SnapshotError {}

impl From<io::Error> for SnapshotError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Snapshot {
    /// Reduces a tree.
    pub fn capture(tree: &Tree, info: SnapshotInfo) -> Result<Self, ModelError> {
        Ok(Self {
            info,
            tree: Tree::new(&tree.name_wide(tree.root())),
            small: Vec::new(),
        })
    }

    pub fn write_to(&self, _out: &mut dyn Write) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn read_from(_input: &mut dyn Read) -> Result<Self, SnapshotError> {
        Err(SnapshotError::Unsupported)
    }

    /// Reads only the facts and the root path (UTF-16) from the start of a snapshot.
    pub fn read_info(_input: &mut dyn Read) -> Result<(SnapshotInfo, Vec<u16>), SnapshotError> {
        Err(SnapshotError::Unsupported)
    }
}
