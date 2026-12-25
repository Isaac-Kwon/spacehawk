//! Parsers for the NTFS on-disk format, written from published descriptions of it.
//!
//! [`boot`] reads the volume geometry, [`record`] parses one MFT file record, [`attr`]
//! walks its attributes and [`runlist`] decodes the data runs of non-resident values.

pub mod attr;
pub mod boot;
pub mod record;
pub mod runlist;

#[cfg(test)]
pub(crate) mod test_support;
