//! Read-only inspection of the Recycle Bin of a volume.
//!
//! For every recycled item, `<drive>:\$Recycle.Bin\<SID>\` holds an index file `$I<name>`
//! (original path, size, deletion time) and the item itself as `$R<name>`.
//!
//! Index layout, little endian: `u64` version, `u64` original size, `u64` deletion time
//! (`FILETIME`), then for version 1 a fixed 520-byte UTF-16 path, or for version 2 a `u32`
//! count of UTF-16 code units (including the terminating zero) followed by the path.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::drive::DriveLetter;
use crate::error::PlatformError;

/// Size of the path field of a version 1 record.
const V1_PATH_BYTES: usize = 520;
/// The longest Windows path, in UTF-16 code units including the terminating zero.
const MAX_PATH_UNITS: usize = 32_768;
/// Upper bound on the bytes read from one index file.
const MAX_INDEX_BYTES: u64 = 28 + 2 * MAX_PATH_UNITS as u64;

/// The contents of one `$I` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRecord {
    pub version: u64,
    pub original_size: u64,
    /// `FILETIME`: 100 ns intervals since 1601-01-01 UTC.
    pub deletion_time: u64,
    /// UTF-16 without the terminating zero; need not be valid Unicode.
    pub original_path: Vec<u16>,
}

/// A recycled item found by [`find_entry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecycledEntry {
    /// The `$I` file.
    pub index_path: PathBuf,
    /// The matching `$R` file. It is derived from the name; check that it exists.
    pub data_path: PathBuf,
    pub original_size: u64,
    /// `FILETIME`: 100 ns intervals since 1601-01-01 UTC.
    pub deletion_time: u64,
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let field = bytes.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_le_bytes(field.try_into().ok()?))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let field = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(field.try_into().ok()?))
}

/// Parses the bytes of a `$I` file.
pub fn parse_index(bytes: &[u8]) -> Result<IndexRecord, PlatformError> {
    let bad = |what: &str| PlatformError::Malformed(format!("$I record: {what}"));
    let (Some(version), Some(original_size), Some(deletion_time)) =
        (read_u64(bytes, 0), read_u64(bytes, 8), read_u64(bytes, 16))
    else {
        return Err(bad("shorter than its header"));
    };
    let path_bytes = match version {
        1 => bytes
            .get(24..24 + V1_PATH_BYTES)
            .ok_or_else(|| bad("truncated path"))?,
        2 => {
            let units = read_u32(bytes, 24)
                .and_then(|units| usize::try_from(units).ok())
                .ok_or_else(|| bad("missing path length"))?;
            if units > MAX_PATH_UNITS {
                return Err(bad("path length out of range"));
            }
            units
                .checked_mul(2)
                .and_then(|len| len.checked_add(28))
                .and_then(|end| bytes.get(28..end))
                .ok_or_else(|| bad("truncated path"))?
        }
        _ => return Err(bad("unknown version")),
    };
    let original_path: Vec<u16> = path_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    if original_path.is_empty() {
        return Err(bad("empty path"));
    }
    Ok(IndexRecord {
        version,
        original_size,
        deletion_time,
        original_path,
    })
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).collect()
}

#[cfg(not(windows))]
fn wide(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

/// Upper-cases one code unit where that stays one code unit. This approximates the
/// volume's own case table, which is enough to match a path that Windows recorded.
pub fn fold(unit: u16) -> u16 {
    let Some(ch) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let mut upper = ch.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(one), None) => u16::try_from(u32::from(one)).unwrap_or(unit),
        _ => unit,
    }
}

/// Whether two UTF-16 paths are equal, ignoring case as [`fold`] does.
pub fn same_path(left: &[u16], right: &[u16]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(&a, &b)| fold(a) == fold(b))
}

fn read_index(path: &Path) -> Result<IndexRecord, PlatformError> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_INDEX_BYTES)
        .read_to_end(&mut bytes)?;
    parse_index(&bytes)
}

/// Looks in the Recycle Bin of `drive` for the item whose original path is
/// `original_path` (absolute, without `\\?\`), ignoring case. If there are several, the
/// most recently deleted one is returned. Directories of other users that cannot be read
/// are skipped silently.
pub fn find_entry(
    drive: DriveLetter,
    original_path: &Path,
) -> Result<Option<RecycledEntry>, PlatformError> {
    if cfg!(windows) {
        find_entry_in(&drive.root().join("$Recycle.Bin"), original_path)
    } else {
        Err(PlatformError::Unsupported)
    }
}

/// [`find_entry`] for an explicit `$Recycle.Bin` directory.
pub fn find_entry_in(
    bin: &Path,
    original_path: &Path,
) -> Result<Option<RecycledEntry>, PlatformError> {
    search(bin, &HashSet::new(), original_path)
}

/// The `$I` files now in the Recycle Bin of `drive`. Taken before a deletion, it lets
/// [`find_new_entry`] tell the record of that deletion from older ones of the same path.
pub fn index_files(drive: DriveLetter) -> Result<HashSet<PathBuf>, PlatformError> {
    if cfg!(windows) {
        index_files_in(&drive.root().join("$Recycle.Bin"))
    } else {
        Err(PlatformError::Unsupported)
    }
}

/// [`index_files`] for an explicit `$Recycle.Bin` directory.
pub fn index_files_in(bin: &Path) -> Result<HashSet<PathBuf>, PlatformError> {
    let mut files = HashSet::new();
    for_each_index(bin, |path, _| {
        files.insert(path);
    })?;
    Ok(files)
}

/// Like [`find_entry`], but considers only `$I` files that are not in `before`.
pub fn find_new_entry(
    drive: DriveLetter,
    before: &HashSet<PathBuf>,
    original_path: &Path,
) -> Result<Option<RecycledEntry>, PlatformError> {
    if cfg!(windows) {
        search(&drive.root().join("$Recycle.Bin"), before, original_path)
    } else {
        Err(PlatformError::Unsupported)
    }
}

/// Calls `visit` with the path of every `$I` file and the part of its name after `$I`.
/// A missing Recycle Bin counts as empty.
fn for_each_index(bin: &Path, mut visit: impl FnMut(PathBuf, &str)) -> Result<(), PlatformError> {
    let users = match fs::read_dir(bin) {
        Ok(users) => users,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for user in users.flatten() {
        let Ok(items) = fs::read_dir(user.path()) else {
            continue;
        };
        for item in items.flatten() {
            let name = item.file_name();
            if let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix("$I")) {
                visit(item.path(), suffix);
            }
        }
    }
    Ok(())
}

fn search(
    bin: &Path,
    ignored: &HashSet<PathBuf>,
    original_path: &Path,
) -> Result<Option<RecycledEntry>, PlatformError> {
    let wanted = wide(original_path);
    let mut newest: Option<RecycledEntry> = None;
    for_each_index(bin, |index_path, suffix| {
        if ignored.contains(&index_path) {
            return;
        }
        // Unreadable or damaged index files belong to other items; skip them.
        let Ok(record) = read_index(&index_path) else {
            return;
        };
        if same_path(&record.original_path, &wanted)
            && newest
                .as_ref()
                .is_none_or(|best| record.deletion_time >= best.deletion_time)
        {
            newest = Some(RecycledEntry {
                data_path: index_path.with_file_name(format!("$R{suffix}")),
                index_path,
                original_size: record.original_size,
                deletion_time: record.deletion_time,
            });
        }
    })?;
    Ok(newest)
}

/// One recycled item seen by [`survey`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurveyedItem {
    /// `FILETIME`: 100 ns intervals since 1601-01-01 UTC.
    pub deletion_time: u64,
    /// The recorded original path, with invalid UTF-16 replaced. For display only.
    pub original_path: String,
}

/// What a read-only look at a `$Recycle.Bin` directory found. It is a diagnostic: it
/// tells "the Recycle Bin is missing or unreadable" apart from "the item is not in it".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinSurvey {
    /// Whether `$Recycle.Bin` exists and could be listed.
    pub bin_listed: bool,
    /// Per-user directories found.
    pub user_dirs: usize,
    /// Per-user directories that could be listed (normally only the caller's own).
    pub readable_user_dirs: usize,
    /// `$I` files seen in the readable directories.
    pub index_files: usize,
    /// `$I` files that could be read and parsed.
    pub parsed_index_files: usize,
    /// The most recently deleted items, newest first, at most as many as asked for.
    pub newest: Vec<SurveyedItem>,
}

/// Surveys the Recycle Bin of `drive`, keeping the `keep` most recently deleted items.
pub fn survey(drive: DriveLetter, keep: usize) -> BinSurvey {
    survey_in(&drive.root().join("$Recycle.Bin"), keep)
}

/// [`survey`] for an explicit `$Recycle.Bin` directory.
pub fn survey_in(bin: &Path, keep: usize) -> BinSurvey {
    let mut survey = BinSurvey::default();
    let Ok(users) = fs::read_dir(bin) else {
        return survey;
    };
    survey.bin_listed = true;
    // The list is cut back whenever it grows past this, so that a huge Recycle Bin
    // cannot make it grow without bound.
    let trim_at = keep.saturating_mul(2).max(64);
    for user in users.flatten() {
        if !user.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        survey.user_dirs += 1;
        let Ok(items) = fs::read_dir(user.path()) else {
            continue;
        };
        survey.readable_user_dirs += 1;
        for item in items.flatten() {
            let is_index = item
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("$I"));
            if !is_index {
                continue;
            }
            survey.index_files += 1;
            let Ok(record) = read_index(&item.path()) else {
                continue;
            };
            survey.parsed_index_files += 1;
            survey.newest.push(SurveyedItem {
                deletion_time: record.deletion_time,
                original_path: String::from_utf16_lossy(&record.original_path),
            });
            if survey.newest.len() > trim_at {
                keep_newest(&mut survey.newest, keep);
            }
        }
    }
    keep_newest(&mut survey.newest, keep);
    survey
}

fn keep_newest(items: &mut Vec<SurveyedItem>, keep: usize) {
    items.sort_by_key(|item| std::cmp::Reverse(item.deletion_time));
    items.truncate(keep);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(version: u64, size: u64, time: u64) -> Vec<u8> {
        [version, size, time]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    fn utf16_bytes(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn v2(path: &str, size: u64, time: u64) -> Vec<u8> {
        let mut bytes = header(2, size, time);
        let units = u32::try_from(path.encode_utf16().count() + 1).expect("short path");
        bytes.extend(units.to_le_bytes());
        bytes.extend(utf16_bytes(path));
        bytes.extend([0, 0]);
        bytes
    }

    fn v1(path: &str) -> Vec<u8> {
        let mut bytes = header(1, 7, 9);
        bytes.extend(utf16_bytes(path));
        bytes.resize(24 + V1_PATH_BYTES, 0);
        bytes
    }

    #[test]
    fn parses_both_versions() {
        let path = "C:\\Temp\\\u{d55c}\u{ae00}.txt";
        let expected: Vec<u16> = path.encode_utf16().collect();
        let record = parse_index(&v2(path, 42, 99)).expect("version 2");
        assert_eq!((record.version, record.original_size), (2, 42));
        assert_eq!(record.deletion_time, 99);
        assert_eq!(record.original_path, expected);
        let record = parse_index(&v1(path)).expect("version 1");
        assert_eq!((record.version, record.original_size), (1, 7));
        assert_eq!(record.original_path, expected);
    }

    #[test]
    fn rejects_every_truncation() {
        for full in [v1(r"C:\a"), v2(r"C:\a", 1, 2)] {
            for len in 0..full.len() {
                let cut = full.get(..len).expect("in range");
                assert!(parse_index(cut).is_err(), "length {len}");
            }
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_index(&[0xFF; 600]).is_err());
        assert!(parse_index(&[0; 600]).is_err());
        let mut huge = header(2, 0, 0);
        huge.extend(u32::MAX.to_le_bytes());
        assert!(parse_index(&huge).is_err());
        assert!(parse_index(&v2("", 0, 0)).is_err());
    }

    #[test]
    fn finds_the_newest_matching_entry() {
        let bin = std::env::temp_dir().join(format!("spacehawk-bin-test-{}", std::process::id()));
        let user = bin.join("S-1-5-21-1");
        fs::create_dir_all(&user).expect("create bin");
        fs::write(user.join("$Iold.txt"), v2(r"C:\Temp\x.txt", 1, 10)).expect("old");
        fs::write(user.join("$Inew.txt"), v2(r"C:\Temp\x.txt", 2, 20)).expect("new");
        fs::write(user.join("$Iother.txt"), v2(r"C:\Temp\y.txt", 3, 30)).expect("other");
        fs::write(user.join("$Ibad.txt"), [1, 2, 3]).expect("bad");
        let found = find_entry_in(&bin, Path::new(r"c:\temp\X.TXT"));
        let missing = find_entry_in(&bin, Path::new(r"C:\Temp\z.txt"));
        fs::remove_dir_all(&bin).expect("remove bin");
        let found = found.expect("search").expect("entry");
        assert_eq!(found.original_size, 2);
        assert_eq!(found.index_path, user.join("$Inew.txt"));
        assert_eq!(found.data_path, user.join("$Rnew.txt"));
        assert_eq!(missing.expect("search"), None);
    }

    #[test]
    fn tells_a_new_entry_from_an_older_one_of_the_same_path() {
        let bin =
            std::env::temp_dir().join(format!("spacehawk-bin-new-test-{}", std::process::id()));
        let user = bin.join("S-1-5-21-1");
        fs::create_dir_all(&user).expect("create bin");
        let path = Path::new(r"C:\Temp\x.txt");
        fs::write(user.join("$Iold.txt"), v2(r"C:\Temp\x.txt", 1, 10)).expect("old");
        let before = index_files_in(&bin);
        let unchanged = before.as_ref().map(|before| search(&bin, before, path));
        fs::write(user.join("$Inew.txt"), v2(r"C:\Temp\x.txt", 2, 5)).expect("new");
        let found = before.as_ref().map(|before| search(&bin, before, path));
        fs::remove_dir_all(&bin).expect("remove bin");
        assert_eq!(unchanged.expect("list").expect("search"), None);
        let found = found.expect("list").expect("search").expect("entry");
        assert_eq!(found.index_path, user.join("$Inew.txt"));
    }

    #[test]
    fn surveys_a_bin() {
        let bin =
            std::env::temp_dir().join(format!("spacehawk-bin-survey-test-{}", std::process::id()));
        let user = bin.join("S-1-5-21-1");
        fs::create_dir_all(&user).expect("create bin");
        fs::create_dir_all(bin.join("S-1-5-21-2")).expect("second user");
        fs::write(bin.join("desktop.ini"), b"not a user directory").expect("stray file");
        fs::write(user.join("$Iold.txt"), v2(r"C:\Temp\old.txt", 1, 10)).expect("old");
        fs::write(user.join("$Inew.txt"), v2(r"C:\Temp\new.txt", 2, 30)).expect("new");
        fs::write(user.join("$Imid.txt"), v2(r"C:\Temp\mid.txt", 3, 20)).expect("mid");
        fs::write(user.join("$Ibad.txt"), [1, 2, 3]).expect("bad");
        fs::write(user.join("$Rnew.txt"), b"data, not an index").expect("data");
        let survey = survey_in(&bin, 2);
        let missing = survey_in(&bin.join("does-not-exist"), 2);
        fs::remove_dir_all(&bin).expect("remove bin");

        assert!(survey.bin_listed);
        assert_eq!((survey.user_dirs, survey.readable_user_dirs), (2, 2));
        assert_eq!((survey.index_files, survey.parsed_index_files), (4, 3));
        let newest: Vec<&str> = survey
            .newest
            .iter()
            .map(|item| item.original_path.as_str())
            .collect();
        assert_eq!(newest, [r"C:\Temp\new.txt", r"C:\Temp\mid.txt"]);
        assert_eq!(missing, BinSurvey::default());
    }
}
