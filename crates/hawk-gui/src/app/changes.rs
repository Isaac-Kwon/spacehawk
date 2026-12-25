//! Snapshots and what has changed since one was taken.

use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use hawk_model::diff::{Diff, DiffEntry, DiffId, DiffKind};
use hawk_model::format::filetime_iso8601;
use hawk_model::names::lossy;
use hawk_model::snapshot::{EXTENSION, Snapshot, SnapshotInfo};
use hawk_model::{NodeFlags, NodeId, NodeKind, Tree};
use hawk_platform::app_files;

use super::i18n::{Text, signed_size};
use super::state::{Accuracy, Action, AppState, Effect, Failure, Latest, Notice, Origin};

/// Most snapshots in the list.
const STORED_LIMIT: usize = 200;
/// Most characters of the root in a file name.
const NAME_LIMIT: usize = 60;
/// FILETIME ticks from 1601 to 1970.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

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
    /// Requests for the list.
    pub(crate) requests: Latest,
    /// Requests for a comparison. Apart from those for the list, so that listing again
    /// after saving does not drop a comparison.
    comparisons: Latest,
}

impl Changes {
    /// Drops the comparison and one that is still being made.
    fn close(&mut self) {
        self.comparisons.next();
        self.comparing = false;
        self.comparison = None;
    }
}

impl Comparison {
    /// Lists a folder and marks the row of `marked`.
    fn show(&mut self, folder: DiffId, marked: Option<DiffId>) {
        let rows = self.diff.children(folder);
        self.selected = marked.and_then(|marked| rows.iter().position(|&row| row == marked));
        self.folder = folder;
        self.rows = Arc::new(rows);
    }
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
        match action {
            ChangesAction::Save => return self.save_snapshot(),
            ChangesAction::SelectStored(index) => {
                if index < self.changes.stored.len() {
                    self.changes.stored_selected = Some(index);
                }
            }
            ChangesAction::Compare(index) => return self.compare_with(index),
            ChangesAction::CloseComparison => self.changes.close(),
            ChangesAction::SelectRow(index) => return self.select_change(index),
            ChangesAction::Enter(index) => {
                if let Some(comparison) = &mut self.changes.comparison
                    && let Some(&id) = comparison.rows.get(index)
                    && let Some(entry) = comparison.diff.entry(id)
                    && entry.kind == DiffKind::Folder
                {
                    comparison.show(id, None);
                }
            }
            ChangesAction::Up => {
                if let Some(comparison) = &mut self.changes.comparison
                    && let Some(parent) = comparison.diff.parent(comparison.folder)
                {
                    comparison.show(parent, Some(comparison.folder));
                }
            }
            ChangesAction::Listed { latest, stored } => {
                if latest.is_current() {
                    let changes = &mut self.changes;
                    let marked = changes
                        .stored_selected
                        .and_then(|index| changes.stored.get(index));
                    changes.stored_selected = marked.and_then(|marked| {
                        stored
                            .iter()
                            .position(|snapshot| snapshot.path == marked.path)
                    });
                    changes.stored = Arc::new(stored);
                }
            }
            ChangesAction::Saved(result) => {
                self.changes.saving = false;
                match result {
                    Ok(path) => {
                        let path = path.display().to_string();
                        self.notice = Some(Notice::info(Text::SnapshotSaved, vec![path]));
                        return self.list_snapshots();
                    }
                    Err(failure) => return self.fail(failure),
                }
            }
            ChangesAction::Compared {
                latest,
                tree_revision,
                snapshot,
                result,
            } => {
                if !latest.is_current() {
                    return Vec::new();
                }
                self.changes.comparing = false;
                if tree_revision != self.tree_revision {
                    return Vec::new();
                }
                match result {
                    Ok(diff) => {
                        let folder = diff.root();
                        let mut comparison = Comparison {
                            snapshot,
                            diff,
                            folder,
                            rows: Arc::default(),
                            selected: None,
                        };
                        comparison.show(folder, None);
                        self.changes.comparison = Some(comparison);
                    }
                    Err(failure) => return self.fail(failure),
                }
            }
        }
        Vec::new()
    }

    /// Called when `tree` was cleared or replaced by a finished one (not by a partial one).
    pub(crate) fn changes_tree_changed(&mut self) -> Vec<Effect> {
        // Its rows belong to the old tree.
        self.changes.close();
        if self.tree.is_none() {
            // Drops a list that is still being made.
            self.changes.requests.next();
            self.changes.stored = Arc::default();
            self.changes.stored_selected = None;
        }
        self.list_snapshots()
    }

    fn list_snapshots(&mut self) -> Vec<Effect> {
        let Some(tree) = self.tree.clone() else {
            return Vec::new();
        };
        let latest = self.changes.requests.next();
        vec![Effect::Changes(ChangesEffect::List { latest, tree })]
    }

    fn save_snapshot(&mut self) -> Vec<Effect> {
        let Some(tree) = self.tree.clone() else {
            return self.wait_for_scan();
        };
        if self.is_partial() || self.is_busy() {
            return self.wait_for_scan();
        }
        if self.changes.saving {
            return Vec::new();
        }
        self.changes.saving = true;
        let info = self.snapshot_info();
        vec![Effect::Changes(ChangesEffect::Save { tree, info })]
    }

    fn compare_with(&mut self, index: usize) -> Vec<Effect> {
        let Some(tree) = self.tree.clone().filter(|_| !self.is_busy()) else {
            return self.wait_for_scan();
        };
        let Some(snapshot) = self.changes.stored.get(index).cloned() else {
            return Vec::new();
        };
        self.changes.stored_selected = Some(index);
        self.changes.comparing = true;
        vec![Effect::Changes(ChangesEffect::Compare {
            latest: self.changes.comparisons.next(),
            tree_revision: self.tree_revision,
            tree,
            info: self.snapshot_info(),
            snapshot,
        })]
    }

    /// The facts about the current tree.
    fn snapshot_info(&self) -> SnapshotInfo {
        SnapshotInfo {
            taken: now(),
            estimated: self.accuracy() != Some(Accuracy::Exact),
            complete: !self.is_partial()
                && self.parts.iter().all(|part| part.failure.is_none())
                && self.skipped().next().is_none(),
        }
    }

    fn select_change(&mut self, index: usize) -> Vec<Effect> {
        let Some(comparison) = &mut self.changes.comparison else {
            return Vec::new();
        };
        let Some(&id) = comparison.rows.get(index) else {
            return Vec::new();
        };
        comparison.selected = Some(index);
        let names = comparison.diff.path_components(id);
        let node = self.tree.as_ref().and_then(|tree| {
            let node = tree.find_wide(names.get(1..)?)?;
            is_same_kind(comparison.diff.entry(id)?.kind, tree, node).then_some(node)
        });
        match node {
            Some(node) => self.handle(Action::Select(node, Origin::Elsewhere)),
            // It is gone.
            None => Vec::new(),
        }
    }
}

/// Whether an entry of the current tree with the name of a row can be what the row shows. A
/// folder that is gone may have left its name to a file.
pub(crate) fn is_same_kind(kind: DiffKind, tree: &Tree, node: NodeId) -> bool {
    let is_folder = tree.kind(node) == NodeKind::Dir && !tree.flags(node).contains(NodeFlags::LINK);
    (kind == DiffKind::File) != is_folder
}

/// How much an entry has grown or shrunk, such as `+1.5 GiB`.
pub(crate) fn change_text(entry: &DiffEntry) -> String {
    let change = entry.change();
    let plus = if change > 0 { "+" } else { "" };
    format!("{plus}{}", signed_size(change))
}

/// The current time in FILETIME ticks.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_nanos() / 100).ok())
        .and_then(|ticks| ticks.checked_add(UNIX_EPOCH_TICKS))
        .unwrap_or(0)
}

/// Carries out an effect on a worker thread.
pub(crate) fn perform(effect: ChangesEffect, send: &dyn Fn(Action)) {
    perform_in(app_files::snapshot_folder().as_deref(), effect, send);
}

/// [`perform`] with the folder of the snapshots, if there is one.
fn perform_in(folder: Option<&Path>, effect: ChangesEffect, send: &dyn Fn(Action)) {
    match effect {
        ChangesEffect::List { latest, tree } => {
            let listed = folder.map_or_else(|| Ok(Vec::new()), |folder| list(folder, &tree));
            // An older failure is of no interest either.
            if latest.is_current() {
                send(match listed {
                    Ok(stored) => Action::Changes(ChangesAction::Listed { latest, stored }),
                    Err(error) => {
                        Action::Failed(Failure::new(Text::SnapshotListFailed, error.to_string()))
                    }
                });
            }
        }
        ChangesEffect::Save { tree, info } => {
            let result = save(folder, &tree, info)
                .map_err(|detail| Failure::new(Text::SnapshotFailed, detail));
            send(Action::Changes(ChangesAction::Saved(result)));
        }
        ChangesEffect::Compare {
            latest,
            tree_revision,
            tree,
            info,
            snapshot,
        } => {
            // Nobody waits for an answer that is out of date.
            if let Some(result) = compare(&latest, &tree, info, &snapshot.path).transpose() {
                send(Action::Changes(ChangesAction::Compared {
                    latest,
                    tree_revision,
                    snapshot,
                    result: result
                        .map(Arc::new)
                        .map_err(|detail| Failure::new(Text::CompareFailed, detail)),
                }));
            }
        }
    }
}

/// The snapshots of the root of `tree`, newest first. Files that cannot be read are left out.
fn list(folder: &Path, tree: &Tree) -> io::Result<Vec<StoredSnapshot>> {
    let root = tree.name_wide(tree.root());
    let mut stored: Vec<StoredSnapshot> = app_files::list(folder, EXTENSION)?
        .into_iter()
        .filter_map(|file| {
            let mut input = BufReader::new(app_files::open(&file.path).ok()?);
            let (info, of) = Snapshot::read_info(&mut input).ok()?;
            same_root(&root, &of).then_some(StoredSnapshot {
                path: file.path,
                info,
                len: file.len,
            })
        })
        .collect();
    stored.sort_by_key(|snapshot| std::cmp::Reverse(snapshot.info.taken));
    stored.truncate(STORED_LIMIT);
    Ok(stored)
}

/// Whether two root paths are equal, ignoring ASCII case.
fn same_root(a: &[u16], b: &[u16]) -> bool {
    let lower = |&unit: &u16| u8::try_from(unit).map_or(unit, |b| b.to_ascii_lowercase().into());
    a.iter().map(lower).eq(b.iter().map(lower))
}

fn save(folder: Option<&Path>, tree: &Tree, info: SnapshotInfo) -> Result<PathBuf, String> {
    let folder = folder.ok_or("LOCALAPPDATA is not set")?;
    let name = file_name(&tree.name_wide(tree.root()), info.taken);
    let snapshot = Snapshot::capture(tree, info).map_err(|error| error.to_string())?;
    app_files::write_new(folder, &name, &mut |out| {
        let mut out = BufWriter::new(out);
        snapshot.write_to(&mut out)?;
        out.flush()
    })
    .map_err(|error| error.to_string())
}

/// `spacehawk-<root>-YYYYMMDD-HHMMSSZ.hawksnap`, with the time in UTC.
fn file_name(root: &[u16], taken: u64) -> String {
    let mut place = String::new();
    // Whatever is not a letter or digit becomes one `-`, also at the end of a drive root.
    for part in lossy(root)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
    {
        if !place.is_empty() {
            place.push('-');
        }
        place.push_str(part);
    }
    let place: String = place.chars().take(NAME_LIMIT).collect();
    // `2025-01-31T09:30:05Z` becomes `20250131-093005Z`, which tells it from the
    // local time that the list shows.
    let time: String = filetime_iso8601(taken)
        .unwrap_or_default()
        .chars()
        .filter_map(|c| match c {
            '0'..='9' => Some(c),
            'T' => Some('-'),
            'Z' => Some('Z'),
            _ => None,
        })
        .collect();
    let parts = ["spacehawk", place.trim_end_matches('-'), &time];
    let stem: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    format!("{}.{EXTENSION}", stem.join("-"))
}

/// Compares a stored snapshot with the current tree; `None` if that is no longer wanted.
fn compare(
    latest: &Latest,
    tree: &Tree,
    info: SnapshotInfo,
    path: &Path,
) -> Result<Option<Diff>, String> {
    if !latest.is_current() {
        return Ok(None);
    }
    let file = app_files::open(path).map_err(|error| error.to_string())?;
    let before =
        Snapshot::read_from(&mut BufReader::new(file)).map_err(|error| error.to_string())?;
    if !latest.is_current() {
        return Ok(None);
    }
    let after = Snapshot::capture(tree, info).map_err(|error| error.to_string())?;
    Diff::compare(&before, &after)
        .map(Some)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;
