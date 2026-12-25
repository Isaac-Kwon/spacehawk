#![forbid(unsafe_code)]

//! `hawk`: the spacehawk command line.

mod args;
mod bench;
mod bench_treemap;
mod builds_cmd;
mod check_sizes;
mod compare;
mod completions;
mod diff_cmd;
mod drives_cmd;
mod empty_cmd;
mod export_cmd;
mod feasibility;
mod find_cmd;
mod help;
mod hints_cmd;
mod info_cmd;
mod json_out;
mod mcp_cmd;
mod old_cmd;
mod reconcile_cmd;
mod report;
mod scan_cmd;
mod snapshot_cmd;
mod tree_cmd;
mod types_cmd;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use args::Command;
use report::{Report, Verdict};

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (json, arguments) = args::take_json(arguments);
    match args::parse(&arguments) {
        Ok(Command::Help(topic)) => print(&help::text(topic)),
        Ok(Command::Version) => print(&help::version()),
        Ok(Command::Completions) => print(&completions::powershell()),
        Ok(Command::Feasibility { check, report }) => feasibility::run(&check, report.as_deref()),
        Ok(Command::Scan(arguments)) => scan_cmd::run(&arguments, json),
        Ok(Command::Compare { drive, top, report }) => compare::run(drive, top, report.as_deref()),
        Ok(Command::CheckSizes {
            path,
            sample,
            report,
        }) => check_sizes::run(&path, sample, report.as_deref()),
        Ok(Command::Reconcile { drive, report }) => reconcile_cmd::run(drive, report.as_deref()),
        Ok(Command::Export(arguments)) => export_cmd::run(&arguments),
        Ok(Command::Hints { path }) => hints_cmd::run(&path, json),
        Ok(Command::Info { path }) => info_cmd::run(&path, json),
        Ok(Command::Old(arguments)) => old_cmd::run(&arguments, json),
        Ok(Command::Find(arguments)) => find_cmd::run(&arguments, json),
        Ok(Command::Builds(arguments)) => builds_cmd::run(&arguments, json),
        Ok(Command::Empty(arguments)) => empty_cmd::run(&arguments, json),
        Ok(Command::Drives) => drives_cmd::run(json),
        Ok(Command::Mcp { allowed }) => mcp_cmd::run(&allowed),
        Ok(Command::Tree(arguments)) => tree_cmd::run(&arguments, json),
        Ok(Command::Types(arguments)) => types_cmd::run(&arguments, json),
        Ok(Command::Snapshot(arguments)) => snapshot_cmd::run(&arguments),
        Ok(Command::Diff(arguments)) => diff_cmd::run(&arguments, json),
        Ok(Command::BenchSynthetic { files, seed }) => bench::run(files, seed),
        Ok(Command::BenchTreemap(arguments)) => bench_treemap::run(&arguments),
        Err(message) => {
            let more = help::pointer(&arguments);
            let _ = writeln!(io::stderr(), "hawk: {message}\n{more}");
            ExitCode::from(2)
        }
    }
}

/// Prints a text that is ready. A closed output pipe is not worth reporting.
fn print(text: &str) -> ExitCode {
    match io::stdout().write_all(text.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => ExitCode::FAILURE,
        _ => ExitCode::SUCCESS,
    }
}

/// Prints and saves a report and turns its verdict into the exit code. A closed output
/// pipe is not an error.
fn finish(report: &Report, verdict: &Verdict, path: Option<&Path>) -> ExitCode {
    match report.emit(verdict, path) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
            let _ = writeln!(io::stderr(), "hawk: cannot write the report: {error}");
            ExitCode::FAILURE
        }
        _ => ExitCode::from(verdict.exit_code()),
    }
}
