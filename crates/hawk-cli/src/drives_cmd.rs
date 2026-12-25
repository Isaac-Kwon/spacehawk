//! `hawk drives`: list the drive letters in use with their space.

use std::ffi::OsString;
use std::process::ExitCode;

use hawk_model::json::Json;
use hawk_platform::drives::{self, DriveInfo, DriveState};

use crate::json_out::{self, Fields};
use crate::report::{Report, Verdict, human_bytes, percent};
use crate::scan_cmd::printable;

/// Checks what follows `drives`: nothing.
pub fn parse(arguments: &[OsString]) -> Result<(), String> {
    match arguments {
        [] => Ok(()),
        [argument, ..] => Err(format!("unexpected argument: {}", argument.display())),
    }
}

/// Runs `hawk drives` and returns the exit code. Finding no drives is no failure.
pub fn run(json: bool) -> ExitCode {
    let drives = drives::list();
    if json {
        return json_out::finish("drives", Ok(json_fields(&drives)));
    }
    let mut report = Report::new("drives");
    describe(&drives, &mut report);
    crate::finish(&report, &Verdict::Pass, None)
}

fn json_fields(drives: &[DriveInfo]) -> Fields {
    let drives = drives.iter().map(|drive| {
        Json::object([
            ("letter", drive.letter.to_string().into()),
            ("state", state(drive).into()),
            ("capacity", drive.capacity.into()),
            ("free", drive.free.into()),
            ("used", used(drive).into()),
            ("file_system", drive.file_system.clone().into()),
        ])
    });
    json_out::fields([("drives", Json::array(drives))])
}

fn describe(drives: &[DriveInfo], report: &mut Report) {
    report.add("drives", drives.len());
    if drives.is_empty() {
        report.add("notice", "this computer has no drive letters");
        return;
    }
    let row = |cells: [&str; 7]| {
        let [drive, capacity, used, free, share, file_system, state] = cells;
        format!(
            "{drive:<5}  {capacity:>12}  {used:>12}  {free:>12}  {share:>6}  {file_system:<11}  {state}"
        )
    };
    report.raw(&row([
        "drive",
        "capacity",
        "used",
        "free",
        "used %",
        "file system",
        "state",
    ]));
    let bytes = |bytes: Option<u64>| bytes.map_or_else(|| "-".to_string(), human_bytes);
    for drive in drives {
        let share = match (used(drive), drive.capacity) {
            (Some(used), Some(capacity)) => percent(used, capacity),
            _ => "-".to_string(),
        };
        report.raw(&row([
            &drive.letter.to_string(),
            &bytes(drive.capacity),
            &bytes(used(drive)),
            &bytes(drive.free),
            &share,
            &printable(drive.file_system.as_deref().unwrap_or("-")),
            state(drive),
        ]));
    }
}

/// `None` also if the two numbers contradict each other.
fn used(drive: &DriveInfo) -> Option<u64> {
    drive.capacity?.checked_sub(drive.free?)
}

fn state(drive: &DriveInfo) -> &'static str {
    match drive.state {
        DriveState::Ready => "ready",
        DriveState::NotReady => "not_ready",
        DriveState::NotResponding => "not_responding",
    }
}

#[cfg(test)]
mod tests {
    use hawk_platform::DriveLetter;

    use super::*;

    fn made() -> [DriveInfo; 3] {
        let drive =
            |letter, state, space: Option<(u64, u64)>, file_system: Option<&str>| DriveInfo {
                letter: DriveLetter::parse(letter).expect("valid drive"),
                state,
                capacity: space.map(|(capacity, _)| capacity),
                free: space.map(|(_, free)| free),
                file_system: file_system.map(str::to_string),
            };
        [
            drive("C:", DriveState::Ready, Some((4096, 1024)), Some("NTFS")),
            drive("D:", DriveState::NotReady, None, None),
            drive("N:", DriveState::NotResponding, Some((1, 2)), None),
        ]
    }

    #[test]
    fn lists_known_and_unknown_values() {
        let mut report = Report::new("drives");
        describe(&made(), &mut report);
        assert_eq!(
            report.render(&Verdict::Pass),
            "check: drives\ndrives: 3\n\
             drive      capacity          used          free  used %  file system  state\n\
             C:          4.0 KiB       3.0 KiB       1.0 KiB   75.0%  NTFS         ready\n\
             D:                -             -             -       -  -            not_ready\n\
             N:              1 B             -           2 B       -  -            not_responding\n\
             RESULT: PASS\n"
        );
    }

    #[test]
    fn says_that_there_are_no_drives() {
        let mut report = Report::new("drives");
        describe(&[], &mut report);
        assert_eq!(
            report.render(&Verdict::Pass),
            "check: drives\ndrives: 0\nnotice: this computer has no drive letters\nRESULT: PASS\n"
        );
        assert_eq!(
            Json::Object(json_fields(&[])).to_string(),
            r#"{"drives":[]}"#
        );
    }

    #[test]
    fn json_has_null_for_what_is_unknown() {
        let [c, d, _] = made();
        assert_eq!(
            Json::Object(json_fields(&[c, d])).to_string(),
            "{\"drives\":[\
             {\"letter\":\"C:\",\"state\":\"ready\",\"capacity\":4096,\"free\":1024,\
             \"used\":3072,\"file_system\":\"NTFS\"},\
             {\"letter\":\"D:\",\"state\":\"not_ready\",\"capacity\":null,\"free\":null,\
             \"used\":null,\"file_system\":null}]}"
        );
    }
}
