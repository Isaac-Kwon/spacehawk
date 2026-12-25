//! The NTFS boot sector, which holds the volume geometry.
//!
//! Everything needed to find and read the `$MFT` comes from the first sector of the
//! volume. Nothing here assumes 512-byte sectors (KICKOFF section 6).

use std::fmt;

use crate::bytes::{array_at, le_u16_at, le_u64_at, slice_at, u8_at};

/// Number of bytes [`BootSector::parse`] needs. All fields lie in the first 512 bytes,
/// also on volumes with larger sectors.
pub const BOOT_SECTOR_LEN: usize = 512;

const OEM_ID_OFFSET: usize = 0x03;
const BYTES_PER_SECTOR_OFFSET: usize = 0x0B;
const SECTORS_PER_CLUSTER_OFFSET: usize = 0x0D;
const FAT16_TYPE_OFFSET: usize = 0x36;
const TOTAL_SECTORS_OFFSET: usize = 0x28;
const MFT_LCN_OFFSET: usize = 0x30;
const MFT_MIRROR_LCN_OFFSET: usize = 0x38;
const FILE_RECORD_SIZE_OFFSET: usize = 0x40;
const INDEX_RECORD_SIZE_OFFSET: usize = 0x44;
const VOLUME_SERIAL_OFFSET: usize = 0x48;
const FAT32_TYPE_OFFSET: usize = 0x52;
const END_MARKER_OFFSET: usize = 0x1FE;

const NTFS_OEM_ID: &[u8; 8] = b"NTFS    ";
const END_MARKER: [u8; 2] = [0x55, 0xAA];

const MIN_SECTOR_BYTES: u16 = 512;
const MAX_SECTOR_BYTES: u16 = 4096;
const MAX_CLUSTER_BYTES: u64 = 2 * 1024 * 1024;
const MIN_RECORD_BYTES: u64 = 512;
const MAX_FILE_RECORD_BYTES: u64 = 64 * 1024;
const MAX_INDEX_RECORD_BYTES: u64 = 1024 * 1024;

/// File system named by the signature bytes of a volume's first sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsKind {
    /// NTFS.
    Ntfs,
    /// exFAT.
    ExFat,
    /// FAT32.
    Fat32,
    /// FAT12 or FAT16.
    Fat,
    /// ReFS.
    Refs,
    /// None of the above.
    Unknown,
}

impl fmt::Display for FsKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            FsKind::Ntfs => "NTFS",
            FsKind::ExFat => "exFAT",
            FsKind::Fat32 => "FAT32",
            FsKind::Fat => "FAT",
            FsKind::Refs => "ReFS",
            FsKind::Unknown => "unknown",
        })
    }
}

/// Looks only at signature bytes; never fails, never panics.
///
/// A match does not mean the volume is valid: use [`BootSector::parse`] for that.
pub fn detect_filesystem(sector: &[u8]) -> FsKind {
    let has = |offset: usize, signature: &[u8]| {
        slice_at(sector, offset, signature.len()) == Some(signature)
    };
    if has(OEM_ID_OFFSET, NTFS_OEM_ID) {
        FsKind::Ntfs
    } else if has(OEM_ID_OFFSET, b"EXFAT   ") {
        FsKind::ExFat
    } else if has(OEM_ID_OFFSET, b"ReFS") {
        FsKind::Refs
    } else if has(FAT32_TYPE_OFFSET, b"FAT32") {
        FsKind::Fat32
    } else if has(FAT16_TYPE_OFFSET, b"FAT") {
        FsKind::Fat
    } else {
        FsKind::Unknown
    }
}

/// Volume geometry from a validated NTFS boot sector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootSector {
    /// OEM id, `"NTFS    "`.
    pub oem_id: [u8; 8],
    /// Sector size in bytes: a power of two from 512 to 4096.
    pub bytes_per_sector: u32,
    /// Cluster size in sectors (already decoded from the on-disk byte).
    pub sectors_per_cluster: u32,
    /// Cluster size in bytes, at most 2 MiB.
    pub bytes_per_cluster: u64,
    /// Number of sectors in the volume.
    pub total_sectors: u64,
    /// First cluster of `$MFT`.
    pub mft_lcn: u64,
    /// First cluster of `$MFTMirr`.
    pub mft_mirror_lcn: u64,
    /// Size of one MFT file record in bytes.
    pub bytes_per_file_record: u32,
    /// Size of one directory index record in bytes.
    pub bytes_per_index_record: u32,
    /// Volume serial number.
    pub volume_serial: u64,
}

impl BootSector {
    /// `sector` holds the first sector of the volume: at least [`BOOT_SECTOR_LEN`]
    /// bytes, more is fine.
    pub fn parse(sector: &[u8]) -> Result<BootSector, BootSectorError> {
        let too_short = || BootSectorError::TooShort { len: sector.len() };
        if sector.len() < BOOT_SECTOR_LEN {
            return Err(too_short());
        }

        let oem_id: [u8; 8] = array_at(sector, OEM_ID_OFFSET).ok_or_else(too_short)?;
        if &oem_id != NTFS_OEM_ID {
            return Err(BootSectorError::NotNtfs);
        }
        if array_at(sector, END_MARKER_OFFSET) != Some(END_MARKER) {
            return Err(BootSectorError::MissingEndMarker);
        }

        let sector_bytes = le_u16_at(sector, BYTES_PER_SECTOR_OFFSET).ok_or_else(too_short)?;
        if !sector_bytes.is_power_of_two()
            || !(MIN_SECTOR_BYTES..=MAX_SECTOR_BYTES).contains(&sector_bytes)
        {
            return Err(BootSectorError::BytesPerSector(sector_bytes));
        }
        let bytes_per_sector = u32::from(sector_bytes);

        let raw = u8_at(sector, SECTORS_PER_CLUSTER_OFFSET).ok_or_else(too_short)?;
        let (sectors_per_cluster, bytes_per_cluster) = cluster_size(raw, bytes_per_sector)?;

        let total_sectors = le_u64_at(sector, TOTAL_SECTORS_OFFSET).ok_or_else(too_short)?;
        if total_sectors == 0 {
            return Err(BootSectorError::ZeroTotalSectors);
        }
        // A trailing partial cluster cannot hold data, hence the rounding down.
        let total_clusters = total_sectors
            .checked_div(u64::from(sectors_per_cluster))
            .ok_or(BootSectorError::SectorsPerCluster(raw))?;

        let mft_lcn = le_u64_at(sector, MFT_LCN_OFFSET).ok_or_else(too_short)?;
        if mft_lcn >= total_clusters {
            return Err(BootSectorError::MftOutsideVolume {
                lcn: mft_lcn,
                total_clusters,
            });
        }
        let mft_mirror_lcn = le_u64_at(sector, MFT_MIRROR_LCN_OFFSET).ok_or_else(too_short)?;
        if mft_mirror_lcn >= total_clusters {
            return Err(BootSectorError::MftMirrorOutsideVolume {
                lcn: mft_mirror_lcn,
                total_clusters,
            });
        }

        let file_raw = u8_at(sector, FILE_RECORD_SIZE_OFFSET).ok_or_else(too_short)?;
        let bytes_per_file_record = record_size(file_raw, bytes_per_cluster, MAX_FILE_RECORD_BYTES)
            .ok_or(BootSectorError::FileRecordSize(file_raw))?;
        let index_raw = u8_at(sector, INDEX_RECORD_SIZE_OFFSET).ok_or_else(too_short)?;
        let bytes_per_index_record =
            record_size(index_raw, bytes_per_cluster, MAX_INDEX_RECORD_BYTES)
                .ok_or(BootSectorError::IndexRecordSize(index_raw))?;

        let volume_serial = le_u64_at(sector, VOLUME_SERIAL_OFFSET).ok_or_else(too_short)?;

        Ok(BootSector {
            oem_id,
            bytes_per_sector,
            sectors_per_cluster,
            bytes_per_cluster,
            total_sectors,
            mft_lcn,
            mft_mirror_lcn,
            bytes_per_file_record,
            bytes_per_index_record,
            volume_serial,
        })
    }

    /// `total_sectors * bytes_per_sector`; `None` on overflow.
    pub fn volume_size_bytes(&self) -> Option<u64> {
        self.total_sectors
            .checked_mul(u64::from(self.bytes_per_sector))
    }

    /// Byte offset of `$MFT` record 0: `mft_lcn * bytes_per_cluster`; `None` on overflow.
    pub fn mft_offset_bytes(&self) -> Option<u64> {
        self.mft_lcn.checked_mul(self.bytes_per_cluster)
    }

    /// `total_sectors / sectors_per_cluster`.
    pub fn total_clusters(&self) -> u64 {
        // The fields are public, so a hand-built value may hold zero: do not panic.
        self.total_sectors
            .checked_div(u64::from(self.sectors_per_cluster))
            .unwrap_or(0)
    }
}

/// Decodes the sectors-per-cluster byte into (sectors, bytes) per cluster.
fn cluster_size(raw: u8, bytes_per_sector: u32) -> Result<(u32, u64), BootSectorError> {
    let too_large = BootSectorError::ClusterTooLarge {
        sectors_per_cluster_byte: raw,
    };
    let sectors = match raw {
        1..=0x80 if raw.is_power_of_two() => u32::from(raw),
        // Clusters above 64 KiB do not fit in a byte as a count: the byte is then a
        // negated exponent, 2^(256 - raw).
        0x81.. => match 1u32.checked_shl(256 - u32::from(raw)) {
            Some(sectors) => sectors,
            None => return Err(too_large),
        },
        _ => return Err(BootSectorError::SectorsPerCluster(raw)),
    };
    match u64::from(sectors).checked_mul(u64::from(bytes_per_sector)) {
        Some(bytes) if bytes <= MAX_CLUSTER_BYTES => Ok((sectors, bytes)),
        _ => Err(too_large),
    }
}

/// Decodes a record size byte. It is signed: positive is a number of clusters,
/// negative is the base-2 logarithm of the size in bytes, negated (used when a record
/// is smaller than a cluster). `None` if the size is not acceptable.
fn record_size(raw: u8, bytes_per_cluster: u64, max: u64) -> Option<u32> {
    let signed = raw.cast_signed();
    let size = if signed > 0 {
        u64::from(raw).checked_mul(bytes_per_cluster)?
    } else {
        // Zero gives a size of 1 here, which the range check below rejects.
        1u64.checked_shl(u32::from(signed.unsigned_abs()))?
    };
    if !size.is_power_of_two() || !(MIN_RECORD_BYTES..=max).contains(&size) {
        return None;
    }
    u32::try_from(size).ok()
}

/// Why a sector was rejected as an NTFS boot sector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootSectorError {
    /// Fewer than [`BOOT_SECTOR_LEN`] bytes were given.
    TooShort {
        /// Number of bytes given.
        len: usize,
    },
    /// The OEM id is not `"NTFS    "`.
    NotNtfs,
    /// The bytes 0x55 0xAA are not at offset 0x1FE.
    MissingEndMarker,
    /// Sector size that is not a power of two from 512 to 4096.
    BytesPerSector(u16),
    /// Sectors-per-cluster byte that is zero or not a power of two.
    SectorsPerCluster(u8),
    /// The cluster size would exceed 2 MiB.
    ClusterTooLarge {
        /// The sectors-per-cluster byte as stored on disk.
        sectors_per_cluster_byte: u8,
    },
    /// The volume has no sectors.
    ZeroTotalSectors,
    /// `$MFT` starts outside the volume.
    MftOutsideVolume {
        /// First cluster of `$MFT`.
        lcn: u64,
        /// Number of clusters in the volume.
        total_clusters: u64,
    },
    /// `$MFTMirr` starts outside the volume.
    MftMirrorOutsideVolume {
        /// First cluster of `$MFTMirr`.
        lcn: u64,
        /// Number of clusters in the volume.
        total_clusters: u64,
    },
    /// File record size byte that gives an unacceptable size.
    FileRecordSize(u8),
    /// Index record size byte that gives an unacceptable size.
    IndexRecordSize(u8),
}

impl fmt::Display for BootSectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { len } => write!(
                f,
                "boot sector too short: {len} bytes, need {BOOT_SECTOR_LEN}"
            ),
            Self::NotNtfs => f.write_str("not an NTFS boot sector (OEM id does not match)"),
            Self::MissingEndMarker => f.write_str("boot sector end marker 0x55AA is missing"),
            Self::BytesPerSector(value) => write!(f, "invalid bytes per sector: {value}"),
            Self::SectorsPerCluster(raw) => {
                write!(f, "invalid sectors per cluster byte: {raw:#04x}")
            }
            Self::ClusterTooLarge {
                sectors_per_cluster_byte,
            } => write!(
                f,
                "cluster size above 2 MiB (sectors per cluster byte {sectors_per_cluster_byte:#04x})"
            ),
            Self::ZeroTotalSectors => f.write_str("total sector count is zero"),
            Self::MftOutsideVolume {
                lcn,
                total_clusters,
            } => write!(
                f,
                "$MFT cluster {lcn} is outside the volume of {total_clusters} clusters"
            ),
            Self::MftMirrorOutsideVolume {
                lcn,
                total_clusters,
            } => write!(
                f,
                "$MFTMirr cluster {lcn} is outside the volume of {total_clusters} clusters"
            ),
            Self::FileRecordSize(raw) => write!(f, "invalid file record size byte: {raw:#04x}"),
            Self::IndexRecordSize(raw) => write!(f, "invalid index record size byte: {raw:#04x}"),
        }
    }
}

impl std::error::Error for BootSectorError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The values written into a synthetic boot sector.
    #[derive(Debug, Clone, Copy)]
    struct Params {
        bytes_per_sector: u16,
        cluster_byte: u8,
        total_sectors: u64,
        mft_lcn: u64,
        mft_mirror_lcn: u64,
        file_record_byte: u8,
        index_record_byte: u8,
        volume_serial: u64,
    }

    /// 512-byte sectors, 4 KiB clusters, 1 KiB file records, 4 KiB index records.
    fn params() -> Params {
        Params {
            bytes_per_sector: 512,
            cluster_byte: 8,
            total_sectors: 1 << 31,
            mft_lcn: 786_432,
            mft_mirror_lcn: 2,
            file_record_byte: 0xF6,
            index_record_byte: 1,
            volume_serial: 0x1234_5678_9ABC_DEF0,
        }
    }

    fn build(p: Params) -> [u8; BOOT_SECTOR_LEN] {
        let mut s = [0u8; BOOT_SECTOR_LEN];
        s[..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
        s[0x03..0x0B].copy_from_slice(NTFS_OEM_ID);
        s[0x0B..0x0D].copy_from_slice(&p.bytes_per_sector.to_le_bytes());
        s[0x0D] = p.cluster_byte;
        s[0x28..0x30].copy_from_slice(&p.total_sectors.to_le_bytes());
        s[0x30..0x38].copy_from_slice(&p.mft_lcn.to_le_bytes());
        s[0x38..0x40].copy_from_slice(&p.mft_mirror_lcn.to_le_bytes());
        s[0x40] = p.file_record_byte;
        s[0x44] = p.index_record_byte;
        s[0x48..0x50].copy_from_slice(&p.volume_serial.to_le_bytes());
        s[0x1FE..].copy_from_slice(&END_MARKER);
        s
    }

    fn parse(p: Params) -> Result<BootSector, BootSectorError> {
        BootSector::parse(&build(p))
    }

    #[test]
    fn parses_every_field_of_a_typical_volume() {
        let expected = BootSector {
            oem_id: *NTFS_OEM_ID,
            bytes_per_sector: 512,
            sectors_per_cluster: 8,
            bytes_per_cluster: 4096,
            total_sectors: 1 << 31,
            mft_lcn: 786_432,
            mft_mirror_lcn: 2,
            bytes_per_file_record: 1024,
            bytes_per_index_record: 4096,
            volume_serial: 0x1234_5678_9ABC_DEF0,
        };
        let boot = parse(params()).unwrap();
        assert_eq!(boot, expected);
        assert_eq!(boot.volume_size_bytes(), Some(1 << 40));
        assert_eq!(boot.mft_offset_bytes(), Some(786_432 * 4096));
        assert_eq!(boot.total_clusters(), 1 << 28);
    }

    #[test]
    fn accepts_more_than_one_sector_of_input() {
        let mut data = vec![0u8; 4096];
        data[..BOOT_SECTOR_LEN].copy_from_slice(&build(params()));
        assert!(BootSector::parse(&data).is_ok());
    }

    #[test]
    fn parses_4096_byte_sectors_with_4096_byte_file_records() {
        let boot = parse(Params {
            bytes_per_sector: 4096,
            cluster_byte: 1,
            total_sectors: 1 << 28,
            file_record_byte: 0xF4,
            ..params()
        })
        .unwrap();
        assert_eq!(boot.bytes_per_sector, 4096);
        assert_eq!(boot.bytes_per_cluster, 4096);
        assert_eq!(boot.bytes_per_file_record, 4096);
        assert_eq!(boot.volume_size_bytes(), Some(1 << 40));
    }

    #[test]
    fn parses_cluster_sizes_up_to_2_mib() {
        // (bytes per sector, cluster byte, sectors per cluster, bytes per cluster)
        let cases = [
            (512, 0x01, 1, 512),
            (512, 0x08, 8, 4096),
            (512, 0x80, 128, 64 * 1024),
            (4096, 0x10, 16, 64 * 1024),
            (512, 0xF9, 128, 64 * 1024),
            (512, 0xF4, 4096, 2 * 1024 * 1024),
            (4096, 0xF7, 512, 2 * 1024 * 1024),
        ];
        for (bytes_per_sector, cluster_byte, sectors, bytes) in cases {
            let boot = parse(Params {
                bytes_per_sector,
                cluster_byte,
                // The default $MFT cluster is outside a volume with 2 MiB clusters.
                mft_lcn: 4,
                file_record_byte: 0xF6,
                index_record_byte: 0xF4,
                ..params()
            })
            .unwrap();
            assert_eq!(boot.sectors_per_cluster, sectors);
            assert_eq!(boot.bytes_per_cluster, bytes);
        }
    }

    #[test]
    fn parses_record_sizes_given_as_cluster_counts() {
        // (cluster byte, record byte, record size) with 512-byte sectors.
        for (cluster_byte, record_byte, size) in [(1, 2, 1024), (1, 8, 4096), (8, 1, 4096)] {
            let boot = parse(Params {
                cluster_byte,
                file_record_byte: record_byte,
                index_record_byte: record_byte,
                ..params()
            })
            .unwrap();
            assert_eq!(boot.bytes_per_file_record, size);
            assert_eq!(boot.bytes_per_index_record, size);
        }
    }

    #[test]
    fn parses_record_sizes_at_the_limits() {
        let smallest = parse(Params {
            file_record_byte: 0xF7,
            index_record_byte: 0xF7,
            ..params()
        })
        .unwrap();
        assert_eq!(smallest.bytes_per_file_record, 512);
        assert_eq!(smallest.bytes_per_index_record, 512);

        let largest = parse(Params {
            file_record_byte: 0xF0,
            index_record_byte: 0xEC,
            ..params()
        })
        .unwrap();
        assert_eq!(largest.bytes_per_file_record, 64 * 1024);
        assert_eq!(largest.bytes_per_index_record, 1024 * 1024);
    }

    #[test]
    fn rejects_short_input() {
        let sector = build(params());
        for len in [0, 3, BOOT_SECTOR_LEN - 1] {
            assert_eq!(
                BootSector::parse(&sector[..len]),
                Err(BootSectorError::TooShort { len })
            );
        }
    }

    #[test]
    fn rejects_other_oem_id() {
        let mut sector = build(params());
        sector[0x07] = b'X';
        assert_eq!(BootSector::parse(&sector), Err(BootSectorError::NotNtfs));
    }

    #[test]
    fn rejects_missing_end_marker() {
        for offset in [0x1FE, 0x1FF] {
            let mut sector = build(params());
            sector[offset] = 0;
            assert_eq!(
                BootSector::parse(&sector),
                Err(BootSectorError::MissingEndMarker)
            );
        }
    }

    #[test]
    fn rejects_bad_sector_size() {
        for bytes_per_sector in [0, 256, 513, 1000, 8192] {
            assert_eq!(
                parse(Params {
                    bytes_per_sector,
                    ..params()
                }),
                Err(BootSectorError::BytesPerSector(bytes_per_sector))
            );
        }
    }

    #[test]
    fn rejects_bad_sectors_per_cluster() {
        for cluster_byte in [0, 3, 0x7F] {
            assert_eq!(
                parse(Params {
                    cluster_byte,
                    ..params()
                }),
                Err(BootSectorError::SectorsPerCluster(cluster_byte))
            );
        }
    }

    #[test]
    fn rejects_clusters_above_2_mib() {
        // 0x81 is an exponent of 127 (shift overflow), 0xE0 of 32, 0xF3 of 13.
        for (bytes_per_sector, cluster_byte) in
            [(512, 0x81), (512, 0xE0), (512, 0xF3), (4096, 0xF6)]
        {
            assert_eq!(
                parse(Params {
                    bytes_per_sector,
                    cluster_byte,
                    ..params()
                }),
                Err(BootSectorError::ClusterTooLarge {
                    sectors_per_cluster_byte: cluster_byte
                })
            );
        }
    }

    #[test]
    fn rejects_zero_total_sectors() {
        assert_eq!(
            parse(Params {
                total_sectors: 0,
                ..params()
            }),
            Err(BootSectorError::ZeroTotalSectors)
        );
    }

    #[test]
    fn rejects_mft_outside_the_volume() {
        let total_clusters = 1 << 28;
        assert!(
            parse(Params {
                mft_lcn: total_clusters - 1,
                ..params()
            })
            .is_ok()
        );
        assert_eq!(
            parse(Params {
                mft_lcn: total_clusters,
                ..params()
            }),
            Err(BootSectorError::MftOutsideVolume {
                lcn: total_clusters,
                total_clusters
            })
        );
    }

    #[test]
    fn rejects_mft_mirror_outside_the_volume() {
        assert_eq!(
            parse(Params {
                mft_mirror_lcn: u64::MAX,
                ..params()
            }),
            Err(BootSectorError::MftMirrorOutsideVolume {
                lcn: u64::MAX,
                total_clusters: 1 << 28
            })
        );
    }

    #[test]
    fn rejects_bad_file_record_size() {
        // Zero, 256 B, 128 KiB, 3 clusters, 32 clusters (128 KiB), shift overflow.
        for file_record_byte in [0, 0xF8, 0xEF, 3, 32, 0x80] {
            assert_eq!(
                parse(Params {
                    file_record_byte,
                    ..params()
                }),
                Err(BootSectorError::FileRecordSize(file_record_byte))
            );
        }
    }

    #[test]
    fn rejects_bad_index_record_size() {
        // Zero, 256 B, 2 MiB, 3 clusters, shift overflow.
        for index_record_byte in [0, 0xF8, 0xEB, 3, 0x80] {
            assert_eq!(
                parse(Params {
                    index_record_byte,
                    ..params()
                }),
                Err(BootSectorError::IndexRecordSize(index_record_byte))
            );
        }
    }

    #[test]
    fn sizes_that_overflow_are_none() {
        let total_sectors = u64::MAX;
        let boot = parse(Params {
            total_sectors,
            mft_lcn: total_sectors / 8 - 1,
            ..params()
        })
        .unwrap();
        assert_eq!(boot.volume_size_bytes(), None);
        assert_eq!(boot.mft_offset_bytes(), None);
    }

    #[test]
    fn total_clusters_of_a_hand_built_value_does_not_divide_by_zero() {
        let mut boot = parse(params()).unwrap();
        boot.sectors_per_cluster = 0;
        assert_eq!(boot.total_clusters(), 0);
    }

    #[test]
    fn errors_have_a_message() {
        let error: Box<dyn std::error::Error> = Box::new(BootSectorError::BytesPerSector(1000));
        assert_eq!(error.to_string(), "invalid bytes per sector: 1000");
    }

    #[test]
    fn detects_file_systems_by_signature() {
        let with = |offset: usize, signature: &[u8]| {
            let mut sector = [0u8; BOOT_SECTOR_LEN];
            sector[offset..offset + signature.len()].copy_from_slice(signature);
            detect_filesystem(&sector)
        };
        assert_eq!(with(3, b"NTFS    "), FsKind::Ntfs);
        assert_eq!(with(3, b"EXFAT   "), FsKind::ExFat);
        assert_eq!(with(3, b"ReFS"), FsKind::Refs);
        assert_eq!(with(0x52, b"FAT32   "), FsKind::Fat32);
        assert_eq!(with(0x36, b"FAT12   "), FsKind::Fat);
        assert_eq!(with(0x36, b"FAT16   "), FsKind::Fat);
        assert_eq!(with(3, b"MSDOS5.0"), FsKind::Unknown);
        assert_eq!(detect_filesystem(&[]), FsKind::Unknown);
        assert_eq!(detect_filesystem(b"\xEB\x52\x90NTFS"), FsKind::Unknown);
    }

    #[test]
    fn file_system_names() {
        let names = [
            (FsKind::Ntfs, "NTFS"),
            (FsKind::ExFat, "exFAT"),
            (FsKind::Fat32, "FAT32"),
            (FsKind::Fat, "FAT"),
            (FsKind::Refs, "ReFS"),
            (FsKind::Unknown, "unknown"),
        ];
        for (kind, name) in names {
            assert_eq!(kind.to_string(), name);
        }
    }

    /// splitmix64: a tiny seeded generator, so that a failure can be reproduced.
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        /// A value in `0..bound`; `bound` must not be zero.
        fn below(&mut self, bound: usize) -> usize {
            (self.next_u64() % bound as u64) as usize
        }

        fn byte(&mut self) -> u8 {
            (self.next_u64() >> 56) as u8
        }
    }

    const SEED: u64 = 0x5EED_0F5B_0075_EC70;

    /// What must hold for every accepted sector, whatever the input was.
    fn check_invariants(boot: &BootSector, case: usize) {
        let context = format!("seed {SEED:#x}, case {case}: {boot:?}");
        let sector = u64::from(boot.bytes_per_sector);
        let file_record = u64::from(boot.bytes_per_file_record);
        let index_record = u64::from(boot.bytes_per_index_record);

        assert!(sector.is_power_of_two(), "{context}");
        assert!((512..=4096).contains(&sector), "{context}");
        assert!(boot.sectors_per_cluster.is_power_of_two(), "{context}");
        assert_eq!(
            boot.bytes_per_cluster,
            sector * u64::from(boot.sectors_per_cluster),
            "{context}"
        );
        assert!(boot.bytes_per_cluster <= MAX_CLUSTER_BYTES, "{context}");
        assert!(file_record.is_power_of_two(), "{context}");
        assert!((512..=64 * 1024).contains(&file_record), "{context}");
        assert!(index_record.is_power_of_two(), "{context}");
        assert!((512..=1024 * 1024).contains(&index_record), "{context}");
        assert!(boot.total_sectors > 0, "{context}");
        assert!(boot.mft_lcn < boot.total_clusters(), "{context}");
        assert!(boot.mft_mirror_lcn < boot.total_clusters(), "{context}");

        assert_eq!(
            boot.volume_size_bytes(),
            boot.total_sectors.checked_mul(sector),
            "{context}"
        );
        assert_eq!(
            boot.mft_offset_bytes(),
            boot.mft_lcn.checked_mul(boot.bytes_per_cluster),
            "{context}"
        );
        if let Some(size) = boot.volume_size_bytes() {
            assert!(
                boot.mft_offset_bytes().is_some_and(|offset| offset < size),
                "{context}"
            );
        }
    }

    #[test]
    fn random_sectors_never_panic() {
        let mut rng = Rng(SEED);
        for case in 0..3000 {
            let mut sector = [0u8; BOOT_SECTOR_LEN];
            for byte in &mut sector {
                *byte = rng.byte();
            }
            // Purely random input almost never gets past the signature, so every
            // other case gets a valid frame around random fields.
            if case % 2 == 1 {
                sector[0x03..0x0B].copy_from_slice(NTFS_OEM_ID);
                sector[0x1FE..].copy_from_slice(&END_MARKER);
            }
            detect_filesystem(&sector);
            if let Ok(boot) = BootSector::parse(&sector) {
                check_invariants(&boot, case);
            }
        }
    }

    #[test]
    fn mutated_valid_sectors_never_panic() {
        let bases = [
            build(params()),
            build(Params {
                bytes_per_sector: 4096,
                cluster_byte: 1,
                total_sectors: 1 << 28,
                file_record_byte: 0xF4,
                ..params()
            }),
            build(Params {
                cluster_byte: 0xF4,
                mft_lcn: 4,
                index_record_byte: 0xF4,
                ..params()
            }),
        ];
        let mut rng = Rng(SEED);
        let mut accepted = 0;
        for case in 0..6000 {
            let mut sector = bases[rng.below(bases.len())];
            for _ in 0..=rng.below(4) {
                // Favor the parameter block, where mutations change what is parsed.
                let offset = if rng.below(4) == 0 {
                    rng.below(BOOT_SECTOR_LEN)
                } else {
                    rng.below(0x50)
                };
                sector[offset] = rng.byte();
            }
            detect_filesystem(&sector);
            if let Ok(boot) = BootSector::parse(&sector) {
                check_invariants(&boot, case);
                accepted += 1;
            }
        }
        // Otherwise the invariants above would not have been exercised.
        assert!(accepted > 100, "seed {SEED:#x}: only {accepted} accepted");
    }
}
