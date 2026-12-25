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

/// The runs of a run list, decoded one at a time. After an error it yields nothing more.
/// Bytes after the terminating zero are ignored.
#[derive(Debug, Clone)]
pub struct Runs<'a> {
    bytes: &'a [u8],
    position: usize,
    previous_lcn: u64,
    total: u64,
    done: bool,
}

impl<'a> Runs<'a> {
    pub fn new(bytes: &'a [u8]) -> Runs<'a> {
        Runs {
            bytes,
            position: 0,
            previous_lcn: 0,
            total: 0,
            done: false,
        }
    }

    /// The next `len` bytes.
    fn take(&mut self, len: usize) -> Result<&'a [u8], RunError> {
        let field = slice_at(self.bytes, self.position, len).ok_or(RunError::Truncated)?;
        self.position = self.position.checked_add(len).ok_or(RunError::Truncated)?;
        Ok(field)
    }

    fn step(&mut self) -> Result<Option<Run>, RunError> {
        let header = u8_at(self.bytes, self.position).ok_or(RunError::Truncated)?;
        if header == 0 {
            return Ok(None);
        }
        let length_size = usize::from(header & 0x0F);
        let offset_size = usize::from(header >> 4);
        if length_size == 0 || length_size > 8 || offset_size > 8 {
            return Err(RunError::BadHeader(header));
        }
        self.take(1)?;
        let length = self.take(length_size)?;
        let offset = self.take(offset_size)?;

        let clusters = unsigned(length);
        if clusters == 0 {
            return Err(RunError::ZeroLength);
        }
        self.total = self
            .total
            .checked_add(clusters)
            .filter(|&total| total <= MAX_CLUSTERS)
            .ok_or(RunError::TooLong)?;
        let lcn = if offset.is_empty() {
            None
        } else {
            self.previous_lcn = self
                .previous_lcn
                .checked_add_signed(signed(offset))
                .filter(|&lcn| lcn <= MAX_CLUSTERS)
                .ok_or(RunError::LcnOutOfRange)?;
            Some(self.previous_lcn)
        };
        Ok(Some(Run { lcn, clusters }))
    }
}

impl Iterator for Runs<'_> {
    type Item = Result<Run, RunError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let item = self.step().transpose();
        self.done = !matches!(item, Some(Ok(_)));
        item
    }
}

/// Decodes a whole run list.
pub fn decode_runs(bytes: &[u8]) -> Result<Vec<Run>, RunError> {
    let mut runs = Vec::new();
    for run in Runs::new(bytes) {
        let run = run?;
        if runs.len() >= MAX_RUNS {
            return Err(RunError::TooManyRuns);
        }
        runs.push(run);
    }
    Ok(runs)
}

/// The clusters a run list occupies on a volume of `total_clusters`, without holes.
pub fn allocated_clusters(bytes: &[u8], total_clusters: u64) -> Result<u64, RunError> {
    let mut allocated = 0u64;
    for run in Runs::new(bytes) {
        let run = run?;
        if let Some(lcn) = run.lcn {
            // Neither sum can overflow: both terms are at most `MAX_CLUSTERS`.
            if lcn + run.clusters > total_clusters {
                return Err(RunError::LcnOutOfRange);
            }
            allocated += run.clusters;
        }
    }
    Ok(allocated)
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
    fn counts_allocated_clusters_without_holes() {
        // 16 clusters at 0x100, 5 sparse, 2 at 0xF0.
        let bytes = [0x21, 16, 0x00, 0x01, 0x01, 5, 0x11, 2, 0xF0, 0];
        assert_eq!(allocated_clusters(&bytes, 0x110), Ok(18));
        assert_eq!(
            allocated_clusters(&bytes, 0x10F),
            Err(RunError::LcnOutOfRange)
        );
        assert_eq!(allocated_clusters(&[0x01], 9), Err(RunError::Truncated));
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
