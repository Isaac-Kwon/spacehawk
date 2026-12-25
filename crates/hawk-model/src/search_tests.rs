use super::*;
use crate::names::{lossy, wide};
use crate::synth::{Rng, generate};
use crate::{NewNode, NodeFlags};

fn add(tree: &mut Tree, parent: NodeId, name: &[u16], kind: NodeKind, size: u64) -> NodeId {
    let node = NewNode {
        name,
        kind,
        flags: NodeFlags::default(),
        logical: size / 2,
        allocated: size,
        modified: 0,
        created: 0,
        attributes: 0,
    };
    tree.add_child(parent, &node).expect("add")
}

fn find(tree: &Tree, text: &str, kinds: Kinds) -> Found {
    search(tree, &Query::parse(text), kinds, 1000, &|| false).expect("not cancelled")
}

/// The paths below the root of what a query finds, sorted.
fn paths(tree: &Tree, text: &str) -> Vec<String> {
    let found = find(tree, text, Kinds::All);
    assert_eq!(found.count(), found.entries.len() as u64);
    let mut paths: Vec<String> = found
        .entries
        .iter()
        .map(|&id| below_root(tree, id).join("\\"))
        .collect();
    paths.sort();
    paths
}

fn below_root(tree: &Tree, id: NodeId) -> Vec<String> {
    let names = tree.path_components(id);
    names.iter().skip(1).map(|name| lossy(name)).collect()
}

/// `src` with `main.rs` and `sub\Lib.RS`, `My Files` with `src` with `old.rs`, `보고서.TXT`.
fn sample(root: &str) -> Tree {
    let mut tree = Tree::new(&wide(root));
    fill(&mut tree);
    tree
}

fn fill(tree: &mut Tree) {
    let top = tree.root();
    let mut dir = |parent, name: &str| add(tree, parent, &wide(name), NodeKind::Dir, 0);
    let src = dir(top, "src");
    let sub = dir(src, "sub");
    let mine = dir(top, "My Files");
    let inner = dir(mine, "src");
    for (parent, name, size) in [
        (src, "main.rs", 100),
        (sub, "Lib.RS", 200),
        (inner, "old.rs", 400),
        (top, "보고서.TXT", 800),
    ] {
        add(tree, parent, &wide(name), NodeKind::File, size);
    }
}

#[test]
fn reads_words_and_quotes() {
    let words = |text| Query::parse(text).words;
    assert_eq!(words("  One\ttwo  "), ["one", "two"]);
    assert_eq!(words("\"My Files\" a\"b C\"d"), ["my files", "ab cd"]);
    assert_eq!(words("a/b \"not closed"), ["a\\b", "not closed"]);
    for empty in ["", "  \t", "\"\"", "\" ", "\"\" \"\""] {
        // A quoted space is a word: names can contain one.
        assert_eq!(Query::parse(empty).is_empty(), empty != "\" ", "{empty:?}");
    }
}

#[test]
fn matches_names_ignoring_case() {
    let tree = sample("C:\\data");
    assert_eq!(paths(&tree, "LIB"), ["src\\sub\\Lib.RS"]);
    assert_eq!(paths(&tree, "고서 txt"), ["보고서.TXT"]);
    assert_eq!(paths(&tree, "main lib"), [""; 0]);
    assert_eq!(paths(&tree, "\"y f\""), ["My Files"]);
    // With wildcards the whole name counts.
    assert_eq!(paths(&tree, "l*"), ["src\\sub\\Lib.RS"]);
    assert_eq!(
        paths(&tree, "???.rs"),
        ["My Files\\src\\old.rs", "src\\sub\\Lib.RS"]
    );
    assert_eq!(paths(&tree, "보?서.*"), ["보고서.TXT"]);
    assert_eq!(
        paths(&tree, "???.rs l"),
        ["My Files\\src\\old.rs", "src\\sub\\Lib.RS"]
    );
    // Neither the root nor its name is found.
    assert!(paths(&tree, "data").is_empty());
    assert_eq!(paths(&tree, "*").len(), tree.len() - 1);
    assert!(paths(&tree, "").is_empty());
}

#[test]
fn matches_paths_below_the_root() {
    for root in ["C:\\data", "C:\\", "/tmp/data"] {
        let tree = sample(root);
        let both = [
            "My Files\\src\\old.rs",
            "src\\main.rs",
            "src\\sub",
            "src\\sub\\Lib.RS",
        ];
        assert_eq!(paths(&tree, "src\\"), both, "{root}");
        assert_eq!(paths(&tree, "SRC/"), both, "{root}");
        assert_eq!(
            paths(&tree, "\\m"),
            [
                "My Files",
                "My Files\\src",
                "My Files\\src\\old.rs",
                "src\\main.rs"
            ]
        );
        assert_eq!(
            paths(&tree, "\"my files\\\" .rs"),
            ["My Files\\src\\old.rs"]
        );
        // Only the topmost `src`, or every one.
        let topmost = ["src\\main.rs", "src\\sub\\Lib.RS"];
        assert_eq!(paths(&tree, "src\\*.rs"), topmost, "{root}");
        assert_eq!(paths(&tree, "\\src\\*.rs"), topmost, "{root}");
        let every = ["My Files\\src\\old.rs", "src\\main.rs", "src\\sub\\Lib.RS"];
        assert_eq!(paths(&tree, "*\\src\\*.rs"), every, "{root}");
        assert_eq!(paths(&tree, "src\\ma??.rs"), ["src\\main.rs"], "{root}");
    }
}

#[test]
fn a_full_path_counts_from_the_root() {
    let tree = sample("C:\\Data");
    let inside = ["src", "src\\main.rs", "src\\sub", "src\\sub\\Lib.RS"];
    assert_eq!(paths(&tree, "c:\\data\\SRC"), inside);
    assert_eq!(
        paths(&tree, "c:/data/src/*.rs"),
        ["src\\main.rs", "src\\sub\\Lib.RS"]
    );
    assert_eq!(paths(&tree, "C:\\data\\").len(), tree.len() - 1);
    // Another folder, or none at all.
    assert!(paths(&tree, "C:\\data2\\src").is_empty());
    assert!(paths(&tree, "D:\\data\\src").is_empty());
    let drive = sample("C:\\");
    assert_eq!(paths(&drive, "c:\\src"), inside);
}

#[test]
fn drives_of_a_joined_tree_are_not_found() {
    let parts = [sample("C:\\"), sample("D:\\")];
    let tree = Tree::join(&wide("computer"), &parts).expect("join");
    let found = find(&tree, "*", Kinds::All);
    assert_eq!(found.count(), 2 * (parts[0].len() as u64 - 1));
    assert_eq!(found.allocated, 2 * 1500);
    let names = |text: &str| -> Vec<String> {
        let mut paths: Vec<String> = find(&tree, text, Kinds::Files)
            .entries
            .iter()
            .map(|&id| tree.path_lossy(id, '\\'))
            .collect();
        paths.sort();
        paths
    };
    assert_eq!(
        names("d:\\src"),
        ["D:\\src\\main.rs", "D:\\src\\sub\\Lib.RS"]
    );
    assert_eq!(names("c:\\*.txt"), ["C:\\보고서.TXT"]);
    assert_eq!(
        names("\\src\\main"),
        ["C:\\src\\main.rs", "D:\\src\\main.rs"]
    );
}

#[test]
fn counts_the_space_of_nested_matches_once() {
    let tree = sample("C:\\data");
    // `src` contains the matching `main.rs`; the other `src` is a match of its own.
    let all = find(&tree, "*s*", Kinds::All);
    assert_eq!((all.files, all.folders), (3, 4));
    assert_eq!(all.allocated, 700);
    let src = find(&tree, "src", Kinds::All);
    assert_eq!((src.files, src.folders, src.allocated), (0, 2, 700));
    // A folder that is not looked for does not hide its files.
    let files = find(&tree, "*s*", Kinds::Files);
    assert_eq!((files.files, files.folders, files.allocated), (3, 0, 700));
    let folders = find(&tree, "*s*", Kinds::Folders);
    assert_eq!(
        (folders.files, folders.folders, folders.allocated),
        (0, 4, 700)
    );
}

#[test]
fn keeps_the_largest_and_counts_the_rest() {
    let tree = generate(3, 3000);
    let query = Query::parse("*");
    let all = search(&tree, &query, Kinds::All, usize::MAX, &|| false).expect("found");
    assert_eq!(all.entries.len(), tree.len() - 1);
    for limit in [0, 1, 10] {
        let some = search(&tree, &query, Kinds::All, limit, &|| false).expect("found");
        assert_eq!(some.entries, all.entries[..limit]);
        assert_eq!((some.count(), some.allocated), (all.count(), all.allocated));
    }
}

#[test]
fn stops_when_it_is_outdated() {
    let tree = generate(3, 10_000);
    let query = Query::parse("*");
    assert_eq!(search(&tree, &query, Kinds::All, 10, &|| true), None);
}

#[test]
fn a_very_deep_tree_is_no_problem() {
    let mut tree = Tree::new(&wide("root"));
    let mut folder = tree.root();
    for _ in 0..20_000 {
        folder = add(&mut tree, folder, &wide("a"), NodeKind::Dir, 1);
    }
    let found = find(&tree, "\\a", Kinds::All);
    assert_eq!((found.folders, found.allocated), (20_000, 20_000));
}

/// The definition of the wildcards, by trying everything.
fn naive_wildcards(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some(('*', rest)) => (0..=text.len()).any(|taken| naive_wildcards(rest, &text[taken..])),
        Some((wanted, rest)) => text.split_first().is_some_and(|(c, behind)| {
            (*wanted == '?' || wanted == c) && naive_wildcards(rest, behind)
        }),
    }
}

fn pick<T: Copy>(rng: &mut Rng, from: &[T]) -> T {
    from[rng.below(from.len() as u64) as usize]
}

#[test]
fn wildcards_match_like_the_definition() {
    let seed = 0x5EED_0F1D;
    println!("seed: {seed}");
    let mut rng = Rng::new(seed);
    let mut matched = 0;
    for _ in 0..20_000 {
        let word: String = (0..rng.below(8))
            .map(|_| pick(&mut rng, &['a', 'b', '한', '?', '*', '*']))
            .collect();
        let text: String = (0..rng.below(10))
            .map(|_| pick(&mut rng, &['a', 'b', '한']))
            .collect();
        let characters: Vec<char> = word.chars().collect();
        let expected = naive_wildcards(&characters, &text.chars().collect::<Vec<_>>());
        assert_eq!(
            matches_wildcards(&pattern(&word), &text),
            expected,
            "{word:?} {text:?}"
        );
        matched += u32::from(expected);
    }
    assert!(matched > 1000, "{matched}");
}

#[test]
fn a_mean_pattern_takes_no_exponential_time() {
    let word = "*a".repeat(200) + "*b";
    let text = "a".repeat(20_000);
    assert!(!matches_wildcards(&pattern(&word), &text));
}

/// The search written down as it is documented, one entry after the other.
fn naive_search(tree: &Tree, root: &str, text: &str, kinds: Kinds) -> Found {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| word.to_lowercase().replace('/', "\\"))
        .collect();
    let is_match = |id: NodeId| {
        let names = below_root(tree, id);
        let Some(name) = names.last() else {
            return false;
        };
        let is_wanted = match kinds {
            Kinds::All => true,
            Kinds::Files => tree.kind(id) == NodeKind::File,
            Kinds::Folders => tree.kind(id) == NodeKind::Dir,
        };
        let path = format!("\\{}", names.join("\\")).to_lowercase();
        let whole = |pattern: &str, text: &str| {
            let (pattern, text): (Vec<_>, Vec<_>) =
                (pattern.chars().collect(), text.chars().collect());
            naive_wildcards(&pattern, &text)
        };
        is_wanted
            && words.iter().all(|word| {
                let has_wildcards = word.contains(['*', '?']);
                if !word.contains('\\') {
                    let name = name.to_lowercase();
                    return if has_wildcards {
                        whole(word, &name)
                    } else {
                        name.contains(word)
                    };
                }
                let absolute = word
                    .strip_prefix(root)
                    .filter(|rest| rest.starts_with('\\'));
                match (absolute, has_wildcards) {
                    (Some(rest), true) => whole(rest, &path),
                    (Some(rest), false) => path.starts_with(rest),
                    (None, true) if word.starts_with(['\\', '*']) => whole(word, &path),
                    (None, true) => whole(&format!("\\{word}"), &path),
                    (None, false) => path.contains(word),
                }
            })
    };
    let mut found = Found::default();
    for id in (0..tree.len() as u32)
        .map(NodeId)
        .filter(|&id| is_match(id))
    {
        match tree.kind(id) {
            NodeKind::File => found.files += 1,
            NodeKind::Dir => found.folders += 1,
        }
        let above = tree.ancestors(id);
        if !above.iter().any(|&other| other != id && is_match(other)) {
            found.allocated += tree.total_allocated(id);
        }
        found.entries.push(id);
    }
    found.entries.sort_by_key(|&id| {
        (
            Reverse(tree.total_allocated(id)),
            Reverse(tree.total_logical(id)),
            id,
        )
    });
    found
}

#[test]
fn finds_the_same_as_a_naive_search_in_random_trees() {
    let seed = 0x5EED_F17D;
    println!("seed: {seed}");
    let mut rng = Rng::new(seed);
    let units = [
        'a' as u16, 'A' as u16, 'b' as u16, '.' as u16, 0xD55C, 0x00C9, 0xD800, 0xDC00,
    ];
    let mut matched = 0;
    for round in 0..300 {
        let mut tree = Tree::new(&wide("C:\\Aa"));
        let mut folders = vec![tree.root()];
        for _ in 0..rng.below(60) {
            let name: Vec<u16> = (0..=rng.below(4)).map(|_| pick(&mut rng, &units)).collect();
            let parent = pick(&mut rng, &folders);
            if rng.below(3) == 0 {
                folders.push(add(&mut tree, parent, &name, NodeKind::Dir, rng.below(3)));
            } else {
                add(&mut tree, parent, &name, NodeKind::File, rng.below(20));
            }
        }
        for _ in 0..20 {
            let mut text = String::new();
            for _ in 0..=rng.below(2) {
                if rng.below(6) == 0 {
                    text.push_str("c:\\aA");
                }
                for _ in 0..=rng.below(4) {
                    text.push(pick(
                        &mut rng,
                        &['a', 'B', '.', '한', 'é', '\u{FFFD}', '\\', '/', '*', '?'],
                    ));
                }
                text.push(' ');
            }
            let kinds = pick(&mut rng, &[Kinds::All, Kinds::Files, Kinds::Folders]);
            let expected = naive_search(&tree, "c:\\aa", &text, kinds);
            assert_eq!(
                find(&tree, &text, kinds),
                expected,
                "round {round}: {text:?} {kinds:?}"
            );
            matched += u32::from(expected.count() > 0);
        }
    }
    assert!(matched > 500, "{matched}");
}
