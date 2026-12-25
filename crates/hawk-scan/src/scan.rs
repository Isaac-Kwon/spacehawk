//! The types shared by all scanners.

use std::fmt;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use hawk_model::Tree;

use crate::estimate::VolumeFacts;

/// Largest default number of worker threads.
const MAX_DEFAULT_THREADS: usize = 16;

/// How to scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanOptions {
    /// Number of worker threads. 0 is treated as 1.
    pub threads: usize,
}

impl Default for ScanOptions {
    /// The available parallelism, capped at 16.
    fn default() -> Self {
        let available = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
        Self {
            threads: available.min(MAX_DEFAULT_THREADS),
        }
    }
}

/// Asks a running scan to stop. Clones share the same state.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels the scan. Cannot be undone.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether [`cancel`](Self::cancel) was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Counters that another thread may read while a scan runs, and an optional receiver of
/// partial results.
#[derive(Debug, Default)]
pub struct Progress {
    files: AtomicU64,
    dirs: AtomicU64,
    bytes_allocated: AtomicU64,
    skipped: AtomicU64,
    total_hint: AtomicU64,
    done: AtomicU64,
    partial: Option<Partial>,
}

/// After a call of the sink that took some time, it is left alone for this many times as
/// long, so that it uses at most a tenth of the time of the scan.
const SINK_PAUSE_FACTOR: u32 = 9;

/// Where partial results go.
struct Partial {
    interval: Duration,
    sink: Box<dyn Fn(&Tree) + Send + Sync>,
    /// When the sink may be called next; `None` for never.
    due: Mutex<Option<Instant>>,
}

impl fmt::Debug for Partial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Partial")
            .field("interval", &self.interval)
            .field("due", &self.due)
            .finish_non_exhaustive()
    }
}

/// How long to leave the sink alone after a call that took `cost`.
fn sink_pause(interval: Duration, cost: Duration) -> Duration {
    interval.max(cost.saturating_mul(SINK_PAUSE_FACTOR))
}

impl Progress {
    /// Counters that also hand the unfinished tree to `sink` from time to time, for
    /// showing results while the scan runs.
    ///
    /// The sink runs on the thread that builds the tree, which waits for it. It is called
    /// at most once per `interval`, and less often if it is slow: the pause after a call
    /// is at least nine times as long as the call. Copying the tree takes longer the
    /// larger it gets, so the copies become rarer and the scan as a whole stays linear.
    ///
    /// The tree is valid and its totals are up to date, but it is only lent. The cheapest
    /// way to keep it is `Arc::new(tree.clone())`: that copies four vectors and nothing
    /// per node. Sorting, statistics and layout belong on another thread. A sink whose
    /// receiver has not taken the previous copy yet should return without making another,
    /// since every copy needs as much memory as the tree.
    ///
    /// The finished tree does not go to the sink; it is in the [`ScanResult`]. Nothing is
    /// sent after cancelling. If scans running in parallel share one `Progress`, their
    /// trees take turns and are told apart by the name of the root.
    pub fn with_partial(
        interval: Duration,
        sink: impl Fn(&Tree) + Send + Sync + 'static,
    ) -> Progress {
        Progress {
            partial: Some(Partial {
                interval,
                sink: Box::new(sink),
                due: Mutex::new(Instant::now().checked_add(interval)),
            }),
            ..Progress::default()
        }
    }

    /// Hands the tree to the sink if there is one and it is due. Cheap otherwise, so
    /// scanners may call this after every step of building the tree.
    pub(crate) fn offer_partial(&self, tree: &Tree) {
        let Some(partial) = &self.partial else { return };
        let mut due = match partial.due.try_lock() {
            Ok(due) => due,
            // A sink that panicked earlier leaves nothing inconsistent behind.
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
            // Another scan is calling the sink.
            Err(TryLockError::WouldBlock) => return,
        };
        let started = Instant::now();
        if due.is_none_or(|due| started < due) {
            return;
        }
        (partial.sink)(tree);
        let pause = sink_pause(partial.interval, started.elapsed());
        *due = Instant::now().checked_add(pause);
    }

    /// The number of steps the scan will take, 0 if unknown. The unit is up to the
    /// scanner, such as file records; it is the same as for [`done`](Self::done).
    pub fn total_hint(&self) -> u64 {
        self.total_hint.load(Ordering::Relaxed)
    }

    /// Sets [`total_hint`](Self::total_hint).
    pub fn set_total_hint(&self, total: u64) {
        self.total_hint.store(total, Ordering::Relaxed);
    }

    /// Steps taken so far. The directory walker counts the folders it is finished with,
    /// without knowing their total.
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }

    /// Adds to [`done`](Self::done).
    pub fn add_done(&self, steps: u64) {
        self.done.fetch_add(steps, Ordering::Relaxed);
    }

    /// Files found so far, not counting links.
    pub fn files(&self) -> u64 {
        self.files.load(Ordering::Relaxed)
    }

    /// Folders found so far below the root, not counting links.
    pub fn dirs(&self) -> u64 {
        self.dirs.load(Ordering::Relaxed)
    }

    /// Allocated bytes counted so far.
    pub fn bytes_allocated(&self) -> u64 {
        self.bytes_allocated.load(Ordering::Relaxed)
    }

    /// Folders that could not be listed so far.
    pub fn skipped(&self) -> u64 {
        self.skipped.load(Ordering::Relaxed)
    }

    pub(crate) fn add(&self, files: u64, dirs: u64, bytes_allocated: u64) {
        self.files.fetch_add(files, Ordering::Relaxed);
        self.dirs.fetch_add(dirs, Ordering::Relaxed);
        self.bytes_allocated
            .fetch_add(bytes_allocated, Ordering::Relaxed);
    }

    pub(crate) fn add_skipped(&self) {
        self.skipped.fetch_add(1, Ordering::Relaxed);
    }
}

/// A folder whose contents are missing from the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: String,
    pub access_denied: bool,
}

/// Counts gathered during a scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Files, not counting links.
    pub files: u64,
    /// Folders below the root, not counting links.
    pub dirs: u64,
    /// Symbolic links and junctions, to files or folders. None of them was followed.
    pub links: u64,
    /// Files whose contents are only online.
    pub online_only: u64,
    /// Allocation size queries made for sparse and compressed files.
    pub exact_queries: u64,
    /// Directory entries that could not be read.
    pub entry_errors: u64,
    pub elapsed: Duration,
    /// The scan was stopped early, so the tree is incomplete.
    pub cancelled: bool,
}

/// What a scan produced.
pub struct ScanResult {
    /// The root node is named with the whole of [`root_path`](Self::root_path), unless
    /// the tree is joined.
    pub tree: Tree,
    /// The absolute path that was scanned. Empty for a joined tree.
    pub root_path: PathBuf,
    /// Folders that could not be listed, sorted by path.
    pub skipped: Vec<Skipped>,
    pub volume: VolumeFacts,
    pub stats: ScanStats,
    /// Whether allocated sizes are estimates.
    pub estimated: bool,
    /// What only an MFT scan knows; `None` for the directory walker.
    pub ntfs: Option<NtfsSummary>,
}

/// Facts about a whole NTFS volume, found by reading its MFT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NtfsSummary {
    /// Allocated bytes of `$MFT`. Part of `metadata_allocated`.
    pub mft_allocated: u64,
    /// Allocated bytes of all NTFS metadata files, including `$MFT`. They are **not** in
    /// the tree, so that adding this to the tree's total counts nothing twice.
    pub metadata_allocated: u64,
    pub records_total: u64,
    pub records_in_use: u64,
    /// Records in use that could not be read or made no sense.
    pub bad_records: u64,
    /// Entries whose parent is missing or cyclic.
    pub orphans: u64,
    /// Additional names of files that were already counted.
    pub hard_links_deduplicated: u64,
    /// From the volume's allocation bitmap, if it was read.
    pub free_clusters: Option<u64>,
    pub cluster_size: u64,
    pub total_bytes: u64,
}

impl ScanResult {
    /// A result with nothing skipped and empty statistics, for the scanner to fill in.
    /// All results are made here, so that a new field needs a default in one place only.
    pub(crate) fn new(
        tree: Tree,
        root_path: PathBuf,
        volume: VolumeFacts,
        estimated: bool,
    ) -> Self {
        Self {
            tree,
            root_path,
            skipped: Vec::new(),
            volume,
            stats: ScanStats::default(),
            estimated,
            ntfs: None,
        }
    }
}

impl ScanStats {
    /// Adds the counts of another scan.
    fn add(&mut self, other: &Self) {
        self.files = self.files.saturating_add(other.files);
        self.dirs = self.dirs.saturating_add(other.dirs);
        self.links = self.links.saturating_add(other.links);
        self.online_only = self.online_only.saturating_add(other.online_only);
        self.exact_queries = self.exact_queries.saturating_add(other.exact_queries);
        self.entry_errors = self.entry_errors.saturating_add(other.entry_errors);
        self.elapsed = self.elapsed.saturating_add(other.elapsed);
        self.cancelled |= other.cancelled;
    }
}

/// Combines the scans of several drives or folders into one result with a joined tree
/// (see [`Tree::join`]), labelled with the scanned paths. A single result is returned as
/// it is, and no result at all is an error.
///
/// Counts are summed, also the elapsed time: scans that ran at the same time took less.
/// The result is estimated or cancelled if any part is. The volume facts keep only what
/// all volumes share. The parts must not overlap, or files are counted twice.
pub fn join_results(results: Vec<ScanResult>) -> Result<ScanResult, ScanError> {
    let mut results = results.into_iter();
    let Some(first) = results.next() else {
        return Err(ScanError::RootUnreadable {
            path: PathBuf::new(),
            reason: "there is nothing to scan".to_string(),
        });
    };
    if results.as_slice().is_empty() {
        return Ok(first);
    }

    let ScanResult {
        tree,
        mut skipped,
        mut volume,
        mut stats,
        mut estimated,
        ..
    } = first;
    let mut label = tree.name_wide(tree.root());
    let mut trees = vec![tree];
    for part in results {
        label.extend(", ".encode_utf16());
        label.extend(part.tree.name_wide(part.tree.root()));
        trees.push(part.tree);
        skipped.extend(part.skipped);
        volume = volume.merge(part.volume);
        stats.add(&part.stats);
        estimated |= part.estimated;
    }
    skipped.sort_by(|a, b| a.path.cmp(&b.path));

    let tree = Tree::join(&label, &trees)?;
    let mut joined = ScanResult::new(tree, PathBuf::new(), volume, estimated);
    joined.skipped = skipped;
    joined.stats = stats;
    Ok(joined)
}

/// Why a scan produced nothing.
#[derive(Debug)]
pub enum ScanError {
    /// The folder to scan could not be listed, or is not a folder.
    RootUnreadable { path: PathBuf, reason: String },
    /// The tree could not hold the result.
    Model(hawk_model::ModelError),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RootUnreadable { path, reason } => {
                write!(f, "cannot scan {}: {reason}", path.display())
            }
            Self::Model(error) => write!(f, "cannot store the scan: {error}"),
        }
    }
}

impl std::error::Error for ScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Model(error) => Some(error),
            Self::RootUnreadable { .. } => None,
        }
    }
}

impl From<hawk_model::ModelError> for ScanError {
    fn from(error: hawk_model::ModelError) -> Self {
        Self::Model(error)
    }
}

/// Something that can turn a folder or volume into a tree.
pub trait Scanner {
    /// Scans `root`. A cancelled scan returns what it has, with
    /// [`ScanStats::cancelled`] set.
    fn scan(
        &self,
        root: &Path,
        options: &ScanOptions,
        cancel: &CancelToken,
        progress: &Progress,
    ) -> Result<ScanResult, ScanError>;
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use hawk_model::names::wide;
    use hawk_model::{NewNode, NodeFlags, NodeKind};

    use super::*;
    use crate::estimate::ClusterSource;

    const LONG: Duration = Duration::from_secs(3600);

    fn counting(interval: Duration, calls: &Arc<AtomicUsize>, cost: Duration) -> Progress {
        let calls = Arc::clone(calls);
        Progress::with_partial(interval, move |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(cost);
        })
    }

    #[test]
    fn a_slow_sink_gets_at_most_a_tenth_of_the_time() {
        let millis = Duration::from_millis;
        assert_eq!(sink_pause(millis(500), millis(1)), millis(500));
        assert_eq!(sink_pause(millis(500), millis(100)), millis(900));
        assert_eq!(sink_pause(Duration::ZERO, Duration::MAX), Duration::MAX);
    }

    #[test]
    fn the_sink_is_called_only_when_due() {
        let tree = Tree::new(&wide("r"));
        for interval in [LONG, Duration::MAX] {
            let calls = Arc::new(AtomicUsize::new(0));
            let progress = counting(interval, &calls, Duration::ZERO);
            progress.offer_partial(&tree);
            assert_eq!(calls.load(Ordering::Relaxed), 0);
        }

        // Due at once, and then not before 900 ms have passed.
        let calls = Arc::new(AtomicUsize::new(0));
        let progress = counting(Duration::ZERO, &calls, Duration::from_millis(100));
        let started = Instant::now();
        progress.offer_partial(&tree);
        progress.offer_partial(&tree);
        if started.elapsed() < Duration::from_millis(900) {
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        }
        assert!(format!("{progress:?}").contains("interval"));
        Progress::default().offer_partial(&tree);
    }

    fn part(root: &str, size: u64, estimated: bool) -> ScanResult {
        let mut tree = Tree::new(&wide(root));
        let node = NewNode {
            name: &wide("f"),
            kind: NodeKind::File,
            flags: NodeFlags::default(),
            logical: size,
            allocated: size,
            modified: 0,
            created: 0,
            attributes: 0,
        };
        tree.add_child(tree.root(), &node).expect("add");
        let volume = VolumeFacts {
            cluster_size: 4096,
            cluster_source: ClusterSource::BootSector,
            ntfs: Some(true),
            file_record_size: 1024,
        };
        let mut result = ScanResult::new(tree, PathBuf::from(root), volume, estimated);
        result.stats.files = 1;
        result.stats.elapsed = Duration::from_secs(1);
        result.skipped.push(Skipped {
            path: PathBuf::from(format!("{root}locked")),
            reason: String::new(),
            access_denied: true,
        });
        result
    }

    #[test]
    fn joins_the_results_of_several_drives() {
        let mut second = part("C:\\", 20, false);
        second.stats.cancelled = true;
        let parts = vec![part("D:\\", 10, true), second];
        let volume = parts[0].volume;
        let joined = join_results(parts).expect("join");
        let tree = &joined.tree;
        tree.check_invariants().expect("invariants");
        assert!(tree.is_joined());
        assert_eq!(tree.name_lossy(tree.root()), "D:\\, C:\\");
        assert_eq!(tree.total_allocated(tree.root()), 30);
        let file = tree
            .find_wide(&[wide("C:\\"), wide("f")])
            .expect("the file exists");
        assert_eq!(tree.path_wide(file), wide("C:\\f"));
        assert!(joined.estimated && joined.stats.cancelled);
        assert_eq!(joined.stats.files, 2);
        assert_eq!(joined.stats.elapsed, Duration::from_secs(2));
        assert_eq!(joined.volume, volume);
        let skipped: Vec<_> = joined.skipped.iter().map(|s| s.path.clone()).collect();
        assert_eq!(
            skipped,
            [PathBuf::from("C:\\locked"), PathBuf::from("D:\\locked")]
        );
    }

    #[test]
    fn joining_one_result_or_none() {
        let one = join_results(vec![part("C:\\", 5, false)]).expect("one");
        assert!(!one.tree.is_joined());
        assert_eq!(one.root_path, PathBuf::from("C:\\"));
        assert!(matches!(
            join_results(Vec::new()),
            Err(ScanError::RootUnreadable { .. })
        ));
    }
}
