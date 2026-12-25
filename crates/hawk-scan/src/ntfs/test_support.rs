//! Builds small valid file records for the tests.

use crate::ntfs::attr;
use crate::ntfs::record::apply_fixups;

pub const RECORD_BYTES: usize = 1024;
pub const FIRST_ATTRIBUTE: usize = 0x38;
pub const SEQUENCE_NUMBER: [u8; 2] = [0x5A, 0xA5];
const UPDATE_SEQUENCE_OFFSET: usize = 0x30;

fn put(buffer: &mut [u8], offset: usize, bytes: &[u8]) {
    buffer[offset..offset + bytes.len()].copy_from_slice(bytes);
}

fn utf16(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(8), 0);
}

fn attribute_header(kind: u32, name: &[u16], flags: u16, header: usize) -> Vec<u8> {
    let mut bytes = vec![0; header];
    put(&mut bytes, 0x00, &kind.to_le_bytes());
    bytes[0x09] = name.len() as u8;
    put(&mut bytes, 0x0A, &(header as u16).to_le_bytes());
    put(&mut bytes, 0x0C, &flags.to_le_bytes());
    put(&mut bytes, 0x0E, &4u16.to_le_bytes());
    bytes.extend(utf16(name));
    pad(&mut bytes);
    bytes
}

fn finish(mut bytes: Vec<u8>) -> Vec<u8> {
    pad(&mut bytes);
    let length = bytes.len() as u32;
    put(&mut bytes, 0x04, &length.to_le_bytes());
    bytes
}

pub fn resident(kind: u32, name: &[u16], flags: u16, value: &[u8]) -> Vec<u8> {
    let mut bytes = attribute_header(kind, name, flags, 0x18);
    let offset = bytes.len() as u16;
    put(&mut bytes, 0x10, &(value.len() as u32).to_le_bytes());
    put(&mut bytes, 0x14, &offset.to_le_bytes());
    bytes.extend_from_slice(value);
    finish(bytes)
}

/// A non-resident attribute with one allocated and one sparse cluster.
pub fn non_resident(
    kind: u32,
    name: &[u16],
    flags: u16,
    first_vcn: u64,
    allocated: u64,
    real: u64,
    total: Option<u64>,
) -> Vec<u8> {
    let header = if total.is_some() { 0x48 } else { 0x40 };
    let mut bytes = attribute_header(kind, name, flags, header);
    bytes[0x08] = 1;
    let run_offset = bytes.len() as u16;
    put(&mut bytes, 0x10, &first_vcn.to_le_bytes());
    put(&mut bytes, 0x18, &(first_vcn + 1).to_le_bytes());
    put(&mut bytes, 0x20, &run_offset.to_le_bytes());
    put(&mut bytes, 0x22, &4u16.to_le_bytes());
    put(&mut bytes, 0x28, &allocated.to_le_bytes());
    put(&mut bytes, 0x30, &real.to_le_bytes());
    put(&mut bytes, 0x38, &real.to_le_bytes());
    if let Some(total) = total {
        put(&mut bytes, 0x40, &total.to_le_bytes());
    }
    bytes.extend_from_slice(&[0x21, 1, 0x00, 0x01, 0x01, 1, 0]);
    finish(bytes)
}

fn standard_information() -> Vec<u8> {
    let mut value = vec![0; 0x30];
    for (index, time) in [11u64, 12, 13, 14].iter().enumerate() {
        put(&mut value, index * 8, &time.to_le_bytes());
    }
    put(&mut value, 0x20, &0x20u32.to_le_bytes());
    value
}

fn file_name(namespace: u8, name: &[u16]) -> Vec<u8> {
    let mut value = vec![0; 0x42];
    let fields = [(5u64 << 48) | 5, 21, 22, 23, 24, 8192, 5000];
    for (index, field) in fields.iter().enumerate() {
        put(&mut value, index * 8, &field.to_le_bytes());
    }
    put(&mut value, 0x38, &0x20u32.to_le_bytes());
    value[0x40] = name.len() as u8;
    value[0x41] = namespace;
    value.extend(utf16(name));
    value
}

fn attribute_list_entry() -> Vec<u8> {
    let mut entry = vec![0; 0x20];
    put(&mut entry, 0x00, &attr::DATA.to_le_bytes());
    put(&mut entry, 0x04, &0x20u16.to_le_bytes());
    entry[0x06] = 2;
    entry[0x07] = 0x1A;
    put(&mut entry, 0x08, &9u64.to_le_bytes());
    put(&mut entry, 0x10, &((3u64 << 48) | 100).to_le_bytes());
    put(&mut entry, 0x18, &4u16.to_le_bytes());
    put(&mut entry, 0x1A, &utf16(&[0x7A, 0x6F]));
    entry
}

pub struct Header {
    pub flags: u16,
    pub base: u64,
    pub attributes: Vec<Vec<u8>>,
}

/// A record as it is on disk, with the update sequence applied.
pub fn build(header: &Header) -> Vec<u8> {
    let mut record = vec![0; RECORD_BYTES];
    put(&mut record, 0x00, b"FILE");
    put(
        &mut record,
        0x04,
        &(UPDATE_SEQUENCE_OFFSET as u16).to_le_bytes(),
    );
    put(&mut record, 0x06, &3u16.to_le_bytes());
    put(&mut record, 0x10, &7u16.to_le_bytes());
    put(&mut record, 0x12, &2u16.to_le_bytes());
    put(&mut record, 0x14, &(FIRST_ATTRIBUTE as u16).to_le_bytes());
    put(&mut record, 0x16, &header.flags.to_le_bytes());
    put(&mut record, 0x1C, &(RECORD_BYTES as u32).to_le_bytes());
    put(&mut record, 0x20, &header.base.to_le_bytes());
    let mut offset = FIRST_ATTRIBUTE;
    for attribute in &header.attributes {
        put(&mut record, offset, attribute);
        offset += attribute.len();
    }
    put(&mut record, offset, &attr::END_MARKER.to_le_bytes());
    put(&mut record, 0x18, &((offset + 8) as u32).to_le_bytes());

    // Save the two bytes at each sector end in the array and overwrite them.
    put(&mut record, UPDATE_SEQUENCE_OFFSET, &SEQUENCE_NUMBER);
    put(
        &mut record,
        UPDATE_SEQUENCE_OFFSET + 2,
        &[0xB0, 0xB1, 0xB2, 0xB3],
    );
    put(&mut record, 510, &SEQUENCE_NUMBER);
    put(&mut record, 1022, &SEQUENCE_NUMBER);
    record
}

/// The record most tests use, as on disk.
pub fn sample() -> Vec<u8> {
    build(&Header {
        flags: 1,
        base: 0,
        attributes: vec![
            resident(attr::STANDARD_INFORMATION, &[], 0, &standard_information()),
            resident(attr::ATTRIBUTE_LIST, &[], 0, &attribute_list_entry()),
            resident(
                attr::FILE_NAME,
                &[],
                0,
                &file_name(1, &[0x61, 0xD800, 0xAC00]),
            ),
            resident(attr::FILE_NAME, &[], 0, &file_name(2, &[0x41, 0x7E, 0x31])),
            non_resident(
                attr::DATA,
                &[],
                attr::FLAG_SPARSE,
                0,
                8192,
                5000,
                Some(4096),
            ),
            resident(attr::DATA, &[0x7A, 0x6F], 0, b"abc"),
        ],
    })
}

pub fn fixed(mut record: Vec<u8>) -> Vec<u8> {
    apply_fixups(&mut record, 512).expect("test record has valid fixups");
    record
}

pub fn sample_fixed() -> Vec<u8> {
    fixed(sample())
}

/// Splitmix64, so that the fuzz test is repeatable.
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// A value below `bound`, which must not be 0.
    pub fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() % bound as u64) as usize
    }
}
