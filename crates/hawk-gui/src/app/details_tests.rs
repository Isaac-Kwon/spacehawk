use std::cell::RefCell;

use hawk_model::NewNode;
use hawk_model::names::wide;

use super::*;
use crate::app::settings::Settings;
use crate::app::state::{Origin, SimpleDialog};
use crate::app::test_support::{add, find, sample};

/// A state that shows `tree` with the entry at `names` selected.
fn with_tree(tree: Tree, names: &[&str]) -> AppState {
    let (mut state, _) = AppState::new(Settings::default(), Lang::En);
    let id = find(&tree, names);
    state.tree = Some(Arc::new(tree));
    state.tree_revision += 1;
    state.handle(Action::Select(id, Origin::Elsewhere));
    assert_eq!(state.selected, Some(id));
    state
}

fn open(state: &mut AppState) -> Vec<Effect> {
    state.handle(Action::Details(DetailsAction::Open))
}

fn details(state: &AppState) -> Option<&Details> {
    match &state.dialog {
        Some(Dialog::Details(details)) => Some(details),
        _ => None,
    }
}

/// Exchanges the tree as a finished refresh does.
fn replace_tree(state: &mut AppState, tree: Tree, selected: NodeId) -> Vec<Effect> {
    state.tree = Some(Arc::new(tree));
    state.tree_revision += 1;
    state.selected = Some(selected);
    state.details_tree_changed()
}

/// Does the work of the only effect and hands in the answer.
fn answer(state: &mut AppState, mut effects: Vec<Effect>) {
    let Some(Effect::Details(effect)) = effects.pop() else {
        panic!("no search");
    };
    assert!(effects.is_empty());
    for action in performed(effect) {
        state.handle(action);
    }
}

fn performed(effect: DetailsEffect) -> Vec<Action> {
    let sent = RefCell::new(Vec::new());
    perform(effect, &|action| sent.borrow_mut().push(action));
    sent.into_inner()
}

fn value(sheet: &Sheet, title: Text) -> Option<&str> {
    let mut rows = sheet.rows.iter();
    let row = rows.find(|&&(found, _)| found == title);
    row.map(|(_, value)| value.as_str())
}

#[test]
fn a_folder_is_searched_and_a_file_is_not() {
    let mut state = with_tree(sample("C:\\data"), &["big"]);
    let effects = open(&mut state);
    let shown = details(&state).expect("open");
    assert!(shown.searching && shown.facts.is_none());
    let before = sheet(&state, shown);
    assert_eq!(value(&before, Text::NewestInside), Some("Searching..."));

    answer(&mut state, effects);
    let shown = details(&state).expect("open");
    assert!(!shown.searching);
    let sheet = sheet(&state, shown);
    assert_eq!(value(&sheet, Text::ColumnPath), Some("C:\\data\\big"));
    assert_eq!(value(&sheet, Text::FilesInside), Some("2"));
    assert_eq!(value(&sheet, Text::FoldersInside), Some("1"));
    let names: Vec<_> = sheet.largest.iter().map(|file| &file.name[..]).collect();
    assert_eq!(names, ["deep\\x.bin", "y.txt"]);
    let names: Vec<_> = sheet.extensions.iter().map(|line| &line.name[..]).collect();
    assert_eq!(names, [".bin", ".txt"]);
    // No file in it has a known time.
    assert_eq!(value(&sheet, Text::NewestInside), None);

    let mut state = with_tree(sample("C:\\data"), &["note.txt"]);
    assert!(open(&mut state).is_empty());
    assert!(details(&state).is_some_and(|details| !details.searching));
}

#[test]
fn needs_a_selection_and_no_other_dialog() {
    let (mut state, _) = AppState::new(Settings::default(), Lang::En);
    assert!(open(&mut state).is_empty() && state.dialog.is_none());

    let mut state = with_tree(sample("C:\\data"), &["big"]);
    state.handle(Action::OpenDialog(SimpleDialog::Settings));
    assert!(open(&mut state).is_empty());
    assert!(matches!(state.dialog, Some(Dialog::Settings)));
}

#[test]
fn answers_for_an_earlier_entry_or_a_closed_dialog_are_dropped() {
    let mut state = with_tree(sample("C:\\data"), &["big"]);
    let first = open(&mut state);
    state.handle(Action::CloseDialog);
    let Some(Effect::Details(first)) = first.into_iter().next() else {
        panic!("no search");
    };
    // It had started before the dialog was closed.
    let late = performed(first);
    assert_eq!(late.len(), 1);
    let small = find(state.tree.as_ref().expect("a tree"), &["small"]);
    state.handle(Action::Select(small, Origin::Elsewhere));
    let second = open(&mut state);
    for action in late {
        state.handle(action);
    }
    assert!(details(&state).is_some_and(|details| details.searching));
    answer(&mut state, second);
    let facts = details(&state).and_then(|details| details.facts.clone());
    assert_eq!(facts.expect("found").largest.len(), 1);
    state.handle(Action::CloseDialog);
    assert!(state.dialog.is_none());
}

#[test]
fn a_new_tree_shows_the_same_entry_again_or_closes_the_dialog() {
    let mut state = with_tree(sample("C:\\data"), &["big"]);
    let old = open(&mut state);
    let number = details(&state).expect("open").number;

    // The same folder with another id.
    let mut tree = Tree::new(&wide("C:\\data"));
    let root = tree.root();
    add(&mut tree, root, "a.txt", NodeKind::File, 5, 0);
    let big = add(&mut tree, root, "big", NodeKind::Dir, 0, 0);
    add(&mut tree, big, "only.txt", NodeKind::File, 7, 9);
    let new = replace_tree(&mut state, tree, big);
    let shown = details(&state).expect("still open");
    // The window keeps the dialog, and what it answers must still count.
    assert_eq!((shown.id, shown.number), (big, number));
    assert!(shown.searching);
    for effect in old {
        if let Effect::Details(effect) = effect {
            assert!(performed(effect).is_empty(), "out of date");
        }
    }
    answer(&mut state, new);
    let sheet = sheet(&state, details(&state).expect("open"));
    assert_eq!(sheet.largest.len(), 1);
    let newest = value(&sheet, Text::NewestInside).expect("a time");
    assert!(newest.ends_with(", only.txt"), "{newest}");

    // Gone: the selection went to the folder above.
    let effects = replace_tree(&mut state, sample("D:\\other"), NodeId(0));
    assert!(effects.is_empty() && state.dialog.is_none());
    // Other dialogs stay.
    state.handle(Action::OpenDialog(SimpleDialog::Settings));
    replace_tree(&mut state, sample("C:\\data"), NodeId(0));
    assert!(matches!(state.dialog, Some(Dialog::Settings)));
}

#[test]
fn names_sizes_shares_and_marks() {
    let mut tree = sample("C:\\data");
    let root = tree.root();
    let flags = NodeFlags::HARD_LINK
        .union(NodeFlags::SPARSE)
        .union(NodeFlags::ESTIMATED);
    let node = NewNode {
        name: &wide("special"),
        kind: NodeKind::File,
        flags,
        logical: 2048,
        allocated: 1160,
        modified: 116_444_736_000_000_000,
        created: 0,
        attributes: 0x1 | 0x20 | 0x200,
    };
    tree.add_child(root, &node).expect("add");
    let mut state = with_tree(tree, &["special"]);
    open(&mut state);
    let mut sheet_in = |lang| {
        state.lang = lang;
        sheet(&state, details(&state).expect("open"))
    };
    let english = sheet_in(Lang::En);
    let shown = |title| value(&english, title);
    assert_eq!(shown(Text::DetailsKind), Some("File"));
    assert_eq!(
        shown(Text::ColumnAllocated),
        Some("1.1 KiB (1,160 bytes), estimated")
    );
    assert_eq!(shown(Text::ColumnLogical), Some("2.0 KiB (2,048 bytes)"));
    assert_eq!(shown(Text::ShareOfParent), Some("50.0%"));
    assert_eq!(shown(Text::ShareOfScan), Some("50.0%"));
    assert_eq!(
        shown(Text::ColumnModified),
        Some(&i18n::date(116_444_736_000_000_000)[..])
    );
    assert_eq!(shown(Text::DetailsCreated), Some("Unknown"));
    assert_eq!(
        shown(Text::DetailsAttributes),
        Some("Read-only, Archive, Sparse")
    );
    assert_eq!(shown(Text::FilesInside), None);
    // The tree of this test counts as unfinished.
    assert_eq!(
        english.notes,
        [
            Text::NotePartial,
            Text::NoteHardLink,
            Text::NoteSparse,
            Text::EstimatedHelp
        ]
    );
    let korean = sheet_in(Lang::Ko);
    assert_eq!(value(&korean, Text::DetailsKind), Some("파일"));
    assert_eq!(korean.rows.len(), english.rows.len());
}

#[test]
fn the_root_of_several_drives_has_no_path() {
    let parts = [sample("C:\\"), sample("D:\\")];
    let tree = Tree::join(&wide("all"), &parts).expect("join");
    let mut state = with_tree(tree, &[]);
    let effects = open(&mut state);
    answer(&mut state, effects);
    let sheet = sheet(&state, details(&state).expect("open"));
    assert_eq!(value(&sheet, Text::ColumnName), Some("This PC"));
    assert_eq!(value(&sheet, Text::ColumnPath), None);
    assert_eq!(value(&sheet, Text::ShareOfParent), None);
    assert_eq!(sheet.largest[0].name, "C:\\big\\deep\\x.bin");
}
