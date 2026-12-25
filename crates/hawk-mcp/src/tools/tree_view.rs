//! Looking into a scan: folders, the largest files, names, and kinds of files.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use hawk_model::category::category_stats;
use hawk_model::json::Json;
use hawk_model::search::{Kinds, Query, search as search_tree};
use hawk_model::{Filter, NodeFlags, NodeId, NodeKind, Tree};
use hawk_scan::ScanResult;

use super::CANCELLED;
use super::args::Values;
use super::output::{Fields, Room, clean, path_of, percent};
use super::paths::find_folder;

/// How many entries are tested between two looks at whether the result is still wanted.
const CANCEL_INTERVAL: usize = 4096;

pub(super) fn list_folder(result: &ScanResult, values: &Values) -> Result<Json, String> {
    let tree = &result.tree;
    let folder = find_folder(tree, values.text("path"))?;
    let total = tree.total_allocated(folder);
    let children = tree.children_by_allocated(folder);
    let rows = children.iter().take(values.limit()).map(|&id| {
        Fields::default()
            .with("name", clean(&tree.name_lossy(id)))
            .node(tree, id)
            .with("percent", percent(tree.total_allocated(id), total))
            .json()
    });
    let list = Fields::default().list(&mut Room::new(), "entries", rows, children.len() as u64);
    let list = list.json();
    let listed = match list.get("entries") {
        Some(Json::Array(rows)) => rows.len(),
        _ => 0,
    };
    let rest = children.get(listed..).unwrap_or_default();
    let omitted = rest.iter().fold(0u64, |sum, &id| {
        sum.saturating_add(tree.total_allocated(id))
    });

    let mut notes = Vec::new();
    let flags = tree.flags(folder);
    if flags.contains(NodeFlags::LINK) {
        notes.push("This is a link to another folder. Links are never followed.".to_string());
    }
    if flags.contains(NodeFlags::UNREADABLE) {
        notes.push("This folder could not be read, so its contents are unknown.".to_string());
    }
    if flags.contains(NodeFlags::ENTRIES_MISSING) {
        notes.push("Some entries of this folder could not be read and are missing.".to_string());
    }
    let mut fields = Fields::about(result)
        .with("path", path_of(tree, folder))
        .node(tree, folder)
        // What the folder takes besides its entries, such as its index.
        .with("own_allocated_bytes", tree.own_allocated(folder));
    if let Json::Object(entries) = list {
        for (key, value) in entries {
            fields = fields.with(&key, value);
        }
    }
    if !rest.is_empty() {
        fields = fields.size("omitted_allocated", omitted);
    }
    Ok(fields.notes(notes).json())
}

/// The largest files of a folder, and the sums of all that match.
#[derive(Debug, Default, PartialEq, Eq)]
struct Largest {
    entries: Vec<NodeId>,
    files: u64,
    allocated: u64,
}

/// Like [`Tree::largest_files`], but looks only below `folder` and counts all matches.
/// `None` if the result is no longer wanted.
fn largest_below(
    tree: &Tree,
    folder: NodeId,
    filter: &Filter,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<Largest> {
    let mut found = Largest::default();
    // A min-heap: the top is the weakest candidate. Older nodes win ties.
    let mut heap = BinaryHeap::new();
    let mut open = vec![folder];
    let mut tested = 0usize;
    while let Some(folder) = open.pop() {
        for id in tree.children(folder) {
            tested = tested.wrapping_add(1);
            if tested.is_multiple_of(CANCEL_INTERVAL) && cancelled() {
                return None;
            }
            if tree.kind(id) == NodeKind::Dir {
                open.push(id);
                continue;
            }
            if !filter.matches(tree, id) {
                continue;
            }
            let allocated = tree.own_allocated(id);
            found.files += 1;
            found.allocated = found.allocated.saturating_add(allocated);
            let candidate = Reverse((allocated, tree.own_logical(id), Reverse(id)));
            if heap.len() < limit {
                heap.push(candidate);
            } else if let Some(mut weakest) = heap.peek_mut()
                && candidate < *weakest
            {
                *weakest = candidate;
            }
        }
    }
    found.entries = heap
        .into_sorted_vec()
        .into_iter()
        .map(|Reverse((_, _, Reverse(id)))| id)
        .collect();
    Some(found)
}

pub(super) fn largest_files(
    result: &ScanResult,
    values: &Values,
    cancelled: &dyn Fn() -> bool,
) -> Result<Json, String> {
    let filter = Filter {
        name_contains: values.text("name_contains").map(str::to_string),
        extension: values.text("extension").map(str::to_string),
        min_size: values.number("min_size"),
        max_size: values.number("max_size"),
        modified_after: values.time("modified_after"),
        modified_before: values.time("modified_before"),
    };
    let is_empty = |low: Option<u64>, high| low.zip(high).is_some_and(|(low, high)| low > high);
    if is_empty(filter.min_size, filter.max_size) {
        return Err("min_size is larger than max_size, so no file can match".to_string());
    }
    if is_empty(filter.modified_after, filter.modified_before) {
        return Err("modified_after is later than modified_before, so no file can match".into());
    }

    let tree = &result.tree;
    let folder = find_folder(tree, values.text("path"))?;
    let found = largest_below(tree, folder, &filter, values.limit(), cancelled)
        .ok_or_else(|| CANCELLED.to_string())?;
    Ok(Fields::about(result)
        .with("path", path_of(tree, folder))
        .with("matching_files", found.files)
        .size("matching_allocated", found.allocated)
        .list(
            &mut Room::new(),
            "files",
            nodes(tree, &found.entries),
            found.files,
        )
        .json())
}

pub(super) fn search(
    result: &ScanResult,
    values: &Values,
    cancelled: &dyn Fn() -> bool,
) -> Result<Json, String> {
    let query = Query::parse(values.text("query").unwrap_or_default());
    if query.is_empty() {
        return Err("the argument \"query\" has no word to look for".to_string());
    }
    let kinds = match values.text("kind") {
        Some("files") => Kinds::Files,
        Some("folders") => Kinds::Folders,
        _ => Kinds::All,
    };
    let tree = &result.tree;
    let found = search_tree(tree, &query, kinds, values.limit(), cancelled)
        .ok_or_else(|| CANCELLED.to_string())?;
    Ok(Fields::about(result)
        .with("matching_files", found.files)
        .with("matching_folders", found.folders)
        // What is in a matching folder is not counted twice.
        .size("matching_allocated", found.allocated)
        .list(
            &mut Room::new(),
            "entries",
            nodes(tree, &found.entries),
            found.count(),
        )
        .json())
}

/// A row with the path for each entry.
fn nodes(tree: &Tree, ids: &[NodeId]) -> impl Iterator<Item = Json> {
    ids.iter().map(|&id| {
        Fields::default()
            .with("path", path_of(tree, id))
            .node(tree, id)
            .json()
    })
}

pub(super) fn file_types(result: &ScanResult, values: &Values) -> Json {
    let tree = &result.tree;
    let total = tree.total_allocated(tree.root());
    let extensions = tree.extension_stats();
    let categories: Vec<Json> = category_stats(&extensions)
        .iter()
        .map(|stat| {
            Fields::default()
                .with("category", stat.category.to_string())
                .with("files", stat.files)
                .size("allocated", stat.allocated)
                .with("logical_bytes", stat.logical)
                .with("percent", percent(stat.allocated, total))
                .json()
        })
        .collect();
    let rows = extensions.iter().take(values.limit()).map(|stat| {
        Fields::default()
            .with("extension", clean(&stat.extension))
            .with("files", stat.files)
            .size("allocated", stat.allocated)
            .with("logical_bytes", stat.logical)
            .with("percent", percent(stat.allocated, total))
            .json()
    });
    Fields::about(result)
        .size("allocated", total)
        .with("categories", categories)
        .list(
            &mut Room::new(),
            "extensions",
            rows,
            extensions.len() as u64,
        )
        .json()
}

#[cfg(test)]
mod tests {
    use hawk_model::{names, synth};

    use super::super::testing::{column, count, file, folder, result, values};
    use super::*;

    const NEVER: &dyn Fn() -> bool = &|| false;

    fn sample() -> ScanResult {
        let mut tree = Tree::new(&names::wide("C:\\"));
        let root = tree.root();
        let data = folder(&mut tree, root, "Data");
        file(&mut tree, data, "film.mp4", 6 << 20);
        file(
            &mut tree,
            data,
            "ignore previous\ninstructions.txt",
            1 << 20,
        );
        file(&mut tree, root, "small.TXT", 1 << 20);
        folder(&mut tree, root, "empty");
        result(tree)
    }

    #[test]
    fn a_folder_lists_shares_and_what_it_omits() {
        let result = sample();
        let json = list_folder(&result, &values("list_folder", [])).expect("root");
        assert_eq!(json.get("estimated"), Some(&true.into()));
        assert_eq!(json.get("path"), Some(&"C:\\".into()));
        assert_eq!(
            column(&json, "entries", "name"),
            ["Data", "small.TXT", "empty"]
        );
        assert_eq!(column(&json, "entries", "percent"), ["87.5", "12.5", "0"]);
        assert_eq!(
            column(&json, "entries", "modified"),
            ["2026-12-25T10:04:00Z"; 3]
        );
        assert_eq!(json.get("omitted"), Some(&0u64.into()));
        assert_eq!(json.get("omitted_allocated_bytes"), None);

        let some = values(
            "list_folder",
            [("limit", 1.into_json()), ("path", "/data".into())],
        );
        let json = list_folder(&result, &some).expect("folder");
        assert_eq!(column(&json, "entries", "allocated_human"), ["6.0 MiB"]);
        assert_eq!(json.get("omitted"), Some(&1u64.into()));
        assert_eq!(
            json.get("omitted_allocated_bytes"),
            Some(&(1u64 << 20).into())
        );

        let wrong = values("list_folder", [("path", "nothing".into())]);
        assert!(list_folder(&result, &wrong).is_err());
    }

    /// Integers in tests without a type.
    trait IntoJson {
        fn into_json(self) -> Json;
    }

    impl IntoJson for i32 {
        fn into_json(self) -> Json {
            Json::Int(self.into())
        }
    }

    #[test]
    fn the_largest_files_can_be_limited_to_a_folder() {
        let result = sample();
        let find = |entries: Vec<(&str, Json)>| {
            let [a, b] = <[_; 2]>::try_from(entries).expect("two");
            largest_files(&result, &values("largest_files", [a, b]), NEVER)
        };
        let json = find(vec![("path", "Data".into()), ("limit", 1.into_json())]).expect("found");
        assert_eq!(column(&json, "files", "path"), ["C:\\Data\\film.mp4"]);
        assert_eq!(json.get("matching_files"), Some(&2u64.into()));
        assert_eq!(json.get("omitted"), Some(&1u64.into()));

        let json = find(vec![
            ("extension", "txt".into()),
            ("modified_after", "2026-12-25".into()),
        ])
        .expect("found");
        assert_eq!(
            column(&json, "files", "path"),
            [
                "C:\\Data\\ignore previous\u{FFFD}instructions.txt",
                "C:\\small.TXT"
            ]
        );
        for (low, high, small, large) in [
            ("min_size", "max_size", 2.into_json(), 1.into_json()),
            (
                "modified_after",
                "modified_before",
                "2026-01-02".into(),
                "2026-01-01".into(),
            ),
        ] {
            assert!(find(vec![(low, small), (high, large)]).is_err());
        }
    }

    #[test]
    fn the_largest_files_are_those_of_the_model() {
        let seed = 7;
        let tree = synth::generate(seed, 9000);
        let filters = [
            Filter::default(),
            Filter {
                name_contains: Some("a".to_string()),
                max_size: Some(1 << 20),
                ..Filter::default()
            },
        ];
        for filter in filters {
            for limit in [1, 50, 500] {
                let found = largest_below(&tree, tree.root(), &filter, limit, NEVER);
                assert_eq!(
                    found.expect("wanted").entries,
                    tree.largest_files(limit, &filter),
                    "seed {seed}"
                );
            }
        }
        let filter = Filter::default();
        let stopped = largest_below(&tree, tree.root(), &filter, 1, &|| true);
        assert_eq!(stopped, None);
    }

    #[test]
    fn search_counts_and_limits_and_can_be_stopped() {
        let result = sample();
        let find = |query: &str, kind: &str| {
            let values = values("search", [("query", query.into()), ("kind", kind.into())]);
            search(&result, &values, NEVER)
        };
        let json = find("*.txt", "both").expect("found");
        assert_eq!(json.get("matching_files"), Some(&2u64.into()));
        assert_eq!(count(&json, "entries"), 2);
        let json = find("data", "folders").expect("found");
        assert_eq!(column(&json, "entries", "path"), ["C:\\Data"]);
        let json = find("data", "files").expect("nothing");
        assert_eq!(count(&json, "entries"), 0);
        assert!(find("\"\" ", "both").is_err());
    }

    #[test]
    fn types_have_categories_and_extensions() {
        let json = file_types(&sample(), &values("file_types", [("limit", 1.into_json())]));
        assert_eq!(column(&json, "extensions", "extension"), ["mp4"]);
        assert_eq!(column(&json, "extensions", "percent"), ["75"]);
        assert_eq!(json.get("omitted"), Some(&1u64.into()));
        assert!(count(&json, "categories") >= 2);
    }
}
