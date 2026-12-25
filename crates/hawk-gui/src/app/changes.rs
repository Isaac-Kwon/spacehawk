//! Snapshots and what has changed since one was taken.

use std::path::PathBuf;
use std::sync::Arc;

use hawk_model::Tree;
use hawk_model::diff::{Diff, DiffId};
use hawk_model::snapshot::SnapshotInfo;

use super::state::{Action, AppState, Effect, Failure, Latest};

/// A saved snapshot of the current target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredSnapshot {
    pub(crate) path: PathBuf,
    pub(crate) info: SnapshotInfo,
    /// Size of the file.
    pub(crate) len: u64,
}

/// A finished comparison of the current tree with a snapshot.
#[derive(Debug, Clone)]
pub(crate) struct Comparison {
    pub(crate) snapshot: StoredSnapshot,
    pub(crate) diff: Arc<Diff>,
    /// The folder whose entries are listed.
    pub(crate) folder: DiffId,
    /// The entries of that folder, as [`Diff::children`] gives them.
    pub(crate) rows: Arc<Vec<DiffId>>,
    /// The marked row.
    pub(crate) selected: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Changes {
    /// Snapshots of the current target, newest first.
    pub(crate) stored: Arc<Vec<StoredSnapshot>>,
    /// The marked snapshot while there is no comparison.
    pub(crate) stored_selected: Option<usize>,
    pub(crate) comparison: Option<Comparison>,
    /// A snapshot is being written.
    pub(crate) saving: bool,
    /// A comparison is being made.
    pub(crate) comparing: bool,
    pub(crate) requests: Latest,
}

pub(crate) enum ChangesAction {
    /// Saves the current tree. Only the user starts this.
    Save,
    SelectStored(usize),
    /// Compares the current tree with a stored snapshot.
    Compare(usize),
    /// Goes back to the list of snapshots.
    CloseComparison,
    /// Marks a row and, if the entry exists in the current tree, selects it everywhere.
    SelectRow(usize),
    /// Shows the entries of a folder in the list.
    Enter(usize),
    /// Shows the folder above.
    Up,

    Listed {
        latest: Latest,
        stored: Vec<StoredSnapshot>,
    },
    Saved(Result<PathBuf, Failure>),
    Compared {
        latest: Latest,
        tree_revision: u64,
        snapshot: StoredSnapshot,
        result: Result<Arc<Diff>, Failure>,
    },
}

pub(crate) enum ChangesEffect {
    /// Lists the snapshots whose root is that of the tree.
    List {
        latest: Latest,
        tree: Arc<Tree>,
    },
    Save {
        tree: Arc<Tree>,
        info: SnapshotInfo,
    },
    Compare {
        latest: Latest,
        tree_revision: u64,
        tree: Arc<Tree>,
        info: SnapshotInfo,
        snapshot: StoredSnapshot,
    },
}

impl AppState {
    pub(crate) fn changes_action(&mut self, action: ChangesAction) -> Vec<Effect> {
        let _ = action;
        Vec::new()
    }

    /// Called when `tree` was cleared or replaced by a finished one (not by a partial one).
    pub(crate) fn changes_tree_changed(&mut self) -> Vec<Effect> {
        Vec::new()
    }
}

/// Carries out an effect on a worker thread.
pub(crate) fn perform(effect: ChangesEffect, send: &dyn Fn(Action)) {
    let _ = (effect, send);
}
