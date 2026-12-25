//! `hawk types`: scan a folder and print its totals by kind of file.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use hawk_model::category::category_stats;
use hawk_model::{ExtensionStat, Tree};

use crate::args::{self, Method};
use crate::json_out;
use crate::old_cmd::describe_scan;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// Extensions listed for each kind.
const LISTED: usize = 5;

/// The arguments of `hawk types`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub path: PathBuf,
    pub method: Method,
}

/// Parses what follows `types`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut path = None;
    let mut method = Method::Best;
    for argument in arguments {
        if argument == "--mft" && method == Method::Best {
            method = Method::Mft;
        } else if argument == "--walk" && method == Method::Best {
            method = Method::Walk;
        } else {
            args::positional(&mut path, argument)?;
        }
    }
    Ok(Args {
        path: path.ok_or("missing <PATH>")?,
        method,
    })
}

/// Runs `hawk types` and returns the exit code.
pub fn run(arguments: &Args, json: bool) -> ExitCode {
    if json {
        return json_out::finish("types", Err("--json is not written yet".to_string()));
    }
    let mut report = Report::new("types");
    let verdict = match scan_cmd::scan(&arguments.path, arguments.method, None) {
        Ok(result) => {
            describe_scan(&result, &mut report);
            describe(&result.tree, &mut report);
            Verdict::Pass
        }
        Err(reason) => {
            report.add("target", arguments.path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, None)
}

fn describe(tree: &Tree, report: &mut Report) {
    let extensions = tree.extension_stats();
    let kinds = category_stats(&extensions);
    let sum = |of: fn(&ExtensionStat) -> u64| {
        let values = extensions.iter().map(of);
        values.fold(0, u64::saturating_add)
    };
    let whole = sum(|stat| stat.allocated);
    report.add("files", sum(|stat| stat.files));
    report.add_bytes("files_allocated", whole);
    report.add("kinds", kinds.len());
    if kinds.is_empty() {
        return;
    }
    report.raw(&row("allocated", "share", "files", "kind"));
    for kind in &kinds {
        // Precision loss does not matter for one decimal place.
        let share = 100.0 * kind.allocated as f64 / whole.max(1) as f64;
        report.raw(&row(
            &human_bytes(kind.allocated),
            &format!("{share:.1}%"),
            &kind.files.to_string(),
            &kind.category.to_string(),
        ));
        for &position in kind.extensions.iter().take(LISTED) {
            // Files without an extension are a kind of their own, so its row says it all.
            if let Some(stat) = extensions.get(position)
                && !stat.extension.is_empty()
            {
                report.raw(&row(
                    &human_bytes(stat.allocated),
                    "",
                    &stat.files.to_string(),
                    &format!("  .{}", printable(&stat.extension)),
                ));
            }
        }
        let more = kind.extensions.len().saturating_sub(LISTED);
        if more > 0 {
            report.raw(&row("", "", "", &format!("  {more} more")));
        }
    }
}

fn row(allocated: &str, share: &str, files: &str, name: &str) -> String {
    format!("{allocated:>12}  {share:>6}  {files:>9}  {name}")
}

#[cfg(test)]
mod tests {
    use hawk_model::{NewNode, NodeFlags, NodeKind, names};

    use super::*;

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn parses_the_path_and_the_scanner() {
        for (line, path, method) in [
            (&["d"][..], "d", Method::Best),
            (&["--mft", "c:"], r"C:\", Method::Mft),
            (&["d", "--walk"], "d", Method::Walk),
        ] {
            let path = PathBuf::from(path);
            assert_eq!(parse_line(line), Ok(Args { path, method }));
        }
        let bad: [&[&str]; 5] = [
            &[],
            &["--walk"],
            &["a", "b"],
            &["a", "--mft", "--walk"],
            &["a", "--top", "3"],
        ];
        for line in bad {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    fn describe_files(files: &[(&str, u64)]) -> String {
        let mut tree = Tree::new(&names::wide("root"));
        for &(name, size) in files {
            let node = NewNode {
                name: &names::wide(name),
                kind: NodeKind::File,
                flags: NodeFlags::default(),
                logical: size,
                allocated: size,
                modified: 0,
                created: 0,
                attributes: 0,
            };
            tree.add_child(tree.root(), &node).expect("add");
        }
        let mut report = Report::new("types");
        describe(&tree, &mut report);
        report.render(&Verdict::Pass)
    }

    #[test]
    fn prints_kinds_with_their_largest_extensions() {
        let text = describe_files(&[
            ("a.mp4", 6144),
            ("b.png", 1024),
            ("c.JPG", 512),
            ("d.jpg", 256),
            ("e", 256),
            ("f.x\u{1B}y", 0),
        ]);
        assert_eq!(
            text,
            "check: types\nfiles: 6\nfiles_allocated_bytes: 8192\n\
             files_allocated_human: 8.0 KiB\nkinds: 4\n\
             \x20  allocated   share      files  kind\n\
             \x20    6.0 KiB   75.0%          1  videos\n\
             \x20    6.0 KiB                  1    .mp4\n\
             \x20    1.7 KiB   21.9%          3  pictures\n\
             \x20    1.0 KiB                  1    .png\n\
             \x20      768 B                  2    .jpg\n\
             \x20      256 B    3.1%          1  no extension\n\
             \x20        0 B    0.0%          1  other\n\
             \x20        0 B                  1    .x?y\n\
             RESULT: PASS\n"
        );
    }

    #[test]
    fn says_how_many_extensions_are_not_listed() {
        let names = [
            "a.mp4", "a.mkv", "a.avi", "a.mov", "a.wmv", "a.flv", "a.mpg",
        ];
        let text = describe_files(&names.map(|name| (name, 1024)));
        assert!(text.contains("    2 more\nRESULT"), "{text}");
        assert!(describe_files(&[]).ends_with("kinds: 0\nRESULT: PASS\n"));
    }
}
