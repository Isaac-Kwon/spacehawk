//! `hawk find`: scan a folder and list the files and folders that match a query.

use std::ffi::OsString;
use std::path::{MAIN_SEPARATOR, PathBuf};
use std::process::ExitCode;

use hawk_model::format::filetime_utc;
use hawk_model::search::{Found, Kinds, Query, search};
use hawk_model::{NodeKind, Tree};

use crate::args::{self, DEFAULT_TOP, Method};
use crate::json_out::{self, Fields};
use crate::old_cmd::describe_scan;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// The arguments of `hawk find`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub path: PathBuf,
    /// As typed; it has at least one word.
    pub query: String,
    pub kinds: Kinds,
    pub top: usize,
    pub method: Method,
}

/// Parses what follows `find`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut path = None;
    let mut query = None;
    let mut kinds = Kinds::All;
    let mut top = None;
    let mut method = Method::Best;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--files" && kinds == Kinds::All {
            kinds = Kinds::Files;
        } else if argument == "--folders" && kinds == Kinds::All {
            kinds = Kinds::Folders;
        } else if argument == "--mft" && method == Method::Best {
            method = Method::Mft;
        } else if argument == "--walk" && method == Method::Best {
            method = Method::Walk;
        } else if argument == "--top" && top.is_none() {
            top = Some(args::number(&mut rest, "--top", 0, usize::MAX)?);
        } else if path.is_none() {
            args::positional(&mut path, argument)?;
        } else if query.is_none() && !argument.as_encoded_bytes().starts_with(b"--") {
            let text = argument
                .to_str()
                .ok_or_else(|| format!("not valid Unicode: {}", argument.display()))?;
            if Query::parse(text).is_empty() {
                return Err("<QUERY> has no words".to_string());
            }
            query = Some(text.to_string());
        } else {
            return Err(format!("unexpected argument: {}", argument.display()));
        }
    }
    Ok(Args {
        path: path.ok_or("missing <PATH>")?,
        query: query.ok_or("missing <QUERY>")?,
        kinds,
        top: top.unwrap_or(DEFAULT_TOP),
        method,
    })
}

/// Runs `hawk find` and returns the exit code. Finding nothing is no failure.
pub fn run(arguments: &Args, json: bool) -> ExitCode {
    let look = |tree: &Tree| {
        let query = Query::parse(&arguments.query);
        search(tree, &query, arguments.kinds, arguments.top, &|| false).unwrap_or_default()
    };
    if json {
        let Args { path, method, .. } = arguments;
        return json_out::run_scan("find", path, *method, None, |result| {
            Ok(json_fields(
                &result.tree,
                &arguments.query,
                &look(&result.tree),
            ))
        });
    }
    let mut report = Report::new("find");
    let verdict = match scan_cmd::scan(&arguments.path, arguments.method, None) {
        Ok(result) => {
            describe_scan(&result, &mut report);
            report.add("query", printable(&arguments.query));
            describe(&result.tree, &look(&result.tree), &mut report);
            Verdict::Pass
        }
        Err(reason) => {
            report.add("target", arguments.path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, None)
}

fn json_fields(tree: &Tree, query: &str, found: &Found) -> Fields {
    let listed = found.entries.len() as u64;
    json_out::fields([
        ("query", query.into()),
        ("found_files", found.files.into()),
        ("found_folders", found.folders.into()),
        ("found_allocated", found.allocated.into()),
        ("omitted", found.count().saturating_sub(listed).into()),
        ("entries", json_out::entries(tree, &found.entries)),
    ])
}

fn describe(tree: &Tree, found: &Found, report: &mut Report) {
    report.add("found_files", found.files);
    report.add("found_folders", found.folders);
    report.add_bytes("found_allocated", found.allocated);
    let listed = found.entries.len();
    report.add("listed", listed);
    report.add("omitted", found.count().saturating_sub(listed as u64));
    if found.entries.is_empty() {
        return;
    }
    report.raw(&format!(
        "{:>12}  {:<20}  {}",
        "allocated", "modified", "path"
    ));
    for &id in &found.entries {
        // A separator at the end tells folders from files.
        let mut path = printable(&tree.path_lossy(id, MAIN_SEPARATOR));
        if tree.kind(id) == NodeKind::Dir {
            path.push(MAIN_SEPARATOR);
        }
        report.raw(&format!(
            "{:>12}  {:<20}  {path}",
            human_bytes(tree.total_allocated(id)),
            filetime_utc(tree.modified(id)),
        ));
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::{NewNode, NodeFlags, NodeId, names};

    use hawk_model::json::Json;

    use super::*;

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn parses_the_path_the_query_and_options_in_any_order() {
        assert_eq!(
            parse_line(&["d", "*.log"]),
            Ok(Args {
                path: PathBuf::from("d"),
                query: "*.log".to_string(),
                kinds: Kinds::All,
                top: DEFAULT_TOP,
                method: Method::Best,
            })
        );
        assert_eq!(
            parse_line(&["--files", "c:", "--top", "5", "a \"b c\"", "--mft"]),
            Ok(Args {
                path: PathBuf::from(r"C:\"),
                query: "a \"b c\"".to_string(),
                kinds: Kinds::Files,
                top: 5,
                method: Method::Mft,
            })
        );
        let folders = parse_line(&["d", "x", "--folders", "--walk"]).expect("valid");
        assert_eq!(
            (folders.kinds, folders.method),
            (Kinds::Folders, Method::Walk)
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        let lines: [&[&str]; 11] = [
            &[],
            &["d"],
            &["d", ""],
            &["d", " \"\" "],
            &["d", "x", "y"],
            &["d", "x", "--files", "--folders"],
            &["d", "x", "--files", "--files"],
            &["d", "x", "--mft", "--walk"],
            &["d", "x", "--top"],
            &["d", "x", "--top", "-1"],
            &["d", "--force", "x"],
        ];
        for line in lines {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    fn add(tree: &mut Tree, parent: NodeId, name: &str, kind: NodeKind, size: u64) -> NodeId {
        let node = NewNode {
            name: &names::wide(name),
            kind,
            flags: NodeFlags::default(),
            logical: size,
            allocated: size,
            // 2026-12-25 10:04 UTC.
            modified: 13_442_666_640 * 10_000_000,
            created: 0,
            attributes: 0,
        };
        tree.add_child(parent, &node).expect("add")
    }

    #[test]
    fn lists_matches_and_marks_folders() {
        let mut tree = Tree::new(&names::wide("root"));
        let top = tree.root();
        let logs = add(&mut tree, top, "logs", NodeKind::Dir, 0);
        add(&mut tree, logs, "log\u{1B}.txt", NodeKind::File, 2048);
        let found = search(&tree, &Query::parse("log"), Kinds::All, 20, &|| false).expect("found");
        let mut report = Report::new("find");
        describe(&tree, &found, &mut report);
        let text = report.render(&Verdict::Pass);
        let s = MAIN_SEPARATOR;
        assert!(
            text.contains(&format!(
                "found_files: 1\nfound_folders: 1\nfound_allocated_bytes: 2048\n\
                 found_allocated_human: 2.0 KiB\nlisted: 2\nomitted: 0\n   allocated  \
                 modified              path\n     2.0 KiB  2026-12-25 10:04 UTC  root{s}logs{s}\n     \
                 2.0 KiB  2026-12-25 10:04 UTC  root{s}logs{s}log?.txt\n"
            )),
            "{text}"
        );
    }

    #[test]
    fn json_has_the_totals_and_the_entries() {
        let mut tree = Tree::new(&names::wide("root"));
        let top = tree.root();
        add(&mut tree, top, "a.log", NodeKind::File, 2048);
        add(&mut tree, top, "b.log", NodeKind::File, 1024);
        let found = search(&tree, &Query::parse("log"), Kinds::All, 1, &|| false).expect("found");
        let json = Json::Object(json_fields(&tree, "log", &found));
        assert_eq!(json.get("found_files"), Some(&2_u32.into()));
        assert_eq!(json.get("found_allocated"), Some(&3072_u32.into()));
        assert_eq!(json.get("omitted"), Some(&1_u32.into()));
        assert_eq!(
            json.get("entries"),
            Some(&json_out::entries(&tree, &found.entries))
        );
    }

    #[test]
    fn prints_no_table_without_matches() {
        let tree = Tree::new(&names::wide("root"));
        let mut report = Report::new("find");
        describe(&tree, &Found::default(), &mut report);
        let text = report.render(&Verdict::Pass);
        assert!(
            text.ends_with("listed: 0\nomitted: 0\nRESULT: PASS\n"),
            "{text}"
        );
    }
}
