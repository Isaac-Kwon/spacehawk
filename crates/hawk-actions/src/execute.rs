//! Carrying out a confirmed plan.

use std::sync::atomic::{AtomicBool, Ordering};

use hawk_platform::DriveLetter;
use hawk_platform::recycle_bin::RecycledEntry;
use hawk_platform::winrt::DeleteMode;

use crate::check::{Checked, Stop};
use crate::disk::{Disk, RealDisk, Records, Removal};
use crate::path::{Key, MAX_LEN, WinPath};
use crate::plan::{ConfirmedPlan, How, admit};
use crate::protect::Protection;
use crate::report::{NotAttempted, Outcome, Refusal};
use crate::target::Target;

/// Added to the size to be recycled per item, for rounding and folder overhead.
const PER_ITEM: u64 = 64 * 1024;
/// Length of `\$RXXXXXX`, the name of an item in the Recycle Bin without its extension.
const BIN_NAME: usize = 9;

/// Deletes the items of a confirmed plan. **Blocking**; never call it on the UI thread.
///
/// `on_item` is called when the fate of an item is known, and once more for an item that
/// later vanished from the Recycle Bin. The result has one outcome per item, in the order
/// of the plan. `cancel` takes effect between items and while folders are being compared,
/// not during a deletion.
///
/// Every item is compared with the scan just before it is deleted. For the Recycle Bin, in
/// addition:
///
/// 1. All items are compared once in advance to learn the total size.
/// 2. For each parent folder, a small test item is recycled there first.
/// 3. For each drive, a test item as large as everything to be recycled is recycled before
///    the first real item. Otherwise Windows could delete an item that is too large, or
///    push out one recycled a moment ago.
/// 4. The record and data of each item are looked up afterwards. If they are missing, the
///    outcome says so and nothing more is deleted.
///
/// The parent folder's modified time changes, so scan it again before deleting it.
pub fn execute(
    plan: ConfirmedPlan,
    cancel: &AtomicBool,
    on_item: &mut dyn FnMut(&Outcome),
) -> Vec<Outcome> {
    run(&RealDisk, &Protection::from_env(), &plan, cancel, on_item)
}

/// An item that passed every check so far.
struct Item<'a> {
    index: usize,
    path: WinPath,
    target: &'a Target,
}

/// Outcomes by position in the plan, reported as they come.
struct Results<'a> {
    outcomes: Vec<Option<Outcome>>,
    on_item: &'a mut dyn FnMut(&Outcome),
}

impl Results<'_> {
    fn set(&mut self, index: usize, outcome: Outcome) {
        (self.on_item)(&outcome);
        if let Some(slot) = self.outcomes.get_mut(index) {
            *slot = Some(outcome);
        }
    }

    fn stop(&mut self, index: usize, target: &Target, stop: Stop) {
        let path = target.path.clone();
        self.set(
            index,
            match stop {
                Stop::Refused(reason) => Outcome::Refused { path, reason },
                Stop::Cancelled => Outcome::NotAttempted {
                    path,
                    reason: NotAttempted::Cancelled,
                },
            },
        );
    }
}

fn run(
    disk: &dyn Disk,
    protection: &Protection,
    plan: &ConfirmedPlan,
    cancel: &AtomicBool,
    on_item: &mut dyn FnMut(&Outcome),
) -> Vec<Outcome> {
    let mut results = Results {
        outcomes: vec![None; plan.targets.len()],
        on_item,
    };
    // The fields of a plan are public, so nothing in it is trusted.
    let mut items = Vec::new();
    for (index, target) in plan.targets.iter().enumerate() {
        match admit(protection, target, plan.how) {
            Ok(path) => items.push(Item {
                index,
                path,
                target,
            }),
            Err(reason) => results.stop(index, target, Stop::Refused(reason)),
        }
    }
    match plan.how {
        How::Recycle => recycle(disk, items, cancel, &mut results),
        How::Permanent => delete(disk, &items, cancel, &mut results),
    }
    results
        .outcomes
        .into_iter()
        .zip(&plan.targets)
        .map(|(outcome, target)| {
            outcome.unwrap_or_else(|| Outcome::NotAttempted {
                path: target.path.clone(),
                reason: NotAttempted::Cancelled,
            })
        })
        .collect()
}

fn delete(disk: &dyn Disk, items: &[Item<'_>], cancel: &AtomicBool, results: &mut Results<'_>) {
    for item in items {
        if let Err(stop) = inspect(disk, item, cancel) {
            results.stop(item.index, item.target, stop);
            continue;
        }
        let path = item.target.path.clone();
        let outcome = match disk.remove(
            &item.path,
            item.target,
            DeleteMode::Permanent,
            &Records::new(),
        ) {
            Removal::Gone | Removal::Recycled(_) => Outcome::Deleted { path },
            Removal::Partial(error) => Outcome::Partial { path, error },
            Removal::Failed(error) => Outcome::Failed { path, error },
        };
        results.set(item.index, outcome);
    }
}

fn inspect(disk: &dyn Disk, item: &Item<'_>, cancel: &AtomicBool) -> Result<Checked, Stop> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Stop::Cancelled);
    }
    disk.inspect(&item.path, item.target, cancel)
}

fn recycle(disk: &dyn Disk, items: Vec<Item<'_>>, cancel: &AtomicBool, results: &mut Results<'_>) {
    let mut sizes = Vec::new();
    let mut ready = Vec::new();
    for item in items {
        match inspect(disk, &item, cancel) {
            Ok(checked) => {
                let size = checked.logical.max(item.target.allocated);
                sizes.push((item.path.drive, size.saturating_add(PER_ITEM)));
                ready.push(item);
            }
            Err(stop) => results.stop(item.index, item.target, stop),
        }
    }
    let mut bin = Bin {
        disk,
        sizes,
        folders: Vec::new(),
        drives: Vec::new(),
    };
    let mut recycled: Vec<(usize, Vec<u16>, RecycledEntry)> = Vec::new();
    let mut stopped = false;
    for item in ready {
        let path = item.target.path.clone();
        if stopped {
            let reason = NotAttempted::StoppedAfterFailure;
            results.set(item.index, Outcome::NotAttempted { path, reason });
            continue;
        }
        let before = match prepare(&mut bin, &item, cancel) {
            Ok(before) => before,
            Err(stop) => {
                results.stop(item.index, item.target, stop);
                continue;
            }
        };
        let outcome = match disk.remove(&item.path, item.target, DeleteMode::Recycle, &before) {
            Removal::Recycled(entry) => {
                let data_path = entry.data_path.clone();
                recycled.push((item.index, path.clone(), entry));
                Outcome::Recycled { path, data_path }
            }
            Removal::Gone => {
                stopped = true;
                Outcome::RecycledUnverified { path }
            }
            Removal::Partial(error) => {
                stopped = true;
                Outcome::Partial { path, error }
            }
            Removal::Failed(error) => Outcome::Failed { path, error },
        };
        results.set(item.index, outcome);
    }
    for (index, path, entry) in recycled {
        if !disk.still_recycled(&entry) {
            results.set(index, Outcome::RecycledUnverified { path });
        }
    }
}

/// The last checks before recycling an item. Returns the records in the Recycle Bin.
fn prepare(bin: &mut Bin<'_>, item: &Item<'_>, cancel: &AtomicBool) -> Result<Records, Stop> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Stop::Cancelled);
    }
    let bin_len = bin.accepts(item)?;
    let before = bin.disk.records(item.path.drive)?;
    // All this may have taken a while, so the comparison comes last.
    let checked = inspect(bin.disk, item, cancel)?;
    if fits(bin_len, &item.path, checked.deepest) {
        Ok(before)
    } else {
        Err(Refusal::TooLongForBin.into())
    }
}

/// What has been tested about the Recycle Bin during this run.
struct Bin<'a> {
    disk: &'a dyn Disk,
    /// The size of every item to be recycled.
    sizes: Vec<(DriveLetter, u64)>,
    /// Results by parent folder and kind of item.
    folders: Vec<((Key, bool), Result<usize, Refusal>)>,
    drives: Vec<(DriveLetter, Result<(), Refusal>)>,
}

impl Bin<'_> {
    /// Tests whether `item` would be recycled. Returns the length of the path of the
    /// Recycle Bin folder.
    fn accepts(&mut self, item: &Item<'_>) -> Result<usize, Refusal> {
        let folder = item.path.parent().ok_or(Refusal::NotRecyclable)?;
        let is_dir = item.target.is_dir;
        let drive = item.path.drive;
        let key = (folder.key(), is_dir);
        let tested = self.folders.iter().find(|(tested, _)| *tested == key);
        let in_folder = match tested {
            Some((_, result)) => result.clone(),
            None => {
                let result = self.disk.probe(&folder, is_dir, 0);
                self.folders.push((key, result.clone()));
                result
            }
        };
        let bin_len = in_folder?;
        let tested = self.drives.iter().find(|(tested, _)| *tested == drive);
        let on_drive = match tested {
            Some((_, result)) => result.clone(),
            None => {
                let needed = self
                    .sizes
                    .iter()
                    .filter(|(on, _)| *on == drive)
                    .fold(0_u64, |sum, (_, size)| sum.saturating_add(*size));
                let result = match self.disk.probe(&folder, is_dir, needed) {
                    Ok(_) => Ok(()),
                    // The small item was recycled here, so this is about the size.
                    Err(Refusal::NotRecyclable) => Err(Refusal::BinTooSmall { needed }),
                    Err(other) => Err(other),
                };
                self.drives.push((drive, result.clone()));
                result
            }
        };
        on_drive.map(|()| bin_len)
    }
}

/// Whether the item and everything in it keep usable paths inside the Recycle Bin, where
/// Windows names it `$R`, six characters and its old extension.
fn fits(bin_len: usize, path: &WinPath, deepest: usize) -> bool {
    let extension = path.names.last().map_or(0, |name| {
        name.iter()
            .rposition(|&unit| unit == u16::from(b'.'))
            .map_or(0, |dot| name.len() - dot)
    });
    let in_bin = bin_len
        .saturating_add(BIN_NAME)
        .saturating_add(extension)
        .saturating_add(deepest);
    let at_home = path.wide().len().saturating_add(deepest);
    in_bin <= MAX_LEN && at_home <= MAX_LEN
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use super::*;
    use crate::plan::plan_with;
    use crate::protect::tests::protection;
    use crate::report::Change;
    use crate::target::tests::file_target;

    /// Records what is asked of it and deletes nothing.
    #[derive(Default)]
    struct FakeDisk {
        log: RefCell<Vec<String>>,
        /// Largest size the Recycle Bin takes; `None` for no Recycle Bin.
        limit: Option<u64>,
        /// Names of items that differ from the scan, checked from this inspection on.
        changed: Option<(&'static str, usize)>,
        /// Names of items that vanish without reaching the Recycle Bin.
        lost: &'static str,
        failing: &'static str,
        evicted: &'static str,
    }

    impl FakeDisk {
        fn new() -> Self {
            Self {
                limit: Some(u64::MAX),
                ..Self::default()
            }
        }

        fn log(&self, line: String) -> usize {
            let mut log = self.log.borrow_mut();
            let seen = log.iter().filter(|old| **old == line).count();
            log.push(line);
            seen
        }
    }

    fn name(path: &WinPath) -> String {
        path.names
            .last()
            .map(|name| String::from_utf16_lossy(name))
            .unwrap_or_default()
    }

    impl Disk for FakeDisk {
        fn inspect(
            &self,
            path: &WinPath,
            target: &Target,
            _cancel: &AtomicBool,
        ) -> Result<Checked, Stop> {
            let name = name(path);
            let seen = self.log(format!("inspect {name}"));
            if self
                .changed
                .is_some_and(|(c, from)| c == name && seen >= from)
            {
                return Err(Refusal::Changed(Change::Modified).into());
            }
            Ok(Checked {
                logical: target.size,
                deepest: 0,
            })
        }

        fn probe(&self, folder: &WinPath, _is_dir: bool, size: u64) -> Result<usize, Refusal> {
            let kind = if size == 0 { "small" } else { "large" };
            self.log(format!("probe {kind} {}", name(folder)));
            match self.limit {
                Some(limit) if size <= limit => Ok(60),
                _ => Err(Refusal::NotRecyclable),
            }
        }

        fn records(&self, drive: DriveLetter) -> Result<Records, Refusal> {
            self.log(format!("records {drive}"));
            Ok(Records::new())
        }

        fn remove(
            &self,
            path: &WinPath,
            _target: &Target,
            mode: DeleteMode,
            _before: &Records,
        ) -> Removal {
            let name = name(path);
            self.log(format!("{mode:?} {name}"));
            if name == self.failing {
                Removal::Failed("in use".to_string())
            } else if name == self.lost || mode == DeleteMode::Permanent {
                Removal::Gone
            } else {
                Removal::Recycled(RecycledEntry {
                    index_path: PathBuf::from("$I"),
                    data_path: PathBuf::from(name),
                    original_size: 0,
                    deletion_time: 0,
                })
            }
        }

        fn still_recycled(&self, entry: &RecycledEntry) -> bool {
            entry.data_path.as_os_str() != self.evicted
        }
    }

    fn confirmed(names: &[&str], how: How) -> ConfirmedPlan {
        let targets = names
            .iter()
            .map(|name| file_target(&format!(r"C:\x\{name}")))
            .collect();
        let plan = plan_with(&protection(), targets, how);
        assert!(plan.refused.is_empty());
        plan.confirm()
    }

    fn go(disk: &FakeDisk, plan: &ConfirmedPlan) -> Vec<Outcome> {
        let mut reported = 0;
        let outcomes = run(
            disk,
            &protection(),
            plan,
            &AtomicBool::new(false),
            &mut |_| reported += 1,
        );
        assert_eq!(outcomes.len(), plan.targets.len());
        assert!(reported >= outcomes.len());
        outcomes
    }

    fn removals(disk: &FakeDisk) -> Vec<String> {
        disk.log
            .borrow()
            .iter()
            .filter(|line| line.starts_with("Recycle") || line.starts_with("Permanent"))
            .cloned()
            .collect()
    }

    fn reason(outcome: Option<&Outcome>) -> Option<Refusal> {
        match outcome {
            Some(Outcome::Refused { reason, .. }) => Some(reason.clone()),
            _ => None,
        }
    }

    #[test]
    fn tests_the_bin_before_the_first_item_and_inspects_right_before_each() {
        let disk = FakeDisk::new();
        let outcomes = go(&disk, &confirmed(&["a", "b"], How::Recycle));
        assert!(
            outcomes
                .iter()
                .all(|outcome| matches!(outcome, Outcome::Recycled { .. }))
        );
        assert_eq!(
            *disk.log.borrow(),
            [
                "inspect a",
                "inspect b",
                "probe small x",
                "probe large x",
                "records C:",
                "inspect a",
                "Recycle a",
                "records C:",
                "inspect b",
                "Recycle b",
            ]
        );
    }

    #[test]
    fn never_deletes_where_nothing_is_recycled() {
        let disk = FakeDisk {
            limit: None,
            ..FakeDisk::new()
        };
        let outcomes = go(&disk, &confirmed(&["a", "b"], How::Recycle));
        assert_eq!(reason(outcomes.first()), Some(Refusal::NotRecyclable));
        assert_eq!(reason(outcomes.last()), Some(Refusal::NotRecyclable));
        assert!(removals(&disk).is_empty());
    }

    #[test]
    fn never_deletes_more_than_the_bin_takes() {
        // Either file alone would fit, but the second would push out the first.
        let one = 10 + PER_ITEM;
        let disk = FakeDisk {
            limit: Some(2 * one - 1),
            ..FakeDisk::new()
        };
        let outcomes = go(&disk, &confirmed(&["a", "b"], How::Recycle));
        assert_eq!(
            reason(outcomes.first()),
            Some(Refusal::BinTooSmall { needed: 2 * one })
        );
        assert!(removals(&disk).is_empty());
    }

    #[test]
    fn stops_after_an_item_was_lost() {
        let disk = FakeDisk {
            lost: "b",
            ..FakeDisk::new()
        };
        let outcomes = go(&disk, &confirmed(&["a", "b", "c"], How::Recycle));
        assert_eq!(removals(&disk), ["Recycle a", "Recycle b"]);
        assert!(matches!(
            outcomes.as_slice(),
            [
                Outcome::Recycled { .. },
                Outcome::RecycledUnverified { .. },
                Outcome::NotAttempted {
                    reason: NotAttempted::StoppedAfterFailure,
                    ..
                }
            ]
        ));
    }

    #[test]
    fn a_failure_never_turns_into_permanent_deletion() {
        let disk = FakeDisk {
            failing: "a",
            ..FakeDisk::new()
        };
        let outcomes = go(&disk, &confirmed(&["a", "b"], How::Recycle));
        assert!(matches!(outcomes.first(), Some(Outcome::Failed { .. })));
        assert_eq!(removals(&disk), ["Recycle a", "Recycle b"]);
    }

    #[test]
    fn reports_items_that_were_pushed_out_of_the_bin() {
        let disk = FakeDisk {
            evicted: "a",
            ..FakeDisk::new()
        };
        let outcomes = go(&disk, &confirmed(&["a", "b"], How::Recycle));
        assert!(matches!(
            outcomes.as_slice(),
            [Outcome::RecycledUnverified { .. }, Outcome::Recycled { .. }]
        ));
    }

    #[test]
    fn refuses_an_item_that_changes_at_the_last_moment() {
        for (how, from) in [(How::Recycle, 0), (How::Recycle, 1), (How::Permanent, 0)] {
            let disk = FakeDisk {
                changed: Some(("a", from)),
                ..FakeDisk::new()
            };
            let outcomes = go(&disk, &confirmed(&["a", "b"], how));
            assert_eq!(
                reason(outcomes.first()),
                Some(Refusal::Changed(Change::Modified))
            );
            assert!(outcomes.last().is_some_and(Outcome::is_gone));
            assert_eq!(removals(&disk).len(), 1);
        }
    }

    #[test]
    fn deletes_permanently_only_when_asked() {
        let disk = FakeDisk::new();
        let outcomes = go(&disk, &confirmed(&["a"], How::Permanent));
        assert!(matches!(outcomes.first(), Some(Outcome::Deleted { .. })));
        assert_eq!(*disk.log.borrow(), ["inspect a", "Permanent a"]);
    }

    #[test]
    fn does_nothing_when_cancelled() {
        for how in [How::Recycle, How::Permanent] {
            let disk = FakeDisk::new();
            let outcomes = run(
                &disk,
                &protection(),
                &confirmed(&["a", "b"], how),
                &AtomicBool::new(true),
                &mut |_| {},
            );
            assert_eq!(outcomes.len(), 2);
            assert!(outcomes.iter().all(|outcome| matches!(
                outcome,
                Outcome::NotAttempted {
                    reason: NotAttempted::Cancelled,
                    ..
                }
            )));
            assert!(disk.log.borrow().is_empty());
        }
    }

    #[test]
    fn does_not_trust_a_plan_that_was_tampered_with() {
        let mut plan = plan_with(&protection(), Vec::new(), How::Permanent);
        plan.accepted.push(file_target(r"C:\Windows\explorer.exe"));
        let disk = FakeDisk::new();
        let outcomes = go(&disk, &plan.confirm());
        assert!(matches!(
            reason(outcomes.first()),
            Some(Refusal::Protected(_))
        ));
        assert!(disk.log.borrow().is_empty());
    }

    #[test]
    fn refuses_paths_that_get_too_long_in_the_bin() {
        let path =
            |text: &str| WinPath::parse(&text.encode_utf16().collect::<Vec<u16>>()).expect("path");
        assert!(fits(60, &path(r"C:\x\dir"), 190));
        assert!(!fits(60, &path(r"C:\x\dir"), 191));
        assert!(!fits(60, &path(r"C:\x\dir.x"), 190));
        assert!(!fits(0, &path(r"C:\x\dir"), 252));
    }
}
