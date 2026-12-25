//! Helpers for the tests of the tools.

use std::path::PathBuf;

use hawk_model::json::Json;
use hawk_model::{NewNode, NodeFlags, NodeId, NodeKind, Tree, names};
use hawk_scan::estimate::{ClusterSource, VolumeFacts};
use hawk_scan::{ScanResult, ScanStats};

use super::args::{self, Values};
use super::define::TOOLS;

/// The root of every tree.
pub(super) const ROOT: NodeId = NodeId(0);
/// 2026-12-25 10:04 UTC.
pub(super) const TICKS: u64 = 13_442_666_640 * 10_000_000;

fn add(tree: &mut Tree, parent: NodeId, name: &[u16], kind: NodeKind, size: u64) -> NodeId {
    let node = NewNode {
        name,
        kind,
        flags: NodeFlags::default(),
        logical: size,
        allocated: size,
        modified: TICKS,
        created: 0,
        attributes: 0,
    };
    tree.add_child(parent, &node).expect("add")
}

pub(super) fn file(tree: &mut Tree, parent: NodeId, name: &str, size: u64) -> NodeId {
    add(tree, parent, &names::wide(name), NodeKind::File, size)
}

pub(super) fn folder(tree: &mut Tree, parent: NodeId, name: &str) -> NodeId {
    add(tree, parent, &names::wide(name), NodeKind::Dir, 0)
}

pub(super) fn wide_folder(tree: &mut Tree, parent: NodeId, name: &[u16]) -> NodeId {
    add(tree, parent, name, NodeKind::Dir, 0)
}

/// The result of a walk that found `tree`.
pub(super) fn result(tree: Tree) -> ScanResult {
    let root = tree.root();
    let stats = ScanStats {
        files: tree.file_count(root),
        dirs: tree.dir_count(root),
        ..ScanStats::default()
    };
    ScanResult {
        root_path: PathBuf::from(tree.name_lossy(root)),
        tree,
        skipped: Vec::new(),
        volume: VolumeFacts {
            cluster_size: 4096,
            cluster_source: ClusterSource::Assumed,
            ntfs: None,
            file_record_size: 1024,
        },
        stats,
        estimated: true,
        ntfs: None,
        fallback: None,
    }
}

/// The arguments of a tool, checked as those of a client. `scan_id` is added.
pub(super) fn values<const N: usize>(tool: &str, entries: [(&str, Json); N]) -> Values {
    let tool = TOOLS.iter().find(|t| t.name == tool).expect("a tool");
    let Json::Object(mut entries) = Json::object(entries) else {
        panic!("not an object");
    };
    entries.push(("scan_id".to_string(), "s1".into()));
    args::read(tool, &Json::Object(entries)).expect("valid arguments")
}

/// The number of entries of a list.
pub(super) fn count(json: &Json, key: &str) -> usize {
    match json.get(key) {
        Some(Json::Array(rows)) => rows.len(),
        other => panic!("{key}: {other:?}"),
    }
}

/// One field of every entry of a list, as text.
pub(super) fn column(json: &Json, list: &str, key: &str) -> Vec<String> {
    let Some(Json::Array(rows)) = json.get(list) else {
        panic!("no list {list}");
    };
    rows.iter()
        .map(|row| match row.get(key) {
            Some(Json::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => panic!("no {key} in {row}"),
        })
        .collect()
}
