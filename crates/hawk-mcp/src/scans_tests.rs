use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use hawk_model::{Tree, names};
use hawk_scan::ScanStats;
use hawk_scan::estimate::{ClusterSource, VolumeFacts};

use super::*;

/// Far longer than any test needs, so that only a hanging one gets there.
const LONG: Duration = Duration::from_secs(30);

/// A folder that is deleted at the end of the test.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("hawk-mcp-scans-{}-{count}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).expect("create a temporary folder");
        Self(path)
    }

    fn folder(&self, name: &str) -> String {
        let path = self.0.join(name);
        fs::create_dir_all(&path).expect("create a folder");
        path.to_str().expect("Unicode").to_string()
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn result_of(root: &Path, cancelled: bool) -> ScanResult {
    ScanResult {
        tree: Tree::new(&names::wide(&root.to_string_lossy())),
        root_path: root.to_path_buf(),
        skipped: Vec::new(),
        volume: VolumeFacts {
            cluster_size: 4096,
            cluster_source: ClusterSource::Assumed,
            ntfs: None,
            file_record_size: 1024,
        },
        stats: ScanStats {
            cancelled,
            ..ScanStats::default()
        },
        estimated: true,
        ntfs: None,
        fallback: None,
    }
}

/// Set at the latest at the end of the test, so that the threads of `deaf` scans end.
struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Scans that a test controls: `slow*` runs until it is cancelled or released, `deaf*`
/// until it is released, `fail*` fails, `panic*` panics, and others finish at once.
struct Fake {
    scans: Scans,
    release: Release,
    /// Scans told to stop.
    cancelled: Arc<AtomicU32>,
}

impl Fake {
    fn new(limits: Limits) -> Self {
        let release = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicU32::new(0));
        let (released, count) = (Arc::clone(&release), Arc::clone(&cancelled));
        let scans = Scans::with(Access::default(), limits, move |root, cancel, progress| {
            let name = root.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with("fail") {
                return Err(ScanError::RootUnreadable {
                    path: root.to_path_buf(),
                    reason: "simulated".to_string(),
                });
            }
            assert!(!name.starts_with("panic"), "simulated panic");
            let mut stopped = false;
            if name.starts_with("slow") || name.starts_with("deaf") {
                progress.set_total_hint(10);
                progress.add_done(3);
                while !released.load(Ordering::SeqCst) && !stopped {
                    stopped = cancel.is_cancelled() && name.starts_with("slow");
                    thread::sleep(Duration::from_millis(1));
                }
            }
            if stopped {
                count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(result_of(root, stopped))
        });
        Self {
            scans,
            release: Release(release),
            cancelled,
        }
    }

    fn release(&self) {
        self.release.0.store(true, Ordering::SeqCst);
    }

    fn start(&self, folder: &str) -> String {
        self.scans.start(folder).expect("started").0.id
    }

    fn end(&self, id: &str) -> View {
        let view = self.scans.wait(id, LONG, &|_| false).expect("known");
        assert!(!matches!(view.state, State::Running(_)), "{id} hangs");
        view
    }

    /// Scans `folder` to the end.
    fn run(&self, folder: &str) -> String {
        let id = self.start(folder);
        self.end(&id);
        id
    }

    fn error(&self, id: &str) -> String {
        self.scans.result(id).err().expect("no result")
    }
}

#[test]
fn a_real_folder_is_scanned() {
    let temp = TempFolder::new();
    let folder = temp.folder("a");
    fs::write(temp.0.join("a").join("file"), [1; 5000]).expect("write");
    let scans = Scans::new(Access::default());
    let (view, _) = scans.start(&folder).expect("started");
    assert_eq!((view.id.as_str(), &view.path), ("scan-1", &folder));
    assert!(view.started > UNIX_EPOCH_TICKS);
    let view = scans.wait("scan-1", LONG, &|_| false).expect("known");
    let State::Done(result) = view.state else {
        panic!("not finished");
    };
    assert_eq!(result.stats.files, 1);
    let tree = &result.tree;
    assert_eq!(tree.total_logical(tree.root()), 5000);
    assert!(Arc::ptr_eq(&result, &scans.result("scan-1").expect("kept")));
}

#[test]
fn folders_that_are_refused_start_nothing() {
    let fake = Fake::new(LIMITS);
    assert!(fake.scans.start("relative").is_err());
    assert!(fake.scans.start("//server/share").is_err());
    let error = fake.error("scan-1");
    assert!(error.contains("start a scan first"), "{error}");
}

#[test]
fn a_running_scan_can_be_watched() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let id = fake.start(&temp.folder("slow"));
    let asked = AtomicU32::new(0);
    let view = fake
        .scans
        .wait(&id, LONG, &|view| {
            asked.fetch_add(1, Ordering::SeqCst);
            // Another call must not be blocked by this one.
            assert!(fake.scans.result(&id).is_err());
            matches!(view.state, State::Running(counters) if counters.steps == Some((3, 10)))
        })
        .expect("known");
    assert!(matches!(view.state, State::Running(_)));
    assert!(asked.load(Ordering::SeqCst) > 0);

    let view = fake
        .scans
        .wait(&id, Duration::ZERO, &|_| false)
        .expect("known");
    assert!(matches!(view.state, State::Running(_)));
    let error = fake.error(&id);
    assert!(error.contains("scan_status"), "{error}");

    fake.release();
    assert!(matches!(fake.end(&id).state, State::Done(_)));
}

#[test]
fn the_same_folder_is_not_scanned_twice_at_once() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let folder = temp.folder("slow");
    let id = fake.start(&folder);
    assert_eq!(fake.start(&folder), id);
    assert_eq!(fake.start(&format!("{folder}/.")), id);
    fake.release();
    fake.end(&id);
    // A finished scan may be out of date, so another one is made.
    assert_eq!(fake.run(&folder), "scan-2");
}

#[test]
fn only_two_scans_run_at_once() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    fake.run(&temp.folder("a"));
    fake.start(&temp.folder("slow1"));
    fake.start(&temp.folder("slow2"));
    let error = fake.scans.start(&temp.folder("b")).err().expect("too many");
    assert!(
        error.contains("scan-2") && error.contains("scan-3"),
        "{error}"
    );
    assert!(!error.contains("scan-1"), "{error}");

    fake.scans.close("scan-2").expect("known");
    assert_eq!(fake.run(&temp.folder("b")), "scan-4");
}

#[test]
fn failures_and_panics_are_reported() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let failed = fake.run(&temp.folder("fail"));
    let error = fake.error(&failed);
    assert!(error.contains("simulated"), "{error}");
    let panicked = fake.run(&temp.folder("panic"));
    let error = fake.error(&panicked);
    assert!(error.contains("simulated panic"), "{error}");
    assert!(matches!(fake.end(&panicked).state, State::Failed(_)));
}

#[test]
fn closing_cancels_a_running_scan_and_forgets_a_finished_one() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let slow = fake.start(&temp.folder("slow"));
    let view = fake.scans.close(&slow).expect("known");
    assert!(matches!(view.state, State::Cancelled));
    let error = fake.error(&slow);
    assert!(error.contains("cancelled"), "{error}");

    let done = fake.run(&temp.folder("a"));
    let view = fake.scans.close(&done).expect("known");
    assert!(matches!(view.state, State::Done(_)));
    let error = fake.error(&done);
    assert!(
        error.contains("dropped") && error.contains("again"),
        "{error}"
    );
    assert!(fake.scans.close(&done).is_err());
}

#[test]
fn a_scan_that_does_not_stop_is_left_behind() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let folder = temp.folder("deaf");
    let id = fake.start(&folder);
    let view = fake.scans.close(&id).expect("known");
    assert!(matches!(view.state, State::Running(_)));
    let error = fake.error(&id);
    assert!(error.contains("being cancelled"), "{error}");

    // It does not stand in for a new scan, and what it finds in the end is not kept.
    let second = fake.start(&folder);
    assert_ne!(second, id);
    fake.release();
    assert!(matches!(fake.end(&id).state, State::Cancelled));
    assert!(matches!(fake.end(&second).state, State::Done(_)));
}

#[test]
fn hanging_scans_block_others_only_when_there_are_many() {
    let temp = TempFolder::new();
    let limits = Limits {
        running: 1,
        threads: 2,
        ..LIMITS
    };
    let fake = Fake::new(limits);
    for folder in ["deaf1", "deaf2"] {
        let id = fake.start(&temp.folder(folder));
        fake.scans.close(&id).expect("known");
    }
    let error = fake.scans.start(&temp.folder("a")).err().expect("full");
    assert!(error.contains("does not answer"), "{error}");
}

#[test]
fn a_folder_that_is_missing_fails_in_the_background() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let missing = temp.0.join("missing");
    let id = fake.start(missing.to_str().expect("Unicode"));
    assert!(matches!(fake.end(&id).state, State::Failed(_)));
    let error = fake.error(&id);
    assert!(error.contains("there is no folder"), "{error}");
}

#[test]
fn the_least_recently_used_results_are_dropped() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let folder = temp.folder("a");
    for _ in 0..4 {
        fake.run(&folder);
    }
    assert!(fake.scans.result("scan-1").is_ok());
    fake.run(&folder);
    let error = fake.error("scan-2");
    assert!(error.contains("dropped"), "{error}");
    for id in ["scan-1", "scan-3", "scan-4", "scan-5"] {
        assert!(fake.scans.result(id).is_ok(), "{id}");
    }

    for unknown in ["scan-6", "scan-0", "scan-02", "scan-+2", "2", "", "scan-x"] {
        let error = fake.error(unknown);
        assert!(error.contains("scan-1, scan-3, scan-4, scan-5"), "{error}");
    }
}

#[test]
fn memory_is_bounded_but_the_newest_result_stays() {
    let temp = TempFolder::new();
    let fake = Fake::new(Limits {
        finished_bytes: 1,
        ..LIMITS
    });
    let first = fake.run(&temp.folder("a"));
    assert!(fake.scans.result(&first).is_ok());
    let second = fake.run(&temp.folder("b"));
    assert!(fake.error(&first).contains("dropped"));
    assert!(fake.scans.result(&second).is_ok());
}

#[test]
fn failures_are_bounded_and_do_not_displace_results() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    let done = fake.run(&temp.folder("a"));
    let folder = temp.folder("fail");
    for _ in 0..=LIMITS.ended {
        fake.run(&folder);
    }
    assert!(fake.scans.result(&done).is_ok());
    assert!(fake.error("scan-2").contains("dropped"));
    assert!(fake.error("scan-3").contains("simulated"));
}

#[test]
fn dropping_the_registry_cancels_everything() {
    let temp = TempFolder::new();
    let fake = Fake::new(LIMITS);
    fake.start(&temp.folder("slow1"));
    fake.start(&temp.folder("slow2"));
    // Releasing the scans would end them as well, so only the registry goes away.
    let Fake {
        scans,
        release,
        cancelled,
    } = fake;
    let shared = Arc::downgrade(&scans.shared);
    drop(scans);
    let began = Instant::now();
    while cancelled.load(Ordering::SeqCst) < 2 && began.elapsed() < LONG {
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(cancelled.load(Ordering::SeqCst), 2);
    assert!(!release.0.load(Ordering::SeqCst));
    while shared.strong_count() > 0 && began.elapsed() < LONG {
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(shared.strong_count(), 0);
}
