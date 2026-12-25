//! Boiling a chunk of the MFT down to what the tree needs.
//!
//! The parser threads turn every chunk into a [`Batch`]. All files of a scan are held in
//! this form until their folders are known, so it is compact: 48 bytes per file, 12 per
//! name, and one byte per character of names without characters above U+00FF (two bytes
//! per UTF-16 unit otherwise).

use hawk_model::NodeFlags;

use crate::bytes::{le_u16_at, le_u32_at};
use crate::mft::disk::Geometry;
use crate::ntfs::attr::{self, AttributeBody, FileName, FileRef, Namespace, StandardInfo};
use crate::ntfs::record::{RecordError, RecordHeader, apply_fixups, attributes, parse_header};
use crate::ntfs::runlist::allocated_clusters;

/// Set in the tag of reparse points that stand for another file: symbolic links,
/// junctions and the like. The standard library reports the same ones as links.
const TAG_NAME_SURROGATE: u32 = 0x2000_0000;
/// Files compressed by the Windows overlay filter, which hides the reparse point. The
/// data is in a named stream and the main stream is empty.
const TAG_WOF: u32 = 0x8000_0017;
/// Placeholders of cloud storage. The bits in the mask differ between providers.
const TAG_CLOUD: u32 = 0x9000_001A;
const TAG_CLOUD_MASK: u32 = 0xFFFF_0FFF;

/// Stands for a parent record number that no volume has.
const NO_RECORD: u32 = u32::MAX;

/// Facts about a file, as a set of bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Traits(u16);

impl Traits {
    pub const DIR: Self = Self(1);
    pub const LINK: Self = Self(1 << 1);
    pub const REPARSE_OTHER: Self = Self(1 << 2);
    pub const SPARSE: Self = Self(1 << 3);
    pub const COMPRESSED: Self = Self(1 << 4);
    /// A placeholder of cloud storage, whether or not its contents are here.
    pub const CLOUD: Self = Self(1 << 5);
    pub const WOF: Self = Self(1 << 6);
    /// The main stream is stored inside the record.
    pub const RESIDENT: Self = Self(1 << 7);
    /// Some of the names are in extension records.
    pub const MORE_NAMES: Self = Self(1 << 8);

    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// The model's flags for the traits it knows.
    pub fn node_flags(self) -> NodeFlags {
        [
            (Self::LINK, NodeFlags::LINK),
            (Self::REPARSE_OTHER, NodeFlags::REPARSE_OTHER),
            (Self::SPARSE, NodeFlags::SPARSE),
            (Self::COMPRESSED, NodeFlags::COMPRESSED),
        ]
        .into_iter()
        .filter(|&(own, _)| self.has(own))
        .fold(NodeFlags::default(), |flags, (_, flag)| flags.union(flag))
    }
}

/// One file or folder: a base record in use.
#[derive(Debug)]
pub(super) struct Entry {
    pub created: u64,
    pub modified: u64,
    /// Size of the main stream.
    pub logical: u64,
    /// Clusters of all attributes, in bytes.
    pub allocated: u64,
    /// As in `$STANDARD_INFORMATION`.
    pub attributes: u32,
    /// Index of the first name in [`Batch::names`].
    first_name: u32,
    name_count: u16,
    pub sequence: u16,
    /// Record number minus [`Batch::first_record`].
    pub offset: u16,
    pub traits: Traits,
}

/// One `$FILE_NAME`.
#[derive(Debug)]
struct PackedName {
    parent: u32,
    parent_sequence: u16,
    /// UTF-16 units.
    length: u8,
    kind: u8,
    /// Where its characters start in [`Batch::text`].
    offset: u32,
}

/// [`PackedName::kind`]: two bytes per unit instead of one.
const WIDE: u8 = 1;
/// [`PackedName::kind`]: an 8.3 name that accompanies a long one.
const DOS: u8 = 2;

/// A name with everything but its characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Parent {
    pub record: u32,
    pub sequence: u16,
    /// The name is only the 8.3 alias of another one.
    pub dos: bool,
}

impl Parent {
    pub(super) fn of(name: &FileName) -> Self {
        Self {
            record: u32::try_from(name.parent.record).unwrap_or(NO_RECORD),
            sequence: name.parent.sequence,
            dos: name.namespace == Namespace::Dos,
        }
    }
}

/// What the attributes of one record contribute to its file.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Part {
    pub standard: Option<StandardInfo>,
    /// The size of the main stream, if the record holds its beginning.
    pub logical: Option<u64>,
    pub allocated: u64,
    pub traits: Traits,
}

/// An extension record: more attributes of the file `base`.
#[derive(Debug)]
pub(super) struct Extension {
    pub base: FileRef,
    pub part: Part,
    pub names: Vec<FileName>,
}

/// The files of one chunk of the MFT.
#[derive(Debug, Default)]
pub(super) struct Batch {
    pub first_record: u64,
    pub records: u64,
    pub in_use: u64,
    /// Records in use, or claiming to be, that could not be parsed.
    pub bad: u64,
    /// In record order.
    pub entries: Vec<Entry>,
    names: Vec<PackedName>,
    text: Vec<u8>,
    pub extensions: Vec<Extension>,
}

impl Batch {
    /// The names of an entry of this batch. Pass the index to [`Batch::name`].
    pub(super) fn parents(&self, entry: &Entry) -> impl Iterator<Item = (usize, Parent)> {
        let start = entry.first_name as usize;
        self.names
            .iter()
            .enumerate()
            .skip(start)
            .take(usize::from(entry.name_count))
            .map(|(index, name)| {
                let parent = Parent {
                    record: name.parent,
                    sequence: name.parent_sequence,
                    dos: name.kind & DOS != 0,
                };
                (index, parent)
            })
    }

    /// Replaces `out` with the UTF-16 units of a name.
    pub(super) fn name(&self, index: usize, out: &mut Vec<u16>) {
        out.clear();
        let Some(name) = self.names.get(index) else {
            return;
        };
        let text = self.text.get(name.offset as usize..).unwrap_or_default();
        let length = usize::from(name.length);
        if name.kind & WIDE == 0 {
            out.extend(text.iter().take(length).map(|&byte| u16::from(byte)));
        } else {
            let units = text.as_chunks::<2>().0.iter().take(length);
            out.extend(units.map(|&unit| u16::from_le_bytes(unit)));
        }
    }

    /// The number of names and of bytes they take.
    pub(super) fn name_totals(&self) -> (usize, usize) {
        (self.names.len(), self.text.len())
    }

    fn push_name(&mut self, name: &FileName) {
        let parent = Parent::of(name);
        let mut kind = if parent.dos { DOS } else { 0 };
        // A batch covers at most a few megabytes, so offsets and lengths fit.
        let offset = u32::try_from(self.text.len()).unwrap_or(u32::MAX);
        if name.name.iter().all(|&unit| unit <= 0xFF) {
            self.text
                .extend(name.name.iter().map(|unit| unit.to_le_bytes()[0]));
        } else {
            kind |= WIDE;
            self.text
                .extend(name.name.iter().flat_map(|unit| unit.to_le_bytes()));
        }
        self.names.push(PackedName {
            parent: parent.record,
            parent_sequence: parent.sequence,
            length: u8::try_from(name.name.len()).unwrap_or(u8::MAX),
            kind,
            offset,
        });
    }

    fn push_entry(&mut self, offset: u16, sequence: u16, part: &Part, names: &[FileName]) {
        let first_name = u32::try_from(self.names.len()).unwrap_or(u32::MAX);
        for name in names {
            self.push_name(name);
        }
        self.entries.push(Entry {
            created: part.standard.map_or(0, |info| info.created),
            modified: part.standard.map_or(0, |info| info.modified),
            logical: part.logical.unwrap_or(0),
            allocated: part.allocated,
            attributes: part.standard.map_or(0, |info| info.attributes),
            first_name,
            name_count: u16::try_from(names.len()).unwrap_or(u16::MAX),
            sequence,
            offset,
            traits: part.traits,
        });
    }
}

/// Parses the records in `chunk`, which is changed by applying the fixups. The chunk may
/// hold at most 65536 records.
pub(super) fn parse_chunk(chunk: &mut [u8], first_record: u64, geometry: &Geometry) -> Batch {
    let mut batch = Batch {
        first_record,
        ..Batch::default()
    };
    let mut names = Vec::new();
    for (offset, record) in (0..=u16::MAX).zip(chunk.chunks_exact_mut(geometry.record)) {
        batch.records += 1;
        match le_u32_at(record, 0) {
            // Never written.
            Some(0) => continue,
            Some(signature) if signature == u32::from_le_bytes(*b"FILE") => {}
            _ => {
                batch.bad += 1;
                continue;
            }
        }
        // Offset 0x16: flags, bit 0 of which means "in use". No fixup changes them.
        if le_u16_at(record, 0x16).is_none_or(|flags| flags & 1 == 0) {
            continue;
        }
        batch.in_use += 1;
        names.clear();
        let Ok((header, mut part)) = parse_record(record, geometry, &mut names) else {
            batch.bad += 1;
            continue;
        };
        if let Some(base) = header.base_record {
            batch.extensions.push(Extension {
                base,
                part,
                names: std::mem::take(&mut names),
            });
        } else {
            if header.is_directory {
                part.traits.insert(Traits::DIR);
            }
            batch.push_entry(offset, header.sequence, &part, &names);
        }
    }
    batch.entries.shrink_to_fit();
    batch.names.shrink_to_fit();
    batch.text.shrink_to_fit();
    batch.extensions.shrink_to_fit();
    batch
}

/// Repairs a record and parses it.
fn parse_record(
    record: &mut [u8],
    geometry: &Geometry,
    names: &mut Vec<FileName>,
) -> Result<(RecordHeader, Part), RecordError> {
    apply_fixups(record, geometry.sector)?;
    Ok((parse_header(record)?, parse_part(record, geometry, names)?))
}

/// Adds up the attributes of a repaired record and appends its names to `names`.
///
/// Allocated sizes come from the runs, not from the sizes in the attribute headers: runs
/// leave out the holes of sparse and compressed streams (and of `$BadClus`, whose header
/// claims the whole volume), and each extent of a stream counts its own.
fn parse_part(
    record: &[u8],
    geometry: &Geometry,
    names: &mut Vec<FileName>,
) -> Result<Part, RecordError> {
    let mut part = Part::default();
    let mut clusters = 0u64;
    for attribute in attributes(record)? {
        let attribute = attribute?;
        let type_code = attribute.type_code;
        let bad = RecordError::BadAttributeValue { type_code };
        let resident = match attribute.body {
            AttributeBody::Resident { value } => Some(value),
            AttributeBody::NonResident { run_list, .. } => {
                let used = allocated_clusters(run_list, geometry.total_clusters);
                clusters = clusters
                    .checked_add(used.map_err(|_| bad)?)
                    .ok_or(RecordError::SizeOverflow)?;
                None
            }
        };
        match type_code {
            attr::STANDARD_INFORMATION => {
                let value = resident.ok_or(bad)?;
                part.standard = Some(attr::parse_standard_information(value).ok_or(bad)?);
            }
            attr::FILE_NAME => {
                let value = resident.ok_or(bad)?;
                names.push(attr::parse_file_name(value).ok_or(bad)?);
            }
            attr::DATA if attribute.name.is_empty() => {
                match attribute.body {
                    AttributeBody::Resident { value } => {
                        part.logical = Some(value.len() as u64);
                        part.traits.insert(Traits::RESIDENT);
                    }
                    AttributeBody::NonResident {
                        first_vcn: 0, real, ..
                    } => part.logical = Some(real),
                    AttributeBody::NonResident { .. } => {}
                }
                if attribute.flags & attr::FLAG_SPARSE != 0 {
                    part.traits.insert(Traits::SPARSE);
                }
                if attribute.flags & attr::FLAG_COMPRESSED != 0 {
                    part.traits.insert(Traits::COMPRESSED);
                }
            }
            attr::REPARSE_POINT => {
                // The tag is the first field of the value. A value outside the record
                // is not read for it.
                let tag = match resident {
                    Some(value) => le_u32_at(value, 0).ok_or(bad)?,
                    None => 0,
                };
                part.traits.insert(reparse_traits(tag));
            }
            _ => {}
        }
    }
    part.allocated = clusters
        .checked_mul(geometry.cluster)
        .ok_or(RecordError::SizeOverflow)?;
    Ok(part)
}

fn reparse_traits(tag: u32) -> Traits {
    if tag == TAG_WOF {
        let mut traits = Traits::WOF;
        traits.insert(Traits::COMPRESSED);
        return traits;
    }
    if tag & TAG_NAME_SURROGATE != 0 {
        return Traits::LINK;
    }
    let mut traits = Traits::REPARSE_OTHER;
    if tag & TAG_CLOUD_MASK == TAG_CLOUD {
        traits.insert(Traits::CLOUD);
    }
    traits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntfs::test_support::{sample, sample_fixed};

    const GEOMETRY: Geometry = Geometry {
        sector: 512,
        cluster: 4096,
        record: 1024,
        total_clusters: 1 << 20,
    };

    #[test]
    fn intermediate_records_stay_small() {
        // The memory target of KICKOFF section 9 depends on these.
        assert_eq!(size_of::<Entry>(), 48);
        assert_eq!(size_of::<PackedName>(), 12);
    }

    #[test]
    fn digests_a_record_and_keeps_its_names_exactly() {
        let mut chunk = sample();
        // An empty and a free record follow.
        chunk.extend_from_slice(&[0; 1024]);
        let mut free = sample();
        free[0x16] = 0;
        chunk.extend_from_slice(&free);
        let batch = parse_chunk(&mut chunk, 100, &GEOMETRY);
        assert_eq!((batch.records, batch.in_use, batch.bad), (3, 1, 0));
        let [entry] = batch.entries.as_slice() else {
            panic!("one entry expected: {:?}", batch.entries);
        };
        assert_eq!((entry.offset, entry.sequence), (0, 7));
        assert_eq!((entry.created, entry.modified), (11, 12));
        // The run list has one allocated and one sparse cluster.
        assert_eq!((entry.logical, entry.allocated), (5000, 4096));
        assert!(entry.traits.has(Traits::SPARSE) && !entry.traits.has(Traits::DIR));

        let mut units = Vec::new();
        let mut names = Vec::new();
        for (index, parent) in batch.parents(entry) {
            batch.name(index, &mut units);
            names.push((parent, units.clone()));
        }
        let parent = |dos| Parent {
            record: 5,
            sequence: 5,
            dos,
        };
        assert_eq!(
            names,
            [
                (parent(false), vec![0x61, 0xD800, 0xAC00]),
                (parent(true), vec![0x41, 0x7E, 0x31]),
            ]
        );
    }

    #[test]
    fn counts_damaged_records() {
        let mut torn = sample();
        torn[1022] ^= 1;
        let mut foreign = sample();
        foreign[0] = b'B';
        let mut chunk = [torn, foreign].concat();
        let batch = parse_chunk(&mut chunk, 0, &GEOMETRY);
        assert_eq!((batch.records, batch.bad), (2, 2));
        assert!(batch.entries.is_empty());
    }

    #[test]
    fn rejects_runs_outside_the_volume() {
        let small = Geometry {
            total_clusters: 0x100,
            ..GEOMETRY
        };
        let record = sample_fixed();
        assert!(parse_part(&record, &GEOMETRY, &mut Vec::new()).is_ok());
        assert!(parse_part(&record, &small, &mut Vec::new()).is_err());
    }

    #[test]
    fn recognizes_reparse_points() {
        let with = reparse_traits;
        assert_eq!(with(0xA000_000C), Traits::LINK);
        assert_eq!(with(0xA000_0003), Traits::LINK);
        assert!(with(TAG_WOF).has(Traits::COMPRESSED));
        assert!(!with(TAG_WOF).has(Traits::REPARSE_OTHER));
        for tag in [0x9000_001A, 0x9000_701A, 0x9000_F01A] {
            assert!(with(tag).has(Traits::CLOUD), "{tag:#x}");
        }
        assert_eq!(with(0x8000_0013), Traits::REPARSE_OTHER);
        assert_eq!(with(0), Traits::REPARSE_OTHER);
    }
}
