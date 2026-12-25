use std::path::PathBuf;
use std::time::{Duration, Instant};

use hawk_actions::{Outcome, Target};
use hawk_model::names::wide;

use super::*;
use crate::app::i18n::Lang;
use crate::app::input::ScanTarget;
use crate::app::rows::carry_over;
use crate::app::settings::Settings;
use crate::app::state::{Derived, Dialog, Receipt, ScanOutput};
use crate::app::test_support::{dir, file, find, sample};
use crate::app::worker::without_deleted;

const ROOT: &str = r"C:\spacehawk-test-data";

/// Handles an action and does what a worker would do for the effects that only compute.
/// Returns the other effects.
fn act(state: &mut AppState, action: Action) -> Vec<Effect> {
    let mut left = Vec::new();
    let mut effects = state.handle(action);
    while let Some(effect) = effects.pop() {
        let answer = match effect {
            Effect::Adopt {
                ticket,
                old,
                new,
                view,
                ..
            } => Action::Adopted {
                ticket,
                view: Box::new(carry_over(old.as_deref(), &new, &view)),
                derived: Derived {
                    large_files: Arc::default(),
                    extensions: Arc::default(),
                    kinds: Arc::default(),
                },
            },
            Effect::BuildRows {
                tree_revision,
                tree,
                request,
            } => Action::RowsBuilt {
                tree_revision,
                block: request.build(&tree),
            },
            Effect::PlanDelete {
                latest,
                tree_revision,
                tree,
                nodes,
                how,
            } => {
                let targets = nodes
                    .iter()
                    .map(|&id| Target::from_tree(&tree, id))
                    .collect();
                Action::DeletePlanned {
                    latest,
                    tree_revision,
                    nodes,
                    plan: hawk_actions::plan(targets, how),
                }
            }
            other => {
                left.push(other);
                continue;
            }
        };
        effects.extend(state.handle(answer));
    }
    left
}

fn basket(state: &mut AppState, action: BasketAction) -> Vec<Effect> {
    act(state, Action::Basket(action))
}

/// Starts a scan and returns its number.
fn start(state: &mut AppState, action: Action) -> u64 {
    act(state, action)
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Scan { generation, .. } => Some(generation),
            _ => None,
        })
        .expect("a scan starts")
}

fn scan(path: &str) -> Action {
    Action::Scan(ScanTarget::Folder(PathBuf::from(path)))
}

fn partial(state: &mut AppState, generation: u64, tree: Tree) {
    let action = Action::PartialTree {
        generation,
        tree: Arc::new(tree),
        receipt: Receipt::take(&Arc::default()).expect("free"),
    };
    act(state, action);
}

fn finish(state: &mut AppState, generation: u64, tree: Arc<Tree>) {
    let action = Action::ScanFinished {
        generation,
        output: ScanOutput {
            tree,
            parts: Vec::new(),
            cancelled: false,
        },
    };
    act(state, action);
    assert!(!state.is_busy());
}

fn refresh(state: &mut AppState, tree: Arc<Tree>) {
    let generation = start(state, Action::RefreshAll);
    finish(state, generation, tree);
}

fn scanned(tree: Tree) -> AppState {
    let (mut state, _) = AppState::new(Settings::default(), Lang::En);
    let generation = start(&mut state, scan(&tree.name_lossy(tree.root())));
    finish(&mut state, generation, Arc::new(tree));
    state
}

fn tree_of(state: &AppState) -> Arc<Tree> {
    state.tree.clone().expect("a tree")
}

/// Selects an entry and adds it. Returns the notice.
fn add(state: &mut AppState, names: &[&str]) -> Text {
    let id = find(&tree_of(state), names);
    act(state, Action::Select(id, Origin::Elsewhere));
    assert!(basket(state, BasketAction::AddSelected).is_empty());
    state.notice.take().expect("a notice").text
}

/// The last names of the items, after checking that the basket fits the tree.
fn names(state: &AppState) -> Vec<String> {
    let basket = &state.basket;
    let sum: u64 = basket.items.iter().map(|item| item.allocated).sum();
    assert_eq!(basket.allocated, sum);
    if let Some(index) = basket.selected {
        assert!(index < basket.items.len());
    }
    if basket.items.is_empty() {
        return Vec::new();
    }
    let tree = tree_of(state);
    basket
        .items
        .iter()
        .map(|item| {
            assert_eq!(tree.path_components(item.id), item.names);
            assert_eq!(tree.total_allocated(item.id), item.allocated);
            tree.name_lossy(item.id)
        })
        .collect()
}

#[test]
fn items_are_added_once_and_never_inside_each_other() {
    let mut state = scanned(sample(ROOT));
    assert!(basket(&mut state, BasketAction::AddSelected).is_empty());
    assert!(names(&state).is_empty() && state.notice.is_none());

    assert_eq!(add(&mut state, &["big", "y.txt"]), Text::BasketAdded);
    assert_eq!(add(&mut state, &["note.txt"]), Text::BasketAdded);
    assert_eq!(add(&mut state, &["note.txt"]), Text::BasketHasIt);
    let deep = find(&tree_of(&state), &["big", "deep"]);
    act(&mut state, Action::Select(deep, Origin::Elsewhere));
    basket(&mut state, BasketAction::AddSelected);
    let notice = state.notice.clone().expect("a notice");
    assert_eq!(notice.values, ["3", "1.0 KiB"]);
    assert!(!notice.is_error);
    assert_eq!(names(&state), ["y.txt", "note.txt", "deep"]);

    // The folder takes the place of what it holds, the marked item included.
    basket(&mut state, BasketAction::Select(0));
    assert_eq!(add(&mut state, &["big"]), Text::BasketAdded);
    assert_eq!(names(&state), ["note.txt", "big"]);
    assert_eq!(state.basket.selected, Some(1));
    let inside = add(&mut state, &["big", "deep", "x.bin"]);
    assert_eq!(inside, Text::BasketHasIt);
    assert_eq!(names(&state), ["note.txt", "big"]);
    assert_eq!(state.basket.allocated, 1110);
}

#[test]
fn roots_do_not_go_into_the_basket() {
    let mut state = scanned(sample(ROOT));
    assert_eq!(add(&mut state, &[]), Text::CannotDeleteRoot);

    let parts = [sample(r"C:\"), sample(r"D:\")];
    let joined = Tree::join(&wide("This PC"), &parts).expect("a joined tree");
    let mut state = scanned(joined);
    assert_eq!(add(&mut state, &[]), Text::CannotDeleteRoot);
    assert_eq!(add(&mut state, &[r"D:\"]), Text::CannotDeleteRoot);
    assert!(names(&state).is_empty());
    assert_eq!(add(&mut state, &[r"D:\", "big"]), Text::BasketAdded);
    assert_eq!(names(&state), ["big"]);
}

#[test]
fn a_full_basket_takes_only_what_makes_room() {
    let mut tree = sample(ROOT);
    let top = tree.root();
    let many = dir(&mut tree, top, "many");
    for number in 0..BASKET_LIMIT {
        file(&mut tree, many, &format!("f{number}"), u64::MAX / 4);
    }
    let mut state = scanned(tree);
    for id in tree_of(&state).children(many) {
        state.handle(Action::Select(id, Origin::Elsewhere));
        state.handle(Action::Basket(BasketAction::AddSelected));
    }
    assert_eq!(state.basket.items.len(), BASKET_LIMIT);
    assert_eq!(state.basket.allocated, u64::MAX);
    assert_eq!(add(&mut state, &["note.txt"]), Text::BasketFull);
    assert_eq!(state.basket.items.len(), BASKET_LIMIT);
    assert_eq!(add(&mut state, &["many"]), Text::BasketAdded);
    assert_eq!(names(&state), ["many"]);
}

#[test]
fn the_marked_row_is_selected_and_can_be_taken_out() {
    let mut state = scanned(sample(ROOT));
    for name in ["big", "small", "note.txt"] {
        add(&mut state, &[name]);
    }
    basket(&mut state, BasketAction::RemoveSelected);
    assert_eq!(state.basket.items.len(), 3, "nothing is marked yet");

    basket(&mut state, BasketAction::Select(1));
    basket(&mut state, BasketAction::Select(3));
    assert_eq!(state.basket.selected, Some(1));
    assert_eq!(state.selected, Some(find(&tree_of(&state), &["small"])));

    basket(&mut state, BasketAction::RemoveSelected);
    assert_eq!(names(&state), ["big", "note.txt"]);
    assert_eq!(state.basket.selected, Some(1));
    basket(&mut state, BasketAction::RemoveSelected);
    assert_eq!(
        (names(&state), state.basket.selected),
        (vec!["big".to_string()], Some(0))
    );
    basket(&mut state, BasketAction::RemoveSelected);
    assert_eq!((state.basket.allocated, state.basket.selected), (0, None));

    add(&mut state, &["big"]);
    basket(&mut state, BasketAction::Clear);
    assert!(names(&state).is_empty());
}

#[test]
fn items_grow_while_the_scan_goes_on() {
    let (mut state, _) = AppState::new(Settings::default(), Lang::En);
    let generation = start(&mut state, scan(ROOT));
    let mut tree = sample(ROOT);
    partial(&mut state, generation, tree.clone());
    assert_eq!(add(&mut state, &["small"]), Text::BasketAdded);
    assert_eq!(state.basket.allocated, 50);

    let small = find(&tree, &["small"]);
    file(&mut tree, small, "new.txt", 5);
    partial(&mut state, generation, tree.clone());
    assert!(state.is_busy());
    assert_eq!(names(&state), ["small"]);
    assert_eq!(state.basket.allocated, 55);
    // Deleting has to wait for the end of the scan.
    assert!(basket(&mut state, BasketAction::Delete(How::Recycle)).is_empty());
    assert!(state.dialog.is_none());

    finish(&mut state, generation, Arc::new(tree));
    assert_eq!(names(&state), ["small"]);
    start(&mut state, scan(r"C:\other"));
    assert!(names(&state).is_empty(), "another target");
}

#[test]
fn items_are_found_again_in_a_new_tree() {
    let mut state = scanned(sample(ROOT));
    for path in [
        &["note.txt"][..],
        &["big", "deep", "x.bin"],
        &["big", "y.txt"],
        &["small"],
    ] {
        add(&mut state, path);
    }
    basket(&mut state, BasketAction::Select(2));

    // Everything has another id, and two items are gone.
    let mut tree = Tree::new(&wide(ROOT));
    let top = tree.root();
    file(&mut tree, top, "x.bin", 1);
    let small = dir(&mut tree, top, "small");
    file(&mut tree, small, "y.txt", 2);
    let big = dir(&mut tree, top, "big");
    file(&mut tree, big, "z.txt", 3);
    file(&mut tree, big, "y.txt", 4);
    let generation = start(&mut state, Action::RefreshAll);
    assert_eq!(state.basket.items.len(), 4, "the old results stay");
    finish(&mut state, generation, Arc::new(tree.clone()));
    assert_eq!(names(&state), ["y.txt", "small"]);
    assert_eq!(state.basket.items[0].allocated, 4);
    assert_eq!(state.basket.selected, Some(0));

    // The marked item is gone, so nothing is marked.
    let y = find(&tree, &["big", "y.txt"]);
    let (tree, _) = tree.with_subtree(y, None).expect("remove");
    refresh(&mut state, Arc::new(tree));
    assert_eq!(names(&state), ["small"]);
    assert_eq!(state.basket.selected, None);
}

#[test]
fn another_entry_that_took_the_name_is_not_in_the_basket() {
    let mut before = Tree::new(&wide(ROOT));
    let top = before.root();
    file(&mut before, top, "x", 1);
    file(&mut before, top, "y", 1);
    let mut state = scanned(before);
    add(&mut state, &["x"]);
    add(&mut state, &["y"]);

    let mut after = Tree::new(&wide(ROOT));
    let top = after.root();
    let folder = dir(&mut after, top, "x");
    file(&mut after, folder, "thesis.docx", 1);
    file(&mut after, top, "y", 1);
    refresh(&mut state, Arc::new(after));
    assert_eq!(names(&state), ["y"]);
}

#[test]
fn a_changed_creation_time_means_another_entry() {
    let mut tree = Tree::new(&wide(ROOT));
    let top = tree.root();
    let id = crate::app::test_support::add(&mut tree, top, "x", NodeKind::File, 1, 100);
    let mut item = BasketItem::new(&tree, id, tree.path_components(id));
    assert!(item.is_same(&tree, id));
    item.created = 0;
    assert!(item.is_same(&tree, id), "unknown");
    item.created = 900;
    assert!(!item.is_same(&tree, id));
}

#[test]
fn a_tree_with_another_root_has_none_of_the_items() {
    let tree = sample(ROOT);
    let id = find(&tree, &["big", "deep"]);
    let items = [BasketItem::new(&tree, id, tree.path_components(id))];
    assert_eq!(find_items(&tree, &items), [Some(id)]);
    assert_eq!(find_items(&sample(r"D:\"), &items), [None]);
}

#[test]
fn everything_in_the_basket_is_asked_about_and_deleted_at_once() {
    let mut state = scanned(sample(ROOT));
    assert!(basket(&mut state, BasketAction::Delete(How::Permanent)).is_empty());
    assert!(state.dialog.is_none(), "an empty basket");
    for path in [&["small"][..], &["big", "deep"], &["note.txt"]] {
        add(&mut state, path);
    }
    let tree = tree_of(&state);
    let ids: Vec<NodeId> = state.basket.items.iter().map(|item| item.id).collect();
    let paths: Vec<Vec<u16>> = ids.iter().map(|&id| tree.path_wide(id)).collect();
    basket(&mut state, BasketAction::Select(2));

    assert!(basket(&mut state, BasketAction::Delete(How::Recycle)).is_empty());
    let asked = |state: &AppState| -> Vec<Vec<u16>> {
        let Some(Dialog::ConfirmRecycle(request)) = &state.dialog else {
            panic!("the dialog for the Recycle Bin");
        };
        // The sample has no times, so the plan refuses the items but still lists them.
        assert!(request.plan.accepted.is_empty());
        let refused = request.plan.refused.iter();
        refused.map(|(target, _)| target.path.clone()).collect()
    };
    assert_eq!(asked(&state), paths);
    // An open question stays as it was asked.
    basket(&mut state, BasketAction::RemoveSelected);
    assert_eq!(asked(&state), paths);
    act(&mut state, Action::CloseDialog);

    // What was deleted leaves the basket by itself; what could not be deleted stays.
    add(&mut state, &["note.txt"]);
    basket(&mut state, BasketAction::Select(2));
    let outcomes: Vec<Outcome> = paths
        .iter()
        .take(2)
        .map(|path| Outcome::Deleted { path: path.clone() })
        .collect();
    let smaller = without_deleted(&tree, &ids, &outcomes).expect("a smaller tree");
    refresh(&mut state, smaller);
    assert_eq!(names(&state), ["note.txt"]);
    assert_eq!(state.basket.selected, Some(0));
}

/// Run with `--release -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn cost_of_a_full_basket() {
    let build = |extra: &str| {
        let mut tree = Tree::new(&wide(ROOT));
        let top = tree.root();
        file(&mut tree, top, extra, 1);
        let huge = dir(&mut tree, top, "huge");
        for number in 0..200_000 {
            file(&mut tree, huge, &format!("a file with a name {number}"), 1);
        }
        (tree, huge)
    };
    let (mut old, huge) = build("a");
    let ids = old.children(huge);
    let mut state = scanned(old.clone());
    for id in ids.into_iter().rev().take(BASKET_LIMIT) {
        state.handle(Action::Select(id, Origin::Elsewhere));
        state.handle(Action::Basket(BasketAction::AddSelected));
    }
    assert_eq!(state.basket.items.len(), BASKET_LIMIT);
    let mut time = |tree: Tree| -> Duration {
        state.tree = Some(Arc::new(tree));
        let start = Instant::now();
        state.basket_tree_changed();
        let elapsed = start.elapsed();
        assert_eq!(state.basket.items.len(), BASKET_LIMIT);
        elapsed
    };
    file(&mut old, huge, "new", 1);
    println!("same ids: {:?}", time(old));
    // One entry more in front moves every id.
    let mut moved = Tree::new(&wide(ROOT));
    let top = moved.root();
    file(&mut moved, top, "b", 1);
    let (rest, _) = build("a");
    let at = dir(&mut moved, top, "huge");
    file(&mut moved, at, "first", 1);
    for id in rest.children(huge) {
        file(&mut moved, at, &rest.name_lossy(id), 1);
    }
    println!("other ids: {:?}", time(moved));
}
