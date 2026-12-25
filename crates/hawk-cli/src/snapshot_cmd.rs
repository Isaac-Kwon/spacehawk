//! `hawk snapshot`: scan a folder and save what a later comparison needs.

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use hawk_model::format::filetime_utc;
use hawk_model::snapshot::{Snapshot, SnapshotInfo};
use hawk_scan::ScanResult;

use crate::args::{self, Method};
use crate::export_cmd::{check_target, write_file};
use crate::report::{Report, Verdict};
use crate::scan_cmd;

/// FILETIME ticks from 1601 to 1970.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// The arguments of `hawk snapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub path: PathBuf,
    pub target: PathBuf,
    /// Replace an existing file.
    pub force: bool,
}

/// Parses what follows `snapshot`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut path = None;
    let mut target = None;
    let mut force = false;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--out" && target.is_none() {
            target = Some(args::value(&mut rest, "--out")?);
        } else if argument == "--force" && !force {
            force = true;
        } else {
            args::positional(&mut path, argument)?;
        }
    }
    Ok(Args {
        path: path.ok_or("missing <PATH>")?,
        target: target.ok_or("missing --out <file>")?,
        force,
    })
}

/// Runs `hawk snapshot` and returns the exit code.
pub fn run(arguments: &Args) -> ExitCode {
    let mut report = Report::new("snapshot");
    report.add("target", arguments.path.display());
    report.add("file", arguments.target.display());
    let verdict = match save(arguments, &mut report) {
        Ok(()) => Verdict::Pass,
        Err(reason) => Verdict::Fail(reason),
    };
    crate::finish(&report, &verdict, None)
}

pub(crate) fn save(arguments: &Args, report: &mut Report) -> Result<(), String> {
    let target = &arguments.target;
    let failed = |error: io::Error| format!("cannot write {}: {error}", target.display());
    // Checked again when the file is put in place; this only avoids a useless scan.
    check_target(target, arguments.force).map_err(failed)?;

    let (snapshot, result) = take(&arguments.path)?;
    write_file(target, arguments.force, |file| {
        let mut out = BufWriter::new(file);
        snapshot.write_to(&mut out)?;
        out.flush()
    })
    .map_err(failed)?;

    report.add("taken", filetime_utc(snapshot.info.taken));
    if snapshot.info.estimated {
        report.add("notice", "sizes are estimated");
    }
    if !snapshot.info.complete {
        report.add(
            "notice",
            "the scan is incomplete; some folders were skipped",
        );
    }
    let tree = &result.tree;
    report.add_bytes("allocated", tree.total_allocated(tree.root()));
    report.add("files", result.stats.files);
    report.add("folders", result.stats.dirs);
    report.add("skipped_folders", result.skipped.len());
    if let Ok(metadata) = fs::metadata(target) {
        report.add_bytes("written", metadata.len());
    }
    Ok(())
}

/// Scans `path` and reduces the result.
pub(crate) fn take(path: &Path) -> Result<(Snapshot, ScanResult), String> {
    let result = scan_cmd::scan(path, Method::Best, None)?;
    let info = SnapshotInfo {
        taken: filetime_now(),
        estimated: result.estimated,
        complete: !result.stats.cancelled && result.skipped.is_empty(),
    };
    let snapshot = Snapshot::capture(&result.tree, info).map_err(|error| error.to_string())?;
    Ok((snapshot, result))
}

/// The current time in FILETIME ticks; 0, meaning unknown, if the clock is before 1970.
fn filetime_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_nanos() / 100).ok())
        .and_then(|ticks| ticks.checked_add(UNIX_EPOCH_TICKS))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn parses_a_path_a_file_and_force() {
        assert_eq!(
            parse_line(&["data", "--out", "a.hawksnap"]),
            Ok(Args {
                path: PathBuf::from("data"),
                target: PathBuf::from("a.hawksnap"),
                force: false,
            })
        );
        let drive = parse_line(&["--force", "--out", "a", "c:"]).expect("valid");
        assert!(drive.force);
        assert_eq!(drive.path, PathBuf::from("C:\\"));
    }

    #[test]
    fn refuses_missing_and_repeated_arguments() {
        for line in [
            &["data"][..],
            &["--out", "a"],
            &["data", "--out"],
            &["data", "--out", "a", "--out", "b"],
            &["data", "more", "--out", "a"],
            &["data", "--out", "a", "--force", "--force"],
            &["data", "--out", "a", "--unknown"],
        ] {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn the_current_time_is_in_ticks_since_1601() {
        assert!(filetime_utc(filetime_now()).as_str() > "2020");
    }
}
