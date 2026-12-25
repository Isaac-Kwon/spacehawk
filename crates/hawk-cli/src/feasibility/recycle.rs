//! Check 4: a temporary file sent to the Recycle Bin with `DeleteAsync`, and proof that
//! it really arrived there rather than being deleted permanently.

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use hawk_platform::recycle_bin::{self, RecycledEntry};
use hawk_platform::volume::Volume;
use hawk_platform::{DriveLetter, PlatformError, winrt};

use super::{remove_scratch_dir, scratch_dir, unique_suffix, yes_no};
use crate::report::{Report, Verdict};

/// How long to keep looking for the index record after the delete call has returned.
/// The record should already exist by then; the wait only rules out a delayed write as
/// the reason for a miss.
const ENTRY_WAIT: Duration = Duration::from_secs(3);
/// How many of the newest Recycle Bin entries to print when ours is missing.
const NEWEST_SHOWN: usize = 3;

pub(super) fn run(base: Option<&Path>, report: &mut Report) -> Verdict {
    let dir = match scratch_dir(base, "recycle") {
        Ok(dir) => dir,
        Err(reason) => return Verdict::Fail(reason),
    };
    let verdict = recycle_one_file(&dir, report);
    remove_scratch_dir(&dir, report);
    verdict
}

fn recycle_one_file(dir: &Path, report: &mut Report) -> Verdict {
    // The unique name keeps older Recycle Bin entries from matching.
    let suffix = unique_suffix();
    let file = dir.join(format!("spacehawk-recycle-test-{suffix}.txt"));
    let content = format!("spacehawk recycle test {suffix}\n").into_bytes();
    report.add("test_file", file.display());
    report.add("test_file_bytes", content.len());
    if let Err(error) = fs::write(&file, &content) {
        return Verdict::Fail(format!("cannot create the test file: {error}"));
    }
    let Some(drive) = DriveLetter::of_path(&file) else {
        return Verdict::Fail("the directory is not on a drive letter".to_string());
    };
    match Volume::can_open(drive) {
        Ok(elevated) => report.add("elevated", yes_no(elevated)),
        Err(error) => {
            report.add("elevated", "no");
            report.add("note", format!("volume probe failed: {error}"));
        }
    }

    // What the Recycle Bin looks like beforehand: a miss afterwards must be told apart
    // from a Recycle Bin that is absent or unreadable for this process.
    let before = recycle_bin::survey(drive, 0);
    report.add("bin_listed", yes_no(before.bin_listed));
    report.add(
        "bin_user_dirs",
        format!(
            "{} ({} readable)",
            before.user_dirs, before.readable_user_dirs
        ),
    );
    report.add("bin_index_files_before", before.index_files);

    let started = Instant::now();
    let deleted = winrt::recycle_file(&file);
    report.add("delete_elapsed_ms", started.elapsed().as_millis());
    if let Err(error) = deleted {
        return Verdict::Fail(format!("DeleteAsync failed: {error}"));
    }
    verify(drive, &file, &content, report)
}

/// Looks for the index record of `file`, retrying for up to [`ENTRY_WAIT`].
fn find_with_wait(
    drive: DriveLetter,
    file: &Path,
    report: &mut Report,
) -> Result<Option<RecycledEntry>, PlatformError> {
    let started = Instant::now();
    let found = loop {
        match recycle_bin::find_entry(drive, file) {
            Ok(None) if started.elapsed() < ENTRY_WAIT => {
                thread::sleep(Duration::from_millis(100));
            }
            other => break other,
        }
    };
    report.add("entry_search_ms", started.elapsed().as_millis());
    found
}

/// Prints what is in the Recycle Bin instead of the entry we expected.
fn report_miss(drive: DriveLetter, report: &mut Report) {
    let after = recycle_bin::survey(drive, NEWEST_SHOWN);
    report.add("bin_index_files_after", after.index_files);
    report.add("bin_index_files_parsed", after.parsed_index_files);
    for (position, item) in after.newest.iter().enumerate() {
        report.add(
            &format!("bin_newest_{}", position + 1),
            format!("filetime {} {}", item.deletion_time, item.original_path),
        );
    }
}

fn verify(drive: DriveLetter, file: &Path, content: &[u8], report: &mut Report) -> Verdict {
    let removed = matches!(file.try_exists(), Ok(false));
    report.add("file_removed", yes_no(removed));
    if !removed {
        return Verdict::Fail("the file still exists after the delete call".to_string());
    }
    let entry = match find_with_wait(drive, file, report) {
        Ok(Some(entry)) => entry,
        Ok(None) => {
            report.add("recycle_entry_found", "no");
            report_miss(drive, report);
            return Verdict::Fail(
                "deleted but not found in the Recycle Bin (possible permanent deletion)"
                    .to_string(),
            );
        }
        Err(error) => return Verdict::Fail(format!("cannot read the Recycle Bin: {error}")),
    };
    report.add("recycle_entry_found", "yes");
    report.add("index_path", entry.index_path.display());
    report.add("data_path", entry.data_path.display());
    report.add("recorded_size_bytes", entry.original_size);
    report.add(
        "note",
        "the recycled test file is left in the Recycle Bin as evidence",
    );

    // The length is checked first so that an unexpected file is never read in full.
    let length_matches = fs::metadata(&entry.data_path)
        .is_ok_and(|meta| meta.is_file() && u64::try_from(content.len()) == Ok(meta.len()));
    report.add("data_length_matches", yes_no(length_matches));
    let content_matches =
        length_matches && fs::read(&entry.data_path).is_ok_and(|data| data == content);
    report.add("data_content_matches", yes_no(content_matches));
    if content_matches {
        Verdict::Pass
    } else {
        Verdict::Fail("the $R file is missing or differs from the deleted file".to_string())
    }
}
