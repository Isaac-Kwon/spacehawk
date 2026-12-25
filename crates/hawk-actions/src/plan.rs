//! Sorting targets into accepted and refused ones, without touching the disk.

use std::collections::HashSet;

use hawk_platform::fs::attr;

use crate::path::{Key, WinPath, check_inner_name};
use crate::protect::Protection;
use crate::report::Refusal;
use crate::target::Target;

/// Attributes of a file whose contents are not on this computer.
pub(crate) const ONLINE_ONLY: u32 =
    attr::OFFLINE | attr::RECALL_ON_OPEN | attr::RECALL_ON_DATA_ACCESS;

/// How to delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum How {
    Recycle,
    Permanent,
}

/// What would be deleted. Show it to the user, then call [`Plan::confirm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub accepted: Vec<Target>,
    pub refused: Vec<(Target, Refusal)>,
    how: How,
}

impl Plan {
    pub fn how(&self) -> How {
        self.how
    }

    /// The number of accepted items; a folder counts once.
    pub fn item_count(&self) -> usize {
        self.accepted.len()
    }

    /// The number of files in all accepted items.
    pub fn file_count(&self) -> u64 {
        self.accepted
            .iter()
            .fold(0, |sum, target| sum.saturating_add(target.files))
    }

    /// The allocated size of all accepted items.
    pub fn allocated(&self) -> u64 {
        self.accepted
            .iter()
            .fold(0, |sum, target| sum.saturating_add(target.allocated))
    }

    /// Call this only when the user has confirmed exactly this plan.
    pub fn confirm(self) -> ConfirmedPlan {
        ConfirmedPlan {
            how: self.how,
            targets: self.accepted,
        }
    }
}

/// A plan the user has confirmed. Made only by [`Plan::confirm`].
#[derive(Debug)]
pub struct ConfirmedPlan {
    pub(crate) how: How,
    pub(crate) targets: Vec<Target>,
}

/// Checks `targets` against everything that can be known without the disk. Items on disk
/// are checked again by [`execute`](crate::execute).
pub fn plan(targets: Vec<Target>, how: How) -> Plan {
    plan_with(&Protection::from_env(), targets, how)
}

pub(crate) fn plan_with(protection: &Protection, targets: Vec<Target>, how: How) -> Plan {
    let mut candidates: Vec<(Target, Result<Key, Refusal>)> = targets
        .into_iter()
        .map(|target| {
            let key = admit(protection, &target, how).map(|path| path.key());
            (target, key)
        })
        .collect();
    let all: HashSet<Key> = candidates
        .iter()
        .filter_map(|(_, key)| key.as_ref().ok().cloned())
        .collect();
    let mut seen = HashSet::new();
    for (_, result) in &mut candidates {
        let Ok(key) = &*result else { continue };
        let nested = (1..key.len()).any(|count| {
            key.get(..count)
                .is_some_and(|ancestor| all.contains(ancestor))
        });
        if nested || !seen.insert(key.clone()) {
            *result = Err(Refusal::InsideAnother);
        }
    }
    let mut plan = Plan {
        accepted: Vec::new(),
        refused: Vec::new(),
        how,
    };
    for (target, result) in candidates {
        match result {
            Ok(_) => plan.accepted.push(target),
            Err(reason) => plan.refused.push((target, reason)),
        }
    }
    plan
}

/// The checks of one target that need no disk.
pub(crate) fn admit(
    protection: &Protection,
    target: &Target,
    how: How,
) -> Result<WinPath, Refusal> {
    let path = WinPath::parse(&target.path).map_err(Refusal::Path)?;
    if let Some(reason) = protection.check(&path) {
        return Err(Refusal::Protected(reason));
    }
    check_attributes(target.is_link, target.attributes)?;
    if how == How::Recycle && protection.in_app_data(&path) {
        return Err(Refusal::AppData);
    }
    if target.created == 0 || target.modified == 0 {
        return Err(Refusal::UnknownTimes);
    }
    if target.is_dir {
        let contents = target.contents.as_ref().ok_or(Refusal::UnknownContents)?;
        for item in contents.items() {
            check_inner(item.is_link, item.attributes)?;
            check_inner_name(&item.name).map_err(Refusal::Path)?;
        }
    }
    Ok(path)
}

/// Refuses an item itself for what it is.
pub(crate) fn check_attributes(is_link: bool, attributes: u32) -> Result<(), Refusal> {
    const SYSTEM_FILE: u32 = attr::HIDDEN | attr::SYSTEM;
    if is_link {
        Err(Refusal::Link)
    } else if attributes & ONLINE_ONLY != 0 {
        Err(Refusal::OnlineOnly)
    } else if attributes & attr::REPARSE_POINT != 0 {
        Err(Refusal::Reparse)
    } else if attributes & SYSTEM_FILE == SYSTEM_FILE {
        Err(Refusal::SystemFile)
    } else {
        Ok(())
    }
}

/// Refuses a folder for one of the entries below it.
pub(crate) fn check_inner(is_link: bool, attributes: u32) -> Result<(), Refusal> {
    if is_link {
        Err(Refusal::ContainsLink)
    } else if attributes & ONLINE_ONLY != 0 {
        Err(Refusal::OnlineOnly)
    } else if attributes & attr::REPARSE_POINT != 0 {
        Err(Refusal::ContainsLink)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::names::wide;
    use hawk_model::{NodeFlags, NodeKind, Tree};

    use super::*;
    use crate::path::PathProblem;
    use crate::protect::Protected;
    use crate::protect::tests::protection;
    use crate::target::tests::{file_target, node};

    fn refusal(target: Target, how: How) -> Option<Refusal> {
        let mut plan = plan_with(&protection(), vec![target], how);
        plan.refused.pop().map(|(_, reason)| reason)
    }

    #[test]
    fn accepts_items_that_do_not_exist_since_it_never_looks() {
        let targets = vec![
            file_target(r"C:\no-such-folder\a.bin"),
            file_target(r"C:\no-such-folder\b.bin"),
        ];
        let plan = plan_with(&protection(), targets, How::Recycle);
        assert!(plan.refused.is_empty());
        assert_eq!(
            (plan.item_count(), plan.file_count(), plan.allocated()),
            (2, 2, 20)
        );
        assert_eq!(plan.confirm().targets.len(), 2);
    }

    #[test]
    fn refuses_protected_and_unusable_paths() {
        for how in [How::Recycle, How::Permanent] {
            assert_eq!(
                refusal(file_target(r"C:\Windows\a.txt"), how),
                Some(Refusal::Protected(Protected::System))
            );
            assert_eq!(
                refusal(file_target(r"\\server\share\a.txt"), how),
                Some(Refusal::Path(PathProblem::Network))
            );
            assert_eq!(
                refusal(file_target(r"C:\a\..\Windows\a.txt"), how),
                Some(Refusal::Path(PathProblem::DotOrSpace))
            );
        }
    }

    #[test]
    fn recycles_nothing_in_the_application_data_folders() {
        let path = r"C:\Users\someone\AppData\Local\Temp\a.txt";
        assert_eq!(
            refusal(file_target(path), How::Recycle),
            Some(Refusal::AppData)
        );
        assert_eq!(refusal(file_target(path), How::Permanent), None);
    }

    #[test]
    fn refuses_items_that_cannot_be_recognized_or_handled() {
        let good = file_target(r"C:\x\a.txt");
        let changed = |change: fn(&mut Target)| {
            let mut target = good.clone();
            change(&mut target);
            refusal(target, How::Permanent)
        };
        assert_eq!(changed(|_| {}), None);
        assert_eq!(changed(|t| t.is_link = true), Some(Refusal::Link));
        assert_eq!(changed(|t| t.created = 0), Some(Refusal::UnknownTimes));
        assert_eq!(changed(|t| t.modified = 0), Some(Refusal::UnknownTimes));
        assert_eq!(changed(|t| t.is_dir = true), Some(Refusal::UnknownContents));
        assert_eq!(
            changed(|t| t.attributes |= attr::RECALL_ON_DATA_ACCESS),
            Some(Refusal::OnlineOnly)
        );
        assert_eq!(
            changed(|t| t.attributes |= attr::HIDDEN | attr::SYSTEM),
            Some(Refusal::SystemFile)
        );
        assert_eq!(changed(|t| t.attributes |= attr::HIDDEN), None);
    }

    #[test]
    fn refuses_a_folder_with_a_link_in_it() {
        let mut tree = Tree::new(&wide(r"C:\x"));
        let (dir, link) = (wide("dir"), wide("link"));
        let dir = tree
            .add_child(tree.root(), &node(&dir, NodeKind::Dir, 0))
            .expect("dir");
        let mut link = node(&link, NodeKind::Dir, 0);
        link.flags = NodeFlags::LINK;
        tree.add_child(dir, &link).expect("link");
        for how in [How::Recycle, How::Permanent] {
            assert_eq!(
                refusal(Target::from_tree(&tree, dir), how),
                Some(Refusal::ContainsLink)
            );
        }
    }

    #[test]
    fn refuses_a_folder_with_a_name_that_leads_out_of_it() {
        let refused = |name: &str| {
            let mut tree = Tree::new(&wide(r"C:\x"));
            let (dir, name) = (wide("dir"), wide(name));
            let dir = tree
                .add_child(tree.root(), &node(&dir, NodeKind::Dir, 0))
                .expect("dir");
            tree.add_child(dir, &node(&name, NodeKind::Dir, 0))
                .expect("inner");
            refusal(Target::from_tree(&tree, dir), How::Permanent)
        };
        for name in [".. ", "...", ". ."] {
            let reason = Refusal::Path(PathProblem::DotOrSpace);
            assert_eq!(refused(name), Some(reason), "{name:?}");
        }
        for name in [r"a\..\..\b", "a/b"] {
            let reason = Refusal::Path(PathProblem::BadName);
            assert_eq!(refused(name), Some(reason), "{name:?}");
        }
        for name in [".git", "a.", "a~1", "..a"] {
            assert_eq!(refused(name), None, "{name:?}");
        }
    }

    #[test]
    fn refuses_duplicates_and_items_inside_others() {
        let mut tree = Tree::new(&wide(r"C:\x"));
        let (dir, name) = (wide("dir"), wide("a"));
        let dir = tree
            .add_child(tree.root(), &node(&dir, NodeKind::Dir, 0))
            .expect("dir");
        let file = tree
            .add_child(dir, &node(&name, NodeKind::File, 1))
            .expect("file");
        let targets = vec![
            Target::from_tree(&tree, file),
            Target::from_tree(&tree, dir),
            Target::from_tree(&tree, dir),
            file_target(r"C:\X\Dir2"),
        ];
        let plan = plan_with(&protection(), targets, How::Permanent);
        let accepted: Vec<String> = plan.accepted.iter().map(Target::path_lossy).collect();
        assert_eq!(accepted, [r"C:\x\dir", r"C:\X\Dir2"]);
        assert!(
            plan.refused
                .iter()
                .all(|(_, reason)| *reason == Refusal::InsideAnother)
        );
        assert_eq!(plan.refused.len(), 2);
    }
}
