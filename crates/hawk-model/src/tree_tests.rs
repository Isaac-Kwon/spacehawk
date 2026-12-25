use super::*;
use crate::names::wide;
use crate::synth::Rng;

fn entry(name: &[u16], kind: NodeKind, logical: u64, allocated: u64) -> NewNode<'_> {
    NewNode {
        name,
        kind,
        flags: NodeFlags::default(),
        logical,
        allocated,
        modified: 0,
        created: 0,
        attributes: 0,
    }
}

fn add(tree: &mut Tree, parent: NodeId, name: &str, kind: NodeKind, size: u64) -> NodeId {
    tree.add_child(parent, &entry(&wide(name), kind, size, size))
        .expect("add")
}

/// A random tree in which every field of every node, also of the root, is random.
fn random_tree(rng: &mut Rng, root_name: &str, nodes: u64) -> Tree {
    let mut tree = Tree::new(&wide(root_name));
    let root = tree.root();
    tree.set_flags(root, NodeFlags(rng.below(256) as u16));
    tree.set_info(root, 1 + rng.below(99), 1 + rng.below(99), 1);
    let mut folders = vec![root];
    for number in 0..nodes {
        let parent = folders[rng.below(folders.len() as u64) as usize];
        let mut name = wide(&format!("n{number}"));
        // Lone surrogates must survive copying.
        name.push(rng.below(0x1_0000) as u16);
        let kind = if rng.below(3) == 0 {
            NodeKind::Dir
        } else {
            NodeKind::File
        };
        let node = NewNode {
            name: &name,
            kind,
            flags: NodeFlags(rng.below(256) as u16),
            logical: rng.below(1 << 30),
            allocated: rng.below(1 << 30),
            modified: rng.next_u64(),
            created: rng.next_u64(),
            attributes: rng.below(1 << 32) as u32,
        };
        let id = tree.add_child(parent, &node).expect("add");
        if kind == NodeKind::Dir {
            folders.push(id);
        }
    }
    tree
}

/// Everything stored about one node except its links, with its depth.
#[derive(Debug, Clone, PartialEq)]
struct Record {
    depth: usize,
    name: Vec<u16>,
    kind: NodeKind,
    flags: NodeFlags,
    sizes: (u64, u64),
    times: (u64, u64),
    attributes: u32,
}

/// The subtree in depth-first order; describes it completely, without node ids.
fn outline(tree: &Tree, from: NodeId, depth: usize) -> Vec<Record> {
    let mut records = Vec::new();
    let mut stack = vec![(from, depth)];
    while let Some((id, depth)) = stack.pop() {
        records.push(Record {
            depth,
            name: tree.name_wide(id),
            kind: tree.kind(id),
            flags: tree.flags(id),
            sizes: (tree.own_logical(id), tree.own_allocated(id)),
            times: (tree.modified(id), tree.created(id)),
            attributes: tree.attributes(id),
        });
        stack.extend(tree.children(id).into_iter().rev().map(|c| (c, depth + 1)));
    }
    records
}

#[test]
fn nodes_are_small() {
    assert!(size_of::<Node>() <= 64, "{}", size_of::<Node>());
    assert!(size_of::<Dir>() <= 32, "{}", size_of::<Dir>());
}

#[test]
fn totals_are_updated_on_every_add() {
    let mut tree = Tree::new(&wide("C:\\"));
    let root = tree.root();
    let a = add(&mut tree, root, "a", NodeKind::Dir, 1);
    let b = add(&mut tree, a, "b", NodeKind::Dir, 0);
    assert_eq!((tree.total_allocated(root), tree.dir_count(root)), (1, 2));
    let file = add(&mut tree, b, "f", NodeKind::File, 100);
    add(&mut tree, a, "g", NodeKind::File, 10);
    assert_eq!(tree.total_logical(root), 111);
    assert_eq!(tree.total_allocated(a), 111);
    assert_eq!(tree.total_allocated(b), 100);
    assert_eq!((tree.own_allocated(a), tree.own_logical(a)), (1, 1));
    assert_eq!((tree.file_count(root), tree.dir_count(a)), (2, 1));
    assert_eq!(tree.file_count(file), 0);
    assert_eq!(tree.parent(file), Some(b));
    assert_eq!(tree.parent(root), None);
    assert_eq!(tree.kind(b), NodeKind::Dir);
    assert_eq!(tree.kind(file), NodeKind::File);
    assert_eq!(tree.path_lossy(file, '\\'), "C:\\a\\b\\f");
    assert_eq!(
        tree.path_components(b),
        [wide("C:\\"), wide("a"), wide("b")]
    );
    tree.set_flags(file, NodeFlags::SPARSE);
    tree.set_flags(file, NodeFlags::ESTIMATED);
    assert!(
        tree.flags(file)
            .contains(NodeFlags::SPARSE.union(NodeFlags::ESTIMATED))
    );
    assert!(!tree.flags(file).contains(NodeFlags::LINK));
    assert!(tree.memory_bytes() > 0 && !tree.is_empty());
    tree.check_invariants().expect("invariants");
}

#[test]
fn ill_formed_names_are_kept_exactly() {
    let mut tree = Tree::new(&[0xD800]);
    let root = tree.root();
    let name = [0x61, 0xDC00, 0xD83D, 0xDE00, 0xD800];
    let id = tree
        .add_child(root, &entry(&name, NodeKind::File, 0, 0))
        .expect("add");
    assert_eq!(tree.name_wide(id), name);
    assert_eq!(tree.name_wide(root), [0xD800]);
    assert_eq!(tree.name_lossy(id), "a\u{FFFD}\u{1F600}\u{FFFD}");
}

#[test]
fn children_are_ordered_by_size_then_name() {
    let mut tree = Tree::new(&wide("r"));
    let root = tree.root();
    let small = add(&mut tree, root, "small", NodeKind::File, 1);
    let zeta = add(&mut tree, root, "zeta", NodeKind::File, 50);
    let folder = add(&mut tree, root, "folder", NodeKind::Dir, 0);
    let alpha = add(&mut tree, root, "alpha", NodeKind::File, 50);
    add(&mut tree, folder, "inner", NodeKind::File, 99);
    assert_eq!(tree.children(root), [small, zeta, folder, alpha]);
    assert_eq!(
        tree.children_by_allocated(root),
        [folder, alpha, zeta, small]
    );
    assert!(tree.children(small).is_empty());
}

#[test]
fn random_trees_match_a_direct_count() {
    for seed in [1_u64, 2, 0xDEAD_BEEF] {
        println!("seed: {seed}");
        let mut rng = Rng::new(seed);
        let mut tree = Tree::new(&wide("r"));
        let mut folders = vec![tree.root()];
        // (node, allocated) of everything added.
        let mut added = Vec::new();
        for _ in 0..2000 {
            let parent = folders[rng.below(folders.len() as u64) as usize];
            let is_dir = rng.below(4) == 0;
            let kind = if is_dir {
                NodeKind::Dir
            } else {
                NodeKind::File
            };
            let size = rng.below(1 << 20);
            let id = add(&mut tree, parent, "n", kind, size);
            if is_dir {
                folders.push(id);
            }
            added.push((id, size));
        }
        tree.check_invariants()
            .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
        for &folder in folders.iter().take(20) {
            let below = added.iter().filter(|(id, _)| {
                let mut up = tree.parent(*id);
                while up.is_some_and(|p| p != folder) {
                    up = up.and_then(|p| tree.parent(p));
                }
                up.is_some()
            });
            let sum: u64 = below.map(|(_, size)| size).sum();
            assert_eq!(
                tree.total_allocated(folder),
                tree.own_allocated(folder) + sum,
                "seed {seed}"
            );
        }
    }
}

#[test]
fn invariant_check_detects_damage() {
    let mut tree = Tree::new(&wide("r"));
    let root = tree.root();
    let dir = add(&mut tree, root, "d", NodeKind::Dir, 0);
    add(&mut tree, dir, "f", NodeKind::File, 5);

    let mut wrong_total = tree.clone();
    wrong_total.dirs[0].total_allocated += 1;
    assert!(wrong_total.check_invariants().is_err());

    let mut cycle = tree.clone();
    cycle.nodes[1].parent = 2;
    assert!(cycle.check_invariants().is_err());

    let mut unlinked = tree.clone();
    unlinked.dirs[1].first_child = NONE;
    assert!(unlinked.check_invariants().is_err());
}

#[test]
fn deep_trees_can_be_built_with_add_child() {
    let mut tree = Tree::new(&wide("r"));
    let mut parent = tree.root();
    for _ in 0..10_000 {
        parent = add(&mut tree, parent, "d", NodeKind::Dir, 1);
    }
    assert_eq!(tree.total_allocated(tree.root()), 10_000);
    assert_eq!(tree.dir_count(tree.root()), 10_000);
    tree.check_invariants().expect("invariants");
}

/// Building this depth through `add_child` costs billions of ancestor updates in a
/// debug build, so the totals are computed once at the end instead. What is tested is
/// that nothing which walks the tree recurses.
#[test]
fn a_100_000_deep_chain_does_not_overflow_the_stack() {
    const DEPTH: usize = 100_000;
    let mut tree = Tree::new(&wide("r"));
    let mut parent = tree.root();
    let name = wide("d");
    for _ in 0..DEPTH {
        parent = tree
            .link_child(parent, &entry(&name, NodeKind::Dir, 0, 0))
            .expect("link");
    }
    let file = tree
        .link_child(parent, &entry(&wide("f.bin"), NodeKind::File, 7, 7))
        .expect("link");
    tree.sum_totals();

    tree.check_invariants().expect("invariants");
    assert_eq!(tree.total_allocated(tree.root()), 7);
    assert_eq!(tree.path_components(file).len(), DEPTH + 2);
    assert_eq!(tree.path_lossy(file, '/').len(), 2 * DEPTH + 1 + 6);
    assert_eq!(tree.largest_files(5, &Filter::default()), [file]);
    assert_eq!(tree.extension_stats().len(), 1);
    assert_eq!(tree.children_by_allocated(tree.root()).len(), 1);
    drop(tree.clone());

    assert_eq!(tree.path_wide(file).len(), 2 * DEPTH + 1 + 6);
    let names = tree.path_components(file);
    assert_eq!(tree.find_wide(&names[1..]), Some(file));
    let joined = Tree::join(&wide("all"), &[tree.clone(), tree.clone()]).expect("join");
    joined.check_invariants().expect("joined");
    assert_eq!(joined.total_allocated(joined.root()), 14);
    let (replaced, _) = joined
        .with_subtree(NodeId(1), Some(&tree))
        .expect("replace");
    replaced.check_invariants().expect("replaced");
    assert_eq!(replaced.len(), joined.len());
}

#[test]
fn reports_errors() {
    let mut tree = Tree::new(&wide("r"));
    let root = tree.root();
    let file = add(&mut tree, root, "f", NodeKind::File, 1);
    let name = wide("x");
    let node = entry(&name, NodeKind::File, 1, 1);

    assert_eq!(tree.add_child(file, &node), Err(ModelError::NotADirectory));
    assert_eq!(tree.add_child(NodeId(99), &node), Err(ModelError::BadNode));
    assert_eq!(
        tree.add_child(NodeId(u32::MAX), &node),
        Err(ModelError::BadNode)
    );
    // Too many units, and few enough units but too many bytes.
    for long in [vec![0x61; 70_000], vec![0xD55C; 30_000]] {
        assert_eq!(
            tree.add_child(root, &entry(&long, NodeKind::Dir, 1, 1)),
            Err(ModelError::NameTooLong)
        );
    }
    let longest = vec![0x61; usize::from(u16::MAX)];
    let id = tree
        .add_child(root, &entry(&longest, NodeKind::File, 0, 0))
        .expect("longest name");
    assert_eq!(tree.name_wide(id), longest);
    assert_eq!((tree.len(), tree.total_allocated(root)), (3, 1));
    tree.check_invariants().expect("invariants");

    let missing = NodeId(1000);
    assert_eq!(tree.name_lossy(missing), "");
    assert_eq!(tree.total_allocated(missing), 0);
    assert_eq!(tree.parent(missing), None);
    assert!(tree.children(missing).is_empty());
    assert!(tree.path_components(missing).is_empty());
    tree.set_flags(missing, NodeFlags::LINK);
    assert_eq!(ModelError::BadNode.to_string(), "no such node");
}

#[test]
fn replacing_and_removing_random_subtrees() {
    for seed in 1_u64..=60 {
        println!("seed: {seed}");
        let mut rng = Rng::new(seed);
        let old = random_tree(&mut rng, "old", 200);
        let new = random_tree(&mut rng, "new", 50);
        let before = outline(&old, old.root(), 0);
        for _ in 0..10 {
            let at = NodeId(1 + rng.below(200) as u32);
            let depth = old.ancestors(at).len() - 1;
            let removed = outline(&old, at, depth);
            let start = before
                .windows(removed.len())
                .position(|window| window == removed)
                .expect("the subtree is part of the tree");

            for insert in [false, true] {
                let mut expected = before.clone();
                let mut inserted = Vec::new();
                if insert {
                    inserted = outline(&new, new.root(), depth);
                    inserted[0].name = old.name_wide(at);
                }
                let _ = expected.splice(start..start + removed.len(), inserted);

                let (tree, id) = old
                    .with_subtree(at, insert.then_some(&new))
                    .expect("with_subtree");
                tree.check_invariants()
                    .unwrap_or_else(|error| panic!("seed {seed}, {at:?}: {error}"));
                assert_eq!(outline(&tree, tree.root(), 0), expected, "seed {seed}");
                assert_eq!(id.is_some(), insert);
                if let Some(id) = id {
                    assert_eq!(tree.path_components(id), old.path_components(at));
                    assert_eq!(
                        tree.total_allocated(id),
                        new.total_allocated(new.root()),
                        "seed {seed}"
                    );
                }
            }
        }
    }
}

#[test]
fn replacing_the_root_keeps_its_name_and_known_facts() {
    let mut old = Tree::new(&wide("C:\\"));
    let root = old.root();
    old.set_info(root, 1, 2, 3);
    old.set_flags(root, NodeFlags::UNREADABLE);
    add(&mut old, root, "gone", NodeKind::File, 5);
    let mut new = Tree::new(&wide("other"));
    new.set_info(root, 10, 0, 0);
    add(&mut new, root, "here", NodeKind::File, 7);

    let (tree, id) = old.with_subtree(root, Some(&new)).expect("replace");
    tree.check_invariants().expect("invariants");
    assert_eq!(id, Some(root));
    assert_eq!(tree.name_lossy(root), "C:\\");
    assert_eq!(tree.total_allocated(root), 7);
    assert_eq!(
        (
            tree.modified(root),
            tree.created(root),
            tree.attributes(root)
        ),
        (10, 2, 3)
    );
    // A folder that could be read this time is no longer marked.
    assert_eq!(tree.flags(root), NodeFlags::default());

    assert_eq!(
        old.with_subtree(root, None).map(|_| ()),
        Err(ModelError::BadNode)
    );
    assert_eq!(
        old.with_subtree(NodeId(50), None).map(|_| ()),
        Err(ModelError::BadNode)
    );
}

#[test]
fn joining_random_trees() {
    for seed in 1_u64..=30 {
        println!("seed: {seed}");
        let mut rng = Rng::new(seed);
        let parts: Vec<Tree> = (0..rng.below(5))
            .map(|number| {
                let nodes = rng.below(100);
                random_tree(&mut rng, &format!("{number}:\\"), nodes)
            })
            .collect();
        let joined = Tree::join(&wide("all"), &parts).expect("join");
        joined
            .check_invariants()
            .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
        assert!(joined.is_joined());
        let roots = joined.children(joined.root());
        assert_eq!(roots.len(), parts.len(), "seed {seed}");
        for (&root, part) in roots.iter().zip(&parts) {
            assert_eq!(
                outline(&joined, root, 0),
                outline(part, part.root(), 0),
                "seed {seed}"
            );
        }

        // Joining a joined tree again adds no second synthetic level.
        let again = Tree::join(&wide("all"), std::slice::from_ref(&joined)).expect("join");
        again
            .check_invariants()
            .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
        assert_eq!(
            outline(&again, again.root(), 0),
            outline(&joined, joined.root(), 0),
            "seed {seed}"
        );
    }
}

#[test]
fn joined_trees_have_the_paths_of_their_parts() {
    let mut c = Tree::new(&wide("C:\\"));
    let c_root = c.root();
    let a = add(&mut c, c_root, "a", NodeKind::Dir, 0);
    let file = add(&mut c, a, "f", NodeKind::File, 3);
    let mut d = Tree::new(&wide("D:\\data"));
    let d_root = d.root();
    add(&mut d, d_root, "g", NodeKind::File, 4);
    assert_eq!(c.path_wide(file), wide("C:\\a\\f"));
    assert_eq!(c.path_wide(c_root), wide("C:\\"));
    assert_eq!(c.ancestors(file), [c_root, a, file]);
    assert!(!c.is_joined());

    let joined = Tree::join(&wide("both"), &[c.clone(), d]).expect("join");
    let g = joined.find_wide(&[wide("D:\\data"), wide("g")]).expect("g");
    assert_eq!(joined.path_wide(g), wide("D:\\data\\g"));
    assert_eq!(joined.path_lossy(g, '\\'), "D:\\data\\g");
    assert_eq!(joined.ancestors(g).len(), 3);
    assert!(joined.path_wide(joined.root()).is_empty());
    assert_eq!(joined.path_lossy(joined.root(), '\\'), "both");
    assert_eq!(joined.total_allocated(joined.root()), 7);
    assert_eq!(joined.find_wide(&[]), Some(joined.root()));
    assert_eq!(joined.find_wide(&[wide("C:\\"), wide("b")]), None);

    // Rescanning one drive keeps the tree joined and its name in place.
    let drive = joined.find_wide(&[wide("C:\\")]).expect("C:");
    let (tree, id) = joined
        .with_subtree(drive, Some(&Tree::new(&wide("ignored"))))
        .expect("replace");
    tree.check_invariants().expect("invariants");
    assert!(tree.is_joined());
    assert_eq!(id.map(|id| tree.path_wide(id)), Some(wide("C:\\")));
    assert_eq!(tree.total_allocated(tree.root()), 4);
    // Whole paths would end up in the middle of other paths.
    assert_eq!(
        c.with_subtree(a, Some(&joined)).map(|_| ()),
        Err(ModelError::BadNode)
    );
}

#[test]
fn find_wide_is_the_inverse_of_path_components() {
    let seed = 77;
    println!("seed: {seed}");
    let tree = random_tree(&mut Rng::new(seed), "r", 500);
    for index in 0..tree.len() as u32 {
        let names = tree.path_components(NodeId(index));
        assert_eq!(tree.find_wide(&names[1..]), Some(NodeId(index)));
    }
}
