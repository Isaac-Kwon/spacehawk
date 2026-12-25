//! Files that spacehawk keeps for itself, such as snapshots.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use crate::fs::attr;

/// The most files that [`list`] returns.
const MAX_LISTED: usize = 10_000;
/// The highest number that [`write_new`] adds to a name.
const MAX_NUMBER: u32 = 9_999;
/// How many names for the temporary file are tried.
const MAX_TEMPORARY: u32 = 1_000;
const TEMPORARY_PREFIX: &str = ".spacehawk-";
const TEMPORARY_SUFFIX: &str = ".tmp";

/// A file of ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    pub path: PathBuf,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

/// `%LOCALAPPDATA%\spacehawk\snapshots`, whether or not it exists. `None` if the
/// environment does not name an absolute folder.
pub fn snapshot_folder() -> Option<PathBuf> {
    snapshot_folder_in(std::env::var_os("LOCALAPPDATA"))
}

fn snapshot_folder_in(local_app_data: Option<OsString>) -> Option<PathBuf> {
    let base = PathBuf::from(local_app_data?);
    base.is_absolute()
        .then(|| base.join("spacehawk").join("snapshots"))
}

/// The regular files with this extension (without the dot, ignoring ASCII case) directly in
/// a folder, newest first, then by name. A folder that does not exist has none.
///
/// Links, folders and leftovers of interrupted writes are left out, and so is a file whose
/// metadata cannot be read. Stops after 10,000 files, in the order of the file system.
pub fn list(folder: &Path, extension: &str) -> io::Result<Vec<StoredFile>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        if files.len() >= MAX_LISTED {
            break;
        }
        let path = entry?.path();
        let wanted = path
            .extension()
            .is_some_and(|found| found.eq_ignore_ascii_case(extension));
        if !wanted || path.file_name().is_some_and(is_temporary) {
            continue;
        }
        // Not `DirEntry::metadata`: for a file that was put in place as a hard link, the
        // directory entry on NTFS may hold an old size and time.
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_file() {
            files.push(StoredFile {
                path,
                len: metadata.len(),
                modified: metadata.modified().ok(),
            });
        }
    }
    files.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(files)
}

/// Writes a new file completely or not at all. Creates the folder if needed. Never replaces
/// a file: if `name` is taken, a number is added to the stem. `name` must be a plain file name.
///
/// `write` is called once and need not buffer. The data goes to a temporary file in the same
/// folder, which then gets its final name as a hard link. Creating a link fails if the name
/// exists, in one step, so two processes cannot take the same name, and the name never shows
/// an unfinished file. `std::fs::rename` would replace an existing file, and reserving the
/// name first would leave an empty file there after a crash. The price is that the file
/// system must support hard links (NTFS does, FAT does not); otherwise this fails.
pub fn write_new(
    folder: &Path,
    name: &str,
    write: &mut dyn FnMut(&mut dyn Write) -> io::Result<()>,
) -> io::Result<PathBuf> {
    check_name(name)?;
    fs::create_dir_all(folder)?;
    // Declared before the writer, so that the file is closed before it is removed.
    let (temporary, file) = create_temporary(folder)?;
    let mut writer = BufWriter::new(file);
    write(&mut writer)?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);

    for number in 1..=MAX_NUMBER {
        let path = folder.join(numbered(name, number));
        match fs::hard_link(&temporary.0, &path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Opens one of our files for reading. Refuses anything but a regular file, and a file whose
/// contents are online only, because reading it would start a download.
pub fn open(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid("not a regular file"));
    }
    if is_online_only(crate::fs::stat(path)?.attributes) {
        return Err(invalid("the contents of the file are online only"));
    }
    File::open(path)
}

fn is_online_only(attributes: u32) -> bool {
    attributes & (attr::OFFLINE | attr::RECALL_ON_OPEN | attr::RECALL_ON_DATA_ACCESS) != 0
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// The temporary name of a file being written, removed on drop.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        // If this fails, `list` ignores the leftover.
        let _ = fs::remove_file(&self.0);
    }
}

fn create_temporary(folder: &Path) -> io::Result<(Temporary, File)> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    for _ in 0..MAX_TEMPORARY {
        let path = folder.join(format!(
            "{TEMPORARY_PREFIX}{}-{}{TEMPORARY_SUFFIX}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match File::create_new(&path) {
            Ok(file) => return Ok((Temporary(path), file)),
            // A leftover of an earlier process with the same number.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn is_temporary(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_lowercase();
    name.starts_with(TEMPORARY_PREFIX) && name.ends_with(TEMPORARY_SUFFIX)
}

/// `name` for number 1, then `stem (2).ext` and so on.
fn numbered(name: &str, number: u32) -> String {
    if number <= 1 {
        return name.to_owned();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem} ({number}).{extension}"),
        _ => format!("{name} ({number})"),
    }
}

/// Accepts only names that Windows takes literally, on every platform.
fn check_name(name: &str) -> io::Result<()> {
    if name.is_empty() {
        return Err(invalid("the file name is empty"));
    }
    if name
        .chars()
        .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return Err(invalid("the file name has a character that is not allowed"));
    }
    // Includes `.` and `..`.
    if name.ends_with(['.', ' ']) {
        return Err(invalid("the file name ends with a dot or a space"));
    }
    if is_device(name) {
        return Err(invalid("the file name is reserved by Windows"));
    }
    if is_temporary(OsStr::new(name)) {
        return Err(invalid("the file name is reserved for temporary files"));
    }
    Ok(())
}

/// Whether Windows takes the name for a device, with any extension.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    let port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    // Windows also counts the superscript digits.
    port.is_some_and(|digit| {
        let mut chars = digit.chars();
        matches!(
            (chars.next(), chars.next()),
            (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::time::{Duration, UNIX_EPOCH};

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
                "hawk-platform-app-files-{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn count(&self) -> usize {
            fs::read_dir(&self.0).unwrap().count()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            // Does not follow links or junctions.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn save(folder: &Path, name: &str, data: &[u8]) -> io::Result<PathBuf> {
        write_new(folder, name, &mut |out| out.write_all(data))
    }

    fn names(files: &[StoredFile]) -> Vec<&str> {
        files
            .iter()
            .map(|file| file.path.file_name().unwrap().to_str().unwrap())
            .collect()
    }

    #[test]
    fn the_snapshot_folder_needs_an_absolute_base() {
        assert_eq!(snapshot_folder_in(None), None);
        assert_eq!(snapshot_folder_in(Some("".into())), None);
        assert_eq!(snapshot_folder_in(Some("relative".into())), None);
        let base = std::env::temp_dir();
        assert_eq!(
            snapshot_folder_in(Some(base.clone().into())),
            Some(base.join("spacehawk").join("snapshots"))
        );
    }

    #[test]
    fn a_written_file_can_be_listed_and_read() {
        let temp = TempDir::new();
        let folder = temp.0.join("a").join("b");
        let path = save(&folder, "\u{d55c}\u{ae00}.hawk", b"data").unwrap();
        assert_eq!(path, folder.join("\u{d55c}\u{ae00}.hawk"));

        let files = list(&folder, "HAWK").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!((&files[0].path, files[0].len), (&path, 4));
        assert!(files[0].modified.is_some());

        let mut data = Vec::new();
        open(&path).unwrap().read_to_end(&mut data).unwrap();
        assert_eq!(data, b"data");
        // The temporary file is gone.
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn a_taken_name_gets_a_number_and_nothing_is_replaced() {
        let temp = TempDir::new();
        fs::write(temp.0.join("s.hawk"), b"old").unwrap();
        // A folder takes a name as well.
        fs::create_dir(temp.0.join("s (2).hawk")).unwrap();
        let path = save(&temp.0, "s.hawk", b"new").unwrap();
        assert_eq!(path, temp.0.join("s (3).hawk"));
        assert_eq!(fs::read(temp.0.join("s.hawk")).unwrap(), b"old");
        assert_eq!(fs::read(path).unwrap(), b"new");
        assert_eq!(temp.count(), 3);
    }

    #[test]
    fn numbers_go_before_the_last_extension() {
        assert_eq!(numbered("a.hawk", 1), "a.hawk");
        assert_eq!(numbered("a.b.hawk", 2), "a.b (2).hawk");
        assert_eq!(numbered("plain", 3), "plain (3)");
        assert_eq!(numbered(".hidden", 2), ".hidden (2)");
    }

    #[test]
    fn writers_at_the_same_time_get_different_names() {
        const WRITERS: u8 = 8;
        let temp = TempDir::new();
        let barrier = std::sync::Barrier::new(usize::from(WRITERS));
        let mut paths: Vec<PathBuf> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..WRITERS)
                .map(|id| {
                    let (folder, barrier) = (&temp.0, &barrier);
                    scope.spawn(move || {
                        let path = write_new(folder, "s.hawk", &mut |out| {
                            out.write_all(&[id; 100])?;
                            barrier.wait();
                            Ok(())
                        })
                        .unwrap();
                        assert_eq!(fs::read(&path).unwrap(), [id; 100]);
                        path
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), usize::from(WRITERS));
        assert_eq!(temp.count(), usize::from(WRITERS));
    }

    #[test]
    fn an_error_or_a_panic_while_writing_leaves_nothing() {
        let temp = TempDir::new();
        let error = write_new(&temp.0, "s.hawk", &mut |out| {
            out.write_all(&[1; 100_000])?;
            Err(io::ErrorKind::StorageFull.into())
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(temp.count(), 0);

        let result = catch_unwind(AssertUnwindSafe(|| {
            write_new(&temp.0, "s.hawk", &mut |out| {
                out.write_all(&[1; 100_000])?;
                panic!("expected by the test")
            })
        }));
        assert!(result.is_err());
        assert_eq!(temp.count(), 0);
    }

    #[test]
    fn names_that_are_not_plain_are_refused() {
        let temp = TempDir::new();
        let folder = temp.0.join("not created");
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "/a",
            "a:b",
            "C:a",
            "a*",
            "a?",
            "a\0b",
            "a\n",
            "a.",
            "a ",
            "NUL",
            "nul.hawk",
            "Con .hawk",
            "com1.tar.gz",
            "LPT\u{b2}",
            "conout$",
            ".spacehawk-1-2.tmp",
        ] {
            let error = save(&folder, name, b"").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
        assert!(!folder.exists());
        for name in ["com.hawk", "COM10", "console", "a b.hawk", ".hawk"] {
            check_name(name).unwrap();
        }
    }

    #[test]
    fn lists_only_our_files_newest_first_then_by_name() {
        let temp = TempDir::new();
        for (name, seconds) in [
            ("old.hawk", 1),
            ("b.hawk", 9),
            ("a.hawk", 9),
            ("new.HAWK", 20),
        ] {
            let file = File::create_new(temp.0.join(name)).unwrap();
            let time = UNIX_EPOCH + Duration::from_secs(1_000_000_000 + seconds);
            file.set_modified(time).unwrap();
        }
        fs::write(temp.0.join("other.txt"), b"").unwrap();
        fs::write(temp.0.join("hawk"), b"").unwrap();
        fs::write(temp.0.join(".spacehawk-1-2.tmp"), b"").unwrap();
        fs::create_dir(temp.0.join("folder.hawk")).unwrap();

        let files = list(&temp.0, "hawk").unwrap();
        assert_eq!(names(&files), ["new.HAWK", "a.hawk", "b.hawk", "old.hawk"]);
        assert!(list(&temp.0, "tmp").unwrap().is_empty());
        assert!(list(&temp.0.join("missing"), "hawk").unwrap().is_empty());
    }

    #[test]
    fn opens_only_regular_files() {
        let temp = TempDir::new();
        let error = open(&temp.0).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let error = open(&temp.0.join("missing")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_neither_listed_nor_opened() {
        let temp = TempDir::new();
        let target = save(&temp.0, "target.hawk", b"data").unwrap();
        let link = temp.0.join("link.hawk");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(names(&list(&temp.0, "hawk").unwrap()), ["target.hawk"]);
        let error = open(&link).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_marked_offline_is_not_opened() {
        use std::os::windows::fs::OpenOptionsExt;

        let temp = TempDir::new();
        let path = temp.0.join("offline.hawk");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .attributes(attr::OFFLINE)
            .open(&path)
            .unwrap();
        let error = open(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn recognizes_online_only_attributes() {
        for online in [
            attr::OFFLINE,
            attr::RECALL_ON_OPEN,
            attr::RECALL_ON_DATA_ACCESS,
        ] {
            assert!(is_online_only(online | attr::ARCHIVE));
        }
        assert!(!is_online_only(attr::ARCHIVE | attr::PINNED | attr::HIDDEN));
    }
}
