#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

//! The spacehawk application. [`app`] holds what it knows and does, [`ui`] what it shows.

mod app;
mod ui;

use std::io::Write as _;

use ui::root::{Root, Start};
use ui::smoke;
use windows_reactor::App;

/// Exit code for a wrong command line.
const USAGE: i32 = 2;

fn main() {
    let options = match smoke::Options::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            // Seen only when the output is redirected; the program has no console.
            _ = writeln!(std::io::stderr(), "{message}");
            std::process::exit(USAGE);
        }
    };
    let start = match &options {
        Some(options) => {
            smoke::begin(options);
            Start::Smoke(options.folder.clone())
        }
        None => Start::Normal,
    };
    let result = App::run_component::<Root>(start);
    if options.is_some() {
        let problem = result
            .err()
            .map(|error| format!("windows-reactor: {error}"));
        std::process::exit(smoke::finish(problem));
    }
    if result.is_err() {
        std::process::exit(1);
    }
}
