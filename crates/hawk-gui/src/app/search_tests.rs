use std::cell::RefCell;

use super::*;
use crate::app::i18n::Lang;
use crate::app::settings::Settings;
use crate::app::state::Work;
use crate::app::test_support::{find, sample};

fn new_state() -> AppState {
    AppState::new(Settings::default(), Lang::En).0
}

fn replace_tree(state: &mut AppState, tree: Option<Tree>) -> Vec<Effect> {
    state.tree = tree.map(Arc::new);
    state.tree_revision += 1;
    state.search_tree_changed()
}

fn set_text(state: &mut AppState, text: &str) -> Vec<Effect> {
    state.search_action(SearchAction::SetText(text.to_string()))
}

/// Carries out the only effect and returns the answer, if there is one.
fn answer(effects: Vec<Effect>) -> Option<SearchAction> {
    let sent = RefCell::new(Vec::new());
    assert_eq!(effects.len(), 1);
    for effect in effects {
        let Effect::Search(effect) = effect else {
            panic!("not an effect of this module");
        };
        perform(effect, &|action| match action {
            Action::Search(action) => sent.borrow_mut().push(action),
            _ => panic!("not an answer of this module"),
        });
    }
    let mut sent = sent.into_inner();
    assert!(sent.len() <= 1);
    sent.pop()
}

fn run(state: &mut AppState, effects: Vec<Effect>) {
    let action = answer(effects).expect("an answer");
    assert!(state.search_action(action).is_empty());
}

fn count(state: &AppState) -> Option<u64> {
    state.search.found.as_ref().map(|found| found.count())
}

#[test]
fn typing_searches_and_shows_the_matches() {
    let mut state = new_state();
    assert!(replace_tree(&mut state, Some(sample("C:\\data"))).is_empty());
    assert_eq!(
        state.search_empty_text(),
        t(Lang::En, Text::SearchNothingTyped)
    );

    let effects = set_text(&mut state, ".TXT");
    assert!(state.search.searching);
    assert_eq!(state.search_empty_text(), t(Lang::En, Text::Searching));
    run(&mut state, effects);
    assert!(!state.search.searching);
    let tree = state.tree.clone().expect("a tree");
    let found = state.search.found.clone().expect("found");
    assert_eq!(
        found.entries,
        [
            find(&tree, &["big", "y.txt"]),
            find(&tree, &["small", "z.txt"]),
            find(&tree, &["note.txt"]),
        ]
    );
    // The same words need no new search.
    assert!(set_text(&mut state, ".txt ").is_empty());
    assert_eq!(state.search.text, ".txt ");
    assert_eq!(count(&state), Some(3));
}

#[test]
fn only_the_newest_answer_counts() {
    let mut state = new_state();
    replace_tree(&mut state, Some(sample("C:\\data")));
    let first = set_text(&mut state, "t");
    let first = answer(first).expect("an answer");
    let second = set_text(&mut state, "tx");
    let third = set_text(&mut state, "note");
    // The second one has not started yet, and does not.
    assert!(answer(second).is_none());
    state.search_action(first);
    assert_eq!(count(&state), None);
    assert!(state.search.searching);
    run(&mut state, third);
    assert_eq!(count(&state), Some(1));

    // The old matches stay until the next answer, but not for an empty field.
    let fourth = set_text(&mut state, "z.txt");
    assert_eq!(count(&state), Some(1));
    assert_eq!(state.search_summary(), t(Lang::En, Text::Searching));
    let fourth = answer(fourth).expect("an answer");
    assert!(set_text(&mut state, " ").is_empty());
    assert_eq!((count(&state), state.search.searching), (None, false));
    state.search_action(fourth);
    assert_eq!(count(&state), None);
}

#[test]
fn a_new_tree_is_searched_again() {
    let mut state = new_state();
    assert!(set_text(&mut state, "txt").is_empty());
    assert_eq!(state.search_empty_text(), t(Lang::En, Text::SearchNoScan));
    let first = replace_tree(&mut state, Some(sample("C:\\data")));
    let first = answer(first).expect("an answer");
    let second = replace_tree(&mut state, Some(sample("C:\\data")));
    state.search_action(first);
    assert_eq!(count(&state), None);
    run(&mut state, second);
    assert_eq!(count(&state), Some(3));
    assert!(replace_tree(&mut state, None).is_empty());
    assert_eq!((count(&state), state.search.searching), (None, false));
}

#[test]
fn another_kind_searches_again() {
    let mut state = new_state();
    replace_tree(&mut state, Some(sample("C:\\data")));
    let effects = set_text(&mut state, "*");
    run(&mut state, effects);
    assert_eq!(count(&state), Some(7));
    assert!(
        state
            .search_action(SearchAction::SetKinds(Kinds::All))
            .is_empty()
    );
    let effects = state.search_action(SearchAction::SetKinds(Kinds::Folders));
    run(&mut state, effects);
    assert_eq!(count(&state), Some(3));
}

#[test]
fn says_what_was_found_and_what_is_missing() {
    let mut state = new_state();
    // The tree of a state without a finished scan is a partial one.
    let mut tree = sample("C:\\data");
    let top = tree.root();
    for number in 0..SEARCH_LIMIT {
        crate::app::test_support::file(&mut tree, top, &format!("f{number}.log"), 1024);
    }
    replace_tree(&mut state, Some(tree));
    assert!(state.is_partial());
    let effects = set_text(&mut state, "*.log");
    run(&mut state, effects);
    let summary = "1,000 files, 0 folders, total 1000.0 KiB";
    let partial = t(Lang::En, Text::SearchPartial);
    assert_eq!(state.search_summary(), format!("{summary}. {partial}"));

    let effects = set_text(&mut state, "*");
    run(&mut state, effects);
    assert!(state.search_summary().contains("largest 1,000"));

    let effects = set_text(&mut state, "nothing");
    run(&mut state, effects);
    assert_eq!(state.search_summary(), "");
    assert_eq!(
        state.search_empty_text(),
        t(Lang::En, Text::SearchNoMatchYet)
    );
}

#[test]
fn a_failed_search_neither_looks_busy_nor_like_an_answer() {
    let mut state = new_state();
    replace_tree(&mut state, Some(sample("C:\\data")));
    set_text(&mut state, "txt");
    state.handle(Action::WorkerPanicked(Work::Lists, "test".to_string()));
    assert!(!state.search.searching && state.search.found.is_none());
    assert_eq!(state.search_empty_text(), "");
}
