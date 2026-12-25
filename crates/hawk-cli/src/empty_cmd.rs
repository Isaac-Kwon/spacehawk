//! `hawk empty`: scan a folder and list folders without any files. Deletes nothing.

use std::ffi::OsString;
use std::path::{MAIN_SEPARATOR, PathBuf};
use std::process::ExitCode;

use hawk_model::empty::{EmptyFolders, empty_folders};
use hawk_model::format::filetime_utc;
use hawk_model::{NodeId, Tree};

use crate::args::{self, DEFAULT_TOP, Method};
use crate::json_out::{self, Fields};
use crate::old_cmd::describe_scan;
use crate::report::{Report, Verdict};
use crate::scan_cmd::{self, printable};

/// Why nothing can be said about a scan that lost entries.
const LOST: &str = "the MFT has damaged records or entries without a folder, so no folder is \
                    known to be empty; try --walk";

/// The arguments of `hawk empty`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub path: PathBuf,
    pub method: Method,
    pub top: usize,
}

/// Parses what follows `empty`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut path = None;
    let mut method = Method::Best;
    let mut top = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--mft" && method == Method::Best {
            method = Method::Mft;
        } else if argument == "--walk" && method == Method::Best {
            method = Method::Walk;
        } else if argument == "--top" && top.is_none() {
            top = Some(args::number(&mut rest, "--top", 0, usize::MAX)?);
        } else {
            args::positional(&mut path, argument)?;
        }
    }
    Ok(Args {
        path: path.ok_or("missing <PATH>")?,
        method,
        top: top.unwrap_or(DEFAULT_TOP),
    })
}

/// Runs `hawk empty` and returns the exit code.
pub fn run(arguments: &Args, json: bool) -> ExitCode {
    if json {
        let Args { path, method, top } = arguments;
        return json_out::run_scan("empty", path, *method, None, |result| {
            let found = empty_folders(&result.tree, *top);
            json_fields(&result.tree, result.stats.entry_errors, &found)
        });
    }
    let mut report = Report::new("empty");
    let verdict = match scan_cmd::scan(&arguments.path, arguments.method, None) {
        Ok(result) => {
            describe_scan(&result, &mut report);
            report.add("unreadable_entries", result.stats.entry_errors);
            let found = empty_folders(&result.tree, arguments.top);
            describe(&result.tree, &found, &mut report)
        }
        Err(reason) => {
            report.add("target", arguments.path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, None)
}

/// The `folders` of an entry are the empty folders inside, at all levels.
fn json_fields(tree: &Tree, unreadable: u64, found: &EmptyFolders) -> Result<Fields, String> {
    if found.lost {
        return Err(LOST.to_string());
    }
    let ids: Vec<NodeId> = found.entries.iter().map(|entry| entry.id).collect();
    Ok(json_out::fields([
        ("unreadable_entries", unreadable.into()),
        ("in_program_place", found.in_program_place.into()),
        ("empty_folders", found.total.into()),
        ("omitted", omitted(found).into()),
        ("entries", json_out::entries(tree, &ids)),
    ]))
}

fn omitted(found: &EmptyFolders) -> u64 {
    found.total.saturating_sub(found.entries.len() as u64)
}

fn describe(tree: &Tree, found: &EmptyFolders, report: &mut Report) -> Verdict {
    if found.lost {
        return Verdict::Fail(LOST.to_string());
    }
    report.add(
        "notice",
        "some programs expect their empty folders, and deleting one frees almost no space",
    );
    if found.in_program_place {
        report.add(
            "notice",
            "the target belongs to Windows or to programs, so nothing in it is listed",
        );
    }
    report.add("empty_folders", found.total);
    report.add("omitted", omitted(found));
    if !found.entries.is_empty() {
        report.raw(&format!(
            "{:>13}  {:<20}  {}",
            "folders in it", "modified", "path"
        ));
    }
    for entry in &found.entries {
        report.raw(&format!(
            "{:>13}  {:<20}  {}",
            entry.folders,
            filetime_utc(tree.modified(entry.id)),
            printable(&tree.path_lossy(entry.id, MAIN_SEPARATOR))
        ));
    }
    Verdict::Pass
}

#[cfg(test)]
mod tests {
    use hawk_model::json::Json;
    use hawk_model::{NewNode, NodeFlags, NodeKind, names};

    use super::*;

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    fn folder(tree: &mut Tree, parent: NodeId, name: &str) -> NodeId {
        let node = NewNode {
            name: &names::wide(name),
            kind: NodeKind::Dir,
            flags: NodeFlags::default(),
            logical: 0,
            allocated: 0,
            // 2026-12-25 10:04 UTC.
            modified: 13_442_666_640 * 10_000_000,
            created: 1,
            attributes: 0,
        };
        tree.add_child(parent, &node).expect("add")
    }

    fn described(tree: &Tree, top: usize) -> String {
        let mut report = Report::new("empty");
        let verdict = describe(tree, &empty_folders(tree, top), &mut report);
        report.render(&verdict)
    }

    #[test]
    fn parses_the_path_and_options_in_any_order() {
        let expected = |path: &str, method, top| {
            Ok(Args {
                path: PathBuf::from(path),
                method,
                top,
            })
        };
        assert_eq!(parse_line(&["d"]), expected("d", Method::Best, 20));
        assert_eq!(
            parse_line(&["--walk", "--top", "3", "c:"]),
            expected(r"C:\", Method::Walk, 3)
        );
        assert_eq!(
            parse_line(&["c:", "--mft"]),
            expected(r"C:\", Method::Mft, 20)
        );
        let bad: [&[&str]; 7] = [
            &[],
            &["a", "b"],
            &["a", "--top"],
            &["a", "--top", "1", "--top", "2"],
            &["a", "--mft", "--walk"],
            &["a", "--walk", "--walk"],
            &["a", "--days", "3"],
        ];
        for line in bad {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn lists_the_folders_and_counts_the_rest() {
        let mut tree = Tree::new(&names::wide("/data"));
        let root = tree.root();
        let outer = folder(&mut tree, root, "outer\u{1B}");
        folder(&mut tree, outer, "inner");
        folder(&mut tree, root, "other");
        let text = described(&tree, 1);
        assert!(text.contains("empty_folders: 2\nomitted: 1\n"), "{text}");
        let row = format!("            1  2026-12-25 10:04 UTC  /data{MAIN_SEPARATOR}outer?\n");
        assert!(text.contains(&row), "{text}");
        assert!(!text.contains("other") && !text.contains("inner"), "{text}");
        assert!(text.ends_with("RESULT: PASS\n"), "{text}");
    }

    #[test]
    fn json_has_the_totals_and_the_folders() {
        let mut tree = Tree::new(&names::wide("/data"));
        let root = tree.root();
        let outer = folder(&mut tree, root, "outer");
        folder(&mut tree, outer, "inner");
        folder(&mut tree, root, "other");
        let fields = json_fields(&tree, 4, &empty_folders(&tree, 1));
        let expected = json_out::fields([
            ("unreadable_entries", 4_u32.into()),
            ("in_program_place", false.into()),
            ("empty_folders", 2_u32.into()),
            ("omitted", 1_u32.into()),
            ("entries", json_out::entries(&tree, &[outer])),
        ]);
        assert_eq!(fields, Ok(expected));
        let entry = Json::Object(json_out::entry(&tree, outer));
        assert_eq!(entry.get("folders"), Some(&1_u32.into()));

        tree.set_flags(root, NodeFlags::ENTRIES_LOST);
        let fields = json_fields(&tree, 0, &empty_folders(&tree, 1));
        assert_eq!(fields, Err(LOST.to_string()));
    }

    #[test]
    fn says_why_nothing_is_listed() {
        let mut tree = Tree::new(&names::wide(r"C:\Windows"));
        let root = tree.root();
        folder(&mut tree, root, "a");
        let text = described(&tree, 20);
        assert!(text.contains("belongs to Windows"), "{text}");
        assert!(text.contains("empty_folders: 0\n"), "{text}");

        tree.set_flags(root, NodeFlags::ENTRIES_LOST);
        let text = described(&tree, 20);
        assert!(text.contains("RESULT: FAIL the MFT has damaged"), "{text}");
    }
}
