//! Files that spacehawk keeps for itself, such as snapshots.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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
    None
}

/// The regular files with this extension (without the dot, ignoring ASCII case) directly in
/// a folder, newest first. A folder that does not exist has none.
pub fn list(_folder: &Path, _extension: &str) -> io::Result<Vec<StoredFile>> {
    Ok(Vec::new())
}

/// Writes a new file completely or not at all. Creates the folder if needed. Never replaces
/// a file: if `name` is taken, a number is added to the stem. `name` must be a plain file name.
pub fn write_new(
    _folder: &Path,
    _name: &str,
    _write: &mut dyn FnMut(&mut dyn Write) -> io::Result<()>,
) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Opens one of our files for reading. Refuses anything but a regular file.
pub fn open(path: &Path) -> io::Result<File> {
    File::open(path)
}
