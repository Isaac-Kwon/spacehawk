//! Finding a folder by the path a client gives. Only the names in memory are compared; the
//! file system is never asked.

use hawk_model::diff::{Diff, DiffId, DiffKind};
use hawk_model::{NodeId, NodeKind, Tree, names};

use super::output::{clean, quoted, quoted_path};

/// How many folders a message suggests.
const SUGGESTED: usize = 5;

/// Folders and files with names, below a root that is named with a whole path.
pub(super) trait Names {
    type Id: Copy;
    fn root(&self) -> Self::Id;
    fn entries(&self, folder: Self::Id) -> Vec<Self::Id>;
    fn name(&self, id: Self::Id) -> Vec<u16>;
    fn is_folder(&self, id: Self::Id) -> bool;
    fn size(&self, id: Self::Id) -> u64;
}

impl Names for Tree {
    type Id = NodeId;

    fn root(&self) -> NodeId {
        self.root()
    }

    fn entries(&self, folder: NodeId) -> Vec<NodeId> {
        self.children(folder)
    }

    fn name(&self, id: NodeId) -> Vec<u16> {
        self.name_wide(id)
    }

    fn is_folder(&self, id: NodeId) -> bool {
        self.kind(id) == NodeKind::Dir
    }

    fn size(&self, id: NodeId) -> u64 {
        self.total_allocated(id)
    }
}

impl Names for Diff {
    type Id = DiffId;

    fn root(&self) -> DiffId {
        self.root()
    }

    fn entries(&self, folder: DiffId) -> Vec<DiffId> {
        self.children(folder)
    }

    fn name(&self, id: DiffId) -> Vec<u16> {
        self.name_wide(id)
    }

    fn is_folder(&self, id: DiffId) -> bool {
        self.entry(id)
            .is_some_and(|entry| entry.kind == DiffKind::Folder)
    }

    fn size(&self, id: DiffId) -> u64 {
        self.entry(id)
            .map_or(0, |entry| entry.before.max(entry.after))
    }
}

/// The folder at `path`, which is a full path or one relative to the root; the root itself if
/// there is no path. The message of an error says how far the path exists.
pub(super) fn find_folder<N: Names>(names: &N, path: Option<&str>) -> Result<N::Id, String> {
    let path = path.unwrap_or_default();
    let root_name = names::lossy(&names.name(names.root()));
    let root: Vec<&str> = parts(&root_name).collect();
    let wanted: Vec<&str> = parts(path).collect();

    let begins_with_root = wanted.len() >= root.len()
        && root
            .iter()
            .zip(&wanted)
            .all(|(name, wanted)| closeness(&names::wide(name), wanted).is_some());
    let has_drive = wanted
        .first()
        .is_some_and(|first| first.len() == 2 && first.ends_with(':'));
    let is_rooted = path.starts_with(['/', '\\']);
    let below = if (has_drive || is_rooted) && begins_with_root {
        wanted.get(root.len()..).unwrap_or_default()
    } else if has_drive {
        return Err(format!(
            "{} is outside of this scan, which is of {}; scan that place to look at it",
            quoted(path),
            quoted_path(&root_name)
        ));
    } else {
        wanted.as_slice()
    };

    let mut current = names.root();
    let mut reached = clean(&root_name);
    for wanted in below {
        let entries = names.entries(current);
        current = match pick(names, &entries, wanted) {
            Pick::One(id) => id,
            Pick::Several => {
                return Err(format!(
                    "more than one folder in {} matches {}; list that folder and use the exact \
                     name",
                    quoted_path(&reached),
                    quoted(wanted)
                ));
            }
            Pick::File => {
                return Err(format!(
                    "{} in {} is a file, not a folder; use the path of the folder",
                    quoted(wanted),
                    quoted_path(&reached)
                ));
            }
            Pick::Nothing => {
                return Err(format!(
                    "this scan has no folder {} in {}, which exists; {}",
                    quoted(wanted),
                    quoted_path(&reached),
                    suggest(names, entries)
                ));
            }
        };
        if !reached.ends_with(['/', '\\']) {
            reached.push(if root_name.contains('/') { '/' } else { '\\' });
        }
        reached.push_str(&clean(&names::lossy(&names.name(current))));
    }
    Ok(current)
}

/// The names in a path, without the prefix of a verbatim path.
fn parts(path: &str) -> impl Iterator<Item = &str> {
    path.strip_prefix(r"\\?\")
        .unwrap_or(path)
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
}

enum Pick<T> {
    One(T),
    Several,
    File,
    Nothing,
}

/// The folder whose name is closest to `wanted`.
fn pick<N: Names>(names: &N, entries: &[N::Id], wanted: &str) -> Pick<N::Id> {
    let mut best = None;
    let mut picked = Pick::Nothing;
    for &id in entries {
        let Some(closeness) = closeness(&names.name(id), wanted) else {
            continue;
        };
        if !names.is_folder(id) {
            if matches!(picked, Pick::Nothing) {
                picked = Pick::File;
            }
            continue;
        }
        if best.is_none_or(|best| closeness < best) {
            best = Some(closeness);
            picked = Pick::One(id);
        } else if best == Some(closeness) {
            picked = Pick::Several;
        }
    }
    picked
}

/// How a name matches: 0 exactly, then in the readable form, then as results show it, and
/// then both without regard to case.
fn closeness(name: &[u16], wanted: &str) -> Option<u8> {
    if wanted.encode_utf16().eq(name.iter().copied()) {
        return Some(0);
    }
    let lossy = names::lossy(name);
    if lossy == wanted {
        return Some(1);
    }
    let cleaned = clean(&lossy);
    if cleaned == wanted {
        return Some(2);
    }
    let wanted = lower(wanted);
    if lower(&lossy) == wanted {
        return Some(3);
    }
    (lower(&cleaned) == wanted).then_some(4)
}

fn lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Names the largest of the folders there are.
fn suggest<N: Names>(names: &N, entries: Vec<N::Id>) -> String {
    let mut folders = entries;
    folders.retain(|&id| names.is_folder(id));
    folders.sort_by_key(|&id| std::cmp::Reverse(names.size(id)));
    if folders.is_empty() {
        return "there are no folders in it".to_string();
    }
    let largest: Vec<String> = folders
        .iter()
        .take(SUGGESTED)
        .map(|&id| quoted(&names::lossy(&names.name(id))))
        .collect();
    format!("the largest folders there are {}", largest.join(", "))
}

#[cfg(test)]
mod tests {
    use super::super::testing::{ROOT, file, folder, wide_folder};
    use super::*;

    fn tree() -> (Tree, NodeId, NodeId) {
        let mut tree = Tree::new(&names::wide("C:\\"));
        let users = folder(&mut tree, ROOT, "Users");
        let me = folder(&mut tree, users, "나");
        file(&mut tree, me, "a.txt", 10);
        (tree, users, me)
    }

    #[test]
    fn full_and_relative_paths_in_any_form_are_found() {
        let (tree, users, me) = tree();
        let find = |path| find_folder(&tree, Some(path));
        assert_eq!(find_folder(&tree, None), Ok(tree.root()));
        for path in ["", "C:\\", "c:", "C:/", "\\", ".", r"\\?\C:\"] {
            assert_eq!(find(path), Ok(tree.root()), "{path}");
        }
        for path in ["Users", "users/", r"c:\USERS\", r"\Users", r"\\?\C:\Users"] {
            assert_eq!(find(path), Ok(users), "{path}");
        }
        for path in [r"C:\Users\나", "Users/나/"] {
            assert_eq!(find(path), Ok(me), "{path}");
        }
    }

    #[test]
    fn a_scan_of_a_folder_knows_its_whole_path() {
        for root in [r"D:\data\set", "/data/set"] {
            let mut tree = Tree::new(&names::wide(root));
            let sub = folder(&mut tree, ROOT, "sub");
            // Looks like the beginning of the root.
            let data = folder(&mut tree, ROOT, "data");
            let find = |path: &str| find_folder(&tree, Some(path));
            assert_eq!(find(root), Ok(tree.root()));
            assert_eq!(find(&format!("{root}/sub")), Ok(sub));
            assert_eq!(find("sub"), Ok(sub));
            assert_eq!(find("data"), Ok(data));
        }
        let tree = Tree::new(&names::wide(r"D:\data\set"));
        for path in ["C:\\", r"D:\data", r"D:\data\other"] {
            let error = find_folder(&tree, Some(path)).expect_err(path);
            assert!(error.contains("outside of this scan"), "{error}");
        }
    }

    #[test]
    fn what_is_missing_is_explained() {
        let (mut tree, users, _) = tree();
        let big = folder(&mut tree, users, "Public\u{202E}");
        file(&mut tree, big, "b", 100);
        let error = find_folder(&tree, Some(r"C:\Users\you\x")).expect_err("missing");
        assert_eq!(
            error,
            "this scan has no folder \"you\" in \"C:\\Users\", which exists; the largest \
             folders there are \"Public\u{FFFD}\", \"나\""
        );
        let error = find_folder(&tree, Some(r"Users\나\a.txt")).expect_err("file");
        assert!(error.contains("is a file"), "{error}");
        let error = find_folder(&tree, Some(r"Users\나\b")).expect_err("missing");
        assert!(error.ends_with("there are no folders in it"), "{error}");
        assert!(find_folder(&tree, Some("..")).is_err());
    }

    #[test]
    fn exact_names_win_and_doubt_is_an_error() {
        let mut tree = Tree::new(&names::wide("C:\\"));
        let root = tree.root();
        let lower = folder(&mut tree, root, "a");
        let upper = folder(&mut tree, root, "A");
        folder(&mut tree, root, "Bc");
        folder(&mut tree, root, "bC");
        let broken = wide_folder(&mut tree, root, &[0xD800, 0x78]);
        let hidden = folder(&mut tree, root, "x\u{200B}y");
        let find = |path| find_folder(&tree, Some(path));
        assert_eq!(find("a"), Ok(lower));
        assert_eq!(find("A"), Ok(upper));
        assert!(find("BC").expect_err("two").contains("more than one"));
        assert_eq!(find("\u{FFFD}x"), Ok(broken));
        assert_eq!(find("\u{FFFD}X"), Ok(broken));
        for path in ["x\u{200B}y", "x\u{FFFD}y", "X\u{FFFD}Y"] {
            assert_eq!(find(path), Ok(hidden), "{path}");
        }
    }
}
