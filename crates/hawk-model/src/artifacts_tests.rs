use std::time::Instant;

use super::*;
use crate::names::wide;
use crate::synth::{self, Rng};
use crate::{NewNode, NodeFlags};

/// Adds the entry at `path` with its missing folders. A trailing `\` makes it a folder.
fn put(tree: &mut Tree, path: &str, size: u64, modified: u64, flags: NodeFlags) -> NodeId {
    let mut current = tree.root();
    let mut names = path.split_terminator('\\').peekable();
    while let Some(name) = names.next() {
        let is_last = names.peek().is_none();
        let known = tree
            .children(current)
            .into_iter()
            .find(|&child| tree.name_lossy(child) == name);
        if let Some(known) = known {
            current = known;
            continue;
        }
        let is_file = is_last && !path.ends_with('\\');
        let node = NewNode {
            name: &wide(name),
            kind: if is_file {
                NodeKind::File
            } else {
                NodeKind::Dir
            },
            flags: if is_last { flags } else { NodeFlags::default() },
            logical: if is_last { size } else { 0 },
            allocated: if is_last { size } else { 0 },
            modified: if is_last { modified } else { 0 },
            created: 0,
            attributes: 0,
        };
        current = tree.add_child(current, &node).expect("add");
    }
    current
}

fn tree_at(root: &str, paths: &[&str]) -> Tree {
    let mut tree = Tree::new(&wide(root));
    for path in paths {
        put(&mut tree, path, 1, 1, NodeFlags::default());
    }
    tree
}

/// Root, kind and path of every artifact, by path.
fn list(tree: &Tree) -> Vec<(String, ArtifactKind, String)> {
    let mut all: Vec<_> = find_projects(tree)
        .into_iter()
        .flat_map(|project| {
            let root = below_root(tree, project.root);
            project
                .artifacts
                .into_iter()
                .map(move |a| (root.clone(), a.kind, below_root(tree, a.id)))
        })
        .collect();
    all.sort_by(|a, b| a.2.cmp(&b.2));
    all
}

fn below_root(tree: &Tree, id: NodeId) -> String {
    let names = tree.path_components(id);
    let names: Vec<String> = names
        .iter()
        .skip(1)
        .map(|n| String::from_utf16_lossy(n))
        .collect();
    names.join("\\")
}

#[track_caller]
fn check(paths: &[&str], expected: &[(&str, ArtifactKind, &str)]) {
    let found = list(&tree_at("C:\\", paths));
    let found: Vec<_> = found
        .iter()
        .map(|(root, kind, path)| (root.as_str(), *kind, path.as_str()))
        .collect();
    assert_eq!(found, expected, "{paths:?}");
}

#[test]
fn finds_every_kind_ignoring_case() {
    use ArtifactKind::*;
    let cases: [(&[&str], ArtifactKind, &str); 19] = [
        (
            &[r"p\CARGO.toml", r"p\Target\Debug\a"],
            RustTarget,
            "Target",
        ),
        (&[r"p\target\CACHEDIR.TAG"], RustTarget, "target"),
        (
            &[r"p\package.json", r"p\Node_Modules\a"],
            NodeModules,
            "Node_Modules",
        ),
        (&[r"p\node_modules\a"], NodeModules, "node_modules"),
        (&[r"p\App.CSPROJ", r"p\bin\Debug\a"], DotnetBuild, "bin"),
        (&[r"p\App.fsproj", r"p\obj\release\a"], DotnetBuild, "obj"),
        (&[r"p\App.vbproj", r"p\Bin\Release\a"], DotnetBuild, "Bin"),
        (&[r"p\obj\project.assets.json"], DotnetBuild, "obj"),
        (
            &[
                r"p\CMakeLists.txt",
                r"p\out\CMakeCache.txt",
                r"p\out\CMakeFiles\",
            ],
            CMakeBuild,
            "out",
        ),
        (
            // What Visual Studio, FetchContent and the checks of CMake leave behind.
            &[
                r"p\CMakeLists.txt",
                r"p\b\CMakeCache.txt",
                r"p\b\CMakeFiles\CMakeTmp\CMakeLists.txt",
                r"p\b\_deps\lib-src\CMakeLists.txt",
                r"p\b\all.sln",
                r"p\b\a.csproj",
            ],
            CMakeBuild,
            "b",
        ),
        (
            // Where Visual Studio builds, two folders below the project.
            &[
                r"p\CMakeLists.txt",
                r"p\out\x64\CMakeCache.txt",
                r"p\out\x64\CMakeFiles\",
            ],
            CMakeBuild,
            r"out\x64",
        ),
        (
            &[
                r"p\env\pyvenv.cfg",
                r"p\env\Lib\site-packages\a.py",
                r"p\env\Scripts\python.exe",
                r"p\env\Include\",
                r"p\env\.gitignore",
            ],
            PythonVenv,
            "env",
        ),
        (&[r"p\build.gradle", r"p\build\a"], GradleBuild, "build"),
        (&[r"p\build.gradle.kts", r"p\build\a"], GradleBuild, "build"),
        (
            &[r"p\settings.gradle", r"p\.gradle\a"],
            GradleBuild,
            ".gradle",
        ),
        (
            &[r"p\settings.gradle.kts", r"p\.gradle\a"],
            GradleBuild,
            ".gradle",
        ),
        (&[r"p\build.gradle", r"p\.gradle\a"], GradleBuild, ".gradle"),
        (&[r"p\my env\PyVenv.cfg"], PythonVenv, "my env"),
        (
            &[r"p\__pycache__\a.cpython-313.PYC"],
            PythonCache,
            "__pycache__",
        ),
    ];
    for (paths, kind, name) in cases {
        check(paths, &[("p", kind, &format!("p\\{name}"))]);
        assert!(!kind.to_string().is_empty() && !kind.advice().is_empty());
    }
}

#[test]
fn leaves_look_alikes_alone() {
    let cases: [&[&str]; 22] = [
        &[r"p\bin\a.exe", r"p\obj\a.obj", r"p\build\a", r"p\target\a"],
        &[r"p\target\debug\a", r"p\pom.xml"],
        &[r"p\Cargo.toml", r"p\target\readme.txt"],
        &[r"p\App.sln", r"p\bin\a"],
        &[r"p\bin\project.assets.json"],
        &[r"p\App.csproj", r"p\binaries\a", r"p\sub\bin\a"],
        &[r"p\App.csproj.user", r"p\bin\a"],
        &[
            r"p\App.csproj",
            r"p\bin\build.ps1",
            r"p\bin\tools\.git\HEAD",
        ],
        // CMake started by mistake among documents, and an environment among scripts.
        &[
            r"p\CMakeCache.txt",
            r"p\CMakeFiles\",
            r"p\src\app\CMakeLists.txt",
            r"p\thesis.docx",
        ],
        &[
            r"p\pyvenv.cfg",
            r"p\Lib\a",
            r"p\Scripts\python.exe",
            r"p\main.py",
        ],
        // An installed tool, not an environment of a project.
        &[r"Users\me\AppData\Roaming\uv\tools\ruff\pyvenv.cfg"],
        &[r"Program Files\Python313\Lib\__pycache__\a.pyc"],
        &[r"p\settings.gradle", r"p\build\a"],
        &[r"Users\me\.gradle\caches\a"],
        &[r"p\b\CMakeCache.txt"],
        &[r"p\b\CMakeCache.txt", r"p\b\CMakeFiles"],
        &[r"p\__pycache__\a.txt", r"p\cache\a.pyc"],
        &[r"p\env\pyvenv.cfg\a"],
        &[r"p\node_modules", r"p\my_node_modules\a"],
        &[r"$RECYCLE.BIN\S-1\$R1\node_modules\a"],
        &[r"p\.git\refs\heads\node_modules\a"],
        // A crate that happens to be called "build" in a Gradle project.
        &[r"p\build.gradle", r"p\build\Cargo.toml"],
    ];
    for paths in cases {
        check(paths, &[]);
    }
}

#[test]
fn never_reports_a_project_that_was_built_in_place() {
    let cmake = [r"p\CMakeCache.txt", r"p\CMakeFiles\a"];
    for source in [r"p\CMakeLists.txt", r"p\src\CMakeLists.txt", r"p\.git\HEAD"] {
        check(&[cmake[0], cmake[1], source], &[]);
    }
    for source in [
        r"p\pyproject.toml",
        r"p\requirements.txt",
        r"p\.git\HEAD",
        r"p\work\.git\HEAD",
    ] {
        check(&[r"p\pyvenv.cfg", source], &[]);
    }
}

#[test]
fn leaves_the_packages_of_installed_programs_alone() {
    for path in [
        r"Program Files\nodejs",
        r"Program Files (x86)\app",
        r"ProgramData\app",
        r"Users\me\AppData\Roaming\npm",
        r"Users\me\.vscode\extensions\e",
    ] {
        let modules = format!("{path}\\node_modules\\a");
        check(&[&modules], &[]);
        check(&[&modules, &format!("{path}\\package.json")], &[]);
        // Scanning only that folder makes no difference.
        assert_eq!(
            list(&tree_at(&format!("C:\\{path}"), &[r"node_modules\a"])),
            []
        );
    }
}

#[test]
fn does_not_follow_or_report_links() {
    let mut tree = tree_at("C:\\", &[r"p\package.json"]);
    put(&mut tree, r"p\node_modules\", 0, 0, NodeFlags::LINK);
    put(&mut tree, r"p\link\", 0, 0, NodeFlags::LINK);
    put(
        &mut tree,
        r"p\link\node_modules\a",
        1,
        1,
        NodeFlags::default(),
    );
    assert_eq!(list(&tree), []);
}

#[test]
fn looks_for_nothing_inside_an_artifact() {
    use ArtifactKind::*;
    check(
        &[
            r"p\node_modules\x\node_modules\y",
            r"p\node_modules\x\package.json",
            r"p\venv\pyvenv.cfg",
            r"p\venv\Lib\__pycache__\a.pyc",
        ],
        &[
            ("p", NodeModules, r"p\node_modules"),
            ("p", PythonVenv, r"p\venv"),
        ],
    );
}

#[test]
fn chooses_the_folder_of_the_project() {
    use ArtifactKind::*;
    // The topmost repository wins over nearer markers and over repositories in it.
    check(
        &[
            r"w\r\.git\HEAD",
            r"w\r\web\package.json",
            r"w\r\web\node_modules\a",
            r"w\r\sub\.git",
            r"w\r\sub\Cargo.toml",
            r"w\r\sub\target\debug\a",
        ],
        &[
            (r"w\r", RustTarget, r"w\r\sub\target"),
            (r"w\r", NodeModules, r"w\r\web\node_modules"),
        ],
    );
    // Without one it is the nearest marker, even above a repository-free folder.
    check(
        &[
            r"w\setup.py",
            r"w\a\requirements.txt",
            r"w\a\b\__pycache__\x.pyc",
            r"w\c\__pycache__\x.pyc",
            r"other\d\__pycache__\x.pyc",
        ],
        &[
            (r"other\d", PythonCache, r"other\d\__pycache__"),
            (r"w\a", PythonCache, r"w\a\b\__pycache__"),
            ("w", PythonCache, r"w\c\__pycache__"),
        ],
    );
    // A repository inside a plain project.
    check(
        &[
            r"w\package.json",
            r"w\r\.git\HEAD",
            r"w\r\x\node_modules\a",
            r"w\node_modules\a",
        ],
        &[
            ("w", NodeModules, r"w\node_modules"),
            (r"w\r", NodeModules, r"w\r\x\node_modules"),
        ],
    );
}

#[test]
fn groups_sums_and_sorts() {
    let mut tree = Tree::new(&wide("C:\\"));
    for (path, size, modified) in [
        (r"small\Cargo.toml", 5, 70),
        (r"small\target\debug\a", 10, 999),
        (r"big\package.json", 5, 10),
        (r"big\src\deep\a.js", 5, 30),
        (r"big\.git\index", 5, 500),
        (r"big\node_modules\a", 20, 600),
        (r"big\api\api.csproj", 5, 20),
        (r"big\api\bin\Debug\a", 40, 700),
        (r"unknown\node_modules\a", 1, 9),
    ] {
        put(&mut tree, path, size, modified, NodeFlags::default());
    }
    put(&mut tree, r"big\link", 0, 800, NodeFlags::LINK);
    // Times of folders do not count.
    put(&mut tree, r"big\empty\", 0, 900, NodeFlags::default());

    let projects = find_projects(&tree);
    let summary: Vec<_> = projects
        .iter()
        .map(|p| {
            let sizes: Vec<u64> = p
                .artifacts
                .iter()
                .map(|a| tree.total_allocated(a.id))
                .collect();
            (
                below_root(&tree, p.root),
                p.allocated,
                p.source_modified,
                sizes,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("big".to_owned(), 60, 30, vec![40, 20]),
            ("small".to_owned(), 10, 70, vec![10]),
            ("unknown".to_owned(), 1, 0, vec![1]),
        ]
    );
}

#[test]
fn works_from_the_scanned_folder_and_on_several_drives() {
    let project = [r"Cargo.toml", r"target\debug\a"];
    let one = tree_at(r"C:\work\p", &project);
    let found = find_projects(&one);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].root, one.root());

    // The scanned folder itself is not offered, and nothing is looked for in it.
    let inside = tree_at(r"D:\p\node_modules", &[r"x\__pycache__\a.pyc"]);
    assert_eq!(find_projects(&inside), []);
    let bin = tree_at(r"D:\$Recycle.Bin\S-1", &[r"$R1\node_modules\a"]);
    assert_eq!(find_projects(&bin), []);

    let joined = Tree::join(&wide("PC"), &[one, inside, bin]).expect("join");
    let found = find_projects(&joined);
    assert_eq!(found.len(), 1);
    assert_eq!(joined.parent(found[0].root), Some(joined.root()));
}

/// A tree of names that matter, put together at random.
fn random_tree(rng: &mut Rng, entries: u64) -> Tree {
    const FOLDER_NAMES: [&str; 16] = [
        "target",
        "debug",
        "node_modules",
        "bin",
        "obj",
        "build",
        ".gradle",
        "CMakeFiles",
        "__pycache__",
        ".git",
        "$Recycle.Bin",
        "AppData",
        "src",
        "a",
        "b",
        "c",
    ];
    let mut tree = Tree::new(&wide("C:\\"));
    let mut folders = vec![tree.root()];
    for _ in 0..entries {
        let parent = folders[rng.below(folders.len() as u64) as usize];
        let is_folder = rng.below(3) == 0;
        let name = if is_folder {
            FOLDER_NAMES[rng.below(16) as usize]
        } else {
            let known = rng.below(FILES.len() as u64 + 3) as usize;
            FILES
                .get(known)
                .map_or(["a.csproj", "a.pyc", "a.txt"][known % 3], |f| f.0)
        };
        let node = NewNode {
            name: &wide(name),
            kind: if is_folder {
                NodeKind::Dir
            } else {
                NodeKind::File
            },
            flags: if rng.below(20) == 0 {
                NodeFlags::LINK
            } else {
                NodeFlags::default()
            },
            logical: 0,
            allocated: rng.below(100),
            modified: rng.below(1000),
            created: 0,
            attributes: 0,
        };
        let id = tree.add_child(parent, &node).expect("add");
        if is_folder && !node.flags.contains(NodeFlags::LINK) {
            folders.push(id);
        }
    }
    tree
}

#[test]
fn keeps_its_promises_on_random_trees() {
    let mut total = 0;
    for seed in 0..300 {
        let tree = random_tree(&mut Rng::new(seed), 400);
        let projects = find_projects(&tree);
        let artifacts: Vec<NodeId> = projects
            .iter()
            .flat_map(|p| p.artifacts.iter().map(|a| a.id))
            .collect();
        total += artifacts.len();
        // Straight from the definition: walks up from every file.
        let is_source = |file: NodeId| {
            !tree.ancestors(file).iter().any(|&id| {
                let name = tree.name_lossy(id);
                artifacts.contains(&id)
                    || name == ".git"
                    || name == "$Recycle.Bin"
                    || tree.flags(id).contains(NodeFlags::LINK)
            })
        };
        let sources: Vec<NodeId> = tree.file_ids().filter(|&id| is_source(id)).collect();

        assert!(
            projects.is_sorted_by_key(|p| Reverse(p.allocated)),
            "seed {seed}"
        );
        let mut roots: Vec<NodeId> = projects.iter().map(|p| p.root).collect();
        roots.sort();
        roots.dedup();
        assert_eq!(roots.len(), projects.len(), "seed {seed}");
        for project in &projects {
            let sizes = project.artifacts.iter().map(|a| tree.total_allocated(a.id));
            assert!(sizes.clone().is_sorted_by_key(Reverse), "seed {seed}");
            assert_eq!(project.allocated, sizes.sum::<u64>(), "seed {seed}");
            for artifact in &project.artifacts {
                let mut above = tree.ancestors(artifact.id);
                above.pop();
                assert!(above.contains(&project.root), "seed {seed}");
                assert!(
                    !above.iter().any(|id| artifacts.contains(id)),
                    "seed {seed}"
                );
                assert!(
                    !tree.flags(artifact.id).contains(NodeFlags::LINK),
                    "seed {seed}"
                );
            }
            let newest = sources
                .iter()
                .filter(|&&file| tree.ancestors(file).contains(&project.root))
                .map(|&file| tree.modified(file))
                .max();
            assert_eq!(project.source_modified, newest.unwrap_or(0), "seed {seed}");
        }
        let sum: u64 = projects.iter().map(|p| p.allocated).sum();
        assert!(sum <= tree.total_allocated(tree.root()), "seed {seed}");
    }
    assert!(total > 1000, "only {total} artifacts in all trees");
}

#[test]
fn handles_a_very_deep_tree() {
    let mut tree = Tree::new(&wide("C:\\"));
    let mut current = tree.root();
    for _ in 0..5_000 {
        for name in ["node_modules", "d"] {
            let node = NewNode {
                name: &wide(name),
                kind: NodeKind::Dir,
                flags: NodeFlags::default(),
                logical: 0,
                allocated: 1,
                modified: 0,
                created: 0,
                attributes: 0,
            };
            let id = tree.add_child(current, &node).expect("add");
            if name == "d" {
                current = id;
            }
        }
    }
    let projects = find_projects(&tree);
    assert_eq!(projects.len(), 5_000);
    assert!(projects.iter().all(|p| p.allocated == 1));
}

#[test]
fn is_fast_on_a_million_files() {
    let seed = 11;
    let mut tree = synth::generate(seed, 1_000_000);
    let folders: Vec<NodeId> = (0..)
        .take(tree.len())
        .map(NodeId)
        .filter(|&id| tree.kind(id) == NodeKind::Dir)
        .step_by(50)
        .collect();
    for &folder in &folders {
        for (name, kind) in [
            ("node_modules", NodeKind::Dir),
            ("package.json", NodeKind::File),
        ] {
            let node = NewNode {
                name: &wide(name),
                kind,
                flags: NodeFlags::default(),
                logical: 1,
                allocated: 4096,
                modified: 1,
                created: 0,
                attributes: 0,
            };
            tree.add_child(folder, &node).expect("add");
        }
    }
    let start = Instant::now();
    let projects = find_projects(&tree);
    let elapsed = start.elapsed();
    println!(
        "seed {seed}: {} projects in {} entries, {elapsed:?}",
        projects.len(),
        tree.len()
    );
    assert_eq!(projects.len(), folders.len(), "seed {seed}");
    assert!(elapsed.as_secs() < 10, "{elapsed:?}");
}
