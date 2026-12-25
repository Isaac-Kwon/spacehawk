//! `hawk scan`: scan a folder and print its totals and largest entries.

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use hawk_model::{Filter, NodeFlags, NodeId, NodeKind, Tree, format, names};
use hawk_platform::path::plain_path;
use hawk_platform::winrt;
use hawk_scan::mft::MftScanner;
use hawk_scan::{
    CancelToken, NtfsSummary, Progress, ScanOptions, ScanResult, Scanner, scan_best, walker,
};

use crate::args::{Method, ScanArgs};
use crate::json_out;
use crate::report::{Report, Verdict, human_bytes};

/// Skipped folders listed by name.
const SKIPPED_LISTED: usize = 50;

/// Runs `hawk scan` and returns the exit code.
pub fn run(arguments: &ScanArgs, json: bool) -> ExitCode {
    if json {
        return json_out::finish("scan", Err("--json is not written yet".to_string()));
    }
    let mut report = Report::new("scan");
    let verdict = match scan(&arguments.path, arguments.method, arguments.threads) {
        Ok(result) => {
            describe(&result, arguments, &mut report);
            Verdict::Pass
        }
        Err(reason) => {
            report.add("target", arguments.path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, arguments.report.as_deref())
}

/// Scans `path`. While it runs, a progress line goes to stderr about once a second if
/// stderr is a terminal.
pub(crate) fn scan(
    path: &Path,
    method: Method,
    threads: Option<usize>,
) -> Result<ScanResult, String> {
    let root = absolute(path)?;
    let mut options = ScanOptions::default();
    if let Some(threads) = threads {
        options.threads = threads;
    }
    let cancel = CancelToken::new();
    let progress = Progress::default();
    let show = io::stderr().is_terminal();
    let result = thread::scope(|scope| {
        let worker = scope.spawn(|| match method {
            Method::Best => scan_best(&root, &options, &cancel, &progress),
            Method::Mft => MftScanner::new().scan(&root, &options, &cancel, &progress),
            Method::Walk => walker::scan_path(&root, &options, &cancel, &progress),
        });
        let mut printed = Instant::now();
        while !worker.is_finished() {
            thread::sleep(Duration::from_millis(20));
            if show && printed.elapsed() >= Duration::from_secs(1) {
                printed = Instant::now();
                // Progress is only a courtesy, so a failed write is ignored.
                let _ = writeln!(
                    io::stderr(),
                    "scanning: {} files, {} folders, {}, {} skipped",
                    progress.files(),
                    progress.dirs(),
                    human_bytes(progress.bytes_allocated()),
                    progress.skipped()
                );
            }
        }
        match worker.join() {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    });
    result.map_err(|error| error.to_string())
}

/// The absolute form of `path`, without resolving links. WinRT needs absolute plain paths.
fn absolute(path: &Path) -> Result<PathBuf, String> {
    std::path::absolute(path)
        .map(|absolute| plain_path(&absolute))
        .map_err(|error| format!("cannot resolve {}: {error}", path.display()))
}

fn describe(result: &ScanResult, arguments: &ScanArgs, report: &mut Report) {
    let tree = &result.tree;
    let root = tree.root();
    let stats = &result.stats;

    report.add("target", result.root_path.display());
    let file_system = winrt::volume_file_system(&result.root_path).unwrap_or_else(|_| {
        match result.volume.ntfs {
            Some(true) => "NTFS",
            Some(false) => "not NTFS",
            None => "unknown",
        }
        .to_string()
    });
    report.add("file_system", file_system);
    report.add(
        "cluster_size",
        format_args!(
            "{} ({})",
            result.volume.cluster_size, result.volume.cluster_source
        ),
    );
    report.add("scanner", scanner_name(result));
    if let Some(reason) = &result.fallback {
        report.add("mft_not_used", reason);
    }
    if result.estimated {
        report.add(
            "notice",
            "sizes are estimated; an MFT scan gives exact values",
        );
    }
    report.add_bytes("allocated", tree.total_allocated(root));
    report.add_bytes("logical", tree.total_logical(root));
    // The scan statistics, unlike the tree's counts, do not include links.
    report.add("files", stats.files);
    report.add("folders", stats.dirs);
    report.add("links", stats.links);
    report.add("online_only", stats.online_only);
    report.add("exact_queries", stats.exact_queries);
    report.add("entry_errors", stats.entry_errors);
    let seconds = stats.elapsed.as_secs_f64();
    report.add("elapsed_seconds", format_args!("{seconds:.3}"));
    if seconds > 0.0 {
        // Precision loss only matters far beyond any real file count.
        let rate = stats.files as f64 / seconds;
        report.add("files_per_second", format_args!("{rate:.0}"));
    }

    if let Some(summary) = &result.ntfs {
        describe_ntfs(summary, report);
    }

    let ids = if arguments.files {
        report.add("listing", "largest files");
        tree.largest_files(arguments.top, &Filter::default())
    } else {
        report.add("listing", "largest direct children");
        let mut children = tree.children_by_allocated(root);
        children.truncate(arguments.top);
        children
    };
    for line in table(tree, &ids, arguments.files) {
        report.raw(&line);
    }

    report.add("skipped_folders", result.skipped.len());
    for (number, skipped) in (1usize..).zip(result.skipped.iter().take(SKIPPED_LISTED)) {
        report.add(
            &format!("skipped_{number}"),
            format_args!(
                "{} ({})",
                printable(&skipped.path.to_string_lossy()),
                printable(&skipped.reason)
            ),
        );
    }
}

pub(crate) fn scanner_name(result: &ScanResult) -> &'static str {
    if result.ntfs.is_some() {
        "MFT"
    } else {
        "directory walker"
    }
}

pub(crate) fn describe_ntfs(summary: &NtfsSummary, report: &mut Report) {
    report.add_bytes("mft", summary.mft_allocated);
    report.add_bytes("ntfs_metadata", summary.metadata_allocated);
    report.add("mft_records", summary.records_total);
    report.add("mft_records_in_use", summary.records_in_use);
    report.add("mft_records_bad", summary.bad_records);
    report.add("orphaned_items", summary.orphans);
    report.add("hard_links", summary.hard_links_deduplicated);
    report.add_bytes("volume", summary.total_bytes);
    match summary.free_clusters {
        Some(clusters) => {
            report.add_bytes("free", clusters.saturating_mul(summary.cluster_size));
        }
        None => report.add("free_bytes", "unknown"),
    }
}

/// The header and one row per node. `relative` shows the path below the root instead of
/// the name.
fn table(tree: &Tree, ids: &[NodeId], relative: bool) -> Vec<String> {
    let mut lines = vec![format!(
        "{:>12} {:>12} {:>9}  {:<20}  {}",
        "allocated", "logical", "files", "modified", "name"
    )];
    for &id in ids {
        let is_dir = tree.kind(id) == NodeKind::Dir;
        let files = if is_dir {
            tree.file_count(id).to_string()
        } else {
            "-".to_string()
        };
        lines.push(format!(
            "{:>12} {:>12} {files:>9}  {:<20}  {}",
            human_bytes(tree.total_allocated(id)),
            human_bytes(tree.total_logical(id)),
            format::filetime_utc(tree.modified(id)),
            label(tree, id, relative),
        ));
    }
    lines
}

/// The name of a node with a trailing separator for folders and its markers.
pub(crate) fn label(tree: &Tree, id: NodeId, relative: bool) -> String {
    let name = if relative {
        let parts: Vec<String> = tree
            .path_components(id)
            .iter()
            .skip(1)
            .map(|part| names::lossy(part))
            .collect();
        parts.join(std::path::MAIN_SEPARATOR_STR)
    } else {
        tree.name_lossy(id)
    };
    let mut label = printable(&name);
    if tree.kind(id) == NodeKind::Dir {
        label.push(std::path::MAIN_SEPARATOR);
    }
    let flags = tree.flags(id);
    for (flag, marker) in [
        (NodeFlags::LINK, " [link]"),
        (NodeFlags::REPARSE_OTHER, " [reparse point]"),
        (NodeFlags::ONLINE_ONLY, " [online-only]"),
        (NodeFlags::UNREADABLE, " [unreadable]"),
        (NodeFlags::HARD_LINK, " [hard link]"),
    ] {
        if flags.contains(flag) {
            label.push_str(marker);
        }
    }
    label
}

/// Replaces control characters, so that a file name cannot drive the terminal.
pub(crate) fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use hawk_model::NewNode;

    use super::*;

    fn add(
        tree: &mut Tree,
        parent: NodeId,
        name: &str,
        kind: NodeKind,
        flags: NodeFlags,
        size: u64,
    ) -> NodeId {
        let name = names::wide(name);
        let node = NewNode {
            name: &name,
            kind,
            flags,
            logical: size,
            allocated: size,
            modified: 0,
            created: 0,
            attributes: 0,
        };
        tree.add_child(parent, &node).expect("node fits")
    }

    #[test]
    fn formats_a_table_with_markers_and_totals() {
        let mut tree = Tree::new(&names::wide("root"));
        let root = tree.root();
        let none = NodeFlags::default();
        let dir = add(&mut tree, root, "sub", NodeKind::Dir, none, 0);
        let big = add(&mut tree, dir, "big\n.bin", NodeKind::File, none, 1536);
        let link = add(&mut tree, root, "link", NodeKind::File, NodeFlags::LINK, 0);

        let sep = std::path::MAIN_SEPARATOR;
        let lines = table(&tree, &[dir, link], false);
        assert_eq!(lines.len(), 3);
        assert!(lines[0].ends_with("name"), "{}", lines[0]);
        assert_eq!(
            lines[1],
            format!(
                "{:>12} {:>12} {:>9}  {:<20}  sub{sep}",
                "1.5 KiB", "1.5 KiB", 1, "-"
            )
        );
        assert!(lines[2].ends_with("  link [link]"), "{}", lines[2]);

        let lines = table(&tree, &[big], true);
        assert!(
            lines[1].ends_with(&format!("  sub{sep}big?.bin")),
            "{}",
            lines[1]
        );
    }
}
