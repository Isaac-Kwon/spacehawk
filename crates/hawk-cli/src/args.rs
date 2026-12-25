//! Hand-written argument parsing.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use hawk_platform::DriveLetter;

pub const USAGE: &str = "\
usage:
  hawk help | --help
  hawk feasibility boot-sector <DRIVE> [--report <path>]
  hawk feasibility volume-props <DRIVE> [--report <path>]
  hawk feasibility recycle [--dir <dir>] [--report <path>]
  hawk feasibility alloc-size [--dir <dir>] [--report <path>]

DRIVE is written like C:
exit codes: 0 = PASS, 1 = FAIL, 2 = usage error, 3 = SKIP
";

/// One of the feasibility checks with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    BootSector(DriveLetter),
    VolumeProps(DriveLetter),
    Recycle { dir: Option<PathBuf> },
    AllocSize { dir: Option<PathBuf> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Feasibility {
        check: Check,
        report: Option<PathBuf>,
    },
}

/// The options that may follow a check name.
#[derive(Default)]
struct Options {
    drive: Option<DriveLetter>,
    dir: Option<PathBuf>,
    report: Option<PathBuf>,
}

/// Parses the arguments after the program name.
pub fn parse(arguments: &[OsString]) -> Result<Command, String> {
    match arguments {
        [only] if only == "help" || only == "--help" => Ok(Command::Help),
        [group, name, rest @ ..] if group == "feasibility" => feasibility(name, rest),
        [] => Err("missing command".to_string()),
        _ => Err("unknown command".to_string()),
    }
}

fn feasibility(name: &OsStr, rest: &[OsString]) -> Result<Command, String> {
    let (wants_drive, wants_dir) = match name.to_str() {
        Some("boot-sector" | "volume-props") => (true, false),
        Some("recycle" | "alloc-size") => (false, true),
        _ => return Err(format!("unknown feasibility check: {}", name.display())),
    };

    let mut options = Options::default();
    let mut rest = rest.iter();
    while let Some(argument) = rest.next() {
        if argument == "--report" && options.report.is_none() {
            options.report = Some(value(&mut rest, "--report")?);
        } else if wants_dir && argument == "--dir" && options.dir.is_none() {
            options.dir = Some(value(&mut rest, "--dir")?);
        } else if wants_drive && options.drive.is_none() {
            let drive = argument.to_str().and_then(DriveLetter::parse);
            options.drive = Some(drive.ok_or_else(|| {
                format!("not a drive (write it like C:): {}", argument.display())
            })?);
        } else {
            return Err(format!("unexpected argument: {}", argument.display()));
        }
    }

    let Options { drive, dir, report } = options;
    let check = match (name.to_str(), drive) {
        (Some("boot-sector"), Some(drive)) => Check::BootSector(drive),
        (Some("volume-props"), Some(drive)) => Check::VolumeProps(drive),
        (Some("recycle"), _) => Check::Recycle { dir },
        (Some("alloc-size"), _) => Check::AllocSize { dir },
        _ => return Err("missing <DRIVE>".to_string()),
    };
    Ok(Command::Feasibility { check, report })
}

fn value<'a>(
    rest: &mut impl Iterator<Item = &'a OsString>,
    option: &str,
) -> Result<PathBuf, String> {
    rest.next()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("{option} needs a value"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &[&str]) -> Result<Command, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_line(&["help"]), Ok(Command::Help));
        assert_eq!(parse_line(&["--help"]), Ok(Command::Help));
        let drive = DriveLetter::parse("C:").expect("valid drive");
        assert_eq!(
            parse_line(&["feasibility", "boot-sector", "c:", "--report", "r.txt"]),
            Ok(Command::Feasibility {
                check: Check::BootSector(drive),
                report: Some(PathBuf::from("r.txt")),
            })
        );
        assert_eq!(
            parse_line(&["feasibility", "volume-props", "--report", "r", "C:"]),
            Ok(Command::Feasibility {
                check: Check::VolumeProps(drive),
                report: Some(PathBuf::from("r")),
            })
        );
        assert_eq!(
            parse_line(&["feasibility", "recycle", "--dir", "d"]),
            Ok(Command::Feasibility {
                check: Check::Recycle {
                    dir: Some(PathBuf::from("d")),
                },
                report: None,
            })
        );
        assert_eq!(
            parse_line(&["feasibility", "alloc-size"]),
            Ok(Command::Feasibility {
                check: Check::AllocSize { dir: None },
                report: None,
            })
        );
    }

    #[test]
    fn rejects_bad_input() {
        let lines: [&[&str]; 10] = [
            &[],
            &["scan"],
            &["help", "me"],
            &["feasibility"],
            &["feasibility", "nothing"],
            &["feasibility", "boot-sector"],
            &["feasibility", "boot-sector", "C"],
            &["feasibility", "boot-sector", "C:", "D:"],
            &["feasibility", "recycle", "--report"],
            &["feasibility", "volume-props", "C:", "--dir", "d"],
        ];
        for line in lines {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }
}
