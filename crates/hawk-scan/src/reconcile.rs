//! Space reconciliation: comparing what a scan of a drive found with the space in use.
//!
//! used = scanned files + NTFS metadata + access denied + shadow copies + other
//!
//! Each part says whether it is measured, estimated or unidentified. What is left over is
//! always reported, also when it is negative.

use std::path::Path;

use hawk_platform::path::plain_path;
use hawk_platform::vss::{self, ShadowStorage};
use hawk_platform::{DriveLetter, PlatformError, winrt};

use crate::ScanResult;

/// The folder at the root of a drive that holds the shadow copy storage.
const SHADOW_FOLDER: &str = "System Volume Information";

/// What the system says about a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeUsage {
    pub drive: DriveLetter,
    /// Size of the volume in bytes.
    pub capacity: u64,
    /// Free bytes.
    pub free: u64,
    /// Shadow copy storage, or why it is unidentified.
    pub shadow: Result<ShadowStorage, String>,
}

impl VolumeUsage {
    /// Asks the system about the drive whose root is `root`, such as `C:\`. **Blocking**,
    /// possibly for many seconds, because it runs `vssadmin`.
    ///
    /// Fails if `root` is not the root of a drive or its size cannot be found. An unknown
    /// shadow storage is not a failure.
    pub fn query(root: &Path) -> Result<Self, PlatformError> {
        let drive = drive_of_root(root).ok_or_else(|| {
            PlatformError::InvalidInput(format!("not the root of a drive: {}", root.display()))
        })?;
        let (capacity, free) = winrt::volume_space(&drive.root())?;
        if capacity == 0 || free > capacity {
            return Err(PlatformError::Malformed(format!(
                "implausible volume size: capacity {capacity}, free {free}"
            )));
        }
        Ok(Self {
            drive,
            capacity,
            free,
            shadow: vss::shadow_storage(drive).map_err(|error| error.to_string()),
        })
    }
}

/// What a [`Line`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    ScannedFiles,
    NtfsMetadata,
    AccessDenied,
    ShadowCopies,
    /// What no other line explains.
    Other,
}

/// How far a number can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Certainty {
    Measured,
    Estimated,
    /// The cause or the size is unknown. Never to be shown as 0.
    Unidentified,
}

/// One part of the used space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    /// `None` if unknown.
    pub bytes: Option<u64>,
    pub certainty: Certainty,
    /// Whether `bytes` was subtracted from the used space. False for the remainder itself
    /// and for shadow storage that is already part of the scanned files.
    pub counted: bool,
    /// Explanation in English.
    pub note: String,
}

/// The breakdown of the used space of a drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciliation {
    pub capacity: u64,
    pub free: u64,
    /// Capacity minus free space.
    pub used: u64,
    /// One line per [`LineKind`], in the order of that enum.
    pub lines: Vec<Line>,
    /// `used` minus all counted lines. Negative if more was counted than is in use, for
    /// example because hard links were counted several times.
    pub unexplained: i64,
    /// Folders that could not be read for lack of rights.
    pub denied_folders: u64,
}

impl Reconciliation {
    /// The line of one kind.
    pub fn line(&self, kind: LineKind) -> Option<&Line> {
        self.lines.iter().find(|line| line.kind == kind)
    }
}

/// Explains the used space of a drive with the scan of its root.
///
/// `None` if the scan was not of the root of the drive that `facts` describes: a folder
/// cannot be compared with the space used on its whole volume.
pub fn reconcile(result: &ScanResult, facts: &VolumeUsage) -> Option<Reconciliation> {
    if drive_of_root(&result.root_path) != Some(facts.drive) {
        return None;
    }
    let denied_folders = count(result.skipped.iter().filter(|s| s.access_denied).count());
    let mut lines = vec![
        scanned_files(result),
        ntfs_metadata(result),
        access_denied(result, denied_folders),
        shadow_copies(result, facts),
    ];
    let used = facts.capacity.saturating_sub(facts.free);
    let counted: i128 = lines
        .iter()
        .filter(|line| line.counted)
        .filter_map(|line| line.bytes)
        .map(i128::from)
        .sum();
    let left = i128::from(used).saturating_sub(counted);
    // Volumes over 8 EiB do not exist; the clamp only avoids a panic on absurd input.
    let unexplained = i64::try_from(left).unwrap_or(if left < 0 { i64::MIN } else { i64::MAX });
    lines.push(other(result, unexplained));
    Some(Reconciliation {
        capacity: facts.capacity,
        free: facts.free,
        used,
        lines,
        unexplained,
        denied_folders,
    })
}

/// The drive, if `path` is the root of one.
fn drive_of_root(path: &Path) -> Option<DriveLetter> {
    plain_path(path).to_str().and_then(DriveLetter::parse)
}

fn count(number: usize) -> u64 {
    u64::try_from(number).unwrap_or(u64::MAX)
}

fn scanned_files(result: &ScanResult) -> Line {
    let mut note = if result.estimated {
        "rounded up to clusters; hard links are counted once per name".to_string()
    } else {
        "read from the MFT".to_string()
    };
    if let Some(ntfs) = &result.ntfs
        && ntfs.bad_records > 0
    {
        note.push_str(&format!(
            "; {} damaged file records are missing",
            ntfs.bad_records
        ));
    }
    if result.stats.cancelled {
        note.push_str("; the scan was cancelled, so this is only a part");
    }
    Line {
        kind: LineKind::ScannedFiles,
        bytes: Some(result.tree.total_allocated(result.tree.root())),
        certainty: if result.estimated || result.stats.cancelled {
            Certainty::Estimated
        } else {
            Certainty::Measured
        },
        counted: true,
        note,
    }
}

fn ntfs_metadata(result: &ScanResult) -> Line {
    let (bytes, certainty, note) = match (&result.ntfs, result.volume.ntfs) {
        (Some(ntfs), _) => (
            Some(ntfs.metadata_allocated),
            Certainty::Measured,
            "$MFT and the other NTFS system files",
        ),
        (None, Some(false)) => (
            None,
            Certainty::Unidentified,
            "not NTFS; the overhead of this file system is unknown",
        ),
        (None, _) => (
            None,
            Certainty::Unidentified,
            "only an MFT scan, which needs administrator rights, can measure this",
        ),
    };
    Line {
        kind: LineKind::NtfsMetadata,
        bytes,
        certainty,
        counted: bytes.is_some(),
        note: note.to_string(),
    }
}

fn access_denied(result: &ScanResult, folders: u64) -> Line {
    let (bytes, certainty, note) = if folders > 0 {
        (
            None,
            Certainty::Unidentified,
            format!("{folders} folders could not be read; their size is unknown"),
        )
    } else if result.ntfs.is_some() {
        (
            Some(0),
            Certainty::Measured,
            "an MFT scan does not depend on folder permissions".to_string(),
        )
    } else if result.stats.cancelled {
        (
            None,
            Certainty::Unidentified,
            "the scan was cancelled before every folder was tried".to_string(),
        )
    } else {
        (
            Some(0),
            Certainty::Measured,
            "no folder was refused".to_string(),
        )
    };
    Line {
        kind: LineKind::AccessDenied,
        bytes,
        certainty,
        counted: bytes.is_some(),
        note,
    }
}

/// Shadow storage consists of ordinary files in `System Volume Information`. A scan that
/// saw that folder has them in its total already, so they must not be subtracted again:
/// the line then only tells how much of the scanned files they are. An MFT scan always
/// sees them. The walker normally is refused there, and only when that refusal is on
/// record is the storage counted here.
fn shadow_copies(result: &ScanResult, facts: &VolumeUsage) -> Line {
    let mut line = Line {
        kind: LineKind::ShadowCopies,
        bytes: None,
        certainty: Certainty::Unidentified,
        counted: false,
        note: String::new(),
    };
    match &facts.shadow {
        Err(reason) => line.note.clone_from(reason),
        // Other volumes may in turn keep theirs here, which was not asked about.
        Ok(storage) if !storage.on_same_volume => {
            line.note = "this drive keeps its shadow copies on another volume".to_string();
        }
        Ok(storage) => {
            // All of the allocated space is missing from the free space, used or not.
            line.bytes = Some(storage.allocated);
            line.certainty = Certainty::Estimated;
            line.counted = result.ntfs.is_none() && shadow_folder_refused(result, facts.drive);
            line.note = if line.counted {
                "allocated storage, as rounded by vssadmin".to_string()
            } else {
                "allocated storage, as rounded by vssadmin; already part of the scanned files"
                    .to_string()
            };
        }
    }
    line
}

fn shadow_folder_refused(result: &ScanResult, drive: DriveLetter) -> bool {
    let folder = format!("{}{SHADOW_FOLDER}", drive.root().display());
    result.skipped.iter().any(|skipped| {
        plain_path(&skipped.path)
            .to_str()
            .is_some_and(|path| path.eq_ignore_ascii_case(&folder))
    })
}

fn other(result: &ScanResult, unexplained: i64) -> Line {
    let bytes = u64::try_from(unexplained).ok();
    let mut note = if bytes.is_some() {
        "used space that no other line explains".to_string()
    } else {
        "the other lines add up to more than the used space".to_string()
    };
    let failed = result.skipped.iter().filter(|s| !s.access_denied).count();
    if failed > 0 {
        note.push_str(&format!(
            "; {failed} folders could not be read for other reasons than access rights"
        ));
    }
    if result.stats.entry_errors > 0 {
        note.push_str(&format!(
            "; {} entries could not be read",
            result.stats.entry_errors
        ));
    }
    Line {
        kind: LineKind::Other,
        bytes,
        certainty: Certainty::Unidentified,
        counted: false,
        note,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use hawk_model::{NewNode, NodeFlags, NodeKind, Tree, names};

    use super::*;
    use crate::estimate::{ClusterSource, VolumeFacts};
    use crate::{NtfsSummary, ScanStats, Skipped};

    fn drive() -> DriveLetter {
        DriveLetter::parse("C:").expect("valid drive")
    }

    /// A walker scan of `root` that found one file of `allocated` bytes.
    fn walked(root: &str, allocated: u64) -> ScanResult {
        let mut tree = Tree::new(&names::wide(root));
        let name = names::wide("file");
        let file = NewNode {
            name: &name,
            kind: NodeKind::File,
            flags: NodeFlags::default(),
            logical: allocated,
            allocated,
            modified: 0,
            created: 0,
            attributes: 0,
        };
        let root_node = tree.root();
        tree.add_child(root_node, &file).expect("node fits");
        ScanResult {
            tree,
            root_path: PathBuf::from(root),
            skipped: Vec::new(),
            volume: VolumeFacts {
                cluster_size: 4096,
                cluster_source: ClusterSource::Assumed,
                ntfs: Some(true),
                file_record_size: 1024,
            },
            stats: ScanStats::default(),
            estimated: true,
            ntfs: None,
            fallback: None,
        }
    }

    /// An MFT scan of `C:\` with `metadata` bytes of NTFS metadata.
    fn mft(allocated: u64, metadata: u64) -> ScanResult {
        let mut result = walked(r"C:\", allocated);
        result.estimated = false;
        result.ntfs = Some(NtfsSummary {
            mft_allocated: metadata / 2,
            metadata_allocated: metadata,
            records_total: 10,
            records_in_use: 5,
            bad_records: 0,
            orphans: 0,
            hard_links_deduplicated: 0,
            free_clusters: None,
            cluster_size: 4096,
            total_bytes: 1000,
        });
        result
    }

    fn skip(result: &mut ScanResult, path: &str, access_denied: bool) {
        result.skipped.push(Skipped {
            path: PathBuf::from(path),
            reason: String::new(),
            access_denied,
        });
    }

    /// 1000 bytes with 400 free, so 600 used, and 50 bytes of shadow storage.
    fn usage() -> VolumeUsage {
        VolumeUsage {
            drive: drive(),
            capacity: 1000,
            free: 400,
            shadow: Ok(ShadowStorage {
                used: 30,
                allocated: 50,
                maximum: None,
                on_same_volume: true,
            }),
        }
    }

    fn part(parts: &Reconciliation, kind: LineKind) -> (Option<u64>, Certainty, bool) {
        let line = parts.line(kind).expect("every kind has a line");
        (line.bytes, line.certainty, line.counted)
    }

    #[test]
    fn an_mft_scan_measures_and_counts_shadow_storage_once() {
        let parts = reconcile(&mft(450, 100), &usage()).expect("a drive");
        assert_eq!((parts.capacity, parts.free, parts.used), (1000, 400, 600));
        let measured = |bytes| (Some(bytes), Certainty::Measured, true);
        assert_eq!(part(&parts, LineKind::ScannedFiles), measured(450));
        assert_eq!(part(&parts, LineKind::NtfsMetadata), measured(100));
        assert_eq!(part(&parts, LineKind::AccessDenied), measured(0));
        assert_eq!(
            part(&parts, LineKind::ShadowCopies),
            (Some(50), Certainty::Estimated, false)
        );
        assert_eq!(
            part(&parts, LineKind::Other),
            (Some(50), Certainty::Unidentified, false)
        );
        assert_eq!(parts.unexplained, 50);
    }

    #[test]
    fn a_walk_that_was_refused_the_shadow_folder_counts_it() {
        let mut result = walked(r"C:\", 450);
        skip(&mut result, r"C:\system volume information", true);
        skip(&mut result, r"C:\Users\other", true);
        skip(&mut result, r"C:\broken", false);
        let parts = reconcile(&result, &usage()).expect("a drive");
        assert_eq!(
            part(&parts, LineKind::ScannedFiles),
            (Some(450), Certainty::Estimated, true)
        );
        let unknown = (None, Certainty::Unidentified, false);
        assert_eq!(part(&parts, LineKind::NtfsMetadata), unknown);
        assert_eq!(part(&parts, LineKind::AccessDenied), unknown);
        assert_eq!(parts.denied_folders, 2);
        assert_eq!(
            part(&parts, LineKind::ShadowCopies),
            (Some(50), Certainty::Estimated, true)
        );
        assert_eq!(parts.unexplained, 100);
        let note = &parts.line(LineKind::Other).expect("present").note;
        assert!(note.contains("1 folders"), "{note}");
    }

    #[test]
    fn a_walk_that_read_the_shadow_folder_does_not_count_it_again() {
        let parts = reconcile(&walked(r"C:\", 450), &usage()).expect("a drive");
        assert!(!part(&parts, LineKind::ShadowCopies).2);
        assert_eq!(parts.unexplained, 150);
    }

    #[test]
    fn unknown_shadow_storage_is_never_zero() {
        let mut result = walked(r"C:\", 450);
        skip(&mut result, r"C:\System Volume Information", true);
        let mut elsewhere = usage();
        if let Ok(storage) = &mut elsewhere.shadow {
            storage.on_same_volume = false;
        }
        let mut failed = usage();
        failed.shadow = Err("no rights".to_string());
        for facts in [elsewhere, failed] {
            let parts = reconcile(&result, &facts).expect("a drive");
            assert_eq!(
                part(&parts, LineKind::ShadowCopies),
                (None, Certainty::Unidentified, false)
            );
            assert_eq!(parts.unexplained, 150);
        }
    }

    #[test]
    fn a_negative_remainder_is_reported() {
        let parts = reconcile(&walked(r"C:\", 700), &usage()).expect("a drive");
        assert_eq!(parts.unexplained, -100);
        assert_eq!(
            part(&parts, LineKind::Other),
            (None, Certainty::Unidentified, false)
        );
    }

    #[test]
    fn a_cancelled_scan_is_not_measured() {
        let mut result = walked(r"C:\", 1);
        result.stats.cancelled = true;
        let parts = reconcile(&result, &usage()).expect("a drive");
        assert_eq!(part(&parts, LineKind::AccessDenied).0, None);

        let mut result = mft(1, 1);
        result.stats.cancelled = true;
        let parts = reconcile(&result, &usage()).expect("a drive");
        assert_eq!(part(&parts, LineKind::ScannedFiles).1, Certainty::Estimated);
    }

    #[test]
    fn only_the_root_of_the_same_drive_can_be_reconciled() {
        for root in [r"C:\Users", r"D:\", "image.ntfs", r"\\server\share"] {
            assert_eq!(reconcile(&walked(root, 1), &usage()), None, "{root}");
        }
        assert!(matches!(
            VolumeUsage::query(Path::new(r"C:\Users")),
            Err(PlatformError::InvalidInput(_))
        ));
    }

    #[test]
    fn absurd_sizes_do_not_overflow() {
        let mut facts = usage();
        facts.capacity = u64::MAX;
        facts.free = 0;
        let parts = reconcile(&walked(r"C:\", 0), &facts).expect("a drive");
        assert_eq!(parts.unexplained, i64::MAX);
        facts.capacity = 0;
        facts.free = 1;
        let parts = reconcile(&walked(r"C:\", u64::MAX), &facts).expect("a drive");
        assert_eq!((parts.used, parts.unexplained), (0, i64::MIN));
    }
}
