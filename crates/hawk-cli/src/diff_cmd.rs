//! `hawk diff`: compare a snapshot with another one, or with a folder scanned now.

use std::ffi::OsString;
use std::io::BufReader;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::ExitCode;

use hawk_model::diff::{Diff, DiffEntry, DiffId, DiffKind, Presence};
use hawk_model::format::filetime_utc;
use hawk_model::json::Json;
use hawk_model::names;
use hawk_model::snapshot::{EXTENSION, SMALL_FILE, Snapshot};
use hawk_platform::app_files;

use crate::args;
use crate::compare::signed;
use crate::json_out::{self, Fields};
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::printable;
use crate::snapshot_cmd;

/// Levels shown below the root when `--depth` is not given.
const DEFAULT_DEPTH: usize = 3;
const MAX_DEPTH: usize = 64;
/// Entries shown for each folder when `--top` is not given.
const DEFAULT_TOP: usize = 10;

/// The arguments of `hawk diff`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub old: PathBuf,
    pub new: PathBuf,
    pub depth: usize,
    pub top: usize,
}

/// Parses what follows `diff`.
pub fn parse(arguments: &[OsString]) -> Result<Args, String> {
    let mut old = None;
    let mut new = None;
    let mut depth = None;
    let mut top = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--depth" && depth.is_none() {
            depth = Some(args::number(&mut rest, "--depth", 1, MAX_DEPTH)?);
        } else if argument == "--top" && top.is_none() {
            top = Some(args::number(&mut rest, "--top", 1, usize::MAX)?);
        } else if old.is_none() {
            args::positional(&mut old, argument)?;
        } else {
            args::positional(&mut new, argument)?;
        }
    }
    Ok(Args {
        old: old.ok_or("missing <OLD>")?,
        new: new.ok_or("missing <NEW>")?,
        depth: depth.unwrap_or(DEFAULT_DEPTH),
        top: top.unwrap_or(DEFAULT_TOP),
    })
}

/// Runs `hawk diff` and returns the exit code.
pub fn run(arguments: &Args, json: bool) -> ExitCode {
    if json {
        let result = compare(arguments)
            .map(|(before, after, diff)| json_fields(arguments, &before, &after, &diff));
        return json_out::finish("diff", result);
    }
    let mut report = Report::new("diff");
    report.add("old", arguments.old.display());
    report.add("new", arguments.new.display());
    let verdict = match diff(arguments, &mut report) {
        Ok(()) => Verdict::Pass,
        Err(reason) => Verdict::Fail(reason),
    };
    crate::finish(&report, &verdict, None)
}

fn diff(arguments: &Args, report: &mut Report) -> Result<(), String> {
    let (before, after, diff) = compare(arguments)?;
    describe(&before, &after, &diff, report);
    for line in table(&diff, arguments.depth, arguments.top) {
        report.raw(&line);
    }
    Ok(())
}

/// Reads or makes both snapshots and compares them.
fn compare(arguments: &Args) -> Result<(Snapshot, Snapshot, Diff), String> {
    let before = read(&arguments.old)?;
    let after = if is_snapshot(&arguments.new) {
        read(&arguments.new)?
    } else {
        snapshot_cmd::take(&arguments.new)?.0
    };
    let diff = Diff::compare(&before, &after).map_err(|error| error.to_string())?;
    Ok((before, after, diff))
}

/// Whether to read `path` as a snapshot instead of scanning it. A file cannot be scanned,
/// so one with another extension is read too.
fn is_snapshot(path: &Path) -> bool {
    let named = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION));
    path.is_file() || (named && !path.is_dir())
}

fn read(path: &Path) -> Result<Snapshot, String> {
    let failed = |error: &dyn std::fmt::Display| format!("cannot read {}: {error}", path.display());
    let file = app_files::open(path).map_err(|error| failed(&error))?;
    Snapshot::read_from(&mut BufReader::new(file)).map_err(|error| failed(&error))
}

fn json_fields(arguments: &Args, before: &Snapshot, after: &Snapshot, diff: &Diff) -> Fields {
    let side = |snapshot: &Snapshot| {
        Json::object([
            ("allocated", total(snapshot).into()),
            ("taken", json_out::time(snapshot.info.taken)),
        ])
    };
    let root = after.tree.name_lossy(after.tree.root());
    let (changes, omitted) = json_children(diff, diff.root(), arguments.depth, arguments.top);
    json_out::fields([
        ("old", arguments.old.to_string_lossy().as_ref().into()),
        ("new", arguments.new.to_string_lossy().as_ref().into()),
        ("target", root.as_str().into()),
        ("before", side(before)),
        ("after", side(after)),
        ("change", growth(total(before), total(after)).into()),
        ("mixed_accuracy", diff.mixed_accuracy.into()),
        (
            "estimated",
            (before.info.estimated || after.info.estimated).into(),
        ),
        ("incomplete", diff.incomplete.into()),
        ("small_file_limit", SMALL_FILE.into()),
        ("omitted", omitted.into()),
        ("changes", changes),
    ])
}

/// The largest changes in a folder, `depth` levels deep with `top` entries per folder, and
/// how many entries of the folder itself are left out. Recurses at most `depth` (up to
/// [`MAX_DEPTH`]) levels.
fn json_children(
    changes: &impl Changes,
    folder: DiffId,
    depth: usize,
    top: usize,
) -> (Json, usize) {
    let children = changes.children(folder);
    let shown = if depth == 0 { 0 } else { top };
    let listed: Vec<Json> = children
        .iter()
        .take(shown)
        .filter_map(|&id| {
            let entry = changes.entry(id)?;
            let (inner, omitted) = json_children(changes, id, depth.saturating_sub(1), top);
            let mut fields = name_fields(&entry, &changes.name_wide(id));
            fields.extend(json_out::fields([
                ("kind", kind_name(entry.kind).into()),
                ("presence", presence_name(entry.presence).into()),
                ("before", entry.before.into()),
                ("after", entry.after.into()),
                ("change", growth(entry.before, entry.after).into()),
                ("omitted", omitted.into()),
                ("children", inner),
            ]));
            Some(Json::Object(fields))
        })
        .collect();
    let omitted = children.len().saturating_sub(listed.len());
    (Json::Array(listed), omitted)
}

/// The name, `null` for the sum of small files, and as in an export the exact one if it
/// cannot be written as text.
fn name_fields(entry: &DiffEntry, wide: &[u16]) -> Fields {
    if entry.kind == DiffKind::SmallFiles {
        return json_out::fields([("name", Json::Null)]);
    }
    let mut fields = json_out::fields([("name", names::lossy(wide).into())]);
    if String::from_utf16(wide).is_err() {
        let units = wide.iter().map(|&unit| u32::from(unit).into());
        fields.push(("name_utf16".to_string(), Json::array(units)));
    }
    fields
}

/// Programs compare these names and those of [`presence_name`], so they must not change.
fn kind_name(kind: DiffKind) -> &'static str {
    match kind {
        DiffKind::Folder => "folder",
        DiffKind::File => "file",
        DiffKind::SmallFiles => "small_files",
    }
}

fn presence_name(presence: Presence) -> &'static str {
    match presence {
        Presence::Both => "both",
        Presence::OnlyBefore => "only_before",
        Presence::OnlyAfter => "only_after",
    }
}

fn total(snapshot: &Snapshot) -> u64 {
    snapshot.tree.total_allocated(snapshot.tree.root())
}

fn describe(before: &Snapshot, after: &Snapshot, diff: &Diff, report: &mut Report) {
    let (old, new) = (total(before), total(after));
    let root = after.tree.name_lossy(after.tree.root());
    report.add("target", printable(&root));
    report.add("before_taken", filetime_utc(before.info.taken));
    report.add("after_taken", filetime_utc(after.info.taken));
    report.add_bytes("before", old);
    report.add_bytes("after", new);
    report.add("change_bytes", growth(old, new));
    report.add("change_human", signed(growth(old, new)));

    if before.info.taken > after.info.taken {
        report.add("notice", "OLD was taken after NEW");
    }
    if diff.mixed_accuracy {
        report.add(
            "notice",
            "one scan has estimated sizes and the other exact ones, so differences may come \
             from the way of scanning alone",
        );
    } else if after.info.estimated {
        report.add("notice", "sizes are estimated");
    }
    if diff.incomplete {
        report.add(
            "notice",
            "a scan was incomplete, so entries shown as new or gone may exist in both",
        );
    }
    report.add("note", "a renamed or moved folder appears as gone and new");
    report.add(
        "note",
        format_args!(
            "files under {} are summed for each folder; a file that crossed this size \
             appears as new or gone",
            human_bytes(SMALL_FILE)
        ),
    );
}

/// What the lists of changes need of a [`Diff`].
trait Changes {
    fn root(&self) -> DiffId;
    fn entry(&self, id: DiffId) -> Option<DiffEntry>;
    fn name_wide(&self, id: DiffId) -> Vec<u16>;
    /// Largest change first.
    fn children(&self, id: DiffId) -> Vec<DiffId>;
}

impl Changes for Diff {
    fn root(&self) -> DiffId {
        self.root()
    }

    fn entry(&self, id: DiffId) -> Option<DiffEntry> {
        self.entry(id)
    }

    fn name_wide(&self, id: DiffId) -> Vec<u16> {
        self.name_wide(id)
    }

    fn children(&self, id: DiffId) -> Vec<DiffId> {
        self.children(id)
    }
}

/// A header and the largest changes, `depth` levels deep with `top` entries per folder.
fn table(changes: &impl Changes, depth: usize, top: usize) -> Vec<String> {
    let mut lines = Vec::new();
    add_children(changes, changes.root(), 0, depth, top, &mut lines);
    if lines.is_empty() {
        return vec!["no differences".to_string()];
    }
    let header = format!(
        "{:>12} {:>12} {:>12}  {}",
        "change", "before", "after", "name"
    );
    lines.insert(0, header);
    lines
}

/// Recurses at most `depth` (up to [`MAX_DEPTH`]) levels.
fn add_children(
    changes: &impl Changes,
    folder: DiffId,
    level: usize,
    depth: usize,
    top: usize,
    lines: &mut Vec<String>,
) {
    if level >= depth {
        return;
    }
    let indent = "  ".repeat(level);
    let children = changes.children(folder);
    for &id in children.iter().take(top) {
        let Some(entry) = changes.entry(id) else {
            continue;
        };
        lines.push(format!(
            "{:>12} {:>12} {:>12}  {indent}{}",
            signed(growth(entry.before, entry.after)),
            human_bytes(entry.before),
            human_bytes(entry.after),
            label(&entry, &names::lossy(&changes.name_wide(id))),
        ));
        if entry.kind == DiffKind::Folder {
            add_children(changes, id, level + 1, depth, top, lines);
        }
    }
    let hidden = children.len().saturating_sub(top);
    if hidden > 0 {
        lines.push(format!("{:>38}  {indent}... {hidden} more", ""));
    }
}

fn label(entry: &DiffEntry, name: &str) -> String {
    let mut label = match entry.kind {
        // Says already that it is a sum, for which new and gone mean little.
        DiffKind::SmallFiles => return format!("(files under {})", human_bytes(SMALL_FILE)),
        DiffKind::Folder => format!("{}{MAIN_SEPARATOR}", printable(name)),
        DiffKind::File => printable(name),
    };
    label.push_str(match entry.presence {
        Presence::Both => "",
        Presence::OnlyBefore => " [gone]",
        Presence::OnlyAfter => " [new]",
    });
    label
}

/// The growth in bytes, negative if it shrank.
fn growth(before: u64, after: u64) -> i128 {
    i128::from(after) - i128::from(before)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use hawk_model::Tree;
    use hawk_model::snapshot::SnapshotInfo;

    use super::*;

    const MIB: u64 = 1 << 20;

    fn parse_line(line: &[&str]) -> Result<Args, String> {
        let arguments: Vec<OsString> = line.iter().map(OsString::from).collect();
        parse(&arguments)
    }

    #[test]
    fn parses_two_places_and_limits() {
        let mut expected = Args {
            old: PathBuf::from("a.hawksnap"),
            new: PathBuf::from("data"),
            depth: 3,
            top: 10,
        };
        assert_eq!(parse_line(&["a.hawksnap", "data"]).as_ref(), Ok(&expected));
        (expected.depth, expected.top) = (64, 1);
        expected.new = PathBuf::from("C:\\");
        assert_eq!(
            parse_line(&["--depth", "64", "a.hawksnap", "--top", "1", "c:"]).as_ref(),
            Ok(&expected)
        );
    }

    #[test]
    fn refuses_missing_and_wrong_arguments() {
        for line in [
            &[][..],
            &["a"],
            &["a", "b", "c"],
            &["a", "b", "--depth"],
            &["a", "b", "--depth", "0"],
            &["a", "b", "--depth", "65"],
            &["a", "b", "--top", "0"],
            &["a", "b", "--top", "1", "--top", "2"],
            &["a", "b", "--unknown"],
        ] {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
    }

    /// Entries by number, each with its name and children.
    struct Made(Vec<(DiffEntry, &'static str, Vec<u32>)>);

    impl Changes for Made {
        fn root(&self) -> DiffId {
            DiffId(0)
        }

        fn entry(&self, id: DiffId) -> Option<DiffEntry> {
            self.0.get(id.0 as usize).map(|made| made.0)
        }

        fn name_wide(&self, id: DiffId) -> Vec<u16> {
            names::wide(self.0[id.0 as usize].1)
        }

        fn children(&self, id: DiffId) -> Vec<DiffId> {
            self.0[id.0 as usize]
                .2
                .iter()
                .copied()
                .map(DiffId)
                .collect()
        }
    }

    fn made() -> Made {
        use DiffKind::{File, Folder, SmallFiles};
        use Presence::{Both, OnlyAfter, OnlyBefore};
        let entry = |kind, presence, before, after| DiffEntry {
            kind,
            presence,
            before,
            after,
        };
        Made(vec![
            (entry(Folder, Both, 5 * MIB, 7 * MIB), "root", vec![1, 2, 3]),
            (entry(Folder, Both, MIB, 6 * MIB), "sub", vec![4, 5]),
            (entry(File, OnlyBefore, 3 * MIB, 0), "old\n.bin", vec![]),
            (entry(Folder, Both, MIB, MIB), "same", vec![]),
            (entry(File, OnlyAfter, 0, 4 * MIB), "a.bin", vec![]),
            (entry(SmallFiles, Both, MIB, 2 * MIB), "", vec![]),
        ])
    }

    fn row(change: &str, before: &str, after: &str, name: &str) -> String {
        format!("{change:>12} {before:>12} {after:>12}  {name}")
    }

    #[test]
    fn shows_an_indented_tree_with_signs_and_markers() {
        let sep = MAIN_SEPARATOR;
        assert_eq!(
            table(&made(), 3, 10),
            [
                row("change", "before", "after", "name"),
                row("+5.0 MiB", "1.0 MiB", "6.0 MiB", &format!("sub{sep}")),
                row("+4.0 MiB", "0 B", "4.0 MiB", "  a.bin [new]"),
                row("+1.0 MiB", "1.0 MiB", "2.0 MiB", "  (files under 1.0 MiB)"),
                row("-3.0 MiB", "3.0 MiB", "0 B", "old?.bin [gone]"),
                row("0 B", "1.0 MiB", "1.0 MiB", &format!("same{sep}")),
            ]
        );
    }

    #[test]
    fn limits_the_depth_and_the_entries_of_each_folder() {
        let lines = table(&made(), 1, 10);
        assert_eq!(lines.len(), 4, "{lines:?}");
        let lines = table(&made(), 2, 1);
        assert_eq!(lines.len(), 5, "{lines:?}");
        assert_eq!(lines[3], row("", "", "", "  ... 1 more"));
        assert_eq!(lines[4], row("", "", "", "... 2 more"));
    }

    #[test]
    fn json_nests_the_changes_and_counts_what_the_limits_hide() {
        let (changes, omitted) = json_children(&made(), DiffId(0), 2, 2);
        assert_eq!(omitted, 1);
        assert_eq!(
            changes.to_string(),
            "[{\"name\":\"sub\",\"kind\":\"folder\",\"presence\":\"both\",\
             \"before\":1048576,\"after\":6291456,\"change\":5242880,\"omitted\":0,\
             \"children\":[{\"name\":\"a.bin\",\"kind\":\"file\",\
             \"presence\":\"only_after\",\"before\":0,\"after\":4194304,\
             \"change\":4194304,\"omitted\":0,\"children\":[]},\
             {\"name\":null,\"kind\":\"small_files\",\"presence\":\"both\",\
             \"before\":1048576,\"after\":2097152,\"change\":1048576,\"omitted\":0,\
             \"children\":[]}]},\
             {\"name\":\"old\\u000a.bin\",\"kind\":\"file\",\
             \"presence\":\"only_before\",\"before\":3145728,\"after\":0,\
             \"change\":-3145728,\"omitted\":0,\"children\":[]}]"
        );

        // The depth hides both entries of the folder.
        let (changes, omitted) = json_children(&made(), DiffId(0), 1, 1);
        assert_eq!(omitted, 2);
        let Json::Array(listed) = changes else {
            panic!("not a list");
        };
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].get("omitted"), Some(&2_u32.into()));
        assert_eq!(listed[0].get("children"), Some(&Json::array([])));
    }

    #[test]
    fn json_keeps_names_that_are_not_valid_text() {
        let entry = DiffEntry {
            kind: DiffKind::File,
            presence: Presence::Both,
            before: 0,
            after: 1,
        };
        assert_eq!(
            Json::Object(name_fields(&entry, &[0x61, 0xD800])).to_string(),
            "{\"name\":\"a\u{FFFD}\",\"name_utf16\":[97,55296]}"
        );
    }

    #[test]
    fn json_has_both_sides_and_what_limits_the_comparison() {
        let snapshot = |taken, estimated, complete| Snapshot {
            info: SnapshotInfo {
                taken,
                estimated,
                complete,
            },
            tree: Tree::new(&names::wide("C:\\")),
            small: Vec::new(),
        };
        let arguments = parse_line(&["a.hawksnap", "b.hawksnap"]).expect("valid");
        let text = |before: &Snapshot, after: &Snapshot| {
            let diff = Diff::compare(before, after).expect("same root");
            Json::Object(json_fields(&arguments, before, after, &diff)).to_string()
        };
        let exact = snapshot(10_000_000, false, true);
        assert_eq!(
            text(&snapshot(0, true, false), &exact),
            "{\"old\":\"a.hawksnap\",\"new\":\"b.hawksnap\",\"target\":\"C:\\\\\",\
             \"before\":{\"allocated\":0,\"taken\":null},\
             \"after\":{\"allocated\":0,\"taken\":\"1601-01-01T00:00:01Z\"},\
             \"change\":0,\"mixed_accuracy\":true,\"estimated\":true,\"incomplete\":true,\
             \"small_file_limit\":1048576,\"omitted\":0,\"changes\":[]}"
        );
        let quiet = text(&exact, &exact);
        assert!(
            quiet.contains("\"mixed_accuracy\":false,\"estimated\":false,\"incomplete\":false"),
            "{quiet}"
        );
    }

    #[test]
    fn equal_scans_have_no_table() {
        let mut same = made();
        same.0[0].2.clear();
        assert_eq!(table(&same, 3, 10), ["no differences"]);
    }

    #[test]
    fn warns_about_scans_that_are_hard_to_compare() {
        let snapshot = |taken, estimated, complete| Snapshot {
            info: SnapshotInfo {
                taken,
                estimated,
                complete,
            },
            tree: Tree::new(&names::wide("C:\\")),
            small: Vec::new(),
        };
        let text = |before: &Snapshot, after: &Snapshot| {
            let diff = Diff::compare(before, after).expect("same root");
            let mut report = Report::new("diff");
            describe(before, after, &diff, &mut report);
            report.render(&Verdict::Pass)
        };
        let exact = snapshot(1, false, true);
        let quiet = text(&exact, &exact);
        assert!(!quiet.contains("notice: "), "{quiet}");
        assert!(quiet.contains("change_bytes: 0\n"), "{quiet}");
        assert!(quiet.contains("before_taken: 1601-01-01 00:00 UTC\n"));

        let loud = text(&snapshot(2, true, false), &exact);
        for part in ["one scan has estimated", "a scan was incomplete", "OLD was"] {
            assert!(loud.contains(&format!("notice: {part}")), "{loud}");
        }
    }

    /// A new folder that is removed with everything in it at the end of the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "spacehawk-diff-{label}-{}-{nanos}",
                std::process::id()
            ));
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
    fn unreadable_snapshots_are_failures_with_the_file_name() {
        let scratch = Scratch::new("bad");
        let file = scratch.0.join("bad.HawkSnap");
        assert!(is_snapshot(&file), "by its name");
        assert!(!is_snapshot(&scratch.0));
        for expected in ["missing", "damaged"] {
            let error = read(&file).expect_err(expected);
            assert!(error.contains("bad.HawkSnap: "), "{error}");
            fs::write(&file, "not a snapshot").expect("write");
        }
    }

    #[test]
    fn finds_what_changed_in_a_real_folder() {
        const KIB: usize = 1 << 10;
        let scratch = Scratch::new("real");
        let data = scratch.0.join("data");
        let write = |name: &str, kib: usize| {
            fs::write(data.join(name), vec![1; kib * KIB]).expect("write");
        };
        let save = |path: &Path, name: &str| {
            let arguments = snapshot_cmd::Args {
                path: path.to_path_buf(),
                target: scratch.0.join(name),
                force: false,
            };
            snapshot_cmd::save(&arguments, &mut Report::new("test")).expect("snapshot");
            snapshot_cmd::save(&arguments, &mut Report::new("test")).expect_err("exists");
            arguments.target
        };
        let compare = |old: &Path, new: &Path| {
            let arguments = Args {
                old: old.to_path_buf(),
                new: new.to_path_buf(),
                depth: 3,
                top: 10,
            };
            let mut report = Report::new("test");
            super::diff(&arguments, &mut report).map(|()| report.render(&Verdict::Pass))
        };

        fs::create_dir_all(data.join("sub")).expect("create");
        write("same.bin", 1024);
        write("grown.bin", 1024);
        write("gone.bin", 3 * 1024);
        write("sub/a.txt", 512);
        let old = save(&data, "old.hawksnap");
        let unchanged = compare(&old, &data).expect("compare");
        assert!(unchanged.contains("\nno differences\n"), "{unchanged}");

        write("grown.bin", 3 * 1024);
        fs::remove_file(data.join("gone.bin")).expect("remove");
        write("sub/b.txt", 512);
        write("sub/new.bin", 4 * 1024);
        let new = save(&data, "new.hawksnap");

        let sep = MAIN_SEPARATOR;
        let expected = [
            row("change", "before", "after", "name"),
            row("+4.5 MiB", "512.0 KiB", "5.0 MiB", &format!("sub{sep}")),
            row("+4.0 MiB", "0 B", "4.0 MiB", "  new.bin [new]"),
            row(
                "+512.0 KiB",
                "512.0 KiB",
                "1.0 MiB",
                "  (files under 1.0 MiB)",
            ),
            row("-3.0 MiB", "3.0 MiB", "0 B", "gone.bin [gone]"),
            row("+2.0 MiB", "1.0 MiB", "3.0 MiB", "grown.bin"),
            "RESULT: PASS\n".to_string(),
        ]
        .join("\n");
        // Against a scan made now and against a second snapshot.
        for place in [&data, &new] {
            let text = compare(&old, place).expect("compare");
            assert!(text.ends_with(&expected), "{text}");
            for line in [
                "before_bytes: 5767168\n",
                "after_bytes: 9437184\n",
                "change_bytes: 3670016\n",
            ] {
                assert!(text.contains(line), "{text}");
            }
        }

        let error = compare(&old, &data.join("sub")).expect_err("another folder");
        assert!(error.contains("different places"), "{error}");
    }
}
