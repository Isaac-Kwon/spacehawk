use std::cell::RefCell;

use hawk_model::age::OldEntry;
use hawk_model::{NodeId, NodeKind};

use super::*;
use crate::app::i18n::Lang;
use crate::app::settings::Settings;
use crate::app::state::Work;
use crate::app::test_support::{add, sample};

/// A state in which a finished tree has just arrived, and what it asks for.
fn with_tree() -> (AppState, Vec<Effect>) {
    let (mut state, _) = AppState::new(Settings::default(), Lang::En);
    let effects = replace_tree(&mut state, Some(sample("C:\\data")));
    (state, effects)
}

fn replace_tree(state: &mut AppState, tree: Option<Tree>) -> Vec<Effect> {
    state.tree = tree.map(Arc::new);
    state.tree_revision += 1;
    state.cleanup_tree_changed()
}

/// The request for old files among `effects`.
fn old_request(effects: &[Effect]) -> Option<(Latest, u64, OldAge)> {
    effects.iter().find_map(|effect| match effect {
        Effect::Cleanup(CleanupEffect::FindOld {
            latest,
            tree_revision,
            age,
            ..
        }) => Some((latest.clone(), *tree_revision, *age)),
        _ => None,
    })
}

/// An answer with one entry of this age, to tell answers apart.
fn old_found(request: (Latest, u64, OldAge)) -> CleanupAction {
    let (latest, tree_revision, age) = request;
    CleanupAction::OldFound {
        latest,
        tree_revision,
        old: Arc::new(OldEntries {
            entries: vec![OldEntry {
                id: NodeId(1),
                newest: age.days(),
            }],
            allocated: 1,
            omitted: 0,
        }),
    }
}

fn projects_found(tree_revision: u64) -> CleanupAction {
    CleanupAction::ProjectsFound {
        tree_revision,
        projects: Arc::new(vec![Project {
            root: NodeId(1),
            artifacts: Vec::new(),
            allocated: 1,
            source_modified: 0,
        }]),
    }
}

/// The age that the answer shown was made for.
fn shown(state: &AppState) -> Option<u64> {
    state.cleanup.old.entries.first().map(|entry| entry.newest)
}

fn performed(effect: CleanupEffect) -> Vec<CleanupAction> {
    let sent = RefCell::new(Vec::new());
    perform(effect, &|action| match action {
        Action::Cleanup(action) => sent.borrow_mut().push(action),
        _ => panic!("not an answer of this module"),
    });
    sent.into_inner()
}

#[test]
fn a_finished_tree_starts_both_searches() {
    let (mut state, effects) = with_tree();
    assert_eq!(effects.len(), 2);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Cleanup(CleanupEffect::FindProjects { tree_revision, .. })
            if *tree_revision == state.tree_revision
    )));
    let request = old_request(&effects).expect("a search");
    assert_eq!(request.2, OldAge::Year);
    assert!(state.cleanup.finding_old && state.cleanup.finding_projects);

    state.cleanup_action(old_found(request));
    assert!(!state.cleanup.finding_old && state.cleanup.finding_projects);
    assert_eq!(shown(&state), Some(365));
    state.cleanup_action(projects_found(state.tree_revision));
    assert!(!state.cleanup.finding_projects);
    assert_eq!(state.cleanup.projects.len(), 1);
}

#[test]
fn a_new_tree_clears_the_lists_and_ignores_answers_for_the_old_one() {
    let (mut state, effects) = with_tree();
    let first = old_request(&effects).expect("a search");
    let revision = state.tree_revision;
    state.cleanup_action(old_found(first.clone()));
    state.cleanup_action(projects_found(revision));

    let effects = replace_tree(&mut state, Some(sample("C:\\data")));
    assert_eq!(effects.len(), 2);
    state.cleanup_action(old_found(first));
    state.cleanup_action(projects_found(revision));
    assert_eq!(shown(&state), None);
    assert!(state.cleanup.projects.is_empty());
    assert!(state.cleanup.finding_old && state.cleanup.finding_projects);
}

#[test]
fn without_a_tree_nothing_is_searched() {
    let (mut state, effects) = with_tree();
    let first = old_request(&effects).expect("a search");
    state.cleanup_action(old_found(first.clone()));
    assert!(replace_tree(&mut state, None).is_empty());
    assert_eq!(shown(&state), None);
    assert!(!state.cleanup.finding_old && !state.cleanup.finding_projects);
    assert!(!first.0.is_current());

    // The choice is kept for the next tree.
    let effects = state.cleanup_action(CleanupAction::SetAge(OldAge::TwoYears));
    assert!(effects.is_empty() && !state.cleanup.finding_old);
    let effects = replace_tree(&mut state, Some(sample("C:\\data")));
    let request = old_request(&effects).expect("a search");
    assert_eq!(request.2, OldAge::TwoYears);
}

#[test]
fn a_partial_tree_is_not_searched() {
    let (mut state, _) = with_tree();
    replace_tree(&mut state, None);
    // A partial tree arrives without a call of `cleanup_tree_changed`.
    state.tree = Some(Arc::new(sample("C:\\data")));
    state.tree_revision += 1;
    let effects = state.cleanup_action(CleanupAction::SetAge(OldAge::HalfYear));
    assert!(effects.is_empty() && !state.cleanup.finding_old);
}

#[test]
fn another_age_keeps_the_list_until_the_newest_answer() {
    let (mut state, effects) = with_tree();
    state.cleanup_action(old_found(old_request(&effects).expect("a search")));
    let same = state.cleanup_action(CleanupAction::SetAge(OldAge::Year));
    assert!(same.is_empty() && !state.cleanup.finding_old);

    let half = state.cleanup_action(CleanupAction::SetAge(OldAge::HalfYear));
    let two = state.cleanup_action(CleanupAction::SetAge(OldAge::TwoYears));
    assert_eq!((half.len(), two.len()), (1, 1));
    assert_eq!(shown(&state), Some(365));
    state.cleanup_action(old_found(old_request(&half).expect("a search")));
    assert_eq!(shown(&state), Some(365));
    assert!(state.cleanup.finding_old);
    state.cleanup_action(old_found(old_request(&two).expect("a search")));
    assert_eq!(shown(&state), Some(730));
    assert!(!state.cleanup.finding_old);
}

#[test]
fn a_failed_search_does_not_look_busy_forever() {
    let (mut state, _) = with_tree();
    state.handle(Action::WorkerPanicked(Work::Lists, "test".to_string()));
    assert!(!state.cleanup.finding_old && !state.cleanup.finding_projects);
}

#[test]
fn the_worker_answers_with_what_the_model_finds() {
    let mut tree = sample("C:\\data");
    let top = tree.root();
    add(&mut tree, top, "old.zip", NodeKind::File, 5000, 1);
    let tree = Arc::new(tree);
    let mut requests = Latest::default();
    let find = |latest| CleanupEffect::FindOld {
        latest,
        tree_revision: 7,
        tree: Arc::clone(&tree),
        age: OldAge::HalfYear,
    };

    let outdated = requests.next();
    let newest = requests.next();
    assert!(performed(find(outdated)).is_empty());
    let sent = performed(find(newest));
    let cutoff = OldAge::HalfYear.cutoff(filetime(SystemTime::now()));
    assert!(matches!(
        sent.as_slice(),
        [CleanupAction::OldFound { tree_revision: 7, old, .. }]
            if **old == old_entries(&tree, cutoff, OLD_LIMIT)
    ));

    let sent = performed(CleanupEffect::FindProjects {
        tree_revision: 7,
        tree: Arc::clone(&tree),
    });
    assert!(matches!(
        sent.as_slice(),
        [CleanupAction::ProjectsFound { tree_revision: 7, projects }]
            if **projects == find_projects(&tree)
    ));
}

#[test]
fn the_cutoff_is_that_many_days_ago() {
    let now = 800 * TICKS_PER_DAY;
    assert_eq!(OldAge::Year.cutoff(now), 435 * TICKS_PER_DAY);
    assert_eq!(OldAge::TwoYears.cutoff(now), 70 * TICKS_PER_DAY);
    // A wrong clock finds nothing.
    assert_eq!(OldAge::Year.cutoff(5), 0);
}

#[test]
fn every_age_and_kind_has_its_own_texts() {
    let kinds = [
        ArtifactKind::RustTarget,
        ArtifactKind::NodeModules,
        ArtifactKind::DotnetBuild,
        ArtifactKind::CMakeBuild,
        ArtifactKind::GradleBuild,
        ArtifactKind::PythonVenv,
        ArtifactKind::PythonCache,
    ];
    let mut texts: Vec<Text> = OldAge::ALL.map(age_title).to_vec();
    for kind in kinds {
        let (title, advice) = artifact_texts(kind);
        texts.extend([title, advice]);
    }
    for (index, text) in texts.iter().enumerate() {
        assert!(!texts[..index].contains(text), "{text:?}");
    }
}

fn asks_for_empty_folders(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Cleanup(CleanupEffect::ListEmpty { .. })))
}

#[test]
fn empty_folders_are_looked_for_only_in_a_complete_tree() {
    // Until a scan has finished without being cancelled, the tree counts as partial.
    let (mut state, effects) = with_tree();
    assert!(state.is_partial());
    assert!(!asks_for_empty_folders(&effects) && !state.cleanup.finding_empty);

    state.complete = true;
    let effects = replace_tree(&mut state, Some(sample("C:\\data")));
    assert!(asks_for_empty_folders(&effects) && state.cleanup.finding_empty);
    let found = |tree_revision| CleanupAction::EmptyFound {
        tree_revision,
        empty: Arc::new(EmptyFolders {
            total: 1,
            ..EmptyFolders::default()
        }),
    };
    state.cleanup_action(found(state.tree_revision - 1));
    assert!(state.cleanup.finding_empty && state.cleanup.empty.total == 0);
    state.cleanup_action(found(state.tree_revision));
    assert!(!state.cleanup.finding_empty && state.cleanup.empty.total == 1);

    // A cancelled scan clears the list.
    state.complete = false;
    let effects = replace_tree(&mut state, Some(sample("C:\\data")));
    assert!(!asks_for_empty_folders(&effects) && !state.cleanup.finding_empty);
    assert_eq!(state.cleanup.empty.total, 0);

    state.cleanup.finding_empty = true;
    state.handle(Action::WorkerPanicked(Work::Lists, "test".to_string()));
    assert!(!state.cleanup.finding_empty && state.cleanup.empty_failed);
}

#[test]
fn the_worker_finds_empty_folders() {
    let mut tree = sample("C:\\data");
    let top = tree.root();
    let id = add(&mut tree, top, "nothing", NodeKind::Dir, 0, 1);
    let sent = performed(CleanupEffect::ListEmpty {
        tree_revision: 7,
        tree: Arc::new(tree),
    });
    assert!(matches!(
        sent.as_slice(),
        [CleanupAction::EmptyFound { tree_revision: 7, empty }]
            if empty.entries.len() == 1 && empty.entries[0].id == id
    ));
}
