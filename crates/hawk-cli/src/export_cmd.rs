//! `hawk export`: scan a folder and write the result as CSV or JSON.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::ExitCode;

use hawk_model::export::{ExportOptions, write_csv, write_json};

use crate::args::{ExportArgs, Format, Method};
use crate::report::{Report, Verdict};
use crate::scan_cmd;

/// Names tried for the temporary file.
const ATTEMPTS: u32 = 100;

/// Runs `hawk export` and returns the exit code.
pub fn run(arguments: &ExportArgs) -> ExitCode {
    let mut report = Report::new("export");
    report.add("target", arguments.path.display());
    report.add("file", arguments.target.display());
    let verdict = match export(arguments, &mut report) {
        Ok(()) => Verdict::Pass,
        Err(reason) => Verdict::Fail(reason),
    };
    crate::finish(&report, &verdict, None)
}

fn export(arguments: &ExportArgs, report: &mut Report) -> Result<(), String> {
    let target = &arguments.target;
    let failed = |error: io::Error| format!("cannot write {}: {error}", target.display());
    // Checked again when the file is put in place; this only avoids a useless scan.
    check_target(target, arguments.force).map_err(failed)?;

    let result = scan_cmd::scan(&arguments.path, Method::Best, None)?;
    let options = ExportOptions {
        folders_only: arguments.folders_only,
        estimated: result.estimated,
        separator: MAIN_SEPARATOR,
        ..ExportOptions::default()
    };
    write_file(target, arguments.force, |file| match arguments.format {
        Format::Csv => write_csv(&result.tree, &options, file),
        Format::Json => write_json(&result.tree, &options, file),
    })
    .map_err(failed)?;

    if result.estimated {
        report.add("notice", "sizes are estimated");
    }
    report.add("files", result.stats.files);
    report.add("folders", result.stats.dirs);
    report.add("skipped_folders", result.skipped.len());
    if let Ok(metadata) = fs::metadata(target) {
        report.add_bytes("written", metadata.len());
    }
    Ok(())
}

/// Whether the target is free, or may be replaced and is an ordinary file.
pub(crate) fn check_target(target: &Path, force: bool) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(metadata) if force && metadata.is_file() => Ok(()),
        Ok(_) if force => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "it exists and is not an ordinary file",
        )),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the file exists; use --force to replace it",
        )),
    }
}

/// Lets `write` fill a temporary file next to `target` and then renames it, so that the
/// target is never incomplete. An existing file is replaced only with `force`.
pub(crate) fn write_file(
    target: &Path,
    force: bool,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let (temporary, mut file) = create_temporary(target)?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    // Windows cannot rename or remove a file that is still open.
    drop(file);
    let result = written.and_then(|()| put_in_place(&temporary, target, force));
    if result.is_err() {
        // The first error is the one worth reporting.
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_temporary(target: &Path) -> io::Result<(PathBuf, File)> {
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "it has no file name"))?;
    for attempt in 0..ATTEMPTS {
        let mut temporary = OsString::from(name);
        temporary.push(format!(".{}-{attempt}.tmp", std::process::id()));
        let path = target.with_file_name(temporary);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free name for a temporary file",
    ))
}

fn put_in_place(temporary: &Path, target: &Path, force: bool) -> io::Result<()> {
    check_target(target, force)?;
    if force {
        return fs::rename(temporary, target);
    }
    // Renaming replaces an existing file without asking. Creating the target first fails if
    // someone else made it in the meantime, so only our own empty file is replaced.
    drop(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?,
    );
    fs::rename(temporary, target).inspect_err(|_| {
        let _ = fs::remove_file(target);
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    /// A new folder that is removed with everything in it at the end of the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "spacehawk-export-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir(&path).expect("create scratch folder");
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .expect("list")
                .map(|entry| entry.expect("entry").file_name().display().to_string())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                println!("could not remove {}: {error}", self.0.display());
            }
        }
    }

    #[test]
    fn an_existing_file_needs_force() {
        let scratch = Scratch::new("force");
        let target = scratch.0.join("out.csv");
        let write = |force: bool, text: &str| {
            write_file(&target, force, |file| file.write_all(text.as_bytes()))
        };
        write(false, "one").expect("new file");
        let refused = write(false, "two").map_err(|error| error.kind());
        assert_eq!(refused, Err(io::ErrorKind::AlreadyExists));
        assert_eq!(fs::read_to_string(&target).expect("read"), "one");
        write(true, "three").expect("replaced");
        assert_eq!(fs::read_to_string(&target).expect("read"), "three");
        assert_eq!(scratch.names(), ["out.csv"]);
    }

    #[test]
    fn a_failed_write_leaves_everything_as_it_was() {
        let scratch = Scratch::new("fail");
        let target = scratch.0.join("out.csv");
        let fail = |file: &mut File| {
            file.write_all(b"half")?;
            Err(io::Error::other("broke"))
        };
        write_file(&target, false, fail).expect_err("must fail");
        assert!(scratch.names().is_empty());
        fs::write(&target, "old").expect("write");
        write_file(&target, true, fail).expect_err("must fail");
        assert_eq!(scratch.names(), ["out.csv"]);
        assert_eq!(fs::read_to_string(&target).expect("read"), "old");
        // A folder is never replaced.
        write_file(&scratch.0, true, |_| Ok(())).expect_err("must fail");
        assert_eq!(scratch.names(), ["out.csv"]);
    }

    #[test]
    fn exports_a_scanned_folder() {
        let scratch = Scratch::new("scan");
        let folder = scratch.0.join("data");
        fs::create_dir(&folder).expect("create");
        fs::write(folder.join("한글, a.txt"), "hello").expect("write");
        for (format, name) in [(Format::Csv, "o.csv"), (Format::Json, "o.json")] {
            let arguments = ExportArgs {
                path: folder.clone(),
                format,
                target: scratch.0.join(name),
                folders_only: false,
                force: false,
            };
            export(&arguments, &mut Report::new("test")).expect("export");
            let text = fs::read_to_string(&arguments.target).expect("read");
            assert!(text.contains("한글, a.txt"), "{text}");
            assert_eq!(text.starts_with('\u{FEFF}'), format == Format::Csv);
            export(&arguments, &mut Report::new("test")).expect_err("exists");
        }
        assert_eq!(scratch.names(), ["data", "o.csv", "o.json"]);
    }
}
