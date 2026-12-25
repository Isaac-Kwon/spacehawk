use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::names::wide;
use crate::synth::{self, Rng};

const INFO: SnapshotInfo = SnapshotInfo {
    taken: 133_000_000_000_000_000,
    estimated: true,
    complete: false,
};

fn add(tree: &mut Tree, parent: NodeId, name: &[u16], kind: NodeKind, size: u64) -> NodeId {
    add_flagged(tree, parent, name, kind, size, NodeFlags::default())
}

/// Adds a node whose other fields are all different from 0 and from each other.
fn add_flagged(
    tree: &mut Tree,
    parent: NodeId,
    name: &[u16],
    kind: NodeKind,
    size: u64,
    flags: NodeFlags,
) -> NodeId {
    let index = tree.len() as u64;
    let node = NewNode {
        name,
        kind,
        flags,
        logical: size / 2 + index,
        allocated: size,
        modified: INFO.taken + index,
        created: INFO.taken - index,
        attributes: 0x8000_0000 + index as u32,
    };
    tree.add_child(parent, &node).expect("add")
}

/// A drive with Korean names, lone surrogates, links and files around the limit.
fn drive(root_name: &str) -> Tree {
    use NodeKind::{Dir, File};
    let mut tree = Tree::new(&wide(root_name));
    let root = tree.root();
    tree.set_info(root, 11, 12, 13);
    tree.set_flags(root, NodeFlags::ESTIMATED);
    let korean = add(&mut tree, root, &wide("한글 폴더"), Dir, 4096);
    add(&mut tree, root, &wide("limit"), File, SMALL_FILE);
    add(&mut tree, root, &wide("below"), File, SMALL_FILE - 1);
    let odd = add(&mut tree, korean, &[0xD800, 0x61, 0xDC00], Dir, 0);
    add(&mut tree, odd, &wide("동영상.mp4"), File, 5 << 30);
    add(&mut tree, odd, &wide("a.txt"), File, 4096);
    add(&mut tree, odd, &wide("b.txt"), File, 8192);
    let link = NodeFlags::LINK;
    add_flagged(&mut tree, korean, &wide("link"), File, 0, link);
    add_flagged(&mut tree, root, &wide("junction"), Dir, 0, link);
    let name = NodeFlags::HARD_LINK;
    add_flagged(&mut tree, root, &wide("name"), File, 0, name);
    add(&mut tree, root, &wide("empty"), Dir, 0);
    tree
}

fn joined() -> Tree {
    Tree::join(
        &wide("This PC"),
        &[drive("C:\\"), drive("\\\\server\\자료")],
    )
    .expect("join")
}

fn capture(tree: &Tree) -> Snapshot {
    let snapshot = Snapshot::capture(tree, INFO).expect("capture");
    snapshot.tree.check_invariants().expect("captured tree");
    snapshot
}

fn write(snapshot: &Snapshot) -> Vec<u8> {
    let mut bytes = Vec::new();
    snapshot.write_to(&mut bytes).expect("write");
    bytes
}

fn read(bytes: &[u8]) -> Result<Snapshot, SnapshotError> {
    let mut input = bytes;
    Snapshot::read_from(&mut input)
}

/// Every stored fact about a node, and its totals.
fn facts(tree: &Tree, id: NodeId) -> impl PartialEq + fmt::Debug {
    (
        (tree.parent(id), tree.name_wide(id), tree.kind(id)),
        (tree.flags(id), tree.attributes(id)),
        (tree.modified(id), tree.created(id)),
        (tree.own_logical(id), tree.own_allocated(id)),
        (tree.total_logical(id), tree.total_allocated(id)),
        (tree.file_count(id), tree.dir_count(id)),
    )
}

fn assert_same(a: &Snapshot, b: &Snapshot) {
    assert_eq!(a.info, b.info);
    assert_eq!(a.small, b.small);
    assert_eq!(a.tree.is_joined(), b.tree.is_joined());
    assert_eq!(a.tree.len(), b.tree.len());
    for id in (0..a.tree.len() as u32).map(NodeId) {
        assert_eq!(facts(&a.tree, id), facts(&b.tree, id));
    }
}

fn assert_round_trip(snapshot: &Snapshot) {
    let bytes = write(snapshot);
    let again = read(&bytes).expect("read");
    again.tree.check_invariants().expect("read tree");
    assert_same(snapshot, &again);
    assert_eq!(write(&again), bytes);
    let (info, root) = Snapshot::read_info(&mut bytes.as_slice()).expect("info");
    assert_eq!(info, snapshot.info);
    assert_eq!(root, snapshot.tree.name_wide(snapshot.tree.root()));
}

/// Checks a capture against the original without looking at how it was made.
fn assert_reduced(tree: &Tree, snapshot: &Snapshot) {
    let reduced = &snapshot.tree;
    let kept = |id: NodeId| {
        tree.kind(id) == NodeKind::Dir
            || tree.flags(id).contains(NodeFlags::LINK)
            || tree.own_allocated(id) >= SMALL_FILE
    };
    let mut pairs = vec![(tree.root(), reduced.root())];
    let mut visited = 0;
    while let Some((old, new)) = pairs.pop() {
        visited += 1;
        assert_eq!(tree.name_wide(old), reduced.name_wide(new));
        assert_eq!(tree.kind(old), reduced.kind(new));
        assert_eq!(tree.flags(old), reduced.flags(new));
        assert_eq!(tree.attributes(old), reduced.attributes(new));
        assert_eq!(tree.modified(old), reduced.modified(new));
        assert_eq!(tree.created(old), reduced.created(new));
        assert_eq!(tree.total_logical(old), reduced.total_logical(new));
        assert_eq!(tree.total_allocated(old), reduced.total_allocated(new));
        assert_eq!(tree.dir_count(old), reduced.dir_count(new));
        let (large, small): (Vec<_>, Vec<_>) =
            tree.children(old).into_iter().partition(|&id| kept(id));
        let sum = snapshot.small.iter().find(|sum| sum.folder == new);
        assert_eq!(sum.map_or(0, |sum| sum.files), small.len() as u64);
        let logical: u64 = small.iter().map(|&id| tree.own_logical(id)).sum();
        let allocated: u64 = small.iter().map(|&id| tree.own_allocated(id)).sum();
        assert_eq!(sum.map_or(0, |sum| sum.logical), logical);
        assert_eq!(sum.map_or(0, |sum| sum.allocated), allocated);
        assert_eq!(reduced.own_logical(new), tree.own_logical(old) + logical);
        assert_eq!(
            reduced.own_allocated(new),
            tree.own_allocated(old) + allocated
        );
        let children = reduced.children(new);
        assert_eq!(large.len(), children.len());
        pairs.extend(large.into_iter().zip(children));
    }
    assert_eq!(visited, reduced.len());
    assert!(snapshot.small.is_sorted_by(|a, b| a.folder < b.folder));
}

#[test]
fn small_files_become_a_sum_and_totals_stay() {
    let tree = drive("C:\\");
    let snapshot = capture(&tree);
    assert_reduced(&tree, &snapshot);
    // Without `below`, `a.txt`, `b.txt` and the further name of a file.
    assert_eq!(snapshot.tree.len(), tree.len() - 4);
    assert_eq!(snapshot.small.iter().map(|sum| sum.files).sum::<u64>(), 4);
}

#[test]
fn hand_made_and_joined_trees_survive_a_file() {
    for tree in [
        drive("C:\\"),
        joined(),
        Tree::new(&[]),
        Tree::new(&[0xDC00]),
    ] {
        let snapshot = capture(&tree);
        assert_reduced(&tree, &snapshot);
        assert_round_trip(&snapshot);
    }
}

#[test]
fn synthetic_trees_survive_a_file() {
    for seed in 0..4 {
        println!("seed: {seed}");
        let tree = synth::generate(seed, 5000);
        let snapshot = capture(&tree);
        assert_reduced(&tree, &snapshot);
        assert_round_trip(&snapshot);
    }
}

#[test]
fn impossible_names_are_replaced_so_that_the_file_can_be_read() {
    let mut tree = Tree::new(&wide("C:\\"));
    let root = tree.root();
    add(&mut tree, root, &wide("a\\b/c"), NodeKind::Dir, 0);
    add(&mut tree, root, &[], NodeKind::Dir, 0);
    let snapshot = capture(&tree);
    assert_eq!(snapshot.tree.name_lossy(NodeId(1)), "a\u{FFFD}b\u{FFFD}c");
    assert_eq!(snapshot.tree.name_lossy(NodeId(2)), "\u{FFFD}");
    assert_round_trip(&snapshot);
}

#[test]
fn sizes_beyond_the_maximum_are_not_written() {
    let mut tree = Tree::new(&wide("C:\\"));
    let root = tree.root();
    for _ in 0..2 {
        add(&mut tree, root, &wide("a"), NodeKind::File, u64::MAX - 1);
    }
    let error = capture(&tree).write_to(&mut Vec::new()).expect_err("write");
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn every_truncation_and_every_addition_is_an_error() {
    let mut bytes = write(&capture(&joined()));
    for length in 0..bytes.len() {
        match read(&bytes[..length]) {
            Err(SnapshotError::Unsupported) => assert!(length < 10),
            Err(SnapshotError::Damaged(_)) => assert!(length >= 10),
            other => panic!("length {length}: {other:?}"),
        }
    }
    bytes.push(0);
    assert!(matches!(read(&bytes), Err(SnapshotError::Damaged(_))));
}

#[test]
fn every_changed_bit_is_an_error() {
    let mut bytes = write(&capture(&drive("C:\\")));
    for index in 0..bytes.len() {
        for bit in 0..8 {
            bytes[index] ^= 1 << bit;
            assert!(read(&bytes).is_err(), "byte {index}, bit {bit}");
            bytes[index] ^= 1 << bit;
        }
    }
}

#[test]
fn other_files_and_versions_are_unsupported() {
    let bytes = write(&capture(&drive("C:\\")));
    let mut newer = bytes.clone();
    newer[8] = 2;
    let mut other = bytes;
    other[0] = b'h';
    for input in [newer.as_slice(), &other, b"", b"some other file"] {
        assert!(matches!(read(input), Err(SnapshotError::Unsupported)));
        let info = Snapshot::read_info(&mut { input });
        assert!(matches!(info, Err(SnapshotError::Unsupported)));
    }
}

/// Replaces the checksum by the right one, so that reading gets past it.
fn seal(bytes: &mut [u8]) {
    if let Some((content, hash)) = bytes.split_last_chunk_mut::<8>() {
        let mut fnv = Fnv::new();
        fnv.add(content);
        *hash = fnv.0.to_le_bytes();
    }
}

/// Reads damaged input: no panic, and what is accepted is a sound tree.
fn read_hostile(bytes: &[u8], context: &str) -> bool {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = Snapshot::read_info(&mut { bytes });
        read(bytes)
    }));
    match result.unwrap_or_else(|_| panic!("panicked: {context}")) {
        Ok(snapshot) => {
            snapshot.tree.check_invariants().expect(context);
            let again = write(&snapshot);
            assert_same(&snapshot, &read(&again).expect(context));
            true
        }
        Err(_) => false,
    }
}

#[test]
fn random_mutations_never_panic() {
    let seed = 0x5EED_0007;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    let originals = [
        write(&capture(&joined())),
        write(&capture(&synth::generate(seed, 60))),
    ];
    let mut accepted = 0;
    for round in 0..20_000 {
        let mut bytes = originals[round % 2].clone();
        for _ in 0..=rng.below(3) {
            let at = rng.below(bytes.len() as u64) as usize;
            match rng.below(4) {
                0 => bytes[at] = rng.next_u64() as u8,
                1 => bytes[at] ^= 1 << rng.below(8),
                2 => drop(bytes.remove(at)),
                _ => bytes.insert(at, [0, 0xFF, 0x80, 1][rng.below(4) as usize]),
            }
        }
        if rng.below(8) != 0 {
            seal(&mut bytes);
        }
        accepted += u32::from(read_hostile(&bytes, &format!("round {round}")));
    }
    // Changed times and sizes are fine, so both ways through the reader were taken.
    assert!(accepted > 1000 && accepted < 19_000, "{accepted} accepted");
}

#[test]
fn random_bytes_never_panic() {
    let seed = 0x5EED_0008;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    for round in 0..20_000 {
        // Mostly small numbers, which make plausible tags, distances and lengths.
        let mut bytes: Vec<u8> = (0..rng.below(300))
            .map(|_| match rng.below(3) {
                0 => rng.next_u64() as u8,
                _ => rng.below(4) as u8,
            })
            .collect();
        if round % 4 != 0 {
            let mut start = MAGIC.to_vec();
            start.extend(VERSION.to_le_bytes());
            start.append(&mut bytes);
            bytes = start;
        }
        seal(&mut bytes);
        read_hostile(&bytes, &format!("round {round}"));
    }
}

/// A file written by hand from the description of the format.
struct Raw(Vec<u8>);

impl Raw {
    fn new(facts: u8) -> Self {
        let mut raw = Self([&MAGIC[..], &[1, 0, facts], &[0; 8]].concat());
        raw.0.extend(b"\x03C:\\");
        raw.record(0, 0)
    }

    fn var(mut self, mut value: u64) -> Self {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
        self
    }

    fn record(mut self, logical: u64, allocated: u64) -> Self {
        self.0.extend([0; 18]);
        self.var(logical).var(allocated)
    }

    fn node(mut self, tag: u8, distance: u64, name: &[u8], size: u64) -> Self {
        self.0.push(tag);
        self = self.var(distance).var(name.len() as u64);
        self.0.extend(name);
        self.record(size, size)
    }

    fn end(mut self, small: &[u64], count: u32) -> Result<Snapshot, SnapshotError> {
        self.0.push(0);
        for &number in small {
            self = self.var(number);
        }
        self.0.push(0);
        self.0.extend(count.to_le_bytes());
        self.0.extend([0; 8]);
        seal(&mut self.0);
        read(&self.0)
    }
}

#[track_caller]
fn assert_damaged(result: Result<Snapshot, SnapshotError>, expected: &str) {
    match result {
        Err(SnapshotError::Damaged(what)) => assert_eq!(what, expected),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_written_from_the_description_is_read() {
    let snapshot = Raw::new(COMPLETE)
        .node(2, 1, b"dir", 10)
        .node(1, 1, b"file", 5)
        .end(&[2, 3, 10, 10], 3)
        .expect("read");
    assert!(snapshot.info.complete && !snapshot.info.estimated);
    assert_eq!(snapshot.tree.path_lossy(NodeId(2), '\\'), "C:\\dir\\file");
    assert_eq!(snapshot.tree.total_logical(NodeId(0)), 15);
    let sum = SmallFiles {
        folder: NodeId(1),
        files: 3,
        logical: 10,
        allocated: 10,
    };
    assert_eq!(snapshot.small, [sum]);
}

#[test]
fn contradictions_are_damage() {
    let raw = || Raw::new(0);
    let parent = "the parent is not an earlier folder";
    assert_damaged(raw().node(1, 0, b"a", 0).end(&[], 2), parent);
    assert_damaged(raw().node(1, 2, b"a", 0).end(&[], 2), parent);
    let below_file = raw().node(1, 1, b"a", 0).node(1, 1, b"b", 0);
    assert_damaged(below_file.end(&[], 3), parent);
    assert_damaged(
        raw().node(3, 1, b"a", 0).end(&[], 2),
        "unknown kind of entry",
    );
    assert_damaged(raw().end(&[], 2), "wrong number of entries");
    assert_damaged(Raw::new(8).end(&[], 1), "unknown facts");

    let half = 1 << 63;
    let sizes = raw().node(1, 1, b"a", half).node(1, 2, b"b", half);
    assert_damaged(sizes.end(&[], 3), "the sizes are too large");

    let folder = || raw().node(2, 1, b"a", 9).node(1, 1, b"b", 9);
    let none = "small files of no folder";
    assert_damaged(folder().end(&[3, 1, 0, 0], 3), none);
    assert_damaged(folder().end(&[4, 1, 0, 0], 3), none);
    assert_damaged(folder().end(&[2, 1, 0, 0, u64::MAX, 1, 0, 0], 3), none);
    let sums = "impossible sums of small files";
    assert_damaged(folder().end(&[2, 0, 0, 0], 3), sums);
    assert_damaged(folder().end(&[2, 1, 10, 0], 3), sums);
    assert_damaged(folder().end(&[2, 1, 0, 10], 3), sums);
}

#[test]
fn impossible_names_are_damage() {
    for name in [&b""[..], b"a\\b", b"a/b"] {
        let result = Raw::new(0).node(2, 1, name, 0).end(&[], 2);
        assert_damaged(result, "a name is not possible");
    }
    // Overlong, cut short, beyond Unicode, a stray byte, a pair as two surrogates.
    for name in [
        &b"\xC1\x81"[..],
        b"a\xE0",
        b"\xF7\xBF\xBF\xBF",
        b"\x80",
        b"\xED\xA0\x80\xED\xB0\x80",
    ] {
        let result = Raw::new(0).node(2, 1, name, 0).end(&[], 2);
        assert_damaged(result, "a name is not valid WTF-8");
    }
    // Only the folders right below the root of a joined tree are named with paths.
    let part = || Raw::new(JOINED).node(2, 1, b"D:\\", 0);
    assert!(part().end(&[], 2).is_ok());
    for (tag, distance) in [(1, 2), (2, 1)] {
        let result = part().node(tag, distance, b"a\\b", 0).end(&[], 3);
        assert_damaged(result, "a name is not possible");
    }
}

#[test]
fn a_claimed_length_does_not_allocate() {
    for length in [MAX_NAME as u64 + 1, 1 << 40, u64::MAX] {
        let mut raw = Raw::new(0);
        raw.0.extend([TAG_FILE, 1]);
        let bytes = raw.var(length).0;
        let mut input = bytes.as_slice();
        let mut source = Source::new(&mut input);
        source.header().expect("header");
        source.record().expect("root");
        source.array::<2>().expect("tag and distance");
        assert!(source.name(MAX_NAME).is_err());
        assert!(source.name.capacity() <= MAX_NAME);
        assert_damaged(read(&bytes), "a name is too long");
    }
    // Eleven bytes, and ten with more than 64 bits.
    for number in [&[0x80; 11][..], b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\x02"] {
        let mut raw = Raw::new(0);
        raw.0.push(TAG_FILE);
        raw.0.extend(number);
        assert_damaged(read(&raw.0), "a number is too large");
    }
}

/// Fails with something else than an early end.
struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(ErrorKind::PermissionDenied.into())
    }
}

#[test]
fn errors_of_the_input_are_passed_on() {
    let bytes = write(&capture(&drive("C:\\")));
    for length in [0, 9, 40, bytes.len()] {
        let result = Snapshot::read_from(&mut bytes[..length].chain(Broken));
        assert!(matches!(result, Err(SnapshotError::Io(_))), "{length}");
    }
}
