//! `hawk tree`: scan a folder and show what is in it as an indented tree, largest first.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use hawk_model::json::Json;
use hawk_model::{NodeId, NodeKind, Tree};

use crate::args::{self, Method};
use crate::json_out;
use crate::old_cmd::describe_scan;
use crate::report::{Report, Verdict, human_bytes, percent};
use crate::scan_cmd::{self, label};

/// Levels shown below the root when `--depth` is not given.
const DEFAULT_DEPTH: usize = 3;
const MAX_DEPTH: usize = 64;
/// Entries shown for each folder when `--top` is not given.
const DEFAULT_TOP: usize = 10;

/// The arguments of `hawk tree`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub path: PathBuf,
    pub limits: Limits,
    pub method: Method,
}

/// What to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Levels below the root, at most [`MAX_DEPTH`].
    pub depth: usize,
    /// Entries of each folder.
    pub top: usize,
    /// Smallest allocated size of an entry.
    pub min: u64,
    /// Show files too.
    pub files: bool,
}

/// Parses what follows `tree`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut path = None;
    let mut depth = None;
    let mut top = None;
    let mut min = None;
    let mut files = false;
    let mut method = Method::Best;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--depth" && depth.is_none() {
            depth = Some(args::number(&mut rest, "--depth", 1, MAX_DEPTH)?);
        } else if argument == "--top" && top.is_none() {
            top = Some(args::number(&mut rest, "--top", 1, usize::MAX)?);
        } else if argument == "--min" && min.is_none() {
            min = Some(args::size(&mut rest, "--min")?);
        } else if argument == "--files" && !files {
            files = true;
        } else if argument == "--mft" && method == Method::Best {
            method = Method::Mft;
        } else if argument == "--walk" && method == Method::Best {
            method = Method::Walk;
        } else {
            args::positional(&mut path, argument)?;
        }
    }
    Ok(Args {
        path: path.ok_or("missing <PATH>")?,
        limits: Limits {
            depth: depth.unwrap_or(DEFAULT_DEPTH),
            top: top.unwrap_or(DEFAULT_TOP),
            min: min.unwrap_or(0),
            files,
        },
        method,
    })
}

/// Runs `hawk tree` and returns the exit code.
pub fn run(arguments: &Args, json: bool) -> ExitCode {
    let Args {
        path,
        limits,
        method,
    } = arguments;
    if json {
        return json_out::run_scan("tree", path, *method, None, |result| {
            let tree = &result.tree;
            let nested = nested(tree, tree.root(), limits.depth, limits);
            Ok(json_out::fields([("tree", nested)]))
        });
    }
    let mut report = Report::new("tree");
    let verdict = match scan_cmd::scan(path, *method, None) {
        Ok(result) => {
            describe_scan(&result, &mut report);
            describe(&result.tree, limits, &mut report);
            Verdict::Pass
        }
        Err(reason) => {
            report.add("target", path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, None)
}

/// The entries of a folder to show, largest first, and the sum of all others.
struct Parts {
    shown: Vec<NodeId>,
    hidden: Hidden,
}

/// What is in a folder but not shown. With the shown entries it adds up to the folder.
#[derive(Debug, Default, PartialEq, Eq)]
struct Hidden {
    /// Direct entries: files and folders.
    count: usize,
    files: usize,
    /// Their size plus [`Self::own`].
    allocated: u64,
    /// What the folder itself takes up, such as its index.
    own: u64,
}

/// Splits a folder. With `open` false, nothing in it is shown.
fn split(tree: &Tree, folder: NodeId, open: bool, limits: &Limits) -> Parts {
    let is_file = |id: NodeId| tree.kind(id) != NodeKind::Dir;
    let own = tree.own_allocated(folder);
    let mut parts = Parts {
        shown: Vec::new(),
        hidden: Hidden {
            allocated: own,
            own,
            ..Hidden::default()
        },
    };
    for id in tree.children_by_allocated(folder) {
        let allocated = tree.total_allocated(id);
        if open
            && parts.shown.len() < limits.top
            && allocated >= limits.min
            && (limits.files || !is_file(id))
        {
            parts.shown.push(id);
        } else {
            let hidden = &mut parts.hidden;
            hidden.count += 1;
            hidden.files += usize::from(is_file(id));
            hidden.allocated = hidden.allocated.saturating_add(allocated);
        }
    }
    parts
}

fn describe(tree: &Tree, limits: &Limits, report: &mut Report) {
    let root = tree.root();
    report.add_bytes("allocated", tree.total_allocated(root));
    let mut lines = Vec::new();
    add_children(tree, root, 0, limits, &mut lines);
    if lines.is_empty() {
        return;
    }
    report.raw(&row("allocated", "share", "name"));
    for line in &lines {
        report.raw(line);
    }
}

/// Recurses at most `limits.depth` levels. Folders at the last level are shown without
/// their parts.
fn add_children(
    tree: &Tree,
    folder: NodeId,
    level: usize,
    limits: &Limits,
    lines: &mut Vec<String>,
) {
    if level >= limits.depth {
        return;
    }
    let indent = "  ".repeat(level);
    let whole = tree.total_allocated(folder);
    let Parts { shown, hidden } = split(tree, folder, true, limits);
    for id in shown {
        let allocated = tree.total_allocated(id);
        lines.push(row(
            &human_bytes(allocated),
            &percent(allocated, whole),
            &format!("{indent}{}", label(tree, id, false)),
        ));
        if tree.kind(id) == NodeKind::Dir {
            add_children(tree, id, level + 1, limits, lines);
        }
    }
    if let Some(text) = hidden_text(&hidden) {
        lines.push(row("", "", &format!("{indent}{text}")));
    }
}

/// Such as `... 12 more (9 files), 3.4 MiB`; `None` if nothing is hidden.
fn hidden_text(hidden: &Hidden) -> Option<String> {
    let mut text = match (hidden.count, hidden.files) {
        (0, _) => String::new(),
        (count, 0) => format!("{count} more"),
        (count, 1) => format!("{count} more (1 file)"),
        (count, files) => format!("{count} more ({files} files)"),
    };
    if hidden.own > 0 {
        text.push_str(if text.is_empty() {
            "the folder itself"
        } else {
            " and the folder itself"
        });
    }
    (!text.is_empty()).then(|| format!("... {text}, {}", human_bytes(hidden.allocated)))
}

fn row(allocated: &str, share: &str, name: &str) -> String {
    format!("{allocated:>12}  {share:>6}  {name}")
}

/// The entry with its `children` and what is `hidden`, both `null` for a file. `levels` are
/// left below it; at 0 everything in a folder is hidden.
fn nested(tree: &Tree, id: NodeId, levels: usize, limits: &Limits) -> Json {
    let mut fields = json_out::entry(tree, id);
    let (children, hidden) = if tree.kind(id) == NodeKind::Dir {
        let Parts { shown, hidden } = split(tree, id, levels > 0, limits);
        let below = levels.saturating_sub(1);
        let children = shown
            .into_iter()
            .map(|child| nested(tree, child, below, limits));
        let hidden = Json::object([
            ("count", hidden.count.into()),
            ("allocated", hidden.allocated.into()),
        ]);
        (Json::array(children), hidden)
    } else {
        (Json::Null, Json::Null)
    };
    fields.extend(json_out::fields([
        ("children", children),
        ("hidden", hidden),
    ]));
    Json::Object(fields)
}

#[cfg(test)]
mod tests {
    use std::path::MAIN_SEPARATOR;

    use hawk_model::{NewNode, NodeFlags, names};

    use super::*;

    const ALL: Limits = Limits {
        depth: 3,
        top: 10,
        min: 0,
        files: true,
    };

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn parses_the_path_and_the_limits() {
        assert_eq!(
            parse_line(&["d"]),
            Ok(Args {
                path: PathBuf::from("d"),
                limits: Limits {
                    files: false,
                    ..ALL
                },
                method: Method::Best,
            })
        );
        assert_eq!(
            parse_line(&[
                "--depth", "64", "--min", "10mb", "c:", "--top", "1", "--files", "--mft"
            ]),
            Ok(Args {
                path: PathBuf::from(r"C:\"),
                limits: Limits {
                    depth: 64,
                    top: 1,
                    min: 10 << 20,
                    files: true,
                },
                method: Method::Mft,
            })
        );
    }

    #[test]
    fn rejects_bad_arguments() {
        for line in [
            &[][..],
            &["a", "b"],
            &["a", "--depth", "0"],
            &["a", "--depth", "65"],
            &["a", "--top", "0"],
            &["a", "--min"],
            &["a", "--min", "1x"],
            &["a", "--min", "1", "--min", "2"],
            &["a", "--files", "--files"],
            &["a", "--mft", "--walk"],
        ] {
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
            modified: 0,
            created: 0,
            attributes: 0,
        };
        tree.add_child(parent, &node).expect("add")
    }

    /// 20 KiB: a (12: a/deep 8, a/f 3, own 1), b (5: b/g), small (1), top.bin (2).
    fn made() -> Tree {
        const KIB: u64 = 1024;
        let mut tree = Tree::new(&names::wide("root"));
        let root = tree.root();
        let a = add(&mut tree, root, "a", NodeKind::Dir, KIB);
        let deep = add(&mut tree, a, "deep", NodeKind::Dir, 0);
        add(&mut tree, deep, "x\n", NodeKind::File, 8 * KIB);
        add(&mut tree, a, "f", NodeKind::File, 3 * KIB);
        let b = add(&mut tree, root, "b", NodeKind::Dir, 0);
        add(&mut tree, b, "g", NodeKind::File, 5 * KIB);
        add(&mut tree, root, "small", NodeKind::Dir, KIB);
        add(&mut tree, root, "top.bin", NodeKind::File, 2 * KIB);
        tree
    }

    fn lines(tree: &Tree, limits: Limits) -> Vec<String> {
        let mut lines = Vec::new();
        add_children(tree, tree.root(), 0, &limits, &mut lines);
        lines
    }

    #[test]
    fn shows_folders_and_sums_the_rest() {
        let sep = MAIN_SEPARATOR;
        let folders = Limits {
            files: false,
            ..ALL
        };
        assert_eq!(
            lines(&made(), folders),
            [
                row("12.0 KiB", "60.0%", &format!("a{sep}")),
                row("8.0 KiB", "66.7%", &format!("  deep{sep}")),
                row("", "", "    ... 1 more (1 file), 8.0 KiB"),
                row(
                    "",
                    "",
                    "  ... 1 more (1 file) and the folder itself, 4.0 KiB"
                ),
                row("5.0 KiB", "25.0%", &format!("b{sep}")),
                row("", "", "  ... 1 more (1 file), 5.0 KiB"),
                row("1.0 KiB", "5.0%", &format!("small{sep}")),
                row("", "", "  ... the folder itself, 1.0 KiB"),
                row("", "", "... 1 more (1 file), 2.0 KiB"),
            ]
        );
    }

    #[test]
    fn limits_depth_entries_and_size() {
        let sep = MAIN_SEPARATOR;
        let a = row("12.0 KiB", "60.0%", &format!("a{sep}"));
        assert_eq!(
            lines(
                &made(),
                Limits {
                    depth: 1,
                    top: 1,
                    ..ALL
                }
            ),
            [a.clone(), row("", "", "... 3 more (1 file), 8.0 KiB")]
        );
        assert_eq!(
            lines(
                &made(),
                Limits {
                    depth: 1,
                    min: 5 * 1024,
                    ..ALL
                }
            ),
            [
                a,
                row("5.0 KiB", "25.0%", &format!("b{sep}")),
                row("", "", "... 2 more (1 file), 3.0 KiB"),
            ]
        );
    }

    #[test]
    fn an_empty_folder_has_no_table() {
        let tree = Tree::new(&names::wide("root"));
        let mut report = Report::new("tree");
        describe(&tree, &ALL, &mut report);
        assert_eq!(
            report.render(&Verdict::Pass),
            "check: tree\nallocated_bytes: 0\nallocated_human: 0 B\nRESULT: PASS\n"
        );
    }

    fn number(json: &Json, name: &str) -> u64 {
        let value = json.get(name).expect(name).to_string();
        value.parse().expect("a number")
    }

    /// Checks that the parts of every folder add up and gives the number of entries.
    fn check_sums(json: &Json) -> usize {
        let Some(Json::Array(children)) = json.get("children") else {
            assert_eq!(json.get("hidden"), Some(&Json::Null));
            return 1;
        };
        let hidden = json.get("hidden").expect("hidden");
        let shown: u64 = children
            .iter()
            .map(|child| number(child, "allocated"))
            .sum();
        assert_eq!(
            shown + number(hidden, "allocated"),
            number(json, "allocated"),
            "{json}"
        );
        1 + children.iter().map(check_sums).sum::<usize>()
    }

    #[test]
    fn the_parts_add_up_to_their_folder() {
        let tree = made();
        tree.check_invariants().expect("a sound tree");
        for files in [false, true] {
            for depth in 1..=4 {
                for top in 1..=4 {
                    for min in [0, 1, 3 * 1024, u64::MAX] {
                        let limits = Limits {
                            depth,
                            top,
                            min,
                            files,
                        };
                        check_sums(&nested(&tree, tree.root(), depth, &limits));
                    }
                }
            }
        }
        // With wide limits, everything is there.
        assert_eq!(check_sums(&nested(&tree, tree.root(), 3, &ALL)), tree.len());
    }

    #[test]
    fn json_hides_what_is_below_the_last_level() {
        let tree = made();
        let json = nested(&tree, tree.root(), 1, &ALL);
        let Some(Json::Array(children)) = json.get("children") else {
            panic!("no children: {json}");
        };
        let text = |json: &Json, name| json.get(name).map(Json::to_string);
        let a = children.first().expect("a");
        assert_eq!(text(a, "children").as_deref(), Some("[]"));
        assert_eq!(
            text(a, "hidden").as_deref(),
            Some(r#"{"count":2,"allocated":12288}"#)
        );
        assert_eq!(text(a, "kind").as_deref(), Some("\"folder\""));
    }
}
