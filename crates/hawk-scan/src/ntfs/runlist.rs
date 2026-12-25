//! Data runs (mapping pairs): where the clusters of a non-resident value are.
//!
//! A run list is a sequence of entries ended by a zero byte. Each entry starts with a
//! header byte: the low four bits give the size in bytes of the length field, the high
//! four bits the size of the offset field. The length field (unsigned, little-endian,
//! in clusters) follows, then the offset field (signed, little-endian), which is the
//! distance from the start cluster of the previous non-sparse run. An entry without an
//! offset field is a sparse run that occupies no clusters on disk.

use std::fmt;

use crate::bytes::{slice_at, u8_at};

/// Most runs [`decode_runs`] returns for one run list.
pub const MAX_RUNS: usize = 1 << 18;

/// Cluster numbers and run list totals must not exceed this.
pub const MAX_CLUSTERS: u64 = 1 << 48;

/// One contiguous extent of a non-resident value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// First cluster on the volume; `None` for a sparse run.
    pub lcn: Option<u64>,
    /// Length in clusters, never 0.
    pub clusters: u64,
}

/// Why a run list was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunError {
    /// The list ends without a zero byte, or inside an entry.
    Truncated,
    /// A header byte announces an impossible field size.
    BadHeader(u8),
    /// A run of zero clusters.
    ZeroLength,
    /// A start cluster below 0 or beyond [`MAX_CLUSTERS`].
    LcnOutOfRange,
    /// The total length exceeds [`MAX_CLUSTERS`].
    TooLong,
    /// More than [`MAX_RUNS`] runs.
    TooManyRuns,
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Truncated => f.write_str("run list is truncated"),
            RunError::BadHeader(byte) => write!(f, "bad run header byte {byte:#04x}"),
            RunError::ZeroLength => f.write_str("run of zero clusters"),
            RunError::LcnOutOfRange => f.write_str("run start cluster is out of range"),
            RunError::TooLong => f.write_str("run list covers too many clusters"),
            RunError::TooManyRuns => f.write_str("run list has too many runs"),
        }
    }
}

impl std::error::Error for RunError {}

/// The little-endian value of a field of at most 8 bytes, zero-extended.
fn unsigned(field: &[u8]) -> u64 {
    field
        .iter()
        .rev()
        .fold(0, |value, &byte| (value << 8) | u64::from(byte))
}

/// The little-endian value of a field of 1 to 8 bytes, sign-extended.
fn signed(field: &[u8]) -> i64 {
    let mut value = unsigned(field);
    let negative = field.last().is_some_and(|&byte| byte & 0x80 != 0);
    if negative && field.len() < 8 {
        value |= u64::MAX << (field.len() * 8);
    }
    i64::from_le_bytes(value.to_le_bytes())
}

/// Decodes a run list. Bytes after the terminating zero are ignored.
pub fn decode_runs(bytes: &[u8]) -> Result<Vec<Run>, RunError> {
    let mut runs = Vec::new();
    let mut position = 0usize;
    let mut previous_lcn = 0u64;
    let mut total = 0u64;
    loop {
        let header = u8_at(bytes, position).ok_or(RunError::Truncated)?;
        if header == 0 {
            return Ok(runs);
        }
        let length_size = usize::from(header & 0x0F);
        let offset_size = usize::from(header >> 4);
        if length_size == 0 || length_size > 8 || offset_size > 8 {
            return Err(RunError::BadHeader(header));
        }
        position = position.checked_add(1).ok_or(RunError::Truncated)?;
        let length = slice_at(bytes, position, length_size).ok_or(RunError::Truncated)?;
        position = position
            .checked_add(length_size)
            .ok_or(RunError::Truncated)?;
        let offset = slice_at(bytes, position, offset_size).ok_or(RunError::Truncated)?;
        position = position
            .checked_add(offset_size)
            .ok_or(RunError::Truncated)?;

        let clusters = unsigned(length);
        if clusters == 0 {
            return Err(RunError::ZeroLength);
        }
        total = total
            .checked_add(clusters)
            .filter(|&total| total <= MAX_CLUSTERS)
            .ok_or(RunError::TooLong)?;
        let lcn = if offset.is_empty() {
            None
        } else {
            previous_lcn = previous_lcn
                .checked_add_signed(signed(offset))
                .filter(|&lcn| lcn <= MAX_CLUSTERS)
                .ok_or(RunError::LcnOutOfRange)?;
            Some(previous_lcn)
        };
        if runs.len() >= MAX_RUNS {
            return Err(RunError::TooManyRuns);
        }
        runs.push(Run { lcn, clusters });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lcn: u64, clusters: u64) -> Run {
        Run {
            lcn: Some(lcn),
            clusters,
        }
    }

    #[test]
    fn zero_header_ends_the_list() {
        assert_eq!(decode_runs(&[0]), Ok(Vec::new()));
        assert_eq!(decode_runs(&[0, 0x11, 1, 1]), Ok(Vec::new()));
    }

    #[test]
    fn decodes_relative_and_sparse_runs() {
        // 16 clusters at 0x100, 5 sparse, 2 at 0x100 - 0x10, 1 at 0x100 - 0x10 + 0x7F.
        let bytes = [
            0x21, 16, 0x00, 0x01, 0x01, 5, 0x11, 2, 0xF0, 0x11, 1, 0x7F, 0,
        ];
        assert_eq!(
            decode_runs(&bytes),
            Ok(vec![
                run(0x100, 16),
                Run {
                    lcn: None,
                    clusters: 5
                },
                run(0xF0, 2),
                run(0x16F, 1),
            ])
        );
    }

    #[test]
    fn decodes_eight_byte_fields() {
        let mut bytes = vec![0x88];
        bytes.extend_from_slice(&7u64.to_le_bytes());
        bytes.extend_from_slice(&1000u64.to_le_bytes());
        bytes.push(0x88);
        bytes.extend_from_slice(&3u64.to_le_bytes());
        bytes.extend_from_slice(&(-1000i64).to_le_bytes());
        bytes.push(0);
        assert_eq!(decode_runs(&bytes), Ok(vec![run(1000, 7), run(0, 3)]));
    }

    #[test]
    fn rejects_offsets_out_of_range() {
        assert_eq!(
            decode_runs(&[0x11, 1, 0xFF, 0]),
            Err(RunError::LcnOutOfRange)
        );
        let mut bytes = vec![0x11, 1, 1, 0x81, 1];
        bytes.extend_from_slice(&i64::MAX.to_le_bytes());
        bytes.push(0);
        assert_eq!(decode_runs(&bytes), Err(RunError::LcnOutOfRange));
        let mut bytes = vec![0x81, 1];
        bytes.extend_from_slice(&i64::MIN.to_le_bytes());
        bytes.push(0);
        assert_eq!(decode_runs(&bytes), Err(RunError::LcnOutOfRange));
    }

    #[test]
    fn rejects_bad_entries() {
        assert_eq!(decode_runs(&[]), Err(RunError::Truncated));
        assert_eq!(decode_runs(&[0x11, 1, 1]), Err(RunError::Truncated));
        assert_eq!(decode_runs(&[0x21, 1, 1]), Err(RunError::Truncated));
        assert_eq!(decode_runs(&[0x10, 1, 0]), Err(RunError::BadHeader(0x10)));
        assert_eq!(decode_runs(&[0x19, 0]), Err(RunError::BadHeader(0x19)));
        assert_eq!(decode_runs(&[0x91, 0]), Err(RunError::BadHeader(0x91)));
        assert_eq!(decode_runs(&[0x01, 0, 0]), Err(RunError::ZeroLength));
    }

    #[test]
    fn rejects_oversized_totals_and_counts() {
        let mut bytes = vec![0x08];
        bytes.extend_from_slice(&u64::MAX.to_le_bytes());
        bytes.push(0);
        assert_eq!(decode_runs(&bytes), Err(RunError::TooLong));
        let mut bytes = [0x01u8, 1].repeat(MAX_RUNS + 1);
        bytes.push(0);
        assert_eq!(decode_runs(&bytes), Err(RunError::TooManyRuns));
    }
}
