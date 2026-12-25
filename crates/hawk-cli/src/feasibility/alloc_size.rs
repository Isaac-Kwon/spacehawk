//! Check 5: the allocated size of a sparse file through `System.FileAllocationSize`.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

use hawk_platform::{launch, winrt};

use super::{remove_scratch_dir, scratch_dir, yes_no};
use crate::report::{Report, Verdict};

const ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
const NORMAL_BYTES: usize = 100_000;
const TINY_BYTES: usize = 10;
/// Bytes of the sparse file that stay allocated.
const SPARSE_DATA_BYTES: usize = 65_536;
const SPARSE_LOGICAL_BYTES: u64 = 1 << 30;
/// An allocation at or above this means the range was not deallocated.
const SPARSE_ALLOCATED_LIMIT: u64 = 512 << 20;

/// What was measured for one file.
struct Measured {
    sparse: bool,
    allocated: u64,
}

pub(super) fn run(base: Option<&Path>, report: &mut Report) -> Verdict {
    let dir = match scratch_dir(base, "alloc") {
        Ok(dir) => dir,
        Err(reason) => return Verdict::Fail(reason),
    };
    report.add("directory", dir.display());
    let verdict = measure_all(&dir, report).unwrap_or_else(Verdict::Fail);
    remove_scratch_dir(&dir, report);
    verdict
}

fn measure_all(dir: &Path, report: &mut Report) -> Result<Verdict, String> {
    let normal_path = dir.join("normal.bin");
    let tiny_path = dir.join("tiny.txt");
    let sparse_path = dir.join("sparse.bin");
    write_synced(&normal_path, &vec![0xA5; NORMAL_BYTES])
        .map_err(|error| format!("cannot create normal.bin: {error}"))?;
    write_synced(&tiny_path, &[b'x'; TINY_BYTES])
        .map_err(|error| format!("cannot create tiny.txt: {error}"))?;
    make_sparse(&sparse_path)?;

    let normal = measure("normal", &normal_path, report)?;
    // Report only: data this small is resident in the MFT.
    measure("tiny", &tiny_path, report)?;
    let sparse = measure("sparse", &sparse_path, report)?;

    let mut problems = Vec::new();
    if !sparse.sparse {
        problems.push("sparse.bin lacks the sparse attribute");
    }
    if u64::try_from(SPARSE_DATA_BYTES).is_ok_and(|data| sparse.allocated < data) {
        problems.push("sparse.bin is allocated less than its data");
    }
    if sparse.allocated >= SPARSE_ALLOCATED_LIMIT {
        problems.push("sparse.bin is allocated as if it were not sparse");
    }
    if u64::try_from(NORMAL_BYTES).is_ok_and(|data| normal.allocated < data) {
        problems.push("normal.bin is allocated less than its size");
    }
    Ok(if problems.is_empty() {
        Verdict::Pass
    } else {
        Verdict::Fail(problems.join("; "))
    })
}

/// Writes a file and flushes it, so that its clusters are assigned before the query.
fn write_synced(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(data)?;
    file.sync_all()
}

/// 64 KiB of data followed by a hole up to 1 GiB.
fn make_sparse(path: &Path) -> Result<(), String> {
    let failed = |error: io::Error| format!("cannot create sparse.bin: {error}");
    write_synced(path, &vec![0x5A; SPARSE_DATA_BYTES]).map_err(failed)?;
    launch::set_sparse_flag(path).map_err(|error| error.to_string())?;
    let file = OpenOptions::new().write(true).open(path).map_err(failed)?;
    file.set_len(SPARSE_LOGICAL_BYTES).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    let start = u64::try_from(SPARSE_DATA_BYTES).map_err(|error| error.to_string())?;
    launch::deallocate_range(path, start, SPARSE_LOGICAL_BYTES - start)
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn measure(label: &str, path: &Path, report: &mut Report) -> Result<Measured, String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("cannot inspect {label}: {error}"))?;
    let attributes = file_attributes(&metadata);
    let sparse = attributes & ATTRIBUTE_SPARSE_FILE != 0;
    report.add(&format!("{label}_logical_bytes"), metadata.len());
    report.add(
        &format!("{label}_attributes"),
        format!("0x{attributes:08X}"),
    );
    report.add(&format!("{label}_sparse_attribute"), yes_no(sparse));

    let started = Instant::now();
    let allocated = winrt::file_allocation_size(path);
    let elapsed = started.elapsed().as_micros();
    let allocated =
        allocated.map_err(|error| format!("allocation query for {label} failed: {error}"))?;
    report.add(&format!("{label}_allocated_bytes"), allocated);
    report.add(&format!("{label}_query_us"), elapsed);
    Ok(Measured { sparse, allocated })
}

#[cfg(windows)]
fn file_attributes(metadata: &Metadata) -> u32 {
    std::os::windows::fs::MetadataExt::file_attributes(metadata)
}

/// Never reached: the checks are skipped before this on other platforms.
#[cfg(not(windows))]
fn file_attributes(_metadata: &Metadata) -> u32 {
    0
}
