//! `hawk check-sizes`: compare the walker's estimates with `System.FileAllocationSize`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use hawk_model::{NodeFlags, NodeId, NodeKind, Tree};
use hawk_platform::path::plain_path;
use hawk_platform::{fs, winrt};

use crate::args::Method;
use crate::report::{Report, Verdict};
use crate::scan_cmd::{self, printable};

/// The largest error of the sampled total that still passes, in percent.
const PASS_PERCENT: f64 = 2.0;
/// Mismatches listed by name.
const MISMATCHES_LISTED: usize = 20;

/// Runs `hawk check-sizes` and returns the exit code.
pub fn run(path: &Path, sample: usize, report_path: Option<&Path>) -> ExitCode {
    let mut report = Report::new("check-sizes");
    // `cfg!` rather than `#[cfg]`, so that the check is compiled and linted everywhere.
    let verdict = if cfg!(windows) {
        check(path, sample, &mut report)
    } else {
        Verdict::Skip("Windows only".to_string())
    };
    crate::finish(&report, &verdict, report_path)
}

/// What the comparison adds up.
#[derive(Debug, Default)]
struct Totals {
    compared: u64,
    query_failures: u64,
    exact: u64,
    resident_band: u64,
    other: u64,
    estimated: u64,
    measured: u64,
}

impl Totals {
    /// Counts one file and returns whether the estimate differs from the measurement.
    fn count(&mut self, logical: u64, estimated: u64, measured: u64, record_size: u64) -> bool {
        self.compared = self.compared.saturating_add(1);
        self.estimated = self.estimated.saturating_add(estimated);
        self.measured = self.measured.saturating_add(measured);
        if estimated == measured {
            self.exact = self.exact.saturating_add(1);
            return false;
        }
        // Only a file smaller than its MFT record can be resident.
        let bucket = if logical < record_size {
            &mut self.resident_band
        } else {
            &mut self.other
        };
        *bucket = bucket.saturating_add(1);
        true
    }

    /// The difference of the totals as a percentage of the measured total.
    fn error_percent(&self) -> f64 {
        let difference = self.estimated.abs_diff(self.measured);
        if difference == 0 {
            0.0
        } else if self.measured == 0 {
            100.0
        } else {
            difference as f64 * 100.0 / self.measured as f64
        }
    }
}

fn check(path: &Path, sample: usize, report: &mut Report) -> Verdict {
    report.add("target", path.display());
    let result = match scan_cmd::scan(path, Method::Walk, None) {
        Ok(result) => result,
        Err(reason) => return Verdict::Fail(reason),
    };
    let tree = &result.tree;
    let files = regular_files(tree);
    let mut totals = Totals::default();
    let mut mismatches = Vec::new();
    let mut first_failure = None;
    let chosen = evenly_spaced(&files, sample);
    for &id in &chosen {
        let file = file_path(&result.root_path, tree, id);
        match winrt::file_allocation_size(&file) {
            Ok(measured) => {
                let logical = tree.own_logical(id);
                let estimated = tree.own_allocated(id);
                let differs =
                    totals.count(logical, estimated, measured, result.volume.file_record_size);
                if differs && mismatches.len() < MISMATCHES_LISTED {
                    mismatches.push(format!(
                        "logical={logical} estimated={estimated} measured={measured} path={}",
                        printable(&file.to_string_lossy())
                    ));
                }
            }
            Err(error) => {
                totals.query_failures = totals.query_failures.saturating_add(1);
                first_failure.get_or_insert_with(|| {
                    format!("{}: {error}", printable(&file.to_string_lossy()))
                });
            }
        }
    }

    report.add("files_total", files.len());
    report.add("files_sampled", chosen.len());
    report.add("files_compared", totals.compared);
    report.add("query_failures", totals.query_failures);
    if let Some(failure) = first_failure {
        report.add("first_query_failure", failure);
    }
    report.add("skipped_folders", result.skipped.len());
    report.add("exact_matches", totals.exact);
    report.add("mismatches_resident_band", totals.resident_band);
    report.add("mismatches_other", totals.other);
    report.add_bytes("estimated_total", totals.estimated);
    report.add_bytes("measured_total", totals.measured);
    let error = totals.error_percent();
    report.add("error_percent", format_args!("{error:.3}"));
    report.add("cluster_size", result.volume.cluster_size);
    report.add("cluster_source", result.volume.cluster_source);
    for (number, mismatch) in (1usize..).zip(&mismatches) {
        report.add(&format!("mismatch_{number}"), mismatch);
    }

    if totals.compared == 0 {
        Verdict::Fail("no files could be compared".to_string())
    } else if error <= PASS_PERCENT {
        Verdict::Pass
    } else {
        Verdict::Fail(format!(
            "error of the sampled total is {error:.3}%, above {PASS_PERCENT}%"
        ))
    }
}

/// Every file that has data of its own on this volume: no links, reparse points or
/// online-only files. The walker adds the entries of a folder in name order, so the
/// order here does not depend on the order in which its parallel workers finished.
fn regular_files(tree: &Tree) -> Vec<NodeId> {
    let excluded = [
        NodeFlags::LINK,
        NodeFlags::REPARSE_OTHER,
        NodeFlags::ONLINE_ONLY,
    ];
    let mut files = Vec::new();
    let mut pending = vec![tree.root()];
    while let Some(id) = pending.pop() {
        match tree.kind(id) {
            // Reversed, so that files come out in the order the folders hold them.
            NodeKind::Dir => pending.extend(tree.children(id).into_iter().rev()),
            NodeKind::File => {
                let flags = tree.flags(id);
                if !excluded.iter().any(|&flag| flags.contains(flag)) {
                    files.push(id);
                }
            }
        }
    }
    files
}

/// Up to `count` items spread evenly over `items`.
fn evenly_spaced<T: Copy>(items: &[T], count: usize) -> Vec<T> {
    if items.len() <= count {
        return items.to_vec();
    }
    // `u128` cannot overflow here, and every index is below `items.len()`.
    let length = items.len() as u128;
    (0..count)
        .filter_map(|number| {
            let index = number as u128 * length / count as u128;
            usize::try_from(index)
                .ok()
                .and_then(|index| items.get(index).copied())
        })
        .collect()
}

/// The path of a node below the scanned root, in the plain form WinRT accepts.
fn file_path(root: &Path, tree: &Tree, id: NodeId) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in tree.path_components(id).iter().skip(1) {
        path.push(fs::wide_to_os(part));
    }
    plain_path(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_evenly() {
        let items: Vec<u32> = (0..10).collect();
        assert_eq!(evenly_spaced(&items, 20), items);
        assert_eq!(evenly_spaced(&items, 5), [0, 2, 4, 6, 8]);
        assert_eq!(evenly_spaced(&items, 3), [0, 3, 6]);
        assert!(evenly_spaced(&items, 0).is_empty());
    }

    #[test]
    fn counts_mismatches_by_cause() {
        let mut totals = Totals::default();
        assert!(!totals.count(5000, 8192, 8192, 1024));
        assert!(totals.count(100, 0, 4096, 1024));
        assert!(totals.count(9000, 12288, 8192, 1024));
        assert_eq!(
            (
                totals.compared,
                totals.exact,
                totals.resident_band,
                totals.other
            ),
            (3, 1, 1, 1)
        );
        assert_eq!((totals.estimated, totals.measured), (20480, 20480));
        assert!(totals.error_percent() <= 0.0);
        totals.count(1, 2048, 0, 1024);
        assert!((totals.error_percent() - 10.0).abs() < 1e-9);
    }
}
