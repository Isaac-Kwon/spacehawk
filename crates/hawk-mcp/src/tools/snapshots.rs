//! The snapshots that the user saved, and what has changed since. They are only read.

use std::io::BufReader;
use std::path::{Path, PathBuf};

use hawk_model::diff::{Diff, DiffEntry, DiffError, DiffId, DiffKind, Presence};
use hawk_model::format::human_bytes;
use hawk_model::json::Json;
use hawk_model::names;
use hawk_model::snapshot::{EXTENSION, SMALL_FILE, Snapshot, SnapshotInfo};
use hawk_platform::app_files::{self, StoredFile};
use hawk_scan::ScanResult;

use super::CANCELLED;
use super::args::Values;
use super::define::MAX_LIMIT;
use super::output::{Fields, Room, clean, join_path, path_of, quoted};
use super::paths::find_folder;

/// Whether the client may know of a snapshot of this place.
type Permits<'a> = &'a dyn Fn(&str) -> bool;

fn stored(folder: Option<&Path>) -> Result<Vec<StoredFile>, String> {
    let folder = folder.ok_or("the folder of the snapshots is unknown on this system")?;
    app_files::list(folder, EXTENSION)
        .map_err(|error| format!("cannot list the snapshots: {error}"))
}

/// The name under which a snapshot is listed.
fn listed_name(path: &Path) -> String {
    path.file_name()
        .map(|name| clean(&name.to_string_lossy()))
        .unwrap_or_default()
}

/// The facts of a snapshot and the place it is of. `None` if it cannot be read.
fn read_info(path: &Path) -> Option<(SnapshotInfo, String)> {
    let mut input = BufReader::new(app_files::open(path).ok()?);
    let (info, root) = Snapshot::read_info(&mut input).ok()?;
    Some((info, names::lossy(&root)))
}

/// `limited` says that `permits` may refuse some.
pub(super) fn list(folder: Option<&Path>, limited: bool, permits: Permits) -> Result<Json, String> {
    let files = stored(folder)?;
    // Those with the latest file come first, so what is not looked at is the oldest.
    let limit = usize::try_from(MAX_LIMIT).unwrap_or(usize::MAX);
    let not_read = files.len().saturating_sub(limit);
    let mut unreadable = 0u64;
    let mut found = Vec::new();
    for file in files.into_iter().take(limit) {
        match read_info(&file.path) {
            Some((info, root)) if permits(&root) => found.push((file, info, root)),
            Some(_) => {}
            None => unreadable += 1,
        }
    }
    found.sort_by_key(|(_, info, _)| std::cmp::Reverse(info.taken));
    let total = found.len().saturating_add(not_read) as u64;
    let rows = found.iter().map(|(file, info, root)| {
        Fields::default()
            .with("name", listed_name(&file.path))
            .time("taken", info.taken)
            .with("path", clean(root))
            .with("estimated", info.estimated)
            .with("complete", info.complete)
            .size("file", file.len)
            .json()
    });
    let mut notes = Vec::new();
    if total == 0 {
        notes.push("The user can save a snapshot of a scan in the spacehawk app.".to_string());
    }
    if limited {
        notes.push(
            "Snapshots of places outside the folders that the user allowed are left out."
                .to_string(),
        );
    }
    if unreadable > 0 {
        notes.push(format!(
            "{unreadable} files could not be read as snapshots."
        ));
    }
    Ok(Fields::default()
        .list(&mut Room::new(), "snapshots", rows, total)
        .notes(notes)
        .json())
}

/// Reads the snapshot that is listed under exactly this name. The name is only compared and
/// never becomes part of a path, so no other file can be read.
pub(super) fn open(
    folder: Option<&Path>,
    name: &str,
    permits: Permits,
) -> Result<Snapshot, String> {
    let paths: Vec<PathBuf> = stored(folder)?
        .into_iter()
        .map(|file| file.path)
        .filter(|path| listed_name(path) == name)
        .filter(|path| read_info(path).is_none_or(|(_, root)| permits(&root)))
        .collect();
    let path = match paths.as_slice() {
        [path] => path,
        [] => {
            return Err(format!(
                "there is no snapshot {}; use a name exactly as list_snapshots gives it",
                quoted(name)
            ));
        }
        _ => {
            return Err(format!(
                "more than one snapshot is shown as {}",
                quoted(name)
            ));
        }
    };
    let failed = |error: &dyn std::fmt::Display| {
        format!("cannot read the snapshot {}: {error}", quoted(name))
    };
    let file = app_files::open(path).map_err(|error| failed(&error))?;
    Snapshot::read_from(&mut BufReader::new(file)).map_err(|error| failed(&error))
}

/// Compares the snapshot `before` with a finished scan, whose facts are `info`.
pub(super) fn compare(
    result: &ScanResult,
    info: SnapshotInfo,
    before: &Snapshot,
    values: &Values,
    cancelled: &dyn Fn() -> bool,
) -> Result<Json, String> {
    let tree = &result.tree;
    let check = || {
        if cancelled() {
            Err(CANCELLED.to_string())
        } else {
            Ok(())
        }
    };
    check()?;
    let after = Snapshot::capture(tree, info).map_err(|error| error.to_string())?;
    check()?;
    let diff = Diff::compare(before, &after).map_err(|error| match error {
        DiffError::DifferentRoots => format!(
            "the snapshot is of {} and the scan of {}; only the same place can be compared, so \
             scan that place or choose another snapshot",
            quoted(&before.tree.name_lossy(before.tree.root())),
            quoted(&tree.name_lossy(tree.root()))
        ),
        DiffError::TooLarge => error.to_string(),
    })?;

    let path = values.text("path");
    let fields = Fields::about(result)
        .time("before_taken", before.info.taken)
        .time("after_taken", after.info.taken)
        .with("before_estimated", before.info.estimated);
    let folder = match find_folder(&diff, path) {
        Ok(folder) => folder,
        Err(_) => {
            // Only what differs is in the comparison. If the scan does not have it either,
            // its message is the better one, as it suggests from all folders.
            let same = find_folder(tree, path)?;
            let size = tree.total_allocated(same);
            return Ok(fields
                .with("path", path_of(tree, same))
                .size("before", size)
                .size("after", size)
                .with("change_bytes", 0u64)
                .list(&mut Room::new(), "entries", [], 0)
                .notes(vec!["No size in this folder has changed.".to_string()])
                .json());
        }
    };
    let row = |id: DiffId, entry: DiffEntry| {
        let fields = match entry.kind {
            DiffKind::SmallFiles => Fields::default()
                .with(
                    "name",
                    format!("(files under {}, summed)", human_bytes(SMALL_FILE)),
                )
                .with("kind", "small_files"),
            DiffKind::Folder => name(&diff, id).with("kind", "folder"),
            DiffKind::File => name(&diff, id).with("kind", "file"),
        };
        change(fields, entry).json()
    };
    let children = diff.children(folder);
    let rows = children
        .iter()
        .take(values.limit())
        .filter_map(|&id| Some(row(id, diff.entry(id)?)));
    let mut fields = fields.with("path", join_path(tree, &diff.path_components(folder)));
    if let Some(entry) = diff.entry(folder) {
        fields = change(fields, entry);
    }
    Ok(fields
        .list(&mut Room::new(), "entries", rows, children.len() as u64)
        .notes(notes(&diff, &before.info, &after.info))
        .json())
}

fn name(diff: &Diff, id: DiffId) -> Fields {
    Fields::default().with("name", clean(&names::lossy(&diff.name_wide(id))))
}

fn change(fields: Fields, entry: DiffEntry) -> Fields {
    let status = match entry.presence {
        // A sum of small files is no single thing that could be new or gone.
        _ if entry.kind == DiffKind::SmallFiles => "changed",
        Presence::Both if entry.before == entry.after => "same_size",
        Presence::Both => "changed",
        Presence::OnlyBefore => "gone",
        Presence::OnlyAfter => "new",
    };
    let sign = match entry.change() {
        0 => "",
        1.. => "+",
        _ => "-",
    };
    let size = human_bytes(entry.before.abs_diff(entry.after));
    fields
        .with("status", status)
        .size("before", entry.before)
        .size("after", entry.after)
        .with("change_bytes", entry.change())
        .with("change_human", format!("{sign}{size}"))
}

fn notes(diff: &Diff, before: &SnapshotInfo, after: &SnapshotInfo) -> Vec<String> {
    let mut notes = vec![format!(
        "Files under {} are summed for each folder, and a file that crossed this size appears \
         as new or gone. A renamed or moved entry appears as gone and new.",
        human_bytes(SMALL_FILE)
    )];
    if diff.mixed_accuracy {
        notes.push(
            "One of the two has estimated sizes and the other exact ones, so differences may \
             come from the way of scanning alone."
                .to_string(),
        );
    }
    if diff.incomplete {
        notes.push(
            "The snapshot or the scan is incomplete, so what is shown as new or gone may exist \
             in both."
                .to_string(),
        );
    }
    if before.taken > after.taken {
        notes.push("The snapshot is newer than the scan.".to_string());
    }
    notes
}

#[cfg(test)]
mod tests {
    use std::fs;

    use hawk_model::Tree;

    use super::super::testing::{ROOT, TICKS, column, count, file, folder, result, values};
    use super::*;

    const MIB: u64 = 1 << 20;
    const ALL: Permits = &|_| true;

    fn info(taken: u64) -> SnapshotInfo {
        SnapshotInfo {
            taken,
            estimated: true,
            complete: true,
        }
    }

    fn tree(root: &str, entries: &[(&str, u64)], same: u64) -> Tree {
        let mut tree = Tree::new(&names::wide(root));
        let data = folder(&mut tree, ROOT, "data");
        for &(name, size) in entries {
            file(&mut tree, data, name, size);
        }
        let other = folder(&mut tree, ROOT, "other");
        file(&mut tree, other, "same", same);
        tree
    }

    fn before(root: &str) -> Snapshot {
        let tree = tree(root, &[("gone", 2 * MIB), ("big", 3 * MIB)], MIB);
        Snapshot::capture(&tree, info(TICKS)).expect("capture")
    }

    fn after() -> ScanResult {
        let entries = [("big", 9 * MIB), ("new", 4 * MIB), ("tiny", 5)];
        result(tree("C:\\", &entries, MIB))
    }

    fn compared(root: &str, path: &str, limit: u64) -> Result<Json, String> {
        let values = values(
            "compare_snapshot",
            [
                ("snapshot", "a".into()),
                ("path", path.into()),
                ("limit", limit.into()),
            ],
        );
        compare(&after(), info(TICKS + 1), &before(root), &values, &|| false)
    }

    #[test]
    fn a_comparison_shows_one_folder() {
        let json = compared("c:\\", "", 30).expect("compared");
        assert_eq!(column(&json, "entries", "name"), ["data"]);
        assert_eq!(column(&json, "entries", "change_human"), ["+8.0 MiB"]);
        assert_eq!(json.get("estimated"), Some(&true.into()));

        let json = compared("C:\\", "C:\\DATA", 30).expect("compared");
        assert_eq!(json.get("path"), Some(&"C:\\data".into()));
        assert_eq!(
            column(&json, "entries", "status"),
            ["changed", "new", "gone", "changed"]
        );
        let small = "(files under 1.0 MiB, summed)";
        assert_eq!(
            column(&json, "entries", "name"),
            ["big", "new", "gone", small]
        );
        let changes: Vec<String> = [6 * MIB, 4 * MIB]
            .iter()
            .map(u64::to_string)
            .chain([format!("-{}", 2 * MIB), "5".to_string()])
            .collect();
        assert_eq!(column(&json, "entries", "change_bytes"), changes);
        let json = compared("C:\\", "data", 1).expect("compared");
        assert_eq!(json.get("omitted"), Some(&3u64.into()));
    }

    #[test]
    fn a_folder_without_changes_is_not_missing() {
        let json = compared("C:\\", "other", 30).expect("compared");
        assert_eq!(count(&json, "entries"), 0);
        assert_eq!(json.get("before_bytes"), Some(&MIB.into()));
        let error = compared("C:\\", "nowhere", 30).expect_err("missing");
        assert!(error.contains("no folder \"nowhere\""), "{error}");
        let error = compared("D:\\", "", 30).expect_err("another drive");
        assert!(error.contains("\"D:\\\""), "{error}");
    }

    /// A new folder that is removed at the end of the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let name = format!(
                "spacehawk-mcp-{}-{}",
                std::process::id(),
                super::super::output::now()
            );
            let path = std::env::temp_dir().join(name);
            fs::create_dir(&path).expect("create scratch folder");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                println!("could not remove {}: {error}", self.0.display());
            }
        }
    }

    #[test]
    fn only_listed_names_can_be_opened() {
        let scratch = Scratch::new();
        let shots = scratch.0.join("snapshots");
        fs::create_dir(&shots).expect("create");
        let save = |path: PathBuf, root: &str| {
            let mut out = Vec::new();
            before(root).write_to(&mut out).expect("write");
            fs::write(path, out).expect("save");
        };
        save(shots.join("c.hawksnap"), "C:\\");
        save(shots.join("d.hawksnap"), "D:\\");
        save(shots.join("c.txt"), "C:\\");
        save(scratch.0.join("outside.hawksnap"), "C:\\");
        fs::write(shots.join("bad.hawksnap"), "no snapshot").expect("write");

        let json = list(Some(&shots), false, ALL).expect("listed");
        let mut listed = column(&json, "snapshots", "name");
        listed.sort();
        assert_eq!(listed, ["c.hawksnap", "d.hawksnap"]);
        assert!(json.to_string().contains("1 files could not be read"));

        let not_d: Permits = &|root| root != "D:\\";
        let json = list(Some(&shots), true, not_d).expect("listed");
        assert_eq!(column(&json, "snapshots", "path"), ["C:\\"]);

        assert!(open(Some(&shots), "c.hawksnap", ALL).is_ok());
        assert!(open(Some(&shots), "d.hawksnap", not_d).is_err());
        let absolute = shots.join("c.hawksnap").display().to_string();
        for name in [
            "",
            "C.hawksnap",
            "c",
            "c.txt",
            "./c.hawksnap",
            "../outside.hawksnap",
            "bad.hawksnap",
            &absolute,
        ] {
            assert!(open(Some(&shots), name, ALL).is_err(), "{name}");
        }

        let none = list(Some(&scratch.0.join("missing")), false, ALL).expect("empty");
        assert_eq!(count(&none, "snapshots"), 0);
        assert!(list(None, false, ALL).is_err());
    }
}
