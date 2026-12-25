use std::time::Instant;

use super::*;
use crate::names::wide;
use crate::{NewNode, synth};

const CUTOFF: u64 = 1000;
const OLD: u64 = 500;
const RECENT: u64 = 1500;

fn node(kind: NodeKind, flags: NodeFlags, allocated: u64, modified: u64) -> NewNode<'static> {
    NewNode {
        name: &[b'n' as u16],
        kind,
        flags,
        logical: allocated,
        allocated,
        modified,
        created: 0,
        attributes: 0,
    }
}

fn drive() -> Tree {
    Tree::new(&wide("C:\\"))
}

/// A folder whose own time is recent, which must not matter.
fn dir(tree: &mut Tree, parent: NodeId) -> NodeId {
    dir_with(tree, parent, NodeFlags::default())
}

fn dir_with(tree: &mut Tree, parent: NodeId, flags: NodeFlags) -> NodeId {
    let new = node(NodeKind::Dir, flags, 0, RECENT);
    tree.add_child(parent, &new).expect("add")
}

fn file(tree: &mut Tree, parent: NodeId, allocated: u64, modified: u64) -> NodeId {
    file_with(tree, parent, NodeFlags::default(), allocated, modified)
}

fn file_with(
    tree: &mut Tree,
    parent: NodeId,
    flags: NodeFlags,
    allocated: u64,
    modified: u64,
) -> NodeId {
    let new = node(NodeKind::File, flags, allocated, modified);
    tree.add_child(parent, &new).expect("add")
}

fn found(tree: &Tree) -> Vec<NodeId> {
    let result = old_entries(tree, CUTOFF, usize::MAX);
    assert_eq!(result.omitted, 0);
    let sum: u64 = result
        .entries
        .iter()
        .map(|entry| tree.total_allocated(entry.id))
        .sum();
    assert_eq!(result.allocated, sum);
    result.entries.iter().map(|entry| entry.id).collect()
}

#[test]
fn an_old_folder_is_one_entry_with_its_newest_time() {
    let mut tree = drive();
    let root = tree.root();
    let outer = dir(&mut tree, root);
    file(&mut tree, outer, 10, 300);
    let inner = dir(&mut tree, outer);
    file(&mut tree, inner, 20, 700);
    file(&mut tree, inner, 5, 1);
    let expected = OldEntries {
        entries: vec![OldEntry {
            id: outer,
            newest: 700,
        }],
        allocated: 35,
        omitted: 0,
    };
    assert_eq!(old_entries(&tree, CUTOFF, 10), expected);
}

#[test]
fn the_old_parts_of_a_folder_in_use_are_separate_entries() {
    let mut tree = drive();
    let root = tree.root();
    let project = dir(&mut tree, root);
    let old = file(&mut tree, project, 10, OLD);
    file(&mut tree, project, 1000, RECENT);
    let archive = dir(&mut tree, project);
    file(&mut tree, archive, 20, OLD);
    assert_eq!(found(&tree), [archive, old]);
}

#[test]
fn the_cutoff_itself_is_not_old() {
    let mut tree = drive();
    let root = tree.root();
    file(&mut tree, root, 1, CUTOFF);
    let before = file(&mut tree, root, 1, CUTOFF - 1);
    assert_eq!(found(&tree), [before]);
    assert_eq!(old_entries(&tree, 0, 10), OldEntries::default());
    // No cutoff is after the largest possible time.
    file(&mut tree, root, 1, u64::MAX);
    assert_eq!(old_entries(&tree, u64::MAX, 10).entries.len(), 2);
}

#[test]
fn the_root_and_drives_are_never_entries() {
    let mut tree = drive();
    let root = tree.root();
    let top = file(&mut tree, root, 10, OLD);
    assert_eq!(found(&tree), [top]);

    let joined = Tree::join(&wide("PC"), &[tree.clone(), tree]).expect("join");
    let files: Vec<NodeId> = joined.file_ids().collect();
    assert_eq!(files.len(), 2);
    assert_eq!(found(&joined), files);
}

#[test]
fn a_folder_directly_below_a_drive_can_be_an_entry() {
    let mut tree = drive();
    let root = tree.root();
    let folder = dir(&mut tree, root);
    file(&mut tree, folder, 10, OLD);
    let joined = Tree::join(&wide("PC"), &[tree]).expect("join");
    let entries = found(&joined);
    assert_eq!(entries.len(), 1);
    assert_eq!(joined.kind(entries[0]), NodeKind::Dir);
    assert_eq!(joined.ancestors(entries[0]).len(), 3);
}

#[test]
fn an_unknown_time_disqualifies_the_folders_above() {
    let mut tree = drive();
    let root = tree.root();
    let outer = dir(&mut tree, root);
    let inner = dir(&mut tree, outer);
    file(&mut tree, inner, 100, 0);
    let known = file(&mut tree, inner, 10, OLD);
    let beside = dir(&mut tree, outer);
    file(&mut tree, beside, 5, OLD);
    assert_eq!(found(&tree), [known, beside]);
}

#[test]
fn an_unreadable_folder_disqualifies_the_folders_above() {
    let mut tree = drive();
    let root = tree.root();
    let outer = dir(&mut tree, root);
    let old = file(&mut tree, outer, 10, OLD);
    let denied = dir_with(&mut tree, outer, NodeFlags::UNREADABLE);
    assert_eq!(found(&tree), [old]);
    // A folder that was listed in part is not an entry either, but what is known in it is.
    let part = file(&mut tree, denied, 5, OLD);
    assert_eq!(found(&tree), [old, part]);
}

#[test]
fn links_are_not_entries_and_do_not_matter() {
    let mut tree = drive();
    let root = tree.root();
    file_with(&mut tree, root, NodeFlags::LINK, 10, OLD);
    let only_links = dir(&mut tree, root);
    file_with(&mut tree, only_links, NodeFlags::LINK, 10, OLD);
    dir_with(&mut tree, only_links, NodeFlags::LINK);
    let old = dir(&mut tree, root);
    file(&mut tree, old, 10, OLD);
    file_with(&mut tree, old, NodeFlags::LINK, 0, RECENT);
    file_with(&mut tree, old, NodeFlags::LINK, 0, 0);
    let denied = NodeFlags::LINK.union(NodeFlags::UNREADABLE);
    dir_with(&mut tree, old, denied);
    assert_eq!(found(&tree), [old]);
}

#[test]
fn online_only_files_take_no_space_but_their_times_count() {
    let online = NodeFlags::ONLINE_ONLY;
    let mut tree = drive();
    let root = tree.root();
    let all_online = dir(&mut tree, root);
    file_with(&mut tree, all_online, online, 0, OLD);
    let mixed = dir(&mut tree, root);
    let local = file(&mut tree, mixed, 10, OLD);
    file_with(&mut tree, mixed, online, 0, RECENT);
    let old = dir(&mut tree, root);
    file(&mut tree, old, 20, 300);
    file_with(&mut tree, old, online, 0, 400);
    assert_eq!(found(&tree), [old, local]);
    assert_eq!(old_entries(&tree, CUTOFF, 1).entries[0].newest, 400);
}

#[test]
fn folders_without_files_are_not_entries() {
    let mut tree = drive();
    let root = tree.root();
    let new = node(NodeKind::Dir, NodeFlags::default(), 4096, OLD);
    let empty = tree.add_child(root, &new).expect("add");
    tree.add_child(empty, &new).expect("add");
    assert_eq!(old_entries(&tree, CUTOFF, 10), OldEntries::default());
}

#[test]
fn the_limit_keeps_the_largest_and_counts_the_rest() {
    let mut tree = drive();
    let root = tree.root();
    let ids: Vec<NodeId> = [5, 30, 5, 20, 30]
        .into_iter()
        .map(|size| file(&mut tree, root, size, OLD))
        .collect();
    let order = [ids[1], ids[4], ids[3], ids[0], ids[2]];
    for limit in 0..7 {
        let result = old_entries(&tree, CUTOFF, limit);
        let kept = limit.min(order.len());
        let entries: Vec<NodeId> = result.entries.iter().map(|entry| entry.id).collect();
        assert_eq!(entries, order[..kept], "limit {limit}");
        assert_eq!(result.omitted, (order.len() - kept) as u64);
        assert_eq!(result.allocated, 90);
    }
}

#[test]
fn very_deep_trees_are_fine() {
    let mut tree = drive();
    let mut folder = tree.root();
    let mut top = None;
    for _ in 0..20_000 {
        folder = dir(&mut tree, folder);
        top = top.or(Some(folder));
    }
    let deepest = file(&mut tree, folder, 10, OLD);
    assert_eq!(found(&tree), [top.expect("added")]);
    file(&mut tree, folder, 10, RECENT);
    assert_eq!(found(&tree), [deepest]);
}

/// The definition, word for word: looks through everything below the node.
fn is_unit(tree: &Tree, id: NodeId, cutoff: u64) -> bool {
    let old = |id| tree.modified(id) != 0 && tree.modified(id) < cutoff;
    if tree.flags(id).contains(NodeFlags::LINK) {
        return false;
    }
    if tree.kind(id) == NodeKind::File {
        return old(id);
    }
    let parent = tree.parent(id);
    if parent.is_none() || (tree.is_joined() && parent == Some(tree.root())) {
        return false;
    }
    let mut below: Vec<NodeId> = (0..tree.len() as u32)
        .map(NodeId)
        .filter(|&other| tree.ancestors(other).contains(&id))
        .collect();
    below.retain(|&other| !tree.flags(other).contains(NodeFlags::LINK));
    let readable = below
        .iter()
        .all(|&other| !tree.flags(other).contains(NodeFlags::UNREADABLE));
    below.retain(|&other| tree.kind(other) == NodeKind::File);
    readable && !below.is_empty() && below.into_iter().all(old)
}

fn naive(tree: &Tree, cutoff: u64, limit: usize) -> OldEntries {
    let ids = || (0..tree.len() as u32).map(NodeId);
    let units: Vec<bool> = ids().map(|id| is_unit(tree, id, cutoff)).collect();
    let mut entries: Vec<OldEntry> = ids()
        .filter(|&id| {
            let ancestors = tree.ancestors(id);
            let units_on_path = ancestors.iter().filter(|a| units[a.0 as usize]).count();
            units[id.0 as usize] && units_on_path == 1 && tree.total_allocated(id) > 0
        })
        .map(|id| OldEntry {
            id,
            newest: tree
                .file_ids()
                .filter(|&file| !tree.flags(file).contains(NodeFlags::LINK))
                .filter(|&file| tree.ancestors(file).contains(&id))
                .map(|file| tree.modified(file))
                .max()
                .expect("a unit has files"),
        })
        .collect();
    entries.sort_by_key(|entry| (Reverse(tree.total_allocated(entry.id)), entry.id));
    let allocated = entries.iter().map(|e| tree.total_allocated(e.id)).sum();
    let omitted = entries.len().saturating_sub(limit) as u64;
    entries.truncate(limit);
    OldEntries {
        entries,
        allocated,
        omitted,
    }
}

/// A small tree in which old files are common and every special case occurs.
fn random_tree(rng: &mut synth::Rng) -> Tree {
    let mut tree = drive();
    let mut folders = vec![tree.root()];
    for _ in 0..rng.below(60) {
        let parent = folders[rng.below(folders.len() as u64) as usize];
        let flags = match rng.below(25) {
            0 => NodeFlags::LINK,
            1 => NodeFlags::UNREADABLE,
            _ => NodeFlags::default(),
        };
        if rng.below(3) == 0 {
            let id = dir_with(&mut tree, parent, flags);
            if flags == NodeFlags::default() {
                folders.push(id);
            }
        } else {
            let modified = match rng.below(20) {
                0 => 0,
                1 | 2 => CUTOFF + rng.below(3),
                _ => 1 + rng.below(CUTOFF - 1),
            };
            // Only folders can be unreadable.
            let flags = if flags == NodeFlags::LINK {
                flags
            } else {
                NodeFlags::default()
            };
            let size = rng.below(5);
            file_with(&mut tree, parent, flags, size, modified);
        }
    }
    tree
}

#[test]
fn random_trees_agree_with_the_definition() {
    let mut units = 0;
    for seed in 0..600 {
        let mut rng = synth::Rng::new(seed);
        let mut tree = random_tree(&mut rng);
        if seed % 3 == 0 {
            let other = random_tree(&mut rng);
            tree = Tree::join(&wide("PC"), &[tree, other]).expect("join");
        }
        for limit in [0, 1, 3, usize::MAX] {
            let result = old_entries(&tree, CUTOFF, limit);
            assert_eq!(
                result,
                naive(&tree, CUTOFF, limit),
                "seed {seed}, limit {limit}"
            );
            units += result.entries.len();
        }
    }
    assert!(units > 1000, "only {units} entries: the trees test nothing");
}

/// Run with `cargo test --release -p hawk-model age -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn time_for_a_million_files() {
    let tree = synth::generate(1, 1_000_000);
    println!("{} nodes", tree.len());
    // The times in the tree span ten years; these cutoffs leave none, half and all old.
    for years in [0, 5, 11] {
        let cutoff = 131_000_000_000_000_000 + years * 365 * TICKS_PER_DAY;
        let started = Instant::now();
        let result = old_entries(&tree, cutoff, 1000);
        println!(
            "cutoff after {years} years: {:?}, {} entries, {} omitted",
            started.elapsed(),
            result.entries.len(),
            result.omitted
        );
    }
}
