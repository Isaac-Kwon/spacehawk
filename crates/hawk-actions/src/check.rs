//! Comparing an item on disk with the scan, without following links.
//!
//! Compared are the kind, size, creation time, modified time and attributes of a file,
//! and of every entry in a folder. Any difference is a refusal. Only attribute bits that
//! say nothing new are left out ([`IGNORED_ATTRIBUTES`]); even a changed archive bit
//! counts, because it is set when a file is written.
//!
//! Not noticed: a change of the contents that keeps size and modified time, alternate data
//! streams, permissions, and, inside folders, writes by a program that still has the file
//! open, since the folder listing shows them only when it is closed.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use hawk_platform::fs::{EntryInfo, attr, list_dir, name_to_wide, stat};
use hawk_platform::path::strip_verbatim_wide;

use crate::path::WinPath;
use crate::plan::{check_attributes, check_inner};
use crate::report::{Change, Refusal};
use crate::target::{Known, Target};

/// `DIRECTORY` is compared as the kind. `NORMAL` (0x80) only means "no other bit". The two
/// highest exist only in NTFS records, where they mark folders and index views.
const IGNORED_ATTRIBUTES: u32 = attr::DIRECTORY | 0x80 | 0x1000_0000 | 0x2000_0000;

/// What a successful check found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Checked {
    /// Logical bytes of the file or of all files in the folder.
    pub(crate) logical: u64,
    /// Length of the longest path below the folder, each name counted with its separator.
    pub(crate) deepest: usize,
}

/// Why a check did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stop {
    Refused(Refusal),
    Cancelled,
}

impl From<Refusal> for Stop {
    fn from(reason: Refusal) -> Self {
        Self::Refused(reason)
    }
}

/// Every check of an item that needs the disk.
pub(crate) fn inspect(
    path: &WinPath,
    target: &Target,
    cancel: &AtomicBool,
) -> Result<Checked, Stop> {
    for folder in path.ancestors() {
        let info = read(&folder.verbatim())?;
        if info.is_link || info.attributes & attr::REPARSE_POINT != 0 {
            return Err(Refusal::LinkAbove.into());
        }
    }
    let verbatim = path.verbatim();
    let checked = compare_item(&verbatim, target, cancel)?;
    // The path Windows resolves this to must be the same. This finds what the names do
    // not show: short names, substituted and network drives, case-sensitive folders.
    let real = fs::canonicalize(&verbatim).map_err(unreadable)?;
    let real = strip_verbatim_wide(&name_to_wide(real.as_os_str()));
    let same = WinPath::parse(&real)
        .is_ok_and(|real| real.key() == path.key() && real.names.last() == path.names.last());
    if same {
        Ok(checked)
    } else {
        Err(Refusal::Alias.into())
    }
}

fn unreadable(error: std::io::Error) -> Refusal {
    if error.kind() == std::io::ErrorKind::NotFound {
        Refusal::Missing
    } else {
        Refusal::Unreadable(error.to_string())
    }
}

fn read(path: &Path) -> Result<EntryInfo, Refusal> {
    stat(path).map_err(unreadable)
}

/// Compares the item at `path` with the scan. The path must keep names as they are.
pub(crate) fn compare_item(
    path: &Path,
    target: &Target,
    cancel: &AtomicBool,
) -> Result<Checked, Stop> {
    let info = read(path)?;
    check_attributes(info.is_link, info.attributes)?;
    let known = Known {
        name: Box::default(),
        is_dir: target.is_dir,
        is_link: target.is_link,
        size: target.size,
        created: target.created,
        modified: target.modified,
        attributes: target.attributes,
        children: 0..0,
    };
    if let Some(change) = difference(&info, &known) {
        return Err(Refusal::Changed(change).into());
    }
    if target.is_dir {
        compare_contents(path, target, cancel)
    } else {
        Ok(Checked {
            logical: info.size,
            deepest: 0,
        })
    }
}

fn difference(now: &EntryInfo, known: &Known) -> Option<Change> {
    let bits = |attributes: u32| attributes & !IGNORED_ATTRIBUTES;
    if now.is_dir != known.is_dir || now.is_link != known.is_link {
        Some(Change::Kind)
    } else if !now.is_dir && now.size != known.size {
        // The size of a folder depends on who is asked; its entries are compared instead.
        Some(Change::Size)
    } else if now.created != known.created {
        Some(Change::Created)
    } else if now.modified != known.modified {
        Some(Change::Modified)
    } else if bits(now.attributes) != bits(known.attributes) {
        Some(Change::Attributes)
    } else {
        None
    }
}

/// Walks the folder and compares every entry. It goes only where the scan has been and
/// stops at the first difference, so the work is bounded by the size of the scan.
fn compare_contents(root: &Path, target: &Target, cancel: &AtomicBool) -> Result<Checked, Stop> {
    let changed = || Stop::from(Refusal::Changed(Change::Contents));
    let contents = target.contents.as_ref().ok_or(Refusal::UnknownContents)?;
    let mut checked = Checked::default();
    let mut pending = vec![(root.to_path_buf(), contents.top(), 0_usize)];
    while let Some((folder, range, depth)) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Stop::Cancelled);
        }
        let listing = list_dir(&folder).map_err(unreadable)?;
        if listing.entry_errors > 0 {
            let error = "an entry of the folder cannot be read".to_string();
            return Err(Refusal::Unreadable(error).into());
        }
        let known = contents.slice(range);
        if listing.entries.len() != known.len() {
            return Err(changed());
        }
        let mut now: Vec<(Vec<u16>, EntryInfo)> = listing
            .entries
            .into_iter()
            .map(|entry| (name_to_wide(&entry.name), entry))
            .collect();
        now.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for ((name, info), known) in now.into_iter().zip(known) {
            check_inner(info.is_link, info.attributes)?;
            if *name != *known.name {
                return Err(changed());
            }
            let path = folder.join(&info.name);
            // Listings can lag behind for hard-linked files, and a scan of the MFT saw the
            // file itself. So a difference counts only if the file itself shows it too.
            if difference(&info, known).is_some() && difference(&read(&path)?, known).is_some() {
                return Err(changed());
            }
            let depth = depth.saturating_add(name.len()).saturating_add(1);
            checked.deepest = checked.deepest.max(depth);
            if known.is_dir {
                pending.push((path, known.children.clone(), depth));
            } else {
                checked.logical = checked.logical.saturating_add(known.size);
            }
        }
    }
    Ok(checked)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU32;

    use hawk_model::{NewNode, NodeFlags, NodeId, NodeKind, Tree};

    use super::*;

    /// A new folder under the temp directory, removed on drop.
    pub(crate) struct TempDir(pub(crate) PathBuf);

    impl TempDir {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "hawk-actions-{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).expect("create");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            // Does not follow links.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn add(tree: &mut Tree, parent: NodeId, path: &Path, info: &EntryInfo) -> NodeId {
        let name = name_to_wide(&info.name);
        let id = tree
            .add_child(
                parent,
                &NewNode {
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
                },
            )
            .expect("add");
        if info.is_dir && !info.is_link {
            for entry in list_dir(path).expect("list").entries {
                // The file itself, because listings can lag behind just after a change.
                let path = path.join(&entry.name);
                add(tree, id, &path, &stat(&path).expect("stat"));
            }
        }
        id
    }

    /// Scans one item.
    pub(crate) fn scan(path: &Path) -> Target {
        let parent = path.parent().expect("parent");
        let mut tree = Tree::new(&name_to_wide(parent.as_os_str()));
        let root = tree.root();
        let id = add(&mut tree, root, path, &stat(path).expect("stat"));
        Target::from_tree(&tree, id)
    }

    fn compare(path: &Path, target: &Target) -> Result<Checked, Stop> {
        compare_item(path, target, &AtomicBool::new(false))
    }

    fn changed(change: Change) -> Result<Checked, Stop> {
        Err(Stop::Refused(Refusal::Changed(change)))
    }

    #[test]
    fn recognizes_an_unchanged_file_and_refuses_a_changed_one() {
        let temp = TempDir::new();
        let path = temp.0.join("a.txt");
        fs::write(&path, b"one").expect("write");
        let target = scan(&path);
        assert_eq!(compare(&path, &target).map(|c| c.logical), Ok(3));

        fs::write(&path, b"longer").expect("write");
        assert_eq!(compare(&path, &target), changed(Change::Size));

        let mut other = scan(&path);
        other.modified -= 1;
        assert_eq!(compare(&path, &other), changed(Change::Modified));
        let mut other = scan(&path);
        other.created += 1;
        assert_eq!(compare(&path, &other), changed(Change::Created));
        let mut other = scan(&path);
        other.attributes ^= attr::ARCHIVE;
        assert_eq!(compare(&path, &other), changed(Change::Attributes));

        let before = scan(&path);
        fs::remove_file(&path).expect("remove");
        assert_eq!(
            compare(&path, &before),
            Err(Stop::Refused(Refusal::Missing))
        );
        fs::create_dir(&path).expect("folder");
        assert_eq!(compare(&path, &before), changed(Change::Kind));
    }

    #[test]
    fn notices_every_change_inside_a_folder() {
        let temp = TempDir::new();
        let root = temp.0.join("root");
        let deep = root.join("sub").join("deep");
        fs::create_dir_all(&deep).expect("folders");
        fs::write(root.join("a"), b"12345").expect("a");
        fs::write(deep.join("b"), b"123").expect("b");
        let target = scan(&root);
        let checked = compare(&root, &target).expect("unchanged");
        assert_eq!(checked.logical, 8);
        assert_eq!(checked.deepest, r"\sub\deep\b".len());

        // Changes the size of a file deep inside but no folder above it.
        fs::write(deep.join("b"), b"1234").expect("b");
        assert_eq!(compare(&root, &target), changed(Change::Contents));
        let target = scan(&root);
        assert!(compare(&root, &target).is_ok());
        fs::write(deep.join("new"), b"").expect("new");
        assert_eq!(compare(&root, &target), changed(Change::Contents));
        let target = scan(&root);
        fs::rename(deep.join("new"), deep.join("other")).expect("rename");
        assert_eq!(compare(&root, &target), changed(Change::Contents));
    }

    /// The MFT scanner gives further names of a file the size 0.
    #[test]
    fn recognizes_a_folder_with_a_further_name_of_a_file() {
        let temp = TempDir::new();
        let root = temp.0.join("root");
        fs::create_dir(&root).expect("root");
        let name = root.join("b");
        fs::write(temp.0.join("a"), b"12345").expect("a");
        fs::hard_link(temp.0.join("a"), &name).expect("hard link");

        let mut tree = Tree::new(&name_to_wide(temp.0.as_os_str()));
        let mut add = |parent, path: &Path, kind, flags, logical| {
            let info = stat(path).expect("stat");
            let new = NewNode {
                name: &name_to_wide(&info.name),
                kind,
                flags,
                logical,
                allocated: 0,
                modified: info.modified,
                created: info.created,
                attributes: info.attributes,
            };
            tree.add_child(parent, &new).expect("add")
        };
        let (top, plain) = (NodeId(0), NodeFlags::default());
        add(top, &temp.0.join("a"), NodeKind::File, plain, 5);
        let dir = add(top, &root, NodeKind::Dir, plain, 0);
        let link = add(dir, &name, NodeKind::File, NodeFlags::HARD_LINK, 0);

        let checked = compare(&root, &Target::from_tree(&tree, dir)).expect("unchanged");
        assert_eq!(checked.logical, 5);
        assert!(compare(&name, &Target::from_tree(&tree, link)).is_ok());
        fs::write(&name, b"123456").expect("change");
        assert!(compare(&root, &Target::from_tree(&tree, dir)).is_err());
        assert!(compare(&name, &Target::from_tree(&tree, link)).is_err());
    }

    #[test]
    fn stops_when_cancelled() {
        let temp = TempDir::new();
        let target = scan(&temp.0);
        assert_eq!(
            compare_item(&temp.0, &target, &AtomicBool::new(true)),
            Err(Stop::Cancelled)
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_that_appeared_after_the_scan() {
        let temp = TempDir::new();
        let root = temp.0.join("root");
        fs::create_dir(&root).expect("root");
        fs::write(root.join("x"), b"").expect("x");
        let target = scan(&root);
        fs::remove_file(root.join("x")).expect("remove");
        std::os::unix::fs::symlink(&temp.0, root.join("x")).expect("link");
        // The folder's own time has changed too, so only the entries are compared here.
        assert_eq!(
            compare_contents(&root, &target, &AtomicBool::new(false)),
            Err(Stop::Refused(Refusal::ContainsLink))
        );
    }
}
