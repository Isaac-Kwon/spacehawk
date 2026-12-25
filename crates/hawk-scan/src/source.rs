//! Where the directory walker gets its information from.

use std::io;
use std::path::Path;

use hawk_platform::fs::{EntryInfo, Listing};
use hawk_platform::volume::Volume;
use hawk_platform::{DriveLetter, winrt};

/// A file system as the walker sees it: metadata only, never file contents.
pub trait DirSource: Sync {
    /// The entries of a folder. Links among them are reported, not followed.
    fn list(&self, path: &Path) -> io::Result<Listing>;

    /// Like [`list`](Self::list), but gives up with `None` soon after `stop` returns true.
    /// The default asks only once the whole folder has been listed.
    fn list_until(&self, path: &Path, stop: &dyn Fn() -> bool) -> io::Result<Option<Listing>> {
        let listing = self.list(path)?;
        Ok((!stop()).then_some(listing))
    }

    /// Information about one path, without following a link.
    fn stat(&self, path: &Path) -> io::Result<EntryInfo>;

    /// The exact allocated size of a file, if it can be found.
    fn allocation_size(&self, path: &Path) -> Option<u64>;

    /// The first bytes of the volume holding `path`, if it may be opened.
    fn boot_region(&self, _path: &Path) -> Option<Vec<u8>> {
        None
    }

    /// The name of the file system holding `path`, such as `NTFS`, if known.
    fn file_system(&self, _path: &Path) -> Option<String> {
        None
    }
}

/// The real file system, through `hawk-platform`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlatformSource;

impl DirSource for PlatformSource {
    fn list(&self, path: &Path) -> io::Result<Listing> {
        hawk_platform::fs::list_dir(path)
    }

    fn list_until(&self, path: &Path, stop: &dyn Fn() -> bool) -> io::Result<Option<Listing>> {
        hawk_platform::fs::list_dir_until(path, stop)
    }

    fn stat(&self, path: &Path) -> io::Result<EntryInfo> {
        hawk_platform::fs::stat(path)
    }

    fn allocation_size(&self, path: &Path) -> Option<u64> {
        // WinRT takes plain paths only, in which a trailing dot or space is dropped, so
        // the answer could be that of a different file.
        let name = path.file_name()?.as_encoded_bytes();
        if matches!(name.last(), Some(b'.' | b' ')) {
            return None;
        }
        winrt::file_allocation_size(path).ok()
    }

    fn boot_region(&self, path: &Path) -> Option<Vec<u8>> {
        let drive = DriveLetter::of_path(path)?;
        Volume::open(drive).ok()?.read_boot_region().ok()
    }

    fn file_system(&self, path: &Path) -> Option<String> {
        winrt::volume_file_system(path).ok()
    }
}
