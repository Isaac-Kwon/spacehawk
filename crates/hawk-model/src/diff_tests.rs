use std::collections::BTreeMap;
use std::time::Instant;

use super::*;
use crate::names::{lossy, wide};
use crate::snapshot::{SMALL_FILE, SmallFiles, SnapshotInfo};
use crate::synth::{self, Rng};
use crate::{NewNode, Tree};

const MIB: u64 = 1 << 20;

fn node(name: &[u16], kind: NodeKind, allocated: u64) -> NewNode<'_> {
    NewNode {
        name,
        kind,
        flags: NodeFlags::default(),
        logical: allocated,
        allocated,
        modified: 0,
        created: 0,
        attributes: 0,
    }
}

fn info() -> SnapshotInfo {
    SnapshotInfo {
        taken: 1,
        estimated: false,
        complete: true,
    }
}

/// What one folder holds while a snapshot is built.
#[derive(Default)]
struct Contents<'a> {
    own: u64,
    small: Vec<u64>,
    large: Vec<(&'a str, u64)>,
    folders: Vec<(&'a str, String)>,
}

/// A snapshot of files and folders given by path. Files below the limit are reduced to
/// sums. A path ending in `\` is a folder with its own share.
fn snapshot(root: &str, entries: &[(&str, u64)]) -> Snapshot {
    let mut contents: BTreeMap<String, Contents<'_>> = BTreeMap::new();
    contents.insert(String::new(), Contents::default());
    for &(path, size) in entries {
        let is_folder = path.ends_with('\\');
        let parts: Vec<&str> = path.split_terminator('\\').collect();
        let mut above = String::new();
        for (place, &part) in parts.iter().enumerate() {
            let below = format!("{above}{part}\\");
            if place + 1 == parts.len() && !is_folder {
                let folder = contents.get_mut(&above).expect("folder");
                if size < SMALL_FILE {
                    folder.small.push(size);
                } else {
                    folder.large.push((part, size));
                }
                break;
            }
            if !contents.contains_key(&below) {
                let folder = contents.get_mut(&above).expect("folder");
                folder.folders.push((part, below.clone()));
                contents.insert(below.clone(), Contents::default());
            }
            above = below;
        }
        if is_folder {
            contents.get_mut(&above).expect("folder").own = size;
        }
    }

    let mut tree = Tree::new(&wide(root));
    let mut small = Vec::new();
    let mut queue = vec![(None, String::new(), root)];
    let mut next = 0;
    while let Some((parent, path, name)) = queue.get(next).cloned() {
        next += 1;
        let folder = contents.get(&path).expect("folder");
        let sum: u64 = folder.small.iter().sum();
        let id = match parent {
            None => {
                assert_eq!(folder.own + sum, 0, "use a folder for own sizes");
                tree.root()
            }
            Some(parent) => tree
                .add_child(parent, &node(&wide(name), NodeKind::Dir, folder.own + sum))
                .expect("add"),
        };
        if !folder.small.is_empty() {
            small.push(SmallFiles {
                folder: id,
                files: folder.small.len() as u64,
                logical: sum,
                allocated: sum,
            });
        }
        for &(name, size) in &folder.large {
            tree.add_child(id, &node(&wide(name), NodeKind::File, size))
                .expect("add");
        }
        for (name, path) in &folder.folders {
            queue.push((Some(id), path.clone(), name));
        }
    }
    small.sort_by_key(|s| s.folder);
    tree.check_invariants().expect("tree");
    Snapshot {
        info: info(),
        tree,
        small,
    }
}

fn compare(before: &[(&str, u64)], after: &[(&str, u64)]) -> Diff {
    let diff = Diff::compare(&snapshot("C:\\", before), &snapshot("C:\\", after)).expect("compare");
    check(&diff);
    diff
}

/// Every entry below the root as `path before after`, in the order of `children`, with
/// a sign for presence.
fn lines(diff: &Diff) -> Vec<String> {
    let mut lines = Vec::new();
    let mut stack = diff.children(diff.root());
    stack.reverse();
    while let Some(id) = stack.pop() {
        let entry = diff.entry(id).expect("entry");
        let sign = match entry.presence {
            Presence::Both => '=',
            Presence::OnlyBefore => '-',
            Presence::OnlyAfter => '+',
        };
        let mut path: String = diff
            .path_components(id)
            .iter()
            .skip(1)
            .map(|name| format!("{}\\", lossy(name)))
            .collect();
        match entry.kind {
            DiffKind::Folder => {}
            DiffKind::File => {
                path.pop();
            }
            DiffKind::SmallFiles => path.push('*'),
        }
        lines.push(format!("{sign} {path} {} {}", entry.before, entry.after));
        stack.extend(diff.children(id).into_iter().rev());
    }
    lines
}

/// Checks links, order, and that every stored entry has a reason to be there.
fn check(diff: &Diff) {
    let mut seen = 1;
    let mut queue = vec![diff.root()];
    while let Some(id) = queue.pop() {
        let children = diff.children(id);
        let entry = diff.entry(id).expect("entry");
        assert!(id == diff.root() || entry.before != entry.after || !children.is_empty());
        for pair in children.windows(2) {
            let key = |id| {
                let change = diff.entry(id).expect("entry").change().unsigned_abs();
                (Reverse(change), diff.name_bytes(id.0).to_vec())
            };
            assert!(key(pair[0]) <= key(pair[1]));
        }
        for &child in &children {
            assert_eq!(diff.parent(child), Some(id));
            assert_eq!(entry.kind, DiffKind::Folder);
        }
        seen += children.len();
        queue.extend(children);
    }
    assert_eq!(seen, diff.len());
}

#[test]
fn a_snapshot_does_not_differ_from_itself() {
    let mut own = snapshot("C:\\", &[("a\\", 5), ("a\\b\\big", MIB), ("a\\small", 7)]);
    own.tree = Tree::join(&wide("Computer"), &[own.tree]).expect("join");
    own.small.clear();
    let plain = snapshot("C:\\", &[("a\\", 5), ("a\\b\\big", MIB), ("a\\small", 7)]);
    for snapshot in [own, plain, snapshot("C:\\", &[])] {
        let diff = Diff::compare(&snapshot, &snapshot).expect("compare");
        assert_eq!(diff.len(), 1);
        assert!(!diff.is_empty());
        assert_eq!(diff.children(diff.root()), []);
        let root = diff.entry(diff.root()).expect("root");
        assert_eq!((root.change(), root.kind), (0, DiffKind::Folder));
        assert_eq!(root.before, snapshot.tree.total_allocated(NodeId(0)));
    }
}

#[test]
fn finds_added_removed_grown_and_shrunk_entries() {
    let diff = compare(
        &[
            ("same", 9 * MIB),
            ("gone", 2 * MIB),
            ("docs\\grown", 3 * MIB),
            ("docs\\same", 3 * MIB),
            ("docs\\shrunk", 5 * MIB),
            ("old\\deep\\file", 4 * MIB),
            ("empty before\\", 0),
        ],
        &[
            ("new\\file", 6 * MIB),
            ("docs\\shrunk", 4 * MIB),
            ("docs\\grown", 6 * MIB),
            ("docs\\same", 3 * MIB),
            ("same", 9 * MIB),
            ("empty after\\", 0),
        ],
    );
    let m = MIB;
    assert_eq!(
        lines(&diff),
        [
            format!("+ new\\ 0 {}", 6 * m),
            format!("+ new\\file 0 {}", 6 * m),
            format!("- old\\ {} 0", 4 * m),
            format!("- old\\deep\\ {} 0", 4 * m),
            format!("- old\\deep\\file {} 0", 4 * m),
            format!("= docs\\ {} {}", 11 * m, 13 * m),
            format!("= docs\\grown {} {}", 3 * m, 6 * m),
            format!("= docs\\shrunk {} {}", 5 * m, 4 * m),
            format!("- gone {} 0", 2 * m),
        ]
    );
    let root = diff.entry(diff.root()).expect("root");
    assert_eq!(root.change(), i64::try_from(2 * MIB).expect("small"));
    assert_eq!(diff.name_wide(diff.root()), wide("C:\\"));
    assert_eq!(diff.path_components(diff.root()), [wide("C:\\")]);
}

#[test]
fn a_moved_file_shows_in_folders_whose_sum_is_unchanged() {
    let diff = compare(
        &[("p\\a\\movie", 2 * MIB), ("p\\b\\x", MIB)],
        &[("p\\b\\movie", 2 * MIB), ("p\\b\\x", MIB), ("p\\a\\", 0)],
    );
    let m = MIB;
    assert_eq!(
        lines(&diff),
        [
            format!("= p\\ {} {}", 3 * m, 3 * m),
            format!("= p\\a\\ {} 0", 2 * m),
            format!("- p\\a\\movie {} 0", 2 * m),
            format!("= p\\b\\ {} {}", m, 3 * m),
            format!("+ p\\b\\movie 0 {}", 2 * m),
        ]
    );
}

#[test]
fn a_file_crossing_the_limit_moves_into_or_out_of_the_small_files() {
    let (big, small) = (MIB, MIB - 4096);
    let diff = compare(
        &[("a\\grows", small), ("a\\other", 4096), ("b\\shrinks", big)],
        &[("a\\grows", big), ("a\\other", 4096), ("b\\shrinks", small)],
    );
    assert_eq!(
        lines(&diff),
        [
            format!("= a\\ {} {}", MIB, MIB + 4096),
            format!("+ a\\grows 0 {big}"),
            format!("= a\\* {} 4096", MIB),
            format!("= b\\ {big} {small}"),
            format!("- b\\shrinks {big} 0"),
            format!("+ b\\* 0 {small}"),
        ]
    );
    let folder = diff.children(diff.root())[1];
    let small_files = diff.children(folder)[1];
    assert_eq!(diff.name_wide(small_files), []);
    assert_eq!(diff.path_components(small_files), [wide("C:\\"), wide("b")]);
}

#[test]
fn a_folders_own_share_counts_only_in_its_totals() {
    let diff = compare(
        &[("a\\", 4096), ("a\\s", 10), ("a\\f", MIB)],
        &[("a\\", 12_288), ("a\\s", 10), ("a\\f", MIB)],
    );
    let sizes = (MIB + 4106, MIB + 12_298);
    assert_eq!(lines(&diff), [format!("= a\\ {} {}", sizes.0, sizes.1)]);
}

#[test]
fn a_file_that_became_a_folder_gives_two_entries() {
    let diff = compare(&[("x", 3 * MIB)], &[("x\\y", 3 * MIB)]);
    assert_eq!(
        lines(&diff),
        [
            format!("- x {} 0", 3 * MIB),
            format!("+ x\\ 0 {}", 3 * MIB),
            format!("+ x\\y 0 {}", 3 * MIB),
        ]
    );
}

#[test]
fn names_match_without_case_but_exact_names_win() {
    // Only the case changed.
    let diff = compare(
        &[("Docs\\ÉTÉ 보고서.TXT", MIB), ("Docs\\한글\\영상", MIB)],
        &[("docs\\été 보고서.txt", MIB), ("docs\\한글\\영상", 2 * MIB)],
    );
    assert_eq!(
        lines(&diff),
        [
            format!("= docs\\ {} {}", 2 * MIB, 3 * MIB),
            format!("= docs\\한글\\ {} {}", MIB, 2 * MIB),
            format!("= docs\\한글\\영상 {} {}", MIB, 2 * MIB),
        ]
    );
    // Two names that differ only by case, in another order.
    let two = [("d\\Name", MIB), ("d\\name", 5 * MIB)];
    assert_eq!(compare(&two, &[two[1], two[0]]).len(), 1);
    // The exact one is found although the other comes first.
    assert_eq!(
        lines(&compare(&two, &two[1..])),
        [
            format!("= d\\ {} {}", 6 * MIB, 5 * MIB),
            format!("- d\\Name {MIB} 0"),
        ]
    );
    // Both survive if only one has a counterpart.
    assert_eq!(
        lines(&compare(&[("d\\NAME", MIB)], &two)),
        [
            format!("= d\\ {MIB} {}", 6 * MIB),
            format!("+ d\\name 0 {}", 5 * MIB),
        ]
    );
}

#[test]
fn names_that_are_not_valid_unicode_are_not_confused() {
    let build = |unit: u16| {
        let mut snapshot = snapshot("C:\\", &[]);
        let root = snapshot.tree.root();
        snapshot
            .tree
            .add_child(root, &node(&[0x41, unit], NodeKind::File, MIB))
            .expect("add");
        snapshot
    };
    let diff = Diff::compare(&build(0xD800), &build(0xD801)).expect("compare");
    check(&diff);
    assert_eq!(diff.len(), 3);
    let names: Vec<_> = diff.children(diff.root()).into_iter().collect();
    assert_eq!(diff.name_wide(names[0]), [0x41, 0xD800]);
}

#[test]
fn links_are_leaves_and_are_not_entered() {
    let build = |own, target| {
        let mut snapshot = snapshot("C:\\", &[]);
        let tree = &mut snapshot.tree;
        let name = wide("link");
        let mut link = node(&name, NodeKind::Dir, own);
        link.flags = NodeFlags::LINK;
        let link = tree.add_child(tree.root(), &link).expect("add");
        tree.add_child(link, &node(&wide("inside"), NodeKind::File, target))
            .expect("add");
        snapshot
    };
    let diff = Diff::compare(&build(0, MIB), &build(4096, 3 * MIB)).expect("compare");
    assert_eq!(lines(&diff), ["= link 0 4096"]);
}

#[test]
fn only_the_same_place_can_be_compared() {
    let result = |a: &str, b: &str| {
        Diff::compare(&snapshot(a, &[]), &snapshot(b, &[]))
            .map(|diff| diff.len())
            .map_err(|error| error.to_string())
    };
    assert_eq!(result("C:\\", "c:"), Ok(1));
    assert_eq!(result("D:\\Ä\\", "d:\\ä"), Ok(1));
    let error = Err("the snapshots are of different places".to_string());
    assert_eq!(result("C:\\", "D:\\"), error);
    assert_eq!(result("C:\\a", "C:\\a\\b"), error);
}

#[test]
fn joined_trees_are_compared_drive_by_drive() {
    let join = |label: &str, drives: &[(&str, u64)]| {
        let parts: Vec<Tree> = drives
            .iter()
            .map(|&(name, size)| snapshot(name, &[("f", size)]).tree)
            .collect();
        Snapshot {
            info: info(),
            tree: Tree::join(&wide(label), &parts).expect("join"),
            small: Vec::new(),
        }
    };
    let before = join("Computer", &[("C:\\", MIB), ("D:\\", 5 * MIB)]);
    let after = join("컴퓨터", &[("E:\\", 2 * MIB), ("c:", 4 * MIB)]);
    let diff = Diff::compare(&before, &after).expect("compare");
    check(&diff);
    let children = diff.children(diff.root());
    let found: Vec<(String, Presence, i64)> = children
        .iter()
        .map(|&id| {
            let entry = diff.entry(id).expect("entry");
            (lossy(&diff.name_wide(id)), entry.presence, entry.change())
        })
        .collect();
    let mib = 1i64 << 20;
    assert_eq!(
        found,
        [
            ("D:\\".to_string(), Presence::OnlyBefore, -5 * mib),
            ("c:".to_string(), Presence::Both, 3 * mib),
            ("E:\\".to_string(), Presence::OnlyAfter, 2 * mib),
        ]
    );

    let other = join("Computer", &[("F:\\", MIB)]);
    let error = |a, b| Diff::compare(a, b).map(|diff| diff.len());
    assert_eq!(error(&before, &other), Err(DiffError::DifferentRoots));
    let single = snapshot("C:\\", &[]);
    assert_eq!(error(&before, &single), Err(DiffError::DifferentRoots));
}

#[test]
fn tells_when_the_scans_are_not_alike() {
    let with = |estimated, complete| {
        let mut snapshot = snapshot("C:\\", &[]);
        snapshot.info.estimated = estimated;
        snapshot.info.complete = complete;
        snapshot
    };
    let facts = |a: &Snapshot, b: &Snapshot| {
        let diff = Diff::compare(a, b).expect("compare");
        (diff.mixed_accuracy, diff.incomplete)
    };
    let exact = with(false, true);
    assert_eq!(facts(&exact, &exact), (false, false));
    assert_eq!(facts(&with(true, true), &with(true, true)), (false, false));
    assert_eq!(facts(&with(true, true), &exact), (true, false));
    assert_eq!(facts(&exact, &with(true, false)), (true, true));
    assert_eq!(facts(&with(false, false), &exact), (false, true));
}

#[test]
fn an_unknown_entry_gives_nothing() {
    let diff = compare(&[], &[]);
    for id in [DiffId(1), DiffId(u32::MAX)] {
        assert_eq!(diff.entry(id), None);
        assert_eq!(diff.parent(id), None);
        assert!(diff.name_wide(id).is_empty());
        assert!(diff.path_components(id).is_empty());
        assert!(diff.children(id).is_empty());
    }
}

#[test]
fn very_deep_folders_do_not_recurse() {
    let build = |size| {
        let mut snapshot = snapshot("C:\\", &[]);
        let mut current = snapshot.tree.root();
        for _ in 0..3000 {
            let folder = node(&[0x61], NodeKind::Dir, 0);
            current = snapshot.tree.add_child(current, &folder).expect("add");
        }
        let file = node(&[0x62], NodeKind::File, size);
        snapshot.tree.add_child(current, &file).expect("add");
        snapshot
    };
    let diff = Diff::compare(&build(MIB), &build(2 * MIB)).expect("compare");
    check(&diff);
    assert_eq!(diff.len(), 3002);
}

/// Sizes by lower-case path; folders end in `\` and hold their own share.
type Model = BTreeMap<String, u64>;

/// What `lines` should give, sorted, computed by summing up all paths for each prefix.
fn naive(before: &Model, after: &Model) -> Vec<String> {
    // For each entry: whether it exists, and its size.
    let sizes = |model: &Model| {
        let mut sizes: BTreeMap<String, u64> = BTreeMap::new();
        for (path, &size) in model {
            for (place, _) in path.match_indices('\\') {
                *sizes.entry(path[..=place].to_string()).or_default() += size;
            }
            if !path.ends_with('\\') {
                let folder = path.rfind('\\').map_or("", |place| &path[..=place]);
                let entry = if size < SMALL_FILE {
                    format!("{folder}*")
                } else {
                    path.clone()
                };
                *sizes.entry(entry).or_default() += size;
            }
        }
        sizes
    };
    let (before, after) = (sizes(before), sizes(after));
    let mut all: Vec<&String> = before.keys().chain(after.keys()).collect();
    all.sort();
    all.dedup();
    let differs = |path: &String| before.get(path).unwrap_or(&0) != after.get(path).unwrap_or(&0);
    let mut lines: Vec<String> = all
        .iter()
        .filter(|path| {
            differs(path)
                || (path.ends_with('\\')
                    && all
                        .iter()
                        .any(|p| p.starts_with(path.as_str()) && differs(p)))
        })
        .map(|&path| {
            let (a, b) = (before.get(path), after.get(path));
            let sign = match (a, b) {
                (Some(_), None) => '-',
                (None, Some(_)) => '+',
                _ => '=',
            };
            format!("{sign} {path} {} {}", a.unwrap_or(&0), b.unwrap_or(&0))
        })
        .collect();
    lines.sort();
    lines
}

/// The model as a snapshot, in random order. With `recase`, a folder or file is written in
/// upper case at random, but the same in all of its paths.
fn build(model: &Model, rng: &mut Rng, recase: bool) -> Snapshot {
    let salt = rng.next_u64();
    let write = |path: &str| -> String {
        let mut written = String::new();
        let mut state = salt;
        for part in path.split_inclusive('\\') {
            for byte in part.trim_end_matches('\\').bytes() {
                state = Rng::new(state ^ u64::from(byte)).next_u64();
            }
            if recase && state.is_multiple_of(3) {
                written.push_str(&part.to_uppercase());
            } else {
                written.push_str(part);
            }
        }
        written
    };
    let mut entries: Vec<(u64, String, u64)> = model
        .iter()
        .map(|(path, &size)| (rng.next_u64(), write(path), size))
        .collect();
    entries.sort();
    let entries: Vec<(&str, u64)> = entries.iter().map(|(_, p, s)| (p.as_str(), *s)).collect();
    snapshot("C:\\", &entries)
}

#[test]
fn random_edits_give_what_a_naive_comparison_gives() {
    const NAMES: [&str; 7] = ["a", "b", "été", "한글", "x.txt", "ωmega", "z"];
    let seed = 0x5EED_D1FF;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    let random_path = |rng: &mut Rng, model: &Model| loop {
        // Everything is in a folder, as the root has no small files here.
        let mut path = String::from("top\\");
        for _ in 0..rng.below(4) {
            path.push_str(NAMES[rng.below(7) as usize]);
            path.push('\\');
        }
        path.push_str(NAMES[rng.below(7) as usize]);
        // No name is a file and a folder in the same snapshot.
        let clash = path
            .match_indices('\\')
            .any(|(place, _)| model.contains_key(&path[..place]))
            || model.keys().any(|p| p.starts_with(&format!("{path}\\")));
        if !clash {
            return path;
        }
    };
    let random_size = |rng: &mut Rng| match rng.below(4) {
        0 => rng.below(8) * 4096,
        1 => MIB - 4096 + rng.below(3) * 4096,
        _ => MIB + rng.below(4) * MIB,
    };
    let mut entries = 0;
    for round in 0..400 {
        let mut before = Model::new();
        for _ in 0..rng.below(40) {
            let path = random_path(&mut rng, &before);
            before.insert(path, random_size(&mut rng));
        }
        let mut after = before.clone();
        for _ in 0..rng.below(8) {
            let paths: Vec<String> = after.keys().cloned().collect();
            let chosen = paths.get(rng.below(paths.len() as u64) as usize).cloned();
            match (rng.below(5), chosen) {
                (0, Some(path)) => {
                    after.remove(&path);
                }
                (1, Some(path)) if !path.ends_with('\\') => {
                    let size = after.remove(&path).unwrap_or(0);
                    let target = random_path(&mut rng, &after);
                    after.insert(target, size);
                }
                (2, Some(path)) => {
                    after.insert(path, random_size(&mut rng));
                }
                (3, Some(path)) => {
                    // The own share of a folder that exists.
                    let end = path.rfind('\\').map_or(0, |place| place + 1);
                    after.insert(path[..end].to_string(), rng.below(3) * 4096);
                }
                _ => {
                    let path = random_path(&mut rng, &after);
                    after.insert(path, random_size(&mut rng));
                }
            }
        }
        let a = build(&before, &mut rng, false);
        let b = build(&after, &mut rng, true);
        let diff = Diff::compare(&a, &b).expect("compare");
        check(&diff);
        check_sums(&diff, &a, &b);
        entries += diff.len() - 1;
        let mut found: Vec<String> = lines(&diff).iter().map(|l| l.to_lowercase()).collect();
        found.sort();
        let context = format!("seed {seed:#x}, round {round}\n{before:?}\n{after:?}");
        assert_eq!(found, naive(&before, &after), "{context}");
    }
    assert!(entries > 2000, "too few differences: {entries}");
}

/// The change of a folder is that of its children plus that of the rest of its own share.
fn check_sums(diff: &Diff, before: &Snapshot, after: &Snapshot) {
    let rest = |snapshot: &Snapshot, path: &[Vec<u16>]| {
        let tree = &snapshot.tree;
        let mut current = tree.root();
        for name in &path[1..] {
            let key = lossy(name).to_lowercase();
            let children = tree.children(current).into_iter();
            let mut found = children
                .filter(|&id| tree.kind(id) == NodeKind::Dir)
                .filter(|&id| tree.name_lossy(id).to_lowercase() == key);
            let Some(id) = found.next() else {
                return 0;
            };
            current = id;
        }
        let small = small_files(snapshot, current).unwrap_or(0);
        i64::try_from(tree.own_allocated(current) - small).expect("small")
    };
    for id in (0..).map(DiffId).take(diff.len()) {
        let entry = diff.entry(id).expect("entry");
        if entry.kind != DiffKind::Folder {
            continue;
        }
        let path = diff.path_components(id);
        let children = diff.children(id).into_iter();
        let below: i64 = children
            .map(|child| diff.entry(child).expect("entry").change())
            .sum();
        let own = rest(after, &path) - rest(before, &path);
        assert_eq!(entry.change(), below + own, "{path:?}");
    }
}

/// `cargo test --release -p hawk-model -- --ignored --nocapture two_large`
#[test]
#[ignore = "a measurement"]
fn two_large_trees_are_compared_quickly() {
    let large = |seed| Snapshot {
        info: info(),
        tree: synth::generate(seed, 910_000),
        small: Vec::new(),
    };
    let measure = |what: &str, a: &Snapshot, b: &Snapshot| {
        let start = Instant::now();
        let diff = Diff::compare(a, b).expect("compare");
        let time = start.elapsed();
        println!(
            "{what}: {} nodes, {} entries, {time:?}",
            a.tree.len(),
            diff.len()
        );
        diff.len()
    };
    let before = large(1);
    let mut after = large(1);
    let folders: Vec<NodeId> = (0..)
        .map(NodeId)
        .take(after.tree.len())
        .filter(|&id| after.tree.kind(id) == NodeKind::Dir)
        .collect();
    for folder in folders.iter().step_by(folders.len() / 20) {
        let file = node(&[0x61], NodeKind::File, MIB);
        after.tree.add_child(*folder, &file).expect("add");
    }
    assert!(measure("few differences", &before, &after) < 1000);
    // Every folder is listed in another order.
    let mut turned = Tree::new(&before.tree.name_wide(NodeId(0)));
    let mut queue = vec![(NodeId(0), NodeId(0))];
    while let Some((from, to)) = queue.pop() {
        for id in before.tree.children(from).into_iter().rev() {
            let name = before.tree.name_wide(id);
            let kind = before.tree.kind(id);
            let copy = node(&name, kind, before.tree.own_allocated(id));
            let copy = turned.add_child(to, &copy).expect("add");
            if kind == NodeKind::Dir {
                queue.push((id, copy));
            }
        }
    }
    let turned = Snapshot {
        tree: turned,
        ..before.clone()
    };
    assert_eq!(measure("another order", &before, &turned), 1);
    measure("almost all differs", &before, &large(2));
    // One folder with everything in it.
    let flat = |step: usize| {
        let mut snapshot = snapshot("C:\\", &[]);
        let root = snapshot.tree.root();
        for number in (0..1_000_000u64).rev().step_by(step) {
            let name = wide(&format!("File {}", number.wrapping_mul(7919) % 1_000_003));
            let file = node(&name, NodeKind::File, 4096);
            snapshot.tree.add_child(root, &file).expect("add");
        }
        snapshot
    };
    assert_eq!(measure("one folder", &flat(1), &flat(2)), 500_001);
}
