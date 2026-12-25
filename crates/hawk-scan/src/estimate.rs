//! Estimating allocated sizes for the directory walker (KICKOFF section 6).
//!
//! The standard library does not expose the allocated size of a file, so ordinary files
//! are rounded up to whole clusters and very small files on NTFS are taken to be stored
//! inside their file record.

use std::collections::VecDeque;
use std::fmt;
use std::path::Path;

use hawk_model::NodeFlags;
use hawk_platform::fs::{EntryInfo, attr};

use crate::ntfs::boot::{BootSector, FsKind, detect_filesystem};
use crate::source::DirSource;

/// Cluster size used when nothing better is known.
const ASSUMED_CLUSTER_SIZE: u64 = 4096;
/// File record size of nearly every NTFS volume.
const DEFAULT_FILE_RECORD_SIZE: u64 = 1024;

/// Smallest file the cluster size probe looks at.
const PROBE_MIN_FILE: u64 = 64 * 1024;
/// Files with a usable answer after which the probe stops.
const PROBE_SAMPLES: usize = 8;
/// Most allocation queries the probe makes.
const PROBE_MAX_QUERIES: usize = 32;
/// Most folders the probe lists.
const PROBE_MAX_DIRS: usize = 64;
const MIN_CLUSTER_SIZE: u64 = 512;
const MAX_CLUSTER_SIZE: u64 = 2 * 1024 * 1024;

/// Attributes of a file whose contents are not on this computer.
pub(crate) const ONLINE_ONLY_ATTRIBUTES: u32 =
    attr::OFFLINE | attr::RECALL_ON_OPEN | attr::RECALL_ON_DATA_ACCESS;

/// How the cluster size was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterSource {
    /// Read from the boot sector.
    BootSector,
    /// Derived from the allocated sizes of some files.
    Inferred,
    /// Assumed to be 4096 bytes.
    Assumed,
}

impl fmt::Display for ClusterSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::BootSector => "boot sector",
            Self::Inferred => "inferred",
            Self::Assumed => "assumed",
        })
    }
}

/// What is known about the volume being scanned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeFacts {
    /// Cluster size in bytes.
    pub cluster_size: u64,
    pub cluster_source: ClusterSource,
    /// Whether the file system is NTFS; `None` if unknown.
    pub ntfs: Option<bool>,
    /// Size of one MFT file record in bytes. Meaningful on NTFS only.
    pub file_record_size: u64,
}

impl VolumeFacts {
    /// The facts of several volumes as one: only what they agree on. A cluster size they
    /// do not share is replaced by the largest one, marked as assumed.
    pub(crate) fn merge(self, other: Self) -> Self {
        let same_cluster =
            self.cluster_size == other.cluster_size && self.cluster_source == other.cluster_source;
        Self {
            cluster_size: self.cluster_size.max(other.cluster_size),
            cluster_source: if same_cluster {
                self.cluster_source
            } else {
                ClusterSource::Assumed
            },
            ntfs: self.ntfs.filter(|_| self.ntfs == other.ntfs),
            file_record_size: self.file_record_size.max(other.file_record_size),
        }
    }
}

/// Finds the volume facts for a scan of `path`. Looking at sample files ends early once
/// `stop` returns true.
pub fn volume_facts(path: &Path, source: &dyn DirSource, stop: &dyn Fn() -> bool) -> VolumeFacts {
    let mut ntfs = None;
    if let Some(boot) = source.boot_region(path) {
        match BootSector::parse(&boot) {
            Ok(sector) => {
                return VolumeFacts {
                    cluster_size: sector.bytes_per_cluster,
                    cluster_source: ClusterSource::BootSector,
                    ntfs: Some(true),
                    file_record_size: u64::from(sector.bytes_per_file_record),
                };
            }
            Err(_) => {
                if !matches!(detect_filesystem(&boot), FsKind::Ntfs | FsKind::Unknown) {
                    ntfs = Some(false);
                }
            }
        }
    }
    if ntfs.is_none() {
        ntfs = source
            .file_system(path)
            .map(|name| name.eq_ignore_ascii_case("NTFS"));
    }
    let (cluster_size, cluster_source) = match infer_cluster_size(path, source, stop) {
        Some(size) => (size, ClusterSource::Inferred),
        None => (ASSUMED_CLUSTER_SIZE, ClusterSource::Assumed),
    };
    VolumeFacts {
        cluster_size,
        cluster_source,
        ntfs,
        file_record_size: DEFAULT_FILE_RECORD_SIZE,
    }
}

/// The greatest common divisor of the allocated sizes of a few ordinary files, found by
/// a small breadth-first search below `root`.
fn infer_cluster_size(root: &Path, source: &dyn DirSource, stop: &dyn Fn() -> bool) -> Option<u64> {
    let special = attr::SPARSE_FILE | attr::COMPRESSED | attr::REPARSE_POINT;
    let mut queue = VecDeque::from([root.to_path_buf()]);
    let mut listed = 0;
    let mut queries = 0;
    let mut samples = 0;
    let mut divisor = 0;
    while listed < PROBE_MAX_DIRS && samples < PROBE_SAMPLES && queries < PROBE_MAX_QUERIES {
        let Some(dir) = queue.pop_front() else { break };
        listed += 1;
        let mut listing = match source.list_until(&dir, stop) {
            Ok(Some(listing)) => listing,
            Ok(None) => return None,
            Err(_) => continue,
        };
        listing.entries.sort_by(|a, b| a.name.cmp(&b.name));
        for entry in listing.entries {
            if entry.is_link || entry.attributes & attr::REPARSE_POINT != 0 {
                continue;
            }
            if entry.is_dir {
                if queue.len() < PROBE_MAX_DIRS {
                    queue.push_back(dir.join(&entry.name));
                }
                continue;
            }
            if entry.size < PROBE_MIN_FILE
                || entry.attributes & (special | ONLINE_ONLY_ATTRIBUTES) != 0
                || samples >= PROBE_SAMPLES
                || queries >= PROBE_MAX_QUERIES
            {
                continue;
            }
            // One query can take tens of milliseconds.
            if stop() {
                return None;
            }
            queries += 1;
            if let Some(size) = source.allocation_size(&dir.join(&entry.name))
                && size > 0
            {
                divisor = gcd(divisor, size);
                samples += 1;
            }
        }
    }
    // Cluster sizes are powers of two, so only that part of the divisor can be one.
    let power = 1_u64.checked_shl(divisor.trailing_zeros())?;
    (power >= MIN_CLUSTER_SIZE).then(|| power.min(MAX_CLUSTER_SIZE))
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The estimated size of one entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sized {
    /// Estimated allocated bytes.
    pub allocated: u64,
    pub flags: NodeFlags,
    /// The exact size should be queried; `allocated` is only the fallback.
    pub needs_exact: bool,
}

/// Estimates the allocated size of an entry from its metadata alone.
pub fn estimate(entry: &EntryInfo, facts: &VolumeFacts) -> Sized {
    let attributes = entry.attributes;
    let mut sized = Sized {
        allocated: 0,
        flags: NodeFlags::default(),
        needs_exact: false,
    };
    let reparse = attributes & attr::REPARSE_POINT != 0;
    if entry.is_link {
        sized.flags = NodeFlags::LINK;
        return sized;
    }
    if reparse {
        sized.flags = NodeFlags::REPARSE_OTHER;
    }
    if entry.is_dir {
        return sized;
    }
    if attributes & attr::SPARSE_FILE != 0 {
        sized.flags = sized.flags.union(NodeFlags::SPARSE);
    }
    if attributes & attr::COMPRESSED != 0 {
        sized.flags = sized.flags.union(NodeFlags::COMPRESSED);
    }
    if attributes & ONLINE_ONLY_ATTRIBUTES != 0 {
        sized.flags = sized.flags.union(NodeFlags::ONLINE_ONLY);
        return sized;
    }
    if attributes & (attr::SPARSE_FILE | attr::COMPRESSED) != 0 {
        sized.needs_exact = true;
    } else if entry.size == 0 {
        return sized;
    } else if facts.ntfs == Some(true) && is_resident(entry, facts.file_record_size) {
        sized.flags = sized
            .flags
            .union(NodeFlags::RESIDENT_GUESS)
            .union(NodeFlags::ESTIMATED);
        return sized;
    }
    sized.allocated = round_up(entry.size, facts.cluster_size);
    sized.flags = sized.flags.union(NodeFlags::ESTIMATED);
    sized
}

/// `size` rounded up to whole clusters; `size` itself if that cannot be computed.
fn round_up(size: u64, cluster: u64) -> u64 {
    size.checked_next_multiple_of(cluster.max(1))
        .unwrap_or(size)
}

/// Whether the file's data surely fits in its file record.
fn is_resident(entry: &EntryInfo, record_size: u64) -> bool {
    let name = hawk_platform::fs::name_to_wide(&entry.name);
    resident_capacity(&name, record_size).is_some_and(|capacity| entry.size <= capacity)
}

/// Bytes of data that fit in a file record beside the other attributes a file normally
/// has, from the published NTFS record layout. Deliberately on the low side.
fn resident_capacity(name: &[u16], record_size: u64) -> Option<u64> {
    const RECORD_HEADER: u64 = 56;
    const STANDARD_INFORMATION: u64 = 96;
    const ATTRIBUTE_HEADER: u64 = 24;
    const FILE_NAME_FIXED: u64 = 66;
    /// A `$FILE_NAME` attribute holding the longest 8.3 name.
    const SHORT_NAME: u64 = 112;
    const END_MARKER: u64 = 8;

    let name_bytes = u64::try_from(name.len()).ok()?.checked_mul(2)?;
    let file_name = (ATTRIBUTE_HEADER + FILE_NAME_FIXED)
        .checked_add(name_bytes)?
        .checked_next_multiple_of(8)?;
    let second_name = if is_short_name(name) { 0 } else { SHORT_NAME };
    record_size
        .checked_sub(RECORD_HEADER + STANDARD_INFORMATION)?
        .checked_sub(file_name)?
        .checked_sub(second_name + ATTRIBUTE_HEADER + END_MARKER)
}

/// Whether a name already has the 8.3 form, so that NTFS stores no second name.
fn is_short_name(name: &[u16]) -> bool {
    let allowed = |unit: &u16| {
        u8::try_from(*unit)
            .is_ok_and(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'()-@^_`{}~".contains(&byte))
    };
    let mut parts = name.split(|&unit| unit == u16::from(b'.'));
    let base = parts.next().unwrap_or_default();
    let extension = parts.next();
    parts.next().is_none()
        && (1..=8).contains(&base.len())
        && base.iter().all(allowed)
        && extension.is_none_or(|ext| (1..=3).contains(&ext.len()) && ext.iter().all(allowed))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn file(name: &str, size: u64, attributes: u32) -> EntryInfo {
        EntryInfo {
            name: OsString::from(name),
            attributes,
            size,
            modified: 0,
            created: 0,
            is_dir: false,
            is_link: false,
        }
    }

    fn ntfs(cluster_size: u64) -> VolumeFacts {
        VolumeFacts {
            cluster_size,
            cluster_source: ClusterSource::Assumed,
            ntfs: Some(true),
            file_record_size: 1024,
        }
    }

    #[test]
    fn small_files_on_ntfs_are_resident() {
        // 1024 - 56 - 96 - 120 (12 characters) - 112 (8.3 name) - 24 - 8.
        let long = "long-name.db";
        let sized = estimate(&file("longname9.db", 608, 0), &ntfs(4096));
        assert_eq!(sized.allocated, 0);
        assert!(sized.flags.contains(NodeFlags::RESIDENT_GUESS));
        assert!(sized.flags.contains(NodeFlags::ESTIMATED));
        assert_eq!(long.len(), 12);
        assert_eq!(estimate(&file(long, 609, 0), &ntfs(4096)).allocated, 4096);
        // An 8.3 name needs no second $FILE_NAME: 1024 - 56 - 96 - 104 - 24 - 8.
        assert_eq!(estimate(&file("a.txt", 736, 0), &ntfs(4096)).allocated, 0);
        assert_eq!(
            estimate(&file("a.txt", 737, 0), &ntfs(4096)).allocated,
            4096
        );
    }

    #[test]
    fn other_files_round_up_to_clusters() {
        let mut facts = ntfs(4096);
        facts.ntfs = None;
        assert_eq!(estimate(&file("a", 1, 0), &facts).allocated, 4096);
        assert_eq!(estimate(&file("a", 4096, 0), &facts).allocated, 4096);
        assert_eq!(estimate(&file("a", 4097, 0), &facts).allocated, 8192);
        let empty = estimate(&file("a", 0, 0), &facts);
        assert_eq!((empty.allocated, empty.flags), (0, NodeFlags::default()));
        assert_eq!(
            estimate(&file("a", u64::MAX, 0), &facts).allocated,
            u64::MAX
        );
    }

    #[test]
    fn special_attributes() {
        let facts = ntfs(4096);
        for attribute in [
            attr::OFFLINE,
            attr::RECALL_ON_OPEN,
            attr::RECALL_ON_DATA_ACCESS,
        ] {
            let sized = estimate(&file("a", 1 << 30, attribute | attr::SPARSE_FILE), &facts);
            assert_eq!(sized.allocated, 0);
            assert!(!sized.needs_exact);
            assert!(sized.flags.contains(NodeFlags::ONLINE_ONLY));
        }
        for attribute in [attr::SPARSE_FILE, attr::COMPRESSED] {
            let sized = estimate(&file("a", 10, attribute), &facts);
            assert!(sized.needs_exact);
            assert_eq!(sized.allocated, 4096);
        }
        let mut link = file("a", 10, attr::REPARSE_POINT);
        link.is_link = true;
        let sized = estimate(&link, &facts);
        assert_eq!((sized.allocated, sized.flags), (0, NodeFlags::LINK));
    }

    #[test]
    fn merged_facts_hold_only_what_the_volumes_share() {
        let small = ntfs(4096);
        assert_eq!(small.merge(small), small);
        let large = VolumeFacts {
            cluster_size: 65_536,
            cluster_source: ClusterSource::BootSector,
            ntfs: None,
            file_record_size: 1024,
        };
        let merged = small.merge(large);
        assert_eq!(merged, large.merge(small));
        assert_eq!(merged.cluster_size, 65_536);
        assert_eq!(merged.cluster_source, ClusterSource::Assumed);
        assert_eq!(merged.ntfs, None);
    }

    #[test]
    fn divides() {
        assert_eq!(gcd(0, 8), 8);
        assert_eq!(gcd(12_288, 8192), 4096);
    }
}
