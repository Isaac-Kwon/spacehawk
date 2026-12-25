//! `hawk reconcile`: explain the used space of a drive.

use std::path::Path;
use std::process::ExitCode;

use hawk_platform::DriveLetter;
use hawk_scan::reconcile::{Certainty, Line, LineKind, Reconciliation, VolumeUsage, reconcile};

use crate::args::Method;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd;

/// Runs `hawk reconcile` and returns the exit code. PASS means that the breakdown was
/// made, however large the unexplained part is.
pub fn run(drive: DriveLetter, report_path: Option<&Path>) -> ExitCode {
    let mut report = Report::new("reconcile");
    report.add("drive", drive);
    // `cfg!` rather than `#[cfg]`, so that the command is compiled and linted everywhere.
    let verdict = if cfg!(windows) {
        match explain(drive, &mut report) {
            Ok(()) => Verdict::Pass,
            Err(reason) => Verdict::Fail(reason),
        }
    } else {
        Verdict::Skip("Windows only".to_string())
    };
    crate::finish(&report, &verdict, report_path)
}

fn explain(drive: DriveLetter, report: &mut Report) -> Result<(), String> {
    let result = scan_cmd::scan(&drive.root(), Method::Best, None)?;
    let facts = VolumeUsage::query(&drive.root())
        .map_err(|error| format!("cannot find the size of the drive: {error}"))?;
    let parts = reconcile(&result, &facts).ok_or("the scan was not of the whole drive")?;
    let scanner = if result.ntfs.is_some() {
        "MFT"
    } else {
        "directory walker"
    };
    report.add("scanner", scanner);
    describe(&parts, report);
    Ok(())
}

fn describe(parts: &Reconciliation, report: &mut Report) {
    report.add_bytes("capacity", parts.capacity);
    report.add_bytes("free", parts.free);
    report.add_bytes("used", parts.used);
    for line in &parts.lines {
        let name = match line.kind {
            LineKind::ScannedFiles => "scanned_files",
            LineKind::NtfsMetadata => "ntfs_metadata",
            LineKind::AccessDenied => "access_denied",
            LineKind::ShadowCopies => "shadow_copies",
            LineKind::Other => "other",
        };
        report.add(name, describe_line(line));
    }
    report.add("access_denied_folders", parts.denied_folders);
    report.add("unexplained_bytes", parts.unexplained);
    let sign = if parts.unexplained < 0 { "-" } else { "" };
    let size = human_bytes(parts.unexplained.unsigned_abs());
    report.add("unexplained_human", format_args!("{sign}{size}"));
}

fn describe_line(line: &Line) -> String {
    let certainty = match line.certainty {
        Certainty::Measured => "measured",
        Certainty::Estimated => "estimated",
        Certainty::Unidentified => "unidentified",
    };
    match line.bytes {
        Some(bytes) => format!(
            "{bytes} bytes ({}), {certainty}: {}",
            human_bytes(bytes),
            line.note
        ),
        None => format!("unknown size, {certainty}: {}", line.note),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_every_line_with_its_certainty_and_a_negative_remainder() {
        let line = |kind, bytes, certainty| Line {
            kind,
            bytes,
            certainty,
            counted: true,
            note: "why".to_string(),
        };
        let parts = Reconciliation {
            capacity: 4096,
            free: 1024,
            used: 3072,
            lines: vec![
                line(LineKind::ScannedFiles, Some(5120), Certainty::Estimated),
                line(LineKind::NtfsMetadata, Some(0), Certainty::Measured),
                line(LineKind::AccessDenied, None, Certainty::Unidentified),
            ],
            unexplained: -2048,
            denied_folders: 7,
        };
        let mut report = Report::new("reconcile");
        describe(&parts, &mut report);
        let text = report.render(&Verdict::Pass);
        for expected in [
            "used_bytes: 3072\n",
            "scanned_files: 5120 bytes (5.0 KiB), estimated: why\n",
            "ntfs_metadata: 0 bytes (0 B), measured: why\n",
            "access_denied: unknown size, unidentified: why\n",
            "access_denied_folders: 7\n",
            "unexplained_bytes: -2048\n",
            "unexplained_human: -2.0 KiB\n",
            "RESULT: PASS\n",
        ] {
            assert!(text.contains(expected), "{expected:?} not in:\n{text}");
        }
    }
}
