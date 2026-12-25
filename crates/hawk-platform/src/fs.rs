//! Directory listing and per-path metadata for the directory walker.
//!
//! Only metadata is read: links are never followed and file contents are never opened.
//! On Windows the attributes, size and times come from the directory entry itself. On
//! other platforms they are synthesized from portable metadata, so that code above this
//! crate can be tested there.

use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::io;
use std::path::Path;

/// Windows file attribute bits (`FILE_ATTRIBUTE_*`).
pub mod attr {
    pub const READONLY: u32 = 0x1;
    pub const HIDDEN: u32 = 0x2;
    pub const SYSTEM: u32 = 0x4;
    pub const DIRECTORY: u32 = 0x10;
    pub const ARCHIVE: u32 = 0x20;
    pub const SPARSE_FILE: u32 = 0x200;
    pub const REPARSE_POINT: u32 = 0x400;
    pub const COMPRESSED: u32 = 0x800;
    pub const OFFLINE: u32 = 0x1000;
    pub const RECALL_ON_OPEN: u32 = 0x4_0000;
    pub const PINNED: u32 = 0x8_0000;
    pub const UNPINNED: u32 = 0x10_0000;
    pub const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
}

/// Metadata of one file, folder or link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInfo {
    /// The final path component (for a root given to [`stat`], the whole path).
    pub name: OsString,
    /// Bits from [`attr`].
    pub attributes: u32,
    /// Logical size in bytes as the file system reports it.
    pub size: u64,
    /// Last write time in FILETIME ticks (100 ns since 1601-01-01 UTC), 0 if unknown.
    pub modified: u64,
    /// Creation time in FILETIME ticks, 0 if unknown.
    pub created: u64,
    /// True for directories and, on Windows, for directory symlinks and junctions.
    /// Other platforms report a link as not a directory, since the target is not read.
    pub is_dir: bool,
    /// True for symbolic links and junctions.
    pub is_link: bool,
}

/// The entries of one directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// The entries in the order the system returned them, without `.` and `..`.
    pub entries: Vec<EntryInfo>,
    /// Entries that could not be read and are therefore missing from `entries`.
    pub entry_errors: u32,
}

/// Lists a directory. Fails only if the directory itself cannot be opened; failures for
/// single entries are counted in [`Listing::entry_errors`].
pub fn list_dir(path: &Path) -> io::Result<Listing> {
    list_dir_until(path, &|| false).map(Option::unwrap_or_default)
}

/// [`list_dir`] that asks `stop` before every entry and gives up with `None` once it
/// returns true, because a huge folder takes seconds to list.
pub fn list_dir_until(path: &Path, stop: &dyn Fn() -> bool) -> io::Result<Option<Listing>> {
    let mut listing = Listing::default();
    for entry in fs::read_dir(path)? {
        if stop() {
            return Ok(None);
        }
        // `DirEntry::metadata` does not follow links.
        match entry.and_then(|entry| Ok((entry.file_name(), entry.metadata()?))) {
            Ok((name, metadata)) => listing.entries.push(imp::entry_info(name, &metadata)),
            Err(_) => listing.entry_errors = listing.entry_errors.saturating_add(1),
        }
    }
    Ok(Some(listing))
}

/// Metadata of one path, without following it if it is a link.
pub fn stat(path: &Path) -> io::Result<EntryInfo> {
    let metadata = fs::symlink_metadata(path)?;
    let name = path.file_name().unwrap_or(path.as_os_str()).to_os_string();
    Ok(imp::entry_info(name, &metadata))
}

/// A file name as UTF-16. Exact on Windows; lossy elsewhere.
pub fn name_to_wide(name: &OsStr) -> Vec<u16> {
    imp::name_to_wide(name)
}

/// The inverse of [`name_to_wide`]. Exact on Windows; lossy elsewhere.
pub fn wide_to_os(wide: &[u16]) -> OsString {
    imp::wide_to_os(wide)
}

#[cfg(windows)]
mod imp {
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::MetadataExt;

    use super::{EntryInfo, Metadata, attr};

    pub fn entry_info(name: OsString, metadata: &Metadata) -> EntryInfo {
        let attributes = metadata.file_attributes();
        EntryInfo {
            name,
            attributes,
            size: metadata.file_size(),
            modified: metadata.last_write_time(),
            created: metadata.creation_time(),
            is_dir: attributes & attr::DIRECTORY != 0,
            // True for every name-surrogate reparse point: symlinks and junctions.
            is_link: metadata.file_type().is_symlink(),
        }
    }

    pub fn name_to_wide(name: &OsStr) -> Vec<u16> {
        name.encode_wide().collect()
    }

    pub fn wide_to_os(wide: &[u16]) -> OsString {
        OsString::from_wide(wide)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::ffi::{OsStr, OsString};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{EntryInfo, Metadata, attr};

    /// FILETIME ticks between 1601-01-01 and 1970-01-01.
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

    pub fn entry_info(name: OsString, metadata: &Metadata) -> EntryInfo {
        let is_dir = metadata.is_dir();
        let is_link = metadata.file_type().is_symlink();
        let mut attributes = 0;
        if is_dir {
            attributes |= attr::DIRECTORY;
        }
        if is_link {
            attributes |= attr::REPARSE_POINT;
        }
        if metadata.permissions().readonly() {
            attributes |= attr::READONLY;
        }
        EntryInfo {
            name,
            attributes,
            // Windows reports 0 for directories and links.
            size: if is_dir || is_link { 0 } else { metadata.len() },
            modified: ticks(metadata.modified().ok()),
            created: ticks(metadata.created().ok()),
            is_dir,
            is_link,
        }
    }

    /// FILETIME ticks of a time, or 0 if it is unknown or does not fit.
    fn ticks(time: Option<SystemTime>) -> u64 {
        time.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|since| u64::try_from(since.as_nanos() / 100).ok())
            .and_then(|since| since.checked_add(UNIX_EPOCH_TICKS))
            .unwrap_or(0)
    }

    pub fn name_to_wide(name: &OsStr) -> Vec<u16> {
        name.to_string_lossy().encode_utf16().collect()
    }

    pub fn wide_to_os(wide: &[u16]) -> OsString {
        OsString::from(String::from_utf16_lossy(wide))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    /// A new folder under the temp directory, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "hawk-platform-fs-{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            // Does not follow links or junctions.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn find<'a>(listing: &'a Listing, name: &str) -> &'a EntryInfo {
        listing
            .entries
            .iter()
            .find(|entry| entry.name == OsStr::new(name))
            .unwrap()
    }

    #[test]
    fn lists_files_and_folders_with_sizes() {
        let temp = TempDir::new();
        fs::write(temp.0.join("file.bin"), [7u8; 1234]).unwrap();
        fs::create_dir(temp.0.join("folder")).unwrap();

        let listing = list_dir(&temp.0).unwrap();
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.entry_errors, 0);

        let file = find(&listing, "file.bin");
        assert_eq!(file.size, 1234);
        assert!(!file.is_dir && !file.is_link);
        assert_eq!(file.attributes & attr::DIRECTORY, 0);
        // Later than 1970-01-01 in FILETIME ticks.
        assert!(file.modified > 116_444_736_000_000_000);

        let folder = find(&listing, "folder");
        assert!(folder.is_dir && !folder.is_link);
        assert_ne!(folder.attributes & attr::DIRECTORY, 0);
    }

    #[test]
    fn listing_stops_when_asked() {
        let temp = TempDir::new();
        for name in ["a", "b", "c"] {
            fs::write(temp.0.join(name), b"").unwrap();
        }
        let asked = AtomicU32::new(0);
        let stop = || asked.fetch_add(1, Ordering::Relaxed) == 1;
        assert_eq!(list_dir_until(&temp.0, &stop).unwrap(), None);
        assert_eq!(asked.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn stat_names_the_final_component() {
        let temp = TempDir::new();
        let path = temp.0.join("one.txt");
        fs::write(&path, b"abc").unwrap();
        let info = stat(&path).unwrap();
        assert_eq!(info.name, OsStr::new("one.txt"));
        assert_eq!(info.size, 3);
        assert!(stat(&temp.0.join("missing")).is_err());
        assert!(list_dir(&temp.0.join("missing")).is_err());
    }

    #[test]
    fn names_round_trip() {
        for name in ["plain.txt", "\u{d55c}\u{ae00} \u{1f600}.dat", ""] {
            let wide = name_to_wide(OsStr::new(name));
            assert_eq!(wide, name.encode_utf16().collect::<Vec<u16>>());
            assert_eq!(wide_to_os(&wide), OsStr::new(name));
        }
    }

    #[cfg(windows)]
    #[test]
    fn reports_a_file_symlink_as_a_link() {
        /// `ERROR_PRIVILEGE_NOT_HELD`.
        const NO_PRIVILEGE: i32 = 1314;

        let temp = TempDir::new();
        let target = temp.0.join("target.txt");
        fs::write(&target, b"abc").unwrap();
        match std::os::windows::fs::symlink_file(&target, temp.0.join("link.txt")) {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(NO_PRIVILEGE) => {
                eprintln!("skipped: no privilege to create symbolic links");
                return;
            }
            Err(error) => panic!("symlink_file failed: {error}"),
        }
        let listing = list_dir(&temp.0).unwrap();
        let link = find(&listing, "link.txt");
        assert!(link.is_link && !link.is_dir);
        assert_ne!(link.attributes & attr::REPARSE_POINT, 0);
        assert!(stat(&temp.0.join("link.txt")).unwrap().is_link);
    }

    #[cfg(windows)]
    #[test]
    fn reports_a_junction_as_a_directory_link() {
        let temp = TempDir::new();
        let target = temp.0.join("target");
        fs::create_dir(&target).unwrap();
        let link = temp.0.join("junction");
        crate::launch::make_junction(&link, &target).unwrap();

        let listing = list_dir(&temp.0).unwrap();
        let entry = find(&listing, "junction");
        assert!(entry.is_link && entry.is_dir);
        assert_ne!(entry.attributes & attr::REPARSE_POINT, 0);
        let info = stat(&link).unwrap();
        assert!(info.is_link && info.is_dir);
        // Removes the junction itself, not its target.
        fs::remove_dir(&link).unwrap();
        assert!(target.is_dir());
    }

    #[cfg(windows)]
    #[test]
    fn keeps_a_lone_surrogate_in_a_name() {
        let temp = TempDir::new();
        let wide = [u16::from(b'a'), 0xD800, u16::from(b'b')];
        let name = wide_to_os(&wide);
        fs::write(temp.0.join(&name), b"x").unwrap();
        let listing = list_dir(&temp.0).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(name_to_wide(&listing.entries[0].name), wide);
    }

    #[cfg(windows)]
    #[test]
    fn lists_a_path_longer_than_260_characters() {
        let temp = TempDir::new();
        let mut deep = temp.0.clone();
        for _ in 0..8 {
            deep.push("d".repeat(40));
        }
        assert!(deep.as_os_str().len() > 260);
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("leaf.txt"), b"leaf").unwrap();
        let listing = list_dir(&deep).unwrap();
        assert_eq!(find(&listing, "leaf.txt").size, 4);
        assert_eq!(stat(&deep.join("leaf.txt")).unwrap().size, 4);
    }
}
