#![forbid(unsafe_code)]
#![cfg(windows)]
//! Real deletions. Every test deletes only inside a folder that it created itself.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use hawk_actions::{Change, How, Outcome, Refusal, Target, execute, plan};
use hawk_model::{NewNode, NodeFlags, NodeId, NodeKind, Tree};
use hawk_platform::fs::{EntryInfo, list_dir, name_to_wide, stat};
use hawk_platform::launch;
use hawk_platform::path::plain_path;

/// A new folder, removed on drop. `remove_dir_all` removes links, not their targets.
struct Scratch(PathBuf);

impl Scratch {
    fn new(base: &Path) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        // The temporary folder is often given with a short name, which is refused.
        let base = plain_path(&fs::canonicalize(base).expect("canonical base"));
        let path = base.join(format!(
            "spacehawk-actions-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("create scratch folder");
        Self(path)
    }

    fn temp() -> Self {
        Self::new(&std::env::temp_dir())
    }

    /// Under the user profile but outside the application data folders.
    fn profile() -> Self {
        let profile: OsString = std::env::var_os("USERPROFILE").expect("USERPROFILE");
        Self::new(Path::new(&profile))
    }

    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, data).expect("write");
        path
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir(&path).expect("create folder");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            println!("could not remove {}: {error}", self.0.display());
        }
    }
}

fn add(tree: &mut Tree, parent: NodeId, path: &Path, listed: &EntryInfo) -> NodeId {
    // Like the walker, which asks the folders that it opens about themselves.
    let own = (listed.is_dir && !listed.is_link).then(|| stat(path).expect("stat"));
    let info = own.as_ref().unwrap_or(listed);
    let name = name_to_wide(&info.name);
    let node = NewNode {
        name: &name,
        kind: if info.is_dir {
            NodeKind::Dir
        } else {
            NodeKind::File
        },
        flags: if info.is_link {
            NodeFlags::LINK
        } else {
            NodeFlags::default()
        },
        logical: if info.is_dir { 0 } else { info.size },
        allocated: 0,
        modified: info.modified,
        created: info.created,
        attributes: info.attributes,
    };
    let id = tree.add_child(parent, &node).expect("add");
    if info.is_dir && !info.is_link {
        for entry in list_dir(path).expect("list").entries {
            add(tree, id, &path.join(&entry.name), &entry);
        }
    }
    id
}

/// What the directory walker would know: files and links as their folder lists them,
/// folders as they describe themselves.
fn scan(path: &Path) -> Target {
    let parent = path.parent().expect("parent");
    let info = list_dir(parent)
        .expect("list")
        .entries
        .into_iter()
        .find(|entry| Some(entry.name.as_os_str()) == path.file_name())
        .expect("entry");
    let mut tree = Tree::new(&name_to_wide(parent.as_os_str()));
    let root = tree.root();
    let id = add(&mut tree, root, path, &info);
    Target::from_tree(&tree, id)
}

/// Plans and executes; the plan must accept everything.
fn delete(targets: Vec<Target>, how: How) -> Vec<Outcome> {
    let plan = plan(targets, how);
    let reasons: Vec<String> = plan
        .refused
        .iter()
        .map(|(target, reason)| format!("{}: {reason}", target.path_lossy()))
        .collect();
    assert!(reasons.is_empty(), "{reasons:?}");
    let outcomes = execute(plan.confirm(), &AtomicBool::new(false), &mut |_| {});
    for outcome in &outcomes {
        println!("{outcome}");
    }
    outcomes
}

fn planned_refusal(target: Target, how: How) -> Option<Refusal> {
    plan(vec![target], how)
        .refused
        .pop()
        .map(|(_, reason)| reason)
}

fn refused(outcomes: &[Outcome]) -> Option<&Refusal> {
    match outcomes {
        [Outcome::Refused { reason, .. }] => Some(reason),
        _ => None,
    }
}

#[test]
fn a_plan_touches_nothing() {
    let scratch = Scratch::temp();
    let file = scratch.file("a.txt", b"data");
    let plan = plan(vec![scan(&file)], How::Permanent);
    assert_eq!(plan.item_count(), 1);
    drop(plan.confirm());
    assert_eq!(fs::read(&file).expect("still there"), b"data");
}

#[test]
fn deletes_permanently_inside_the_temporary_folder() {
    let scratch = Scratch::temp();
    let file = scratch.file("a \u{d55c}\u{ae00}, b.txt", b"data");
    let other = scratch.file("other.txt", b"other");
    let folder = scratch.dir("folder");
    fs::create_dir(folder.join("sub")).expect("sub");
    fs::write(folder.join("sub").join("b.txt"), b"inner").expect("b");
    let outcomes = delete(vec![scan(&file), scan(&folder)], How::Permanent);
    assert!(matches!(
        outcomes.as_slice(),
        [Outcome::Deleted { .. }, Outcome::Deleted { .. }]
    ));
    assert!(!file.exists() && !folder.exists());
    assert_eq!(fs::read(&other).expect("untouched"), b"other");
}

#[test]
fn recycles_a_file_and_a_folder_in_the_user_profile() {
    let scratch = Scratch::profile();
    let file = scratch.file("a.txt", b"recycled file");
    let other = scratch.file("other.txt", b"other");
    let folder = scratch.dir("folder.d");
    fs::write(folder.join("b.txt"), b"recycled folder").expect("b");
    let outcomes = delete(vec![scan(&file), scan(&folder)], How::Recycle);
    let [
        Outcome::Recycled {
            data_path: file_data,
            ..
        },
        Outcome::Recycled {
            data_path: folder_data,
            ..
        },
    ] = outcomes.as_slice()
    else {
        panic!("not recycled: {outcomes:?}");
    };
    assert_eq!(fs::read(file_data).expect("data"), b"recycled file");
    assert_eq!(
        fs::read(folder_data.join("b.txt")).expect("data"),
        b"recycled folder"
    );
    // Neither the items nor any test item is left behind.
    let left: Vec<PathBuf> = list_dir(&scratch.0)
        .expect("list")
        .entries
        .into_iter()
        .map(|entry| scratch.0.join(entry.name))
        .collect();
    assert_eq!(left, [other]);
}

#[test]
fn refuses_the_recycle_bin_in_the_application_data_folders() {
    // The temporary folder is below AppData\Local for ordinary accounts.
    let local = std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA");
    let scratch = Scratch::new(Path::new(&local));
    let file = scratch.file("a.txt", b"data");
    assert_eq!(
        planned_refusal(scan(&file), How::Recycle),
        Some(Refusal::AppData)
    );
    assert!(file.exists());
}

#[test]
fn refuses_a_file_that_changed_since_the_scan() {
    for how in [How::Recycle, How::Permanent] {
        let scratch = Scratch::profile();
        let file = scratch.file("a.txt", b"before");
        let target = scan(&file);
        fs::write(&file, b"changed").expect("change");
        assert_eq!(
            refused(&delete(vec![target], how)),
            Some(&Refusal::Changed(Change::Size))
        );
        assert_eq!(fs::read(&file).expect("still there"), b"changed");

        let target = scan(&file);
        fs::remove_file(&file).expect("remove");
        assert_eq!(refused(&delete(vec![target], how)), Some(&Refusal::Missing));
    }
}

#[test]
fn refuses_a_folder_that_gained_a_file_deep_inside() {
    let scratch = Scratch::temp();
    let folder = scratch.dir("folder");
    let deep = folder.join("one").join("two");
    fs::create_dir_all(&deep).expect("folders");
    let target = scan(&folder);
    fs::write(deep.join("precious.txt"), b"precious").expect("write");
    assert_eq!(
        refused(&delete(vec![target], How::Permanent)),
        Some(&Refusal::Changed(Change::Contents))
    );
    assert_eq!(
        fs::read(deep.join("precious.txt")).expect("still there"),
        b"precious"
    );
}

#[test]
fn files_beyond_a_junction_survive() {
    for how in [How::Recycle, How::Permanent] {
        let scratch = Scratch::profile();
        let outside = scratch.dir("outside");
        let precious = outside.join("precious.bin");
        let bytes: Vec<u8> = (0..=255).cycle().take(10_000).collect();
        fs::write(&precious, &bytes).expect("write");
        let folder = scratch.dir("folder");
        let link = folder.join("link");

        // Scanned without the junction, which appears before the deletion.
        let before = scan(&folder);
        launch::make_junction(&link, &outside).expect("junction");
        assert!(refused(&delete(vec![before], how)).is_some());

        // The junction itself, and the folder it is in.
        assert_eq!(planned_refusal(scan(&link), how), Some(Refusal::Link));
        assert_eq!(
            planned_refusal(scan(&folder), how),
            Some(Refusal::ContainsLink)
        );

        // A path that leads through the junction.
        assert_eq!(
            refused(&delete(vec![scan(&link.join("precious.bin"))], how)),
            Some(&Refusal::LinkAbove)
        );
        assert!(link.exists());
        assert_eq!(fs::read(&precious).expect("survived"), bytes);
    }
}

#[test]
fn refuses_the_places_of_this_computer() {
    for name in ["SystemRoot", "ProgramFiles", "ProgramData", "USERPROFILE"] {
        let place = PathBuf::from(std::env::var_os(name).expect(name));
        // Only planned, never executed; the times are made up.
        let target = Target {
            path: name_to_wide(place.as_os_str()),
            is_dir: true,
            is_link: false,
            size: 0,
            created: 1,
            modified: 1,
            attributes: 0x10,
            allocated: 0,
            files: 0,
            contents: None,
        };
        assert!(
            matches!(
                planned_refusal(target, How::Permanent),
                Some(Refusal::Protected(_))
            ),
            "{name}"
        );
    }
}

#[test]
fn deletes_empty_folders() {
    for how in [How::Recycle, How::Permanent] {
        let scratch = Scratch::profile();
        let single = scratch.dir("single");
        let nest = scratch.dir("nest");
        fs::create_dir_all(nest.join("a").join("b")).expect("folders");
        let outcomes = delete(vec![scan(&single), scan(&nest)], how);
        assert!(
            outcomes.iter().all(|outcome| matches!(
                (how, outcome),
                (How::Recycle, Outcome::Recycled { .. })
                    | (How::Permanent, Outcome::Deleted { .. })
            )),
            "{outcomes:?}"
        );
        assert!(!single.exists() && !nest.exists());
    }
}

#[test]
fn refuses_an_empty_folder_that_received_a_file() {
    for how in [How::Recycle, How::Permanent] {
        let scratch = Scratch::profile();
        let folder = scratch.dir("folder");
        let target = scan(&folder);
        let file = folder.join("precious.txt");
        fs::write(&file, b"precious").expect("write");
        let reason = delete(vec![target.clone()], how);
        assert!(
            matches!(refused(&reason), Some(Refusal::Changed(_))),
            "{reason:?}"
        );

        // The new entry alone is enough, whatever the time of the folder says.
        let now = scan(&folder);
        let target = Target {
            modified: now.modified,
            ..target
        };
        assert_eq!(
            refused(&delete(vec![target], how)),
            Some(&Refusal::Changed(Change::Contents))
        );
        assert_eq!(fs::read(&file).expect("still there"), b"precious");
    }
}
