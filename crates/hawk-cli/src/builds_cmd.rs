//! `hawk builds`: scan a folder and list build output by project. Deletes nothing.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR, PathBuf};
use std::process::ExitCode;

use hawk_model::artifacts::{ArtifactKind, Project, find_projects};
use hawk_model::format::filetime_utc;
use hawk_model::json::Json;
use hawk_model::{NodeId, Tree, names};

use crate::args::{self, DEFAULT_TOP, Method};
use crate::json_out::{self, Fields};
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
pub fn run(arguments: &Args, json: bool) -> ExitCode {
    if json {
        return json_out::run_scan("builds", &arguments.path, Method::Best, None, |result| {
            let projects = find_projects(&result.tree);
            Ok(json_fields(&result.tree, &projects, arguments.top))
        });
    }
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

/// What both outputs say about all projects together.
struct Summary<'a> {
    allocated: u64,
    /// The first projects, as many as wanted.
    listed: &'a [Project],
    omitted: usize,
    /// The kinds that were found, also in projects that are not listed.
    kinds: BTreeSet<ArtifactKind>,
}

fn summary(projects: &[Project], top: usize) -> Summary<'_> {
    Summary {
        allocated: projects
            .iter()
            .fold(0u64, |sum, project| sum.saturating_add(project.allocated)),
        listed: projects.get(..top).unwrap_or(projects),
        omitted: projects.len().saturating_sub(top),
        kinds: projects
            .iter()
            .flat_map(|project| &project.artifacts)
            .map(|artifact| artifact.kind)
            .collect(),
    }
}

fn json_fields(tree: &Tree, projects: &[Project], top: usize) -> Fields {
    let summary = summary(projects, top);
    let listed = summary.listed.iter().map(|project| {
        let artifacts = project.artifacts.iter().map(|artifact| {
            let mut fields = path_fields(tree, artifact.id);
            fields.extend(json_out::fields([
                ("kind", machine_name(artifact.kind).into()),
                ("allocated", tree.total_allocated(artifact.id).into()),
            ]));
            Json::Object(fields)
        });
        let mut fields = path_fields(tree, project.root);
        fields.extend(json_out::fields([
            ("allocated", project.allocated.into()),
            ("source_modified", json_out::time(project.source_modified)),
            ("artifacts", Json::array(artifacts)),
        ]));
        Json::Object(fields)
    });
    let advice = summary.kinds.iter().map(|&kind| {
        Json::object([
            ("kind", machine_name(kind).into()),
            ("advice", kind.advice().into()),
        ])
    });
    json_out::fields([
        ("found_projects", projects.len().into()),
        ("found_allocated", summary.allocated.into()),
        ("omitted", summary.omitted.into()),
        ("projects", Json::array(listed)),
        ("advice", Json::array(advice)),
    ])
}

/// The path of an entry, and the exact one if that is needed.
fn path_fields(tree: &Tree, id: NodeId) -> Fields {
    let mut fields = json_out::entry(tree, id);
    fields.retain(|(name, _)| name == "path" || name == "path_utf16");
    fields
}

/// The name of a kind in the JSON output. Programs compare it, so it must not change.
fn machine_name(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::RustTarget => "rust_target",
        ArtifactKind::NodeModules => "node_modules",
        ArtifactKind::DotnetBuild => "dotnet_build",
        ArtifactKind::CMakeBuild => "cmake_build",
        ArtifactKind::GradleBuild => "gradle_build",
        ArtifactKind::PythonVenv => "python_venv",
        ArtifactKind::PythonCache => "python_cache",
    }
}

/// Adds the totals, the first `top` projects, and advice for every kind that was found.
fn describe(tree: &Tree, projects: &[Project], top: usize, report: &mut Report) {
    let Summary {
        allocated,
        listed,
        omitted,
        kinds,
    } = summary(projects, top);
    report.add_bytes("found_allocated", allocated);
    report.add("projects", projects.len());
    report.add("omitted", omitted);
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
                artifact.kind.to_string(),
                printable(&relative(tree, project.root, artifact.id))
            ));
        }
    }
    for kind in kinds {
        report.add("advice", format_args!("{kind}: {}", kind.advice()));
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
    fn json_has_the_projects_and_the_advice_for_every_kind() {
        let mut tree = Tree::new(&names::wide("root"));
        let projects = [
            project(&mut tree, "one", "target", ArtifactKind::RustTarget),
            project(&mut tree, "two", "venv", ArtifactKind::PythonVenv),
        ];
        let advice = |name: &str, kind: ArtifactKind| {
            Json::object([("kind", name.into()), ("advice", kind.advice().into())])
        };
        let sep = MAIN_SEPARATOR;
        let artifact = Json::object([
            ("path", format!("root{sep}one{sep}sub{sep}target").into()),
            ("kind", "rust_target".into()),
            ("allocated", 2048_u32.into()),
        ]);
        let listed = Json::object([
            ("path", format!("root{sep}one").into()),
            ("allocated", 2048_u32.into()),
            ("source_modified", Json::Null),
            ("artifacts", Json::array([artifact])),
        ]);
        let expected = json_out::fields([
            ("found_projects", 2_u32.into()),
            ("found_allocated", 4096_u32.into()),
            ("omitted", 1_u32.into()),
            ("projects", Json::array([listed])),
            (
                "advice",
                Json::array([
                    advice("rust_target", ArtifactKind::RustTarget),
                    advice("python_venv", ArtifactKind::PythonVenv),
                ]),
            ),
        ]);
        assert_eq!(json_fields(&tree, &projects, 1), expected);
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
