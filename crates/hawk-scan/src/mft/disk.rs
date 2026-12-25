//! Reading the volume: its geometry and streams whose clusters are scattered over it.

use std::collections::BTreeMap;
use std::sync::Arc;

use hawk_platform::volume::{Volume, check_aligned};

use crate::bytes::slice_at;
use crate::ntfs::attr::{
    self, AttrListEntry, Attribute, AttributeBody, FileRef, parse_attribute_list,
};
use crate::ntfs::boot::BootSector;
use crate::ntfs::record::{apply_fixups, attributes, parse_header};
use crate::ntfs::runlist::Run;

/// Largest attribute list value NTFS allows.
const MAX_LIST_BYTES: u64 = 256 * 1024;

/// What is being scanned.
pub(super) enum Disk {
    /// A volume or an image file.
    Volume(Volume),
    /// An image held in memory.
    Memory(Arc<[u8]>),
}

impl Disk {
    pub(super) fn boot_region(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::Volume(volume) => volume
                .read_boot_region()
                .map_err(|error| format!("cannot read the boot sector: {error}")),
            Self::Memory(image) => Ok(image.iter().copied().take(4096).collect()),
        }
    }

    fn read(&self, offset: u64, len: usize, sector: u32) -> Result<Vec<u8>, String> {
        let result = match self {
            Self::Volume(volume) => volume.read_exact_at(offset, len, sector),
            Self::Memory(image) => check_aligned(offset, len, sector).and_then(|()| {
                usize::try_from(offset)
                    .ok()
                    .and_then(|offset| slice_at(image, offset, len))
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into())
            }),
        };
        result.map_err(|error| format!("cannot read {len} bytes at offset {offset}: {error}"))
    }
}

/// The sizes needed to find and parse records.
#[derive(Debug, Clone, Copy)]
pub(super) struct Geometry {
    /// Sector size in bytes, a power of two.
    pub sector: u32,
    /// Cluster size in bytes: a power of two, a multiple of the sector size, at most 2 MiB.
    pub cluster: u64,
    /// File record size in bytes, a power of two from 512 to 64 KiB.
    pub record: usize,
    pub total_clusters: u64,
}

impl Geometry {
    pub(super) fn new(boot: &BootSector) -> Option<Self> {
        Some(Self {
            sector: boot.bytes_per_sector,
            cluster: boot.bytes_per_cluster,
            record: usize::try_from(boot.bytes_per_file_record).ok()?,
            total_clusters: boot.total_clusters(),
        })
    }
}

/// Consecutive clusters of a stream that are also consecutive on the volume.
#[derive(Debug, Clone, Copy)]
struct Extent {
    /// Position in the stream, in clusters.
    vcn: u64,
    lcn: u64,
    /// Never 0.
    clusters: u64,
}

/// Where the clusters of a stream are, without gaps from the start of the stream.
#[derive(Debug, Default)]
pub(super) struct ClusterMap {
    extents: Vec<Extent>,
    clusters: u64,
}

impl ClusterMap {
    /// Continues the stream with the runs of one more attribute.
    fn append(&mut self, runs: &[Run], geometry: &Geometry) -> Result<(), String> {
        for run in runs {
            let lcn = run.lcn.ok_or("the stream has a hole")?;
            lcn.checked_add(run.clusters)
                .filter(|&end| end <= geometry.total_clusters)
                .ok_or("a run is outside the volume")?;
            self.extents.push(Extent {
                vcn: self.clusters,
                lcn,
                clusters: run.clusters,
            });
            self.clusters = self
                .clusters
                .checked_add(run.clusters)
                .ok_or("the stream is too long")?;
        }
        Ok(())
    }

    pub(super) fn bytes(&self, geometry: &Geometry) -> u64 {
        self.clusters.saturating_mul(geometry.cluster)
    }

    /// Whether no cluster occurs twice. It also bounds the length of the stream by the
    /// size of the volume.
    fn is_disjoint(&self) -> bool {
        let mut spans: Vec<(u64, u64)> = self
            .extents
            .iter()
            .map(|extent| (extent.lcn, extent.lcn.saturating_add(extent.clusters)))
            .collect();
        spans.sort_unstable();
        spans
            .iter()
            .zip(spans.iter().skip(1))
            .all(|(a, b)| a.1 <= b.0)
    }

    /// Reads `len` bytes at `offset` of the stream, whole clusters at a time.
    pub(super) fn read(
        &self,
        disk: &Disk,
        geometry: &Geometry,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, String> {
        let too_far = || "a read runs past the end of the stream".to_string();
        let end = u64::try_from(len)
            .ok()
            .and_then(|len| offset.checked_add(len))
            .ok_or_else(too_far)?;
        let first = offset / geometry.cluster;
        let last = end.div_ceil(geometry.cluster);
        if last > self.clusters {
            return Err(too_far());
        }
        let mut bytes = Vec::new();
        let mut vcn = first;
        while vcn < last {
            // The extent holding `vcn` is the last one that starts at or before it.
            let after = self.extents.partition_point(|extent| extent.vcn <= vcn);
            let extent = after
                .checked_sub(1)
                .and_then(|index| self.extents.get(index))
                .ok_or_else(too_far)?;
            let skip = vcn - extent.vcn;
            let count = extent.clusters.saturating_sub(skip).min(last - vcn);
            if count == 0 {
                return Err(too_far());
            }
            let position = extent
                .lcn
                .checked_add(skip)
                .and_then(|lcn| lcn.checked_mul(geometry.cluster));
            let wanted = count
                .checked_mul(geometry.cluster)
                .and_then(|bytes| usize::try_from(bytes).ok());
            let (Some(position), Some(wanted)) = (position, wanted) else {
                return Err(too_far());
            };
            let part = disk.read(position, wanted, geometry.sector)?;
            if bytes.is_empty() {
                bytes = part;
            } else {
                bytes.extend_from_slice(&part);
            }
            vcn += count;
        }
        if let Ok(skip) = usize::try_from(offset - first * geometry.cluster)
            && skip > 0
        {
            bytes.drain(..skip.min(bytes.len()));
        }
        bytes.truncate(len);
        Ok(bytes)
    }
}

/// The unnamed data of a non-resident file.
#[derive(Debug)]
pub(super) struct Stream {
    pub map: ClusterMap,
    /// Bytes with defined contents, all of them covered by `map`.
    pub len: u64,
}

/// Finds `$MFT` through its own first record, or through the copy of that record in
/// `$MFTMirr` if the original is damaged.
pub(super) fn open_mft(
    disk: &Disk,
    geometry: &Geometry,
    boot: &BootSector,
) -> Result<Stream, String> {
    open_mft_at(disk, geometry, boot.mft_lcn).or_else(|error| {
        open_mft_at(disk, geometry, boot.mft_mirror_lcn)
            .map_err(|_| format!("cannot locate $MFT: {error}"))
    })
}

fn open_mft_at(disk: &Disk, geometry: &Geometry, lcn: u64) -> Result<Stream, String> {
    let record_bytes = geometry.record as u64;
    let start = Run {
        lcn: Some(lcn),
        clusters: record_bytes.div_ceil(geometry.cluster),
    };
    let mut head = ClusterMap::default();
    head.append(&[start], geometry)?;
    let record = read_record(disk, geometry, &head, 0)?;
    data_stream(disk, geometry, None, 0, &record)
}

/// Reads one file record of the MFT and applies its fixups.
pub(super) fn read_record(
    disk: &Disk,
    geometry: &Geometry,
    mft: &ClusterMap,
    number: u64,
) -> Result<Vec<u8>, String> {
    let offset = number
        .checked_mul(geometry.record as u64)
        .ok_or_else(|| format!("there is no record {number}"))?;
    let mut record = mft.read(disk, geometry, offset, geometry.record)?;
    apply_fixups(&mut record, geometry.sector)
        .map_err(|error| format!("record {number}: {error}"))?;
    Ok(record)
}

/// The unnamed, non-resident `$DATA` attributes of a record.
fn main_data(record: &[u8]) -> Result<Vec<Attribute<'_>>, String> {
    let mut found = Vec::new();
    for attribute in attributes(record).map_err(|error| error.to_string())? {
        let attribute = attribute.map_err(|error| error.to_string())?;
        if attribute.type_code == attr::DATA
            && attribute.name.is_empty()
            && matches!(attribute.body, AttributeBody::NonResident { .. })
        {
            found.push(attribute);
        }
    }
    Ok(found)
}

/// The entries of a record's `$ATTRIBUTE_LIST`, wherever its value is stored.
fn attribute_list(
    disk: &Disk,
    geometry: &Geometry,
    record: &[u8],
) -> Result<Vec<AttrListEntry>, String> {
    for attribute in attributes(record).map_err(|error| error.to_string())? {
        let attribute = attribute.map_err(|error| error.to_string())?;
        if attribute.type_code != attr::ATTRIBUTE_LIST {
            continue;
        }
        let stored;
        let value = match attribute.body {
            AttributeBody::Resident { value } => value,
            AttributeBody::NonResident { real, .. } => {
                let len = usize::try_from(real.min(MAX_LIST_BYTES + 1))
                    .ok()
                    .filter(|_| real <= MAX_LIST_BYTES)
                    .ok_or("the attribute list is too long")?;
                let mut map = ClusterMap::default();
                map.append(&runs_of(&attribute)?, geometry)?;
                stored = map.read(disk, geometry, 0, len)?;
                stored.as_slice()
            }
        };
        return parse_attribute_list(value).map_err(|error| error.to_string());
    }
    Ok(Vec::new())
}

fn runs_of(attribute: &Attribute<'_>) -> Result<Vec<Run>, String> {
    match attribute.runs() {
        Some(runs) => runs.map_err(|error| error.to_string()),
        None => Ok(Vec::new()),
    }
}

/// Locates the unnamed data of file `number`, whose repaired base record is `record`.
///
/// `mft` is where to read extension records. `None` means that the file is `$MFT` itself:
/// each extension record then has to lie in the part located so far.
pub(super) fn data_stream(
    disk: &Disk,
    geometry: &Geometry,
    mft: Option<&ClusterMap>,
    number: u64,
    record: &[u8],
) -> Result<Stream, String> {
    let header = parse_header(record).map_err(|error| error.to_string())?;
    if !header.in_use || header.base_record.is_some() {
        return Err(format!("record {number} is not a base record in use"));
    }
    let base = FileRef {
        record: number,
        sequence: header.sequence,
    };
    let listed = attribute_list(disk, geometry, record)?;

    // Extents known but not reached yet, by their first cluster in the stream.
    let mut pieces: BTreeMap<u64, Vec<Run>> = BTreeMap::new();
    let mut len = None;
    let mut collect = |pieces: &mut BTreeMap<u64, Vec<Run>>, record: &[u8]| {
        for attribute in main_data(record)? {
            if let AttributeBody::NonResident {
                first_vcn,
                real,
                initialized,
                ..
            } = attribute.body
            {
                if first_vcn == 0 {
                    len = Some(real.min(initialized));
                }
                pieces.insert(first_vcn, runs_of(&attribute)?);
            }
        }
        Ok::<(), String>(())
    };
    collect(&mut pieces, record)?;

    let mut map = ClusterMap::default();
    // Every round but the last makes the stream longer. The number of rounds is bounded
    // by the entries of the list and the attributes of a record.
    loop {
        let next = map.clusters;
        if !pieces.contains_key(&next) {
            let Some(entry) = listed.iter().find(|entry| {
                entry.type_code == attr::DATA
                    && entry.name.is_empty()
                    && entry.first_vcn == next
                    && entry.record.record != number
            }) else {
                break;
            };
            let at = entry.record.record;
            let extension = read_record(disk, geometry, mft.unwrap_or(&map), at)?;
            let header = parse_header(&extension).map_err(|error| error.to_string())?;
            if !header.in_use
                || header.sequence != entry.record.sequence
                || header.base_record != Some(base)
            {
                return Err(format!("record {at} does not extend record {number}"));
            }
            collect(&mut pieces, &extension)?;
        }
        match pieces.remove(&next) {
            Some(runs) if !runs.is_empty() => map.append(&runs, geometry)?,
            _ => break,
        }
    }

    let len = len.ok_or_else(|| format!("record {number} has no non-resident data"))?;
    let covered = map.clusters.checked_mul(geometry.cluster);
    if covered.is_none_or(|covered| covered < len) {
        return Err(format!("the run list of record {number} is incomplete"));
    }
    if !map.is_disjoint() {
        return Err(format!("the runs of record {number} overlap"));
    }
    Ok(Stream { map, len })
}
