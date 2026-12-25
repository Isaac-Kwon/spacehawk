//! Repository checks that CI runs with `cargo run --locked -p xtask -- <command>`.

#![forbid(unsafe_code)]

mod enforce;
mod lexer;
mod pe;
mod toml;

use std::env;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Largest file that `pe-info` reads into memory.
const MAX_IMAGE: u64 = 512 * 1024 * 1024;

const HELP: &str = "usage:
  xtask enforce [--root DIR]
  xtask pe-info [--expect-load-flags 0x800] [--system-imports-only] <file>...
exit codes: 0 = ok, 1 = a check failed, 2 = usage error";

fn usage(message: &str) -> ExitCode {
    eprintln!("error: {message}\n{HELP}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let Some(command) = args.next() else {
        return usage("missing command");
    };
    let rest: Vec<OsString> = args.collect();
    match command.to_str() {
        Some("enforce") => run_enforce(&rest),
        Some("pe-info") => run_pe_info(&rest),
        Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        _ => usage("unknown command"),
    }
}

fn run_enforce(args: &[OsString]) -> ExitCode {
    let root = match args {
        [] => match Path::new(env!("CARGO_MANIFEST_DIR")).parent() {
            Some(parent) => parent.to_path_buf(),
            None => return usage("cannot determine the repository root; pass --root"),
        },
        [flag, directory] if flag == "--root" => PathBuf::from(directory),
        _ => return usage("enforce takes only --root DIR"),
    };
    if !root.is_dir() {
        return usage("the root is not a directory");
    }
    let report = enforce::run(&root);
    for violation in &report.violations {
        println!("{violation}");
    }
    if report.violations.is_empty() {
        println!(
            "enforce: OK ({} Rust files, {} manifests checked)",
            report.rust_files, report.manifests
        );
        ExitCode::SUCCESS
    } else {
        println!("enforce: FAILED ({} violations)", report.violations.len());
        ExitCode::FAILURE
    }
}

/// Parses `0x800` or `2048`.
fn parse_flags(text: &str) -> Option<u16> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u16::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

#[derive(Debug, Default)]
struct PeOptions {
    expected_flags: Option<u16>,
    system_imports_only: bool,
    files: Vec<PathBuf>,
}

fn parse_pe_options(args: &[OsString]) -> Result<PeOptions, &'static str> {
    let mut options = PeOptions::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--expect-load-flags") => {
                let value = args.next().and_then(|v| v.to_str()).and_then(parse_flags);
                options.expected_flags =
                    Some(value.ok_or("--expect-load-flags needs a 16-bit number")?);
            }
            Some("--system-imports-only") => options.system_imports_only = true,
            Some(flag) if flag.starts_with("--") => return Err("unknown pe-info option"),
            _ => options.files.push(PathBuf::from(arg)),
        }
    }
    if options.files.is_empty() {
        return Err("pe-info needs at least one file");
    }
    Ok(options)
}

fn read_image(path: &Path) -> Result<pe::PeInfo, String> {
    let mut data = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_IMAGE + 1).read_to_end(&mut data))
        .map_err(|error| error.to_string())?;
    if data.len() as u64 > MAX_IMAGE {
        return Err("file is too large".to_string());
    }
    pe::parse(&data)
}

fn flags_text(flags: Option<u16>) -> String {
    match flags {
        Some(flags) => format!("DependentLoadFlags=0x{flags:04X}"),
        None => "DependentLoadFlags=absent".to_string(),
    }
}

fn print_image(info: &pe::PeInfo) {
    let machine = match info.machine {
        0x014C => "x86",
        0x8664 => "x64",
        0xAA64 => "arm64",
        _ => "other",
    };
    let subsystem = match info.subsystem {
        2 => "windows-gui",
        3 => "windows-console",
        _ => "other",
    };
    println!("machine: {machine} (0x{:04X})", info.machine);
    println!("format: {}", if info.plus { "PE32+" } else { "PE32" });
    println!("subsystem: {subsystem} ({})", info.subsystem);
    println!("{}", flags_text(info.load_flags));
    for name in &info.imports {
        println!("import: {name}");
    }
    for name in &info.delay_imports {
        println!("delay-import: {name}");
    }
}

/// The reasons why one image fails the requested checks.
fn problems(info: &pe::PeInfo, options: &PeOptions) -> Vec<String> {
    let mut problems = Vec::new();
    if let Some(expected) = options.expected_flags
        && info.load_flags != Some(expected)
    {
        problems.push(format!(
            "expected {}, found {}",
            flags_text(Some(expected)),
            flags_text(info.load_flags)
        ));
    }
    if options.system_imports_only {
        for name in info.imports.iter().chain(&info.delay_imports) {
            if !pe::is_system_dll(name) {
                problems.push(format!("'{name}' is not an allowed system DLL"));
            }
        }
    }
    problems
}

fn run_pe_info(args: &[OsString]) -> ExitCode {
    let options = match parse_pe_options(args) {
        Ok(options) => options,
        Err(message) => return usage(message),
    };
    // All listings come first, so that the log shows every import before any verdict.
    let mut failures = Vec::new();
    for path in &options.files {
        let shown = path.display();
        println!("file: {shown}");
        match read_image(path) {
            Ok(info) => {
                print_image(&info);
                let found = problems(&info, &options);
                failures.extend(found.into_iter().map(|p| format!("{shown}: {p}")));
            }
            Err(error) => failures.push(format!("{shown}: {error}")),
        }
    }
    for failure in &failures {
        println!("{failure}");
    }
    if failures.is_empty() {
        println!("pe-info: OK ({} files)", options.files.len());
        ExitCode::SUCCESS
    } else {
        println!("pe-info: FAILED ({} problems)", failures.len());
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str]) -> Result<PeOptions, &'static str> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        parse_pe_options(&args)
    }

    #[test]
    fn pe_arguments() {
        let parsed = options(&[
            "--expect-load-flags",
            "0x800",
            "--system-imports-only",
            "a.exe",
            "b.exe",
        ])
        .expect("valid");
        assert_eq!(parsed.expected_flags, Some(0x800));
        assert!(parsed.system_imports_only);
        assert_eq!(parsed.files.len(), 2);
        assert!(options(&[]).is_err());
        assert!(options(&["--expect-load-flags", "x", "a"]).is_err());
        assert!(options(&["--nope", "a"]).is_err());
    }

    #[test]
    fn verdicts() {
        let info = pe::PeInfo {
            machine: 0x8664,
            plus: true,
            subsystem: 3,
            load_flags: None,
            imports: vec!["kernel32.dll".to_string()],
            delay_imports: vec!["vcruntime140.dll".to_string()],
        };
        let strict = PeOptions {
            expected_flags: Some(0x800),
            system_imports_only: true,
            files: Vec::new(),
        };
        assert_eq!(problems(&info, &strict).len(), 2);
        assert!(problems(&info, &PeOptions::default()).is_empty());
        assert_eq!(flags_text(Some(0x800)), "DependentLoadFlags=0x0800");
    }
}
