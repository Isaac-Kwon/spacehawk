#![forbid(unsafe_code)]
//! The MFT scanner on volumes built in memory, valid and damaged.

mod mft_builder;

use std::collections::BTreeMap;
use std::path::Path;

use hawk_model::empty::empty_folders;
use hawk_model::synth::Rng;
use hawk_model::{NodeFlags, NodeId, NodeKind, Tree};
use hawk_scan::mft::MftScanner;
use hawk_scan::{
    CancelToken, NtfsSummary, Progress, ScanError, ScanOptions, ScanResult, Scanner, scan_best,
};
use mft_builder::*;

const CLUSTER: u64 = 4096;

fn scan_with(image: Vec<u8>, threads: usize) -> Result<ScanResult, ScanError> {
    MftScanner::from_bytes(image).scan(
        Path::new("image"),
        &ScanOptions { threads },
        &CancelToken::new(),
        &Progress::default(),
    )
}

fn scan(image: Image) -> ScanResult {
    let result = scan_with(image.bytes, 2).expect("the image is valid");
    result.tree.check_invariants().expect("invariants");
    assert!(!result.estimated && !result.stats.cancelled);
    result
}

fn summary(result: &ScanResult) -> &NtfsSummary {
    result.ntfs.as_ref().expect("an NTFS summary")
}

/// Every node below the root by path: its own logical and allocated size and its flags.
fn listing(tree: &Tree) -> BTreeMap<String, (u64, u64, NodeFlags)> {
    let mut found = BTreeMap::new();
    let mut pending: Vec<(NodeId, String)> = vec![(tree.root(), String::new())];
    while let Some((id, path)) = pending.pop() {
        for child in tree.children(id) {
            let mut name = format!("{path}{}", tree.name_lossy(child));
            if tree.kind(child) == NodeKind::Dir {
                name.push('/');
                pending.push((child, name.clone()));
            }
            let facts = (
                tree.own_logical(child),
                tree.own_allocated(child),
                tree.flags(child),
            );
            assert!(found.insert(name, facts).is_none(), "duplicate path");
        }
    }
    found
}

fn expect(result: &ScanResult, expected: &[(&str, u64, u64, NodeFlags)]) {
    let expected: BTreeMap<String, _> = expected
        .iter()
        .map(|&(path, logical, allocated, flags)| (path.to_string(), (logical, allocated, flags)))
        .collect();
    assert_eq!(listing(&result.tree), expected);
}

fn has_lost_entries(result: &ScanResult) -> bool {
    let tree = &result.tree;
    tree.flags(tree.root()).contains(NodeFlags::ENTRIES_LOST)
}

fn find(tree: &Tree, name: &str) -> NodeId {
    let mut pending = vec![tree.root()];
    while let Some(id) = pending.pop() {
        if tree.name_lossy(id) == name {
            return id;
        }
        pending.extend(tree.children(id));
    }
    panic!("{name} is not in the tree");
}

const PLAIN: NodeFlags = NodeFlags(0);

#[test]
fn reads_files_of_every_kind_from_a_fragmented_mft() {
    let mut image = Image::new(Layout::default());
    // Records 32 and up are in the second fragment, 48 and up in the third.
    image.put(
        50,
        &Record::dir(3).name(ROOT, WIN32, "docs").stored(
            (INDEX_ALLOCATION, "$I30"),
            0,
            0,
            8192,
            &[(Some(200), 2)],
        ),
    );
    image.put(30, &Record::dir(1).name((50, 3), WIN32, "하위 폴더"));
    image.put(
        33,
        &Record::file(1)
            .name((30, 1), WIN32, "보고서.txt")
            .data(5000, &[(Some(210), 1), (Some(100), 1)]),
    );
    image.put(
        24,
        &Record::file(9)
            .name((50, 3), WIN32, "tiny.txt")
            .resident(DATA, "", b"inside the record"),
    );
    image.put(
        25,
        &Record::file(1)
            .name((50, 3), POSIX, "streams.bin")
            .data(100, &[(Some(220), 1)])
            .stored((DATA, "extra"), 0, 0, 9000, &[(Some(230), 3)])
            .stored((EA, ""), 0, 0, 4000, &[(Some(240), 1)])
            .resident(DATA, "note", b"small"),
    );
    image.put(
        26,
        &Record::file(1)
            .attributes(0x220)
            .name(ROOT, WIN32, "sparse.vhdx")
            .stored(
                (DATA, ""),
                SPARSE,
                0,
                1 << 30,
                &[(Some(250), 2), (None, (1 << 18) - 3), (Some(252), 1)],
            ),
    );
    image.put(
        27,
        &Record::file(1)
            .attributes(0x820)
            .name(ROOT, WIN32, "packed.log")
            .stored(
                (DATA, ""),
                COMPRESSED,
                0,
                60_000,
                &[(Some(260), 5), (None, 11)],
            ),
    );
    let result = scan(image);
    expect(
        &result,
        &[
            ("docs/", 0, 2 * CLUSTER, PLAIN),
            ("docs/하위 폴더/", 0, 0, PLAIN),
            ("docs/하위 폴더/보고서.txt", 5000, 2 * CLUSTER, PLAIN),
            ("docs/tiny.txt", 17, 0, PLAIN),
            ("docs/streams.bin", 100, 5 * CLUSTER, PLAIN),
            ("sparse.vhdx", 1 << 30, 3 * CLUSTER, NodeFlags::SPARSE),
            ("packed.log", 60_000, 5 * CLUSTER, NodeFlags::COMPRESSED),
        ],
    );
    let tree = &result.tree;
    assert_eq!(tree.name_lossy(tree.root()), "image");
    let tiny = find(tree, "tiny.txt");
    assert_eq!(
        (tree.created(tiny), tree.modified(tiny)),
        (CREATED, MODIFIED)
    );
    assert_eq!(tree.attributes(tiny), 0x20);
    // The folder bit is not stored in the record, and "no attributes" reads as NORMAL.
    assert_eq!(tree.attributes(find(tree, "docs")), 0x10);

    let stats = &result.stats;
    assert_eq!((stats.files, stats.dirs, stats.links), (5, 2, 0));
    assert_eq!(
        *summary(&result),
        NtfsSummary {
            mft_allocated: 16 * CLUSTER,
            // $MFT and one cluster of $Bitmap.
            metadata_allocated: 17 * CLUSTER,
            records_total: 64,
            records_in_use: 11,
            bad_records: 0,
            orphans: 0,
            hard_links_deduplicated: 0,
            free_clusters: Some(509 - USED_CLUSTERS),
            cluster_size: CLUSTER,
            total_bytes: 509 * CLUSTER,
        }
    );
}

#[test]
fn counts_a_file_with_several_names_once() {
    let mut image = Image::new(Layout::default());
    image.put(24, &Record::dir(1).name(ROOT, WIN32, "a"));
    image.put(25, &Record::dir(1).name(ROOT, WIN32, "b"));
    image.put(
        26,
        &Record::file(1)
            // The first name is stale, so the size goes to the next one.
            .name((24, 9), WIN32, "stale.dll")
            .name((25, 1), DOS, "LONGNA~1.DLL")
            .name((25, 1), WIN32, "long name.dll")
            .name((24, 1), POSIX, "other.dll")
            .data(4096, &[(Some(100), 1)]),
    );
    // An 8.3 name alone is better than no name.
    image.put(
        27,
        &Record::file(1)
            .name(ROOT, DOS, "ONLY~1.TXT")
            .resident(DATA, "", b"x"),
    );
    let result = scan(image);
    expect(
        &result,
        &[
            ("a/", 0, 0, PLAIN),
            ("a/other.dll", 0, 0, NodeFlags::HARD_LINK),
            ("b/", 0, 0, PLAIN),
            ("b/long name.dll", 4096, CLUSTER, PLAIN),
            ("ONLY~1.TXT", 1, 0, PLAIN),
            ("Orphaned items/", 0, 0, PLAIN),
            ("Orphaned items/stale.dll", 0, 0, NodeFlags::HARD_LINK),
        ],
    );
    assert_eq!(summary(&result).hard_links_deduplicated, 2);
    assert_eq!(result.tree.total_allocated(result.tree.root()), CLUSTER);
}

#[test]
fn joins_extension_records_before_and_after_their_base() {
    let mut image = Image::new(Layout::default());
    let base = (40, 2);
    // The attribute list itself is outside the record.
    image.put(
        40,
        &Record::file(2)
            .stored((ATTRIBUTE_LIST, ""), 0, 0, 96, &[(Some(300), 1)])
            .name(ROOT, WIN32, "big.vhdx"),
    );
    image.put(
        24,
        &Record::extension(7, base).data(20 * CLUSTER, &[(Some(310), 4)]),
    );
    image.put(
        60,
        &Record::extension(1, base)
            .stored((DATA, ""), 0, 4, 0, &[(Some(330), 16)])
            .name(ROOT, WIN32, "link.vhdx"),
    );
    // Its base record has been reused since.
    image.put(
        25,
        &Record::extension(1, (40, 1)).data(5, &[(Some(400), 9)]),
    );
    // A folder whose name is in an extension record.
    image.put(41, &Record::dir(1));
    image.put(
        42,
        &Record::extension(1, (41, 1)).name(ROOT, WIN32, "folder"),
    );
    image.put(
        43,
        &Record::file(1)
            .name((41, 1), WIN32, "inner")
            .resident(DATA, "", b""),
    );
    let result = scan(image);
    expect(
        &result,
        &[
            ("big.vhdx", 20 * CLUSTER, 21 * CLUSTER, PLAIN),
            ("link.vhdx", 0, 0, NodeFlags::HARD_LINK),
            ("folder/", 0, 0, PLAIN),
            ("folder/inner", 0, 0, PLAIN),
        ],
    );
    assert_eq!(summary(&result).bad_records, 1);
}

/// `$MFT` describes only its first fragment in its base record; the others are found
/// through extension records, the second of which lies in the second fragment.
#[test]
fn follows_the_attribute_list_of_the_mft() {
    let list = [
        list_entry(STANDARD_INFORMATION, 0, (0, 1)),
        list_entry(DATA, 0, (0, 1)),
        list_entry(DATA, 8, (15, 1)),
        list_entry(DATA, 12, (40, 1)),
    ]
    .concat();
    for resident in [true, false] {
        let mut image = Image::new(Layout::default());
        let base = Record::file(1);
        let base = if resident {
            base.resident(ATTRIBUTE_LIST, "", &list)
        } else {
            image.put_cluster(300, &list);
            let len = list.len() as u64;
            base.stored((ATTRIBUTE_LIST, ""), 0, 0, len, &[(Some(300), 1)])
        };
        let bytes = image.layout.mft_bytes();
        image.put(
            0,
            &base.name(ROOT, WIN32, "$MFT").data(bytes, &[(Some(16), 8)]),
        );
        let tail = |first_vcn, lcn| {
            Record::extension(1, (0, 1)).stored((DATA, ""), 0, first_vcn, 0, &[(Some(lcn), 4)])
        };
        image.put(15, &tail(8, 40));
        image.put(40, &tail(12, 30));
        image.put(
            63,
            &Record::file(1)
                .name(ROOT, WIN32, "last")
                .resident(DATA, "", b"!"),
        );
        let result = scan(image.clone());
        expect(&result, &[("last", 1, 0, PLAIN)]);
        let list_clusters = u64::from(!resident);
        assert_eq!(
            summary(&result).mft_allocated,
            (16 + list_clusters) * CLUSTER
        );

        // Without the second extension record the MFT is incomplete. That is an error,
        // not a smaller result.
        image.put(40, &Record::file(1));
        assert!(scan_with(image.bytes, 1).is_err());
    }
}

#[test]
fn collects_entries_without_a_folder() {
    let mut image = Image::new(Layout::default());
    let file = |parent, name| {
        Record::file(1)
            .name(parent, WIN32, name)
            .data(1, &[(Some(100), 1)])
    };
    image.put(24, &Record::dir(4).name(ROOT, WIN32, "dir"));
    image.put(25, &file((24, 4), "fine"));
    image.put(26, &file((24, 3), "wrong sequence"));
    image.put(27, &file((62, 1), "missing parent"));
    image.put(28, &file((25, 1), "parent is a file"));
    image.put(29, &file((1 << 40, 1), "parent far away"));
    image.put(30, &Record::file(1).data(1, &[(Some(101), 1)]));
    // A cycle of three with a folder and a file hanging on it, and one of one.
    image.put(40, &Record::dir(1).name((42, 1), WIN32, "x"));
    image.put(41, &Record::dir(1).name((40, 1), WIN32, "y"));
    image.put(42, &Record::dir(1).name((41, 1), WIN32, "z"));
    image.put(35, &Record::dir(1).name((41, 1), WIN32, "side"));
    image.put(43, &file((35, 1), "deep"));
    image.put(44, &Record::dir(1).name((44, 1), WIN32, "self"));
    let result = scan(image);
    let expected = [
        "Orphaned items/",
        "Orphaned items/Unnamed record 30",
        "Orphaned items/missing parent",
        "Orphaned items/parent far away",
        "Orphaned items/parent is a file",
        "Orphaned items/self/",
        "Orphaned items/wrong sequence",
        "Orphaned items/x/",
        "Orphaned items/x/y/",
        "Orphaned items/x/y/side/",
        "Orphaned items/x/y/side/deep",
        "Orphaned items/x/y/z/",
        "dir/",
        "dir/fine",
    ];
    let found: Vec<String> = listing(&result.tree).into_keys().collect();
    assert_eq!(found, expected);
    assert_eq!(summary(&result).orphans, 7);
    assert!(has_lost_entries(&result));
    assert_eq!(result.tree.total_allocated(result.tree.root()), 7 * CLUSTER);
}

#[test]
fn leaves_out_and_counts_damaged_records() {
    let mut image = Image::new(Layout::default());
    image.put(24, &Record::file(1).name(ROOT, WIN32, "good"));
    image.put(25, &Record::file(1).name(ROOT, WIN32, "torn"));
    image.put(26, &Record::file(1).name(ROOT, WIN32, "no signature"));
    image.put(27, &Record::file(1).name(ROOT, WIN32, "bad attribute"));
    let at = image.position(25 * 1024 + 1022);
    image.bytes[at] ^= 0xFF;
    let at = image.position(26 * 1024);
    image.bytes[at] = b'B';
    // The length of the first attribute.
    let at = image.position(27 * 1024 + 0x38 + 4);
    image.bytes[at] = 1;
    let result = scan(image);
    expect(&result, &[("good", 0, 0, PLAIN)]);
    assert_eq!(summary(&result).bad_records, 3);
    assert!(has_lost_entries(&result));
}

/// The folder of a file whose record is damaged looks empty, and must not be reported so.
#[test]
fn a_damaged_record_leaves_no_folder_known_to_be_empty() {
    let image = || {
        let mut image = Image::new(Layout::default());
        image.put(24, &Record::dir(1).name(ROOT, WIN32, "folder"));
        image.put(25, &Record::file(1).name((24, 1), WIN32, "precious"));
        image.put(26, &Record::dir(1).name(ROOT, WIN32, "empty"));
        image
    };
    let healthy = scan(image());
    let found = empty_folders(&healthy.tree, 10);
    let names: Vec<String> = found
        .entries
        .iter()
        .map(|entry| healthy.tree.name_lossy(entry.id))
        .collect();
    assert_eq!(names, ["empty"]);

    let mut damaged = image();
    let at = damaged.position(25 * 1024 + 1022);
    damaged.bytes[at] ^= 0xFF;
    let result = scan(damaged);
    assert_eq!(result.tree.file_count(result.tree.root()), 0);
    let found = empty_folders(&result.tree, 10);
    assert!(found.lost && found.entries.is_empty());
}

#[test]
fn supports_other_sector_cluster_and_record_sizes() {
    let layouts = [
        // "4K native" disks.
        Layout {
            sector: 4096,
            record: 4096,
            mft: vec![(16, 30), (60, 20), (50, 6)],
            ..Layout::default()
        },
        Layout {
            sector: 4096,
            ..Layout::default()
        },
        // Records larger than a cluster, broken up by the fragmentation.
        Layout {
            cluster: 512,
            mft: vec![(101, 21), (201, 1), (151, 41), (211, 33)],
            ..Layout::default()
        },
        Layout {
            cluster: 65536,
            total_clusters: 24,
            mft: vec![(7, 1)],
            ..Layout::default()
        },
    ];
    for layout in layouts {
        let (sector, cluster) = (layout.sector, layout.cluster as u64);
        let mut image = Image::new(layout);
        image.put(30, &Record::dir(1).name(ROOT, WIN32, "dir"));
        for number in [24, 25, 26, 31, 46, 47] {
            let name = format!("file{number}");
            let record = Record::file(1)
                .name((30, 1), WIN32, &name)
                .data(1, &[(Some(20), 2)]);
            image.put(number, &record);
        }
        let mft_bytes = image.layout.mft_bytes();
        let result = scan(image);
        let context = format!("sector {sector}, cluster {cluster}");
        assert_eq!(result.stats.files, 6, "{context}");
        let tree = &result.tree;
        assert_eq!(
            tree.total_allocated(find(tree, "dir")),
            12 * cluster,
            "{context}"
        );
        let summary = summary(&result);
        assert_eq!(summary.mft_allocated, mft_bytes, "{context}");
        assert_eq!((summary.orphans, summary.bad_records), (0, 0), "{context}");
        assert!(!has_lost_entries(&result), "{context}");
        assert_eq!(result.volume.cluster_size, cluster, "{context}");
    }
}

#[test]
fn marks_links_and_online_only_files_without_following_them() {
    let mut image = Image::new(Layout::default());
    let reparse = |record: Record, tag: u32| record.resident(REPARSE_POINT, "", &tag.to_le_bytes());
    let file = |name| Record::file(1).attributes(0x420).name(ROOT, WIN32, name);
    let dir = |name| Record::dir(1).attributes(0x400).name(ROOT, WIN32, name);
    image.put(24, &reparse(dir("junction"), 0xA000_0003));
    image.put(
        25,
        &reparse(file("symlink"), 0xA000_000C).resident(DATA, "", b""),
    );
    let hole = [(None, 50)];
    let cloud = |name| reparse(file(name), 0x9000_601A);
    image.put(
        26,
        &cloud("online").stored((DATA, ""), SPARSE, 0, 200_000, &hole),
    );
    image.put(27, &cloud("local").data(4000, &[(Some(100), 1)]));
    image.put(
        28,
        &Record::file(1)
            .attributes(0x1000)
            .name(ROOT, WIN32, "offline")
            .resident(DATA, "", b""),
    );
    // Compressed by the overlay filter: the data is in a named stream.
    image.put(
        29,
        &reparse(file("system.dll"), 0x8000_0017)
            .stored((DATA, ""), SPARSE, 0, 200_000, &hole)
            .stored((DATA, "WofCompressedData"), 0, 0, 7000, &[(Some(110), 2)]),
    );
    let result = scan(image);
    let sparse_online = NodeFlags::SPARSE
        .union(NodeFlags::ONLINE_ONLY)
        .union(NodeFlags::REPARSE_OTHER);
    let wof = NodeFlags::SPARSE.union(NodeFlags::COMPRESSED);
    expect(
        &result,
        &[
            ("junction/", 0, 0, NodeFlags::LINK),
            ("symlink", 0, 0, NodeFlags::LINK),
            ("online", 200_000, 0, sparse_online),
            ("local", 4000, CLUSTER, NodeFlags::REPARSE_OTHER),
            ("offline", 0, 0, NodeFlags::ONLINE_ONLY),
            ("system.dll", 200_000, 2 * CLUSTER, wof),
        ],
    );
    let stats = &result.stats;
    assert_eq!((stats.files, stats.dirs), (4, 0));
    assert_eq!((stats.links, stats.online_only), (2, 2));
}

#[test]
fn counts_the_files_of_ntfs_itself_apart() {
    let mut image = Image::new(Layout::default());
    // The clusters of `$BadClus` are one hole as large as the volume.
    image.put(
        8,
        &Record::file(8).name(ROOT, WIN32, "$BadClus").stored(
            (DATA, "$Bad"),
            0,
            0,
            509 * CLUSTER,
            &[(None, 509)],
        ),
    );
    image.put(
        2,
        &Record::file(2)
            .name(ROOT, WIN32, "$LogFile")
            .data(1, &[(Some(300), 10)]),
    );
    image.put(24, &Record::dir(1).name((11, 11), WIN32, "$RmMetadata"));
    image.put(
        25,
        &Record::file(1)
            .name((24, 1), WIN32, "$Repair")
            .data(1, &[(Some(320), 3)]),
    );
    image.put(
        26,
        &Record::file(1).name((11, 11), WIN32, "$UsnJrnl").stored(
            (DATA, "$J"),
            SPARSE,
            0,
            1 << 30,
            &[(None, 9), (Some(330), 7)],
        ),
    );
    let result = scan(image);
    expect(&result, &[]);
    assert_eq!(summary(&result).metadata_allocated, 37 * CLUSTER);
    assert_eq!(summary(&result).orphans, 0);
}

#[test]
fn uses_the_mirror_if_the_first_record_is_damaged() {
    let mut image = Image::new(Layout::default());
    image.put(24, &Record::file(1).name(ROOT, WIN32, "file"));
    image.mirror();
    let start = image.position(0);
    image.bytes[start] = 0xFF;
    let result = scan(image);
    expect(&result, &[("file", 0, 0, PLAIN)]);
    assert_eq!(summary(&result).bad_records, 1);
    assert_eq!(summary(&result).mft_allocated, 16 * CLUSTER);
    assert_eq!(summary(&result).metadata_allocated, 17 * CLUSTER);
}

#[test]
fn refuses_volumes_that_cannot_be_read_completely() {
    let good = Image::new(Layout::default());
    let truncated = good.bytes[..35 * 4096].to_vec();
    let mut not_ntfs = good.clone();
    not_ntfs.bytes[3] = b'X';
    let mut no_root = good.clone();
    no_root.put(5, &Record::file(5).name(ROOT, WIN32, "."));
    let mut overlap = good.clone();
    let runs = [(Some(16), 8), (Some(20), 8)];
    overlap.put(0, &Record::file(1).data(good.layout.mft_bytes(), &runs));
    let mut hole = good.clone();
    let runs = [(Some(16), 8), (None, 8)];
    hole.put(0, &Record::file(1).data(good.layout.mft_bytes(), &runs));
    let mut short = good.clone();
    short.put(
        0,
        &Record::file(1).data(good.layout.mft_bytes(), &[(Some(16), 8)]),
    );
    let mut outside = good.clone();
    let runs = [(Some(16), 8), (Some(505), 8)];
    outside.put(0, &Record::file(1).data(good.layout.mft_bytes(), &runs));
    let mut endless = good.clone();
    // A size no machine could hold, on a volume that claims to be large enough.
    endless.bytes[0x28..0x30].copy_from_slice(&(u64::MAX >> 1).to_le_bytes());
    endless.put(0, &Record::file(1).data(1 << 43, &[(Some(16), 1 << 31)]));
    for (what, image) in [
        ("truncated", truncated),
        ("not NTFS", not_ntfs.bytes),
        ("no root folder", no_root.bytes),
        ("overlapping fragments", overlap.bytes),
        ("hole", hole.bytes),
        ("too few runs", short.bytes),
        ("run outside the volume", outside.bytes),
        ("endless", endless.bytes),
        ("empty", Vec::new()),
    ] {
        let result = scan_with(image, 2);
        assert!(
            matches!(result, Err(ScanError::RootUnreadable { .. })),
            "{what}"
        );
    }
}

/// An MFT of several chunks with folders in random order, scanned with different numbers
/// of threads.
#[test]
fn large_scans_do_not_depend_on_the_number_of_threads() {
    const FILES: usize = 6000;
    const DIRS: usize = 300;
    let seed = 0x5EED_0F17;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    let layout = Layout {
        total_clusters: 2100,
        mft: vec![(1000, 700), (30, 900)],
        ..Layout::default()
    };
    let mut image = Image::new(layout);
    let mut numbers: Vec<usize> = (24..24 + FILES + DIRS).collect();
    for index in (1..numbers.len()).rev() {
        numbers.swap(index, rng.below(index as u64 + 1) as usize);
    }
    let (dirs, files) = numbers.split_at(DIRS);
    for (index, &number) in dirs.iter().enumerate() {
        let parent = match rng.below(index as u64 + 1) as usize {
            0 => ROOT,
            other => (dirs[other - 1] as u64, 1),
        };
        let name = format!("dir{index}");
        image.put(number, &Record::dir(1).name(parent, WIN32, &name));
    }
    let mut clusters = 0;
    for (index, &number) in files.iter().enumerate() {
        let parent = dirs[rng.below(DIRS as u64) as usize] as u64;
        let size = 1 + rng.below(9);
        clusters += size;
        let record = Record::file(1)
            .name((parent, 1), WIN32, &format!("파일{index}.txt"))
            .data(size, &[(Some(rng.below(2000)), size)]);
        image.put(number, &record);
    }

    let progress = Progress::default();
    let one = MftScanner::from_bytes(image.bytes.clone())
        .scan(
            Path::new("image"),
            &ScanOptions { threads: 1 },
            &CancelToken::new(),
            &progress,
        )
        .expect("valid image");
    let many = scan_with(image.bytes, 9).expect("valid image");
    assert_eq!((one.stats.files, one.stats.dirs), (6000, 300));
    assert_eq!(summary(&one).orphans, 0);
    let tree = &one.tree;
    tree.check_invariants().expect("invariants");
    assert_eq!(tree.total_allocated(tree.root()), clusters * CLUSTER);
    assert_eq!(listing(tree), listing(&many.tree));
    assert_eq!(one.ntfs, many.ntfs);
    assert_eq!((progress.done(), progress.total_hint()), (6400, 6400));
    // Files of NTFS itself are included: $MFT and $Bitmap.
    assert_eq!(progress.files(), 6002);
}

/// Damaged parents can chain any number of folders. Adding one costs a step per ancestor,
/// so the chain is broken up instead of taking for ever.
#[test]
fn limits_the_depth_of_folders() {
    const FOLDERS: u64 = 20_000;
    let mut image = Image::new(Layout {
        total_clusters: 5100,
        mft: vec![(16, 5006)],
        ..Layout::default()
    });
    for number in 24..24 + FOLDERS {
        let parent = if number == 24 { ROOT } else { (number - 1, 1) };
        image.put(number as usize, &Record::dir(1).name(parent, WIN32, "d"));
    }
    let result = scan(image);
    assert_eq!(result.stats.dirs, FOLDERS);
    assert_eq!(summary(&result).orphans, 1);
}

#[test]
fn a_cancelled_scan_returns_at_once() {
    let mut image = Image::new(Layout::default());
    image.put(24, &Record::file(1).name(ROOT, WIN32, "file"));
    let cancel = CancelToken::new();
    cancel.cancel();
    let result = MftScanner::from_bytes(image.bytes)
        .scan(
            Path::new("image"),
            &ScanOptions::default(),
            &cancel,
            &Progress::default(),
        )
        .expect("cancelling is not an error");
    assert!(result.stats.cancelled);
    assert_eq!(result.tree.len(), 1);
}

#[test]
fn reads_image_files_and_leaves_folders_to_the_walker() {
    let dir = std::env::temp_dir().join(format!("spacehawk-mft-test-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("create a test folder");
    let path = dir.join("volume.img");
    let mut image = Image::new(Layout::default());
    image.put(24, &Record::file(1).name(ROOT, WIN32, "file"));
    std::fs::write(&path, &image.bytes).expect("write the image");

    let options = ScanOptions::default();
    let (cancel, progress) = (CancelToken::new(), Progress::default());
    let scanned = MftScanner::from_image(&path).scan(&path, &options, &cancel, &progress);
    let refused = MftScanner::new().scan(&dir, &options, &cancel, &progress);
    let walked = scan_best(&dir, &options, &cancel, &progress);
    std::fs::remove_dir_all(&dir).expect("remove the test folder");

    expect(&scanned.expect("image scan"), &[("file", 0, 0, PLAIN)]);
    assert!(refused.is_err(), "a folder is not a drive");
    let walked = walked.expect("walk");
    assert!(walked.estimated && walked.ntfs.is_none() && walked.fallback.is_none());
    assert_eq!(walked.stats.files, 1);
}

/// Scans a damaged image. It may fail, but what it returns must be consistent and no
/// larger than the image can account for.
fn exercise(bytes: Vec<u8>, context: &str) {
    // The smallest attribute holding a name takes more than 64 bytes.
    let most = bytes.len() / 64 + 16;
    if let Ok(result) = scan_with(bytes, 2) {
        assert!(result.tree.len() <= most, "{context}: too many nodes");
        if let Err(problem) = result.tree.check_invariants() {
            panic!("{context}: {problem}");
        }
    }
}

/// A small volume with every feature the scanner knows.
fn varied_image() -> Image {
    let mut image = Image::new(Layout {
        cluster: 1024,
        total_clusters: 256,
        mft: vec![(16, 32), (70, 16), (50, 16)],
        ..Layout::default()
    });
    let list = [list_entry(DATA, 0, (0, 1)), list_entry(DATA, 32, (15, 1))].concat();
    let bytes = image.layout.mft_bytes();
    image.put(
        0,
        &Record::file(1)
            .resident(ATTRIBUTE_LIST, "", &list)
            .data(bytes, &[(Some(16), 32)]),
    );
    image.put(
        15,
        &Record::extension(1, (0, 1)).stored(
            (DATA, ""),
            0,
            32,
            0,
            &[(Some(70), 16), (Some(50), 16)],
        ),
    );
    image.mirror();
    for number in 24..40u64 {
        let parent = if number == 24 {
            ROOT
        } else {
            (number / 2 + 12, 1)
        };
        let name = format!("dir{number}");
        image.put(number as usize, &Record::dir(1).name(parent, WIN32, &name));
    }
    for number in 40..60 {
        let parent = (24 + number % 16, 1);
        let record = Record::file(1)
            .name(parent, WIN32, &format!("file{number}"))
            .name((24, 1), POSIX, &format!("link{number}"))
            .stored((DATA, ""), SPARSE, 0, 9000, &[(Some(number), 2), (None, 7)])
            .resident(DATA, "ads", b"text");
        image.put(number as usize, &record);
    }
    image.put(
        60,
        &Record::extension(1, (45, 1)).name((30, 1), WIN32, "more"),
    );
    image
}

#[test]
fn survives_mutated_images() {
    let seed = 0x5EED_0F75;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    let image = varied_image();
    let healthy = scan(image.clone());
    assert_eq!(summary(&healthy).orphans, 0);
    assert_eq!(healthy.stats.files, 41);
    for round in 0..3000 {
        let mut damaged = image.clone();
        for _ in 0..=rng.below(12) {
            let at = match rng.below(8) {
                // The boot sector.
                0 => rng.below(0x50) as usize,
                // The record of $MFT.
                1 => damaged.position(rng.below(0x200) as usize),
                // The used part of any record.
                _ => damaged.position((rng.below(64) * 1024 + rng.below(0x180)) as usize),
            };
            let value = rng.next_u64().to_le_bytes();
            let width = 1 << rng.below(4);
            damaged.bytes[at..at + width].copy_from_slice(&value[..width]);
        }
        exercise(damaged.bytes, &format!("seed {seed:#x}, round {round}"));
    }
}

#[test]
fn survives_random_contents() {
    let seed = 0x5EED_0F80;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    let image = varied_image();
    for round in 0..300 {
        let mut random = image.clone();
        // Whole records, or everything but the boot sector and the start of the MFT.
        let everything = rng.below(2) == 0;
        for number in 1..64 {
            if everything || rng.below(4) == 0 {
                let at = random.position(number * 1024);
                for byte in &mut random.bytes[at..at + 1024] {
                    *byte = rng.next_u64().to_le_bytes()[0];
                }
                // With a signature the parser goes further.
                if rng.below(2) == 0 {
                    random.bytes[at..at + 4].copy_from_slice(b"FILE");
                }
            }
        }
        exercise(random.bytes, &format!("seed {seed:#x}, round {round}"));
    }
    for round in 0..300 {
        let len = rng.below(100_000) as usize;
        let noise: Vec<u8> = (0..len).map(|_| rng.next_u64().to_le_bytes()[0]).collect();
        exercise(noise, &format!("seed {seed:#x}, noise {round}"));
    }
}
