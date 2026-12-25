#![forbid(unsafe_code)]

//! `hawk`: the spacehawk command line.

mod args;
mod feasibility;
mod report;

use std::ffi::OsString;
use std::process::ExitCode;

use args::Command;

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args::parse(&arguments) {
        Ok(Command::Help) => {
            print!("{}", args::USAGE);
            ExitCode::SUCCESS
        }
        Ok(Command::Feasibility { check, report }) => feasibility::run(&check, report.as_deref()),
        Err(message) => {
            eprint!("hawk: {message}\n\n{}", args::USAGE);
            ExitCode::from(2)
        }
    }
}
