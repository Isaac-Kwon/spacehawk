//! `hawk diff`

use std::ffi::OsString;
use std::process::ExitCode;

use crate::report::{Report, Verdict};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args;

/// Parses what follows `diff`.
pub fn parse(_arguments: &[OsString]) -> Result<Args, String> {
    Err("not implemented".to_string())
}

pub fn run(_arguments: &Args) -> ExitCode {
    let report = Report::new("diff");
    crate::finish(&report, &Verdict::Fail("not implemented".to_string()), None)
}
