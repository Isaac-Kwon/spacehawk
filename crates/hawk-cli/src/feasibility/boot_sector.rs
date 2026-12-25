//! Check 3: the boot sector read with `seek_read`, and an aligned read further in.

use hawk_platform::volume::Volume;
use hawk_platform::{DriveLetter, winrt};
use hawk_scan::ntfs::boot::{BootSector, FsKind, detect_filesystem};

use crate::report::{Report, Verdict};

pub(super) fn run(drive: DriveLetter, report: &mut Report) -> Verdict {
    report.add("drive", drive);
    let volume = match Volume::open(drive) {
        Ok(volume) => volume,
        Err(error) if error.is_access_denied() => {
            return Verdict::Skip(
                "needs administrator rights (run this command from an elevated prompt)".to_string(),
            );
        }
        Err(error) => return Verdict::Fail(format!("cannot open the volume: {error}")),
    };
    let region = match volume.read_boot_region() {
        Ok(region) => region,
        Err(error) => return Verdict::Fail(format!("cannot read the boot region: {error}")),
    };
    report.add("boot_region_bytes", region.len());
    let kind = detect_filesystem(&region);
    report.add("filesystem", kind);
    if kind != FsKind::Ntfs {
        return Verdict::Skip("not an NTFS volume".to_string());
    }
    let boot = match BootSector::parse(&region) {
        Ok(boot) => boot,
        Err(error) => return Verdict::Fail(format!("cannot parse the boot sector: {error}")),
    };
    describe(&boot, report);

    let record = read_record_zero(&volume, &boot);
    if let Ok(record) = &record {
        report.add("mft_record0_read_bytes", record.len());
        report.add("mft_record0_signature", signature(record));
    }
    compare_with_winrt(drive, &boot, report);
    match record {
        Ok(record) if record.starts_with(b"FILE") => Verdict::Pass,
        Ok(_) => Verdict::Fail("MFT record 0 does not start with FILE".to_string()),
        Err(reason) => Verdict::Fail(reason),
    }
}

fn describe(boot: &BootSector, report: &mut Report) {
    report.add("oem_id", boot.oem_id.escape_ascii());
    report.add("bytes_per_sector", boot.bytes_per_sector);
    report.add("sectors_per_cluster", boot.sectors_per_cluster);
    report.add("bytes_per_cluster", boot.bytes_per_cluster);
    report.add("total_sectors", boot.total_sectors);
    report.add("total_clusters", boot.total_clusters());
    report.add("mft_lcn", boot.mft_lcn);
    report.add("mft_mirror_lcn", boot.mft_mirror_lcn);
    report.add("bytes_per_file_record", boot.bytes_per_file_record);
    report.add("bytes_per_index_record", boot.bytes_per_index_record);
    report.add("volume_serial", format!("0x{:016X}", boot.volume_serial));
    match boot.volume_size_bytes() {
        Some(size) => report.add("volume_size_bytes", size),
        None => report.add("volume_size_bytes", "overflow"),
    }
    match boot.mft_offset_bytes() {
        Some(offset) => report.add("mft_offset_bytes", offset),
        None => report.add("mft_offset_bytes", "overflow"),
    }
}

/// Reads the first MFT record, rounding its size up to whole sectors.
fn read_record_zero(volume: &Volume, boot: &BootSector) -> Result<Vec<u8>, String> {
    let offset = boot
        .mft_offset_bytes()
        .ok_or_else(|| "the MFT offset overflows".to_string())?;
    let sector = boot.bytes_per_sector;
    let len = usize::try_from(boot.bytes_per_file_record)
        .ok()
        .zip(usize::try_from(sector).ok())
        .and_then(|(record, sector)| record.checked_next_multiple_of(sector))
        .ok_or_else(|| "the file record size is out of range".to_string())?;
    volume
        .read_exact_at(offset, len, sector)
        .map_err(|error| format!("cannot read MFT record 0: {error}"))
}

/// `FILE`, or the first four bytes in hex.
fn signature(record: &[u8]) -> String {
    if record.starts_with(b"FILE") {
        return "FILE".to_string();
    }
    let bytes: Vec<String> = record
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02X}"))
        .collect();
    bytes.join(" ")
}

/// Informational only: the boot sector size should be close to what Windows reports.
fn compare_with_winrt(drive: DriveLetter, boot: &BootSector, report: &mut Report) {
    match winrt::volume_space(&drive.root()) {
        Ok((capacity, _free)) => {
            report.add("winrt_capacity_bytes", capacity);
            if let Some(size) = boot.volume_size_bytes() {
                report.add(
                    "boot_minus_winrt_bytes",
                    i128::from(size) - i128::from(capacity),
                );
            }
        }
        Err(error) => report.add("note", format!("WinRT capacity query failed: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::signature;

    #[test]
    fn shows_the_record_signature() {
        assert_eq!(signature(b"FILE0\0"), "FILE");
        assert_eq!(signature(b"BAAD\0"), "42 41 41 44");
        assert_eq!(signature(&[0, 1]), "00 01");
    }
}
