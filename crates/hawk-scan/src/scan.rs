//! The types shared by all scanners.

use std::fmt;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::estimate::VolumeFacts;
use crate::mft::NtfsSummary;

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

/// Counters that another thread may read while a scan runs.
#[derive(Debug, Default)]
pub struct Progress {
    files: AtomicU64,
    dirs: AtomicU64,
    bytes_allocated: AtomicU64,
    skipped: AtomicU64,
    done: AtomicU64,
    total_hint: AtomicU64,
}

impl Progress {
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

    /// Records to read in all; 0 if unknown.
    pub fn total_hint(&self) -> u64 {
        self.total_hint.load(Ordering::Relaxed)
    }

    pub fn set_total_hint(&self, total: u64) {
        self.total_hint.store(total, Ordering::Relaxed);
    }

    /// Records read so far, out of [`total_hint`](Self::total_hint).
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }

    pub fn add_done(&self, count: u64) {
        self.done.fetch_add(count, Ordering::Relaxed);
    }

    /// Sets the counters back to 0, before another scanner starts over.
    pub(crate) fn restart(&self) {
        for counter in [
            &self.files,
            &self.dirs,
            &self.bytes_allocated,
            &self.skipped,
            &self.done,
            &self.total_hint,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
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
    /// The root node is named with the whole of [`root_path`](Self::root_path).
    pub tree: hawk_model::Tree,
    /// The absolute path that was scanned.
    pub root_path: PathBuf,
    /// Folders that could not be listed, sorted by path.
    pub skipped: Vec<Skipped>,
    pub volume: VolumeFacts,
    pub stats: ScanStats,
    /// Whether allocated sizes are estimates.
    pub estimated: bool,
    /// Facts about the NTFS volume; only the MFT scanner knows them.
    pub ntfs: Option<NtfsSummary>,
    /// Why a drive was walked although an MFT scan was wanted.
    pub fallback: Option<String>,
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
