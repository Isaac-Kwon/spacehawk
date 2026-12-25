//! The state of the application as a pure state machine.
//!
//! [`AppState::handle`] takes an [`Action`] from the user or from a worker, changes the
//! state and returns the [`Effect`]s to start. It never does I/O and never goes over a
//! whole tree; whatever could take long is an effect. Results that belong to an earlier
//! scan, tree or filter are recognized by their numbers and dropped.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use hawk_actions::{ConfirmedPlan, How, Outcome, Plan, Refusal};
use hawk_model::category::CategoryStat;
use hawk_model::hints::HintGroup;
use hawk_model::{ExtensionStat, Filter, NodeFlags, NodeId, NodeKind, Tree};
use hawk_platform::DriveLetter;
use hawk_platform::drives::DriveInfo;
use hawk_platform::fs::wide_to_os;
use hawk_scan::reconcile::Reconciliation;
use hawk_scan::{CancelToken, Skipped};

use super::basket::{Basket, BasketAction};
use super::changes::{Changes, ChangesAction, ChangesEffect};
use super::cleanup::{Cleanup, CleanupAction, CleanupEffect};
use super::details::{Details, DetailsAction, DetailsEffect, DetailsRequests};
use super::i18n::{Lang, Text};
use super::input::{DayEdge, ScanTarget, parse_date, parse_size};
use super::rows::{
    Block, BlockRequest, CarriedView, Key, Move, Reveal, SortKey, TreeRows, ViewSnapshot,
    is_ancestor,
};
use super::search::{Search, SearchAction, SearchEffect};
use super::settings::{Panels, Settings, Theme, WindowBounds};
use super::types::{Highlight, Types, TypesAction};

/// How many files the list of large files holds.
pub(crate) const LARGE_FILE_LIMIT: usize = 1000;
/// How often the view is carried over again because the user changed it meanwhile.
const MAX_ADOPT_TRIES: u32 = 3;

/// A number that tells the newest request of its kind from earlier ones, also to workers
/// that have not started on an earlier one yet.
#[derive(Debug, Clone, Default)]
pub(crate) struct Latest {
    newest: Arc<AtomicU64>,
    number: u64,
}

impl Latest {
    /// Makes this the number of a new request and returns a copy to send with it.
    pub(crate) fn next(&mut self) -> Self {
        self.number += 1;
        self.newest.store(self.number, Ordering::SeqCst);
        self.clone()
    }

    /// Whether no newer request has been made.
    pub(crate) fn is_current(&self) -> bool {
        self.newest.load(Ordering::SeqCst) == self.number
    }
}

/// Something that went wrong: what, in the language of the user, and the technical reason
/// as the system gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    /// What did not work.
    pub(crate) text: Text,
    /// The reason in the words of the system; may be empty.
    pub(crate) detail: String,
}

impl Failure {
    /// A failure with its technical reason.
    pub(crate) fn new(text: Text, detail: impl Into<String>) -> Self {
        Self {
            text,
            detail: detail.into(),
        }
    }
}

/// Counters of a running scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ScanProgress {
    /// Files found.
    pub(crate) files: u64,
    /// Folders found.
    pub(crate) dirs: u64,
    /// Allocated bytes counted.
    pub(crate) allocated: u64,
    /// Folders skipped.
    pub(crate) skipped: u64,
    /// Steps taken on the current drive.
    pub(crate) done: u64,
    /// Steps in all on the current drive; 0 if unknown.
    pub(crate) total: u64,
    /// The drive being scanned, counted from 0, and the number of drives.
    pub(crate) part: (usize, usize),
}

impl ScanProgress {
    /// How much of the whole scan is done, from 0 to 1, if that can be known.
    pub(crate) fn fraction(&self) -> Option<f64> {
        let (part, parts) = self.part;
        if self.total == 0 || parts == 0 {
            return None;
        }
        let current = (self.done as f64 / self.total as f64).min(1.0);
        Some(((part as f64 + current) / parts as f64).min(1.0))
    }
}

/// What is being scanned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScanKind {
    /// The whole target for the first time; partial results are shown.
    Fresh,
    /// The whole target again; the old results stay until the end.
    Refresh,
    /// Only one folder again.
    Subtree(NodeId),
}

/// Where the scan stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScanPhase {
    /// Nothing has been scanned.
    Idle,
    /// Finding out whether drives can be read directly, or asking the user about it.
    Checking,
    /// A scan is running.
    Running {
        /// What it covers.
        kind: ScanKind,
        /// Its counters.
        progress: ScanProgress,
        /// The user has cancelled it, and it is stopping.
        cancelling: bool,
    },
    /// The results are complete.
    Finished,
    /// The scan was cancelled; the results are incomplete.
    Cancelled,
    /// The scan produced nothing.
    Failed(Failure),
}

/// How exact the sizes of a scanned root are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accuracy {
    /// Read from the MFT.
    Exact,
    /// Estimated by the directory walker.
    Estimated,
    /// Read from the MFT, but a folder was refreshed with the directory walker.
    Mixed,
}

/// The facts about one scanned drive or folder, besides its tree.
#[derive(Debug, Clone)]
pub(crate) struct PartSummary {
    /// The drive root or folder.
    pub(crate) root: PathBuf,
    /// How exact its sizes are.
    pub(crate) accuracy: Accuracy,
    /// Why the drive was walked although reading the MFT was tried.
    pub(crate) fallback: Option<String>,
    /// Folders whose contents are missing.
    pub(crate) skipped: Vec<Skipped>,
    /// Directory entries that could not be read.
    pub(crate) entry_errors: u64,
    /// How long the scan took.
    pub(crate) elapsed: Duration,
    /// The breakdown of the used space; `None` for a folder or a cancelled scan.
    pub(crate) reconciliation: Option<Result<Arc<Reconciliation>, String>>,
    /// Why this part could not be scanned at all. The other parts are still there.
    pub(crate) failure: Option<String>,
}

/// The result of scanning a target.
#[derive(Debug, Clone)]
pub(crate) struct ScanOutput {
    /// The tree; joined if there are several drives.
    pub(crate) tree: Arc<Tree>,
    /// One entry per drive, or one for the folder.
    pub(crate) parts: Vec<PartSummary>,
    /// The scan was cancelled, so the tree is incomplete.
    pub(crate) cancelled: bool,
}

/// The result of scanning one folder again.
#[derive(Debug, Clone)]
pub(crate) struct SubtreeOutput {
    /// The whole tree with the folder replaced; `None` if the scan was cancelled.
    pub(crate) tree: Option<Arc<Tree>>,
    /// The folder that was scanned.
    pub(crate) path: PathBuf,
    /// How exact its sizes are.
    pub(crate) accuracy: Accuracy,
    /// Folders in it whose contents are missing.
    pub(crate) skipped: Vec<Skipped>,
}

/// Lists computed from a whole tree.
#[derive(Debug, Clone, Default)]
pub(crate) struct Derived {
    /// The largest files that pass the filter.
    pub(crate) large_files: Arc<Vec<NodeId>>,
    /// Totals per extension, largest first.
    pub(crate) extensions: Arc<Vec<ExtensionStat>>,
    /// Totals per kind of file, made from `extensions`.
    pub(crate) kinds: Arc<Vec<CategoryStat>>,
}

/// Which field of the filter an edit belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterField {
    /// Part of the name.
    Name,
    /// The extension.
    Extension,
    /// Smallest size.
    MinSize,
    /// Largest size.
    MaxSize,
    /// First day.
    After,
    /// Last day.
    Before,
}

/// The texts in the filter fields, exactly as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FilterInput {
    /// Part of the name.
    pub(crate) name: String,
    /// The extension.
    pub(crate) extension: String,
    /// Smallest size, such as `100 MB`.
    pub(crate) min_size: String,
    /// Largest size.
    pub(crate) max_size: String,
    /// First day, such as `2025-01-01`.
    pub(crate) after: String,
    /// Last day.
    pub(crate) before: String,
}

impl FilterInput {
    fn field_mut(&mut self, field: FilterField) -> &mut String {
        match field {
            FilterField::Name => &mut self.name,
            FilterField::Extension => &mut self.extension,
            FilterField::MinSize => &mut self.min_size,
            FilterField::MaxSize => &mut self.max_size,
            FilterField::After => &mut self.after,
            FilterField::Before => &mut self.before,
        }
    }

    /// The filter these texts mean, and the fields that make no sense. Those are left out
    /// of the filter, so that it does not jump while the user is typing.
    pub(crate) fn parse(&self) -> (Filter, Vec<FilterField>) {
        fn read<T>(
            text: &str,
            field: FilterField,
            invalid: &mut Vec<FilterField>,
            parse: impl Fn(&str) -> Option<T>,
        ) -> Option<T> {
            if text.trim().is_empty() {
                return None;
            }
            let value = parse(text);
            if value.is_none() {
                invalid.push(field);
            }
            value
        }

        let mut invalid = Vec::new();
        let text = |text: &str| (!text.trim().is_empty()).then(|| text.trim().to_string());
        let filter = Filter {
            name_contains: text(&self.name),
            extension: text(&self.extension).map(|extension| {
                // People also write `*.txt`; `.` alone means files without an extension.
                extension
                    .strip_prefix('*')
                    .map_or(extension.clone(), str::to_string)
            }),
            min_size: read(
                &self.min_size,
                FilterField::MinSize,
                &mut invalid,
                parse_size,
            ),
            max_size: read(
                &self.max_size,
                FilterField::MaxSize,
                &mut invalid,
                parse_size,
            ),
            modified_after: read(&self.after, FilterField::After, &mut invalid, |text| {
                parse_date(text, DayEdge::Start)
            }),
            modified_before: read(&self.before, FilterField::Before, &mut invalid, |text| {
                parse_date(text, DayEdge::End)
            }),
        };
        (filter, invalid)
    }
}

/// The tab at the top right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    /// Totals per extension.
    Extensions,
    /// The largest files.
    LargeFiles,
    /// Files and folders by name or path.
    Search,
    /// Cleanup hints, old files, build output and empty folders.
    Hints,
    /// Entries collected for deletion.
    Basket,
    /// Snapshots and what has changed.
    Changes,
    /// The breakdown of the used space.
    Reconciliation,
}

/// The format of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExportFormat {
    /// Comma separated values.
    Csv,
    /// JSON.
    Json,
}

impl ExportFormat {
    /// The file name extension without the dot.
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// The dialog that is open. There is at most one.
pub(crate) enum Dialog {
    /// Offers the drives and a field for a folder.
    ChooseTarget,
    /// Explains administrator rights before a drive is walked without them.
    AdminNotice {
        /// What the user wanted to scan.
        target: ScanTarget,
    },
    /// Asks before moving the accepted items to the Recycle Bin.
    ConfirmRecycle(DeleteRequest),
    /// Asks before deleting the accepted items for good.
    ConfirmPermanent(DeleteRequest),
    /// Reports items that were not deleted.
    DeleteResults(Vec<Outcome>),
    /// Asks where to export to.
    Export {
        /// CSV or JSON.
        format: ExportFormat,
        /// The suggested path.
        path: String,
        /// Why the last attempt failed.
        error: Option<Failure>,
    },
    /// Lists the skipped folders.
    SkippedFolders,
    /// The details of an entry.
    Details(Details),
    /// The settings.
    Settings,
}

/// What a confirmation dialog is about.
pub(crate) struct DeleteRequest {
    /// Accepted and refused items, with their count and allocated size.
    pub(crate) plan: Plan,
    /// Different for every request, so that an answer cannot count for another one.
    pub(crate) number: u64,
    nodes: Vec<NodeId>,
}

/// A deletion that is running.
#[derive(Debug, Clone)]
pub(crate) struct Deleting {
    /// Recycle Bin or permanent.
    pub(crate) how: How,
    /// Items finished.
    pub(crate) done: usize,
    /// Items in all.
    pub(crate) total: usize,
    /// The user has cancelled; the item in progress is still finished.
    pub(crate) cancelling: bool,
    cancel: Arc<AtomicBool>,
}

/// A short message that needs no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    /// The message.
    pub(crate) text: Text,
    /// Values for the placeholders of the message.
    pub(crate) values: Vec<String>,
    /// The technical reason of a failure.
    pub(crate) detail: String,
    /// Whether something went wrong.
    pub(crate) is_error: bool,
}

impl Notice {
    pub(crate) fn info(text: Text, values: Vec<String>) -> Self {
        Self {
            text,
            values,
            detail: String::new(),
            is_error: false,
        }
    }
}

impl From<Failure> for Notice {
    fn from(failure: Failure) -> Self {
        Self {
            text: failure.text,
            values: Vec::new(),
            detail: failure.detail,
            is_error: true,
        }
    }
}

/// Asks the tree list to bring a row into view. Act on it when `serial` changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScrollTo {
    /// The row.
    pub(crate) index: usize,
    /// Different for every request.
    pub(crate) serial: u64,
}

/// Where a selection was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// In the folder tree, so the row is in view already.
    Tree,
    /// Anywhere else; the tree opens the folders above it and scrolls to it.
    Elsewhere,
}

/// Whether a drive can be read directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VolumeAccess {
    /// It can, so the scan will be exact.
    Granted,
    /// Only with administrator rights.
    Denied,
    /// It makes no difference, for example because the drive is not NTFS.
    Irrelevant,
}

/// Held by a partial tree on its way to the user interface. Until it is dropped, the
/// worker sends no other, so that copies do not pile up behind a busy interface.
#[derive(Debug)]
pub(crate) struct Receipt(Arc<AtomicBool>);

impl Receipt {
    /// Takes the only receipt of a flag, unless it is still out.
    pub(crate) fn take(flag: &Arc<AtomicBool>) -> Option<Self> {
        (!flag.swap(true, Ordering::SeqCst)).then(|| Self(Arc::clone(flag)))
    }
}

impl Drop for Receipt {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Which work a panicking worker was doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Work {
    /// Listing drives.
    Drives,
    /// Checking the access to drives, for the scan with this number.
    Access(u64),
    /// The scan with this number.
    Scan(u64),
    /// Preparing the view of a new tree, with its number.
    Adopt(u64),
    /// Building rows.
    Rows,
    /// Finding large files, hints and the like.
    Lists,
    /// Snapshots.
    Snapshots,
    /// Preparing a deletion.
    Plan,
    /// Deleting.
    Delete,
    /// Exporting.
    Export,
    /// Saving settings.
    Settings,
    /// Clipboard, Explorer and terminal.
    Shell,
}

/// Everything that can happen: first what the user does, then what workers report.
pub(crate) enum Action {
    /// Opens a dialog that needs no preparation (target, skipped folders, settings).
    OpenDialog(SimpleDialog),
    /// Closes the open dialog without doing what it offers.
    CloseDialog,
    /// Hides the notice.
    DismissNotice,
    /// Scans what is typed in the target field.
    ScanText(String),
    /// Scans drives or a folder.
    Scan(ScanTarget),
    /// The answer "continue without administrator rights".
    ContinueWithoutRights {
        /// Never explain it again.
        remember: bool,
    },
    /// Stops the running scan.
    CancelScan,
    /// `F5`: scans the whole target again.
    RefreshAll,
    /// Scans only the selected folder again, or the folder of the selected file.
    RefreshSelected,
    /// Selects an entry.
    Select(NodeId, Origin),
    /// Selects a row of the tree by its index.
    SelectRow(usize),
    /// Opens or closes a folder of the tree.
    Toggle(NodeId),
    /// A key in the tree, with the number of rows that fit in the list.
    Key(Key, usize),
    /// A click on a column header.
    SortBy(SortKey),
    /// Highlights an extension in the treemap, or with `None` nothing.
    HighlightExtension(Option<String>),
    /// Shows a folder, or the folder of a file, in the treemap.
    ZoomIn(NodeId),
    /// Shows the folder above in the treemap.
    ZoomOut,
    /// Shows everything in the treemap.
    ZoomReset,
    /// `Backspace`: zooms out, or selects the folder above if the treemap shows everything.
    GoUp,
    /// The pointer is over an entry of the treemap.
    Hover(Option<NodeId>),
    /// Text was typed in a filter field.
    SetFilter(FilterField, String),
    /// Empties all filter fields.
    ClearFilter,
    /// Shows a tab.
    ShowTab(Tab),
    /// About the basket.
    Basket(BasketAction),
    /// About old files and build output.
    Cleanup(CleanupAction),
    /// About the search.
    Search(SearchAction),
    /// About kinds of files.
    Types(TypesAction),
    /// About the details of an entry.
    Details(DetailsAction),
    /// About snapshots.
    Changes(ChangesAction),
    /// Colours the treemap by age instead of extension.
    SetTreemapAge(bool),
    /// Shows folders as blocks in the treemap, or all files at once.
    SetTreemapBlocks(bool),
    /// Splits a folder in the block view, and what hides it inside the zoomed folder.
    SplitBlock(NodeId),
    /// Shows a folder as one block again. Folders inside it are forgotten, so that
    /// splitting it again shows one level.
    MergeBlock(NodeId),
    /// Merges all blocks.
    MergeAllBlocks,
    /// `Ctrl+C`: copies the path of the selected entry.
    CopyPath,
    /// Shows the selected entry in File Explorer.
    ShowInExplorer,
    /// Opens a terminal in the selected folder, or in the folder of the selected file.
    OpenTerminal,
    /// `Del` or the menu: asks before deleting the selected entry.
    RequestDelete(How),
    /// The answer "yes" to the confirmation dialog for this way of deleting.
    ConfirmDelete(How),
    /// Stops deleting after the current item.
    CancelDelete,
    /// Asks where to export to.
    RequestExport(ExportFormat),
    /// Exports to the path typed in the export dialog.
    ConfirmExport(String),
    /// Changes the language; `None` follows Windows.
    SetLanguage(Option<Lang>),
    /// Changes the theme.
    SetTheme(Theme),
    /// Turns the notice about administrator rights on or off.
    SetAdminNotice(bool),
    /// Shows or hides free space in the treemap.
    SetShowFree(bool),
    /// Shows or hides unexplained space in the treemap.
    SetShowUnexplained(bool),
    /// The panel borders were moved.
    SetPanels(Panels),
    /// The window was moved, resized or maximized.
    SetWindow(WindowBounds),

    /// The drives of this computer.
    DrivesListed(Vec<DriveInfo>),
    /// Whether the drives of a target can be read directly.
    AccessChecked {
        /// The number of the request.
        generation: u64,
        /// The target it was about.
        target: ScanTarget,
        /// The answer; [`VolumeAccess::Denied`] if any drive is denied.
        access: VolumeAccess,
    },
    /// Counters of a running scan.
    Progress {
        /// The number of the scan.
        generation: u64,
        /// The counters.
        progress: ScanProgress,
    },
    /// The tree as far as it is known.
    PartialTree {
        /// The number of the scan.
        generation: u64,
        /// The tree.
        tree: Arc<Tree>,
        /// Allows the next partial tree once it is dropped.
        receipt: Receipt,
    },
    /// The target was scanned.
    ScanFinished {
        /// The number of the scan.
        generation: u64,
        /// Tree and facts.
        output: ScanOutput,
    },
    /// One folder was scanned again.
    SubtreeFinished {
        /// The number of the scan.
        generation: u64,
        /// The new tree and facts.
        output: SubtreeOutput,
    },
    /// The scan produced nothing.
    ScanFailed {
        /// The number of the scan.
        generation: u64,
        /// Why.
        failure: Failure,
    },
    /// The view of a new tree is ready.
    Adopted {
        /// The number of the request.
        ticket: u64,
        /// Rows, selection and zoom in the new tree.
        view: Box<CarriedView>,
        /// Its lists.
        derived: Derived,
    },
    /// The rows of a folder are ready.
    RowsBuilt {
        /// The revision of the tree they belong to.
        tree_revision: u64,
        /// The rows.
        block: Block,
    },
    /// The large files for the current filter.
    LargeFilesFound {
        /// The request they answer.
        latest: Latest,
        /// The revision of the tree they belong to.
        tree_revision: u64,
        /// The files, largest first.
        files: Arc<Vec<NodeId>>,
    },
    /// The cleanup hints.
    HintsFound {
        /// The revision of the tree they belong to.
        tree_revision: u64,
        /// The hints.
        hints: Arc<Vec<HintGroup>>,
    },
    /// A deletion is ready to be shown to the user.
    DeletePlanned {
        /// The request it answers.
        latest: Latest,
        /// The revision of the tree it was made from.
        tree_revision: u64,
        /// The entries it is about.
        nodes: Vec<NodeId>,
        /// The plan.
        plan: Plan,
    },
    /// Another item was dealt with.
    DeleteProgress {
        /// Items finished.
        done: usize,
    },
    /// The deletion has ended.
    DeleteFinished {
        /// What happened to each item.
        outcomes: Vec<Outcome>,
        /// The tree without the deleted items; `None` if nothing was deleted.
        tree: Option<Arc<Tree>>,
    },
    /// A path for an export that does not exist yet.
    ExportSuggested(ExportFormat, String),
    /// The export has ended.
    ExportFinished(Result<PathBuf, Failure>),
    /// The path is on the clipboard.
    PathCopied,
    /// Something outside of the scan did not work.
    Failed(Failure),
    /// A worker panicked.
    WorkerPanicked(Work, String),
}

/// A dialog that can be opened directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SimpleDialog {
    /// [`Dialog::ChooseTarget`]
    ChooseTarget,
    /// [`Dialog::SkippedFolders`]
    SkippedFolders,
    /// [`Dialog::Settings`]
    Settings,
}

/// Work to start with [`super::worker::run`].
pub(crate) enum Effect {
    /// Lists the drives.
    ListDrives,
    /// Finds out whether the drives of a target can be read directly.
    CheckAccess {
        /// To be returned.
        generation: u64,
        /// The target.
        target: ScanTarget,
    },
    /// Scans a target.
    Scan {
        /// To be returned.
        generation: u64,
        /// The target.
        target: ScanTarget,
        /// Whether to send partial trees.
        partial: bool,
        /// Stops the scan.
        cancel: CancelToken,
    },
    /// Scans one folder and replaces it in a copy of the tree.
    ScanSubtree {
        /// To be returned.
        generation: u64,
        /// The current tree.
        tree: Arc<Tree>,
        /// The folder.
        at: NodeId,
        /// Stops the scan.
        cancel: CancelToken,
    },
    /// Prepares the view and the lists of a new tree.
    Adopt {
        /// To be returned.
        ticket: u64,
        /// The tree the view belongs to, if it is to be kept.
        old: Option<Arc<Tree>>,
        /// The new tree.
        new: Arc<Tree>,
        /// What to keep.
        view: Box<ViewSnapshot>,
        /// The filter for the large files.
        filter: Filter,
        /// The lists, if they were made already.
        derived: Option<Derived>,
    },
    /// Builds the rows of a large folder.
    BuildRows {
        /// To be returned.
        tree_revision: u64,
        /// The tree.
        tree: Arc<Tree>,
        /// Which rows.
        request: BlockRequest,
    },
    /// Finds the large files for a filter that was just typed.
    FindLargeFiles {
        /// To be returned; skip the work when it is out of date.
        latest: Latest,
        /// To be returned.
        tree_revision: u64,
        /// The tree.
        tree: Arc<Tree>,
        /// The filter.
        filter: Filter,
    },
    /// Finds the cleanup hints.
    FindHints {
        /// To be returned.
        tree_revision: u64,
        /// The tree.
        tree: Arc<Tree>,
    },
    /// Finds old files and build output.
    Cleanup(CleanupEffect),
    /// Searches all files and folders.
    Search(SearchEffect),
    /// Finds out what is in the folder of the details dialog.
    Details(DetailsEffect),
    /// Lists, saves or compares snapshots.
    Changes(ChangesEffect),
    /// Collects what a deletion would do, without touching the disk.
    PlanDelete {
        /// To be returned.
        latest: Latest,
        /// To be returned.
        tree_revision: u64,
        /// The tree.
        tree: Arc<Tree>,
        /// The entries to delete.
        nodes: Vec<NodeId>,
        /// Recycle Bin or permanent.
        how: How,
    },
    /// Deletes what the user has confirmed, then removes it from a copy of the tree.
    Delete {
        /// The confirmed plan.
        plan: ConfirmedPlan,
        /// The tree.
        tree: Arc<Tree>,
        /// The entries of the plan.
        nodes: Vec<NodeId>,
        /// Stops after the current item.
        cancel: Arc<AtomicBool>,
    },
    /// Finds a path for an export.
    SuggestExport(ExportFormat),
    /// Writes an export.
    Export {
        /// The tree.
        tree: Arc<Tree>,
        /// CSV or JSON.
        format: ExportFormat,
        /// A file that does not exist yet.
        path: PathBuf,
        /// Whether to mark folder sizes as estimates.
        estimated: bool,
    },
    /// Puts UTF-16 text on the clipboard. The worker does this at once on the calling
    /// thread, because Windows accepts it only from the UI thread.
    CopyText(Vec<u16>),
    /// Shows an item in File Explorer.
    ShowInExplorer(PathBuf),
    /// Opens a terminal in a folder.
    OpenTerminal(PathBuf),
    /// Writes the settings file.
    SaveSettings {
        /// Skip the work when it is out of date.
        latest: Latest,
        /// The settings.
        settings: Box<Settings>,
    },
}

/// What to do once a new tree has been adopted.
enum Purpose {
    /// Shows unfinished results.
    Partial,
    /// Ends a scan of the target.
    Scan {
        parts: Vec<PartSummary>,
        cancelled: bool,
    },
    /// Ends the refresh of a folder.
    Subtree(SubtreeOutput),
    /// Shows the tree after a deletion.
    Deletion,
}

/// A new tree whose view is being prepared.
struct Adopting {
    ticket: u64,
    tree: Arc<Tree>,
    purpose: Purpose,
    /// The state of the view and the filter that the request was made from.
    view_revision: u64,
    filter: Filter,
    tries: u32,
}

/// The whole state of the application. The fields are for reading; change them only with
/// [`handle`](Self::handle).
pub(crate) struct AppState {
    /// The language in use.
    pub(crate) lang: Lang,
    /// Choices that are kept between runs. The two toggles of the treemap are below.
    pub(crate) settings: Settings,
    /// The drives of this computer.
    pub(crate) drives: Vec<DriveInfo>,
    /// What was scanned last or is being scanned.
    pub(crate) target: Option<ScanTarget>,
    /// The current tree. All ids in this state belong to it.
    pub(crate) tree: Option<Arc<Tree>>,
    /// Grows whenever `tree` changes.
    pub(crate) tree_revision: u64,
    /// Where the scan stands.
    pub(crate) scan: ScanPhase,
    /// Facts about each scanned drive or folder.
    pub(crate) parts: Vec<PartSummary>,
    /// The visible rows of the folder tree.
    pub(crate) rows: TreeRows,
    /// The selected entry, the same in all lists and the treemap.
    pub(crate) selected: Option<NodeId>,
    /// The entry under the pointer in the treemap.
    pub(crate) hovered: Option<NodeId>,
    /// The extension or kind of files that the treemap highlights.
    pub(crate) highlight: Option<Highlight>,
    /// The folder the treemap shows.
    pub(crate) zoom: NodeId,
    /// The filter fields as typed.
    pub(crate) filter_input: FilterInput,
    /// The filter they mean.
    pub(crate) filter: Filter,
    /// Filter fields that could not be understood.
    pub(crate) filter_errors: Vec<FilterField>,
    /// The largest files that pass the filter, at most [`LARGE_FILE_LIMIT`].
    pub(crate) large_files: Arc<Vec<NodeId>>,
    /// Totals per extension, largest first.
    pub(crate) extensions: Arc<Vec<ExtensionStat>>,
    /// The extensions grouped into kinds of files.
    pub(crate) types: Types,
    /// The sizes on disk have changed since the used space was read.
    pub(crate) reconciliation_stale: bool,
    /// Whether the treemap shows free space.
    pub(crate) show_free: bool,
    /// Whether the treemap shows unexplained space.
    pub(crate) show_unexplained: bool,
    /// The cleanup hints.
    pub(crate) hints: Arc<Vec<HintGroup>>,
    /// Entries collected for deletion.
    pub(crate) basket: Basket,
    /// Old files and build output.
    pub(crate) cleanup: Cleanup,
    /// The search over all files and folders.
    pub(crate) search: Search,
    /// The requests of the details dialog.
    pub(crate) details: DetailsRequests,
    /// Snapshots and what has changed.
    pub(crate) changes: Changes,
    /// Whether the treemap shows ages instead of extensions.
    pub(crate) treemap_age: bool,
    /// Whether the treemap shows folders as blocks that are split one by one.
    pub(crate) treemap_blocks: bool,
    /// The folders that the block view has split. The zoomed folder counts as split without
    /// being listed.
    pub(crate) open_blocks: Arc<BTreeSet<NodeId>>,
    /// The visible tab.
    pub(crate) tab: Tab,
    /// The open dialog.
    pub(crate) dialog: Option<Dialog>,
    /// A message to show until it is dismissed or replaced.
    pub(crate) notice: Option<Notice>,
    /// The last request to bring a row into view.
    pub(crate) scroll_to: Option<ScrollTo>,
    /// The running deletion.
    pub(crate) deleting: Option<Deleting>,
    /// Whether an export is being written.
    pub(crate) exporting: bool,

    system_lang: Lang,
    /// The user has decided to scan without administrator rights in this run.
    rights_declined: bool,
    /// The tree is complete as of the last scan.
    pub(crate) complete: bool,
    generation: u64,
    cancel: Option<CancelToken>,
    last_ticket: u64,
    adopting: Option<Adopting>,
    /// Grows whenever something changes that has to be carried to a new tree.
    view_revision: u64,
    filter_requests: Latest,
    plan_requests: Latest,
    settings_requests: Latest,
}

impl AppState {
    /// The state at the start, and the first work to do.
    pub(crate) fn new(settings: Settings, system_lang: Lang) -> (Self, Vec<Effect>) {
        let state = Self {
            lang: settings.language.unwrap_or(system_lang),
            show_free: settings.show_free,
            show_unexplained: settings.show_unexplained,
            treemap_age: settings.treemap_age,
            treemap_blocks: settings.treemap_blocks,
            open_blocks: Arc::default(),
            settings,
            drives: Vec::new(),
            target: None,
            tree: None,
            tree_revision: 0,
            scan: ScanPhase::Idle,
            parts: Vec::new(),
            rows: TreeRows::default(),
            selected: None,
            hovered: None,
            highlight: None,
            zoom: NodeId(0),
            filter_input: FilterInput::default(),
            filter: Filter::default(),
            filter_errors: Vec::new(),
            large_files: Arc::default(),
            extensions: Arc::default(),
            types: Types::default(),
            reconciliation_stale: false,
            hints: Arc::default(),
            basket: Basket::default(),
            cleanup: Cleanup::default(),
            search: Search::default(),
            details: DetailsRequests::default(),
            changes: Changes::default(),
            tab: Tab::Extensions,
            dialog: None,
            notice: None,
            scroll_to: None,
            deleting: None,
            exporting: false,
            system_lang,
            rights_declined: false,
            complete: false,
            generation: 0,
            cancel: None,
            last_ticket: 0,
            adopting: None,
            view_revision: 0,
            filter_requests: Latest::default(),
            plan_requests: Latest::default(),
            settings_requests: Latest::default(),
        };
        (state, vec![Effect::ListDrives])
    }

    /// Takes in what happened and returns the work to start.
    pub(crate) fn handle(&mut self, action: Action) -> Vec<Effect> {
        match action {
            Action::OpenDialog(dialog) => self.open_dialog(dialog),
            Action::CloseDialog => self.close_dialog(),
            Action::DismissNotice => {
                self.notice = None;
                Vec::new()
            }
            Action::ScanText(text) => match ScanTarget::parse(&text) {
                Some(target) => self.start_scan(target),
                None => self.fail(Failure::new(Text::TargetInvalid, "")),
            },
            Action::Scan(target) => self.start_scan(target),
            Action::ContinueWithoutRights { remember } => self.continue_without_rights(remember),
            Action::CancelScan => self.cancel_scan(),
            Action::RefreshAll => self.refresh_all(),
            Action::RefreshSelected => self.refresh_selected(),
            Action::Select(id, origin) => self.select(id, origin),
            Action::SelectRow(index) => match self.rows.set_cursor_index(index) {
                Some(id) => self.select(id, Origin::Tree),
                None => Vec::new(),
            },
            Action::Toggle(id) => self.toggle(id),
            Action::Key(key, page) => self.key(key, page),
            Action::SortBy(key) => self.sort_by(key),
            Action::HighlightExtension(extension) => {
                self.highlight = extension.map(|text| Highlight::Extension(text.to_lowercase()));
                Vec::new()
            }
            Action::ZoomIn(id) => {
                if let Some(folder) = self.folder_of(id) {
                    self.set_zoom(folder);
                }
                Vec::new()
            }
            Action::ZoomOut => {
                self.zoom_out();
                Vec::new()
            }
            Action::ZoomReset => {
                self.set_zoom(NodeId(0));
                Vec::new()
            }
            Action::GoUp => self.go_up(),
            Action::Hover(id) => {
                self.hovered = id.filter(|&id| self.exists(id));
                Vec::new()
            }
            Action::SetFilter(field, text) => {
                *self.filter_input.field_mut(field) = text;
                self.apply_filter()
            }
            Action::ClearFilter => {
                self.filter_input = FilterInput::default();
                self.apply_filter()
            }
            Action::ShowTab(tab) => {
                self.tab = tab;
                Vec::new()
            }
            Action::Basket(action) => self.basket_action(action),
            Action::Cleanup(action) => self.cleanup_action(action),
            Action::Search(action) => self.search_action(action),
            Action::Types(action) => self.types_action(action),
            Action::Details(action) => self.details_action(action),
            Action::Changes(action) => self.changes_action(action),
            Action::SetTreemapAge(show) => {
                self.treemap_age = show;
                self.save_settings()
            }
            Action::SetTreemapBlocks(show) => {
                self.treemap_blocks = show;
                self.save_settings()
            }
            Action::SplitBlock(id) => {
                self.split_block(id);
                Vec::new()
            }
            Action::MergeBlock(id) => {
                self.merge_block(id);
                Vec::new()
            }
            Action::MergeAllBlocks => {
                self.set_open_blocks(BTreeSet::new());
                Vec::new()
            }
            Action::CopyPath => match self.selected_path_wide() {
                Some(path) => vec![Effect::CopyText(path)],
                None => Vec::new(),
            },
            Action::ShowInExplorer => match self.selected_path_wide() {
                Some(path) => vec![Effect::ShowInExplorer(wide_to_os(&path).into())],
                None => Vec::new(),
            },
            Action::OpenTerminal => {
                let folder = self.selected.and_then(|id| self.folder_of(id));
                match folder.and_then(|id| self.path_wide(id)) {
                    Some(path) => vec![Effect::OpenTerminal(wide_to_os(&path).into())],
                    None => Vec::new(),
                }
            }
            Action::RequestDelete(how) => self.request_delete(how),
            Action::ConfirmDelete(how) => self.confirm_delete(how),
            Action::CancelDelete => {
                if let Some(deleting) = &mut self.deleting {
                    deleting.cancelling = true;
                    deleting.cancel.store(true, Ordering::SeqCst);
                }
                Vec::new()
            }
            Action::RequestExport(format) => {
                if self.tree.is_none() || self.is_busy() || self.exporting {
                    return self.wait_for_scan();
                }
                vec![Effect::SuggestExport(format)]
            }
            Action::ConfirmExport(path) => self.confirm_export(&path),
            Action::SetLanguage(language) => {
                self.settings.language = language;
                self.lang = language.unwrap_or(self.system_lang);
                self.save_settings()
            }
            Action::SetTheme(theme) => {
                self.settings.theme = theme;
                self.save_settings()
            }
            Action::SetAdminNotice(show) => {
                self.settings.admin_notice = show;
                self.save_settings()
            }
            Action::SetShowFree(show) => {
                self.show_free = show;
                self.save_settings()
            }
            Action::SetShowUnexplained(show) => {
                self.show_unexplained = show;
                self.save_settings()
            }
            Action::SetPanels(panels) => {
                self.settings.panels = panels.clamped();
                self.save_settings()
            }
            Action::SetWindow(bounds) => {
                let bounds = bounds.checked();
                if bounds.is_none() || bounds == self.settings.window {
                    return Vec::new();
                }
                self.settings.window = bounds;
                self.save_settings()
            }

            Action::DrivesListed(drives) => {
                self.drives = drives;
                Vec::new()
            }
            Action::AccessChecked {
                generation,
                target,
                access,
            } => self.access_checked(generation, target, access),
            Action::Progress {
                generation,
                progress: new,
            } => {
                if generation == self.generation
                    && let ScanPhase::Running { progress, .. } = &mut self.scan
                {
                    *progress = new;
                }
                Vec::new()
            }
            Action::PartialTree {
                generation,
                tree,
                receipt,
            } => {
                let effects = self.partial_tree(generation, tree);
                // Only now may the worker copy the next one.
                drop(receipt);
                effects
            }
            Action::ScanFinished { generation, output } => self.scan_finished(generation, output),
            Action::SubtreeFinished { generation, output } => {
                self.subtree_finished(generation, output)
            }
            Action::ScanFailed {
                generation,
                failure,
            } => self.scan_failed(generation, failure),
            Action::Adopted {
                ticket,
                view,
                derived,
            } => self.adopted(ticket, *view, derived),
            Action::RowsBuilt {
                tree_revision,
                block,
            } => self.rows_built(tree_revision, block),
            Action::LargeFilesFound {
                latest,
                tree_revision,
                files,
            } => {
                if latest.is_current() && tree_revision == self.tree_revision {
                    self.large_files = files;
                }
                Vec::new()
            }
            Action::HintsFound {
                tree_revision,
                hints,
            } => {
                if tree_revision == self.tree_revision {
                    self.hints = hints;
                }
                Vec::new()
            }
            Action::DeletePlanned {
                latest,
                tree_revision,
                nodes,
                plan,
            } => {
                let current = latest.is_current() && tree_revision == self.tree_revision;
                if current && self.dialog.is_none() && !self.is_busy() {
                    let how = plan.how();
                    let request = DeleteRequest {
                        plan,
                        number: latest.number,
                        nodes,
                    };
                    self.dialog = Some(match how {
                        How::Recycle => Dialog::ConfirmRecycle(request),
                        How::Permanent => Dialog::ConfirmPermanent(request),
                    });
                }
                Vec::new()
            }
            Action::DeleteProgress { done } => {
                if let Some(deleting) = &mut self.deleting {
                    deleting.done = done;
                }
                Vec::new()
            }
            Action::DeleteFinished { outcomes, tree } => self.delete_finished(outcomes, tree),
            Action::ExportSuggested(format, path) => {
                if self.dialog.is_none() {
                    self.dialog = Some(Dialog::Export {
                        format,
                        path,
                        error: None,
                    });
                }
                Vec::new()
            }
            Action::ExportFinished(result) => {
                self.exporting = false;
                match result {
                    Ok(path) => {
                        let path = path.display().to_string();
                        self.notice = Some(Notice::info(Text::ExportDone, vec![path]));
                    }
                    Err(failure) => self.notice = Some(failure.into()),
                }
                Vec::new()
            }
            Action::PathCopied => {
                self.notice = Some(Notice::info(Text::PathCopied, Vec::new()));
                Vec::new()
            }
            Action::Failed(failure) => self.fail(failure),
            Action::WorkerPanicked(work, detail) => self.worker_panicked(work, detail),
        }
    }

    // What the views read.

    /// Whether a scan, a deletion or the preparation of a new tree is under way. Another
    /// deletion, refresh or export has to wait for it.
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self.scan, ScanPhase::Checking | ScanPhase::Running { .. })
            || self.deleting.is_some()
            || self.adopting.is_some()
    }

    /// Whether the results are only a part, because the scan is running or was cancelled.
    pub(crate) fn is_partial(&self) -> bool {
        self.tree.is_some() && !self.complete
    }

    /// The exact full path of an entry in UTF-16; `None` for the root above several drives.
    pub(crate) fn path_wide(&self, id: NodeId) -> Option<Vec<u16>> {
        let tree = self.tree.as_ref()?;
        Some(tree.path_wide(id)).filter(|path| !path.is_empty())
    }

    /// The path of the selected entry for display.
    pub(crate) fn selected_path(&self) -> Option<String> {
        self.selected_path_wide()
            .map(|path| String::from_utf16_lossy(&path))
    }

    /// The extension of the selected file in lower case, to mark its row in the extension
    /// list; empty if it has none.
    pub(crate) fn selected_extension(&self) -> Option<String> {
        let tree = self.tree.as_ref()?;
        let id = self.selected?;
        if tree.kind(id) == NodeKind::Dir {
            return None;
        }
        let name = tree.name_lossy(id).to_lowercase();
        // A dot at the start does not begin an extension.
        Some(match name.rsplit_once('.') {
            Some((before, extension)) if !before.is_empty() => extension.to_string(),
            _ => String::new(),
        })
    }

    /// Free space for the treemap: of all scanned drives, while everything is shown and
    /// the toggle is on.
    pub(crate) fn treemap_free(&self) -> Option<u64> {
        if !self.show_free {
            return None;
        }
        self.sum_of_drives(|drive| drive.free)
    }

    /// Unexplained space for the treemap, like [`treemap_free`](Self::treemap_free). A
    /// negative difference has no area; the breakdown of the used space shows it.
    pub(crate) fn treemap_unexplained(&self) -> Option<u64> {
        if !self.show_unexplained {
            return None;
        }
        self.sum_of_drives(|drive| u64::try_from(drive.unexplained).unwrap_or(0))
    }

    fn sum_of_drives(&self, value: impl Fn(&Reconciliation) -> u64) -> Option<u64> {
        if self.zoom != NodeId(0) {
            return None;
        }
        let mut sum = None;
        for part in &self.parts {
            if let Some(Ok(drive)) = &part.reconciliation {
                sum = Some(sum.unwrap_or(0u64).saturating_add(value(drive)));
            }
        }
        sum
    }

    /// All folders whose contents are missing.
    pub(crate) fn skipped(&self) -> impl Iterator<Item = &Skipped> {
        self.parts.iter().flat_map(|part| &part.skipped)
    }

    /// How exact the sizes are as a whole; `None` before a scan has finished.
    pub(crate) fn accuracy(&self) -> Option<Accuracy> {
        let mut parts = self
            .parts
            .iter()
            .filter(|part| part.failure.is_none())
            .map(|part| part.accuracy);
        let first = parts.next()?;
        Some(if parts.all(|accuracy| accuracy == first) {
            first
        } else {
            Accuracy::Mixed
        })
    }

    // Helpers.

    fn exists(&self, id: NodeId) -> bool {
        let len = self.tree.as_ref().map_or(0, |tree| tree.len());
        usize::try_from(id.0).is_ok_and(|index| index < len)
    }

    fn selected_path_wide(&self) -> Option<Vec<u16>> {
        self.path_wide(self.selected?)
    }

    /// The entry itself if it is a folder that can be listed, otherwise the one above it.
    fn folder_of(&self, id: NodeId) -> Option<NodeId> {
        let tree = self.tree.as_ref().filter(|_| self.exists(id))?;
        let is_folder = tree.kind(id) == NodeKind::Dir && !tree.flags(id).contains(NodeFlags::LINK);
        if is_folder { Some(id) } else { tree.parent(id) }
    }

    pub(crate) fn fail(&mut self, failure: Failure) -> Vec<Effect> {
        self.notice = Some(failure.into());
        Vec::new()
    }

    pub(crate) fn wait_for_scan(&mut self) -> Vec<Effect> {
        if self.is_busy() {
            self.notice = Some(Notice::info(Text::WaitForScan, Vec::new()));
        }
        Vec::new()
    }

    pub(crate) fn save_settings(&mut self) -> Vec<Effect> {
        self.settings.show_free = self.show_free;
        self.settings.show_unexplained = self.show_unexplained;
        self.settings.treemap_age = self.treemap_age;
        self.settings.treemap_blocks = self.treemap_blocks;
        vec![Effect::SaveSettings {
            latest: self.settings_requests.next(),
            settings: Box::new(self.settings.clone()),
        }]
    }

    /// The phase when no scan is running.
    fn resting_phase(&self) -> ScanPhase {
        match (&self.tree, self.complete) {
            (None, _) => ScanPhase::Idle,
            (Some(_), true) => ScanPhase::Finished,
            (Some(_), false) => ScanPhase::Cancelled,
        }
    }

    fn open_dialog(&mut self, dialog: SimpleDialog) -> Vec<Effect> {
        if self.dialog.is_some() {
            return Vec::new();
        }
        let (dialog, effects) = match dialog {
            // Drives may have been connected since the last time.
            SimpleDialog::ChooseTarget => (Dialog::ChooseTarget, vec![Effect::ListDrives]),
            SimpleDialog::SkippedFolders => (Dialog::SkippedFolders, Vec::new()),
            SimpleDialog::Settings => (Dialog::Settings, Vec::new()),
        };
        self.dialog = Some(dialog);
        effects
    }

    fn close_dialog(&mut self) -> Vec<Effect> {
        if let Some(Dialog::AdminNotice { .. }) = self.dialog.take() {
            self.scan = self.resting_phase();
        }
        Vec::new()
    }

    // Scanning.

    fn start_scan(&mut self, target: ScanTarget) -> Vec<Effect> {
        if self.deleting.is_some() {
            return self.wait_for_scan();
        }
        self.stop_scan();
        self.dialog = None;
        self.notice = None;
        if self.rights_declined || !matches!(target, ScanTarget::Drives(_)) {
            return self.begin_scan(target);
        }
        // Without the notice there is nothing to find out first.
        if !self.settings.admin_notice {
            return self.begin_scan(target);
        }
        self.scan = ScanPhase::Checking;
        vec![Effect::CheckAccess {
            generation: self.generation,
            target,
        }]
    }

    /// Cancels a running scan and makes everything it still sends out of date.
    fn stop_scan(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.adopting = None;
        self.generation += 1;
    }

    fn access_checked(
        &mut self,
        generation: u64,
        target: ScanTarget,
        access: VolumeAccess,
    ) -> Vec<Effect> {
        if generation != self.generation || self.scan != ScanPhase::Checking {
            return Vec::new();
        }
        if access == VolumeAccess::Denied {
            self.dialog = Some(Dialog::AdminNotice { target });
            return Vec::new();
        }
        self.begin_scan(target)
    }

    fn continue_without_rights(&mut self, remember: bool) -> Vec<Effect> {
        match self.dialog.take() {
            Some(Dialog::AdminNotice { target }) => {
                self.rights_declined = true;
                if remember {
                    // Saved together with the target.
                    self.settings.admin_notice = false;
                }
                self.begin_scan(target)
            }
            other => {
                self.dialog = other;
                Vec::new()
            }
        }
    }

    fn begin_scan(&mut self, target: ScanTarget) -> Vec<Effect> {
        let refresh = self.complete && self.target.as_ref() == Some(&target);
        self.stop_scan();
        if !refresh {
            self.clear_results();
        }
        self.settings.remember_target(&target);
        self.target = Some(target.clone());
        self.notice = None;
        let cancel = self.run_scan(if refresh {
            ScanKind::Refresh
        } else {
            ScanKind::Fresh
        });
        let mut effects = self.save_settings();
        effects.push(Effect::Scan {
            generation: self.generation,
            target,
            partial: !refresh,
            cancel,
        });
        effects
    }

    fn run_scan(&mut self, kind: ScanKind) -> CancelToken {
        let cancel = CancelToken::new();
        self.cancel = Some(cancel.clone());
        self.scan = ScanPhase::Running {
            kind,
            progress: ScanProgress::default(),
            cancelling: false,
        };
        cancel
    }

    fn clear_results(&mut self) {
        self.tree = None;
        self.tree_revision += 1;
        self.complete = false;
        self.parts.clear();
        let sort = self.settings.sort;
        self.rows.replace_with(TreeRows::empty(sort));
        self.selected = None;
        self.hovered = None;
        self.highlight = None;
        self.zoom = NodeId(0);
        self.open_blocks = Arc::default();
        self.large_files = Arc::default();
        self.extensions = Arc::default();
        self.types_tree_changed(Arc::default());
        self.hints = Arc::default();
        self.reconciliation_stale = false;
        self.scroll_to = None;
        self.basket_tree_changed();
        // Without a tree there is nothing to look for.
        self.cleanup_tree_changed();
        self.search_tree_changed();
        self.changes_tree_changed();
        self.details_tree_changed();
    }

    fn cancel_scan(&mut self) -> Vec<Effect> {
        match &mut self.scan {
            ScanPhase::Running { cancelling, .. } => {
                if let Some(cancel) = &self.cancel {
                    cancel.cancel();
                    *cancelling = true;
                }
            }
            ScanPhase::Checking => {
                self.generation += 1;
                if matches!(self.dialog, Some(Dialog::AdminNotice { .. })) {
                    self.dialog = None;
                }
                self.scan = self.resting_phase();
            }
            _ => {}
        }
        Vec::new()
    }

    fn refresh_all(&mut self) -> Vec<Effect> {
        if self.is_busy() {
            return self.wait_for_scan();
        }
        match self.target.clone() {
            // The user has decided about administrator rights already.
            Some(target) => self.begin_scan(target),
            None => Vec::new(),
        }
    }

    fn refresh_selected(&mut self) -> Vec<Effect> {
        if self.is_busy() {
            return self.wait_for_scan();
        }
        let Some(tree) = self.tree.clone() else {
            return Vec::new();
        };
        let selected = self.selected.unwrap_or(tree.root());
        let Some(at) = self.folder_of(selected) else {
            return Vec::new();
        };
        if at == tree.root() {
            return self.refresh_all();
        }
        self.stop_scan();
        self.notice = None;
        let cancel = self.run_scan(ScanKind::Subtree(at));
        vec![Effect::ScanSubtree {
            generation: self.generation,
            tree,
            at,
            cancel,
        }]
    }

    fn partial_tree(&mut self, generation: u64, tree: Arc<Tree>) -> Vec<Effect> {
        let wanted = matches!(
            self.scan,
            ScanPhase::Running {
                kind: ScanKind::Fresh,
                cancelling: false,
                ..
            }
        );
        if generation != self.generation || !wanted || self.adopting.is_some() {
            return Vec::new();
        }
        self.adopt(tree, Purpose::Partial)
    }

    fn scan_finished(&mut self, generation: u64, output: ScanOutput) -> Vec<Effect> {
        let ScanPhase::Running { kind, .. } = self.scan else {
            return Vec::new();
        };
        if generation != self.generation {
            return Vec::new();
        }
        self.cancel = None;
        if output.cancelled && kind == ScanKind::Refresh {
            return self.keep_old_results();
        }
        let purpose = Purpose::Scan {
            parts: output.parts,
            cancelled: output.cancelled,
        };
        self.adopt(output.tree, purpose)
    }

    fn keep_old_results(&mut self) -> Vec<Effect> {
        self.scan = self.resting_phase();
        self.notice = Some(Notice::info(Text::RefreshCancelled, Vec::new()));
        Vec::new()
    }

    fn subtree_finished(&mut self, generation: u64, mut output: SubtreeOutput) -> Vec<Effect> {
        if generation != self.generation || !matches!(self.scan, ScanPhase::Running { .. }) {
            return Vec::new();
        }
        self.cancel = None;
        match output.tree.take() {
            Some(tree) => self.adopt(tree, Purpose::Subtree(output)),
            None => self.keep_old_results(),
        }
    }

    fn scan_failed(&mut self, generation: u64, failure: Failure) -> Vec<Effect> {
        let ScanPhase::Running { kind, .. } = self.scan else {
            return Vec::new();
        };
        if generation != self.generation {
            return Vec::new();
        }
        self.cancel = None;
        self.adopting = None;
        if kind == ScanKind::Fresh {
            // Partial results of a failed scan would look like a result.
            self.clear_results();
            self.scan = ScanPhase::Failed(failure);
            Vec::new()
        } else {
            self.scan = self.resting_phase();
            self.fail(failure)
        }
    }

    // Exchanging the tree.

    /// Asks for the view of a new tree. The old tree stays until that is ready, so that
    /// ids, rows and lists always fit together.
    fn adopt(&mut self, tree: Arc<Tree>, purpose: Purpose) -> Vec<Effect> {
        self.last_ticket += 1;
        let adopting = Adopting {
            ticket: self.last_ticket,
            tree,
            purpose,
            view_revision: self.view_revision,
            filter: self.filter.clone(),
            tries: 1,
        };
        let effect = self.adopt_effect(&adopting, None);
        self.adopting = Some(adopting);
        vec![effect]
    }

    fn adopt_effect(&self, adopting: &Adopting, derived: Option<Derived>) -> Effect {
        Effect::Adopt {
            ticket: adopting.ticket,
            old: self.tree.clone(),
            new: Arc::clone(&adopting.tree),
            view: Box::new(ViewSnapshot {
                expanded: self.rows.expanded.clone(),
                selected: self.selected,
                zoom: self.zoom,
                open_blocks: Arc::clone(&self.open_blocks),
                sort: self.settings.sort,
            }),
            filter: adopting.filter.clone(),
            derived,
        }
    }

    fn adopted(&mut self, ticket: u64, view: CarriedView, derived: Derived) -> Vec<Effect> {
        let Some(mut adopting) = self.adopting.take_if(|adopting| adopting.ticket == ticket) else {
            return Vec::new();
        };
        if adopting.view_revision != self.view_revision {
            if matches!(adopting.purpose, Purpose::Partial) {
                // The next one will do.
                return Vec::new();
            }
            if adopting.tries < MAX_ADOPT_TRIES {
                self.last_ticket += 1;
                adopting.ticket = self.last_ticket;
                adopting.tries += 1;
                adopting.view_revision = self.view_revision;
                let effect = self.adopt_effect(&adopting, Some(derived));
                self.adopting = Some(adopting);
                return vec![effect];
            }
        }

        self.tree = Some(Arc::clone(&adopting.tree));
        self.tree_revision += 1;
        self.rows.replace_with(view.rows);
        self.selected = view.selected;
        self.zoom = view.zoom;
        self.open_blocks = view.open_blocks;
        self.hovered = None;
        self.large_files = derived.large_files;
        self.extensions = derived.extensions;
        self.types_tree_changed(derived.kinds);
        self.basket_tree_changed();
        // A plan made from the old tree would name the wrong entries.
        if matches!(
            self.dialog,
            Some(Dialog::ConfirmRecycle(_) | Dialog::ConfirmPermanent(_))
        ) {
            self.dialog = None;
        }

        // Before anything below returns: partial trees are searched too.
        let mut effects = self.search_tree_changed();
        effects.extend(self.details_tree_changed());
        if adopting.filter != self.filter {
            effects.push(self.find_large_files(Arc::clone(&adopting.tree)));
        }
        // The rows were built in the order that was chosen when the request was made.
        if let Some(request) = self.rows.set_sort(&adopting.tree, self.settings.sort) {
            effects.push(self.build_rows(&adopting.tree, request));
        }
        match adopting.purpose {
            Purpose::Partial => return effects,
            Purpose::Scan { parts, cancelled } => {
                self.parts = parts;
                self.reconciliation_stale = false;
                self.complete = !cancelled;
                self.scan = self.resting_phase();
                self.report_failed_parts();
            }
            Purpose::Subtree(output) => {
                self.update_parts(output);
                self.reconciliation_stale = true;
                self.scan = self.resting_phase();
            }
            Purpose::Deletion => self.reconciliation_stale = true,
        }
        self.hints = Arc::default();
        effects.push(Effect::FindHints {
            tree_revision: self.tree_revision,
            tree: adopting.tree,
        });
        effects.extend(self.cleanup_tree_changed());
        effects.extend(self.changes_tree_changed());
        effects
    }

    fn report_failed_parts(&mut self) {
        let failed = self
            .parts
            .iter()
            .find_map(|part| part.failure.as_ref().map(|failure| (part, failure)));
        if let Some((part, failure)) = failed {
            self.notice = Some(Notice {
                text: Text::PartFailed,
                values: vec![part.root.display().to_string()],
                detail: failure.clone(),
                is_error: true,
            });
        }
    }

    /// Replaces the facts about a folder that was scanned again.
    fn update_parts(&mut self, output: SubtreeOutput) {
        let part = self
            .parts
            .iter_mut()
            .find(|part| output.path.starts_with(&part.root));
        if let Some(part) = part {
            part.skipped
                .retain(|skipped| !skipped.path.starts_with(&output.path));
            part.skipped.extend(output.skipped);
            if part.accuracy != output.accuracy {
                part.accuracy = Accuracy::Mixed;
            }
        }
    }

    // Selection, rows and zoom.

    fn select(&mut self, id: NodeId, origin: Origin) -> Vec<Effect> {
        let Some(tree) = self.tree.clone().filter(|_| self.exists(id)) else {
            return Vec::new();
        };
        if self.selected != Some(id) {
            self.view_revision += 1;
        }
        self.selected = Some(id);
        // The treemap can show the selection only inside the folder it is zoomed to.
        while self.zoom != id && !is_ancestor(&tree, self.zoom, id) {
            let Some(parent) = tree.parent(self.zoom) else {
                break;
            };
            self.set_zoom(parent);
        }
        if origin == Origin::Tree && self.rows.set_cursor(Some(id)).is_some() {
            return Vec::new();
        }
        match self.rows.reveal(&tree, id) {
            Reveal::Visible(index) => {
                self.scroll(index);
                Vec::new()
            }
            Reveal::Requested(request) => vec![self.build_rows(&tree, request)],
            Reveal::Waiting => Vec::new(),
        }
    }

    fn scroll(&mut self, index: usize) {
        let serial = self.scroll_to.map_or(0, |scroll| scroll.serial);
        self.scroll_to = Some(ScrollTo {
            index,
            serial: serial + 1,
        });
    }

    fn build_rows(&self, tree: &Arc<Tree>, request: BlockRequest) -> Effect {
        Effect::BuildRows {
            tree_revision: self.tree_revision,
            tree: Arc::clone(tree),
            request,
        }
    }

    fn rows_built(&mut self, tree_revision: u64, block: Block) -> Vec<Effect> {
        let Some(tree) = self.tree.clone() else {
            return Vec::new();
        };
        if tree_revision != self.tree_revision {
            return Vec::new();
        }
        let had_cursor = self.rows.cursor().is_some();
        if self.rows.install(&tree, block)
            && !had_cursor
            && let Some(index) = self.rows.set_cursor(self.selected)
        {
            // The selection was made elsewhere and waited for its row.
            self.scroll(index);
        }
        Vec::new()
    }

    fn toggle(&mut self, id: NodeId) -> Vec<Effect> {
        let Some(tree) = self.tree.clone() else {
            return Vec::new();
        };
        let open = self
            .rows
            .position(id)
            .and_then(|index| self.rows.rows.get(index))
            .map(|row| row.expanded);
        let request = match open {
            Some(true) => self.rows.collapse(&tree, id),
            Some(false) => self.rows.expand(&tree, id),
            None => return Vec::new(),
        };
        self.view_revision += 1;
        // Closing a folder moves a selection inside it to the folder.
        if open == Some(true)
            && self
                .selected
                .is_some_and(|selected| is_ancestor(&tree, id, selected))
        {
            self.selected = Some(id);
            self.rows.set_cursor(Some(id));
        }
        request
            .map(|request| self.build_rows(&tree, request))
            .into_iter()
            .collect()
    }

    fn key(&mut self, key: Key, page: usize) -> Vec<Effect> {
        match self.rows.move_selection(key, page) {
            Move::Stay => Vec::new(),
            Move::To(index) => {
                let Some(id) = self.rows.set_cursor_index(index) else {
                    return Vec::new();
                };
                self.scroll(index);
                self.select(id, Origin::Tree)
            }
            Move::Expand(id) | Move::Collapse(id) => self.toggle(id),
        }
    }

    fn sort_by(&mut self, key: SortKey) -> Vec<Effect> {
        self.settings.sort = self.settings.sort.clicked(key);
        self.view_revision += 1;
        let mut effects = self.save_settings();
        if let Some(tree) = self.tree.clone()
            && let Some(request) = self.rows.set_sort(&tree, self.settings.sort)
        {
            effects.push(self.build_rows(&tree, request));
        }
        effects
    }

    fn set_zoom(&mut self, folder: NodeId) {
        if self.zoom != folder {
            self.zoom = folder;
            self.view_revision += 1;
            self.show_split_blocks();
        }
    }

    /// Splits the merged folders between the zoomed folder and every split one below it, so
    /// that no split folder is hidden.
    fn show_split_blocks(&mut self) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let mut open = BTreeSet::clone(&self.open_blocks);
        for &block in self.open_blocks.iter() {
            if !is_ancestor(&tree, self.zoom, block) {
                continue;
            }
            let mut above = tree.parent(block);
            // Above a folder that was split before, its own turn does the rest.
            while let Some(folder) = above.filter(|&folder| folder != self.zoom) {
                if !open.insert(folder) {
                    break;
                }
                above = tree.parent(folder);
            }
        }
        self.set_open_blocks(open);
    }

    fn zoom_out(&mut self) {
        if let Some(parent) = self.tree.as_ref().and_then(|tree| tree.parent(self.zoom)) {
            self.set_zoom(parent);
        }
    }

    fn split_block(&mut self, id: NodeId) {
        let Some(tree) = self.tree.clone().filter(|_| self.exists(id)) else {
            return;
        };
        // The zoomed folder is split anyway.
        if tree.kind(id) != NodeKind::Dir || id == self.zoom {
            return;
        }
        let mut open = BTreeSet::clone(&self.open_blocks);
        open.insert(id);
        self.set_open_blocks(open);
        self.show_split_blocks();
    }

    fn merge_block(&mut self, id: NodeId) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let mut open = BTreeSet::clone(&self.open_blocks);
        open.retain(|&block| block != id && !is_ancestor(&tree, id, block));
        self.set_open_blocks(open);
    }

    fn set_open_blocks(&mut self, open: BTreeSet<NodeId>) {
        if *self.open_blocks != open {
            self.open_blocks = Arc::new(open);
            self.view_revision += 1;
        }
    }

    fn go_up(&mut self) -> Vec<Effect> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        if self.zoom != tree.root() {
            self.zoom_out();
            return Vec::new();
        }
        match self.selected.and_then(|id| tree.parent(id)) {
            Some(parent) => self.select(parent, Origin::Elsewhere),
            None => Vec::new(),
        }
    }

    // Lists.

    fn apply_filter(&mut self) -> Vec<Effect> {
        let (filter, errors) = self.filter_input.parse();
        self.filter_errors = errors;
        if filter == self.filter {
            return Vec::new();
        }
        self.filter = filter;
        match self.tree.clone() {
            Some(tree) => vec![self.find_large_files(tree)],
            None => Vec::new(),
        }
    }

    fn find_large_files(&mut self, tree: Arc<Tree>) -> Effect {
        Effect::FindLargeFiles {
            latest: self.filter_requests.next(),
            tree_revision: self.tree_revision,
            tree,
            filter: self.filter.clone(),
        }
    }

    // Deleting and exporting.

    fn request_delete(&mut self, how: How) -> Vec<Effect> {
        self.request_delete_of(self.selected.into_iter().collect(), how)
    }

    /// Asks before deleting these entries of the current tree.
    pub(crate) fn request_delete_of(&mut self, nodes: Vec<NodeId>, how: How) -> Vec<Effect> {
        let Some(tree) = self.tree.clone().filter(|_| !nodes.is_empty()) else {
            return Vec::new();
        };
        if self.dialog.is_some() {
            return Vec::new();
        }
        if self.is_busy() {
            return self.wait_for_scan();
        }
        let is_top = |&node: &NodeId| {
            node == tree.root() || (tree.is_joined() && tree.parent(node) == Some(tree.root()))
        };
        if nodes.iter().any(is_top) {
            return self.fail(Failure::new(Text::CannotDeleteRoot, ""));
        }
        vec![Effect::PlanDelete {
            latest: self.plan_requests.next(),
            tree_revision: self.tree_revision,
            tree,
            nodes,
            how,
        }]
    }

    /// Deletes only what the open dialog shows, and only in the way that dialog asks about.
    fn confirm_delete(&mut self, how: How) -> Vec<Effect> {
        let shown = match &self.dialog {
            Some(Dialog::ConfirmRecycle(request)) if how == How::Recycle => request,
            Some(Dialog::ConfirmPermanent(request)) if how == How::Permanent => request,
            _ => return Vec::new(),
        };
        if shown.plan.accepted.is_empty() || shown.plan.how() != how || self.is_busy() {
            return Vec::new();
        }
        let Some(tree) = self.tree.clone() else {
            return Vec::new();
        };
        let request = match self.dialog.take() {
            Some(Dialog::ConfirmRecycle(request) | Dialog::ConfirmPermanent(request)) => request,
            _ => return Vec::new(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.notice = None;
        self.deleting = Some(Deleting {
            how,
            done: 0,
            total: request.plan.item_count(),
            cancelling: false,
            cancel: Arc::clone(&cancel),
        });
        vec![Effect::Delete {
            plan: request.plan.confirm(),
            tree,
            nodes: request.nodes,
            cancel,
        }]
    }

    fn delete_finished(&mut self, outcomes: Vec<Outcome>, tree: Option<Arc<Tree>>) -> Vec<Effect> {
        let Some(deleting) = self.deleting.take() else {
            return Vec::new();
        };
        let as_asked = |outcome: &Outcome| {
            matches!(
                (deleting.how, outcome),
                (How::Recycle, Outcome::Recycled { .. })
                    | (How::Permanent, Outcome::Deleted { .. })
            )
        };
        let done = outcomes.iter().filter(|outcome| as_asked(outcome)).count();
        if done == outcomes.len() {
            let text = match deleting.how {
                How::Recycle => Text::RecycleDone,
                How::Permanent => Text::PermanentDone,
            };
            self.notice = Some(Notice::info(text, vec![done.to_string()]));
        } else {
            // This matters more than whatever dialog may be open.
            self.dialog = Some(Dialog::DeleteResults(outcomes));
        }
        match tree {
            Some(tree) => self.adopt(tree, Purpose::Deletion),
            None => Vec::new(),
        }
    }

    fn confirm_export(&mut self, typed: &str) -> Vec<Effect> {
        let format = match &self.dialog {
            Some(Dialog::Export { format, .. }) => *format,
            _ => return Vec::new(),
        };
        let Some(tree) = self.tree.clone() else {
            return Vec::new();
        };
        if self.is_busy() {
            return self.wait_for_scan();
        }
        let path = match ScanTarget::parse(typed) {
            Some(ScanTarget::Folder(path)) => path,
            _ => {
                self.dialog = Some(Dialog::Export {
                    format,
                    path: typed.to_string(),
                    error: Some(Failure::new(Text::ExportNeedsPath, "")),
                });
                return Vec::new();
            }
        };
        self.dialog = None;
        self.notice = None;
        self.exporting = true;
        vec![Effect::Export {
            tree,
            format,
            path,
            estimated: self.accuracy() != Some(Accuracy::Exact),
        }]
    }

    fn worker_panicked(&mut self, work: Work, detail: String) -> Vec<Effect> {
        let text = match work {
            Work::Drives => Text::DrivesFailed,
            Work::Access(generation) => {
                // Not knowing is no reason not to scan, but the user has to start again.
                if generation == self.generation && self.scan == ScanPhase::Checking {
                    self.scan = self.resting_phase();
                }
                Text::InternalError
            }
            Work::Scan(generation) => {
                let failure = Failure::new(Text::ScanFailed, detail);
                return self.scan_failed(generation, failure);
            }
            Work::Adopt(ticket) => {
                let Some(adopting) = self.adopting.take_if(|adopting| adopting.ticket == ticket)
                else {
                    return Vec::new();
                };
                if matches!(adopting.purpose, Purpose::Partial) {
                    return Vec::new();
                }
                if matches!(self.scan, ScanPhase::Running { .. }) {
                    let failure = Failure::new(Text::ScanFailed, detail);
                    return self.scan_failed(self.generation, failure);
                }
                Text::InternalError
            }
            Work::Rows => {
                self.rows.abandon_loading();
                Text::InternalError
            }
            Work::Lists => {
                self.cleanup.finding_old = false;
                self.cleanup.finding_projects = false;
                self.cleanup.empty_failed |= std::mem::take(&mut self.cleanup.finding_empty);
                if std::mem::take(&mut self.search.searching) {
                    // It belongs to the text before.
                    self.search.found = None;
                }
                self.details_failed();
                Text::InternalError
            }
            Work::Plan | Work::Shell => Text::InternalError,
            Work::Snapshots => {
                self.changes.saving = false;
                self.changes.comparing = false;
                Text::InternalError
            }
            Work::Delete => {
                self.deleting = None;
                self.reconciliation_stale = true;
                Text::DeleteUncertain
            }
            Work::Export => {
                self.exporting = false;
                Text::ExportFailed
            }
            Work::Settings => Text::SettingsNotSaved,
        };
        self.fail(Failure::new(text, detail))
    }

    /// The drives of the current target.
    pub(crate) fn target_drives(&self) -> &[DriveLetter] {
        match &self.target {
            Some(ScanTarget::Drives(drives)) => drives,
            _ => &[],
        }
    }
}

/// Whether an outcome means that the item is no longer where the scan found it.
pub(crate) fn is_gone(outcome: &Outcome) -> bool {
    outcome.is_gone()
        || matches!(
            outcome,
            Outcome::Refused {
                reason: Refusal::Missing,
                ..
            }
        )
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
