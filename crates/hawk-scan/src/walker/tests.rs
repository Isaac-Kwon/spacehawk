//! Walker tests against an in-memory file system, so they run on every platform.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hawk_model::{NodeFlags, NodeId, NodeKind, Tree};
use hawk_platform::fs::{EntryInfo, Listing, attr};

use super::Walker;
use crate::estimate::ClusterSource;
use crate::source::DirSource;
use crate::{CancelToken, Progress, ScanError, ScanOptions, ScanResult, Scanner};

#[derive(Clone)]
struct Entry {
    name: String,
    size: u64,
    attributes: u32,
    is_dir: bool,
    is_link: bool,
}

impl Entry {
    fn info(&self) -> EntryInfo {
        EntryInfo {
            name: OsString::from(&self.name),
            attributes: self.attributes,
            size: self.size,
            modified: 1,
            created: 1,
            is_dir: self.is_dir,
            is_link: self.is_link,
        }
    }
}

fn file(name: &str, size: u64) -> Entry {
    with_attributes(name, size, attr::ARCHIVE)
}

fn with_attributes(name: &str, size: u64, attributes: u32) -> Entry {
    Entry {
        name: name.to_string(),
        size,
        attributes,
        is_dir: false,
        is_link: false,
    }
}

fn dir(name: &str) -> Entry {
    Entry {
        is_dir: true,
        ..with_attributes(name, 0, attr::DIRECTORY)
    }
}

fn link(name: &str, is_dir: bool) -> Entry {
    Entry {
        is_dir,
        is_link: true,
        ..with_attributes(name, 0, attr::REPARSE_POINT)
    }
}

fn root() -> PathBuf {
    std::path::absolute(std::env::temp_dir().join("spacehawk-fake-root")).expect("absolute")
}

#[derive(Default)]
struct Fake {
    dirs: HashMap<PathBuf, Vec<Entry>>,
    /// Exact allocation sizes; other files report their size rounded up to `cluster`.
    exact: HashMap<PathBuf, u64>,
    /// What folders say about themselves, where the listing of the parent lags behind.
    own_modified: HashMap<PathBuf, u64>,
    /// Folders with an entry that cannot be read.
    damaged: Vec<PathBuf>,
    cluster: Option<u64>,
    file_system: Option<&'static str>,
    cancel_at: Option<(PathBuf, CancelToken)>,
    /// Cancels during the given allocation size query, counted from 1.
    cancel_at_query: Option<(usize, CancelToken)>,
    listed: Mutex<Vec<PathBuf>>,
    queried: Mutex<Vec<PathBuf>>,
}

impl Fake {
    fn with(mut self, path: &Path, entries: Vec<Entry>) -> Self {
        self.dirs.insert(path.to_path_buf(), entries);
        self
    }
}

impl DirSource for &Fake {
    fn list(&self, path: &Path) -> io::Result<Listing> {
        self.listed.lock().expect("lock").push(path.to_path_buf());
        if let Some((at, token)) = &self.cancel_at
            && at == path
        {
            token.cancel();
        }
        let entries = self
            .dirs
            .get(path)
            .ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))?;
        Ok(Listing {
            entries: entries.iter().map(Entry::info).collect(),
            entry_errors: u32::from(self.damaged.iter().any(|damaged| damaged == path)),
        })
    }

    fn stat(&self, path: &Path) -> io::Result<EntryInfo> {
        if self.dirs.contains_key(path) {
            Ok(EntryInfo {
                modified: self.own_modified.get(path).copied().unwrap_or(1),
                ..dir("root").info()
            })
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }

    fn allocation_size(&self, path: &Path) -> Option<u64> {
        let queries = {
            let mut queried = self.queried.lock().expect("lock");
            queried.push(path.to_path_buf());
            queried.len()
        };
        if let Some((at, token)) = &self.cancel_at_query
            && *at == queries
        {
            token.cancel();
        }
        if let Some(&size) = self.exact.get(path) {
            return Some(size);
        }
        let cluster = self.cluster?;
        let name = path.file_name()?.to_str()?;
        let entry = self
            .dirs
            .get(path.parent()?)?
            .iter()
            .find(|entry| entry.name == name)?;
        entry.size.checked_next_multiple_of(cluster)
    }

    fn file_system(&self, _path: &Path) -> Option<String> {
        self.file_system.map(str::to_string)
    }
}

fn scan_with(fake: &Fake, threads: usize, cancel: &CancelToken) -> ScanResult {
    scan_at(&root(), fake, threads, cancel)
}

fn scan_at(root: &Path, fake: &Fake, threads: usize, cancel: &CancelToken) -> ScanResult {
    let result = Walker::new(fake)
        .scan(root, &ScanOptions { threads }, cancel, &Progress::default())
        .expect("scan");
    result.tree.check_invariants().expect("invariants");
    result
}

fn scan(fake: &Fake) -> ScanResult {
    scan_with(fake, 4, &CancelToken::new())
}

fn find(tree: &Tree, path: &[&str]) -> NodeId {
    path.iter().fold(tree.root(), |node, name| {
        tree.children(node)
            .into_iter()
            .find(|&child| tree.name_lossy(child) == *name)
            .expect("node exists")
    })
}

/// Every node by path, for comparing trees built in different orders.
fn snapshot(tree: &Tree) -> BTreeMap<String, (NodeFlags, u64, u64)> {
    let mut nodes = BTreeMap::new();
    let mut stack = vec![tree.root()];
    while let Some(node) = stack.pop() {
        nodes.insert(
            tree.path_lossy(node, '/'),
            (
                tree.flags(node),
                tree.total_logical(node),
                tree.total_allocated(node),
            ),
        );
        stack.extend(tree.children(node));
    }
    nodes
}

fn sample() -> Fake {
    let root = root();
    Fake {
        file_system: Some("NTFS"),
        ..Fake::default()
    }
    .with(
        &root,
        vec![
            dir("sub"),
            dir("locked"),
            file("big.bin", 10_000),
            file("tiny.txt", 10),
            file("empty", 0),
            with_attributes("cloud.iso", 1 << 30, attr::RECALL_ON_DATA_ACCESS),
            with_attributes("disk.vhdx", 1 << 30, attr::SPARSE_FILE),
            with_attributes("unknown.sparse", 5000, attr::SPARSE_FILE),
            link("back", true),
            link("shortcut", false),
            Entry {
                attributes: attr::DIRECTORY | attr::REPARSE_POINT,
                ..dir("other-reparse")
            },
        ],
    )
    .with(
        &root.join("sub"),
        vec![file("inner.bin", 4096), link("up", true)],
    )
    // Listings that must never be asked for.
    .with(&root.join("back"), vec![file("loop", 1)])
    .with(&root.join("sub").join("up"), vec![file("loop", 1)])
    .with(&root.join("other-reparse"), vec![file("loop", 1)])
}

fn sample_with_exact() -> Fake {
    let mut fake = sample();
    fake.exact.insert(root().join("disk.vhdx"), 131_072);
    fake
}

/// Whatever could not be read must not look like an empty folder.
#[test]
fn only_folders_that_were_read_completely_are_reported_as_empty() {
    // Not in the temporary folder, which is a place of programs.
    let root =
        std::path::absolute(if cfg!(windows) { r"C:\data" } else { "/data" }).expect("absolute");
    let mut fake = Fake::default().with(
        &root,
        vec![
            dir("empty"),
            dir("locked"),
            dir("damaged"),
            dir("outer"),
            link("link", true),
        ],
    );
    for name in ["empty", "damaged", "outer/inner"] {
        fake = fake.with(&root.join(name), Vec::new());
    }
    fake = fake.with(&root.join("outer"), vec![dir("inner"), dir("locked too")]);
    fake.damaged.push(root.join("damaged"));
    let result = scan_at(&root, &fake, 4, &CancelToken::new());
    let tree = &result.tree;
    assert_eq!(result.stats.entry_errors, 1);
    let flags = |name| tree.flags(find(tree, &[name]));
    assert_eq!(flags("damaged"), NodeFlags::ENTRIES_MISSING);
    assert_eq!(flags("locked"), NodeFlags::UNREADABLE);
    let mut found: Vec<NodeId> = hawk_model::empty::empty_folders(tree, 10)
        .entries
        .iter()
        .map(|entry| entry.id)
        .collect();
    found.sort();
    assert_eq!(
        found,
        [find(tree, &["empty"]), find(tree, &["outer", "inner"])]
    );
}

#[test]
fn totals_counts_and_special_entries() {
    let fake = sample_with_exact();
    let result = scan(&fake);
    let tree = &result.tree;

    assert_eq!(result.volume.cluster_size, 4096);
    assert_eq!(result.volume.cluster_source, ClusterSource::Assumed);
    assert_eq!(result.volume.ntfs, Some(true));
    assert!(result.estimated);
    // big 12288, disk 131072, unknown.sparse 8192, inner 4096.
    assert_eq!(tree.total_allocated(tree.root()), 155_648);
    assert_eq!(
        tree.total_logical(tree.root()),
        10_000 + 10 + (2 << 30) + 5000 + 4096
    );
    assert_eq!(result.stats.files, 7);
    assert_eq!(result.stats.dirs, 3);
    assert_eq!(result.stats.links, 3);
    assert_eq!(result.stats.online_only, 1);
    assert_eq!(result.stats.exact_queries, 2);
    assert!(!result.stats.cancelled);

    let tiny = find(tree, &["tiny.txt"]);
    assert_eq!(tree.own_allocated(tiny), 0);
    assert!(tree.flags(tiny).contains(NodeFlags::RESIDENT_GUESS));

    let cloud = find(tree, &["cloud.iso"]);
    assert_eq!(tree.own_allocated(cloud), 0);
    assert!(tree.flags(cloud).contains(NodeFlags::ONLINE_ONLY));

    let disk = find(tree, &["disk.vhdx"]);
    assert_eq!(tree.own_allocated(disk), 131_072);
    assert!(!tree.flags(disk).contains(NodeFlags::ESTIMATED));
    let failed = find(tree, &["unknown.sparse"]);
    assert_eq!(tree.own_allocated(failed), 8192);
    assert!(tree.flags(failed).contains(NodeFlags::ESTIMATED));

    let queried = fake.queried.lock().expect("lock");
    assert!(!queried.contains(&root().join("cloud.iso")));
}

#[test]
fn links_are_never_followed() {
    let fake = sample();
    let result = scan(&fake);
    let tree = &result.tree;
    for path in [&["back"][..], &["sub", "up"], &["other-reparse"]] {
        let node = find(tree, path);
        assert_eq!(tree.kind(node), NodeKind::Dir);
        assert!(tree.children(node).is_empty());
        assert_eq!(tree.total_allocated(node), 0);
    }
    assert!(tree.flags(find(tree, &["back"])).contains(NodeFlags::LINK));
    assert!(
        tree.flags(find(tree, &["shortcut"]))
            .contains(NodeFlags::LINK)
    );
    assert!(
        tree.flags(find(tree, &["other-reparse"]))
            .contains(NodeFlags::REPARSE_OTHER)
    );
    let listed = fake.listed.lock().expect("lock");
    for path in [
        root().join("back"),
        root().join("sub").join("up"),
        root().join("other-reparse"),
    ] {
        assert!(!listed.contains(&path));
    }
}

#[test]
fn unreadable_folders_are_recorded() {
    let fake = sample();
    let progress = Progress::default();
    let result = Walker::new(&fake)
        .scan(
            &root(),
            &ScanOptions::default(),
            &CancelToken::new(),
            &progress,
        )
        .expect("scan");
    assert_eq!(result.skipped.len(), 1);
    let skipped = result.skipped.first().expect("one");
    assert_eq!(skipped.path, root().join("locked"));
    assert!(skipped.access_denied);
    let node = find(&result.tree, &["locked"]);
    assert!(result.tree.flags(node).contains(NodeFlags::UNREADABLE));
    assert_eq!(progress.skipped(), 1);
    assert_eq!(progress.files(), result.stats.files);
    assert_eq!(progress.dirs(), result.stats.dirs);
}

#[test]
fn unreadable_root_is_an_error() {
    let fake = Fake::default();
    let error = Walker::new(&fake).scan(
        &root(),
        &ScanOptions::default(),
        &CancelToken::new(),
        &Progress::default(),
    );
    assert!(matches!(error, Err(ScanError::RootUnreadable { .. })));
}

#[test]
fn cluster_size_is_the_gcd_of_allocation_sizes() {
    let root = root();
    let fake = Fake {
        cluster: Some(8192),
        ..Fake::default()
    }
    .with(&root, vec![dir("deeper"), file("a", 65_536)])
    .with(
        &root.join("deeper"),
        vec![file("b", 70_000), file("c", 1000)],
    );
    let result = scan(&fake);
    assert_eq!(result.volume.cluster_source, ClusterSource::Inferred);
    assert_eq!(result.volume.cluster_size, 8192);
    assert_eq!(result.volume.ntfs, None);
    assert_eq!(
        result
            .tree
            .own_allocated(find(&result.tree, &["deeper", "c"])),
        8192
    );
}

#[test]
fn cancel_stops_the_scan() {
    let token = CancelToken::new();
    let mut fake = Fake::default();
    let mut path = root();
    let mut stop = path.clone();
    for level in 0..500 {
        fake = fake.with(&path, vec![dir("d")]);
        path = path.join("d");
        if level == 100 {
            stop = path.clone();
        }
    }
    fake.cancel_at = Some((stop, token.clone()));
    let result = scan_with(&fake, 4, &token);
    assert!(result.stats.cancelled);
    assert!(result.stats.dirs < 200);

    let done = CancelToken::new();
    done.cancel();
    let result = scan_with(&sample(), 2, &done);
    assert!(result.stats.cancelled);
    assert_eq!(result.tree.len(), 1);
}

#[test]
fn wide_folder() {
    let entries = (0..50_000)
        .map(|index| {
            let mut entry = file("", 5000);
            entry.name = format!("file-{index:05}.dat");
            entry
        })
        .collect();
    let fake = Fake::default().with(&root(), entries);
    let result = scan(&fake);
    assert_eq!(result.stats.files, 50_000);
    assert_eq!(
        result.tree.total_allocated(result.tree.root()),
        50_000 * 8192
    );
}

#[test]
fn deep_tree() {
    let mut fake = Fake::default();
    let mut path = root();
    for _ in 0..2000 {
        fake = fake.with(&path, vec![dir("d"), file("f", 1)]);
        path = path.join("d");
    }
    fake = fake.with(&path, Vec::new());
    let result = scan(&fake);
    assert_eq!(result.stats.dirs, 2000);
    assert_eq!(result.tree.total_allocated(result.tree.root()), 2000 * 4096);
    assert!(result.skipped.is_empty());
}

#[test]
fn same_result_for_any_thread_count() {
    let root = root();
    let mut fake = sample_with_exact();
    let mut top = Vec::new();
    for a in 0..40 {
        let name = format!("d{a}");
        let path = root.join("sub").join(&name);
        top.push(dir(&name));
        let mut inner = Vec::new();
        for b in 0..10 {
            let child = format!("e{b}");
            fake = fake.with(&path.join(&child), vec![file("f", a * 1000 + b)]);
            inner.push(dir(&child));
        }
        fake = fake.with(&path, inner);
    }
    fake = fake.with(&root.join("sub"), top);
    let one = scan_with(&fake, 1, &CancelToken::new());
    let eight = scan_with(&fake, 8, &CancelToken::new());
    assert_eq!(snapshot(&one.tree), snapshot(&eight.tree));
    assert_eq!(one.skipped, eight.skipped);
    assert_eq!(one.volume, eight.volume);
    assert_eq!(
        (one.stats.files, one.stats.dirs, one.stats.links),
        (eight.stats.files, eight.stats.dirs, eight.stats.links)
    );
}

#[test]
fn the_root_has_its_own_attributes_and_times() {
    let result = scan(&sample());
    let tree = &result.tree;
    let root = tree.root();
    assert_eq!(tree.attributes(root), attr::DIRECTORY);
    assert_eq!((tree.modified(root), tree.created(root)), (1, 1));
}

#[test]
fn a_folder_has_the_time_it_reports_itself() {
    let path = root().join("sub");
    let mut fake = Fake::default()
        .with(&root(), vec![dir("sub"), dir("denied")])
        .with(&path, vec![file("a", 1)]);
    fake.own_modified.insert(path, 7);
    let tree = scan(&fake).tree;
    assert_eq!(tree.modified(find(&tree, &["sub"])), 7);
    // Without an answer the listing has to do.
    assert_eq!(tree.modified(find(&tree, &["denied"])), 1);
}

#[test]
fn cancel_stops_sizing_the_files_of_one_folder() {
    let token = CancelToken::new();
    let entries = (0..1000)
        .map(|index| with_attributes(&format!("f{index}"), 1, attr::COMPRESSED))
        .collect();
    let mut fake = Fake::default().with(&root(), entries);
    fake.cancel_at_query = Some((5, token.clone()));
    let result = scan_with(&fake, 4, &token);
    assert!(result.stats.cancelled);
    assert_eq!(fake.queried.lock().expect("lock").len(), 5);
}

/// A folder `endless` whose listing ends only when the walker asks to stop. It cancels
/// the scan itself as soon as that listing has begun.
struct Endless {
    token: CancelToken,
    /// Listings of the folder that end normally first.
    normal: usize,
    visits: AtomicUsize,
}

impl DirSource for Endless {
    fn list(&self, _path: &Path) -> io::Result<Listing> {
        panic!("the walker must be able to interrupt a listing");
    }

    fn list_until(&self, path: &Path, stop: &dyn Fn() -> bool) -> io::Result<Option<Listing>> {
        if path == root() {
            return Ok(Some(Listing {
                entries: vec![dir("endless").info()],
                entry_errors: 0,
            }));
        }
        if self.visits.fetch_add(1, Ordering::SeqCst) < self.normal {
            return Ok(Some(Listing::default()));
        }
        self.token.cancel();
        let started = Instant::now();
        while !stop() {
            assert!(started.elapsed() < Duration::from_secs(10), "not stopped");
        }
        Ok(None)
    }

    fn stat(&self, _path: &Path) -> io::Result<EntryInfo> {
        Ok(dir("root").info())
    }

    fn allocation_size(&self, _path: &Path) -> Option<u64> {
        None
    }
}

#[test]
fn cancel_interrupts_a_listing() {
    // The cluster size probe lists the folder first, then a worker does.
    for (normal, nodes) in [(0, 1), (1, 2)] {
        let token = CancelToken::new();
        let source = Endless {
            token: token.clone(),
            normal,
            visits: AtomicUsize::new(0),
        };
        let result = Walker::new(source)
            .scan(
                &root(),
                &ScanOptions { threads: 2 },
                &token,
                &Progress::default(),
            )
            .expect("scan");
        assert!(result.stats.cancelled);
        assert_eq!(result.tree.len(), nodes);
        assert!(result.skipped.is_empty());
    }
}

#[test]
fn partial_results_are_valid_trees() {
    let mut fake = sample();
    let mut path = root().join("sub");
    for _ in 0..200 {
        fake = fake.with(&path, vec![dir("d"), file("f", 5000)]);
        path = path.join("d");
    }
    fake = fake.with(&path, Vec::new());

    let received: Arc<Mutex<Vec<Tree>>> = Arc::default();
    let sink = Arc::clone(&received);
    let progress = Progress::with_partial(Duration::ZERO, move |tree| {
        sink.lock().expect("lock").push(tree.clone());
    });
    let result = Walker::new(&fake)
        .scan(
            &root(),
            &ScanOptions::default(),
            &CancelToken::new(),
            &progress,
        )
        .expect("scan");

    let received = received.lock().expect("lock");
    assert!(!received.is_empty());
    let mut previous = 0;
    for tree in received.iter() {
        tree.check_invariants().expect("invariants");
        assert!(tree.len() >= previous && tree.len() <= result.tree.len());
        previous = tree.len();
    }
    // The root, "sub", "locked" and the 200 folders below "sub".
    assert_eq!(progress.done(), 203);
    assert_eq!(progress.total_hint(), 0);
}
