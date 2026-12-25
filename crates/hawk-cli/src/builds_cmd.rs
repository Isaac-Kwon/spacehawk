//! `hawk builds`: scan a folder and list build output by project. Deletes nothing.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR, PathBuf};
use std::process::ExitCode;

use hawk_model::artifacts::{ArtifactKind, Project, find_projects};
use hawk_model::format::filetime_utc;
use hawk_model::{NodeId, Tree, names};

use crate::args::{self, DEFAULT_TOP, Method};
use crate::old_cmd::describe_scan;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// The arguments of `hawk builds`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub path: PathBuf,
    pub top: usize,
}

/// Parses what follows `builds`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut path = None;
    let mut top = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--top" && top.is_none() {
            top = Some(args::number(&mut rest, "--top", 0, usize::MAX)?);
        } else {
            args::positional(&mut path, argument)?;
        }
    }
    Ok(Args {
        path: path.ok_or("missing <PATH>")?,
        top: top.unwrap_or(DEFAULT_TOP),
    })
}

/// Runs `hawk builds` and returns the exit code.
pub fn run(arguments: &Args) -> ExitCode {
    let mut report = Report::new("builds");
    let verdict = match scan_cmd::scan(&arguments.path, Method::Best, None) {
        Ok(result) => {
            describe_scan(&result, &mut report);
            let projects = find_projects(&result.tree);
            describe(&result.tree, &projects, arguments.top, &mut report);
            Verdict::Pass
        }
        Err(reason) => {
            report.add("target", arguments.path.display());
            Verdict::Fail(reason)
        }
    };
    crate::finish(&report, &verdict, None)
}

/// Adds the totals, the first `top` projects, and advice for every kind that was found.
fn describe(tree: &Tree, projects: &[Project], top: usize, report: &mut Report) {
    let allocated = projects
        .iter()
        .fold(0u64, |sum, project| sum.saturating_add(project.allocated));
    report.add_bytes("found_allocated", allocated);
    report.add("projects", projects.len());
    report.add("omitted", projects.len().saturating_sub(top));
    let listed = projects.get(..top).unwrap_or(projects);
    if !listed.is_empty() {
        report.raw(&format!(
            "{:>12}  {:<20}  {}",
            "allocated", "source modified", "project"
        ));
    }
    for project in listed {
        report.raw(&format!(
            "{:>12}  {:<20}  {}",
            human_bytes(project.allocated),
            filetime_utc(project.source_modified),
            printable(&tree.path_lossy(project.root, MAIN_SEPARATOR))
        ));
        for artifact in &project.artifacts {
            report.raw(&format!(
                "{:>16}  {:<20}  {}",
                human_bytes(tree.total_allocated(artifact.id)),
                describe_kind(artifact.kind).0,
                printable(&relative(tree, project.root, artifact.id))
            ));
        }
    }
    let kinds: BTreeSet<ArtifactKind> = projects
        .iter()
        .flat_map(|project| &project.artifacts)
        .map(|artifact| artifact.kind)
        .collect();
    for kind in kinds {
        let (label, advice) = describe_kind(kind);
        report.add("advice", format_args!("{label}: {advice}"));
    }
}

/// The path of `id` below the project folder `root`.
fn relative(tree: &Tree, root: NodeId, id: NodeId) -> String {
    let parts: Vec<String> = tree
        .path_components(id)
        .iter()
        .skip(tree.path_components(root).len())
        .map(|part| names::lossy(part))
        .collect();
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join(MAIN_SEPARATOR_STR)
    }
}

/// The name of a kind and how to remove such output.
fn describe_kind(kind: ArtifactKind) -> (&'static str, &'static str) {
    match kind {
        ArtifactKind::RustTarget => (
            "Rust target",
            "run `cargo clean` in the project; the next build compiles everything again",
        ),
        ArtifactKind::NodeModules => (
            "node_modules",
            "can be deleted; `npm install` (or yarn, pnpm) downloads the packages again",
        ),
        ArtifactKind::DotnetBuild => (
            ".NET bin/obj",
            "can be deleted if bin holds only build output; `dotnet build` makes it again",
        ),
        ArtifactKind::CMakeBuild => (
            "CMake build",
            "can be deleted; configure and build again, with the same options as before",
        ),
        ArtifactKind::GradleBuild => (
            "Gradle build",
            "run `gradlew clean` in the project; the next build makes it again",
        ),
        ArtifactKind::PythonVenv => (
            "Python venv",
            "delete it only if the installed packages are written down, as in requirements.txt",
        ),
        ArtifactKind::PythonCache => (
            "__pycache__",
            "can be deleted; Python makes it again when the modules are next imported",
        ),
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::artifacts::Artifact;
    use hawk_model::{NewNode, NodeFlags, NodeKind};

    use super::*;

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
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

    /// A project folder with one artifact folder in the subfolder `sub`.
    fn project(tree: &mut Tree, name: &str, artifact: &str, kind: ArtifactKind) -> Project {
        let root = add(tree, tree.root(), name, NodeKind::Dir, 0);
        let sub = add(tree, root, "sub", NodeKind::Dir, 0);
        let id = add(tree, sub, artifact, NodeKind::Dir, 0);
        add(tree, id, "output", NodeKind::File, 2048);
        Project {
            root,
            artifacts: vec![Artifact { id, kind }],
            allocated: 2048,
            source_modified: 0,
        }
    }

    #[test]
    fn parses_the_path_and_top() {
        assert_eq!(
            parse_line(&["d"]),
            Ok(Args {
                path: PathBuf::from("d"),
                top: 20,
            })
        );
        assert_eq!(
            parse_line(&["--top", "3", "c:"]),
            Ok(Args {
                path: PathBuf::from(r"C:\"),
                top: 3,
            })
        );
        let bad: [&[&str]; 6] = [
            &[],
            &["a", "b"],
            &["a", "--top"],
            &["a", "--top", "x"],
            &["a", "--top", "1", "--top", "2"],
            &["a", "--days", "3"],
        ];
        for line in bad {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn lists_projects_with_their_artifacts_and_one_advice_per_kind() {
        let mut tree = Tree::new(&names::wide("root"));
        let mut first = project(&mut tree, "one\u{1B}", "target", ArtifactKind::RustTarget);
        // 2026-12-25 10:04 UTC.
        first.source_modified = 13_442_666_640 * 10_000_000;
        let projects = [
            first,
            project(&mut tree, "two", "target", ArtifactKind::RustTarget),
            project(&mut tree, "three", "venv", ArtifactKind::PythonVenv),
        ];
        let mut report = Report::new("builds");
        describe(&tree, &projects, 2, &mut report);
        let text = report.render(&Verdict::Pass);
        let sep = MAIN_SEPARATOR;
        assert!(
            text.contains("found_allocated_human: 6.0 KiB\nprojects: 3\nomitted: 1\n"),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "     2.0 KiB  2026-12-25 10:04 UTC  root{sep}one?\n         \
                 2.0 KiB  Rust target           sub{sep}target\n     \
                 2.0 KiB  -                     root{sep}two\n"
            )),
            "{text}"
        );
        assert!(!text.contains("three"), "{text}");
        assert_eq!(text.matches("advice: Rust target: ").count(), 1, "{text}");
        assert_eq!(text.matches("advice: ").count(), 2, "{text}");
    }

    #[test]
    fn an_artifact_that_is_the_project_folder_is_shown_as_a_dot() {
        let tree = Tree::new(&names::wide("root"));
        assert_eq!(relative(&tree, tree.root(), tree.root()), ".");
    }

    #[test]
    fn prints_no_table_or_advice_without_projects() {
        let tree = Tree::new(&names::wide("root"));
        let mut report = Report::new("builds");
        describe(&tree, &[], 20, &mut report);
        let text = report.render(&Verdict::Pass);
        assert!(
            text.ends_with("projects: 0\nomitted: 0\nRESULT: PASS\n"),
            "{text}"
        );
    }
}
