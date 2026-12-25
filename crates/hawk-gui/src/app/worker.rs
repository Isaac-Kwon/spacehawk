//! Carrying out [`Effect`]s off the UI thread.
//!
//! Each effect runs on a thread of its own and reports with [`Action`]s. Scans take turns.
//! A panic becomes [`Action::WorkerPanicked`], so that the interface never waits for an
//! answer that will not come. The system is reached through [`Backend`], which the tests
//! replace.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hawk_actions::{ConfirmedPlan, How, Outcome, Target};
use hawk_model::category::category_stats;
use hawk_model::export::{ExportOptions, write_csv, write_json};
use hawk_model::hints::find_hints;
use hawk_model::names::wide;
use hawk_model::{Filter, NodeId, Tree};
use hawk_platform::drives::DriveInfo;
use hawk_platform::fs::wide_to_os;
use hawk_platform::volume::Volume;
use hawk_platform::{DriveLetter, winrt};
use hawk_scan::reconcile::{Reconciliation, VolumeUsage, reconcile};
use hawk_scan::{CancelToken, Progress, ScanOptions, Skipped, scan_best};

use super::i18n::{self, Text};
use super::input::ScanTarget;
use super::rows::carry_over;
use super::settings::{self, Settings};
use super::state::{
    Accuracy, Action, Derived, Effect, ExportFormat, Failure, LARGE_FILE_LIMIT, Latest,
    PartSummary, Receipt, ScanOutput, ScanProgress, SubtreeOutput, VolumeAccess, Work, is_gone,
};
use super::{changes, cleanup, details, search};

/// Time between two reports of the counters.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Shortest time between two partial trees.
const PARTIAL_INTERVAL: Duration = Duration::from_millis(1000);
/// Larger trees are not sent as partial results: a copy next to the one being built and
/// the one on screen would take too much memory. The counters go on.
const MAX_PARTIAL_BYTES: usize = 64 << 20;
/// How long to wait whether more is typed or dragged before acting on it.
const SETTLE_TIME: Duration = Duration::from_millis(150);
/// FILETIME ticks from 1601 to 1970.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// Scans take turns: a new one starts when the cancelled one has stopped.
static SCANNING: Mutex<()> = Mutex::new(());
/// Settings are written one after the other.
static SAVING: Mutex<()> = Mutex::new(());

/// What a scan of one drive or folder found.
pub(crate) struct ScannedRoot {
    /// The tree.
    pub(crate) tree: Tree,
    /// The facts about it.
    pub(crate) summary: PartSummary,
    /// The scan was cancelled.
    pub(crate) cancelled: bool,
}

/// The parts of the system that workers use. The functions may block.
pub(crate) trait Backend: Send + Sync + 'static {
    /// The drives of this computer.
    fn drives(&self) -> Vec<DriveInfo>;
    /// Whether a drive can be read directly.
    fn volume_access(&self, drive: DriveLetter) -> VolumeAccess;
    /// Scans a drive or folder. A cancelled scan gives what it has. The error is the
    /// reason in the words of the system.
    fn scan(
        &self,
        root: &Path,
        cancel: &CancelToken,
        progress: &Progress,
    ) -> Result<ScannedRoot, String>;
    /// Whether nothing exists at a path. False if that is not certain.
    fn is_missing(&self, path: &Path) -> bool;
    /// Deletes confirmed items.
    fn delete(
        &self,
        plan: ConfirmedPlan,
        cancel: &AtomicBool,
        on_item: &mut dyn FnMut(&Outcome),
    ) -> Vec<Outcome>;
    /// Puts text on the clipboard. Called on the UI thread.
    fn copy_text(&self, text: &[u16]) -> Result<(), String>;
    /// Shows an item in File Explorer.
    fn show_in_explorer(&self, path: &Path) -> Result<(), String>;
    /// Opens a terminal in a folder.
    fn open_terminal(&self, folder: &Path) -> Result<(), String>;
    /// Writes the settings file.
    fn save_settings(&self, settings: &Settings) -> io::Result<()>;
    /// The folder to suggest for exports.
    fn export_folder(&self) -> Option<PathBuf>;
}

/// The real system.
pub(crate) struct SystemBackend;

impl Backend for SystemBackend {
    fn drives(&self) -> Vec<DriveInfo> {
        hawk_platform::drives::list()
    }

    fn volume_access(&self, drive: DriveLetter) -> VolumeAccess {
        match Volume::open(drive) {
            Ok(_) => VolumeAccess::Granted,
            // Rights help only where there is an MFT to read.
            Err(error) if error.is_access_denied() => {
                match winrt::volume_file_system(&drive.root()) {
                    Ok(name) if !name.eq_ignore_ascii_case("NTFS") => VolumeAccess::Irrelevant,
                    _ => VolumeAccess::Denied,
                }
            }
            Err(_) => VolumeAccess::Irrelevant,
        }
    }

    fn scan(
        &self,
        root: &Path,
        cancel: &CancelToken,
        progress: &Progress,
    ) -> Result<ScannedRoot, String> {
        // Asking about the volume can take many seconds, so it runs beside the scan. The
        // thread is left behind if the scan is cancelled.
        let usage = is_drive_root(root).then(|| {
            let root = root.to_path_buf();
            thread::spawn(move || VolumeUsage::query(&root).map_err(|error| error.to_string()))
        });
        let result = scan_best(root, &ScanOptions::default(), cancel, progress)
            .map_err(|error| error.to_string())?;
        let cancelled = result.stats.cancelled;
        let reconciliation = usage.filter(|_| !cancelled).map(|usage| {
            let usage = usage.join().map_err(|payload| panic_text(&*payload))??;
            reconcile(&result, &usage)
                .map(Arc::<Reconciliation>::new)
                .ok_or_else(|| "the scan does not cover the drive".to_string())
        });
        Ok(ScannedRoot {
            summary: PartSummary {
                root: root.to_path_buf(),
                accuracy: if result.estimated {
                    Accuracy::Estimated
                } else {
                    Accuracy::Exact
                },
                fallback: result.fallback,
                skipped: result.skipped,
                entry_errors: result.stats.entry_errors,
                elapsed: result.stats.elapsed,
                reconciliation,
                failure: None,
            },
            tree: result.tree,
            cancelled,
        })
    }

    fn is_missing(&self, path: &Path) -> bool {
        hawk_platform::fs::stat(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    }

    fn delete(
        &self,
        plan: ConfirmedPlan,
        cancel: &AtomicBool,
        on_item: &mut dyn FnMut(&Outcome),
    ) -> Vec<Outcome> {
        hawk_actions::execute(plan, cancel, on_item)
    }

    fn copy_text(&self, text: &[u16]) -> Result<(), String> {
        hawk_platform::clipboard::set_text(text).map_err(|error| error.to_string())
    }

    fn show_in_explorer(&self, path: &Path) -> Result<(), String> {
        hawk_actions::reveal_in_explorer(path).map_err(|error| error.to_string())
    }

    fn open_terminal(&self, folder: &Path) -> Result<(), String> {
        hawk_actions::open_terminal(folder).map_err(|error| error.to_string())
    }

    fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        let path = settings::default_path()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
        settings.save(&path)
    }

    fn export_folder(&self) -> Option<PathBuf> {
        let profile = PathBuf::from(std::env::var_os("USERPROFILE")?);
        let documents = profile.join("Documents");
        let folder = if documents.is_dir() {
            documents
        } else {
            profile
        };
        folder.is_absolute().then_some(folder)
    }
}

/// Starts an effect and returns at once. `emit` is called from other threads, except for
/// [`Effect::CopyText`], which is finished on return; call this on the UI thread.
pub(crate) fn run(effect: Effect, emit: impl Fn(Action) + Send + 'static) {
    run_with(Arc::new(SystemBackend), effect, emit);
}

/// Where a worker sends its actions; shared by the threads of one effect.
#[derive(Clone)]
struct Emitter(Arc<Mutex<Emit>>);

type Emit = Box<dyn Fn(Action) + Send>;

impl Emitter {
    fn send(&self, action: Action) {
        // A panic in an earlier call leaves nothing behind in here.
        let emit = lock(&self.0);
        emit(action);
    }
}

/// [`run`] with any backend. Returns the thread, if one was needed and could be started.
pub(crate) fn run_with<B: Backend>(
    backend: Arc<B>,
    effect: Effect,
    emit: impl Fn(Action) + Send + 'static,
) -> Option<thread::JoinHandle<()>> {
    let emitter = Emitter(Arc::new(Mutex::new(Box::new(emit))));
    let work = work_of(&effect);
    if let Effect::CopyText(text) = effect {
        guarded(work, &emitter, || copy_text(&*backend, &text, &emitter));
        return None;
    }
    let on_thread = emitter.clone();
    let started = thread::Builder::new()
        .name(format!("spacehawk {work:?}"))
        .spawn(move || {
            guarded(work, &on_thread, || {
                perform(&*backend, effect, &on_thread);
            });
        });
    match started {
        Ok(handle) => Some(handle),
        Err(error) => {
            emitter.send(Action::WorkerPanicked(work, error.to_string()));
            None
        }
    }
}

fn guarded(work: Work, emitter: &Emitter, body: impl FnOnce()) {
    // What the body leaves half done is dropped with it.
    if let Err(payload) = catch_unwind(AssertUnwindSafe(body)) {
        emitter.send(Action::WorkerPanicked(work, panic_text(&*payload)));
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_string())
}

fn work_of(effect: &Effect) -> Work {
    match effect {
        Effect::ListDrives => Work::Drives,
        Effect::CheckAccess { generation, .. } => Work::Access(*generation),
        Effect::Scan { generation, .. } | Effect::ScanSubtree { generation, .. } => {
            Work::Scan(*generation)
        }
        Effect::Adopt { ticket, .. } => Work::Adopt(*ticket),
        Effect::BuildRows { .. } => Work::Rows,
        Effect::FindLargeFiles { .. }
        | Effect::FindHints { .. }
        | Effect::Cleanup(_)
        | Effect::Search(_)
        | Effect::Details(_) => Work::Lists,
        Effect::Changes(_) => Work::Snapshots,
        Effect::PlanDelete { .. } => Work::Plan,
        Effect::Delete { .. } => Work::Delete,
        Effect::SuggestExport(_) | Effect::Export { .. } => Work::Export,
        Effect::CopyText(_) | Effect::ShowInExplorer(_) | Effect::OpenTerminal(_) => Work::Shell,
        Effect::SaveSettings { .. } => Work::Settings,
    }
}

fn perform<B: Backend>(backend: &B, effect: Effect, emitter: &Emitter) {
    let shell = |result: Result<(), String>, text| {
        if let Err(detail) = result {
            emitter.send(Action::Failed(Failure::new(text, detail)));
        }
    };
    match effect {
        Effect::ListDrives => emitter.send(Action::DrivesListed(backend.drives())),
        Effect::CheckAccess { generation, target } => {
            let access = check_access(backend, &target);
            emitter.send(Action::AccessChecked {
                generation,
                target,
                access,
            });
        }
        Effect::Scan {
            generation,
            target,
            partial,
            cancel,
        } => {
            let _turn = lock(&SCANNING);
            let scan = TargetScan {
                generation,
                partial,
                cancel,
                emitter,
            };
            emitter.send(match scan.run(backend, &target) {
                Ok(output) => Action::ScanFinished { generation, output },
                Err(detail) => Action::ScanFailed {
                    generation,
                    failure: Failure::new(Text::ScanFailed, detail),
                },
            });
        }
        Effect::ScanSubtree {
            generation,
            tree,
            at,
            cancel,
        } => {
            let _turn = lock(&SCANNING);
            emitter.send(
                match scan_subtree(backend, generation, &tree, at, &cancel, emitter) {
                    Ok(output) => Action::SubtreeFinished { generation, output },
                    Err(detail) => Action::ScanFailed {
                        generation,
                        failure: Failure::new(Text::ScanFailed, detail),
                    },
                },
            );
        }
        Effect::Adopt {
            ticket,
            old,
            new,
            view,
            filter,
            derived,
        } => {
            // The view and the lists are independent, and the user waits for both.
            let (view, derived) = thread::scope(|scope| {
                let lists = scope.spawn(|| derived.unwrap_or_else(|| derive_lists(&new, &filter)));
                let view = carry_over(old.as_deref(), &new, &view);
                let derived = match lists.join() {
                    Ok(derived) => derived,
                    Err(payload) => resume_unwind(payload),
                };
                (view, derived)
            });
            emitter.send(Action::Adopted {
                ticket,
                view: Box::new(view),
                derived,
            });
        }
        Effect::BuildRows {
            tree_revision,
            tree,
            request,
        } => emitter.send(Action::RowsBuilt {
            tree_revision,
            block: request.build(&tree),
        }),
        Effect::FindLargeFiles {
            latest,
            tree_revision,
            tree,
            filter,
        } => {
            if settled(&latest) {
                let files = Arc::new(tree.largest_files(LARGE_FILE_LIMIT, &filter));
                emitter.send(Action::LargeFilesFound {
                    latest,
                    tree_revision,
                    files,
                });
            }
        }
        Effect::FindHints {
            tree_revision,
            tree,
        } => emitter.send(Action::HintsFound {
            tree_revision,
            hints: Arc::new(find_hints(&tree)),
        }),
        Effect::Cleanup(effect) => cleanup::perform(effect, &|action| emitter.send(action)),
        Effect::Search(effect) => search::perform(effect, &|action| emitter.send(action)),
        Effect::Details(effect) => details::perform(effect, &|action| emitter.send(action)),
        Effect::Changes(effect) => changes::perform(effect, &|action| emitter.send(action)),
        Effect::PlanDelete {
            latest,
            tree_revision,
            tree,
            nodes,
            how,
        } => emitter.send(plan_delete(latest, tree_revision, &tree, nodes, how)),
        Effect::Delete {
            plan,
            tree,
            nodes,
            cancel,
        } => {
            let mut done = 0;
            let outcomes = backend.delete(plan, &cancel, &mut |_| {
                done += 1;
                emitter.send(Action::DeleteProgress { done });
            });
            let tree = without_deleted(&tree, &nodes, &outcomes);
            emitter.send(Action::DeleteFinished { outcomes, tree });
        }
        Effect::SuggestExport(format) => {
            let path = suggest_export(backend.export_folder(), format, SystemTime::now());
            emitter.send(Action::ExportSuggested(format, path));
        }
        Effect::Export {
            tree,
            format,
            path,
            estimated,
        } => {
            let result = export(&tree, format, &path, estimated).map(|()| path);
            emitter.send(Action::ExportFinished(result));
        }
        Effect::CopyText(text) => copy_text(backend, &text, emitter),
        Effect::ShowInExplorer(path) => {
            shell(backend.show_in_explorer(&path), Text::ExplorerFailed);
        }
        Effect::OpenTerminal(folder) => {
            shell(backend.open_terminal(&folder), Text::TerminalFailed);
        }
        Effect::SaveSettings { latest, settings } => {
            if settled(&latest) {
                let _turn = lock(&SAVING);
                // A newer request may have been written while this one waited.
                if latest.is_current() {
                    let result = backend.save_settings(&settings);
                    shell(
                        result.map_err(|error| error.to_string()),
                        Text::SettingsNotSaved,
                    );
                }
            }
        }
    }
}

/// Waits a moment and tells whether the request is still the newest.
pub(crate) fn settled(latest: &Latest) -> bool {
    if latest.is_current() {
        thread::sleep(SETTLE_TIME);
    }
    latest.is_current()
}

fn copy_text<B: Backend>(backend: &B, text: &[u16], emitter: &Emitter) {
    emitter.send(match backend.copy_text(text) {
        Ok(()) => Action::PathCopied,
        Err(detail) => Action::Failed(Failure::new(Text::CopyFailed, detail)),
    });
}

/// Denied if any drive is, since then a part of the scan would be an estimate.
fn check_access<B: Backend>(backend: &B, target: &ScanTarget) -> VolumeAccess {
    let ScanTarget::Drives(drives) = target else {
        return VolumeAccess::Irrelevant;
    };
    let mut result = VolumeAccess::Irrelevant;
    for &drive in drives {
        match backend.volume_access(drive) {
            VolumeAccess::Denied => return VolumeAccess::Denied,
            VolumeAccess::Granted => result = VolumeAccess::Granted,
            VolumeAccess::Irrelevant => {}
        }
    }
    result
}

fn is_drive_root(path: &Path) -> bool {
    path.to_str().and_then(DriveLetter::parse).is_some()
}

fn derive_lists(tree: &Tree, filter: &Filter) -> Derived {
    let extensions = tree.extension_stats();
    Derived {
        large_files: Arc::new(tree.largest_files(LARGE_FILE_LIMIT, filter)),
        kinds: Arc::new(category_stats(&extensions)),
        extensions: Arc::new(extensions),
    }
}

fn read_counters(progress: &Progress, base: &ScanProgress, part: (usize, usize)) -> ScanProgress {
    ScanProgress {
        files: base.files.saturating_add(progress.files()),
        dirs: base.dirs.saturating_add(progress.dirs()),
        allocated: base.allocated.saturating_add(progress.bytes_allocated()),
        skipped: base.skipped.saturating_add(progress.skipped()),
        done: progress.done(),
        total: progress.total_hint(),
        part,
    }
}

/// Runs `body` while reporting the counters from another thread.
fn with_reports<T>(
    generation: u64,
    counters: impl Fn() -> ScanProgress + Send,
    emitter: &Emitter,
    body: impl FnOnce() -> T,
) -> T {
    thread::scope(|scope| {
        // Dropped when the body ends, also by a panic, which stops the reports.
        let (_running, stop) = mpsc::channel::<()>();
        scope.spawn(move || {
            while stop.recv_timeout(PROGRESS_INTERVAL) == Err(RecvTimeoutError::Timeout) {
                emitter.send(Action::Progress {
                    generation,
                    progress: counters(),
                });
            }
        });
        body()
    })
}

/// A scan of all drives of a target, one after the other.
struct TargetScan<'a> {
    generation: u64,
    partial: bool,
    cancel: CancelToken,
    emitter: &'a Emitter,
}

impl TargetScan<'_> {
    fn run<B: Backend>(&self, backend: &B, target: &ScanTarget) -> Result<ScanOutput, String> {
        let roots = target.roots();
        let label = wide(&target.text());
        let joined = roots.len() > 1;
        // The trees of the drives finished so far, also for the partial results.
        let finished: Arc<Mutex<Vec<Tree>>> = Arc::default();
        let mut parts: Vec<PartSummary> = Vec::new();
        let mut base = ScanProgress::default();
        let mut cancelled = false;
        for (index, root) in roots.iter().enumerate() {
            if cancelled || self.cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            let progress = if self.partial {
                let sink = partial_sink(
                    self.generation,
                    joined.then(|| label.clone()),
                    Arc::clone(&finished),
                    self.emitter.clone(),
                );
                Progress::with_partial(PARTIAL_INTERVAL, sink)
            } else {
                Progress::default()
            };
            let part = (index, roots.len());
            let counters = || read_counters(&progress, &base, part);
            let result = with_reports(self.generation, counters, self.emitter, || {
                backend.scan(root, &self.cancel, &progress)
            });
            base = read_counters(&progress, &base, part);
            match result {
                Ok(scanned) => {
                    cancelled = scanned.cancelled;
                    parts.push(scanned.summary);
                    lock(&finished).push(scanned.tree);
                }
                // One drive that cannot be read is no reason to lose the others.
                Err(reason) => {
                    cancelled = self.cancel.is_cancelled();
                    parts.push(failed_part(root, reason));
                }
            }
        }

        let mut trees = std::mem::take(&mut *lock(&finished));
        let tree = if joined && !trees.is_empty() {
            Tree::join(&label, &trees).map_err(|error| error.to_string())?
        } else if let Some(tree) = trees.pop() {
            tree
        } else if cancelled {
            Tree::new(&label)
        } else {
            let reasons: Vec<String> = parts.into_iter().filter_map(|part| part.failure).collect();
            return Err(reasons.join("\n"));
        };
        Ok(ScanOutput {
            tree: Arc::new(tree),
            parts,
            cancelled,
        })
    }
}

/// Copies the unfinished tree for the interface, together with the finished drives if there
/// are several; `label` is then the name for the root above them.
fn partial_sink(
    generation: u64,
    label: Option<Vec<u16>>,
    finished: Arc<Mutex<Vec<Tree>>>,
    emitter: Emitter,
) -> impl Fn(&Tree) + Send + Sync + 'static {
    let out: Arc<AtomicBool> = Arc::default();
    move |tree: &Tree| {
        let mut trees = lock(&finished);
        let bytes = trees
            .iter()
            .map(Tree::memory_bytes)
            .fold(tree.memory_bytes(), usize::saturating_add);
        if bytes > MAX_PARTIAL_BYTES {
            return;
        }
        // Without a receipt, the interface has not looked at the last one yet.
        let Some(receipt) = Receipt::take(&out) else {
            return;
        };
        let copy = match &label {
            None => Some(tree.clone()),
            Some(label) => {
                trees.push(tree.clone());
                let joined = Tree::join(label, &trees).ok();
                trees.pop();
                joined
            }
        };
        drop(trees);
        if let Some(copy) = copy {
            emitter.send(Action::PartialTree {
                generation,
                tree: Arc::new(copy),
                receipt,
            });
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed_part(root: &Path, reason: String) -> PartSummary {
    PartSummary {
        root: root.to_path_buf(),
        accuracy: Accuracy::Estimated,
        fallback: None,
        skipped: Vec::<Skipped>::new(),
        entry_errors: 0,
        elapsed: Duration::ZERO,
        reconciliation: None,
        failure: Some(reason),
    }
}

fn scan_subtree<B: Backend>(
    backend: &B,
    generation: u64,
    tree: &Tree,
    at: NodeId,
    cancel: &CancelToken,
    emitter: &Emitter,
) -> Result<SubtreeOutput, String> {
    let path = PathBuf::from(wide_to_os(&tree.path_wide(at)));
    let progress = Progress::default();
    let counters = || read_counters(&progress, &ScanProgress::default(), (0, 1));
    let result = with_reports(generation, counters, emitter, || {
        backend.scan(&path, cancel, &progress)
    });
    let (replacement, accuracy, skipped) = match result {
        Ok(scanned) if scanned.cancelled => {
            return Ok(SubtreeOutput {
                tree: None,
                path,
                accuracy: scanned.summary.accuracy,
                skipped: Vec::new(),
            });
        }
        Ok(scanned) => (
            Some(scanned.tree),
            scanned.summary.accuracy,
            scanned.summary.skipped,
        ),
        // A folder that was deleted meanwhile disappears from the tree. A drive does not:
        // it may only be disconnected.
        Err(_) if !is_drive_root(&path) && backend.is_missing(&path) => {
            (None, Accuracy::Exact, Vec::new())
        }
        Err(reason) => return Err(reason),
    };
    let (tree, _) = tree
        .with_subtree(at, replacement.as_ref())
        .map_err(|error| error.to_string())?;
    Ok(SubtreeOutput {
        tree: Some(Arc::new(tree)),
        path,
        accuracy,
        skipped,
    })
}

fn plan_delete(
    latest: Latest,
    tree_revision: u64,
    tree: &Tree,
    nodes: Vec<NodeId>,
    how: How,
) -> Action {
    let targets = nodes
        .iter()
        .map(|&node| Target::from_tree(tree, node))
        .collect();
    Action::DeletePlanned {
        latest,
        tree_revision,
        nodes,
        plan: hawk_actions::plan(targets, how),
    }
}

/// A copy of the tree without the entries that are gone, or `None` if there are none.
pub(super) fn without_deleted(
    tree: &Tree,
    nodes: &[NodeId],
    outcomes: &[Outcome],
) -> Option<Arc<Tree>> {
    let mut current: Option<Tree> = None;
    for &node in nodes {
        let path = tree.path_wide(node);
        if !outcomes
            .iter()
            .any(|outcome| is_gone(outcome) && outcome.path() == path)
        {
            continue;
        }
        // Every removal gives new ids, so the entry is looked up by its names.
        let names = tree.path_components(node);
        let base = current.as_ref().unwrap_or(tree);
        let removed = names
            .get(1..)
            .and_then(|below_root| base.find_wide(below_root))
            .and_then(|id| base.with_subtree(id, None).ok());
        if let Some((smaller, _)) = removed {
            current = Some(smaller);
        }
    }
    current.map(Arc::new)
}

/// A time in FILETIME ticks, or 0 if it is before 1970.
pub(crate) fn filetime(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_nanos() / 100).ok())
        .and_then(|ticks| ticks.checked_add(UNIX_EPOCH_TICKS))
        .unwrap_or(0)
}

/// A file name with the date and time in the time zone of the computer.
fn suggest_export(folder: Option<PathBuf>, format: ExportFormat, now: SystemTime) -> String {
    // `2025-01-31 09:30` becomes `20250131-0930`.
    let time: String = i18n::date(filetime(now))
        .chars()
        .filter_map(|c| match c {
            '0'..='9' => Some(c),
            ' ' => Some('-'),
            _ => None,
        })
        .collect();
    let name = format!("spacehawk-{time}.{}", format.extension());
    folder
        .map_or_else(|| PathBuf::from(&name), |folder| folder.join(&name))
        .display()
        .to_string()
}

/// Writes a new file. An existing one is never replaced, and an unfinished one is removed.
fn export(tree: &Tree, format: ExportFormat, path: &Path, estimated: bool) -> Result<(), Failure> {
    let failed = |error: io::Error| {
        let text = if error.kind() == io::ErrorKind::AlreadyExists {
            Text::ExportExists
        } else {
            Text::ExportFailed
        };
        Failure::new(text, error.to_string())
    };
    let file = File::create_new(path).map_err(failed)?;
    let mut out = BufWriter::new(file);
    let options = ExportOptions {
        estimated,
        ..ExportOptions::default()
    };
    let written = match format {
        ExportFormat::Csv => write_csv(tree, &options, &mut out),
        ExportFormat::Json => write_json(tree, &options, &mut out),
    }
    .and_then(|()| out.flush());
    if written.is_err() {
        drop(out);
        // This file is ours: `create_new` made it above.
        let _ = fs::remove_file(path);
    }
    written.map_err(failed)
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
