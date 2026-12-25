//! Attributes of an MFT file record and the values of the attribute types that matter
//! for size accounting.
//!
//! Offsets in the comments are relative to the start of the attribute or of the value.

use crate::bytes::{le_u16_at, le_u32_at, le_u64_at, slice_at, u8_at};
use crate::ntfs::record::RecordError;
use crate::ntfs::runlist::{Run, RunError, decode_runs};

/// `$STANDARD_INFORMATION`.
pub const STANDARD_INFORMATION: u32 = 0x10;
/// `$ATTRIBUTE_LIST`.
pub const ATTRIBUTE_LIST: u32 = 0x20;
/// `$FILE_NAME`.
pub const FILE_NAME: u32 = 0x30;
/// `$DATA`.
pub const DATA: u32 = 0x80;
/// `$INDEX_ROOT`.
pub const INDEX_ROOT: u32 = 0x90;
/// `$INDEX_ALLOCATION`.
pub const INDEX_ALLOCATION: u32 = 0xA0;
/// `$BITMAP`.
pub const BITMAP: u32 = 0xB0;
/// `$REPARSE_POINT`.
pub const REPARSE_POINT: u32 = 0xC0;
/// Type code that ends the attributes of a record.
pub const END_MARKER: u32 = 0xFFFF_FFFF;

/// Attribute flags (offset 0x0C): any of these bits means compressed.
pub const FLAG_COMPRESSED: u16 = 0x00FF;
/// Attribute flags: encrypted.
pub const FLAG_ENCRYPTED: u16 = 0x4000;
/// Attribute flags: sparse.
pub const FLAG_SPARSE: u16 = 0x8000;

/// Most entries accepted in one attribute list (256 KiB of minimal entries).
pub const MAX_ATTRIBUTE_LIST_ENTRIES: usize = 8192;

// Sizes of the fixed headers: common part plus the resident or non-resident part.
const RESIDENT_HEADER: usize = 0x18;
const NON_RESIDENT_HEADER: usize = 0x40;
// Non-resident header including the total allocated size of compressed/sparse values.
const EXTENDED_HEADER: usize = 0x48;

/// A reference to a file record: low 48 bits record number, high 16 bits sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRef {
    /// Record number in the MFT.
    pub record: u64,
    /// Sequence number the record must have for the reference to be current.
    pub sequence: u16,
}

impl FileRef {
    /// Splits the on-disk 64-bit reference.
    pub fn from_raw(raw: u64) -> FileRef {
        let [.., low, high] = raw.to_le_bytes();
        FileRef {
            record: raw & 0x0000_FFFF_FFFF_FFFF,
            sequence: u16::from_le_bytes([low, high]),
        }
    }
}

/// The part of an attribute that depends on where its value is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeBody<'a> {
    /// The value is inside the record.
    Resident {
        /// The value bytes.
        value: &'a [u8],
    },
    /// The value is in clusters described by a run list.
    NonResident {
        /// First virtual cluster described by this attribute (offset 0x10).
        first_vcn: u64,
        /// Last virtual cluster described by this attribute (offset 0x18).
        last_vcn: u64,
        /// log2 of the compression unit in clusters, 0 if none (offset 0x22).
        compression_unit: u16,
        /// Allocated size in bytes (offset 0x28); valid when `first_vcn` is 0.
        allocated: u64,
        /// Real size in bytes (offset 0x30); valid when `first_vcn` is 0.
        real: u64,
        /// Initialized size in bytes (offset 0x38); valid when `first_vcn` is 0.
        initialized: u64,
        /// Clusters really in use, in bytes (offset 0x40); only present for
        /// compressed or sparse values in their first extent.
        total_allocated: Option<u64>,
        /// The undecoded run list.
        run_list: &'a [u8],
    },
}

/// One attribute of a file record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attribute<'a> {
    /// Type code (offset 0x00).
    pub type_code: u32,
    /// Flags (offset 0x0C).
    pub flags: u16,
    /// Attribute id, unique within the record (offset 0x0E).
    pub id: u16,
    /// Name as UTF-16LE bytes; empty for an unnamed attribute.
    pub name: &'a [u8],
    /// Resident value or non-resident description.
    pub body: AttributeBody<'a>,
}

impl Attribute<'_> {
    /// The name as UTF-16 units, exactly as stored.
    pub fn name_units(&self) -> Vec<u16> {
        utf16_units(self.name)
    }

    /// The decoded run list; `None` for a resident attribute.
    pub fn runs(&self) -> Option<Result<Vec<Run>, RunError>> {
        match self.body {
            AttributeBody::Resident { .. } => None,
            AttributeBody::NonResident { run_list, .. } => Some(decode_runs(run_list)),
        }
    }
}

fn utf16_units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect()
}

/// Parses the attribute occupying exactly `bytes`.
fn parse_attribute(bytes: &[u8]) -> Option<Attribute<'_>> {
    // 0x00 type, 0x04 length, 0x08 non-resident, 0x09 name length (units),
    // 0x0A name offset, 0x0C flags, 0x0E id.
    let type_code = le_u32_at(bytes, 0x00)?;
    let non_resident = u8_at(bytes, 0x08)?;
    let name_length = usize::from(u8_at(bytes, 0x09)?).checked_mul(2)?;
    let name_offset = usize::from(le_u16_at(bytes, 0x0A)?);
    let flags = le_u16_at(bytes, 0x0C)?;
    let id = le_u16_at(bytes, 0x0E)?;

    let (header, body) = match non_resident {
        0 => {
            // 0x10 value length, 0x14 value offset.
            let length = usize::try_from(le_u32_at(bytes, 0x10)?).ok()?;
            let offset = usize::from(le_u16_at(bytes, 0x14)?);
            if offset < RESIDENT_HEADER {
                return None;
            }
            let value = slice_at(bytes, offset, length)?;
            (RESIDENT_HEADER, AttributeBody::Resident { value })
        }
        1 => {
            if bytes.len() < NON_RESIDENT_HEADER {
                return None;
            }
            let first_vcn = le_u64_at(bytes, 0x10)?;
            let last_vcn = le_u64_at(bytes, 0x18)?;
            let run_offset = usize::from(le_u16_at(bytes, 0x20)?);
            if run_offset < NON_RESIDENT_HEADER {
                return None;
            }
            let run_list = bytes.get(run_offset..)?;
            // The total allocated field exists only if the header has room for it
            // before the name and the run list.
            let extended = flags & (FLAG_COMPRESSED | FLAG_SPARSE) != 0
                && first_vcn == 0
                && run_offset >= EXTENDED_HEADER
                && (name_length == 0 || name_offset >= EXTENDED_HEADER);
            let total_allocated = if extended {
                Some(le_u64_at(bytes, 0x40)?)
            } else {
                None
            };
            let body = AttributeBody::NonResident {
                first_vcn,
                last_vcn,
                compression_unit: le_u16_at(bytes, 0x22)?,
                allocated: le_u64_at(bytes, 0x28)?,
                real: le_u64_at(bytes, 0x30)?,
                initialized: le_u64_at(bytes, 0x38)?,
                total_allocated,
                run_list,
            };
            (NON_RESIDENT_HEADER, body)
        }
        _ => return None,
    };

    let name: &[u8] = if name_length == 0 {
        &[]
    } else if name_offset < header {
        return None;
    } else {
        slice_at(bytes, name_offset, name_length)?
    };

    Some(Attribute {
        type_code,
        flags,
        id,
        name,
        body,
    })
}

/// Iterator over the attributes of a record. After an error it yields nothing more.
#[derive(Debug, Clone)]
pub struct AttributeIter<'a> {
    /// The used part of the record.
    used: &'a [u8],
    offset: usize,
    done: bool,
}

impl<'a> AttributeIter<'a> {
    pub(crate) fn new(used: &'a [u8], first_offset: usize) -> AttributeIter<'a> {
        AttributeIter {
            used,
            offset: first_offset,
            done: false,
        }
    }

    fn step(&mut self) -> Result<Option<Attribute<'a>>, RecordError> {
        let offset = self.offset;
        let bad = RecordError::BadAttribute { offset };
        let type_code = le_u32_at(self.used, offset).ok_or(RecordError::MissingEndMarker)?;
        if type_code == END_MARKER {
            return Ok(None);
        }
        let length = offset
            .checked_add(4)
            .and_then(|at| le_u32_at(self.used, at))
            .and_then(|length| usize::try_from(length).ok())
            .ok_or(bad)?;
        // The minimum length also guarantees that the iteration moves forward.
        if length < RESIDENT_HEADER || !length.is_multiple_of(8) {
            return Err(bad);
        }
        let bytes = slice_at(self.used, offset, length).ok_or(bad)?;
        let attribute = parse_attribute(bytes).ok_or(bad)?;
        self.offset = offset.checked_add(length).ok_or(bad)?;
        Ok(Some(attribute))
    }
}

impl<'a> Iterator for AttributeIter<'a> {
    type Item = Result<Attribute<'a>, RecordError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let item = self.step().transpose();
        self.done = !matches!(item, Some(Ok(_)));
        item
    }
}

/// Times (FILETIME ticks) and file attributes from `$STANDARD_INFORMATION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StandardInfo {
    /// Creation time (offset 0x00).
    pub created: u64,
    /// Modification time of the file data (offset 0x08).
    pub modified: u64,
    /// Modification time of the MFT record (offset 0x10).
    pub record_modified: u64,
    /// Last access time (offset 0x18).
    pub accessed: u64,
    /// Windows file attributes (offset 0x20).
    pub attributes: u32,
}

/// Parses a `$STANDARD_INFORMATION` value; `None` if it is too short.
pub fn parse_standard_information(value: &[u8]) -> Option<StandardInfo> {
    Some(StandardInfo {
        created: le_u64_at(value, 0x00)?,
        modified: le_u64_at(value, 0x08)?,
        record_modified: le_u64_at(value, 0x10)?,
        accessed: le_u64_at(value, 0x18)?,
        attributes: le_u32_at(value, 0x20)?,
    })
}

/// Which set of naming rules a `$FILE_NAME` belongs to (offset 0x41).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Namespace {
    /// Case-sensitive POSIX name.
    Posix,
    /// Long Windows name.
    Win32,
    /// 8.3 short name; the same file also has a `Win32` name.
    Dos,
    /// A single name that is both the long and the 8.3 name.
    Win32AndDos,
}

/// One `$FILE_NAME` value: one directory entry pointing at the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileName {
    /// The containing directory (offset 0x00).
    pub parent: FileRef,
    /// Creation time (offset 0x08).
    pub created: u64,
    /// Modification time (offset 0x10).
    pub modified: u64,
    /// MFT record modification time (offset 0x18).
    pub record_modified: u64,
    /// Last access time (offset 0x20).
    pub accessed: u64,
    /// Allocated size (offset 0x28); may be stale, prefer the `$DATA` attribute.
    pub allocated: u64,
    /// Real size (offset 0x30); may be stale.
    pub logical: u64,
    /// File attribute flags (offset 0x38).
    pub flags: u32,
    /// Naming rules.
    pub namespace: Namespace,
    /// The name as UTF-16 units, exactly as stored (length at offset 0x40, units
    /// from offset 0x42).
    pub name: Vec<u16>,
}

/// Parses a `$FILE_NAME` value; `None` if it is malformed.
pub fn parse_file_name(value: &[u8]) -> Option<FileName> {
    let length = usize::from(u8_at(value, 0x40)?).checked_mul(2)?;
    let namespace = match u8_at(value, 0x41)? {
        0 => Namespace::Posix,
        1 => Namespace::Win32,
        2 => Namespace::Dos,
        3 => Namespace::Win32AndDos,
        _ => return None,
    };
    Some(FileName {
        parent: FileRef::from_raw(le_u64_at(value, 0x00)?),
        created: le_u64_at(value, 0x08)?,
        modified: le_u64_at(value, 0x10)?,
        record_modified: le_u64_at(value, 0x18)?,
        accessed: le_u64_at(value, 0x20)?,
        allocated: le_u64_at(value, 0x28)?,
        logical: le_u64_at(value, 0x30)?,
        flags: le_u32_at(value, 0x38)?,
        namespace,
        name: utf16_units(slice_at(value, 0x42, length)?),
    })
}

/// One entry of an `$ATTRIBUTE_LIST`: where one attribute (extent) of a file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrListEntry {
    /// Attribute type code (offset 0x00).
    pub type_code: u32,
    /// Attribute name (length at offset 0x06, byte offset at 0x07).
    pub name: Vec<u16>,
    /// First virtual cluster of that extent (offset 0x08).
    pub first_vcn: u64,
    /// Record holding the attribute (offset 0x10).
    pub record: FileRef,
    /// Attribute id within that record (offset 0x18).
    pub id: u16,
}

// Fixed part of an entry, before the name.
const LIST_ENTRY_HEADER: usize = 0x1A;

fn parse_list_entry(entry: &[u8]) -> Option<AttrListEntry> {
    let name_length = usize::from(u8_at(entry, 0x06)?).checked_mul(2)?;
    let name_offset = usize::from(u8_at(entry, 0x07)?);
    let name: &[u8] = if name_length == 0 {
        &[]
    } else if name_offset < LIST_ENTRY_HEADER {
        return None;
    } else {
        slice_at(entry, name_offset, name_length)?
    };
    Some(AttrListEntry {
        type_code: le_u32_at(entry, 0x00)?,
        name: utf16_units(name),
        first_vcn: le_u64_at(entry, 0x08)?,
        record: FileRef::from_raw(le_u64_at(entry, 0x10)?),
        id: le_u16_at(entry, 0x18)?,
    })
}

/// Parses the whole value of an `$ATTRIBUTE_LIST`, resident or read from its clusters
/// and cut to its real size.
pub fn parse_attribute_list(value: &[u8]) -> Result<Vec<AttrListEntry>, RecordError> {
    let mut entries = Vec::new();
    let mut offset = 0usize;
    while offset < value.len() {
        let bad = RecordError::BadAttributeList { offset };
        // Entry length at offset 0x04; it includes padding to 8 bytes.
        let length = offset
            .checked_add(4)
            .and_then(|at| le_u16_at(value, at))
            .map(usize::from)
            .ok_or(bad)?;
        if length < LIST_ENTRY_HEADER || !length.is_multiple_of(8) {
            return Err(bad);
        }
        let entry = slice_at(value, offset, length).ok_or(bad)?;
        if entries.len() >= MAX_ATTRIBUTE_LIST_ENTRIES {
            return Err(RecordError::TooMany("attribute list entries"));
        }
        entries.push(parse_list_entry(entry).ok_or(bad)?);
        offset = offset.checked_add(length).ok_or(bad)?;
    }
    Ok(entries)
}
