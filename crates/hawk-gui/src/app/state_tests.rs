use hawk_actions::Target;
use hawk_model::category::{Category, category_stats};
use hawk_model::hints::find_hints;
use hawk_model::names::wide;

use super::*;
use crate::app::rows::carry_over;
use crate::app::test_support::{add, find, sample, sample_with_many};
use crate::app::types::KindRow;

fn drive(letter: &str) -> ScanTarget {
    ScanTarget::parse(letter).expect("a drive")
}

fn folder(path: &str) -> ScanTarget {
    ScanTarget::Folder(PathBuf::from(path))
}

fn part(root: &str) -> PartSummary {
    PartSummary {
        root: PathBuf::from(root),
        accuracy: Accuracy::Exact,
        fallback: None,
        skipped: Vec::new(),
        entry_errors: 0,
        elapsed: Duration::from_secs(1),
        reconciliation: None,
        failure: None,
    }
}

fn output(tree: Tree) -> ScanOutput {
    let root = tree.name_lossy(tree.root());
    ScanOutput {
        parts: vec![part(&root)],
        tree: Arc::new(tree),
        cancelled: false,
    }
}

fn new_state() -> AppState {
    let (state, effects) = AppState::new(Settings::default(), Lang::En);
    assert!(matches!(effects.as_slice(), [Effect::ListDrives]));
    state
}

/// Does what a worker would do for the effects that only compute.
fn answer(effect: Effect) -> Result<Action, Box<Effect>> {
    Ok(match effect {
        Effect::Adopt {
            ticket,
            old,
            new,
            view,
            filter,
            derived,
        } => Action::Adopted {
            ticket,
            view: Box::new(carry_over(old.as_deref(), &new, &view)),
            derived: derived.unwrap_or_else(|| Derived {
                large_files: Arc::new(new.largest_files(LARGE_FILE_LIMIT, &filter)),
                extensions: Arc::new(new.extension_stats()),
                kinds: Arc::new(category_stats(&new.extension_stats())),
            }),
        },
        Effect::BuildRows {
            tree_revision,
            tree,
            request,
        } => Action::RowsBuilt {
            tree_revision,
            block: request.build(&tree),
        },
        Effect::FindLargeFiles {
            latest,
            tree_revision,
            tree,
            filter,
        } => Action::LargeFilesFound {
            latest,
            tree_revision,
            files: Arc::new(tree.largest_files(LARGE_FILE_LIMIT, &filter)),
        },
        Effect::FindHints {
            tree_revision,
            tree,
        } => Action::HintsFound {
            tree_revision,
            hints: Arc::new(find_hints(&tree)),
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
        other => return Err(Box::new(other)),
    })
}

/// Answers all computing effects until only others are left, and returns those.
fn settle(state: &mut AppState, mut effects: Vec<Effect>) -> Vec<Effect> {
    let mut left = Vec::new();
    while let Some(effect) = effects.pop() {
        match answer(effect) {
            Ok(action) => effects.extend(state.handle(action)),
            Err(other) => left.push(*other),
        }
    }
    left
}

/// Handles an action and everything that follows from it.
fn act(state: &mut AppState, action: Action) -> Vec<Effect> {
    let effects = state.handle(action);
    settle(state, effects)
}

/// A state after a finished scan of `tree`.
fn scanned(tree: Tree) -> AppState {
    let mut state = new_state();
    let target = folder(&tree.name_lossy(tree.root()));
    state.handle(Action::Scan(target));
    finish(&mut state, tree);
    assert_eq!(state.scan, ScanPhase::Finished);
    state
}

fn finish(state: &mut AppState, tree: Tree) {
    let action = Action::ScanFinished {
        generation: state.generation,
        output: output(tree),
    };
    act(state, action);
}

fn scan_effect(effects: Vec<Effect>) -> (u64, bool, CancelToken) {
    effects
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Scan {
                generation,
                partial,
                cancel,
                ..
            } => Some((generation, partial, cancel)),
            _ => None,
        })
        .expect("a scan starts")
}

fn tree_of(state: &AppState) -> Arc<Tree> {
    state.tree.clone().expect("a tree")
}

/// The path of an entry below the root, for comparing across trees.
fn below_root(state: &AppState, id: NodeId) -> String {
    tree_of(state).path_lossy(id, '\\')
}

#[test]
fn a_folder_is_scanned_without_questions() {
    let mut state = new_state();
    let effects = state.handle(Action::ScanText(r"C:\data".to_string()));
    let (generation, partial, cancel) = scan_effect(effects);
    assert!(partial && !cancel.is_cancelled());
    assert!(state.is_busy());
    assert_eq!(state.settings.targets, [folder(r"C:\data")]);

    let progress = ScanProgress {
        files: 7,
        ..ScanProgress::default()
    };
    state.handle(Action::Progress {
        generation,
        progress: progress.clone(),
    });
    assert_eq!(
        state.scan,
        ScanPhase::Running {
            kind: ScanKind::Fresh,
            progress,
            cancelling: false
        }
    );

    finish(&mut state, sample(r"C:\data"));
    assert_eq!(state.scan, ScanPhase::Finished);
    assert!(!state.is_busy() && !state.is_partial());
    assert_eq!(state.rows.len(), 4);
    assert_eq!(state.large_files.len(), 4);
    assert_eq!(state.extensions.len(), 2);
    assert_eq!(state.accuracy(), Some(Accuracy::Exact));
}

#[test]
fn a_target_that_makes_no_sense_is_reported() {
    let mut state = new_state();
    assert!(state.handle(Action::ScanText("nowhere".into())).is_empty());
    let notice = state.notice.as_ref().expect("a notice");
    assert_eq!(notice.text, Text::TargetInvalid);
    assert_eq!(state.scan, ScanPhase::Idle);
}

#[test]
fn drives_explain_administrator_rights_once() {
    let mut state = new_state();
    let effects = state.handle(Action::Scan(drive("C: D:")));
    let [Effect::CheckAccess { generation, target }] = effects.as_slice() else {
        panic!("the access is checked first");
    };
    let denied = |generation, target: &ScanTarget| Action::AccessChecked {
        generation,
        target: target.clone(),
        access: VolumeAccess::Denied,
    };
    let (generation, target) = (*generation, target.clone());
    assert!(state.handle(denied(generation, &target)).is_empty());
    assert!(matches!(state.dialog, Some(Dialog::AdminNotice { .. })));

    // Closing the dialog is not consent to a scan.
    assert!(state.handle(Action::CloseDialog).is_empty());
    assert_eq!(state.scan, ScanPhase::Idle);

    // Declining goes on with the walker and is remembered for this run.
    state.handle(Action::Scan(target.clone()));
    state.handle(denied(state.generation, &target));
    let effects = state.handle(Action::ContinueWithoutRights { remember: false });
    scan_effect(effects);
    assert!(state.dialog.is_none());
    assert!(state.settings.admin_notice);
    scan_effect(state.handle(Action::Scan(drive("D:"))));

    // Repeating the answer without the dialog does nothing.
    let again = state.handle(Action::ContinueWithoutRights { remember: true });
    assert!(again.is_empty() && state.settings.admin_notice);
}

#[test]
fn the_notice_can_be_turned_off_and_is_skipped_with_rights() {
    let mut state = new_state();
    state.handle(Action::Scan(drive("C:")));
    let effects = state.handle(Action::AccessChecked {
        generation: state.generation,
        target: drive("C:"),
        access: VolumeAccess::Granted,
    });
    scan_effect(effects);

    let mut state = new_state();
    state.handle(Action::Scan(drive("C:")));
    state.handle(Action::AccessChecked {
        generation: state.generation,
        target: drive("C:"),
        access: VolumeAccess::Denied,
    });
    let effects = state.handle(Action::ContinueWithoutRights { remember: true });
    let saved = effects.iter().any(
        |effect| matches!(effect, Effect::SaveSettings { settings, .. } if !settings.admin_notice),
    );
    assert!(saved);
}

#[test]
fn results_of_an_earlier_scan_are_ignored() {
    let mut state = new_state();
    let (old, _, cancel) = scan_effect(state.handle(Action::Scan(folder(r"C:\a"))));
    let (new, _, _) = scan_effect(state.handle(Action::Scan(folder(r"C:\b"))));
    assert!(cancel.is_cancelled());
    assert_ne!(old, new);
    let running = state.scan.clone();
    act(
        &mut state,
        Action::ScanFinished {
            generation: old,
            output: output(sample(r"C:\a")),
        },
    );
    act(
        &mut state,
        Action::ScanFailed {
            generation: old,
            failure: Failure::new(Text::ScanFailed, ""),
        },
    );
    act(
        &mut state,
        Action::WorkerPanicked(Work::Scan(old), String::new()),
    );
    act(
        &mut state,
        Action::Progress {
            generation: old,
            progress: ScanProgress {
                files: 9,
                ..ScanProgress::default()
            },
        },
    );
    assert_eq!(state.scan, running);
    assert!(state.tree.is_none());
}

fn partial(state: &AppState, tree: Tree) -> (Action, Arc<AtomicBool>) {
    let flag = Arc::new(AtomicBool::new(false));
    let action = Action::PartialTree {
        generation: state.generation,
        tree: Arc::new(tree),
        receipt: Receipt::take(&flag).expect("free"),
    };
    (action, flag)
}

#[test]
fn partial_trees_keep_the_view() {
    let mut state = new_state();
    state.handle(Action::Scan(folder(r"C:\data")));
    let (action, flag) = partial(&state, sample(r"C:\data"));
    assert!(Receipt::take(&flag).is_none());
    act(&mut state, action);
    assert!(Receipt::take(&flag).is_some());
    assert!(state.is_partial() && state.is_busy());

    let tree = tree_of(&state);
    act(&mut state, Action::Toggle(find(&tree, &["big"])));
    let y = find(&tree, &["big", "y.txt"]);
    act(&mut state, Action::Select(y, Origin::Tree));
    finish(&mut state, sample_with_many(r"C:\data"));
    let selected = state.selected.expect("still selected");
    assert_eq!(below_root(&state, selected), r"C:\data\big\y.txt");
    assert_eq!(state.rows.cursor_id(), Some(selected));
    assert!(!state.is_partial());
}

#[test]
fn a_cancelled_first_scan_shows_what_it_has() {
    let mut state = new_state();
    let (generation, _, cancel) = scan_effect(state.handle(Action::Scan(folder(r"C:\data"))));
    state.handle(Action::CancelScan);
    assert!(cancel.is_cancelled());
    assert!(matches!(
        state.scan,
        ScanPhase::Running {
            cancelling: true,
            ..
        }
    ));
    // Partial trees that were on their way are not worth preparing any more.
    let (action, _) = partial(&state, sample(r"C:\data"));
    assert!(state.handle(action).is_empty());
    act(
        &mut state,
        Action::ScanFinished {
            generation,
            output: ScanOutput {
                cancelled: true,
                ..output(sample(r"C:\data"))
            },
        },
    );
    assert_eq!(state.scan, ScanPhase::Cancelled);
    assert!(state.is_partial());

    // The next scan of the same target starts afresh.
    let (_, partial, _) = scan_effect(state.handle(Action::RefreshAll));
    assert!(partial);
    assert!(state.tree.is_none());
}

#[test]
fn refreshing_everything_keeps_the_old_results_until_the_end() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    let deep = find(&tree, &["big", "deep"]);
    act(&mut state, Action::ZoomIn(deep));
    let x = find(&tree, &["big", "deep", "x.bin"]);
    act(&mut state, Action::Select(x, Origin::Elsewhere));

    let (generation, partial, _) = scan_effect(state.handle(Action::RefreshAll));
    assert!(!partial);
    assert!(Arc::ptr_eq(&tree_of(&state), &tree));
    // A second refresh waits for the first.
    assert!(state.handle(Action::RefreshAll).is_empty());
    act(
        &mut state,
        Action::ScanFinished {
            generation,
            output: output(sample_with_many(r"C:\data")),
        },
    );
    assert!(!Arc::ptr_eq(&tree_of(&state), &tree));
    let selected = state.selected.expect("selected");
    assert_eq!(below_root(&state, selected), r"C:\data\big\deep\x.bin");
    assert_eq!(below_root(&state, state.zoom), r"C:\data\big\deep");
    assert!(state.rows.cursor().is_some());

    // Cancelling a refresh keeps the results.
    let before = tree_of(&state);
    let (generation, _, _) = scan_effect(state.handle(Action::RefreshAll));
    state.handle(Action::CancelScan);
    act(
        &mut state,
        Action::ScanFinished {
            generation,
            output: ScanOutput {
                cancelled: true,
                ..output(Tree::new(&wide(r"C:\data")))
            },
        },
    );
    assert_eq!(state.scan, ScanPhase::Finished);
    assert!(Arc::ptr_eq(&tree_of(&state), &before));
}

#[test]
fn a_failed_scan_leaves_nothing_but_a_failed_refresh_does() {
    let failed = |state: &AppState| Action::ScanFailed {
        generation: state.generation,
        failure: Failure::new(Text::ScanFailed, "gone"),
    };
    let mut state = new_state();
    state.handle(Action::Scan(folder(r"C:\data")));
    let action = failed(&state);
    act(&mut state, action);
    assert!(matches!(state.scan, ScanPhase::Failed(_)));

    let mut state = scanned(sample(r"C:\data"));
    state.handle(Action::RefreshAll);
    let action = failed(&state);
    act(&mut state, action);
    assert_eq!(state.scan, ScanPhase::Finished);
    assert!(state.tree.is_some());
    assert!(state.notice.as_ref().is_some_and(|notice| notice.is_error));
}

#[test]
fn only_the_selected_folder_is_refreshed() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    state.parts[0].skipped = ["big\\locked", "small\\locked"]
        .map(|path| Skipped {
            path: PathBuf::from(format!("C:/data/{}", path.replace('\\', "/"))),
            reason: String::new(),
            access_denied: true,
        })
        .to_vec();
    state.parts[0].root = PathBuf::from("C:/data");
    // A file stands for its folder.
    let y = find(&tree, &["big", "y.txt"]);
    act(&mut state, Action::Select(y, Origin::Elsewhere));
    let effects = state.handle(Action::RefreshSelected);
    let [Effect::ScanSubtree { generation, at, .. }] = effects.as_slice() else {
        panic!("a folder is scanned");
    };
    assert_eq!(*at, find(&tree, &["big"]));

    let mut fresh = Tree::new(&wide(r"C:\data\big"));
    let root = fresh.root();
    add(&mut fresh, root, "new.txt", NodeKind::File, 5, 1);
    let (replaced, _) = tree.with_subtree(*at, Some(&fresh)).expect("replace");
    let generation = *generation;
    act(
        &mut state,
        Action::SubtreeFinished {
            generation,
            output: SubtreeOutput {
                tree: Some(Arc::new(replaced)),
                path: PathBuf::from("C:/data/big"),
                accuracy: Accuracy::Estimated,
                skipped: Vec::new(),
            },
        },
    );
    assert_eq!(state.scan, ScanPhase::Finished);
    // The selected file is gone, so its folder is selected.
    let selected = state.selected.expect("selected");
    assert_eq!(below_root(&state, selected), r"C:\data\big");
    let skipped: Vec<_> = state.skipped().map(|s| s.path.clone()).collect();
    assert_eq!(skipped, [PathBuf::from("C:/data/small/locked")]);
    assert_eq!(state.accuracy(), Some(Accuracy::Mixed));
    assert!(state.reconciliation_stale);

    // The root as selection means everything.
    let root = tree_of(&state).root();
    act(&mut state, Action::Select(root, Origin::Tree));
    scan_effect(state.handle(Action::RefreshSelected));
}

#[test]
fn changes_while_a_new_tree_is_prepared_are_kept() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    let (generation, _, _) = scan_effect(state.handle(Action::RefreshAll));
    let mut effects = state.handle(Action::ScanFinished {
        generation,
        output: output(sample(r"C:\data")),
    });
    // The user opens a folder and types a filter before the answer is there.
    state.handle(Action::Toggle(find(&tree, &["small"])));
    state.handle(Action::SetFilter(FilterField::Extension, "bin".into()));
    let first = answer(effects.pop().expect("an effect")).unwrap_or_else(|_| panic!("computed"));
    let effects = state.handle(first);
    assert!(Arc::ptr_eq(&tree_of(&state), &tree), "tried again");
    settle(&mut state, effects);
    assert!(!Arc::ptr_eq(&tree_of(&state), &tree));
    let small = find(&tree_of(&state), &["small"]);
    assert!(state.rows.expanded.contains(&small));
    assert_eq!(state.large_files.len(), 1);
}

#[test]
fn a_selection_in_the_treemap_opens_the_tree() {
    let mut state = scanned(sample_with_many(r"C:\data"));
    let tree = tree_of(&state);
    let x = find(&tree, &["big", "deep", "x.bin"]);
    act(&mut state, Action::Select(x, Origin::Elsewhere));
    let first = state.scroll_to.expect("scrolls");
    assert_eq!(state.rows.rows.get(first.index).map(|row| row.id), Some(x));
    assert_eq!(
        state.selected_path().as_deref(),
        Some(r"C:\data\big\deep\x.bin")
    );
    assert_eq!(state.selected_extension().as_deref(), Some("bin"));

    // In a large folder the row arrives later.
    let f9 = find(&tree, &["many", "f9"]);
    let effects = state.handle(Action::Select(f9, Origin::Elsewhere));
    assert!(matches!(effects.as_slice(), [Effect::BuildRows { .. }]));
    assert_eq!(state.scroll_to, Some(first));
    settle(&mut state, effects);
    let second = state.scroll_to.expect("scrolls");
    assert_ne!(second.serial, first.serial);
    assert_eq!(
        state.rows.rows.get(second.index).map(|row| row.id),
        Some(f9)
    );

    // An id that does not exist changes nothing.
    act(
        &mut state,
        Action::Select(NodeId(u32::MAX), Origin::Elsewhere),
    );
    assert_eq!(state.selected, Some(f9));
}

#[test]
fn rows_of_an_earlier_tree_are_ignored() {
    let mut state = scanned(sample_with_many(r"C:\data"));
    let many = find(&tree_of(&state), &["many"]);
    let late = state.handle(Action::Toggle(many));
    let (generation, _, _) = scan_effect(state.handle(Action::RefreshAll));
    act(
        &mut state,
        Action::ScanFinished {
            generation,
            output: output(sample(r"C:\data")),
        },
    );
    let revision = state.rows.revision();
    settle(&mut state, late);
    assert_eq!(state.rows.revision(), revision);
    assert_eq!(state.rows.len(), 4);
}

#[test]
fn closing_a_folder_selects_it() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    let big = find(&tree, &["big"]);
    act(
        &mut state,
        Action::Select(find(&tree, &["big", "deep", "x.bin"]), Origin::Elsewhere),
    );
    act(&mut state, Action::Toggle(big));
    assert_eq!(state.selected, Some(big));
    assert_eq!(state.rows.cursor_id(), Some(big));
}

#[test]
fn keys_and_zoom_move_through_the_tree() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    let big = find(&tree, &["big"]);
    let deep = find(&tree, &["big", "deep"]);
    act(&mut state, Action::Key(Key::Home, 10));
    act(&mut state, Action::Key(Key::Down, 10));
    assert_eq!(state.selected, Some(big));
    act(&mut state, Action::Key(Key::Right, 10));
    act(&mut state, Action::Key(Key::Right, 10));
    assert_eq!(state.selected, Some(deep));

    // Zooming to a file shows its folder.
    act(
        &mut state,
        Action::ZoomIn(find(&tree, &["big", "deep", "x.bin"])),
    );
    assert_eq!(state.zoom, deep);
    act(&mut state, Action::GoUp);
    assert_eq!(state.zoom, big);
    // A selection outside of the zoomed folder zooms out as far as needed.
    let note = find(&tree, &["note.txt"]);
    act(&mut state, Action::Select(note, Origin::Tree));
    assert_eq!(state.zoom, tree.root());
    // With everything visible, the selection goes up.
    act(&mut state, Action::GoUp);
    assert_eq!(state.selected, Some(tree.root()));
    act(&mut state, Action::GoUp);
    assert_eq!(state.selected, Some(tree.root()));
}

#[test]
fn sorting_is_remembered() {
    let mut state = scanned(sample(r"C:\data"));
    let effects = act(&mut state, Action::SortBy(SortKey::Name));
    assert!(matches!(effects.as_slice(), [Effect::SaveSettings { .. }]));
    let tree = tree_of(&state);
    let names: Vec<String> = state
        .rows
        .rows
        .iter()
        .skip(1)
        .map(|row| tree.name_lossy(row.id))
        .collect();
    assert_eq!(names, ["big", "note.txt", "small"]);
    // The next target is shown in the same order.
    act(&mut state, Action::Scan(folder(r"C:\other")));
    finish(&mut state, sample(r"C:\other"));
    assert_eq!(state.rows.sort().key, SortKey::Name);
}

#[test]
fn the_filter_understands_what_is_typed() {
    let mut state = scanned(sample(r"C:\data"));
    let set = |state: &mut AppState, field, text: &str| {
        act(state, Action::SetFilter(field, text.to_string()));
    };
    set(&mut state, FilterField::Extension, "*.txt");
    assert_eq!(state.large_files.len(), 3);
    set(&mut state, FilterField::MinSize, "0.04 KB");
    assert_eq!(state.large_files.len(), 2);
    // Half typed input is marked, and does not filter.
    set(&mut state, FilterField::MinSize, "0.04 x");
    assert_eq!(state.filter_errors, [FilterField::MinSize]);
    assert_eq!(state.large_files.len(), 3);
    set(&mut state, FilterField::After, "2025-01-01");
    assert!(state.large_files.is_empty());
    act(&mut state, Action::ClearFilter);
    assert!(state.filter_errors.is_empty());
    assert_eq!(state.large_files.len(), 4);

    let input = FilterInput {
        after: "2025-01-01".into(),
        before: "2025-01-01".into(),
        max_size: "100 MB".into(),
        name: "  ".into(),
        ..FilterInput::default()
    };
    let (filter, errors) = input.parse();
    assert!(errors.is_empty());
    assert_eq!(filter.max_size, Some(100 << 20));
    assert_eq!(filter.name_contains, None);
    let day = filter.modified_before.zip(filter.modified_after);
    assert_eq!(day.map(|(end, start)| end - start), Some(863_999_999_999));
}

#[test]
fn an_answer_to_an_earlier_filter_is_ignored() {
    let mut state = scanned(sample(r"C:\data"));
    let first = state.handle(Action::SetFilter(FilterField::Name, "x".into()));
    let second = state.handle(Action::SetFilter(FilterField::Name, "xyz".into()));
    settle(&mut state, second);
    assert!(state.large_files.is_empty());
    settle(&mut state, first);
    assert!(state.large_files.is_empty());
}

/// A tree whose entries have times, so that they may be deleted.
fn deletable() -> Tree {
    let mut tree = Tree::new(&wide(r"C:\spacehawk-test-data"));
    let root = tree.root();
    let old = add(&mut tree, root, "old", NodeKind::Dir, 0, 5);
    add(&mut tree, old, "a.bin", NodeKind::File, 4096, 5);
    add(&mut tree, old, "b.bin", NodeKind::File, 8192, 5);
    add(&mut tree, root, "keep.txt", NodeKind::File, 1, 5);
    tree
}

#[test]
fn deleting_asks_first_and_in_the_right_dialog() {
    let mut state = scanned(deletable());
    let old = find(&tree_of(&state), &["old"]);
    act(&mut state, Action::Select(old, Origin::Elsewhere));

    // Nothing is deleted without a dialog.
    assert!(act(&mut state, Action::ConfirmDelete(How::Recycle)).is_empty());
    assert!(act(&mut state, Action::RequestDelete(How::Recycle)).is_empty());
    let Some(Dialog::ConfirmRecycle(request)) = &state.dialog else {
        panic!("the dialog for the Recycle Bin");
    };
    assert_eq!(request.plan.item_count(), 1);
    assert_eq!(request.plan.file_count(), 2);
    assert_eq!(request.plan.allocated(), 12_288);

    // An answer to the other question does not count.
    assert!(act(&mut state, Action::ConfirmDelete(How::Permanent)).is_empty());
    assert!(matches!(state.dialog, Some(Dialog::ConfirmRecycle(_))));
    act(&mut state, Action::CloseDialog);
    assert!(act(&mut state, Action::ConfirmDelete(How::Recycle)).is_empty());

    act(&mut state, Action::RequestDelete(How::Permanent));
    assert!(matches!(state.dialog, Some(Dialog::ConfirmPermanent(_))));
    let effects = act(&mut state, Action::ConfirmDelete(How::Permanent));
    let [Effect::Delete { nodes, cancel, .. }] = effects.as_slice() else {
        panic!("it is deleted now");
    };
    assert_eq!(nodes.as_slice(), [old]);
    assert!(state.dialog.is_none() && state.is_busy());
    // Nothing else may start meanwhile.
    assert!(act(&mut state, Action::RequestDelete(How::Recycle)).is_empty());
    assert!(act(&mut state, Action::RefreshAll).is_empty());
    assert!(act(&mut state, Action::Scan(folder(r"C:\x"))).is_empty());
    act(&mut state, Action::CancelDelete);
    assert!(cancel.load(Ordering::SeqCst));
}

#[test]
fn the_tree_changes_after_a_deletion() {
    let mut state = scanned(deletable());
    let tree = tree_of(&state);
    let old = find(&tree, &["old"]);
    act(&mut state, Action::Select(old, Origin::Elsewhere));
    act(&mut state, Action::RequestDelete(How::Permanent));
    act(&mut state, Action::ConfirmDelete(How::Permanent));
    let (smaller, _) = tree.with_subtree(old, None).expect("remove");
    let path = tree.path_wide(old);
    act(
        &mut state,
        Action::DeleteFinished {
            outcomes: vec![Outcome::Deleted { path: path.clone() }],
            tree: Some(Arc::new(smaller)),
        },
    );
    let notice = state.notice.as_ref().expect("a notice");
    assert_eq!((notice.text, notice.is_error), (Text::PermanentDone, false));
    assert_eq!(state.selected, Some(NodeId(0)));
    assert_eq!(state.rows.len(), 2);
    assert_eq!(state.large_files.len(), 1);
    assert!(state.reconciliation_stale && !state.is_busy());

    // An item that did not end up where it should is never reported as success.
    let outcomes = vec![Outcome::RecycledUnverified { path }];
    state.deleting = Some(Deleting {
        how: How::Recycle,
        done: 0,
        total: 1,
        cancelling: false,
        cancel: Arc::default(),
    });
    act(
        &mut state,
        Action::DeleteFinished {
            outcomes,
            tree: None,
        },
    );
    assert!(matches!(state.dialog, Some(Dialog::DeleteResults(_))));
}

#[test]
fn some_things_cannot_be_deleted_at_all() {
    let mut state = scanned(deletable());
    let root = tree_of(&state).root();
    act(&mut state, Action::Select(root, Origin::Tree));
    assert!(act(&mut state, Action::RequestDelete(How::Recycle)).is_empty());
    assert!(state.dialog.is_none());
    let notice = state.notice.as_ref().expect("a notice");
    assert_eq!(notice.text, Text::CannotDeleteRoot);

    // Without times the item cannot be recognized on disk; the dialog says so, and there
    // is nothing to confirm.
    let mut state = scanned(sample(r"C:\spacehawk-test-data"));
    let note = find(&tree_of(&state), &["note.txt"]);
    act(&mut state, Action::Select(note, Origin::Tree));
    act(&mut state, Action::RequestDelete(How::Permanent));
    let Some(Dialog::ConfirmPermanent(request)) = &state.dialog else {
        panic!("the dialog explains the refusal");
    };
    assert_eq!(request.plan.refused.len(), 1);
    assert!(act(&mut state, Action::ConfirmDelete(How::Permanent)).is_empty());
    assert!(state.deleting.is_none());
}

#[test]
fn a_plan_for_an_earlier_tree_or_request_is_dropped() {
    let mut state = scanned(deletable());
    let old = find(&tree_of(&state), &["old"]);
    act(&mut state, Action::Select(old, Origin::Elsewhere));
    let first = state.handle(Action::RequestDelete(How::Permanent));
    let second = state.handle(Action::RequestDelete(How::Recycle));
    settle(&mut state, first);
    assert!(state.dialog.is_none());
    settle(&mut state, second);
    let number = |state: &AppState| match &state.dialog {
        Some(Dialog::ConfirmRecycle(request)) => request.number,
        _ => panic!("the dialog for the Recycle Bin"),
    };
    let shown = number(&state);
    act(&mut state, Action::CloseDialog);
    // The same question again is another one: a late answer must not count for it.
    act(&mut state, Action::RequestDelete(How::Recycle));
    assert_ne!(number(&state), shown);
    act(&mut state, Action::CloseDialog);

    let late = state.handle(Action::RequestDelete(How::Permanent));
    scan_effect(state.handle(Action::RefreshAll));
    finish(&mut state, deletable());
    settle(&mut state, late);
    assert!(state.dialog.is_none());
}

#[test]
fn free_and_unexplained_space_belong_to_the_whole_drive() {
    let mut state = scanned(sample(r"C:\"));
    let usage = |free, unexplained| {
        Some(Ok(Arc::new(Reconciliation {
            capacity: 100,
            free,
            used: 100 - free,
            lines: Vec::new(),
            unexplained,
            denied_folders: 0,
        })))
    };
    state.parts = vec![part("C:"), part("D:"), part("E:")];
    state.parts[0].reconciliation = usage(30, 7);
    state.parts[1].reconciliation = usage(20, -5);
    assert_eq!(state.treemap_free(), None);
    act(&mut state, Action::SetShowFree(true));
    let effects = act(&mut state, Action::SetShowUnexplained(true));
    assert!(matches!(
        effects.as_slice(),
        [Effect::SaveSettings { settings, .. }] if settings.show_free && settings.show_unexplained
    ));
    assert_eq!(state.treemap_free(), Some(50));
    assert_eq!(state.treemap_unexplained(), Some(7));
    let big = find(&tree_of(&state), &["big"]);
    act(&mut state, Action::ZoomIn(big));
    assert_eq!(state.treemap_free(), None);
}

#[test]
fn the_colours_of_the_treemap_are_remembered() {
    let mut state = new_state();
    assert!(!state.treemap_age);
    let effects = state.handle(Action::SetTreemapAge(true));
    let [Effect::SaveSettings { settings, .. }] = effects.as_slice() else {
        panic!("saved");
    };
    assert!(state.treemap_age && settings.treemap_age);
    let (next, _) = AppState::new((**settings).clone(), Lang::En);
    assert!(next.treemap_age);
}

#[test]
fn exports_need_a_full_path() {
    let mut state = scanned(sample(r"C:\data"));
    let effects = state.handle(Action::RequestExport(ExportFormat::Csv));
    assert!(matches!(
        effects.as_slice(),
        [Effect::SuggestExport(ExportFormat::Csv)]
    ));
    state.handle(Action::ExportSuggested(
        ExportFormat::Csv,
        r"C:\out.csv".into(),
    ));
    assert!(
        state
            .handle(Action::ConfirmExport("out.csv".into()))
            .is_empty()
    );
    assert!(matches!(
        state.dialog,
        Some(Dialog::Export { error: Some(_), .. })
    ));
    let effects = state.handle(Action::ConfirmExport(r"C:\out.csv".into()));
    assert!(matches!(
        effects.as_slice(),
        [Effect::Export {
            estimated: false,
            ..
        }]
    ));
    assert!(state.exporting && state.dialog.is_none());
    state.handle(Action::ExportFinished(Ok(PathBuf::from("out.csv"))));
    assert!(!state.exporting);
}

#[test]
fn language_and_theme_are_applied_and_saved() {
    let mut state = new_state();
    let effects = state.handle(Action::SetLanguage(Some(Lang::Ko)));
    assert_eq!(state.lang, Lang::Ko);
    let [Effect::SaveSettings { latest, settings }] = effects.as_slice() else {
        panic!("saved");
    };
    assert_eq!(settings.language, Some(Lang::Ko));
    assert!(latest.is_current());
    state.handle(Action::SetTheme(Theme::Dark));
    assert!(!latest.is_current());
    state.handle(Action::SetLanguage(None));
    assert_eq!(state.lang, Lang::En);

    let settings = Settings {
        language: Some(Lang::Ko),
        ..Settings::default()
    };
    assert_eq!(AppState::new(settings, Lang::En).0.lang, Lang::Ko);
}

#[test]
fn panics_of_workers_end_what_they_were_doing() {
    let mut state = scanned(sample_with_many(r"C:\data"));
    let many = find(&tree_of(&state), &["many"]);
    state.handle(Action::Toggle(many));
    act(&mut state, Action::WorkerPanicked(Work::Rows, "x".into()));
    assert!(!state.rows.is_loading(many));

    let (generation, _, _) = scan_effect(state.handle(Action::RefreshAll));
    state.handle(Action::ScanFinished {
        generation,
        output: output(sample(r"C:\data")),
    });
    let ticket = state.last_ticket;
    act(
        &mut state,
        Action::WorkerPanicked(Work::Adopt(ticket), "x".into()),
    );
    assert_eq!(state.scan, ScanPhase::Finished);
    assert!(!state.is_busy());

    state.handle(Action::Scan(folder(r"C:\new")));
    let work = Work::Scan(state.generation);
    act(&mut state, Action::WorkerPanicked(work, "x".into()));
    assert!(matches!(state.scan, ScanPhase::Failed(_)));
    assert!(!state.is_busy());
}

#[test]
fn progress_counts_the_finished_drives() {
    let progress = |done, total, part| ScanProgress {
        done,
        total,
        part,
        ..ScanProgress::default()
    };
    assert_eq!(progress(5, 0, (0, 1)).fraction(), None);
    assert_eq!(progress(5, 10, (0, 1)).fraction(), Some(0.5));
    assert_eq!(progress(5, 10, (1, 2)).fraction(), Some(0.75));
    assert_eq!(progress(20, 10, (1, 2)).fraction(), Some(1.0));
}

#[test]
fn the_view_of_the_treemap_is_remembered() {
    let mut state = new_state();
    assert!(state.treemap_blocks, "blocks come first");
    let effects = state.handle(Action::SetTreemapBlocks(false));
    let [Effect::SaveSettings { settings, .. }] = effects.as_slice() else {
        panic!("saved");
    };
    assert!(!state.treemap_blocks && !settings.treemap_blocks);
    let (next, _) = AppState::new((**settings).clone(), Lang::En);
    assert!(!next.treemap_blocks);
}

#[test]
fn kinds_follow_the_tree_and_can_be_highlighted() {
    let mut state = scanned(sample(r"C:\data"));
    let kinds: Vec<_> = state.types.kinds.iter().map(|s| s.category).collect();
    assert_eq!(kinds, [Category::Other, Category::Documents]);
    let rows = |state: &AppState| state.types.rows.to_vec();
    assert_eq!(rows(&state), [KindRow::Kind(0), KindRow::Kind(1)]);

    act(
        &mut state,
        Action::Types(TypesAction::SetOpen(Category::Documents, true)),
    );
    assert_eq!(state.types.rows.len(), 3);
    assert_eq!(
        state.kind_row_highlight(2),
        Some(Highlight::Extension("txt".into()))
    );
    act(
        &mut state,
        Action::Types(TypesAction::Highlight(Category::Documents)),
    );
    assert_eq!(state.marked_kind_row(), Some(1));
    act(&mut state, Action::HighlightExtension(Some("TXT".into())));
    assert_eq!(state.highlight, Some(Highlight::Extension("txt".into())));
    assert_eq!(state.marked_kind_row(), Some(2));
    // Closing moves the highlight to the kind, whose row is still there.
    act(
        &mut state,
        Action::Types(TypesAction::SetOpen(Category::Documents, false)),
    );
    assert_eq!(state.highlight, Some(Highlight::Kind(Category::Documents)));
    assert_eq!(state.marked_kind_row(), Some(1));
    // Without a highlight, the selected file is marked by its kind.
    act(&mut state, Action::HighlightExtension(None));
    assert_eq!(state.marked_kind_row(), None);
    let file = find(&tree_of(&state), &["note.txt"]);
    act(&mut state, Action::Select(file, Origin::Elsewhere));
    assert_eq!(state.marked_kind_row(), Some(1));

    // A new target has other kinds, and no highlight.
    act(
        &mut state,
        Action::Types(TypesAction::Highlight(Category::Other)),
    );
    state.handle(Action::Scan(folder(r"C:\other")));
    assert!(state.types.rows.is_empty() && state.highlight.is_none());
}

#[test]
fn the_list_of_kinds_is_remembered() {
    let mut state = new_state();
    assert!(!state.settings.extensions_by_kind);
    let effects = state.handle(Action::Types(TypesAction::ShowKinds(true)));
    let [Effect::SaveSettings { settings, .. }] = effects.as_slice() else {
        panic!("saved");
    };
    assert!(state.settings.extensions_by_kind && settings.extensions_by_kind);
}

#[test]
fn blocks_are_split_and_merged() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    let (big, small) = (find(&tree, &["big"]), find(&tree, &["small"]));
    let deep = find(&tree, &["big", "deep"]);
    assert!(state.open_blocks.is_empty());

    // Files and ids that do not exist cannot be split.
    for id in [find(&tree, &["note.txt"]), NodeId(u32::MAX)] {
        assert!(act(&mut state, Action::SplitBlock(id)).is_empty());
        act(&mut state, Action::MergeBlock(id));
    }
    assert!(state.open_blocks.is_empty());

    act(&mut state, Action::SplitBlock(small));
    act(&mut state, Action::SplitBlock(big));
    act(&mut state, Action::SplitBlock(deep));
    let open = Arc::clone(&state.open_blocks);
    assert_eq!(*open, BTreeSet::from([big, small, deep]));
    act(&mut state, Action::SplitBlock(deep));
    assert!(Arc::ptr_eq(&state.open_blocks, &open), "nothing to redraw");

    // Merging forgets what is inside, so that splitting again shows one level.
    act(&mut state, Action::MergeBlock(big));
    assert_eq!(*state.open_blocks, BTreeSet::from([small]));
    act(&mut state, Action::MergeBlock(big));
    act(&mut state, Action::SplitBlock(big));
    assert_eq!(*state.open_blocks, BTreeSet::from([big, small]));
    act(&mut state, Action::MergeAllBlocks);
    assert!(state.open_blocks.is_empty());
}

#[test]
fn splitting_a_hidden_folder_opens_the_way_to_it() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    let (big, deep) = (find(&tree, &["big"]), find(&tree, &["big", "deep"]));
    act(&mut state, Action::SplitBlock(deep));
    assert_eq!(*state.open_blocks, BTreeSet::from([big, deep]));

    // The zoomed folder is open anyway and is not remembered.
    act(&mut state, Action::MergeAllBlocks);
    act(&mut state, Action::ZoomIn(big));
    act(&mut state, Action::SplitBlock(deep));
    assert_eq!(*state.open_blocks, BTreeSet::from([deep]));
    act(&mut state, Action::SplitBlock(big));
    assert_eq!(*state.open_blocks, BTreeSet::from([deep]));

    // From further out, what was split can still be seen.
    act(&mut state, Action::ZoomOut);
    assert_eq!(*state.open_blocks, BTreeSet::from([big, deep]));
}

#[test]
fn split_blocks_survive_a_new_tree_but_not_a_new_target() {
    let mut state = scanned(sample(r"C:\data"));
    let tree = tree_of(&state);
    act(
        &mut state,
        Action::SplitBlock(find(&tree, &["big", "deep"])),
    );
    act(&mut state, Action::SplitBlock(find(&tree, &["small"])));

    // The same names under other ids; `small` is now a file and `deep` is gone.
    let mut new = Tree::new(&wide(r"C:\data"));
    let root = new.root();
    add(&mut new, root, "small", NodeKind::File, 5, 0);
    let big = add(&mut new, root, "big", NodeKind::Dir, 0, 0);
    add(&mut new, big, "y.txt", NodeKind::File, 100, 0);
    let (generation, _, _) = scan_effect(state.handle(Action::RefreshAll));
    let mut effects = state.handle(Action::ScanFinished {
        generation,
        output: output(new),
    });
    // A block that is merged before the answer is there stays merged.
    let adopted = answer(effects.pop().expect("an effect")).unwrap_or_else(|_| panic!("computed"));
    act(&mut state, Action::MergeAllBlocks);
    act(&mut state, Action::SplitBlock(find(&tree, &["big"])));
    act(&mut state, adopted);
    assert!(!Arc::ptr_eq(&tree_of(&state), &tree));
    assert_eq!(*state.open_blocks, BTreeSet::from([big]));

    state.handle(Action::Scan(folder(r"C:\other")));
    assert!(state.open_blocks.is_empty());
}
