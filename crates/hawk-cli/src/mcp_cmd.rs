//! `hawk mcp`: serves the disk analysis to an AI client over standard input and output.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use crate::args;

/// Reads what follows `mcp`: the folders to which scans are limited, all if there are none.
pub fn parse(arguments: &[OsString]) -> Result<Vec<PathBuf>, String> {
    let mut allowed = Vec::new();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument != "--allow" {
            return Err(format!("unexpected argument: {}", argument.display()));
        }
        allowed.push(args::value(&mut rest, "--allow")?);
    }
    Ok(allowed)
}

/// Runs until the client closes the input. Standard output belongs to the protocol, so
/// errors go to standard error, which clients keep in their logs.
pub fn run(allowed: &[PathBuf]) -> ExitCode {
    match hawk_mcp::run(allowed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(io::stderr(), "hawk mcp: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &[&str]) -> Result<Vec<PathBuf>, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn reads_any_number_of_allowed_folders() {
        assert_eq!(parse_line(&[]), Ok(Vec::new()));
        assert_eq!(
            parse_line(&["--allow", "a", "--allow", "b c"]),
            Ok(vec![PathBuf::from("a"), PathBuf::from("b c")])
        );
    }

    /// A folder without `--allow` must not be taken for no limit at all.
    #[test]
    fn refuses_everything_else() {
        for line in [&["a"][..], &["--allow"], &["--allow", "a", "b"], &["--top"]] {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }
}
