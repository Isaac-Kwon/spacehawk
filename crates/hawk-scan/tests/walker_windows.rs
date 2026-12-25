#![forbid(unsafe_code)]
#![cfg(windows)]
//! The directory walker on a real Windows file system. Everything happens inside a
//! temporary folder that the test creates and removes.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::{symlink_dir, symlink_file};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use hawk_model::{NodeFlags, NodeId, Tree};
use hawk_platform::{fs::name_to_wide, launch, winrt};
use hawk_scan::walker::scan_path;
use hawk_scan::{CancelToken, Progress, ScanOptions};

/// Removes the folder it names. `remove_dir_all` removes links, not their targets.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "spacehawk-walker-test-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create scratch folder");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            println!("could not remove {}: {error}", self.0.display());
        }
    }
}

fn write(path: &Path, len: usize) {
    let mut file = fs::File::create(path).expect("create file");
    file.write_all(&vec![0xA5; len]).expect("write file");
    file.sync_all().expect("flush file");
}

fn find(tree: &Tree, root: &Path, path: &Path) -> NodeId {
    let relative = path.strip_prefix(root).expect("below the root");
    relative.components().fold(tree.root(), |node, component| {
        let Component::Normal(name) = component else {
            panic!("unexpected component in {}", path.display());
        };
        let wide = name_to_wide(name);
        tree.children(node)
            .into_iter()
            .find(|&child| tree.name_wide(child) == wide)
            .unwrap_or_else(|| panic!("{} is missing", path.display()))
    })
}

fn count_named(tree: &Tree, name: &str) -> usize {
    let mut count = 0;
    let mut stack = vec![tree.root()];
    while let Some(node) = stack.pop() {
        count += usize::from(tree.name_lossy(node) == name);
        stack.extend(tree.children(node));
    }
    count
}

#[test]
fn walks_a_real_folder() {
    let scratch = Scratch::new();
    let root = std::path::absolute(&scratch.0).expect("absolute");
    let mut files = Vec::new();
    let mut dirs = 0_u64;
    let mut links = Vec::new();

    for len in [0, 10, 500, 1000, 4096, 5000, 100_000, 1_000_000] {
        let path = root.join(format!("size-{len}.bin"));
        write(&path, len);
        files.push(path);
    }

    let hard = root.join("hard-link.bin");
    fs::hard_link(root.join("size-100000.bin"), &hard).expect("hard link");
    files.push(hard);

    let target = root.join("target");
    fs::create_dir(&target).expect("create target");
    dirs += 1;
    let behind = target.join("behind.bin");
    write(&behind, 8192);
    files.push(behind);

    let junction = root.join("junction");
    launch::make_junction(&junction, &target).expect("junction");
    links.push(junction);
    // A junction to an ancestor must not make the walker loop.
    let cycle = target.join("cycle");
    launch::make_junction(&cycle, &root).expect("junction to the root");
    links.push(cycle);

    let file_link = root.join("file-link.bin");
    match symlink_file(root.join("size-5000.bin"), &file_link) {
        Ok(()) => links.push(file_link),
        Err(error) => println!("file symlink skipped: {error}"),
    }
    let dir_link = root.join("dir-link");
    match symlink_dir(&target, &dir_link) {
        Ok(()) => links.push(dir_link),
        Err(error) => println!("directory symlink skipped: {error}"),
    }

    let streams = root.join("streams.bin");
    write(&streams, 8192);
    let mut stream = OsString::from(&streams);
    stream.push(":extra");
    write(Path::new(&stream), 5000);
    files.push(streams.clone());

    let korean = root.join("한글 파일.bin");
    write(&korean, 6000);
    files.push(korean);

    let mut long = root.clone();
    while long.as_os_str().len() <= 300 {
        long.push("long-folder-name-0123456789-0123456789-0123456789");
        fs::create_dir(&long).expect("create long folder");
        dirs += 1;
    }
    let deep = long.join("deep.bin");
    write(&deep, 12_000);
    files.push(deep.clone());

    let sparse = root.join("sparse.bin");
    write(&sparse, 65_536);
    launch::set_sparse_flag(&sparse).expect("sparse flag");
    let handle = OpenOptions::new()
        .write(true)
        .open(&sparse)
        .expect("open sparse file");
    handle.set_len(16 << 20).expect("extend sparse file");
    handle.sync_all().expect("flush sparse file");
    drop(handle);
    launch::deallocate_range(&sparse, 65_536, (16 << 20) - 65_536).expect("deallocate");
    files.push(sparse.clone());

    let result = scan_path(
        &root,
        &ScanOptions::default(),
        &CancelToken::new(),
        &Progress::default(),
    )
    .expect("scan");
    let tree = &result.tree;
    tree.check_invariants().expect("invariants");
    println!(
        "cluster size {} ({}), ntfs {:?}",
        result.volume.cluster_size, result.volume.cluster_source, result.volume.ntfs
    );

    assert!(result.skipped.is_empty(), "{:?}", result.skipped);
    assert_eq!(result.stats.files, files.len() as u64);
    assert_eq!(result.stats.dirs, dirs);
    assert_eq!(result.stats.links, links.len() as u64);
    assert_eq!(count_named(tree, "behind.bin"), 1);

    for link in &links {
        let node = find(tree, &root, link);
        assert!(tree.flags(node).contains(NodeFlags::LINK), "{link:?}");
        assert!(tree.children(node).is_empty(), "{link:?}");
        assert_eq!(tree.total_allocated(node), 0, "{link:?}");
    }

    for path in &files {
        // `find` also checks that the name round-trips.
        let node = find(tree, &root, path);
        let logical = fs::metadata(path).expect("metadata").len();
        assert_eq!(tree.own_logical(node), logical, "{path:?}");
        let allocated = tree.own_allocated(node);
        match winrt::file_allocation_size(path) {
            // Windows adds the alternate streams of a file to its allocation size. The
            // walker cannot see streams, so its estimate is short by exactly the two
            // clusters of `:extra`. The MFT scanner counts them.
            Ok(measured) if *path == streams => {
                assert_eq!(allocated, 8192, "{path:?}");
                assert_eq!(measured, allocated + 8192, "{path:?}");
            }
            Ok(measured) if logical >= 4096 => {
                assert_eq!(allocated, measured, "{path:?}");
            }
            Ok(measured) => println!(
                "small file of {logical} bytes: estimated {allocated}, measured {measured}"
            ),
            // WinRT does not accept every long path.
            Err(error) if *path == deep => println!("long path not measured: {error}"),
            Err(error) => panic!("cannot measure {}: {error}", path.display()),
        }
    }

    let node = find(tree, &root, &sparse);
    assert!(tree.flags(node).contains(NodeFlags::SPARSE));
    assert!(!tree.flags(node).contains(NodeFlags::ESTIMATED));
    assert!(tree.own_allocated(node) < tree.own_logical(node));
}
