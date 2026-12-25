use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use hawk_model::diff::Presence;
use hawk_model::names::wide;

use super::*;
use crate::app::i18n::Lang;
use crate::app::input::ScanTarget;
use crate::app::rows::carry_over;
use crate::app::settings::Settings;
use crate::app::state::{Derived, PartSummary, ScanOutput, Work};
use crate::app::test_support::{dir, file, find, sample};

const MIB: u64 = 1 << 20;
const ROOT: &str = r"C:\data";

/// Scans `tree` in `state` and returns what is left to do.
fn scan(state: &mut AppState, tree: Tree, cancelled: bool) -> Vec<Effect> {
    let root = PathBuf::from(tree.name_lossy(tree.root()));
    let effects = state.handle(Action::Scan(ScanTarget::Folder(root.clone())));
    let generation = effects.iter().find_map(|effect| match effect {
        Effect::Scan { generation, .. } => Some(*generation),
        _ => None,
    });
    let effects = state.handle(Action::ScanFinished {
        generation: generation.expect("a scan starts"),
        output: ScanOutput {
            tree: Arc::new(tree),
            parts: vec![PartSummary {
                root,
                accuracy: Accuracy::Exact,
                fallback: None,
                skipped: Vec::new(),
                entry_errors: 0,
                elapsed: std::time::Duration::ZERO,
                reconciliation: None,
                failure: None,
            }],
            cancelled,
        },
    });
    let [
        Effect::Adopt {
            ticket,
            old,
            new,
            view,
            ..
        },
    ] = effects.as_slice()
    else {
        panic!("the tree is adopted");
    };
    let view = Box::new(carry_over(old.as_deref(), new, view));
    state.handle(Action::Adopted {
        ticket: *ticket,
        view,
        derived: Derived::default(),
    })
}

fn scanned(tree: Tree) -> (AppState, Vec<Effect>) {
    let (mut state, _) = AppState::new(Settings::default(), Lang::En);
    let effects = scan(&mut state, tree, false);
    (state, effects)
}

fn act(state: &mut AppState, action: ChangesAction) -> Vec<Effect> {
    state.handle(Action::Changes(action))
}

/// The only effect about snapshots.
fn only(effects: Vec<Effect>) -> ChangesEffect {
    let mut found = effects.into_iter().filter_map(|effect| match effect {
        Effect::Changes(effect) => Some(effect),
        _ => None,
    });
    let effect = found.next().expect("an effect about snapshots");
    assert!(found.next().is_none());
    effect
}

fn list_request(effects: Vec<Effect>) -> Latest {
    match only(effects) {
        ChangesEffect::List { latest, .. } => latest,
        _ => panic!("the snapshots are listed"),
    }
}

fn stored(name: &str) -> StoredSnapshot {
    StoredSnapshot {
        path: PathBuf::from(name),
        info: SnapshotInfo::default(),
        len: 10,
    }
}

fn info() -> SnapshotInfo {
    SnapshotInfo {
        taken: 5,
        estimated: false,
        complete: true,
    }
}

fn diff(before: &Tree, after: &Tree) -> Arc<Diff> {
    let snapshot = |tree| Snapshot::capture(tree, info()).expect("capture");
    Arc::new(Diff::compare(&snapshot(before), &snapshot(after)).expect("compare"))
}

/// A state that lists the snapshots `a` and `b`.
fn with_stored() -> AppState {
    let (mut state, effects) = scanned(sample(ROOT));
    let latest = list_request(effects);
    let stored = vec![stored("a"), stored("b")];
    act(&mut state, ChangesAction::Listed { latest, stored });
    assert_eq!(state.changes.stored.len(), 2);
    state
}

/// Starts a comparison and returns its answer.
fn compared(state: &mut AppState, index: usize, result: Result<Arc<Diff>, Failure>) -> Action {
    let ChangesEffect::Compare {
        latest,
        tree_revision,
        snapshot,
        ..
    } = only(act(state, ChangesAction::Compare(index)))
    else {
        panic!("a comparison starts");
    };
    assert!(state.changes.comparing);
    Action::Changes(ChangesAction::Compared {
        latest,
        tree_revision,
        snapshot,
        result,
    })
}

fn same() -> Arc<Diff> {
    diff(&sample(ROOT), &sample(ROOT))
}

#[test]
fn saves_a_finished_tree_once_and_lists_again() {
    let (mut state, _) = scanned(sample(ROOT));
    let ChangesEffect::Save { info, .. } = only(act(&mut state, ChangesAction::Save)) else {
        panic!("the snapshot is saved");
    };
    assert!(info.complete && !info.estimated);
    assert!(info.taken > UNIX_EPOCH_TICKS);
    assert!(state.changes.saving);
    assert!(act(&mut state, ChangesAction::Save).is_empty());

    list_request(act(
        &mut state,
        ChangesAction::Saved(Ok("x.hawksnap".into())),
    ));
    assert!(!state.changes.saving);
    let notice = state.notice.take().expect("a notice");
    assert_eq!(notice.text, Text::SnapshotSaved);
    assert_eq!(notice.values, ["x.hawksnap"]);

    act(&mut state, ChangesAction::Save);
    let failure = Failure::new(Text::SnapshotFailed, "full");
    assert!(act(&mut state, ChangesAction::Saved(Err(failure))).is_empty());
    assert!(!state.changes.saving);
    let notice = state.notice.take().expect("a notice");
    assert!(notice.is_error && notice.detail == "full");
}

#[test]
fn an_unfinished_tree_is_not_saved() {
    let (mut state, _) = AppState::new(Settings::default(), Lang::En);
    assert!(act(&mut state, ChangesAction::Save).is_empty());
    scan(&mut state, sample(ROOT), true);
    assert!(state.is_partial());
    assert!(act(&mut state, ChangesAction::Save).is_empty());

    scan(&mut state, sample(ROOT), false);
    state.handle(Action::RefreshAll);
    assert!(act(&mut state, ChangesAction::Save).is_empty());
    assert!(!state.changes.saving);
    let notice = state.notice.as_ref().expect("a notice");
    assert_eq!(notice.text, Text::WaitForScan);
}

#[test]
fn the_facts_tell_estimates_and_gaps() {
    let (mut state, _) = scanned(sample(ROOT));
    for accuracy in [Accuracy::Estimated, Accuracy::Mixed] {
        state.parts[0].accuracy = accuracy;
        assert!(state.snapshot_info().estimated);
    }
    assert!(state.snapshot_info().complete);
    state.parts[0].failure = Some("gone".into());
    assert!(!state.snapshot_info().complete);
    scan(&mut state, sample(r"C:\other"), true);
    assert!(!state.snapshot_info().complete);
}

#[test]
fn listing_keeps_the_marked_snapshot_and_ignores_old_answers() {
    let mut state = with_stored();
    act(&mut state, ChangesAction::SelectStored(1));
    act(&mut state, ChangesAction::SelectStored(9));
    assert_eq!(state.changes.stored_selected, Some(1));

    let first = list_request(act(&mut state, ChangesAction::Saved(Ok("c".into()))));
    let second = list_request(act(&mut state, ChangesAction::Saved(Ok("d".into()))));
    let answer = |latest, names: &[&str]| ChangesAction::Listed {
        latest,
        stored: names.iter().map(|name| stored(name)).collect(),
    };
    act(&mut state, answer(first, &[]));
    assert_eq!(state.changes.stored.len(), 2);
    act(&mut state, answer(second.clone(), &["d", "c", "a", "b"]));
    assert_eq!(state.changes.stored_selected, Some(3));
    act(&mut state, answer(second, &["d"]));
    assert_eq!(state.changes.stored_selected, None);
}

#[test]
fn a_comparison_opens_at_the_root_and_can_be_closed() {
    let mut state = with_stored();
    assert!(act(&mut state, ChangesAction::Compare(2)).is_empty());
    let answer = compared(&mut state, 1, Ok(same()));
    // Listing again meanwhile does not get in the way.
    act(&mut state, ChangesAction::Saved(Ok("c".into())));
    state.handle(answer);
    assert!(!state.changes.comparing);
    let comparison = state.changes.comparison.as_ref().expect("a comparison");
    assert_eq!(comparison.snapshot, stored("b"));
    assert_eq!(comparison.folder, comparison.diff.root());
    assert_eq!(comparison.selected, None);

    // There is nothing above the root, and no such rows.
    for action in [
        ChangesAction::Up,
        ChangesAction::Enter(99),
        ChangesAction::SelectRow(99),
    ] {
        assert!(act(&mut state, action).is_empty());
    }
    act(&mut state, ChangesAction::CloseComparison);
    assert!(state.changes.comparison.is_none());
    assert_eq!(state.changes.stored.len(), 2);
}

#[test]
fn answers_that_are_not_wanted_any_more_are_dropped() {
    let mut state = with_stored();
    let old = compared(&mut state, 0, Ok(same()));
    let new = compared(&mut state, 1, Ok(same()));
    state.handle(old);
    assert!(state.changes.comparing && state.changes.comparison.is_none());
    act(&mut state, ChangesAction::CloseComparison);
    assert!(!state.changes.comparing);
    state.handle(new);
    assert!(state.changes.comparison.is_none());

    let answer = compared(&mut state, 0, Ok(same()));
    scan(&mut state, sample(ROOT), false);
    assert!(!state.changes.comparing);
    state.handle(answer);
    assert!(state.changes.comparison.is_none());
}

#[test]
fn a_failed_comparison_is_reported() {
    let mut state = with_stored();
    let failure = Failure::new(Text::CompareFailed, "damaged");
    let answer = compared(&mut state, 0, Err(failure));
    state.handle(answer);
    assert!(!state.changes.comparing && state.changes.comparison.is_none());
    assert_eq!(
        state.notice.as_ref().map(|notice| notice.text),
        Some(Text::CompareFailed)
    );

    compared(&mut state, 0, Ok(same()));
    state.handle(Action::WorkerPanicked(Work::Snapshots, String::new()));
    assert!(!state.changes.comparing);
}

#[test]
fn a_new_tree_drops_the_comparison_and_no_tree_the_list_too() {
    let mut state = with_stored();
    let answer = compared(&mut state, 0, Ok(same()));
    state.handle(answer);
    assert!(state.changes.comparison.is_some());
    let latest = list_request(scan(&mut state, sample(ROOT), false));
    assert!(state.changes.comparison.is_none());
    assert_eq!(state.changes.stored.len(), 2);

    // Another target clears the tree.
    state.handle(Action::Scan(ScanTarget::Folder(r"C:\other".into())));
    assert!(state.tree.is_none());
    assert!(state.changes.stored.is_empty());
    assert_eq!(state.changes.stored_selected, None);
    let stored = vec![stored("a")];
    act(&mut state, ChangesAction::Listed { latest, stored });
    assert!(state.changes.stored.is_empty());
}

#[test]
fn changes_have_a_sign() {
    let text = |before, after| {
        change_text(&DiffEntry {
            kind: DiffKind::File,
            presence: Presence::Both,
            before,
            after,
        })
    };
    assert_eq!(text(0, 1536), "+1.5 KiB");
    assert_eq!(text(2048, 0), "-2.0 KiB");
    assert_eq!(text(7, 7), signed_size(0));
}

#[test]
fn file_names_are_made_from_the_root_and_the_time() {
    let taken = UNIX_EPOCH_TICKS + 10_000_000;
    let name = |root: &str| file_name(&wide(root), taken);
    assert_eq!(name(r"C:\"), "spacehawk-C-19700101-000001Z.hawksnap");
    assert_eq!(
        name(r"C:\Users\홍 길동\..\a:b"),
        "spacehawk-C-Users-홍-길동-a-b-19700101-000001Z.hawksnap"
    );
    assert_eq!(name(r"\\?\"), "spacehawk-19700101-000001Z.hawksnap");
    assert_eq!(
        name(&"x".repeat(1000)).len(),
        name("").len() + 1 + NAME_LIMIT
    );
    assert_eq!(file_name(&wide("C:"), 0), "spacehawk-C.hawksnap");
}

#[test]
fn roots_are_compared_without_ascii_case() {
    assert!(same_root(&wide(r"C:\Data"), &wide(r"c:\dATA")));
    assert!(!same_root(&wide(r"C:\Data"), &wide(r"C:\Data2")));
    assert!(!same_root(&wide("Ä"), &wide("ä")));
}

// With the real snapshots.

/// A folder that is removed at the end.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::SeqCst);
        let name = format!("spacehawk-changes-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).expect("a new folder");
        Self(path)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Carries out an effect in `folder` and returns the answers.
fn work(folder: &Path, effect: ChangesEffect) -> Vec<Action> {
    let actions = Mutex::new(Vec::new());
    perform_in(Some(folder), effect, &|action| {
        actions.lock().expect("no panic").push(action);
    });
    actions.into_inner().expect("no panic")
}

fn save_in(folder: &Path, tree: &Tree, taken: u64) -> PathBuf {
    let info = SnapshotInfo { taken, ..info() };
    save(Some(folder), tree, info).expect("saved")
}

/// `big` (`deep` holding `x.bin`, and small files), `old` (`o.bin`) and `new` (`n.bin`),
/// where a size of 0 leaves the entry out.
fn grown(x: u64, small: u64, old: u64, new: u64) -> Tree {
    let mut tree = Tree::new(&wide(ROOT));
    let top = tree.root();
    let big = dir(&mut tree, top, "big");
    let deep = dir(&mut tree, big, "deep");
    file(&mut tree, deep, "x.bin", x);
    file(&mut tree, big, "small.txt", small);
    for (name, inside, size) in [("old", "o.bin", old), ("new", "n.bin", new)] {
        if size > 0 {
            let folder = dir(&mut tree, top, name);
            file(&mut tree, folder, inside, size);
        }
    }
    tree
}

fn rows(state: &AppState) -> Vec<String> {
    let comparison = state.changes.comparison.as_ref().expect("a comparison");
    comparison
        .rows
        .iter()
        .map(|&id| {
            let entry = comparison.diff.entry(id).expect("an entry");
            let name = lossy(&comparison.diff.name_wide(id));
            format!("{name} {}", change_text(&entry))
        })
        .collect()
}

#[test]
fn walks_through_the_changes() {
    let folder = TempFolder::new();
    save_in(&folder.0, &grown(9 * MIB, 100, 4 * MIB, 0), 7);
    let now = grown(29 * MIB, 612, 0, 6 * MIB);
    let (mut state, effects) = scanned(now.clone());
    for action in work(&folder.0, only(effects)) {
        state.handle(action);
    }
    assert_eq!(state.changes.stored.len(), 1);
    let effect = only(act(&mut state, ChangesAction::Compare(0)));
    for action in work(&folder.0, effect) {
        state.handle(action);
    }
    assert_eq!(
        rows(&state),
        ["big +20.0 MiB", "new +6.0 MiB", "old -4.0 MiB"]
    );

    act(&mut state, ChangesAction::SelectRow(1));
    assert_eq!(state.selected, Some(find(&now, &["new"])));
    // What is gone is marked only in this list.
    act(&mut state, ChangesAction::SelectRow(2));
    assert_eq!(state.selected, Some(find(&now, &["new"])));
    let marked = |state: &AppState| state.changes.comparison.as_ref()?.selected;
    assert_eq!(marked(&state), Some(2));

    act(&mut state, ChangesAction::Enter(0));
    assert_eq!(rows(&state), ["deep +20.0 MiB", " +512 B"]);
    assert_eq!(marked(&state), None);
    // Small files select their folder and cannot be entered.
    act(&mut state, ChangesAction::SelectRow(1));
    assert_eq!(state.selected, Some(find(&now, &["big"])));
    act(&mut state, ChangesAction::Enter(1));
    act(&mut state, ChangesAction::Enter(0));
    assert_eq!(rows(&state), ["x.bin +20.0 MiB"]);
    act(&mut state, ChangesAction::Enter(0));
    act(&mut state, ChangesAction::Up);
    assert_eq!(rows(&state).len(), 2);
    assert_eq!(marked(&state), Some(0));
    act(&mut state, ChangesAction::Up);
    act(&mut state, ChangesAction::Up);
    assert_eq!(rows(&state).len(), 3);
    assert_eq!(marked(&state), Some(0));
}

#[test]
fn a_folder_that_is_gone_does_not_select_the_file_with_its_name() {
    let mut tree = Tree::new(&hawk_model::names::wide(ROOT));
    let top = tree.root();
    let gone = file(&mut tree, top, "x", MIB);
    assert!(is_same_kind(DiffKind::File, &tree, gone));
    assert!(!is_same_kind(DiffKind::Folder, &tree, gone));
    assert!(is_same_kind(DiffKind::Folder, &tree, top));
    assert!(!is_same_kind(DiffKind::File, &tree, top));
}

#[test]
fn lists_the_snapshots_of_the_same_root_newest_first() {
    let folder = TempFolder::new();
    let old = save_in(&folder.0, &sample(ROOT), 10);
    let new = save_in(&folder.0, &sample(r"c:\DATA"), 30);
    let middle = save_in(&folder.0, &sample(ROOT), 20);
    save_in(&folder.0, &sample(r"C:\other"), 40);
    let broken = folder.0.join(format!("broken.{EXTENSION}"));
    std::fs::write(broken, "nonsense").expect("written");

    let listed = list(&folder.0, &sample(ROOT)).expect("listed");
    let paths: Vec<PathBuf> = listed
        .iter()
        .map(|snapshot| snapshot.path.clone())
        .collect();
    assert_eq!(paths, [new, middle, old]);
    assert_eq!(listed[0].info.taken, 30);
    let len = std::fs::metadata(&paths[0]).expect("exists").len();
    assert_eq!(listed[0].len, len);
    assert!(list(&folder.0.join("missing"), &sample(ROOT)).is_ok_and(|none| none.is_empty()));
}

#[test]
fn saves_through_the_worker() {
    let folder = TempFolder::new();
    let effect = ChangesEffect::Save {
        tree: Arc::new(sample(ROOT)),
        info: info(),
    };
    let answers = work(&folder.0, effect);
    let [Action::Changes(ChangesAction::Saved(Ok(path)))] = answers.as_slice() else {
        panic!("the snapshot is saved");
    };
    assert!(path.starts_with(&folder.0) && path.is_file());
}

#[test]
fn a_snapshot_that_cannot_be_read_or_written_is_reported() {
    let folder = TempFolder::new();
    let compare = |latest| ChangesEffect::Compare {
        latest,
        tree_revision: 1,
        tree: Arc::new(sample(ROOT)),
        info: info(),
        snapshot: stored(&folder.0.join("missing").display().to_string()),
    };
    let mut requests = Latest::default();
    let old = requests.next();
    let new = requests.next();
    assert!(work(&folder.0, compare(old)).is_empty());
    assert!(matches!(
        work(&folder.0, compare(new)).as_slice(),
        [Action::Changes(ChangesAction::Compared { result: Err(failure), .. })]
            if failure.text == Text::CompareFailed && !failure.detail.is_empty()
    ));
    assert!(save(None, &sample(ROOT), info()).is_err());
}
