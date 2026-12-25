//! Testing with an item of our own whether Windows recycles in a folder.
//!
//! `DeleteAsync` does not say whether it recycled or deleted permanently. Folders without
//! a working Recycle Bin, a Recycle Bin that is switched off and items larger than its
//! limit all look like success. The limit is set per user and drive, and its default is
//! documented only as "not contractual"
//! (<https://devblogs.microsoft.com/oldnewthing/20140701-00/?p=603>); reading the setting
//! would need Win32. So the limit is tested too, with a file of the size in question. Such
//! a file is only allocated, not written.
//!
//! Known side effects: the modified time of the folder changes, programs that watch it
//! (synchronization, virus scanners) see the test item, and Windows may empty the oldest
//! items out of the Recycle Bin to make room, as it would for the real items.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hawk_platform::fs::{list_dir, name_to_wide, stat};
use hawk_platform::recycle_bin::{self, RecycledEntry};
use hawk_platform::winrt::{self, DeleteMode};

use crate::disk::{find_new, vanished};
use crate::path::WinPath;
use crate::report::Refusal;

/// The name of the file inside a test folder.
const INNER_NAME: &str = "probe.tmp";
/// Test items up to this size are made without looking at the free space.
const SMALL: u64 = 1024 * 1024;
/// Free space that a large test item leaves alone, or half of it if there is less. A full
/// drive is where deleting is needed most.
const RESERVE: u64 = 1024 * 1024 * 1024;

/// Recycles a test file (or a folder with a test file) of `size` bytes in `folder` and
/// removes it from the Recycle Bin again. Returns the length of the path of the Recycle
/// Bin folder it went to.
pub(crate) fn probe(folder: &WinPath, is_dir: bool, size: u64) -> Result<usize, Refusal> {
    let failed = Refusal::ProbeFailed;
    let unique = unique();
    let marker = format!("spacehawk Recycle Bin test {unique}").into_bytes();
    let size = size.max(u64::try_from(marker.len()).unwrap_or(u64::MAX));
    if size > SMALL {
        let root = folder.drive.root();
        let (_, free) = winrt::volume_space(&root).map_err(|error| failed(error.to_string()))?;
        if !has_room(free, size) {
            return Err(Refusal::NoRoomToTest { needed: size });
        }
    }
    let path = folder
        .join(&format!("spacehawk-probe-{unique}.tmp"))
        .map_err(|problem| failed(problem.to_string()))?;
    let before =
        recycle_bin::index_files(folder.drive).map_err(|error| failed(error.to_string()))?;

    let item = Item {
        path: path.verbatim(),
        is_dir,
        marker,
        size,
    };
    item.create().map_err(|error| failed(error.to_string()))?;
    let result = winrt::delete_item(&path.plain(), is_dir, DeleteMode::Recycle);
    if !vanished(&item.path, result.is_ok()) {
        let error = result.map_or_else(
            |error| error.to_string(),
            |()| "the test item was not removed".to_string(),
        );
        item.remove_from(&item.path);
        return Err(failed(error));
    }
    let entry = find_new(folder.drive, &before, &path.plain())
        .map_err(|error| failed(error.to_string()))?
        .ok_or(Refusal::NotRecyclable)?;
    if !item.is_at(&entry.data_path) {
        return Err(failed("the Recycle Bin holds something else".to_string()));
    }
    if !item.remove_entry(&entry) {
        return Err(failed(
            "the test item cannot be removed from the Recycle Bin".to_string(),
        ));
    }
    let bin = entry
        .index_path
        .parent()
        .ok_or_else(|| failed("the Recycle Bin folder is unknown".to_string()))?;
    Ok(name_to_wide(bin.as_os_str()).len())
}

fn has_room(free: u64, size: u64) -> bool {
    free.checked_sub(size)
        .is_some_and(|left| left >= RESERVE.min(free / 2))
}

/// A test item. Everything here touches only what it created.
struct Item {
    path: PathBuf,
    is_dir: bool,
    /// The first bytes of the file, unique to this item.
    marker: Vec<u8>,
    size: u64,
}

impl Item {
    fn file_in(&self, path: &Path) -> PathBuf {
        if self.is_dir {
            path.join(INNER_NAME)
        } else {
            path.to_path_buf()
        }
    }

    /// Creates the item, or leaves nothing behind.
    fn create(&self) -> io::Result<()> {
        if self.is_dir {
            fs::create_dir(&self.path)?;
        }
        let file_path = self.file_in(&self.path);
        let result = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file_path)
            .and_then(|file| {
                self.fill(file).inspect_err(|_| {
                    // `create_new` succeeded, so this is our file.
                    let _ = fs::remove_file(&file_path);
                })
            });
        if result.is_err() && self.is_dir {
            // Removes only an empty folder.
            let _ = fs::remove_dir(&self.path);
        }
        result
    }

    /// Takes the file so that it is closed on return.
    fn fill(&self, mut file: File) -> io::Result<()> {
        file.write_all(&self.marker)?;
        file.set_len(self.size)
    }

    /// Whether the thing at `path` is this item: size, first bytes and nothing else in it.
    fn is_at(&self, path: &Path) -> bool {
        let Ok(info) = stat(path) else { return false };
        if info.is_link || info.is_dir != self.is_dir {
            return false;
        }
        if self.is_dir && !list_dir(path).is_ok_and(|listing| listing.entries.len() == 1) {
            return false;
        }
        let file_path = self.file_in(path);
        let same_size = stat(&file_path)
            .is_ok_and(|info| !info.is_link && !info.is_dir && info.size == self.size);
        same_size && self.has_marker(&file_path).unwrap_or(false)
    }

    fn has_marker(&self, path: &Path) -> io::Result<bool> {
        let mut start = vec![0; self.marker.len()];
        File::open(path)?.read_exact(&mut start)?;
        Ok(start == self.marker)
    }

    /// Removes the item from `path` if it is there and is ours.
    fn remove_from(&self, path: &Path) -> bool {
        if !self.is_at(path) || fs::remove_file(self.file_in(path)).is_err() {
            return false;
        }
        // Not recursive: a folder that got something else in the meantime stays.
        !self.is_dir || fs::remove_dir(path).is_ok()
    }

    /// Removes our item from the Recycle Bin, the data first: a record without data is
    /// harmless, data without a record would be invisible.
    fn remove_entry(&self, entry: &RecycledEntry) -> bool {
        // A virus scanner may hold the new file open for a moment.
        for attempt in 0..20 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(100));
            }
            if self.remove_from(&entry.data_path) {
                // The record alone takes no space worth failing for.
                let _ = fs::remove_file(&entry.index_path);
                return true;
            }
        }
        false
    }
}

fn unique() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::tests::TempDir;

    fn item(path: PathBuf, is_dir: bool) -> Item {
        Item {
            path,
            is_dir,
            marker: b"marker".to_vec(),
            size: 100_000,
        }
    }

    #[test]
    fn creates_recognizes_and_removes_only_its_own_item() {
        let temp = TempDir::new();
        for is_dir in [false, true] {
            let item = item(temp.0.join("probe"), is_dir);
            item.create().expect("create");
            assert!(item.is_at(&item.path));
            assert!(item.create().is_err(), "must not replace anything");
            assert!(item.is_at(&item.path), "must survive a second create");
            assert!(item.remove_from(&item.path));
            assert!(!item.path.exists());
        }
    }

    #[test]
    fn a_large_test_item_leaves_free_space() {
        assert!(has_room(3 * RESERVE, 2 * RESERVE));
        assert!(!has_room(3 * RESERVE, 2 * RESERVE + 1));
        // Little is free, but the item is small.
        assert!(has_room(RESERVE / 2, RESERVE / 4));
        assert!(!has_room(RESERVE / 2, RESERVE / 4 + 1));
        assert!(!has_room(5, 6));
    }

    #[test]
    fn leaves_foreign_items_alone() {
        let temp = TempDir::new();
        let item_file = item(temp.0.join("a"), false);
        fs::write(&item_file.path, vec![0; 100_000]).expect("write");
        assert!(!item_file.remove_from(&item_file.path));
        assert!(item_file.path.exists());

        let item_dir = item(temp.0.join("b"), true);
        item_dir.create().expect("create");
        fs::write(item_dir.path.join("foreign"), b"x").expect("write");
        assert!(!item_dir.remove_from(&item_dir.path));
        assert!(item_dir.path.join("foreign").exists());
        assert!(item_dir.path.join(INNER_NAME).exists());
    }
}
