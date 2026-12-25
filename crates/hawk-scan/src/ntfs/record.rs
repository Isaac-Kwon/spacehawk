//! One MFT file record: fixups, header and a summary of its attributes.
//!
//! A record is read from the volume, repaired in place with [`apply_fixups`] and then
//! parsed with [`parse_record`].

use std::fmt;

use crate::bytes::{array_at, le_u16_at, le_u32_at, le_u64_at, slice_at};
use crate::ntfs::attr::{
    self, AttrListEntry, Attribute, AttributeBody, AttributeIter, FileName, FileRef, StandardInfo,
};

/// Largest record the parser accepts, the same limit as the boot sector parser.
pub const MAX_RECORD_BYTES: usize = 64 * 1024;
/// Most `$FILE_NAME` attributes kept for one record.
pub const MAX_NAMES: usize = 1024;
/// Most `$DATA` attributes kept for one record.
pub const MAX_STREAMS: usize = 1024;

/// Signature of a file record (offset 0x00).
const SIGNATURE: &[u8; 4] = b"FILE";
/// Distance between update sequence checks used by NTFS regardless of sector size.
const SEQUENCE_STRIDE: usize = 512;
/// The header up to and including the next attribute id.
const HEADER_BYTES: usize = 0x2A;

const FLAG_IN_USE: u16 = 0x0001;
const FLAG_DIRECTORY: u16 = 0x0002;

/// Why a record was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordError {
    /// The sector size is not a power of two of at least 512.
    BadSectorSize(u32),
    /// The record length is not usable.
    BadLength(usize),
    /// The record does not start with `FILE`.
    BadSignature,
    /// The update sequence array does not fit the record.
    BadUpdateSequence,
    /// A sector does not end with the update sequence number (torn write).
    FixupMismatch {
        /// Index of the sector within the record.
        sector: usize,
    },
    /// Header fields contradict each other or the record length.
    BadHeader,
    /// An attribute header is out of bounds.
    BadAttribute {
        /// Offset of the attribute in the record.
        offset: usize,
    },
    /// The attributes are not ended by the end marker.
    MissingEndMarker,
    /// The value of a known attribute type is malformed.
    BadAttributeValue {
        /// Type code of the attribute.
        type_code: u32,
    },
    /// An attribute list entry is out of bounds.
    BadAttributeList {
        /// Offset of the entry in the list.
        offset: usize,
    },
    /// A count exceeds its cap.
    TooMany(&'static str),
    /// Sizes add up to more than a `u64`.
    SizeOverflow,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordError::BadSectorSize(bytes) => write!(f, "bad sector size {bytes}"),
            RecordError::BadLength(len) => write!(f, "bad record length {len}"),
            RecordError::BadSignature => f.write_str("record signature is not FILE"),
            RecordError::BadUpdateSequence => f.write_str("bad update sequence array"),
            RecordError::FixupMismatch { sector } => {
                write!(f, "update sequence mismatch in sector {sector}")
            }
            RecordError::BadHeader => f.write_str("bad record header"),
            RecordError::BadAttribute { offset } => write!(f, "bad attribute at offset {offset}"),
            RecordError::MissingEndMarker => f.write_str("attributes have no end marker"),
            RecordError::BadAttributeValue { type_code } => {
                write!(f, "bad value of attribute type {type_code:#x}")
            }
            RecordError::BadAttributeList { offset } => {
                write!(f, "bad attribute list entry at offset {offset}")
            }
            RecordError::TooMany(what) => write!(f, "too many {what}"),
            RecordError::SizeOverflow => f.write_str("attribute sizes overflow"),
        }
    }
}

impl std::error::Error for RecordError {}

/// Checks the update sequence array and restores the last two bytes of every sector.
///
/// The record stays unchanged on error. NTFS protects records in 512-byte strides even
/// on volumes with larger sectors, so a stride of 512 bytes is accepted as well as one
/// of `bytes_per_sector`; the entry count in the header says which one is in use.
pub fn apply_fixups(record: &mut [u8], bytes_per_sector: u32) -> Result<(), RecordError> {
    let sector = usize::try_from(bytes_per_sector)
        .ok()
        .filter(|sector| sector.is_power_of_two() && *sector >= SEQUENCE_STRIDE)
        .ok_or(RecordError::BadSectorSize(bytes_per_sector))?;
    let len = record.len();
    if len == 0 || len > MAX_RECORD_BYTES || !len.is_multiple_of(SEQUENCE_STRIDE) {
        return Err(RecordError::BadLength(len));
    }
    if slice_at(record, 0, SIGNATURE.len()) != Some(SIGNATURE.as_slice()) {
        return Err(RecordError::BadSignature);
    }
    // 0x04: offset of the update sequence array; 0x06: its length in 16-bit units,
    // one for the sequence number and one per protected stride.
    let bad = RecordError::BadUpdateSequence;
    let array = usize::from(le_u16_at(record, 0x04).ok_or(bad)?);
    let entries = usize::from(le_u16_at(record, 0x06).ok_or(bad)?);
    let strides = entries.checked_sub(1).ok_or(bad)?;
    let stride = [sector, SEQUENCE_STRIDE]
        .into_iter()
        .find(|&stride| strides.checked_mul(stride) == Some(len))
        .ok_or(bad)?;
    // The array must lie in the first stride, before the bytes it protects.
    let array_end = entries
        .checked_mul(2)
        .and_then(|bytes| array.checked_add(bytes))
        .ok_or(bad)?;
    if array < 8 || !array.is_multiple_of(2) || array_end > stride - 2 {
        return Err(bad);
    }

    let number: [u8; 2] = array_at(record, array).ok_or(bad)?;
    for (index, chunk) in record.chunks_exact(stride).enumerate() {
        if !chunk.ends_with(&number) {
            return Err(RecordError::FixupMismatch { sector: index });
        }
    }
    let originals = slice_at(record, array, array_end - array)
        .ok_or(bad)?
        .to_vec();
    let originals = originals.as_chunks::<2>().0.iter().skip(1);
    for (chunk, original) in record.chunks_exact_mut(stride).zip(originals) {
        if let Some(tail) = chunk.last_chunk_mut::<2>() {
            tail.copy_from_slice(original);
        }
    }
    Ok(())
}

/// The fixed header of a file record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordHeader {
    /// Incremented each time the record is reused (offset 0x10).
    pub sequence: u16,
    /// Number of directory entries pointing at the file (offset 0x12).
    pub link_count: u16,
    /// Offset of the first attribute (offset 0x14).
    pub first_attribute: u16,
    /// Flags bit 0x0001 (offset 0x16).
    pub in_use: bool,
    /// Flags bit 0x0002.
    pub is_directory: bool,
    /// Bytes of the record in use (offset 0x18).
    pub used_size: u32,
    /// Size of the record (offset 0x1C).
    pub allocated_size: u32,
    /// For an extension record, the record it extends (offset 0x20).
    pub base_record: Option<FileRef>,
}

/// Parses the header of a record whose fixups have been applied.
pub fn parse_header(record: &[u8]) -> Result<RecordHeader, RecordError> {
    let len = record.len();
    if !(HEADER_BYTES..=MAX_RECORD_BYTES).contains(&len) {
        return Err(RecordError::BadLength(len));
    }
    if slice_at(record, 0, SIGNATURE.len()) != Some(SIGNATURE.as_slice()) {
        return Err(RecordError::BadSignature);
    }
    let bad = RecordError::BadHeader;
    let flags = le_u16_at(record, 0x16).ok_or(bad)?;
    let base = le_u64_at(record, 0x20).ok_or(bad)?;
    Ok(RecordHeader {
        sequence: le_u16_at(record, 0x10).ok_or(bad)?,
        link_count: le_u16_at(record, 0x12).ok_or(bad)?,
        first_attribute: le_u16_at(record, 0x14).ok_or(bad)?,
        in_use: flags & FLAG_IN_USE != 0,
        is_directory: flags & FLAG_DIRECTORY != 0,
        used_size: le_u32_at(record, 0x18).ok_or(bad)?,
        allocated_size: le_u32_at(record, 0x1C).ok_or(bad)?,
        base_record: (base != 0).then(|| FileRef::from_raw(base)),
    })
}

/// The attributes of a record whose fixups have been applied.
pub fn attributes(record: &[u8]) -> Result<AttributeIter<'_>, RecordError> {
    let header = parse_header(record)?;
    attributes_after(record, &header)
}

fn attributes_after<'a>(
    record: &'a [u8],
    header: &RecordHeader,
) -> Result<AttributeIter<'a>, RecordError> {
    let first = usize::from(header.first_attribute);
    let used = usize::try_from(header.used_size)
        .ok()
        .filter(|_| header.used_size <= header.allocated_size)
        .and_then(|used| record.get(..used))
        .ok_or(RecordError::BadHeader)?;
    if first < HEADER_BYTES || !first.is_multiple_of(8) || first >= used.len() {
        return Err(RecordError::BadHeader);
    }
    Ok(AttributeIter::new(used, first))
}

/// One `$DATA` attribute: the unnamed stream or an alternate data stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    /// Stream name; empty for the file's main data.
    pub name: Vec<u16>,
    /// Size in bytes. 0 in a continuation extent (`first_vcn` above 0).
    pub logical: u64,
    /// Bytes of clusters used: 0 for resident data and in a continuation extent; for
    /// compressed and sparse streams the total actually allocated, when recorded.
    pub allocated: u64,
    /// The data is inside the record.
    pub resident: bool,
    /// Marked sparse.
    pub sparse: bool,
    /// Marked compressed.
    pub compressed: bool,
    /// First virtual cluster this attribute describes.
    pub first_vcn: u64,
}

/// What one record says about its file. Attributes may be spread over several records:
/// see `base_record` and `attribute_list`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileRecord {
    /// Number of this record, as given by the caller.
    pub record_number: u64,
    /// The record describes an existing file. When false, only the header fields are
    /// filled in.
    pub in_use: bool,
    /// The record is a directory.
    pub is_directory: bool,
    /// Sequence number.
    pub sequence: u16,
    /// Hard link count.
    pub link_count: u16,
    /// Base record, for an extension record.
    pub base_record: Option<FileRef>,
    /// All `$FILE_NAME` attributes, including 8.3 names.
    pub names: Vec<FileName>,
    /// `$STANDARD_INFORMATION`, absent in extension records.
    pub standard: Option<StandardInfo>,
    /// All `$DATA` attributes.
    pub streams: Vec<StreamInfo>,
    /// Bytes of clusters used by directory indexes: non-resident
    /// `$INDEX_ALLOCATION` and named (index) `$BITMAP` attributes.
    pub index_allocated: u64,
    /// Bytes of the resident `$INDEX_ROOT` values; they use no clusters.
    pub index_root_bytes: u64,
    /// Bytes of clusters used by all other non-resident attributes.
    pub other_allocated: u64,
    /// Tag of a resident `$REPARSE_POINT`.
    pub reparse_tag: Option<u32>,
    /// The record has an `$ATTRIBUTE_LIST`.
    pub has_attribute_list: bool,
    /// Entries of a resident attribute list. Empty for a non-resident list, which the
    /// caller reads through [`attributes`] and parses with
    /// [`attr::parse_attribute_list`].
    pub attribute_list: Vec<AttrListEntry>,
}

/// Clusters used by an attribute, in bytes. Continuation extents count as 0 because
/// the first extent carries the sizes of the whole value.
fn clusters_used(body: &AttributeBody<'_>) -> u64 {
    match *body {
        AttributeBody::NonResident {
            first_vcn: 0,
            allocated,
            total_allocated,
            ..
        } => total_allocated.unwrap_or(allocated),
        _ => 0,
    }
}

fn stream_info(attribute: &Attribute<'_>) -> StreamInfo {
    let (logical, resident, first_vcn) = match attribute.body {
        AttributeBody::Resident { value } => (value.len() as u64, true, 0),
        AttributeBody::NonResident {
            first_vcn, real, ..
        } => (if first_vcn == 0 { real } else { 0 }, false, first_vcn),
    };
    StreamInfo {
        name: attribute.name_units(),
        logical,
        allocated: clusters_used(&attribute.body),
        resident,
        sparse: attribute.flags & attr::FLAG_SPARSE != 0,
        compressed: attribute.flags & attr::FLAG_COMPRESSED != 0,
        first_vcn,
    }
}

fn add(total: &mut u64, amount: u64) -> Result<(), RecordError> {
    *total = total.checked_add(amount).ok_or(RecordError::SizeOverflow)?;
    Ok(())
}

impl FileRecord {
    fn absorb(&mut self, attribute: &Attribute<'_>) -> Result<(), RecordError> {
        let type_code = attribute.type_code;
        let bad = RecordError::BadAttributeValue { type_code };
        let resident = match attribute.body {
            AttributeBody::Resident { value } => Some(value),
            AttributeBody::NonResident { .. } => None,
        };
        match type_code {
            attr::STANDARD_INFORMATION => {
                let value = resident.ok_or(bad)?;
                self.standard = Some(attr::parse_standard_information(value).ok_or(bad)?);
            }
            attr::FILE_NAME => {
                let value = resident.ok_or(bad)?;
                if self.names.len() >= MAX_NAMES {
                    return Err(RecordError::TooMany("file names"));
                }
                self.names.push(attr::parse_file_name(value).ok_or(bad)?);
            }
            attr::DATA => {
                if self.streams.len() >= MAX_STREAMS {
                    return Err(RecordError::TooMany("data streams"));
                }
                self.streams.push(stream_info(attribute));
            }
            attr::INDEX_ROOT => {
                let value = resident.ok_or(bad)?;
                add(&mut self.index_root_bytes, value.len() as u64)?;
            }
            attr::INDEX_ALLOCATION => {
                add(&mut self.index_allocated, clusters_used(&attribute.body))?;
            }
            attr::BITMAP if !attribute.name.is_empty() => {
                add(&mut self.index_allocated, clusters_used(&attribute.body))?;
            }
            attr::ATTRIBUTE_LIST => {
                self.has_attribute_list = true;
                match resident {
                    Some(value) => self.attribute_list = attr::parse_attribute_list(value)?,
                    None => add(&mut self.other_allocated, clusters_used(&attribute.body))?,
                }
            }
            attr::REPARSE_POINT => match resident {
                // The tag is the first field of the reparse data.
                Some(value) => self.reparse_tag = Some(le_u32_at(value, 0).ok_or(bad)?),
                None => add(&mut self.other_allocated, clusters_used(&attribute.body))?,
            },
            _ => add(&mut self.other_allocated, clusters_used(&attribute.body))?,
        }
        Ok(())
    }
}

/// Summarises a record whose fixups have been applied.
///
/// A record that is not in use is returned with its header fields only; what follows
/// the header is stale.
pub fn parse_record(record: &[u8], record_number: u64) -> Result<FileRecord, RecordError> {
    let header = parse_header(record)?;
    let mut file = FileRecord {
        record_number,
        in_use: header.in_use,
        is_directory: header.is_directory,
        sequence: header.sequence,
        link_count: header.link_count,
        base_record: header.base_record,
        ..FileRecord::default()
    };
    if header.in_use {
        for attribute in attributes_after(record, &header)? {
            file.absorb(&attribute?)?;
        }
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntfs::attr::Namespace;
    use crate::ntfs::runlist::{MAX_RUNS, Run, decode_runs};
    use crate::ntfs::test_support::*;

    #[test]
    fn parses_every_field_of_a_record() {
        let record = sample_fixed();
        let file = parse_record(&record, 42).unwrap();
        assert_eq!(file.record_number, 42);
        assert!(file.in_use);
        assert!(!file.is_directory);
        assert_eq!(file.sequence, 7);
        assert_eq!(file.link_count, 2);
        assert_eq!(file.base_record, None);
        assert_eq!(
            file.standard,
            Some(StandardInfo {
                created: 11,
                modified: 12,
                record_modified: 13,
                accessed: 14,
                attributes: 0x20,
            })
        );
        let name = |namespace, text: &[u16]| FileName {
            parent: FileRef {
                record: 5,
                sequence: 5,
            },
            created: 21,
            modified: 22,
            record_modified: 23,
            accessed: 24,
            allocated: 8192,
            logical: 5000,
            flags: 0x20,
            namespace,
            name: text.to_vec(),
        };
        // An unpaired surrogate must survive unchanged.
        assert_eq!(
            file.names,
            vec![
                name(Namespace::Win32, &[0x61, 0xD800, 0xAC00]),
                name(Namespace::Dos, &[0x41, 0x7E, 0x31]),
            ]
        );
        assert_eq!(
            file.streams,
            vec![
                StreamInfo {
                    name: Vec::new(),
                    logical: 5000,
                    allocated: 4096,
                    resident: false,
                    sparse: true,
                    compressed: false,
                    first_vcn: 0,
                },
                StreamInfo {
                    name: vec![0x7A, 0x6F],
                    logical: 3,
                    allocated: 0,
                    resident: true,
                    sparse: false,
                    compressed: false,
                    first_vcn: 0,
                },
            ]
        );
        assert!(file.has_attribute_list);
        assert_eq!(
            file.attribute_list,
            vec![AttrListEntry {
                type_code: attr::DATA,
                name: vec![0x7A, 0x6F],
                first_vcn: 9,
                record: FileRef {
                    record: 100,
                    sequence: 3
                },
                id: 4,
            }]
        );
        assert_eq!(file.index_allocated, 0);
        assert_eq!(file.index_root_bytes, 0);
        assert_eq!(file.other_allocated, 0);
        assert_eq!(file.reparse_tag, None);

        let data = attributes(&record)
            .unwrap()
            .map(Result::unwrap)
            .find(|a| a.type_code == attr::DATA)
            .unwrap();
        assert_eq!(data.id, 4);
        assert_eq!(
            data.runs(),
            Some(Ok(vec![
                Run {
                    lcn: Some(0x100),
                    clusters: 1
                },
                Run {
                    lcn: None,
                    clusters: 1
                },
            ]))
        );
        assert!(matches!(
            data.body,
            AttributeBody::NonResident {
                last_vcn: 1,
                compression_unit: 4,
                allocated: 8192,
                initialized: 5000,
                total_allocated: Some(4096),
                ..
            }
        ));
    }

    #[test]
    fn parses_directory_extension_and_reparse_records() {
        let record = build(&Header {
            flags: 3,
            base: (6 << 48) | 77,
            attributes: vec![
                resident(attr::INDEX_ROOT, &[0x24, 0x49], 0, &[0; 16]),
                non_resident(attr::INDEX_ALLOCATION, &[0x24], 0, 0, 8192, 8192, None),
                non_resident(attr::BITMAP, &[0x24], 0, 0, 4096, 8, None),
                resident(attr::REPARSE_POINT, &[], 0, &0xA000_0003u32.to_le_bytes()),
                non_resident(0x100, &[], 0, 0, 4096, 10, None),
                non_resident(attr::DATA, &[], 0, 3, 999, 999, None),
            ],
        });
        let file = parse_record(&fixed(record), 1).unwrap();
        assert!(file.is_directory);
        assert_eq!(
            file.base_record,
            Some(FileRef {
                record: 77,
                sequence: 6
            })
        );
        assert_eq!(file.index_allocated, 12288);
        assert_eq!(file.index_root_bytes, 16);
        assert_eq!(file.other_allocated, 4096);
        assert_eq!(file.reparse_tag, Some(0xA000_0003));
        assert_eq!(file.streams[0].first_vcn, 3);
        assert_eq!((file.streams[0].logical, file.streams[0].allocated), (0, 0));
    }

    #[test]
    fn free_records_report_only_the_header() {
        let mut record = sample_fixed();
        record[0x16] = 0;
        let file = parse_record(&record, 1).unwrap();
        assert!(!file.in_use);
        assert_eq!(file.sequence, 7);
        assert!(file.names.is_empty() && file.streams.is_empty());
    }

    #[test]
    fn fixups_restore_the_sector_ends() {
        let mut record = sample();
        assert_eq!(&record[510..512], &SEQUENCE_NUMBER);
        apply_fixups(&mut record, 512).unwrap();
        assert_eq!(&record[510..512], &[0xB0, 0xB1]);
        assert_eq!(&record[1022..], &[0xB2, 0xB3]);
        // A 4096-byte sector size still uses the 512-byte stride.
        let mut record = sample();
        apply_fixups(&mut record, 4096).unwrap();
        assert_eq!(&record[1022..], &[0xB2, 0xB3]);
    }

    #[test]
    fn rejects_bad_fixups_without_changing_the_record() {
        for (offset, sector) in [(510, 0), (511, 0), (1022, 1), (1023, 1)] {
            let mut record = sample();
            record[offset] ^= 1;
            let before = record.clone();
            assert_eq!(
                apply_fixups(&mut record, 512),
                Err(RecordError::FixupMismatch { sector })
            );
            assert_eq!(record, before);
        }
        for (offset, value) in [(0x04, 0xFF), (0x05, 0x02), (0x06, 0), (0x06, 9)] {
            let mut record = sample();
            record[offset] = value;
            assert_eq!(
                apply_fixups(&mut record, 512),
                Err(RecordError::BadUpdateSequence)
            );
        }
        let mut record = sample();
        record[0] = b'B';
        assert_eq!(
            apply_fixups(&mut record, 512),
            Err(RecordError::BadSignature)
        );
        for bytes in [0, 256, 1000] {
            assert_eq!(
                apply_fixups(&mut sample(), bytes),
                Err(RecordError::BadSectorSize(bytes))
            );
        }
        assert_eq!(
            apply_fixups(&mut [0; 100], 512),
            Err(RecordError::BadLength(100))
        );
    }

    #[test]
    fn rejects_bad_headers_and_attributes() {
        let good = sample_fixed();
        let patched = |offset: usize, bytes: &[u8]| {
            let mut record = good.clone();
            record[offset..offset + bytes.len()].copy_from_slice(bytes);
            parse_record(&record, 0)
        };
        assert_eq!(patched(0, b"BAAD"), Err(RecordError::BadSignature));
        assert_eq!(patched(0x14, &[0, 0]), Err(RecordError::BadHeader));
        assert_eq!(patched(0x18, &[0xFF; 4]), Err(RecordError::BadHeader));
        let first = FIRST_ATTRIBUTE;
        let bad = Err(RecordError::BadAttribute { offset: first });
        assert_eq!(patched(first + 4, &[0; 4]), bad);
        assert_eq!(patched(first + 4, &[0xFF; 4]), bad);
        assert_eq!(patched(first + 0x14, &[0xFF; 2]), bad);
        let end = u32::from_le_bytes(good[0x18..0x1C].try_into().unwrap()) - 8;
        assert_eq!(
            patched(0x18, &end.to_le_bytes()),
            Err(RecordError::MissingEndMarker)
        );
    }

    /// Runs every parser on the input and checks that the output stays bounded.
    fn exercise(input: &[u8]) {
        let mut copy = input.to_vec();
        let _ = apply_fixups(&mut copy, 512);
        for bytes in [input, copy.as_slice()] {
            if let Ok(file) = parse_record(bytes, 0) {
                assert!(file.names.len() <= MAX_NAMES);
                assert!(file.streams.len() <= MAX_STREAMS);
                assert!(file.names.iter().all(|n| n.name.len() <= 255));
                assert!(file.attribute_list.len() * 0x20 <= bytes.len());
            }
            if let Ok(iter) = attributes(bytes) {
                for (index, item) in iter.enumerate() {
                    assert!(index <= bytes.len() / 0x18);
                    if let Ok(attribute) = item
                        && let Some(Ok(runs)) = attribute.runs()
                    {
                        assert!(runs.len() <= MAX_RUNS.min(bytes.len()));
                    }
                }
            }
            if let Ok(runs) = decode_runs(bytes) {
                assert!(runs.len() <= bytes.len());
            }
            if let Ok(entries) = attr::parse_attribute_list(bytes) {
                assert!(entries.len() <= bytes.len() / 0x20);
            }
        }
    }

    #[test]
    fn survives_damage_at_every_offset() {
        for record in [sample(), sample_fixed()] {
            for offset in 0..record.len() {
                exercise(&record[..offset]);
                for mask in [0x01, 0x80, 0xFF] {
                    let mut damaged = record.clone();
                    damaged[offset] ^= mask;
                    exercise(&damaged);
                }
                let mut zeroed = record.clone();
                zeroed[offset..].fill(0);
                exercise(&zeroed);
            }
        }
    }

    #[test]
    fn survives_random_and_mutated_input() {
        const SEED: u64 = 0x5EED_0F4E_7F50_0001;
        // Shown by the test harness only when the test fails.
        println!("seed: {SEED:#x}");
        let mut rng = Rng(SEED);
        for _ in 0..20_000 {
            let len = rng.below(1200);
            let mut buffer: Vec<u8> = (0..len).map(|_| rng.next_u64().to_le_bytes()[0]).collect();
            // Half of the buffers get a signature so that parsing goes further.
            if rng.below(2) == 0 && len >= 4 {
                buffer[..4].copy_from_slice(b"FILE");
            }
            exercise(&buffer);
        }
        let valid = [sample(), sample_fixed()];
        for _ in 0..20_000 {
            let mut record = valid[rng.below(2)].clone();
            for _ in 0..=rng.below(8) {
                // Mostly inside the used part, where the structures are.
                let offset = rng.below(600);
                let bytes = rng.next_u64().to_le_bytes();
                let width = 1 << rng.below(4);
                record[offset..offset + width].copy_from_slice(&bytes[..width]);
            }
            exercise(&record);
        }
    }
}
