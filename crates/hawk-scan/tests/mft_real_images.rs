#![forbid(unsafe_code)]
//! Compares the MFT scanner with the ntfs-3g tools on images made by them.
//!
//! `ci/make-ntfs-images.sh` makes the images and describes the files next to them. The
//! variable `SPACEHAWK_NTFS_IMAGES` names their folder; without it nothing is compared.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use hawk_scan::mft::MftScanner;
use hawk_scan::{CancelToken, Progress, ScanOptions, Scanner};

const VARIABLE: &str = "SPACEHAWK_NTFS_IMAGES";

#[test]
fn agrees_with_ntfs_3g() {
    let Some(folder) = std::env::var_os(VARIABLE).map(PathBuf::from) else {
        println!("SKIPPED: {VARIABLE} is not set");
        return;
    };
    let mut images: Vec<PathBuf> = fs::read_dir(&folder)
        .expect("the image folder can be listed")
        .map(|entry| entry.expect("a folder entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "img"))
        .collect();
    images.sort();
    assert!(!images.is_empty(), "no images in {}", folder.display());
    for image in &images {
        compare(image);
    }
}

fn text(image: &Path, extension: &str) -> String {
    let path = image.with_extension(extension);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The first number after `key` in the output of `ntfsinfo -m`.
fn number(info: &str, key: &str) -> Option<u64> {
    let line = info
        .lines()
        .find_map(|line| line.trim().strip_prefix(key))?;
    line.split_whitespace().next()?.parse().ok()
}

fn compare(image: &Path) {
    let context = image.display();
    let result = MftScanner::from_image(image)
        .scan(
            image,
            &ScanOptions::default(),
            &CancelToken::new(),
            &Progress::default(),
        )
        .unwrap_or_else(|error| panic!("{context}: {error}"));
    let tree = &result.tree;
    tree.check_invariants()
        .unwrap_or_else(|problem| panic!("{context}: {problem}"));
    let summary = result.ntfs.as_ref().expect("an NTFS summary");
    println!(
        "{context}: {} files, {summary:?}, {:?}",
        result.stats.files, result.stats.elapsed
    );
    assert_eq!((summary.bad_records, summary.orphans), (0, 0), "{context}");

    let found: BTreeMap<String, (u64, u64)> = tree
        .children(tree.root())
        .into_iter()
        .map(|id| {
            let sizes = (tree.own_logical(id), tree.own_allocated(id));
            (tree.name_lossy(id), sizes)
        })
        .collect();
    let expected: BTreeMap<String, (u64, u64)> = text(image, "files")
        .lines()
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            let mut size = || fields.next().and_then(|field| field.parse().ok());
            let sizes = size().zip(size()).expect("two sizes");
            (fields.next().expect("a name").to_string(), sizes)
        })
        .collect();
    assert_eq!(found, expected, "{context}");

    let names: BTreeSet<String> = found.into_keys().collect();
    let listed: BTreeSet<String> = text(image, "ls")
        .lines()
        .filter(|line| !line.is_empty() && *line != ".")
        .map(str::to_string)
        .collect();
    assert_eq!(names, listed, "{context}");

    let info = text(image, "info");
    assert_eq!(
        number(&info, "Cluster Size:"),
        Some(summary.cluster_size),
        "{context}"
    );
    match number(&info, "Free Clusters:") {
        Some(free) => assert_eq!(summary.free_clusters, Some(free), "{context}"),
        None => println!("{context}: ntfsinfo printed no number of free clusters"),
    }
}
