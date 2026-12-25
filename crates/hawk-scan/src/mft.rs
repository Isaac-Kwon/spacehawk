//! The NTFS scanner: reads the master file table (MFT) of a whole volume.
//!
//! One thread reads the MFT in large pieces, following its fragments. Parser threads turn
//! each piece into a compact batch (`digest`). When everything has been read, the calling
//! thread resolves the folders and builds the tree (`build`). Attributes of a file that
//! are spread over several records are joined through the base reference that every
//! extension record carries, so attribute lists are only needed to find the MFT itself.
//!
//! Sizes are exact: allocated sizes are the clusters in the run lists of all attributes.
//! The volume may change during the scan, in which case the result mixes both states.
//!
//! Everything read is untrusted. The extents of `$MFT` may not overlap, which bounds the
//! work by the size of the volume, and all tables grow with the data really read.

mod build;
mod digest;
mod disk;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use hawk_model::{NodeFlags, Tree};
use hawk_platform::DriveLetter;
use hawk_platform::fs::name_to_wide;
use hawk_platform::volume::Volume;

use crate::estimate::{ClusterSource, VolumeFacts};
use crate::ntfs::boot::BootSector;
use crate::{
    CancelToken, Progress, ScanError, ScanOptions, ScanResult, ScanStats, Scanner, walker,
};
use digest::{Batch, Traits, parse_chunk};
use disk::{Disk, Geometry, Stream, data_stream, open_mft, read_record};

/// Bytes read at once: a multiple of every cluster and record size.
const CHUNK_BYTES: u64 = 2 * 1024 * 1024;
/// Chunks that may wait for a parser. With one chunk per parser this bounds the memory
/// used for raw records.
const QUEUED_CHUNKS: usize = 4;
/// Parsing is much faster than reading, so more threads do not help.
const MAX_PARSERS: usize = 16;
/// Record number of `$Bitmap`, which has one bit per cluster.
const BITMAP_RECORD: u64 = 6;

/// Facts about the volume that only the MFT tells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NtfsSummary {
    /// Clusters of `$MFT`, in bytes.
    pub mft_allocated: u64,
    /// Clusters of all files of NTFS itself, including `$MFT`, and of the index of the
    /// root folder, in bytes. None of it is in the tree.
    pub metadata_allocated: u64,
    /// File records in the MFT, used or not.
    pub records_total: u64,
    pub records_in_use: u64,
    /// Records that could not be parsed, and extension records without their base record.
    /// What they described is missing from the tree.
    pub bad_records: u64,
    /// Entries directly inside "Orphaned items".
    pub orphans: u64,
    /// Names of files whose size is counted at another name.
    pub hard_links_deduplicated: u64,
    /// Free clusters according to `$Bitmap`, if it could be read.
    pub free_clusters: Option<u64>,
    /// Bytes per cluster.
    pub cluster_size: u64,
    /// Size of the volume.
    pub total_bytes: u64,
}

/// Scans whole NTFS volumes through their MFT.
#[derive(Debug, Clone, Default)]
pub struct MftScanner {
    source: Source,
}

#[derive(Debug, Clone, Default)]
enum Source {
    /// The drive named by the root.
    #[default]
    Drive,
    Image(PathBuf),
    Memory(Arc<[u8]>),
}

impl MftScanner {
    /// A scanner for drives. The root to scan must be the root of a drive, such as `C:\`,
    /// and opening it needs administrator rights.
    pub fn new() -> Self {
        Self::default()
    }

    /// A scanner for an image file of a volume. The root given to
    /// [`scan`](Scanner::scan) only names the result.
    pub fn from_image(path: impl Into<PathBuf>) -> Self {
        Self {
            source: Source::Image(path.into()),
        }
    }

    /// As [`from_image`](Self::from_image), with the image in memory.
    pub fn from_bytes(image: impl Into<Arc<[u8]>>) -> Self {
        Self {
            source: Source::Memory(image.into()),
        }
    }

    /// Opens the volume; also returns the path that names the root.
    fn open(&self, root: &Path) -> Result<(Disk, PathBuf), String> {
        match &self.source {
            Source::Drive => {
                let drive = drive_root(root)
                    .ok_or("the MFT describes a whole drive, so the target must be one (C:)")?;
                let volume = Volume::open(drive).map_err(|error| {
                    if error.is_access_denied() {
                        "reading the MFT needs administrator rights".to_string()
                    } else {
                        format!("cannot open the volume: {error}")
                    }
                })?;
                Ok((Disk::Volume(volume), drive.root()))
            }
            Source::Image(path) => {
                let volume = Volume::open_file(path)
                    .map_err(|error| format!("cannot open the image: {error}"))?;
                Ok((Disk::Volume(volume), root.to_path_buf()))
            }
            Source::Memory(image) => Ok((Disk::Memory(Arc::clone(image)), root.to_path_buf())),
        }
    }
}

/// The drive, if `root` is the root of one.
fn drive_root(root: &Path) -> Option<DriveLetter> {
    root.to_str().and_then(DriveLetter::parse)
}

impl Scanner for MftScanner {
    /// A scan cancelled while reading gives an empty tree; cancelled later, it gives what
    /// the tree held by then.
    fn scan(
        &self,
        root: &Path,
        options: &ScanOptions,
        cancel: &CancelToken,
        progress: &Progress,
    ) -> Result<ScanResult, ScanError> {
        let started = Instant::now();
        let fail = |reason: String| ScanError::RootUnreadable {
            path: root.to_path_buf(),
            reason,
        };

        let (disk, root_path) = self.open(root).map_err(fail)?;
        let boot = disk.boot_region().map_err(fail)?;
        let boot = BootSector::parse(&boot).map_err(|error| fail(error.to_string()))?;
        let geometry = Geometry::new(&boot)
            .ok_or_else(|| fail("the file record size is too large".to_string()))?;
        let mft = open_mft(&disk, &geometry, &boot).map_err(fail)?;
        let records_total = mft.len / u64::from(boot.bytes_per_file_record);
        progress.set_total_hint(records_total);

        let batches = read_batches(&disk, &geometry, &mft, options.threads, cancel, progress)
            .map_err(fail)?;
        let mut summary = NtfsSummary {
            records_total,
            records_in_use: batches.iter().map(|batch| batch.in_use).sum(),
            bad_records: batches.iter().map(|batch| batch.bad).sum(),
            cluster_size: boot.bytes_per_cluster,
            total_bytes: boot.volume_size_bytes().unwrap_or(u64::MAX),
            ..NtfsSummary::default()
        };

        let root_name = name_to_wide(root_path.as_os_str());
        // The batches are incomplete after a cancellation, and most parents missing.
        let (tree, mut stats) = if cancel.is_cancelled() {
            (Tree::new(&root_name), ScanStats::default())
        } else {
            let built = build::build(&root_name, batches, cancel)?
                .ok_or_else(|| fail("the record of the root folder is damaged".to_string()))?;
            summary.mft_allocated = built.mft_allocated;
            summary.metadata_allocated = built.metadata_allocated;
            if summary.mft_allocated == 0 {
                // Its own record is damaged, and the MFT was found through the mirror.
                summary.mft_allocated = mft.map.bytes(&geometry);
                summary.metadata_allocated = summary
                    .metadata_allocated
                    .saturating_add(summary.mft_allocated);
            }
            summary.orphans = built.orphans;
            summary.hard_links_deduplicated = built.hard_links;
            summary.bad_records = summary.bad_records.saturating_add(built.lost_extensions);
            // Only a missing number, not a failed scan, if it cannot be read.
            summary.free_clusters = free_clusters(&disk, &geometry, &mft, cancel).ok();
            let mut tree = built.tree;
            // What a damaged record described, or where an orphan belongs, may be in any
            // folder, so no folder is known to be complete.
            if summary.bad_records > 0 || summary.orphans > 0 {
                tree.set_flags(tree.root(), NodeFlags::ENTRIES_LOST);
            }
            (tree, built.stats)
        };
        stats.cancelled = cancel.is_cancelled();
        stats.elapsed = started.elapsed();
        let volume = VolumeFacts {
            cluster_size: boot.bytes_per_cluster,
            cluster_source: ClusterSource::BootSector,
            ntfs: Some(true),
            file_record_size: u64::from(boot.bytes_per_file_record),
        };
        let mut result = ScanResult::new(tree, root_path, volume, false);
        result.stats = stats;
        result.ntfs = Some(summary);
        Ok(result)
    }
}

/// Scans in the best way there is: through the MFT if `root` is the root of a local NTFS
/// drive that may be opened, and otherwise with the directory walker. For a drive,
/// [`ScanResult::fallback`] then says why.
pub fn scan_best(
    root: &Path,
    options: &ScanOptions,
    cancel: &CancelToken,
    progress: &Progress,
) -> Result<ScanResult, ScanError> {
    if drive_root(root).is_none() {
        return walker::scan_path(root, options, cancel, progress);
    }
    let reason = match MftScanner::new().scan(root, options, cancel, progress) {
        Ok(result) => return Ok(result),
        Err(ScanError::RootUnreadable { reason, .. }) => reason,
        Err(error) => error.to_string(),
    };
    progress.restart();
    let mut result = walker::scan_path(root, options, cancel, progress)?;
    result.fallback = Some(reason);
    Ok(result)
}

/// Some consecutive file records as they are on disk.
struct Chunk {
    first_record: u64,
    bytes: Vec<u8>,
}

/// Reads and parses the whole MFT. The batches come in no particular order, and are
/// incomplete if the scan was cancelled.
fn read_batches(
    disk: &Disk,
    geometry: &Geometry,
    mft: &Stream,
    threads: usize,
    cancel: &CancelToken,
    progress: &Progress,
) -> Result<Vec<Batch>, String> {
    let (chunk_sender, chunk_receiver) = mpsc::sync_channel::<Chunk>(QUEUED_CHUNKS);
    let (batch_sender, batch_receiver) = mpsc::channel::<Batch>();
    // Owned by the parsers alone: when the last one ends, the reader's next send fails
    // instead of blocking for ever.
    let chunks = Arc::new(Mutex::new(chunk_receiver));
    thread::scope(|scope| {
        let reader = scope.spawn(move || read_chunks(disk, geometry, mft, &chunk_sender, cancel));
        for _ in 0..threads.clamp(1, MAX_PARSERS) {
            let chunks = Arc::clone(&chunks);
            let batches = batch_sender.clone();
            scope.spawn(move || parse_chunks(geometry, &chunks, &batches, cancel));
        }
        drop(chunks);
        drop(batch_sender);

        let mut parsed = Vec::new();
        for batch in batch_receiver {
            let (mut files, mut folders, mut bytes) = (0u64, 0u64, 0u64);
            for entry in &batch.entries {
                if entry.traits.has(Traits::DIR) {
                    folders += 1;
                } else {
                    files += 1;
                }
                bytes = bytes.saturating_add(entry.allocated);
            }
            progress.add(files, folders, bytes);
            progress.add_done(batch.records);
            parsed.push(batch);
        }
        match reader.join() {
            Ok(result) => result.map(|()| parsed),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    })
}

/// The reader thread: sends the MFT piece by piece.
fn read_chunks(
    disk: &Disk,
    geometry: &Geometry,
    mft: &Stream,
    chunks: &SyncSender<Chunk>,
    cancel: &CancelToken,
) -> Result<(), String> {
    let record = geometry.record as u64;
    // A partial record at the end would be a sign of damage; it is left out.
    let end = mft.len - mft.len % record;
    let mut offset = 0u64;
    while offset < end && !cancel.is_cancelled() {
        // At most `CHUNK_BYTES`, so it fits.
        let len = usize::try_from(CHUNK_BYTES.min(end - offset)).unwrap_or(0);
        let bytes = mft
            .map
            .read(disk, geometry, offset, len)
            .map_err(|error| format!("cannot read the MFT: {error}"))?;
        let chunk = Chunk {
            first_record: offset / record,
            bytes,
        };
        if chunks.send(chunk).is_err() {
            break;
        }
        offset = offset.saturating_add(CHUNK_BYTES);
    }
    Ok(())
}

/// A parser thread: digests chunks until there are no more.
fn parse_chunks(
    geometry: &Geometry,
    chunks: &Mutex<Receiver<Chunk>>,
    batches: &Sender<Batch>,
    cancel: &CancelToken,
) {
    loop {
        // The lock is released as soon as a chunk has been taken.
        let chunk = chunks.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(mut chunk) = chunk else { return };
        // The remaining chunks are still taken, so that the reader is never blocked.
        if cancel.is_cancelled() {
            continue;
        }
        let batch = parse_chunk(&mut chunk.bytes, chunk.first_record, geometry);
        if batches.send(batch).is_err() {
            return;
        }
    }
}

/// Counts the zero bits of `$Bitmap`.
fn free_clusters(
    disk: &Disk,
    geometry: &Geometry,
    mft: &Stream,
    cancel: &CancelToken,
) -> Result<u64, String> {
    let record = read_record(disk, geometry, &mft.map, BITMAP_RECORD)?;
    let stream = data_stream(disk, geometry, Some(&mft.map), BITMAP_RECORD, &record)?;
    let bytes = geometry.total_clusters.div_ceil(8);
    if stream.len < bytes {
        return Err("$Bitmap is too short".to_string());
    }
    let mut used = 0u64;
    let mut offset = 0u64;
    while offset < bytes {
        if cancel.is_cancelled() {
            return Err("cancelled".to_string());
        }
        let len = usize::try_from(CHUNK_BYTES.min(bytes - offset)).unwrap_or(0);
        let mut part = stream.map.read(disk, geometry, offset, len)?;
        offset = offset.saturating_add(CHUNK_BYTES);
        if offset >= bytes
            && !geometry.total_clusters.is_multiple_of(8)
            && let Some(last) = part.last_mut()
        {
            // The bits after the last cluster are set and must not count.
            *last &= !(0xFFu8 << (geometry.total_clusters % 8));
        }
        let (words, rest) = part.as_chunks::<8>();
        let ones: u64 = words
            .iter()
            .map(|&word| u64::from(u64::from_le_bytes(word).count_ones()))
            .chain(rest.iter().map(|byte| u64::from(byte.count_ones())))
            .sum();
        used = used.saturating_add(ones);
    }
    Ok(geometry.total_clusters.saturating_sub(used))
}
