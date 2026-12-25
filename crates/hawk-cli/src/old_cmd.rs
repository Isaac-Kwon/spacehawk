//! `hawk old`: scan a folder and list what was not modified for a long time. Deletes nothing.

use std::ffi::OsString;
use std::path::{MAIN_SEPARATOR, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use hawk_model::Tree;
use hawk_model::age::{OldEntries, TICKS_PER_DAY, old_entries};
use hawk_model::format::filetime_utc;
use hawk_scan::ScanResult;

use crate::args::{self, DEFAULT_TOP, Method};
use crate::json_out;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// Days without a modification when `--days` is not given.
const DEFAULT_DAYS: u64 = 365;
const MAX_DAYS: u64 = 36_500;
/// Seconds from the FILETIME epoch (1601) to the Unix epoch (1970).
const UNIX_EPOCH_SECONDS: u64 = 11_644_473_600;

/// The arguments of `hawk old`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub path: PathBuf,
    pub days: u64,
    pub top: usize,
}

/// Parses what follows `old`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut path = None;
    let mut days = None;
    let mut top = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--days" && days.is_none() {
            days = Some(args::number(&mut rest, "--days", 1, MAX_DAYS)?);
        } else if argument == "--top" && top.is_none() {
            top = Some(args::number(&mut rest, "--top", 0, usize::MAX)?);
        } else {
            args::positional(&mut path, argument)?;
        }
    }
    Ok(Args {
        path: path.ok_or("missing <PATH>")?,
        days: days.unwrap_or(DEFAULT_DAYS),
        top: top.unwrap_or(DEFAULT_TOP),
    })
}

/// Runs `hawk old` and returns the exit code.
pub fn run(arguments: &Args, json: bool) -> ExitCode {
    if json {
        return json_out::finish("old", Err("--json is not written yet".to_string()));
    }
    let mut report = Report::new("old");
    let verdict = match scan_cmd::scan(&arguments.path, Method::Best, None) {
        Ok(result) => {
            describe_scan(&result, &mut report);
            let cutoff = cutoff(SystemTime::now(), arguments.days);
            let found = old_entries(&result.tree, cutoff, arguments.top);
            report.add("days", arguments.days);
            report.add("last_modified_before", filetime_utc(cutoff));
            describe(&result.tree, &found, &mut report);
            Verdict::Pass
        }
        Err(reason) => {
            report.add("target", arguments.path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, None)
}

/// Adds the target of a scan and what limits its numbers.
pub(crate) fn describe_scan(result: &ScanResult, report: &mut Report) {
    report.add("target", result.root_path.display());
    if result.estimated {
        report.add("notice", "sizes are estimated");
    }
    report.add("skipped_folders", result.skipped.len());
    if !result.skipped.is_empty() {
        report.add(
            "notice",
            "skipped folders could not be read and are not included; hawk scan lists them",
        );
    }
}

/// `days` before `now` in FILETIME ticks; 0, before which nothing was modified, if the clock
/// is set to a time that cannot be expressed.
fn cutoff(now: SystemTime, days: u64) -> u64 {
    now.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| since.as_secs().checked_add(UNIX_EPOCH_SECONDS))
        .and_then(|seconds| seconds.checked_mul(10_000_000))
        .and_then(|ticks| ticks.checked_sub(days.checked_mul(TICKS_PER_DAY)?))
        .unwrap_or(0)
}

fn describe(tree: &Tree, found: &OldEntries, report: &mut Report) {
    report.add(
        "notice",
        "a modification date is not a last-used date; files listed here may still be in use",
    );
    report.add_bytes("found_allocated", found.allocated);
    report.add("listed", found.entries.len());
    report.add("omitted", found.omitted);
    if found.entries.is_empty() {
        return;
    }
    report.raw(&format!(
        "{:>12}  {:<20}  {}",
        "allocated", "last modified", "path"
    ));
    for entry in &found.entries {
        report.raw(&format!(
            "{:>12}  {:<20}  {}",
            human_bytes(tree.total_allocated(entry.id)),
            filetime_utc(entry.newest),
            printable(&tree.path_lossy(entry.id, MAIN_SEPARATOR))
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hawk_model::age::OldEntry;
    use hawk_model::{NewNode, NodeFlags, NodeKind, names};

    use super::*;

    /// 2026-12-25 10:04 UTC.
    const TICKS: u64 = 13_442_666_640 * 10_000_000;

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn parses_the_path_and_options_in_any_order() {
        let expected = |path: &str, days, top| {
            Ok(Args {
                path: PathBuf::from(path),
                days,
                top,
            })
        };
        assert_eq!(parse_line(&["d"]), expected("d", 365, 20));
        assert_eq!(
            parse_line(&["--top", "0", "c:", "--days", "36500"]),
            expected(r"C:\", 36_500, 0)
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        let lines: [&[&str]; 9] = [
            &[],
            &["--days", "3"],
            &["a", "b"],
            &["a", "--days"],
            &["a", "--days", "0"],
            &["a", "--days", "36501"],
            &["a", "--days", "1", "--days", "2"],
            &["a", "--top", "-1"],
            &["a", "--force"],
        ];
        for line in lines {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn the_cutoff_lies_the_given_days_before_now() {
        let now = UNIX_EPOCH + Duration::from_secs(13_442_666_640 - UNIX_EPOCH_SECONDS);
        assert_eq!(filetime_utc(cutoff(now, 1)), "2026-12-24 10:04 UTC");
        assert_eq!(filetime_utc(cutoff(now, 365)), "2025-12-25 10:04 UTC");
        assert_eq!(cutoff(UNIX_EPOCH - Duration::from_secs(1), 1), 0);
    }

    #[test]
    fn lists_entries_with_size_date_and_printable_path() {
        let mut tree = Tree::new(&names::wide("root"));
        let node = NewNode {
            name: &names::wide("a\u{1B}.bin"),
            kind: NodeKind::File,
            flags: NodeFlags::default(),
            logical: 2048,
            allocated: 2048,
            modified: TICKS,
            created: 0,
            attributes: 0,
        };
        let id = tree.add_child(tree.root(), &node).expect("add");
        let found = OldEntries {
            entries: vec![OldEntry { id, newest: TICKS }],
            allocated: 6144,
            omitted: 3,
        };
        let mut report = Report::new("old");
        describe(&tree, &found, &mut report);
        let text = report.render(&Verdict::Pass);
        assert!(text.contains("not a last-used date"), "{text}");
        assert!(
            text.contains(
                "found_allocated_bytes: 6144\nfound_allocated_human: 6.0 KiB\n\
                 listed: 1\nomitted: 3\n"
            ),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "\n     2.0 KiB  2026-12-25 10:04 UTC  root{MAIN_SEPARATOR}a?.bin\n"
            )),
            "{text}"
        );
    }

    #[test]
    fn prints_no_table_when_nothing_is_old() {
        let tree = Tree::new(&names::wide("root"));
        let mut report = Report::new("old");
        describe(&tree, &OldEntries::default(), &mut report);
        let text = report.render(&Verdict::Pass);
        assert!(
            text.ends_with("listed: 0\nomitted: 0\nRESULT: PASS\n"),
            "{text}"
        );
    }
}
