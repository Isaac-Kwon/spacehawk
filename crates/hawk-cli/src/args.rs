//! Hand-written argument parsing.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use hawk_platform::DriveLetter;

use crate::{
    builds_cmd, diff_cmd, drives_cmd, empty_cmd, find_cmd, old_cmd, snapshot_cmd, tree_cmd,
    types_cmd,
};

pub const USAGE: &str = "\
usage:
  hawk help | --help
  hawk scan <PATH> [--mft | --walk] [--top <N>] [--threads <N>] [--files] [--report <path>]
  hawk compare <DRIVE> [--top <N>] [--report <path>]
  hawk check-sizes <PATH> [--sample <N>] [--report <path>]
  hawk reconcile <DRIVE> [--report <path>]
  hawk export <PATH> --csv <file> | --json <file> [--folders-only] [--force]
  hawk hints <PATH>
  hawk types <PATH> [--mft | --walk]
  hawk info <PATH>
  hawk old <PATH> [--days <N>] [--top <N>]
  hawk find <PATH> <QUERY> [--files | --folders] [--top <N>] [--mft | --walk]
  hawk builds <PATH> [--top <N>]
  hawk empty <PATH> [--top <N>] [--mft | --walk]
  hawk snapshot <PATH> --out <file> [--force]
  hawk diff <OLD> <NEW> [--depth <N>] [--top <N>]
  hawk bench synthetic [--files <N>] [--seed <S>]
  hawk bench treemap [--files <N>] [--seed <S>] [--width <PX>] [--height <PX>]
  hawk feasibility boot-sector <DRIVE> [--report <path>]
  hawk feasibility volume-props <DRIVE> [--report <path>]
  hawk feasibility recycle [--dir <dir>] [--report <path>]
  hawk feasibility alloc-size [--dir <dir>] [--report <path>]

DRIVE is written like C:
scan lists the largest direct children of PATH, or with --files the largest files. The root
of an NTFS drive is read through its MFT if that is possible (administrator rights) and
walked otherwise; --mft and --walk allow only one of the two.
compare scans a drive in both ways and explains the differences
export replaces an existing file only with --force
hints lists data that is often worth cleaning up; it never deletes anything
types adds up the sizes by kind of file, such as videos or documents
info describes a folder: its sizes, dates, attributes, largest files and extensions
old lists files and folders in which nothing was modified for N days (default 365)
find lists the largest files and folders that match all words of QUERY, ignoring case. A word
matches a part of the name, with * or ? the whole name, and with \\ or / the path below PATH
(* also stands for \\). Quote QUERY for the shell; \"quotes\" in it keep spaces in a word.
builds lists build output by project; it never deletes anything
empty lists folders without any files; it never deletes anything
snapshot saves a scan; diff compares two of them, or a snapshot with a folder to scan now
exit codes: 0 = PASS, 1 = FAIL, 2 = usage error, 3 = SKIP
";

/// Rows `scan` prints when `--top` is not given.
pub const DEFAULT_TOP: usize = 20;
/// Files `check-sizes` compares when `--sample` is not given.
pub const DEFAULT_SAMPLE: usize = 2000;
/// Files `bench synthetic` generates when `--files` is not given.
pub const DEFAULT_BENCH_FILES: u32 = 1_000_000;
/// Seed of `bench synthetic` when `--seed` is not given.
pub const DEFAULT_SEED: u64 = 1;
/// Files and picture size of `bench treemap` (KICKOFF milestone M3, a 4K screen).
pub const DEFAULT_TREEMAP_FILES: u32 = 2_000_000;
pub const DEFAULT_TREEMAP_SIZE: (u32, u32) = (3840, 2160);
const MAX_TREEMAP_SIDE: u32 = 16_384;
const MAX_THREADS: usize = 256;
const MAX_BENCH_FILES: u32 = 20_000_000;

/// Which scanner to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    /// The MFT if possible, otherwise the directory walker.
    #[default]
    Best,
    Mft,
    Walk,
}

/// The arguments of `hawk scan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanArgs {
    pub path: PathBuf,
    pub method: Method,
    pub top: usize,
    /// `None` means the scanner's default.
    pub threads: Option<usize>,
    /// List the largest files instead of the direct children.
    pub files: bool,
    pub report: Option<PathBuf>,
}

/// The file format of `hawk export`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}

/// The arguments of `hawk export`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportArgs {
    pub path: PathBuf,
    pub format: Format,
    pub target: PathBuf,
    pub folders_only: bool,
    /// Replace an existing file.
    pub force: bool,
}

/// The arguments of `hawk bench treemap`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreemapArgs {
    pub files: u32,
    pub seed: u64,
    pub width: u32,
    pub height: u32,
}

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
    Scan(ScanArgs),
    Compare {
        drive: DriveLetter,
        top: usize,
        report: Option<PathBuf>,
    },
    CheckSizes {
        path: PathBuf,
        sample: usize,
        report: Option<PathBuf>,
    },
    Reconcile {
        drive: DriveLetter,
        report: Option<PathBuf>,
    },
    Export(ExportArgs),
    Hints {
        path: PathBuf,
    },
    Info {
        path: PathBuf,
    },
    Old(old_cmd::Args),
    Find(find_cmd::Args),
    Drives,
    Tree(tree_cmd::Args),
    Types(types_cmd::Args),
    Builds(builds_cmd::Args),
    Empty(empty_cmd::Args),
    Snapshot(snapshot_cmd::Args),
    Diff(diff_cmd::Args),
    BenchSynthetic {
        files: u32,
        seed: u64,
    },
    BenchTreemap(TreemapArgs),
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

/// Commands that take `--json`. `export` has an option of the same name with another meaning.
const JSON_COMMANDS: [&str; 11] = [
    "scan", "find", "types", "info", "old", "builds", "empty", "hints", "diff", "drives", "tree",
];

/// Takes one `--json` out of the arguments of a command that can print JSON. Everywhere else
/// it stays and [`parse`] refuses it.
pub fn take_json(mut arguments: Vec<OsString>) -> (bool, Vec<OsString>) {
    let known = arguments
        .first()
        .is_some_and(|name| JSON_COMMANDS.iter().any(|command| name == command));
    let position = arguments.iter().position(|argument| argument == "--json");
    match position {
        Some(position) if known => {
            arguments.remove(position);
            (true, arguments)
        }
        _ => (false, arguments),
    }
}

/// Parses the arguments after the program name.
pub fn parse(arguments: &[OsString]) -> Result<Command, String> {
    match arguments {
        [only] if only == "help" || only == "--help" => Ok(Command::Help),
        [group, name, rest @ ..] if group == "feasibility" => feasibility(name, rest),
        [name, rest @ ..] if name == "scan" => scan(rest),
        [name, rest @ ..] if name == "compare" => compare(rest),
        [name, rest @ ..] if name == "check-sizes" => check_sizes(rest),
        [name, rest @ ..] if name == "reconcile" => reconcile(rest),
        [name, rest @ ..] if name == "export" => export(rest),
        [name, rest @ ..] if name == "hints" => hints(rest),
        [name, rest @ ..] if name == "info" => info(rest),
        [name, rest @ ..] if name == "old" => old_cmd::parse(rest).map(Command::Old),
        [name, rest @ ..] if name == "find" => find_cmd::parse(rest).map(Command::Find),
        [name, rest @ ..] if name == "drives" => drives_cmd::parse(rest).map(|()| Command::Drives),
        [name, rest @ ..] if name == "tree" => tree_cmd::parse(rest).map(Command::Tree),
        [name, rest @ ..] if name == "types" => types_cmd::parse(rest).map(Command::Types),
        [name, rest @ ..] if name == "builds" => builds_cmd::parse(rest).map(Command::Builds),
        [name, rest @ ..] if name == "empty" => empty_cmd::parse(rest).map(Command::Empty),
        [name, rest @ ..] if name == "snapshot" => snapshot_cmd::parse(rest).map(Command::Snapshot),
        [name, rest @ ..] if name == "diff" => diff_cmd::parse(rest).map(Command::Diff),
        [group, name, rest @ ..] if group == "bench" && name == "synthetic" => bench(rest),
        [group, name, rest @ ..] if group == "bench" && name == "treemap" => bench_treemap(rest),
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
            options.drive = Some(drive_letter(argument)?);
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

fn scan(arguments: &[OsString]) -> Result<Command, String> {
    let mut path = None;
    let mut method = Method::Best;
    let mut top = None;
    let mut threads = None;
    let mut files = false;
    let mut report = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--mft" && method == Method::Best {
            method = Method::Mft;
        } else if argument == "--walk" && method == Method::Best {
            method = Method::Walk;
        } else if argument == "--top" && top.is_none() {
            top = Some(number(&mut rest, "--top", 0, usize::MAX)?);
        } else if argument == "--threads" && threads.is_none() {
            threads = Some(number(&mut rest, "--threads", 1, MAX_THREADS)?);
        } else if argument == "--files" && !files {
            files = true;
        } else if argument == "--report" && report.is_none() {
            report = Some(value(&mut rest, "--report")?);
        } else {
            positional(&mut path, argument)?;
        }
    }
    Ok(Command::Scan(ScanArgs {
        path: path.ok_or("missing <PATH>")?,
        method,
        top: top.unwrap_or(DEFAULT_TOP),
        threads,
        files,
        report,
    }))
}

fn compare(arguments: &[OsString]) -> Result<Command, String> {
    let mut drive = None;
    let mut top = None;
    let mut report = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--top" && top.is_none() {
            top = Some(number(&mut rest, "--top", 0, usize::MAX)?);
        } else if argument == "--report" && report.is_none() {
            report = Some(value(&mut rest, "--report")?);
        } else if drive.is_none() {
            drive = Some(drive_letter(argument)?);
        } else {
            return Err(format!("unexpected argument: {}", argument.display()));
        }
    }
    Ok(Command::Compare {
        drive: drive.ok_or("missing <DRIVE>")?,
        top: top.unwrap_or(DEFAULT_TOP),
        report,
    })
}

fn drive_letter(argument: &OsStr) -> Result<DriveLetter, String> {
    argument
        .to_str()
        .and_then(DriveLetter::parse)
        .ok_or_else(|| format!("not a drive (write it like C:): {}", argument.display()))
}

fn check_sizes(arguments: &[OsString]) -> Result<Command, String> {
    let mut path = None;
    let mut sample = None;
    let mut report = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--sample" && sample.is_none() {
            sample = Some(number(&mut rest, "--sample", 1, usize::MAX)?);
        } else if argument == "--report" && report.is_none() {
            report = Some(value(&mut rest, "--report")?);
        } else {
            positional(&mut path, argument)?;
        }
    }
    Ok(Command::CheckSizes {
        path: path.ok_or("missing <PATH>")?,
        sample: sample.unwrap_or(DEFAULT_SAMPLE),
        report,
    })
}

fn reconcile(arguments: &[OsString]) -> Result<Command, String> {
    let mut drive = None;
    let mut report = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--report" && report.is_none() {
            report = Some(value(&mut rest, "--report")?);
        } else if drive.is_none() {
            let parsed = argument.to_str().and_then(DriveLetter::parse);
            drive = Some(parsed.ok_or_else(|| {
                format!("not a drive (write it like C:): {}", argument.display())
            })?);
        } else {
            return Err(format!("unexpected argument: {}", argument.display()));
        }
    }
    Ok(Command::Reconcile {
        drive: drive.ok_or("missing <DRIVE>")?,
        report,
    })
}

fn export(arguments: &[OsString]) -> Result<Command, String> {
    let mut path = None;
    let mut output = None;
    let mut folders_only = false;
    let mut force = false;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--csv" && output.is_none() {
            output = Some((Format::Csv, value(&mut rest, "--csv")?));
        } else if argument == "--json" && output.is_none() {
            output = Some((Format::Json, value(&mut rest, "--json")?));
        } else if argument == "--folders-only" && !folders_only {
            folders_only = true;
        } else if argument == "--force" && !force {
            force = true;
        } else {
            positional(&mut path, argument)?;
        }
    }
    let path = path.ok_or("missing <PATH>")?;
    let (format, target) = output.ok_or("missing --csv <file> or --json <file>")?;
    Ok(Command::Export(ExportArgs {
        path,
        format,
        target,
        folders_only,
        force,
    }))
}

fn hints(arguments: &[OsString]) -> Result<Command, String> {
    let mut path = None;
    for argument in arguments {
        positional(&mut path, argument)?;
    }
    Ok(Command::Hints {
        path: path.ok_or("missing <PATH>")?,
    })
}

fn info(arguments: &[OsString]) -> Result<Command, String> {
    let mut path = None;
    for argument in arguments {
        positional(&mut path, argument)?;
    }
    Ok(Command::Info {
        path: path.ok_or("missing <PATH>")?,
    })
}

fn bench(arguments: &[OsString]) -> Result<Command, String> {
    let mut files = None;
    let mut seed = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--files" && files.is_none() {
            files = Some(number(&mut rest, "--files", 0, MAX_BENCH_FILES)?);
        } else if argument == "--seed" && seed.is_none() {
            seed = Some(number(&mut rest, "--seed", 0, u64::MAX)?);
        } else {
            return Err(format!("unexpected argument: {}", argument.display()));
        }
    }
    Ok(Command::BenchSynthetic {
        files: files.unwrap_or(DEFAULT_BENCH_FILES),
        seed: seed.unwrap_or(DEFAULT_SEED),
    })
}

fn bench_treemap(arguments: &[OsString]) -> Result<Command, String> {
    let mut files = None;
    let mut seed = None;
    let mut width = None;
    let mut height = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--files" && files.is_none() {
            files = Some(number(&mut rest, "--files", 1, MAX_BENCH_FILES)?);
        } else if argument == "--seed" && seed.is_none() {
            seed = Some(number(&mut rest, "--seed", 0, u64::MAX)?);
        } else if argument == "--width" && width.is_none() {
            width = Some(number(&mut rest, "--width", 1, MAX_TREEMAP_SIDE)?);
        } else if argument == "--height" && height.is_none() {
            height = Some(number(&mut rest, "--height", 1, MAX_TREEMAP_SIDE)?);
        } else {
            return Err(format!("unexpected argument: {}", argument.display()));
        }
    }
    Ok(Command::BenchTreemap(TreemapArgs {
        files: files.unwrap_or(DEFAULT_TREEMAP_FILES),
        seed: seed.unwrap_or(DEFAULT_SEED),
        width: width.unwrap_or(DEFAULT_TREEMAP_SIZE.0),
        height: height.unwrap_or(DEFAULT_TREEMAP_SIZE.1),
    }))
}

/// Takes `argument` as the one `<PATH>`. A bare drive such as `C:` means its root, not the
/// current directory on that drive.
pub(crate) fn positional(path: &mut Option<PathBuf>, argument: &OsStr) -> Result<(), String> {
    let is_option = argument.to_str().is_some_and(|text| text.starts_with("--"));
    if path.is_some() || argument.is_empty() || is_option {
        return Err(format!("unexpected argument: {}", argument.display()));
    }
    let drive = argument.to_str().and_then(DriveLetter::parse);
    *path = Some(drive.map_or_else(|| PathBuf::from(argument), DriveLetter::root));
    Ok(())
}

pub(crate) fn number<'a, T>(
    rest: &mut impl Iterator<Item = &'a OsString>,
    option: &str,
    min: T,
    max: T,
) -> Result<T, String>
where
    T: std::str::FromStr + PartialOrd + std::fmt::Display,
{
    let text = rest
        .next()
        .ok_or_else(|| format!("{option} needs a value"))?;
    text.to_str()
        .and_then(|text| text.parse::<T>().ok())
        .filter(|number| *number >= min && *number <= max)
        .ok_or_else(|| {
            format!(
                "{option} needs a number from {min} to {max}: {}",
                text.display()
            )
        })
}

/// A size in bytes: a whole number with an optional unit such as `K`, `KB` or `KiB` in any
/// letter case. All units are multiples of 1024.
pub(crate) fn size<'a>(
    rest: &mut impl Iterator<Item = &'a OsString>,
    option: &str,
) -> Result<u64, String> {
    let text = rest
        .next()
        .ok_or_else(|| format!("{option} needs a value"))?;
    text.to_str().and_then(parse_size).ok_or_else(|| {
        format!(
            "{option} needs a size such as 4096, 500K or 10MB: {}",
            text.display()
        )
    })
}

fn parse_size(text: &str) -> Option<u64> {
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit: u64 = match text.strip_prefix(digits)?.to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => 1 << 20,
        "g" | "gb" | "gib" => 1 << 30,
        "t" | "tb" | "tib" => 1 << 40,
        _ => return None,
    };
    // `parse` alone would also take a plus sign.
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()?.checked_mul(unit)
}

pub(crate) fn value<'a>(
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
    fn takes_json_only_from_commands_that_know_it() {
        let take = |line: &[&str]| {
            let (json, rest) = take_json(line.iter().map(OsString::from).collect());
            (json, parse(&rest).is_ok())
        };
        assert_eq!(take(&["scan", "d", "--json"]), (true, true));
        assert_eq!(take(&["find", "--json", "d", "x"]), (true, true));
        assert_eq!(take(&["drives", "--json"]), (true, true));
        assert_eq!(take(&["drives", "C:"]), (false, false));
        assert_eq!(take(&["tree", "d", "--json"]), (true, true));
        assert_eq!(take(&["scan", "d"]), (false, true));
        assert_eq!(take(&["scan", "d", "--json", "--json"]), (true, false));
        assert_eq!(take(&["compare", "C:", "--json"]), (false, false));
        assert_eq!(take(&["export", "d", "--json", "f"]), (false, true));
        assert_eq!(take(&[]), (false, false));
    }

    #[test]
    fn parses_sizes() {
        for (text, bytes) in [
            ("0", 0),
            ("4096", 4096),
            ("7b", 7),
            ("1K", 1 << 10),
            ("2kB", 2 << 10),
            ("3KiB", 3 << 10),
            ("10m", 10 << 20),
            ("1GB", 1 << 30),
            ("16777215TIB", 16_777_215 << 40),
            ("18446744073709551615", u64::MAX),
        ] {
            assert_eq!(parse_size(text), Some(bytes), "{text}");
        }
        for text in [
            "",
            "K",
            "-1",
            "+1",
            "1.5G",
            "1 K",
            "1KK",
            "1P",
            "K1",
            "16777216T",
            "18446744073709551616",
        ] {
            assert_eq!(parse_size(text), None, "{text}");
        }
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
    fn parses_scan_check_sizes_and_bench() {
        assert_eq!(
            parse_line(&["scan", "dir"]),
            Ok(Command::Scan(ScanArgs {
                path: PathBuf::from("dir"),
                method: Method::Best,
                top: DEFAULT_TOP,
                threads: None,
                files: false,
                report: None,
            }))
        );
        assert_eq!(
            parse_line(&[
                "scan",
                "--files",
                "--mft",
                "--top",
                "5",
                "c:",
                "--threads",
                "4",
                "--report",
                "r"
            ]),
            Ok(Command::Scan(ScanArgs {
                path: PathBuf::from(r"C:\"),
                method: Method::Mft,
                top: 5,
                threads: Some(4),
                files: true,
                report: Some(PathBuf::from("r")),
            }))
        );
        assert_eq!(
            parse_line(&["compare", "c:", "--top", "3"]),
            Ok(Command::Compare {
                drive: DriveLetter::parse("C:").expect("valid drive"),
                top: 3,
                report: None,
            })
        );
        assert_eq!(
            parse_line(&["check-sizes", "d", "--sample", "7"]),
            Ok(Command::CheckSizes {
                path: PathBuf::from("d"),
                sample: 7,
                report: None,
            })
        );
        assert_eq!(
            parse_line(&["bench", "synthetic"]),
            Ok(Command::BenchSynthetic {
                files: DEFAULT_BENCH_FILES,
                seed: DEFAULT_SEED,
            })
        );
        assert_eq!(
            parse_line(&["bench", "synthetic", "--seed", "9", "--files", "100"]),
            Ok(Command::BenchSynthetic {
                files: 100,
                seed: 9,
            })
        );
    }

    #[test]
    fn parses_reconcile() {
        assert_eq!(
            parse_line(&["reconcile", "--report", "r", "c:"]),
            Ok(Command::Reconcile {
                drive: DriveLetter::parse("C:").expect("valid drive"),
                report: Some(PathBuf::from("r")),
            })
        );
        let lines: [&[&str]; 4] = [
            &["reconcile"],
            &["reconcile", r"C:\Users"],
            &["reconcile", "C:", "D:"],
            &["reconcile", "C:", "--report"],
        ];
        for line in lines {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn parses_export_and_hints() {
        assert_eq!(
            parse_line(&["export", "c:", "--csv", "out.csv"]),
            Ok(Command::Export(ExportArgs {
                path: PathBuf::from(r"C:\"),
                format: Format::Csv,
                target: PathBuf::from("out.csv"),
                folders_only: false,
                force: false,
            }))
        );
        assert_eq!(
            parse_line(&["export", "--force", "--json", "o", "--folders-only", "d"]),
            Ok(Command::Export(ExportArgs {
                path: PathBuf::from("d"),
                format: Format::Json,
                target: PathBuf::from("o"),
                folders_only: true,
                force: true,
            }))
        );
        assert_eq!(
            parse_line(&["hints", "d"]),
            Ok(Command::Hints {
                path: PathBuf::from("d"),
            })
        );
        let bad: [&[&str]; 7] = [
            &["export", "d"],
            &["export", "--csv", "o"],
            &["export", "d", "--csv"],
            &["export", "d", "--csv", "o", "--json", "p"],
            &["export", "d", "--csv", "o", "--force", "--force"],
            &["hints"],
            &["hints", "a", "b"],
        ];
        for line in bad {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn parses_info() {
        assert_eq!(
            parse_line(&["info", "c:"]),
            Ok(Command::Info {
                path: PathBuf::from(r"C:\"),
            })
        );
        let bad: [&[&str]; 3] = [&["info"], &["info", "a", "b"], &["info", "a", "--top"]];
        for line in bad {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn parses_bench_treemap() {
        let expected = |files, seed, width, height| {
            Ok(Command::BenchTreemap(TreemapArgs {
                files,
                seed,
                width,
                height,
            }))
        };
        assert_eq!(
            parse_line(&["bench", "treemap"]),
            expected(DEFAULT_TREEMAP_FILES, DEFAULT_SEED, 3840, 2160)
        );
        assert_eq!(
            parse_line(&[
                "bench", "treemap", "--height", "20", "--files", "7", "--width", "10", "--seed",
                "3"
            ]),
            expected(7, 3, 10, 20)
        );
        for line in [
            ["bench", "treemap", "--width", "0"],
            ["bench", "treemap", "--height", "16385"],
            ["bench", "treemap", "--files", "0"],
            ["bench", "treemap", "--depth", "1"],
        ] {
            assert!(parse_line(&line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn rejects_bad_scan_check_sizes_and_bench_input() {
        let lines: [&[&str]; 19] = [
            &["scan", "a", "--mft", "--walk"],
            &["compare"],
            &["compare", r"C:\Windows"],
            &["compare", "C:", "D:"],
            &["compare", "C:", "--files"],
            &["scan"],
            &["scan", ""],
            &["scan", "a", "b"],
            &["scan", "--unknown"],
            &["scan", "a", "--top"],
            &["scan", "a", "--top", "-1"],
            &["scan", "a", "--threads", "0"],
            &["scan", "a", "--files", "--files"],
            &["check-sizes"],
            &["check-sizes", "a", "--sample", "0"],
            &["bench"],
            &["bench", "other"],
            &["bench", "synthetic", "--files", "4000000000"],
            &["bench", "synthetic", "extra"],
        ];
        for line in lines {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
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
