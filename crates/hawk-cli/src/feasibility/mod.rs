//! The M0 feasibility checks of KICKOFF section 11 that do not need a window.

mod alloc_size;
mod boot_sector;
mod recycle;
mod volume_props;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use hawk_platform::path::plain_path;

use crate::args::Check;
use crate::report::{Report, Verdict};

/// Runs a check, prints and saves its report, and returns the exit code.
pub fn run(check: &Check, report_path: Option<&Path>) -> ExitCode {
    let name = match check {
        Check::BootSector(_) => "boot-sector",
        Check::VolumeProps(_) => "volume-props",
        Check::Recycle { .. } => "recycle",
        Check::AllocSize { .. } => "alloc-size",
    };
    let mut report = Report::new(name);
    // `cfg!` rather than `#[cfg]`, so that the checks are compiled and linted everywhere.
    let verdict = if cfg!(windows) {
        match check {
            Check::BootSector(drive) => boot_sector::run(*drive, &mut report),
            Check::VolumeProps(drive) => volume_props::run(*drive, &mut report),
            Check::Recycle { dir } => recycle::run(dir.as_deref(), &mut report),
            Check::AllocSize { dir } => alloc_size::run(dir.as_deref(), &mut report),
        }
    } else {
        Verdict::Skip("Windows only".to_string())
    };
    match report.emit(&verdict, report_path) {
        Ok(()) => ExitCode::from(verdict.exit_code()),
        Err(error) => {
            eprintln!("hawk: cannot write the report: {error}");
            ExitCode::FAILURE
        }
    }
}

/// A name that no other run uses.
fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// Creates a new directory below `base` (default: the temporary directory) and returns
/// its plain absolute path. Canonicalizing also expands 8.3 short names, which matters
/// when the path is compared with the one recorded in the Recycle Bin.
fn scratch_dir(base: Option<&Path>, label: &str) -> Result<PathBuf, String> {
    let base = base.map_or_else(std::env::temp_dir, Path::to_path_buf);
    let base = fs::canonicalize(&base)
        .map_err(|error| format!("cannot resolve {}: {error}", base.display()))?;
    let dir = plain_path(&base).join(format!("spacehawk-feas-{label}-{}", unique_suffix()));
    fs::create_dir(&dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    Ok(dir)
}

/// Removes a directory made by [`scratch_dir`] and reports whether that worked.
fn remove_scratch_dir(dir: &Path, report: &mut Report) {
    match fs::remove_dir_all(dir) {
        Ok(()) => report.add("temp_dir_removed", "yes"),
        Err(error) => report.add("temp_dir_removed", format!("no ({error})")),
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}
