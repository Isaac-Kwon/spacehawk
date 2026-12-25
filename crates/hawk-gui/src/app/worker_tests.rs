use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use hawk_platform::PlatformError;

use super::*;
use crate::app::rows::{Sort, ViewSnapshot};
use crate::app::test_support::{dir, find, sample};

/// Longest wait for something that should happen soon.
const PATIENCE: Duration = Duration::from_secs(20);

/// A system in which every path is a folder holding [`sample`], except for some names.
#[derive(Default)]
struct FakeBackend {
    saved: Mutex<Vec<Settings>>,
    running: AtomicUsize,
    overlapped: AtomicBool,
}

fn error() -> String {
    PlatformError::Unsupported.to_string()
}

impl Backend for FakeBackend {
    fn drives(&self) -> Vec<DriveInfo> {
        Vec::new()
    }

    fn volume_access(&self, drive: DriveLetter) -> VolumeAccess {
        match drive.letter() {
            'C' => VolumeAccess::Granted,
            'D' => VolumeAccess::Denied,
            _ => VolumeAccess::Irrelevant,
        }
    }

    fn scan(
        &self,
        root: &Path,
        cancel: &CancelToken,
        progress: &Progress,
    ) -> Result<ScannedRoot, String> {
        if self.running.fetch_add(1, Ordering::SeqCst) > 0 {
            self.overlapped.store(true, Ordering::SeqCst);
        }
        let name = root.display().to_string();
        let result = if name.contains("panic") {
            self.running.fetch_sub(1, Ordering::SeqCst);
            panic!("the disk is on fire");
        } else if name.contains("broken") || name.starts_with('X') {
            Err(error())
        } else {
            progress.set_total_hint(10);
            progress.add_done(5);
            if name.contains("slow") {
                let started = Instant::now();
                while !cancel.is_cancelled() && started.elapsed() < PATIENCE {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            let mut summary = failed_part(root, String::new());
            summary.failure = None;
            Ok(ScannedRoot {
                tree: sample(&name),
                summary,
                cancelled: cancel.is_cancelled(),
            })
        };
        self.running.fetch_sub(1, Ordering::SeqCst);
        result
    }

    fn is_missing(&self, path: &Path) -> bool {
        path.display().to_string().contains("broken")
    }

    fn delete(
        &self,
        _plan: ConfirmedPlan,
        _cancel: &AtomicBool,
        on_item: &mut dyn FnMut(&Outcome),
    ) -> Vec<Outcome> {
        let outcome = Outcome::Deleted {
            path: wide(r"C:\data\big"),
        };
        on_item(&outcome);
        vec![outcome]
    }

    fn copy_text(&self, text: &[u16]) -> Result<(), String> {
        if text.is_empty() {
            Err(error())
        } else {
            Ok(())
        }
    }

    fn show_in_explorer(&self, _path: &Path) -> Result<(), String> {
        Err(error())
    }

    fn open_terminal(&self, _folder: &Path) -> Result<(), String> {
        Ok(())
    }

    fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        lock(&self.saved).push(settings.clone());
        Ok(())
    }

    fn export_folder(&self) -> Option<PathBuf> {
        None
    }
}

fn start(
    backend: &Arc<FakeBackend>,
    effect: Effect,
) -> (Option<thread::JoinHandle<()>>, Receiver<Action>) {
    let (sender, receiver) = mpsc::channel();
    let handle = run_with(Arc::clone(backend), effect, move |action| {
        // The test may have ended already.
        let _ = sender.send(action);
    });
    (handle, receiver)
}

/// Runs an effect to its end and returns all actions but the progress reports.
fn run_all(effect: Effect) -> Vec<Action> {
    let (handle, receiver) = start(&Arc::default(), effect);
    if let Some(handle) = handle {
        handle.join().expect("workers never panic");
    }
    receiver
        .iter()
        .filter(|action| !matches!(action, Action::Progress { .. }))
        .collect()
}

fn scan(target: &str, cancel: &CancelToken) -> Effect {
    Effect::Scan {
        generation: 3,
        target: ScanTarget::parse(target).expect(target),
        partial: true,
        cancel: cancel.clone(),
    }
}

#[test]
fn scans_one_folder() {
    let actions = run_all(scan(r"C:\data", &CancelToken::new()));
    let [Action::ScanFinished { generation, output }] = actions.as_slice() else {
        panic!("one result");
    };
    assert_eq!(*generation, 3);
    assert!(!output.cancelled && !output.tree.is_joined());
    assert_eq!(output.parts.len(), 1);
}

#[test]
fn joins_several_drives_and_keeps_the_readable_ones() {
    let actions = run_all(scan("C: X: D:", &CancelToken::new()));
    let [Action::ScanFinished { output, .. }] = actions.as_slice() else {
        panic!("one result");
    };
    let tree = &output.tree;
    assert!(tree.is_joined());
    assert_eq!(tree.children(tree.root()).len(), 2);
    let failed: Vec<bool> = output.parts.iter().map(|p| p.failure.is_some()).collect();
    assert_eq!(failed, [false, true, false]);

    let actions = run_all(scan("X:", &CancelToken::new()));
    assert!(matches!(
        actions.as_slice(),
        [Action::ScanFailed { failure, .. }] if failure.detail == error()
    ));
}

#[test]
fn a_panic_becomes_an_action() {
    let actions = run_all(scan(r"C:\panic", &CancelToken::new()));
    let [Action::WorkerPanicked(work, detail)] = actions.as_slice() else {
        panic!("one report");
    };
    assert_eq!(*work, Work::Scan(3));
    assert_eq!(detail, "the disk is on fire");
    // The next scan still gets its turn.
    let actions = run_all(scan(r"C:\data", &CancelToken::new()));
    assert!(matches!(actions.as_slice(), [Action::ScanFinished { .. }]));
}

#[test]
fn cancelling_ends_a_scan_and_lets_the_next_one_start() {
    let backend = Arc::new(FakeBackend::default());
    let cancel = CancelToken::new();
    let (_, first) = start(&backend, scan(r"C:\slow", &cancel));
    // Counters arrive while the scan runs.
    let Ok(Action::Progress {
        generation: 3,
        progress,
    }) = first.recv_timeout(PATIENCE)
    else {
        panic!("a report");
    };
    assert_eq!(progress.fraction(), Some(0.5));
    let (_, second) = start(&backend, scan(r"C:\data", &CancelToken::new()));
    cancel.cancel();
    let last = first.iter().last();
    assert!(matches!(
        last,
        Some(Action::ScanFinished { output, .. }) if output.cancelled
    ));
    assert!(matches!(
        second.iter().last(),
        Some(Action::ScanFinished { output, .. }) if !output.cancelled
    ));
    assert!(!backend.overlapped.load(Ordering::SeqCst));
}

#[test]
fn a_cancelled_scan_of_several_drives_stops() {
    let cancel = CancelToken::new();
    cancel.cancel();
    let actions = run_all(scan("C: D:", &cancel));
    let [Action::ScanFinished { output, .. }] = actions.as_slice() else {
        panic!("one result");
    };
    assert!(output.cancelled && output.parts.is_empty());
}

fn subtree(name: &str) -> (Arc<Tree>, NodeId, Vec<Action>) {
    let mut tree = sample(r"C:\data");
    let root = tree.root();
    let at = dir(&mut tree, root, name);
    let tree = Arc::new(tree);
    let actions = run_all(Effect::ScanSubtree {
        generation: 4,
        tree: Arc::clone(&tree),
        at,
        cancel: CancelToken::new(),
    });
    (tree, at, actions)
}

#[test]
fn a_folder_is_replaced_or_removed() {
    let (tree, _, actions) = subtree("again");
    let [Action::SubtreeFinished { output, .. }] = actions.as_slice() else {
        panic!("one result");
    };
    let new = output.tree.as_ref().expect("a tree");
    assert_eq!(new.file_count(find(new, &["again"])), 4);
    assert_eq!(new.len(), tree.len() + 7);

    // The folder cannot be read because it is gone.
    let (tree, _, actions) = subtree("broken");
    let [Action::SubtreeFinished { output, .. }] = actions.as_slice() else {
        panic!("one result");
    };
    let new = output.tree.as_ref().expect("a tree");
    assert_eq!(new.len(), tree.len() - 1);
}

#[test]
fn partial_trees_wait_for_their_receipt() {
    let (sender, receiver) = mpsc::channel();
    let emitter = Emitter(Arc::new(Mutex::new(Box::new(move |action: Action| {
        sender.send(action).expect("the test is waiting");
    }))));
    let finished = Arc::new(Mutex::new(vec![sample(r"C:\")]));
    let sink = partial_sink(1, Some(wide("C: D:")), Arc::clone(&finished), emitter);
    let current = sample(r"D:\");
    sink(&current);
    sink(&current);
    let first = receiver.try_recv().expect("a partial tree");
    assert!(receiver.try_recv().is_err());
    let Action::PartialTree { tree, .. } = &first else {
        panic!("a partial tree");
    };
    assert_eq!(tree.children(tree.root()).len(), 2);
    assert_eq!(lock(&finished).len(), 1);
    drop(first);
    sink(&current);
    assert!(receiver.try_recv().is_ok());
}

#[test]
fn access_is_denied_if_any_drive_is() {
    let access = |target| {
        let target = ScanTarget::parse(target).expect(target);
        check_access(&FakeBackend::default(), &target)
    };
    assert_eq!(access("C:"), VolumeAccess::Granted);
    assert_eq!(access("C: D: E:"), VolumeAccess::Denied);
    assert_eq!(access("E:"), VolumeAccess::Irrelevant);
    assert_eq!(access(r"D:\data"), VolumeAccess::Irrelevant);
}

#[test]
fn prepares_a_new_tree() {
    let tree = Arc::new(sample(r"C:\data"));
    let actions = run_all(Effect::Adopt {
        ticket: 9,
        old: None,
        new: Arc::clone(&tree),
        view: Box::new(ViewSnapshot {
            expanded: Default::default(),
            selected: None,
            zoom: tree.root(),
            open_blocks: Arc::default(),
            sort: Sort::default(),
        }),
        filter: Filter::default(),
        derived: None,
    });
    let [
        Action::Adopted {
            ticket,
            view,
            derived,
        },
    ] = actions.as_slice()
    else {
        panic!("one result");
    };
    assert_eq!((*ticket, view.rows.len()), (9, 4));
    assert_eq!(
        (derived.large_files.len(), derived.extensions.len()),
        (4, 2)
    );
}

#[test]
fn deleted_items_leave_the_tree() {
    let tree = Arc::new(sample(r"C:\data"));
    let big = find(&tree, &["big"]);
    let small = find(&tree, &["small"]);
    let actions = run_all(Effect::Delete {
        plan: hawk_actions::plan(Vec::new(), How::Permanent).confirm(),
        tree: Arc::clone(&tree),
        nodes: vec![small, big],
        cancel: Arc::default(),
    });
    let [
        Action::DeleteProgress { done: 1 },
        Action::DeleteFinished {
            outcomes,
            tree: new,
        },
    ] = actions.as_slice()
    else {
        panic!("progress and a result");
    };
    assert_eq!(outcomes.len(), 1);
    let new = new.as_ref().expect("a smaller tree");
    let names: Vec<String> = new
        .children(new.root())
        .into_iter()
        .map(|id| new.name_lossy(id))
        .collect();
    assert_eq!(names, ["small", "note.txt"]);

    let gone = |names: &[&str]| Outcome::Deleted {
        path: tree.path_wide(find(&tree, names)),
    };
    let both = [gone(&["small"]), gone(&["big"])];
    let new = without_deleted(&tree, &[small, big], &both).expect("a smaller tree");
    assert_eq!(new.len(), 2);
    let kept = Outcome::Partial {
        path: tree.path_wide(big),
        error: String::new(),
    };
    assert!(without_deleted(&tree, &[big], &[kept]).is_none());
}

#[test]
fn only_the_newest_settings_are_written() {
    let backend = Arc::new(FakeBackend::default());
    let mut requests = Latest::default();
    let handles: Vec<_> = [false, true]
        .into_iter()
        .map(|show_free| {
            let effect = Effect::SaveSettings {
                latest: requests.next(),
                settings: Box::new(Settings {
                    show_free,
                    ..Settings::default()
                }),
            };
            start(&backend, effect).0
        })
        .collect();
    for handle in handles.into_iter().flatten() {
        handle.join().expect("no panic");
    }
    let saved = lock(&backend.saved);
    // On a very slow computer the first may be written before the second is requested.
    assert!(saved.last().is_some_and(|settings| settings.show_free));
}

#[test]
fn shell_actions_report_failures_only() {
    let path = PathBuf::from("x");
    assert!(run_all(Effect::OpenTerminal(path.clone())).is_empty());
    let actions = run_all(Effect::ShowInExplorer(path));
    assert!(matches!(
        actions.as_slice(),
        [Action::Failed(failure)] if failure.text == Text::ExplorerFailed
    ));
    let (handle, _) = start(&Arc::default(), Effect::CopyText(wide("a")));
    assert!(handle.is_none(), "the clipboard belongs to the UI thread");
    let actions = run_all(Effect::CopyText(wide("a")));
    assert!(matches!(actions.as_slice(), [Action::PathCopied]));
    let actions = run_all(Effect::CopyText(Vec::new()));
    assert!(matches!(actions.as_slice(), [Action::Failed(_)]));
}

#[test]
fn exports_never_replace_a_file() {
    let folder = std::env::temp_dir().join(format!("spacehawk-export-{}", std::process::id()));
    fs::create_dir_all(&folder).expect("create");
    let tree = sample(r"C:\data");
    for format in [ExportFormat::Csv, ExportFormat::Json] {
        let path = folder.join(format!("out.{}", format.extension()));
        export(&tree, format, &path, true).expect("export");
        let written = fs::read(&path).expect("read");
        assert!(!written.is_empty());
        let failure = export(&tree, format, &path, true).expect_err("it exists");
        assert_eq!(failure.text, Text::ExportExists);
        assert_eq!(fs::read(&path).expect("read"), written);
    }
    let missing = folder.join("missing").join("out.csv");
    let failure = export(&tree, ExportFormat::Csv, &missing, true).expect_err("no folder");
    assert_eq!(failure.text, Text::ExportFailed);
    fs::remove_dir_all(&folder).expect("clean up");
}

#[test]
fn suggests_a_name_with_the_time() {
    let now = UNIX_EPOCH + Duration::from_secs(1_738_315_800);
    let name = suggest_export(None, ExportFormat::Csv, now);
    assert_eq!(name, "spacehawk-20250131-0930.csv");
}
