use hawk_model::json::Json;
use hawk_model::{Tree, names, synth};

use super::testing::{ROOT, column, count, file, folder, result, values};
use super::*;

/// What only a finished scan is needed for.
const ANALYSES: [&str; 8] = [
    "list_folder",
    "largest_files",
    "search",
    "file_types",
    "cleanup_hints",
    "old_files",
    "build_output",
    "empty_folders",
];

fn arguments(name: &str, limit: u64) -> Values {
    if name == "search" {
        values(name, [("query", "a".into()), ("limit", limit.into())])
    } else {
        values(name, [("limit", limit.into())])
    }
}

#[test]
fn every_tool_is_defined_and_handled() {
    let others = [
        "list_drives",
        "scan",
        "scan_status",
        "close_scan",
        "list_snapshots",
        "compare_snapshot",
    ];
    let mut expected: Vec<&str> = ANALYSES.into_iter().chain(others).collect();
    let mut names: Vec<&str> = define::TOOLS.iter().map(|tool| tool.name).collect();
    expected.sort_unstable();
    names.sort_unstable();
    assert_eq!(names, expected);

    let result = result(synth::generate(3, 2000));
    for name in ANALYSES {
        let json = analyse(name, &result, &arguments(name, 30), &|| false).expect(name);
        assert_eq!(json.get("estimated"), Some(&true.into()), "{name}");
        assert!(output::json_len(&json) < 40_000, "{name}");
    }
}

#[test]
fn definitions_say_that_nothing_is_changed() {
    for tool in define::TOOLS {
        let json = tool.to_json();
        let annotations = json.get("annotations").expect("annotations");
        assert_eq!(annotations.get("readOnlyHint"), Some(&true.into()));
        assert_eq!(annotations.get("destructiveHint"), Some(&false.into()));
        assert_eq!(annotations.get("openWorldHint"), Some(&false.into()));
        for key in ["name", "title", "description"] {
            let Some(Json::String(text)) = json.get(key) else {
                panic!("{}: no {key}", tool.name);
            };
            assert!(!text.is_empty() && !text.contains("  "), "{text}");
        }
        assert!(INSTRUCTIONS.len() < 3000);
    }
}

#[test]
fn long_paths_do_not_make_a_result_too_large() {
    let mut tree = Tree::new(&names::wide("C:\\"));
    let mut parent = tree.root();
    // Three bytes for each of 200 characters, 40 levels deep.
    for _ in 0..40 {
        parent = folder(&mut tree, parent, &"가".repeat(200));
    }
    for number in 0..500 {
        file(&mut tree, parent, &format!("a{number}.txt"), 4096);
    }
    let result = result(tree);
    for name in ["largest_files", "search"] {
        let json = analyse(name, &result, &arguments(name, 500), &|| false).expect(name);
        let list = if name == "search" { "entries" } else { "files" };
        let listed = count(&json, list);
        assert!((1..500).contains(&listed), "{listed}");
        assert_eq!(json.get("omitted"), Some(&(500 - listed).into()));
        assert!(json.get("cut").is_some());
        assert!(output::json_len(&json) < 200_000);
    }
}

#[test]
fn paths_from_a_result_can_be_passed_back() {
    let mut tree = Tree::new(&names::wide("C:\\"));
    let odd = folder(&mut tree, ROOT, "a\u{202E}b\u{7}");
    file(&mut tree, odd, "x", 1);
    let result = result(tree);
    let found = values("search", [("query", "a*".into())]);
    let json = tree_view::search(&result, &found, &|| false).expect("found");
    let path = column(&json, "entries", "path").remove(0);
    assert_eq!(path, "C:\\a\u{FFFD}b\u{FFFD}");
    let back = values("list_folder", [("path", path.as_str().into())]);
    let json = tree_view::list_folder(&result, &back).expect("found again");
    assert_eq!(column(&json, "entries", "name"), ["x"]);
}

#[test]
fn a_cancelled_analysis_ends_early() {
    let result = result(synth::generate(3, 20_000));
    for name in ["largest_files", "search"] {
        let stopped = analyse(name, &result, &arguments(name, 30), &|| true);
        assert_eq!(stopped, Err(CANCELLED.to_string()), "{name}");
    }
}

struct Quiet;

impl Call for Quiet {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn progress(&self, _: u64, _: Option<u64>, _: &str) {}
}

#[test]
fn wrong_calls_are_refused_before_anything_runs() {
    let tools = HawkTools::new(Access::default());
    let call = |name: &str, arguments: Json| tools.call(name, &arguments, &Quiet);
    assert_eq!(call("delete", Json::object([])), Err(ToolError::Unknown));
    let error = call("scan", Json::object([("folder", "C:\\".into())]));
    assert_eq!(
        error,
        Err(ToolError::Failed(
            "unknown argument \"folder\"; scan takes path, wait_seconds".to_string()
        ))
    );
    assert_eq!(tools.list().len(), define::TOOLS.len());
}
