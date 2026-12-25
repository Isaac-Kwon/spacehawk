//! `hawk diff`: compare a snapshot with another one, or with a folder scanned now.

use std::ffi::OsString;
use std::io::BufReader;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::ExitCode;

use hawk_model::diff::{Diff, DiffEntry, DiffId, DiffKind, Presence};
use hawk_model::format::filetime_utc;
use hawk_model::names;
use hawk_model::snapshot::{EXTENSION, SMALL_FILE, Snapshot};
use hawk_platform::app_files;

use crate::args;
use crate::compare::signed;
use crate::json_out;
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
        return json_out::finish("diff", Err("--json is not written yet".to_string()));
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
    let before = read(&arguments.old)?;
    let after = if is_snapshot(&arguments.new) {
        read(&arguments.new)?
    } else {
        snapshot_cmd::take(&arguments.new)?.0
    };
    let diff = Diff::compare(&before, &after).map_err(|error| error.to_string())?;
    describe(&before, &after, &diff, report);
    for line in table(&diff, arguments.depth, arguments.top) {
        report.raw(&line);
    }
    Ok(())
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

fn describe(before: &Snapshot, after: &Snapshot, diff: &Diff, report: &mut Report) {
    let total = |snapshot: &Snapshot| snapshot.tree.total_allocated(snapshot.tree.root());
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

/// What the table needs of a [`Diff`].
trait Changes {
    fn root(&self) -> DiffId;
    fn entry(&self, id: DiffId) -> Option<DiffEntry>;
    fn name(&self, id: DiffId) -> String;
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

    fn name(&self, id: DiffId) -> String {
        names::lossy(&self.name_wide(id))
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
            label(&entry, &changes.name(id)),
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

        fn name(&self, id: DiffId) -> String {
            self.0[id.0 as usize].1.to_string()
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
