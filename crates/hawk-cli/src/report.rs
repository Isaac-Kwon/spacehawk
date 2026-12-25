//! The `key: value` report shared by all feasibility programs.

use std::fmt::Display;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// The outcome of a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail(String),
    Skip(String),
}

impl Verdict {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::Fail(_) => 1,
            Self::Skip(_) => 3,
        }
    }

    fn line(&self) -> String {
        match self {
            Self::Pass => "RESULT: PASS".to_string(),
            Self::Fail(reason) => format!("RESULT: FAIL {}", one_line(reason)),
            Self::Skip(reason) => format!("RESULT: SKIP {}", one_line(reason)),
        }
    }
}

/// The lines collected while a check runs, in the order they were added.
#[derive(Debug)]
pub struct Report {
    lines: Vec<String>,
}

impl Report {
    pub fn new(check: &str) -> Self {
        Self {
            lines: vec![format!("check: {check}")],
        }
    }

    /// Adds `key: value`. Line breaks in the value are replaced so it stays one line.
    pub fn add(&mut self, key: &str, value: impl Display) {
        self.lines
            .push(format!("{key}: {}", one_line(&value.to_string())));
    }

    /// Adds a raw byte count and, under `<key>_human`, its binary-unit form.
    pub fn add_bytes(&mut self, key: &str, bytes: u64) {
        self.add(&format!("{key}_bytes"), bytes);
        self.add(&format!("{key}_human"), human_bytes(bytes));
    }

    pub fn render(&self, verdict: &Verdict) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text.push_str(&verdict.line());
        text.push('\n');
        text
    }

    /// Prints the report and, if a path is given, also writes it there.
    pub fn emit(&self, verdict: &Verdict, path: Option<&Path>) -> io::Result<()> {
        let text = self.render(verdict);
        io::stdout().write_all(text.as_bytes())?;
        if let Some(path) = path {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, text)?;
        }
        Ok(())
    }
}

fn one_line(text: &str) -> String {
    text.trim().replace("\r\n", " ").replace(['\r', '\n'], " ")
}

/// Formats a size with multiples of 1024 (KICKOFF section 6), one decimal place.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    for (unit, label) in UNITS {
        if bytes >= unit {
            // Integer arithmetic (rounded down) stays exact for any u64.
            let tenths = u128::from(bytes) * 10 / u128::from(unit);
            return format!("{}.{} {label}", tenths / 10, tenths % 10);
        }
    }
    format!("{bytes} B")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_lines_in_order_with_the_result_last() {
        let mut report = Report::new("demo");
        report.add("note", "first\r\nsecond\nthird");
        report.add_bytes("size", 1536);
        let text = report.render(&Verdict::Fail("broke\nbadly".to_string()));
        assert_eq!(
            text,
            "check: demo\nnote: first second third\nsize_bytes: 1536\n\
             size_human: 1.5 KiB\nRESULT: FAIL broke badly\n"
        );
    }

    #[test]
    fn maps_verdicts_to_lines_and_exit_codes() {
        let skip = Verdict::Skip("why".to_string());
        assert_eq!((Verdict::Pass.exit_code(), skip.exit_code()), (0, 3));
        assert_eq!(Verdict::Fail(String::new()).exit_code(), 1);
        assert_eq!(skip.line(), "RESULT: SKIP why");
        assert_eq!(Verdict::Pass.line(), "RESULT: PASS");
    }

    #[test]
    fn formats_binary_units() {
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(5 << 20), "5.0 MiB");
        assert_eq!(human_bytes(3 << 29), "1.5 GiB");
        assert_eq!(human_bytes(u64::MAX), "17179869183.9 GiB");
    }
}
