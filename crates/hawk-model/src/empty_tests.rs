use super::*;
use crate::NewNode;
use crate::names::wide;
use crate::synth::Rng;

const DIR: NodeKind = NodeKind::Dir;
const FILE: NodeKind = NodeKind::File;

fn add_with(
    tree: &mut Tree,
    parent: NodeId,
    name: &str,
    kind: NodeKind,
    flags: NodeFlags,
    attributes: u32,
) -> NodeId {
    let node = NewNode {
        name: &wide(name),
        kind,
        flags,
        logical: 0,
        allocated: 0,
        modified: 1,
        created: 1,
        attributes,
    };
    tree.add_child(parent, &node).expect("add")
}

/// Adds the folders of `path` that do not exist yet; without a `\` at its end the last name
/// is that of a file of 0 bytes.
fn put(tree: &mut Tree, path: &str) -> NodeId {
    let mut at = tree.root();
    let mut names = path.split('\\').peekable();
    while let Some(name) = names.next().filter(|name| !name.is_empty()) {
        let existing = tree
            .children(at)
            .into_iter()
            .find(|&id| tree.name_lossy(id) == name);
        let kind = if names.peek().is_some() { DIR } else { FILE };
        at = existing.unwrap_or_else(|| add_with(tree, at, name, kind, NodeFlags::default(), 0));
    }
    at
}

fn tree_of(root: &str, paths: &[&str]) -> Tree {
    let mut tree = Tree::new(&wide(root));
    for path in paths {
        put(&mut tree, path);
    }
    tree
}

/// The paths that are reported, sorted.
fn found(tree: &Tree) -> Vec<String> {
    let found = empty_folders(tree, usize::MAX);
    assert_eq!(found.total, found.entries.len() as u64);
    let mut paths: Vec<String> = found
        .entries
        .iter()
        .map(|entry| tree.path_lossy(entry.id, '\\'))
        .collect();
    paths.sort();
    paths
}

/// What is reported in a scan of `root` with these entries.
fn found_in(root: &str, paths: &[&str]) -> Vec<String> {
    found(&tree_of(root, paths))
}

#[test]
fn reports_only_the_topmost_folder_with_the_number_inside() {
    let tree = tree_of(
        r"D:\",
        &[
            r"work\a\b\c\",
            r"work\a\d\",
            r"work\notes.txt",
            r"single\",
            r"full\x\zero-bytes",
        ],
    );
    assert_eq!(found(&tree), [r"D:\single", r"D:\work\a"]);
    let entries = empty_folders(&tree, 10).entries;
    let folders: Vec<u64> = entries.iter().map(|entry| entry.folders).collect();
    assert_eq!(folders, [3, 0]);
}

#[test]
fn never_reports_the_scan_root_or_a_drive() {
    assert!(found_in(r"D:\some\folder", &[]).is_empty());
    let whole = found_in(r"D:\some\folder", &[r"a\", r"b\"]);
    assert_eq!(whole, [r"D:\some\folder\a", r"D:\some\folder\b"]);

    let parts = [tree_of(r"C:\", &[]), tree_of(r"D:\", &[r"a\b\"])];
    let joined = Tree::join(&wide("C, D"), &parts).expect("join");
    assert_eq!(found(&joined), [r"D:\a"]);
}

#[test]
fn an_uncertain_entry_keeps_every_folder_around_it() {
    let flags = [
        NodeFlags::LINK,
        NodeFlags::REPARSE_OTHER,
        NodeFlags::ONLINE_ONLY,
        NodeFlags::UNREADABLE,
        NodeFlags::ENTRIES_MISSING,
    ]
    .map(|flags| (flags, 0));
    let attributes =
        [0x400, 0x1000, 0x4_0000, 0x40_0000, 0x6].map(|bits| (NodeFlags::default(), bits));
    for (flags, attributes) in flags.into_iter().chain(attributes) {
        let mut tree = tree_of(r"D:\", &[r"outer\inner\"]);
        let outer = put(&mut tree, r"outer\");
        let special = add_with(&mut tree, outer, "special", DIR, flags, attributes);
        put(&mut tree, r"outer\special\below\");
        let mut expected = vec![r"D:\outer\inner"];
        // What is inside a folder that was listed is still known.
        expected.push(r"D:\outer\special\below");
        assert_eq!(found(&tree), expected, "{flags:?} {attributes:#x}");
        assert!(tree.dir_count(special) == 1);
    }
    // One of the two alone is ordinary.
    for attributes in [0x2, 0x4, 0x10, 0x20] {
        let mut tree = Tree::new(&wide(r"D:\"));
        let root = tree.root();
        add_with(&mut tree, root, "a", DIR, NodeFlags::default(), attributes);
        assert_eq!(found(&tree), [r"D:\a"], "{attributes:#x}");
    }
}

#[test]
fn a_scan_that_lost_entries_reports_nothing_and_says_so() {
    let mut damaged = tree_of(r"C:\", &[r"a\"]);
    damaged.set_flags(damaged.root(), NodeFlags::ENTRIES_LOST);
    let result = empty_folders(&damaged, 10);
    assert!(result.lost && result.entries.is_empty() && result.total == 0);
    assert!(!result.in_program_place);

    let joined = Tree::join(&wide("C, D"), &[damaged, tree_of(r"D:\", &[r"a\"])]).expect("join");
    assert!(empty_folders(&joined, 10).lost);
    assert_eq!(found(&joined), [r"D:\a"]);
}

#[test]
fn leaves_out_places_of_windows_and_programs() {
    let closed = [
        r"Windows\Temp\x\",
        r"windows.old\x\",
        r"Program Files\App\x\",
        r"Program Files (x86)\App\x\",
        r"ProgramData\x\",
        r"$Recycle.Bin\S-1-5\",
        r"$WinREAgent\x\",
        r"System Volume Information\x\",
        r"Recovery\",
        r"PerfLogs\",
        r"inetpub\",
        r"Users\Default\Links\x\",
        r"Users\me\AppData\Local\x\",
        r"Users\me\.nuget\packages\x\",
        r"moved\Program Files\x\",
        r"moved\AppData\x\",
        r"backup\Win\System32\x\",
        r"code\.git\refs\tags\",
        r"code\server.git\refs\tags\",
        r"code\.vscode\x\",
    ];
    assert_eq!(found_in(r"C:\", &closed), Vec::<String>::new());
    // The folders around such a place stay too, but not their neighbours.
    let paths = [r"a\b\.git\", r"a\b\c\", r"a\d\"];
    assert_eq!(found_in(r"C:\", &paths), [r"C:\a\b\c", r"C:\a\d"]);
}

#[test]
fn a_bare_repository_keeps_its_empty_folders() {
    let paths = [r"store\HEAD", r"store\objects\info\", r"store\refs\tags\"];
    assert!(found_in(r"D:\git", &paths).is_empty());
    let similar = [r"store\objects\info\", r"store\refs\tags\", r"store\x"];
    assert_eq!(found_in(r"D:\git", &similar).len(), 2);
}

#[test]
fn some_names_matter_only_at_the_top_of_a_drive() {
    let paths = [r"src\windows\", r"src\boot\", r"src\$x\", r"src\Desktop\"];
    assert_eq!(found_in(r"C:\", &paths), [r"C:\src"]);
    let paths = [r"windows\", r"boot\", r"Desktop\"];
    assert_eq!(found_in(r"C:\src", &paths).len(), 3);
}

#[test]
fn known_folders_of_a_profile_stay_but_not_what_is_in_them() {
    let known = [
        r"Users\me\Desktop\",
        r"Users\me\documents\",
        r"Users\me\Saved Games\",
        r"Users\me\Pictures\Camera Roll\",
        r"Users\me\Videos\Captures\",
        r"Users\me\OneDrive\바탕 화면\",
        r"Users\me\OneDrive - Company\Documents\",
        r"Users\Public\Libraries\",
        r"Users\other\",
        r"Downloads\",
    ];
    assert_eq!(found_in(r"C:\", &known), Vec::<String>::new());
    let own = [
        r"Users\me\Documents\old project\src\",
        r"Users\me\Pictures\2019\",
        r"Users\me\stuff\Desktop\",
        r"Downloads\setup\",
    ];
    assert_eq!(
        found_in(r"C:\", &own),
        [
            r"C:\Downloads\setup",
            r"C:\Users\me\Documents\old project",
            r"C:\Users\me\Pictures\2019",
            r"C:\Users\me\stuff",
        ]
    );
    // A profile elsewhere is known by its registry file.
    let moved = [
        r"profiles\me\NTUSER.DAT",
        r"profiles\me\Desktop\",
        r"profiles\me\x\",
    ];
    assert_eq!(found_in(r"E:\", &moved), [r"E:\profiles\me\x"]);
}

#[test]
fn the_path_of_the_scan_root_counts() {
    for root in [
        r"C:\Windows\Temp",
        r"\\?\C:\Program Files",
        r"\\server\c$\Windows",
        r"\\?\UNC\server\share\ProgramData\x",
        r"C:\Users\me\AppData\Local",
        r"D:\code\.git",
        "/home/me/code/.git",
        // Short names hide what they stand for.
        r"C:\PROGRA~1\Foo",
        r"C:\WINDOW~1.0\x",
    ] {
        let tree = tree_of(root, &[r"x\"]);
        let result = empty_folders(&tree, 10);
        assert!(result.in_program_place, "{root}");
        assert!(result.entries.is_empty(), "{root}");
    }
    for root in [r"D:\backup~", r"D:\long name~1", r"D:\v~a1"] {
        assert_eq!(found_in(root, &[r"x\"]), [format!(r"{root}\x")]);
    }
    for root in [r"C:\Users\me", r"\\?\C:\Users\me", r"\\server\d\Users\me"] {
        let tree = tree_of(root, &[r"Desktop\", r".cache\x\", r"x\"]);
        assert_eq!(found(&tree), [format!(r"{root}\x")]);
        assert!(!empty_folders(&tree, 10).in_program_place);
    }
    for root in [
        r"C:\",
        r"\\?\C:\",
        r"\\?\Volume{1}\",
        r"\\server\share",
        r"\\?\UNC\server\share",
        "/",
        "image",
    ] {
        assert!(found_in(root, &[r"Recovery\"]).is_empty(), "{root}");
    }
}

#[test]
fn the_limit_keeps_the_largest_nests_and_counts_all() {
    let mut tree = tree_of(r"D:\", &[r"one\x\", r"three\a\b\c\", r"two\a\b\"]);
    for (name, modified) in [("new", 30), ("unknown", 0), ("old", 20)] {
        let node = NewNode {
            name: &wide(name),
            kind: DIR,
            flags: NodeFlags::default(),
            logical: 0,
            allocated: 0,
            modified,
            created: 1,
            attributes: 0,
        };
        tree.add_child(tree.root(), &node).expect("add");
    }
    let names = |limit| {
        let found = empty_folders(&tree, limit);
        assert_eq!(found.total, 6);
        let names = found.entries.iter().map(|entry| tree.name_lossy(entry.id));
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(9), ["three", "two", "one", "old", "new", "unknown"]);
    assert_eq!(names(2), ["three", "two"]);
    assert!(names(0).is_empty());
}

#[test]
fn a_deep_nest_needs_no_stack() {
    let mut tree = Tree::new(&wide(r"D:\"));
    let mut at = tree.root();
    for _ in 0..5000 {
        at = add_with(&mut tree, at, "a", DIR, NodeFlags::default(), 0);
    }
    let found = empty_folders(&tree, 10);
    assert_eq!((found.total, found.entries[0].folders), (1, 4999));
}

/// Whether a folder may go, straight from the definition and by its whole path.
fn may_go(tree: &Tree, id: NodeId) -> bool {
    let path = tree.path_lossy(id, '\\').to_lowercase();
    let names: Vec<&str> = path.split('\\').skip(1).collect();
    let is_known = matches!(names.as_slice(), ["users"] | ["users", _] | ["desktop"])
        || matches!(names.as_slice(), ["users", _, "desktop"]);
    let is_closed = names.first() == Some(&"windows")
        || names.contains(&".git")
        || names.contains(&"appdata")
        || matches!(names.as_slice(), ["users", "default", ..]);
    tree.kind(id) == DIR
        && tree.flags(id) == NodeFlags::default()
        && !is_known
        && !is_closed
        && tree
            .children(id)
            .into_iter()
            .all(|child| may_go(tree, child))
}

#[test]
fn agrees_with_a_naive_search_on_random_trees() {
    const NAMES: [&str; 8] = [
        "Windows", "Users", "Desktop", ".git", "AppData", "Default", "me", "x",
    ];
    let mut reported = 0;
    for seed in 0..600 {
        let mut rng = Rng::new(seed);
        let mut tree = Tree::new(&wide(r"C:\"));
        let mut folders = vec![tree.root()];
        for _ in 0..rng.below(60) {
            let parent = folders[rng.below(folders.len() as u64) as usize];
            let name = NAMES[rng.below(8) as usize];
            let kind = if rng.below(8) == 0 { FILE } else { DIR };
            let flags = match rng.below(20) {
                0 => NodeFlags(1 << rng.below(6)),
                1 => NodeFlags::ENTRIES_MISSING,
                _ => NodeFlags::default(),
            };
            // These say nothing about whether a folder is empty.
            let flags = NodeFlags(flags.0 & !(NodeFlags::SPARSE.0 | NodeFlags::COMPRESSED.0));
            let id = add_with(&mut tree, parent, name, kind, flags, 0);
            if kind == DIR {
                folders.push(id);
            }
        }
        let mut expected: Vec<EmptyFolder> = folders
            .iter()
            .skip(1)
            .copied()
            .filter(|&id| may_go(&tree, id))
            .filter(|&id| {
                let parent = tree.parent(id).expect("parent");
                parent == tree.root() || !may_go(&tree, parent)
            })
            .map(|id| EmptyFolder {
                id,
                folders: tree.dir_count(id),
            })
            .collect();
        expected.sort_by_key(|entry| (Reverse(entry.folders), entry.id));
        reported += expected.len();
        let found = empty_folders(&tree, usize::MAX);
        assert_eq!(found.entries, expected, "seed {seed}");
    }
    assert!(reported > 500, "{reported}");
}
