//! What the user may want to look at to free space. Nothing here deletes anything.

use std::collections::BTreeSet;

use hawk_model::age::{TICKS_PER_DAY, old_entries};
use hawk_model::artifacts::{ArtifactKind, Project, find_projects};
use hawk_model::empty::empty_folders as find_empty;
use hawk_model::hints::find_hints;
use hawk_model::json::Json;
use hawk_model::{NodeId, Tree};
use hawk_scan::ScanResult;

use super::args::Values;
use super::output::{Fields, Room, join_path, path_of};

/// How many folders of build output are listed for one project.
const ARTIFACTS_LISTED: usize = 10;

pub(super) fn hints(result: &ScanResult, values: &Values) -> Json {
    let tree = &result.tree;
    let mut room = Room::new();
    let groups: Vec<Json> = find_hints(tree)
        .iter()
        .map(|group| {
            let rows = group.nodes.iter().take(values.limit()).map(|&id| {
                Fields::default()
                    .with("path", path_of(tree, id))
                    .size("allocated", tree.total_allocated(id))
                    .time("modified", tree.modified(id))
                    .json()
            });
            Fields::default()
                .with("kind", group.kind.to_string())
                .with("explanation", group.kind.explanation())
                .size("allocated", group.allocated)
                .with("count", group.nodes.len())
                .list(&mut room, "entries", rows, group.nodes.len() as u64)
                .json()
        })
        .collect();
    Fields::about(result)
        .with("groups", groups)
        .notes(vec![
            "Not all of this is unneeded. Explain each group to the user, who decides.".to_string(),
        ])
        .json()
}

/// `now` is in FILETIME ticks.
pub(super) fn old_files(result: &ScanResult, values: &Values, now: u64) -> Json {
    let tree = &result.tree;
    let days = values.number("days").unwrap_or_default();
    // Nothing was modified before 0, which is right for a clock that makes no sense.
    let cutoff = days
        .checked_mul(TICKS_PER_DAY)
        .and_then(|ticks| now.checked_sub(ticks))
        .unwrap_or(0);
    let found = old_entries(tree, cutoff, values.limit());
    let total = found.omitted.saturating_add(found.entries.len() as u64);
    let rows = found.entries.iter().map(|entry| {
        Fields::default()
            .with("path", path_of(tree, entry.id))
            .size("allocated", tree.total_allocated(entry.id))
            .with("files", tree.file_count(entry.id).max(1))
            .time("last_modified", entry.newest)
            .json()
    });
    Fields::about(result)
        .with("days", days)
        .time("last_modified_before", cutoff)
        .with("count", total)
        .size("allocated", found.allocated)
        .list(&mut Room::new(), "entries", rows, total)
        .notes(vec![
            "A modification date is not a last-used date: what is listed here may still be in \
             use. A folder is listed as a whole if everything in it is old."
                .to_string(),
        ])
        .json()
}

pub(super) fn build_output(result: &ScanResult, values: &Values) -> Json {
    let tree = &result.tree;
    let projects = find_projects(tree);
    let allocated = projects
        .iter()
        .fold(0u64, |sum, project| sum.saturating_add(project.allocated));
    let listed = || projects.iter().take(values.limit());
    let kinds: BTreeSet<ArtifactKind> = listed()
        .flat_map(|project| &project.artifacts)
        .map(|artifact| artifact.kind)
        .collect();
    let advice: Vec<Json> = kinds
        .into_iter()
        .map(|kind| {
            Fields::default()
                .with("kind", kind.to_string())
                .with("advice", kind.advice())
                .json()
        })
        .collect();
    Fields::about(result)
        .with("count", projects.len())
        .size("allocated", allocated)
        .with("advice", advice)
        .list(
            &mut Room::new(),
            "projects",
            listed().map(|project| describe(tree, project)),
            projects.len() as u64,
        )
        .json()
}

fn describe(tree: &Tree, project: &Project) -> Json {
    let rows = project
        .artifacts
        .iter()
        .take(ARTIFACTS_LISTED)
        .map(|artifact| {
            Fields::default()
                .with("path", relative(tree, project.root, artifact.id))
                .with("kind", artifact.kind.to_string())
                .size("allocated", tree.total_allocated(artifact.id))
                .json()
        });
    Fields::default()
        .with("path", path_of(tree, project.root))
        .size("allocated", project.allocated)
        .time("source_modified", project.source_modified)
        .list(
            &mut Room::new(),
            "output",
            rows,
            project.artifacts.len() as u64,
        )
        .json()
}

/// The path of `id` below the project folder `root`.
fn relative(tree: &Tree, root: NodeId, id: NodeId) -> String {
    let components = tree.path_components(id);
    let below = components
        .get(tree.ancestors(root).len()..)
        .unwrap_or_default();
    if below.is_empty() {
        ".".to_string()
    } else {
        join_path(tree, below)
    }
}

pub(super) fn empty_folders(result: &ScanResult, values: &Values) -> Result<Json, String> {
    let tree = &result.tree;
    let found = find_empty(tree, values.limit());
    if found.lost {
        return Err(
            "the drive has damaged records or entries without a folder, so no folder of this \
             scan is known to be empty; scanning a folder instead of the whole drive may help"
                .to_string(),
        );
    }
    let mut notes = vec![
        "Some programs expect their empty folders, and deleting one frees almost no space."
            .to_string(),
    ];
    if found.in_program_place {
        notes.push(
            "The scanned place belongs to Windows or to programs, so nothing in it is listed."
                .to_string(),
        );
    }
    let rows = found.entries.iter().map(|entry| {
        Fields::default()
            .with("path", path_of(tree, entry.id))
            .with("folders_inside", entry.folders)
            .time("modified", tree.modified(entry.id))
            .json()
    });
    Ok(Fields::about(result)
        .with("count", found.total)
        .list(&mut Room::new(), "folders", rows, found.total)
        .notes(notes)
        .json())
}

#[cfg(test)]
mod tests {
    use hawk_model::{NodeFlags, names};

    use super::super::testing::{TICKS, column, count, file, folder, result, values};
    use super::*;

    fn sample() -> ScanResult {
        let mut tree = Tree::new(&names::wide("D:\\"));
        let root = tree.root();
        for name in ["one", "two"] {
            let project = folder(&mut tree, root, name);
            file(&mut tree, project, "Cargo.toml", 100);
            let target = folder(&mut tree, project, "target");
            file(&mut tree, target, "CACHEDIR.TAG", 100);
            file(&mut tree, target, ".rustc_info.json", 100);
            file(&mut tree, target, "big", 1 << 20);
        }
        let nothing = folder(&mut tree, root, "nothing");
        folder(&mut tree, nothing, "inside");
        result(tree)
    }

    #[test]
    fn hints_come_with_their_explanation() {
        let json = hints(
            &sample(),
            &values("cleanup_hints", [("limit", 1u64.into())]),
        );
        assert_eq!(column(&json, "groups", "kind"), ["Rust build output"]);
        assert_eq!(column(&json, "groups", "count"), ["2"]);
        assert_eq!(column(&json, "groups", "omitted"), ["1"]);
        assert!(column(&json, "groups", "explanation")[0].contains("cargo clean"));
        assert_eq!(count(&json, "notes"), 1);
    }

    #[test]
    fn old_files_are_counted_from_now() {
        let old = |days: u64, now| {
            old_files(
                &sample(),
                &values("old_files", [("days", days.into())]),
                now,
            )
        };
        let later = TICKS + 11 * TICKS_PER_DAY;
        let json = old(10, later);
        assert_eq!(column(&json, "entries", "path"), ["D:\\one", "D:\\two"]);
        assert_eq!(column(&json, "entries", "files"), ["4", "4"]);
        assert_eq!(
            json.get("last_modified_before"),
            Some(&"2026-12-26T10:04:00Z".into())
        );
        assert!(json.to_string().contains("not a last-used date"));
        assert_eq!(count(&old(12, later), "entries"), 0);
        assert_eq!(count(&old(36_500, 0), "entries"), 0);
    }

    #[test]
    fn build_output_is_listed_by_project() {
        let json = build_output(&sample(), &values("build_output", [("limit", 1u64.into())]));
        assert_eq!(column(&json, "projects", "path").len(), 1);
        assert_eq!(json.get("count"), Some(&2u64.into()));
        assert_eq!(json.get("omitted"), Some(&1u64.into()));
        assert_eq!(count(&json, "advice"), 1);
        let Some(Json::Array(projects)) = json.get("projects") else {
            panic!("no projects");
        };
        assert_eq!(column(&projects[0], "output", "path"), ["target"]);
    }

    #[test]
    fn empty_folders_say_when_nothing_is_certain() {
        let mut result = sample();
        let find = |result: &ScanResult| empty_folders(result, &values("empty_folders", []));
        let json = find(&result).expect("found");
        assert_eq!(column(&json, "folders", "path"), ["D:\\nothing"]);
        assert_eq!(column(&json, "folders", "folders_inside"), ["1"]);
        let root = result.tree.root();
        result.tree.set_flags(root, NodeFlags::ENTRIES_LOST);
        assert!(find(&result).is_err());
    }
}
