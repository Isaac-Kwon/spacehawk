//! The parallel directory walker.
//!
//! Worker threads list folders and size their entries; the calling thread alone owns the
//! tree, appends what the workers found and hands out the folders still to be listed.
//! Nothing recurses, and links are never followed. Hard links are not detected, so all
//! sizes are estimates.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use hawk_model::{NewNode, NodeFlags, NodeId, NodeKind, Tree};
use hawk_platform::fs::{EntryInfo, attr, name_to_wide};

use crate::estimate::{self, VolumeFacts};
use crate::source::{DirSource, PlatformSource};
use crate::{
    CancelToken, Progress, ScanError, ScanOptions, ScanResult, ScanStats, Scanner, Skipped,
};

/// Upper limit on worker threads, whatever the options ask for.
const MAX_THREADS: usize = 64;
/// Entries sorted between two checks for cancellation.
const SORT_CHUNK: usize = 20_000;

/// Scans folders through a [`DirSource`].
pub struct Walker<S: DirSource> {
    source: S,
}

impl<S: DirSource> Walker<S> {
    /// A walker reading from `source`.
    pub fn new(source: S) -> Self {
        Self { source }
    }
}

/// Scans a folder of the real file system.
pub fn scan_path(
    root: &Path,
    options: &ScanOptions,
    cancel: &CancelToken,
    progress: &Progress,
) -> Result<ScanResult, ScanError> {
    Walker::new(PlatformSource).scan(root, options, cancel, progress)
}

/// A folder to list.
struct Job {
    node: NodeId,
    path: PathBuf,
}

/// One entry of a listed folder, sized by a worker.
struct Child {
    info: EntryInfo,
    allocated: u64,
    flags: NodeFlags,
    /// Where to descend, for folders that are not links or reparse points.
    descend: Option<PathBuf>,
}

/// What a worker found in one folder.
struct Listed {
    children: Vec<Child>,
    entry_errors: u32,
    exact_queries: u64,
}

enum Message {
    /// With what the folder says about itself. The entry of a folder in the listing of its
    /// parent can lag behind for a while, and then a deletion would find it "changed".
    Listed(NodeId, Option<EntryInfo>, Listed),
    Failed(NodeId, PathBuf, io::Error),
    /// The folder was not listed (or not completely) because of cancellation.
    Cancelled,
}

impl<S: DirSource> Scanner for Walker<S> {
    fn scan(
        &self,
        root: &Path,
        options: &ScanOptions,
        cancel: &CancelToken,
        progress: &Progress,
    ) -> Result<ScanResult, ScanError> {
        let started = Instant::now();
        let (root_path, root_info) = self.check_root(root)?;
        // Another scanner may have set a total before handing over to this one.
        progress.set_total_hint(0);
        let facts = estimate::volume_facts(&root_path, &self.source, &|| cancel.is_cancelled());
        let mut tree = Tree::new(&name_to_wide(root_path.as_os_str()));
        let root_node = tree.root();
        tree.set_info(
            root_node,
            root_info.modified,
            root_info.created,
            root_info.attributes,
        );
        tree.set_flags(root_node, estimate::estimate(&root_info, &facts).flags);
        let mut builder = Builder {
            tree,
            skipped: Vec::new(),
            stats: ScanStats::default(),
            progress,
            cancel,
        };

        if !cancel.is_cancelled() {
            let listed =
                list_folder(&self.source, &root_path, &facts, cancel).map_err(|error| {
                    ScanError::RootUnreadable {
                        path: root_path.clone(),
                        reason: error.to_string(),
                    }
                })?;
            if let Some(listed) = listed {
                let jobs = builder.append(root_node, listed)?;
                builder.folder_done();
                self.walk(&mut builder, jobs, options, &facts, cancel)?;
            }
        }

        let Builder {
            tree,
            mut skipped,
            mut stats,
            ..
        } = builder;
        skipped.sort_by(|a, b| a.path.cmp(&b.path));
        stats.cancelled = cancel.is_cancelled();
        stats.elapsed = started.elapsed();
        let mut result = ScanResult::new(tree, root_path, facts, true);
        result.skipped = skipped;
        result.stats = stats;
        Ok(result)
    }
}

impl<S: DirSource> Walker<S> {
    /// The absolute form of `root`, which must be a folder and not a link, and what is
    /// known about it.
    fn check_root(&self, root: &Path) -> Result<(PathBuf, EntryInfo), ScanError> {
        let unreadable = |path: &Path, reason: String| ScanError::RootUnreadable {
            path: path.to_path_buf(),
            reason,
        };
        let path = absolute_root(root).map_err(|error| unreadable(root, error.to_string()))?;
        let info = self
            .source
            .stat(&path)
            .map_err(|error| unreadable(&path, error.to_string()))?;
        if info.is_link {
            Err(unreadable(
                &path,
                "it is a link, and links are not followed".to_string(),
            ))
        } else if !info.is_dir {
            Err(unreadable(&path, "it is not a folder".to_string()))
        } else {
            Ok((path, info))
        }
    }

    /// Lists `first` and everything below, using worker threads.
    fn walk(
        &self,
        builder: &mut Builder<'_>,
        first: Vec<Job>,
        options: &ScanOptions,
        facts: &VolumeFacts,
        cancel: &CancelToken,
    ) -> Result<(), ScanError> {
        if first.is_empty() {
            return Ok(());
        }
        let (job_sender, job_receiver) = mpsc::channel::<Job>();
        let (result_sender, result_receiver) = mpsc::channel::<Message>();
        let job_receiver = Mutex::new(job_receiver);
        let source = &self.source;

        thread::scope(|scope| {
            for _ in 0..options.threads.clamp(1, MAX_THREADS) {
                let results = result_sender.clone();
                let jobs = &job_receiver;
                scope.spawn(move || work(source, jobs, &results, facts, cancel));
            }
            drop(result_sender);
            // Both ends are moved in here, so that returning early stops the workers.
            coordinate(builder, first, job_sender, result_receiver, cancel)
        })
    }
}

/// Feeds the workers and builds the tree until no folder is outstanding or the scan is
/// cancelled. Results that are still on their way then are dropped.
fn coordinate(
    builder: &mut Builder<'_>,
    first: Vec<Job>,
    jobs: Sender<Job>,
    results: Receiver<Message>,
    cancel: &CancelToken,
) -> Result<(), ScanError> {
    let mut outstanding = 0_usize;
    let mut pending = first;
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        for job in pending.drain(..) {
            if jobs.send(job).is_ok() {
                outstanding += 1;
            }
        }
        if outstanding == 0 {
            return Ok(());
        }
        // An error means that every worker is gone.
        let Ok(message) = results.recv() else {
            return Ok(());
        };
        outstanding -= 1;
        pending = match message {
            Message::Listed(node, own, listed) => {
                if let Some(own) = own.filter(|own| own.is_dir && !own.is_link) {
                    let tree = &mut builder.tree;
                    tree.set_info(node, own.modified, own.created, own.attributes);
                }
                builder.append(node, listed)?
            }
            Message::Failed(node, path, error) => {
                builder.skip(node, path, &error);
                Vec::new()
            }
            Message::Cancelled => continue,
        };
        builder.folder_done();
    }
}

/// A worker thread: lists folders until there are no more or the scan is cancelled.
fn work<S: DirSource>(
    source: &S,
    jobs: &Mutex<Receiver<Job>>,
    results: &Sender<Message>,
    facts: &VolumeFacts,
    cancel: &CancelToken,
) {
    // Folders that are still queued need no answer after cancelling: the coordinator stops
    // by itself, at the latest when the last worker is gone.
    while !cancel.is_cancelled() {
        // The lock is released as soon as a job has been taken.
        let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(job) = job else { return };
        // Should the listing panic, the coordinator must still get an answer, or it
        // would wait forever; the panic itself surfaces when the thread is joined.
        let mut answer = Answer {
            results,
            sent: false,
        };
        // Before the listing: a change in between must look like a change, not go unnoticed.
        let own = source.stat(&job.path).ok();
        let message = match list_folder(source, &job.path, facts, cancel) {
            Ok(Some(listed)) => Message::Listed(job.node, own, listed),
            Ok(None) => Message::Cancelled,
            Err(error) => Message::Failed(job.node, job.path, error),
        };
        answer.sent = true;
        if results.send(message).is_err() {
            return;
        }
    }
}

/// Answers for a worker that unwinds before sending its result.
struct Answer<'a> {
    results: &'a Sender<Message>,
    sent: bool,
}

impl Drop for Answer<'_> {
    fn drop(&mut self) {
        if !self.sent {
            // Nothing can be done if the coordinator is already gone.
            let _ = self.results.send(Message::Cancelled);
        }
    }
}

/// Lists and sizes one folder. `Ok(None)` means cancelled.
fn list_folder<S: DirSource>(
    source: &S,
    path: &Path,
    facts: &VolumeFacts,
    cancel: &CancelToken,
) -> io::Result<Option<Listed>> {
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let Some(mut listing) = source.list_until(path, &|| cancel.is_cancelled())? else {
        return Ok(None);
    };
    // A fixed order, so that the tree does not depend on the source or on timing. A sort
    // cannot be interrupted, so a huge folder is sorted in pieces; the last call then only
    // merges them.
    let by_name = |a: &EntryInfo, b: &EntryInfo| a.name.cmp(&b.name);
    if listing.entries.len() > SORT_CHUNK {
        for chunk in listing.entries.chunks_mut(SORT_CHUNK) {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            chunk.sort_by(by_name);
        }
    }
    listing.entries.sort_by(by_name);
    let mut listed = Listed {
        children: Vec::with_capacity(listing.entries.len()),
        entry_errors: listing.entry_errors,
        exact_queries: 0,
    };
    for info in listing.entries {
        // Checked for every entry: an exact query can take tens of milliseconds.
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let sized = estimate::estimate(&info, facts);
        let mut allocated = sized.allocated;
        let mut flags = sized.flags;
        if sized.needs_exact {
            listed.exact_queries += 1;
            if let Some(exact) = source.allocation_size(&child_path(path, &info)) {
                allocated = exact;
                flags = NodeFlags(flags.0 & !NodeFlags::ESTIMATED.0);
            }
        }
        let follow = info.is_dir && !info.is_link && info.attributes & attr::REPARSE_POINT == 0;
        let descend = follow.then(|| child_path(path, &info));
        listed.children.push(Child {
            info,
            allocated,
            flags,
            descend,
        });
    }
    Ok(Some(listed))
}

/// The path of an entry of the folder `parent`.
fn child_path(parent: &Path, entry: &EntryInfo) -> PathBuf {
    keep_name(parent, &entry.name).join(&entry.name)
}

/// Windows drops trailing dots and spaces from the names in an ordinary path, which
/// would make it name a different file. A verbatim (`\\?\`) parent keeps them.
#[cfg(windows)]
fn keep_name(parent: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let trimmed = matches!(name.as_encoded_bytes().last(), Some(b'.' | b' '));
    let verbatim = parent.as_os_str().as_encoded_bytes().starts_with(br"\\?\");
    if !trimmed || verbatim {
        return parent.to_path_buf();
    }
    if hawk_platform::DriveLetter::of_path(parent).is_some() {
        let mut long = std::ffi::OsString::from(r"\\?\");
        long.push(parent);
        return PathBuf::from(long);
    }
    // A network path, `\\server\share`, has its own verbatim form.
    match parent.to_str().and_then(|text| text.strip_prefix(r"\\")) {
        Some(share) if !share.starts_with('.') => PathBuf::from(format!(r"\\?\UNC\{share}")),
        _ => parent.to_path_buf(),
    }
}

#[cfg(not(windows))]
fn keep_name<'a>(parent: &'a Path, _name: &std::ffi::OsStr) -> &'a Path {
    parent
}

/// The absolute form of the folder to scan. `C:` means the root of the drive, not the
/// current folder on it.
fn absolute_root(root: &Path) -> io::Result<PathBuf> {
    #[cfg(windows)]
    if let Some(drive) = root.to_str().and_then(hawk_platform::DriveLetter::parse) {
        return Ok(drive.root());
    }
    std::path::absolute(root)
}

/// The state only the coordinating thread touches.
struct Builder<'a> {
    tree: Tree,
    skipped: Vec<Skipped>,
    stats: ScanStats,
    progress: &'a Progress,
    cancel: &'a CancelToken,
}

impl Builder<'_> {
    /// Reports that a folder has been dealt with.
    fn folder_done(&self) {
        self.progress.add_done(1);
        if !self.cancel.is_cancelled() {
            self.progress.offer_partial(&self.tree);
        }
    }

    /// Adds the children of `parent` and returns the folders to list next. Stops in
    /// between when the scan is cancelled.
    fn append(&mut self, parent: NodeId, listed: Listed) -> Result<Vec<Job>, ScanError> {
        self.stats.entry_errors += u64::from(listed.entry_errors);
        self.stats.exact_queries += listed.exact_queries;
        if listed.entry_errors > 0 {
            self.tree.set_flags(parent, NodeFlags::ENTRIES_MISSING);
        }
        let mut jobs = Vec::new();
        let (mut files, mut dirs, mut bytes) = (0_u64, 0_u64, 0_u64);
        for child in listed.children {
            if self.cancel.is_cancelled() {
                break;
            }
            let Child {
                info,
                allocated,
                flags,
                descend,
            } = child;
            let name = name_to_wide(&info.name);
            let kind = if info.is_dir {
                NodeKind::Dir
            } else {
                NodeKind::File
            };
            // Folders and links have no size of their own.
            let logical = if info.is_dir || info.is_link {
                0
            } else {
                info.size
            };
            let node = self.tree.add_child(
                parent,
                &NewNode {
                    name: &name,
                    kind,
                    flags,
                    logical,
                    allocated,
                    modified: info.modified,
                    created: info.created,
                    attributes: info.attributes,
                },
            )?;
            if info.is_link {
                self.stats.links += 1;
            } else if info.is_dir {
                dirs += 1;
            } else {
                files += 1;
                bytes = bytes.saturating_add(allocated);
                if flags.contains(NodeFlags::ONLINE_ONLY) {
                    self.stats.online_only += 1;
                }
            }
            if let Some(path) = descend {
                jobs.push(Job { node, path });
            }
        }
        self.stats.files += files;
        self.stats.dirs += dirs;
        self.progress.add(files, dirs, bytes);
        Ok(jobs)
    }

    /// Records a folder that could not be listed.
    fn skip(&mut self, node: NodeId, path: PathBuf, error: &io::Error) {
        self.tree.set_flags(node, NodeFlags::UNREADABLE);
        self.progress.add_skipped();
        self.skipped.push(Skipped {
            path,
            reason: error.to_string(),
            access_denied: error.kind() == io::ErrorKind::PermissionDenied,
        });
    }
}

#[cfg(test)]
mod tests;
