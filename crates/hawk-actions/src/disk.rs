//! What [`execute`](crate::execute) does to the disk, behind a trait so that its order of
//! steps can be tested without deleting anything.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use hawk_platform::fs::stat;
use hawk_platform::recycle_bin::{self, RecycledEntry};
use hawk_platform::winrt::{self, DeleteMode};
use hawk_platform::{DriveLetter, PlatformError};

use crate::check::{self, Checked, Stop, compare_item};
use crate::path::WinPath;
use crate::probe;
use crate::report::Refusal;
use crate::target::Target;

/// How long to wait for an item to vanish or for its record to appear. Normally both have
/// happened when the call returns.
const SETTLE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(100);

/// The result of asking Windows to delete something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Removal {
    /// Gone, and found in the Recycle Bin.
    Recycled(RecycledEntry),
    /// Gone, and not (or not looked for) in the Recycle Bin.
    Gone,
    /// A folder that is still there but no longer as it was.
    Partial(String),
    /// Still there, unchanged.
    Failed(String),
}

/// The `$I` files of a Recycle Bin.
pub(crate) type Records = HashSet<PathBuf>;

pub(crate) trait Disk {
    fn inspect(
        &self,
        path: &WinPath,
        target: &Target,
        cancel: &AtomicBool,
    ) -> Result<Checked, Stop>;
    /// Recycles a test item of `size` bytes in `folder`. Returns the length of the path of
    /// the folder in the Recycle Bin that it went to.
    fn probe(&self, folder: &WinPath, is_dir: bool, size: u64) -> Result<usize, Refusal>;
    /// The records now in the Recycle Bin of `drive`. Without them the record of a deletion
    /// could not be told from an older one.
    fn records(&self, drive: DriveLetter) -> Result<Records, Refusal>;
    /// Deletes an item at once. For the Recycle Bin, `before` are the records from before.
    fn remove(
        &self,
        path: &WinPath,
        target: &Target,
        mode: DeleteMode,
        before: &Records,
    ) -> Removal;
    fn still_recycled(&self, entry: &RecycledEntry) -> bool;
}

pub(crate) struct RealDisk;

impl Disk for RealDisk {
    fn inspect(
        &self,
        path: &WinPath,
        target: &Target,
        cancel: &AtomicBool,
    ) -> Result<Checked, Stop> {
        check::inspect(path, target, cancel)
    }

    fn probe(&self, folder: &WinPath, is_dir: bool, size: u64) -> Result<usize, Refusal> {
        probe::probe(folder, is_dir, size)
    }

    fn records(&self, drive: DriveLetter) -> Result<Records, Refusal> {
        recycle_bin::index_files(drive).map_err(|error| Refusal::ProbeFailed(error.to_string()))
    }

    fn remove(
        &self,
        path: &WinPath,
        target: &Target,
        mode: DeleteMode,
        before: &Records,
    ) -> Removal {
        let plain = path.plain();
        let verbatim = path.verbatim();
        let result = winrt::delete_item(&plain, target.is_dir, mode);
        if !vanished(&verbatim, result.is_ok()) {
            let error = match result {
                Ok(()) => "Windows reported success, but the item is still there".to_string(),
                Err(error) => error.to_string(),
            };
            let unchanged = compare_item(&verbatim, target, &AtomicBool::new(false)).is_ok();
            return if unchanged {
                Removal::Failed(error)
            } else {
                Removal::Partial(error)
            };
        }
        if mode == DeleteMode::Permanent {
            return Removal::Gone;
        }
        match find_new(path.drive, before, &plain) {
            Ok(Some(entry)) if is_same_item(&entry, target) => Removal::Recycled(entry),
            _ => Removal::Gone,
        }
    }

    fn still_recycled(&self, entry: &RecycledEntry) -> bool {
        stat(&entry.index_path).is_ok() && stat(&entry.data_path).is_ok()
    }
}

/// Whether nothing is at `path` any more, while its folder is still there: a drive that was
/// unplugged has deleted nothing. After a reported success a deletion may still be
/// completing, so this waits for a while.
pub(crate) fn vanished(path: &Path, wait: bool) -> bool {
    let started = Instant::now();
    loop {
        if stat(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
            && path.parent().is_some_and(|folder| stat(folder).is_ok())
        {
            return true;
        }
        if !wait || started.elapsed() >= SETTLE {
            return false;
        }
        thread::sleep(POLL);
    }
}

/// The record of a deletion made after `before` was listed.
pub(crate) fn find_new(
    drive: DriveLetter,
    before: &HashSet<PathBuf>,
    original: &Path,
) -> Result<Option<RecycledEntry>, PlatformError> {
    let started = Instant::now();
    loop {
        match recycle_bin::find_new_entry(drive, before, original) {
            Ok(None) if started.elapsed() < SETTLE => thread::sleep(POLL),
            other => return other,
        }
    }
}

/// Whether the data in the Recycle Bin is the item itself: moving keeps its times.
fn is_same_item(entry: &RecycledEntry, target: &Target) -> bool {
    stat(&entry.data_path).is_ok_and(|info| {
        info.is_dir == target.is_dir
            && !info.is_link
            && info.created == target.created
            && (info.is_dir || (info.size == target.size && info.modified == target.modified))
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::check::tests::TempDir;

    #[test]
    fn an_item_has_vanished_only_if_its_folder_is_there() {
        let temp = TempDir::new();
        let path = temp.0.join("a");
        fs::write(&path, b"a").expect("write");
        assert!(!vanished(&path, false));
        fs::remove_file(&path).expect("remove");
        assert!(vanished(&path, false));
        // As after the drive was unplugged.
        assert!(!vanished(&temp.0.join("gone").join("a"), false));
    }
}
