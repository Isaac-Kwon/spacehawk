use hawk_model::names::wide;
use hawk_model::synth::{self, Rng};

use super::*;
use crate::app::test_support::{add, dir, file, find, sample, sample_with_many};

fn fresh(tree: &Tree) -> TreeRows {
    TreeRows::build(tree, Sort::default(), HashSet::new())
}

/// The visible names, indented by depth.
fn shown(tree: &Tree, rows: &TreeRows) -> Vec<String> {
    rows.rows
        .iter()
        .map(|row| {
            let mark = match (row.has_children, row.expanded) {
                (false, _) => "",
                (true, false) => "+",
                (true, true) => "-",
            };
            let indent = " ".repeat(row.depth as usize);
            format!("{indent}{mark}{}", tree.name_lossy(row.id))
        })
        .collect()
}

#[test]
fn opens_and_closes_folders() {
    let tree = sample("root");
    let mut rows = fresh(&tree);
    assert_eq!(
        shown(&tree, &rows),
        ["-root", " +big", " +small", " note.txt"]
    );

    let big = find(&tree, &["big"]);
    let deep = find(&tree, &["big", "deep"]);
    let before = rows.revision();
    assert_eq!(rows.expand(&tree, big), None);
    assert_eq!(rows.expand(&tree, deep), None);
    let open = [
        "-root",
        " -big",
        "  -deep",
        "   x.bin",
        "  y.txt",
        " +small",
        " note.txt",
    ];
    assert_eq!(shown(&tree, &rows), open);
    assert!(rows.revision() > before);
    // Opening it again changes nothing.
    let revision = rows.revision();
    assert_eq!(rows.expand(&tree, big), None);
    assert_eq!(rows.revision(), revision);

    // Folders inside a closed folder open again with it.
    assert_eq!(rows.collapse(&tree, big), None);
    assert_eq!(
        shown(&tree, &rows),
        ["-root", " +big", " +small", " note.txt"]
    );
    rows.expand(&tree, big);
    assert_eq!(shown(&tree, &rows), open);
}

#[test]
fn the_selection_follows_its_row() {
    let tree = sample("root");
    let mut rows = fresh(&tree);
    let big = find(&tree, &["big"]);
    let note = find(&tree, &["note.txt"]);
    assert_eq!(rows.set_cursor(Some(note)), Some(3));
    rows.expand(&tree, big);
    assert_eq!(rows.cursor(), Some(5));
    rows.collapse(&tree, big);
    assert_eq!(rows.cursor_id(), Some(note));

    // A selection inside a folder that closes moves to the folder.
    rows.expand(&tree, big);
    rows.set_cursor(Some(find(&tree, &["big", "y.txt"])));
    rows.collapse(&tree, big);
    assert_eq!(rows.cursor_id(), Some(big));
}

#[test]
fn sorts_by_every_key_in_both_directions() {
    let mut tree = Tree::new(&wide("root"));
    let root = tree.root();
    let folder = dir(&mut tree, root, "Beta");
    file(&mut tree, folder, "1", 5);
    file(&mut tree, folder, "2", 5);
    add(&mut tree, root, "alpha", NodeKind::File, 100, 30);
    add(&mut tree, root, "Gamma", NodeKind::File, 1, 40);
    let names = |key, descending| -> Vec<String> {
        sorted_children(&tree, root, Sort { key, descending })
            .into_iter()
            .map(|id| tree.name_lossy(id))
            .collect()
    };
    assert_eq!(names(SortKey::Allocated, true), ["alpha", "Beta", "Gamma"]);
    assert_eq!(names(SortKey::Logical, false), ["Gamma", "Beta", "alpha"]);
    assert_eq!(names(SortKey::Files, true), ["Beta", "alpha", "Gamma"]);
    assert_eq!(names(SortKey::Name, false), ["alpha", "Beta", "Gamma"]);
    assert_eq!(names(SortKey::Name, true), ["Gamma", "Beta", "alpha"]);
    assert_eq!(names(SortKey::Modified, true), ["Gamma", "alpha", "Beta"]);

    let sort = Sort::default().clicked(SortKey::Name);
    assert_eq!(sort, Sort::by(SortKey::Name));
    assert!(sort.clicked(SortKey::Name).descending);
}

#[test]
fn sorting_keeps_open_folders_and_the_selection() {
    let tree = sample("root");
    let mut rows = fresh(&tree);
    let big = find(&tree, &["big"]);
    rows.expand(&tree, big);
    rows.set_cursor(Some(find(&tree, &["big", "y.txt"])));
    assert_eq!(rows.set_sort(&tree, Sort::by(SortKey::Files)), None);
    rows.set_sort(
        &tree,
        Sort {
            key: SortKey::Name,
            descending: true,
        },
    );
    assert_eq!(
        shown(&tree, &rows),
        [
            "-root",
            " +small",
            " note.txt",
            " -big",
            "  y.txt",
            "  +deep"
        ]
    );
    assert_eq!(rows.cursor(), Some(4));
}

#[test]
fn large_folders_are_requested() {
    let tree = sample_with_many("root");
    let many = find(&tree, &["many"]);
    let big = find(&tree, &["big"]);
    let mut rows = fresh(&tree);
    let request = rows.expand(&tree, many).expect("too many to sort at once");
    assert!(rows.is_loading(many));
    assert_eq!(rows.len(), 5);
    // Small folders still open meanwhile, and the request stays valid.
    assert_eq!(rows.expand(&tree, big), None);
    rows.set_cursor(Some(big));
    assert!(rows.install(&tree, request.build(&tree)));
    assert_eq!(rows.len(), 7 + INLINE_LIMIT as usize + 1);
    assert_eq!(rows.cursor_id(), Some(big));
    assert!(!rows.is_loading(many));
    // The same block does not count twice.
    assert!(!rows.install(&tree, request.build(&tree)));

    // Closing the folder makes a request worthless.
    rows.collapse(&tree, many);
    let request = rows.expand(&tree, many).expect("requested again");
    rows.collapse(&tree, many);
    assert!(!rows.install(&tree, request.build(&tree)));
    assert_eq!(rows.len(), 7);
}

#[test]
fn changes_during_a_new_order_are_not_lost() {
    let tree = sample_with_many("root");
    let big = find(&tree, &["big"]);
    let mut rows = fresh(&tree);
    let first = rows
        .set_sort(&tree, Sort::by(SortKey::Name))
        .expect("the whole tree is large");
    let second = rows.expand(&tree, big).expect("asked again");
    assert!(!rows.install(&tree, first.build(&tree)));
    assert!(rows.install(&tree, second.build(&tree)));
    assert_eq!(
        shown(&tree, &rows),
        [
            "-root",
            " -big",
            "  +deep",
            "  y.txt",
            " +many",
            " note.txt",
            " +small"
        ]
    );
}

#[test]
fn reveals_entries_in_closed_folders() {
    let tree = sample_with_many("root");
    let mut rows = fresh(&tree);
    let x = find(&tree, &["big", "deep", "x.bin"]);
    let Reveal::Visible(index) = rows.reveal(&tree, x) else {
        panic!("small folders open at once");
    };
    assert_eq!(rows.rows.get(index).map(|row| row.id), Some(x));
    assert_eq!(rows.cursor(), Some(index));

    let f7 = find(&tree, &["many", "f7"]);
    let Reveal::Requested(request) = rows.reveal(&tree, f7) else {
        panic!("a large folder is requested");
    };
    assert_eq!(rows.reveal(&tree, f7), Reveal::Waiting);
    assert!(rows.install(&tree, request.build(&tree)));
    assert!(matches!(rows.reveal(&tree, f7), Reveal::Visible(_)));
}

#[test]
fn folders_can_be_opened_again_after_a_failed_request() {
    let tree = sample_with_many("root");
    let many = find(&tree, &["many"]);
    let mut rows = fresh(&tree);
    assert!(rows.expand(&tree, many).is_some());
    rows.abandon_loading();
    assert_eq!(rows.len(), 5);
    assert!(rows.expand(&tree, many).is_some());
}

#[test]
fn keys_move_the_selection() {
    let tree = sample("root");
    let mut rows = fresh(&tree);
    let big = find(&tree, &["big"]);
    assert_eq!(rows.move_selection(Key::Down, 10), Move::To(0));
    assert_eq!(rows.move_selection(Key::End, 10), Move::To(3));
    rows.set_cursor(Some(big));
    assert_eq!(rows.move_selection(Key::Up, 10), Move::To(0));
    assert_eq!(rows.move_selection(Key::Down, 10), Move::To(2));
    assert_eq!(rows.move_selection(Key::PageDown, 10), Move::To(3));
    assert_eq!(rows.move_selection(Key::PageUp, 0), Move::To(0));
    assert_eq!(rows.move_selection(Key::Home, 10), Move::To(0));
    assert_eq!(rows.move_selection(Key::Right, 10), Move::Expand(big));
    assert_eq!(rows.move_selection(Key::Left, 10), Move::To(0));
    rows.expand(&tree, big);
    assert_eq!(rows.move_selection(Key::Right, 10), Move::To(2));
    assert_eq!(rows.move_selection(Key::Left, 10), Move::Collapse(big));
    rows.set_cursor(Some(find(&tree, &["note.txt"])));
    assert_eq!(rows.move_selection(Key::Down, 10), Move::Stay);
    assert_eq!(rows.move_selection(Key::Right, 10), Move::Stay);
    assert_eq!(rows.move_selection(Key::Left, 10), Move::To(0));
    assert_eq!(TreeRows::default().move_selection(Key::End, 3), Move::Stay);
}

#[test]
fn a_view_is_carried_to_another_tree_by_path() {
    let old = sample("root");
    // The same names under other ids, without `deep`.
    let mut new = Tree::new(&wide("root"));
    let root = new.root();
    let big = dir(&mut new, root, "big");
    file(&mut new, big, "y.txt", 5000);
    let small = dir(&mut new, root, "small");
    let z = file(&mut new, small, "z.txt", 9);

    let snapshot = |selected: &[&str]| ViewSnapshot {
        expanded: HashSet::from([
            old.root(),
            find(&old, &["big"]),
            find(&old, &["big", "deep"]),
        ]),
        selected: Some(find(&old, selected)),
        zoom: find(&old, &["big", "deep"]),
        open_blocks: Arc::new(BTreeSet::from([
            find(&old, &["big"]),
            find(&old, &["big", "deep"]),
        ])),
        sort: Sort::default(),
    };
    let view = carry_over(Some(&old), &new, &snapshot(&["big", "deep", "x.bin"]));
    assert_eq!((view.selected, view.zoom), (Some(big), big));
    assert_eq!(*view.open_blocks, BTreeSet::from([big]));
    assert_eq!(
        shown(&new, &view.rows),
        ["-root", " -big", "  y.txt", " +small"]
    );

    // A selected entry in a closed folder becomes visible.
    let view = carry_over(Some(&old), &new, &snapshot(&["small", "z.txt"]));
    assert_eq!(view.selected, Some(z));
    assert_eq!(view.rows.cursor_id(), Some(z));

    let view = carry_over(None, &new, &snapshot(&["small"]));
    assert_eq!((view.selected, view.zoom), (None, new.root()));
    assert!(view.open_blocks.is_empty());
}

#[test]
fn replaced_rows_do_not_accept_old_blocks() {
    let tree = sample_with_many("root");
    let many = find(&tree, &["many"]);
    let mut rows = fresh(&tree);
    let request = rows.expand(&tree, many).expect("large");
    let revision = rows.revision();
    rows.replace_with(fresh(&tree));
    assert!(rows.revision() > revision);
    let newer = rows.expand(&tree, many).expect("large");
    assert!(!rows.install(&tree, request.build(&tree)));
    assert!(rows.install(&tree, newer.build(&tree)));
}

#[test]
fn shares_are_relative_to_the_parent() {
    let tree = sample("root");
    assert_eq!(share_of_parent(&tree, tree.root()), 1.0);
    let y = find(&tree, &["big", "y.txt"]);
    assert!((share_of_parent(&tree, y) - 100.0 / 1100.0).abs() < 1e-12);
    let mut empty = Tree::new(&wide("root"));
    let root = empty.root();
    let zero = file(&mut empty, root, "zero", 0);
    assert_eq!(share_of_parent(&empty, zero), 0.0);
}

#[test]
fn random_changes_match_a_full_rebuild() {
    let seed = 0x5EED_0002;
    println!("seed: {seed}");
    let mut rng = Rng::new(seed);
    // Large enough that some folders are requested and others are not.
    let tree = synth::generate(seed, 12_000);
    let mut rows = fresh(&tree);
    let mut requests: Vec<BlockRequest> = Vec::new();
    for step in 0..600 {
        let visible = rows.len() as u64;
        let index = rng.below(visible) as usize;
        let id = rows.rows.get(index).expect("in range").id;
        let request = match rng.below(12) {
            0 => rows.set_sort(&tree, rows.sort().clicked(SortKey::Name)),
            1 => match rows.reveal(&tree, NodeId(rng.below(tree.len() as u64) as u32)) {
                Reveal::Requested(request) => Some(request),
                Reveal::Visible(_) | Reveal::Waiting => None,
            },
            // `build` always opens the root, so it stays open here too.
            2..5 if id != tree.root() => rows.collapse(&tree, id),
            _ => rows.expand(&tree, id),
        };
        requests.extend(request);
        // Answers arrive late, and some of them are out of date.
        if rng.below(3) == 0 {
            for request in requests.drain(..) {
                rows.install(&tree, request.build(&tree));
            }
            let full = TreeRows::build(&tree, rows.sort(), rows.expanded.clone());
            assert_eq!(rows.rows, full.rows, "seed {seed}, step {step}");
            assert!(rows.loading.is_empty(), "seed {seed}, step {step}");
        }
    }
}
