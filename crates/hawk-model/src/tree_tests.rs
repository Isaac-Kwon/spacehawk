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

/// Sets every folder's totals from scratch, for trees built without propagation.
fn recompute_totals(tree: &mut Tree) {
    for index in (1..tree.nodes.len()).rev() {
        let node = &tree.nodes[index];
        let parent = tree.nodes[node.parent as usize].dir as usize;
        let (logical, allocated, files, dirs) = match tree.dirs.get(node.dir as usize) {
            Some(d) => (d.total_logical, d.total_allocated, d.files, d.dirs + 1),
            None => (node.logical, node.allocated, 1, 0),
        };
        let sum = &mut tree.dirs[parent];
        sum.total_logical += logical;
        sum.total_allocated += allocated;
        sum.files += files;
        sum.dirs += dirs;
    }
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
    recompute_totals(&mut tree);

    tree.check_invariants().expect("invariants");
    assert_eq!(tree.total_allocated(tree.root()), 7);
    assert_eq!(tree.path_components(file).len(), DEPTH + 2);
    assert_eq!(tree.path_lossy(file, '/').len(), 2 * DEPTH + 1 + 6);
    assert_eq!(tree.largest_files(5, &Filter::default()), [file]);
    assert_eq!(tree.extension_stats().len(), 1);
    assert_eq!(tree.children_by_allocated(tree.root()).len(), 1);
    drop(tree.clone());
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
