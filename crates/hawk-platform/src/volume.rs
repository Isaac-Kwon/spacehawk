//! Read-only, sector-aligned access to a volume (or, for tests and later milestones, to
//! an image file). Nothing here can write: scanning is read-only (KICKOFF rule 1).

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use crate::drive::DriveLetter;
use crate::error::PlatformError;

/// Largest single read [`Volume::read_exact_at`] accepts.
pub const MAX_READ_LEN: usize = 64 * 1024 * 1024;

/// Read sizes tried for the boot region. Each is a multiple of every common sector size.
const BOOT_REGION_LENS: [usize; 5] = [4096, 8192, 16384, 32768, 65536];

/// Checks that a read of `len` bytes at `offset` is aligned to `sector_size`, is no
/// longer than [`MAX_READ_LEN`] and does not run past the end of the offset range.
pub fn check_aligned(offset: u64, len: usize, sector_size: u32) -> Result<(), PlatformError> {
    let refuse = |why: &str| {
        Err(PlatformError::InvalidInput(format!(
            "{why} (offset {offset}, length {len}, sector size {sector_size})"
        )))
    };
    if !sector_size.is_power_of_two() {
        return refuse("sector size is not a power of two");
    }
    if len > MAX_READ_LEN {
        return refuse("read is too long");
    }
    let (Ok(sector), Ok(wide_len)) = (usize::try_from(sector_size), u64::try_from(len)) else {
        return refuse("value out of range");
    };
    if !offset.is_multiple_of(u64::from(sector_size)) || !len.is_multiple_of(sector) {
        return refuse("read is not sector aligned");
    }
    if offset.checked_add(wide_len).is_none() {
        return refuse("read runs past the largest offset");
    }
    Ok(())
}

/// A volume or image file opened for reading only.
#[derive(Debug)]
pub struct Volume {
    file: File,
}

impl Volume {
    /// Opens `\\.\X:`. Fails with access denied for standard users
    /// (see [`PlatformError::is_access_denied`]).
    pub fn open(drive: DriveLetter) -> Result<Self, PlatformError> {
        if cfg!(windows) {
            Self::open_file(&drive.volume_path())
        } else {
            Err(PlatformError::Unsupported)
        }
    }

    /// Opens a regular file, such as a file system image, with the same read interface.
    pub fn open_file(path: &Path) -> Result<Self, PlatformError> {
        let file = OpenOptions::new().read(true).open(path)?;
        Ok(Self { file })
    }

    /// Whether this process may open the volume, which is also how administrator rights
    /// are detected. `Ok(false)` means access denied; other failures are errors.
    pub fn can_open(drive: DriveLetter) -> Result<bool, PlatformError> {
        match Self::open(drive) {
            Ok(_) => Ok(true),
            Err(error) if error.is_access_denied() => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Reads the start of the volume before the sector size is known: 4096 bytes, or a
    /// larger power of two if the device rejects that as an invalid parameter.
    pub fn read_boot_region(&self) -> Result<Vec<u8>, PlatformError> {
        let mut refused = io::Error::from(io::ErrorKind::InvalidInput);
        for len in BOOT_REGION_LENS {
            let mut buffer = vec![0; len];
            match self.fill(0, &mut buffer) {
                Ok(()) => return Ok(buffer),
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => refused = error,
                Err(error) => return Err(error.into()),
            }
        }
        Err(refused.into())
    }

    /// Reads exactly `len` bytes at `offset`; both must be multiples of `sector_size`
    /// (take it from the boot sector).
    pub fn read_exact_at(
        &self,
        offset: u64,
        len: usize,
        sector_size: u32,
    ) -> Result<Vec<u8>, PlatformError> {
        check_aligned(offset, len, sector_size)?;
        let mut buffer = vec![0; len];
        self.fill(offset, &mut buffer)?;
        Ok(buffer)
    }

    /// Fills `buffer` from `offset`, looping on short reads.
    fn fill(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        let mut filled = 0;
        while let Some(rest) = buffer.get_mut(filled..).filter(|rest| !rest.is_empty()) {
            let position = u64::try_from(filled)
                .ok()
                .and_then(|done| offset.checked_add(done))
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
            match self.read_at(rest, position) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => filled += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_read(&self.file, buffer, offset)
    }

    #[cfg(unix)]
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(&self.file, buffer, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_alignment() {
        assert!(check_aligned(0, 512, 512).is_ok());
        assert!(check_aligned(8192, 4096, 4096).is_ok());
        assert!(check_aligned(512, 4096, 4096).is_err());
        assert!(check_aligned(4096, 512, 4096).is_err());
        assert!(check_aligned(0, 512, 0).is_err());
        assert!(check_aligned(0, 600, 600).is_err());
        assert!(check_aligned(0, MAX_READ_LEN + 512, 512).is_err());
        assert!(check_aligned(u64::MAX - 511, 512, 512).is_err());
    }

    #[test]
    fn reads_an_image_file() {
        let path =
            std::env::temp_dir().join(format!("spacehawk-volume-test-{}", std::process::id()));
        let data: Vec<u8> = (0..=u8::MAX).cycle().take(8192).collect();
        std::fs::write(&path, &data).expect("write image");
        let volume = Volume::open_file(&path).expect("open image");
        let boot = volume.read_boot_region().expect("boot region");
        let tail = volume.read_exact_at(7680, 512, 512).expect("last sector");
        let past_end = volume.read_exact_at(8192, 512, 512);
        drop(volume);
        std::fs::remove_file(&path).expect("remove image");
        assert_eq!(Some(boot.as_slice()), data.get(..4096));
        assert_eq!(Some(tail.as_slice()), data.get(7680..));
        assert!(past_end.is_err());
    }
}
