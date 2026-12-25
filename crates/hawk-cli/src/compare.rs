//! `hawk compare`: scan a drive with both scanners and explain the differences.
//!
//! Both trees are walked together, matching entries by name. Every difference in
//! allocated size is assigned to one cause, so the causes add up to the difference of the
//! totals exactly.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

use hawk_model::{NodeFlags, NodeId, NodeKind, Tree};
use hawk_platform::DriveLetter;
use hawk_platform::volume::Volume;
use hawk_scan::ScanResult;

use crate::args::Method;
use crate::report::{Report, Verdict, human_bytes};
use crate::scan_cmd::{self, printable};

/// Differences without a known cause that still pass, in percent of the MFT total.
const PASS_PERCENT: f64 = 1.0;

/// Runs `hawk compare` and returns the exit code.
pub fn run(drive: DriveLetter, top: usize, report_path: Option<&Path>) -> ExitCode {
    let mut report = Report::new("compare");
    report.add("target", drive);
    let verdict = match Volume::can_open(drive) {
        // `cfg!` rather than `#[cfg]`, so that the comparison is compiled everywhere.
        _ if !cfg!(windows) => Verdict::Skip("Windows only".to_string()),
        Ok(true) => scan_both(drive, top, &mut report),
        Ok(false) => Verdict::Skip("reading the MFT needs administrator rights".to_string()),
        Err(error) => Verdict::Fail(format!("cannot open the volume: {error}")),
    };
    crate::finish(&report, &verdict, report_path)
}

fn scan_both(drive: DriveLetter, top: usize, report: &mut Report) -> Verdict {
    let root = drive.root();
    let mft = match scan_cmd::scan(&root, Method::Mft, None) {
        Ok(result) => result,
        Err(reason) => return Verdict::Fail(format!("MFT scan: {reason}")),
    };
    let walk = match scan_cmd::scan(&root, Method::Walk, None) {
        Ok(result) => result,
        Err(reason) => return Verdict::Fail(format!("directory walk: {reason}")),
    };
    describe("mft", &mft, report);
    if let Some(summary) = &mft.ntfs {
        scan_cmd::describe_ntfs(summary, report);
    }
    describe("walk", &walk, report);
    report.add("walk_skipped_folders", walk.skipped.len());

    let comparison = compare(&mft.tree, &walk.tree, mft.volume.cluster_size);
    comparison.describe(&mft.tree, top, report)
}

fn describe(prefix: &str, result: &ScanResult, report: &mut Report) {
    let tree = &result.tree;
    let root = tree.root();
    let key = |name: &str| format!("{prefix}_{name}");
    report.add(&key("scanner"), scan_cmd::scanner_name(result));
    report.add_bytes(&key("allocated"), tree.total_allocated(root));
    report.add_bytes(&key("logical"), tree.total_logical(root));
    report.add(&key("files"), result.stats.files);
    report.add(&key("folders"), result.stats.dirs);
    report.add(&key("links"), result.stats.links);
    let memory = u64::try_from(tree.memory_bytes()).unwrap_or(u64::MAX);
    report.add_bytes(&key("tree_memory"), memory);
    let seconds = result.stats.elapsed.as_secs_f64();
    report.add(&key("elapsed_seconds"), format_args!("{seconds:.3}"));
    if seconds > 0.0 {
        let rate = result.stats.files as f64 / seconds;
        report.add(&key("files_per_second"), format_args!("{rate:.0}"));
    }
}

/// Why the two scanners disagree about an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    HardLinks,
    /// More clusters than the main data needs.
    Streams,
    DirectoryIndex,
    ResidentData,
    SparseCompressed,
    /// The walker could not list the folder.
    AccessDenied,
    OnlineOnly,
    Orphans,
    /// The logical sizes differ too, so the file was written between the scans.
    Changed,
    OnlyInMft,
    OnlyInWalk,
    Unknown,
}

impl Cause {
    const ALL: [Self; 12] = [
        Self::HardLinks,
        Self::Streams,
        Self::DirectoryIndex,
        Self::ResidentData,
        Self::SparseCompressed,
        Self::AccessDenied,
        Self::OnlineOnly,
        Self::Orphans,
        Self::Changed,
        Self::OnlyInMft,
        Self::OnlyInWalk,
        Self::Unknown,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::HardLinks => "hard links",
            Self::Streams => "alternate streams or preallocated clusters",
            Self::DirectoryIndex => "directory indexes",
            Self::ResidentData => "resident data",
            Self::SparseCompressed => "sparse or compressed files",
            Self::AccessDenied => "access denied",
            Self::OnlineOnly => "online-only files",
            Self::Orphans => "orphaned items",
            Self::Changed => "changed between the scans",
            Self::OnlyInMft => "found only in the MFT",
            Self::OnlyInWalk => "found only by the walker",
            Self::Unknown => "unknown",
        }
    }
}

/// Differences by cause, as MFT minus walker in bytes.
#[derive(Debug, Clone, Default)]
struct Tally {
    /// In the order of [`Cause::ALL`].
    bytes: [i128; Cause::ALL.len()],
    entries: [u64; Cause::ALL.len()],
}

impl Tally {
    fn add(&mut self, cause: Cause, difference: i128) {
        let slots = self.bytes.iter_mut().zip(&mut self.entries);
        for (own, (bytes, entries)) in Cause::ALL.into_iter().zip(slots) {
            if own == cause && difference != 0 {
                *bytes += difference;
                *entries += 1;
            }
        }
    }

    fn merge(&mut self, other: &Self) {
        for (own, more) in self.bytes.iter_mut().zip(other.bytes) {
            *own += more;
        }
        for (own, more) in self.entries.iter_mut().zip(other.entries) {
            *own += more;
        }
    }

    fn net(&self) -> i128 {
        self.bytes.iter().sum()
    }

    /// The size of all differences, whether or not they cancel out.
    fn gross(&self) -> u128 {
        self.bytes.iter().map(|bytes| bytes.unsigned_abs()).sum()
    }

    fn of(&self, cause: Cause) -> i128 {
        self.parts()
            .find(|&(own, _, _)| own == cause)
            .map_or(0, |(_, bytes, _)| bytes)
    }

    fn parts(&self) -> impl Iterator<Item = (Cause, i128, u64)> {
        Cause::ALL
            .into_iter()
            .zip(self.bytes)
            .zip(self.entries)
            .map(|((cause, bytes), entries)| (cause, bytes, entries))
    }

    /// The cause with the largest share.
    fn main(&self) -> Option<(Cause, i128)> {
        self.parts()
            .map(|(cause, bytes, _)| (cause, bytes))
            .max_by_key(|(_, bytes)| bytes.unsigned_abs())
    }
}

/// The differences in one folder, not counting its subfolders that both scans have.
#[derive(Debug, Clone, Copy)]
struct FolderDifference {
    /// In the tree of the MFT scan.
    folder: NodeId,
    net: i128,
    gross: u128,
    main: (Cause, i128),
}

/// Entries whose metadata the scanners report differently. Deleting refuses an entry whose
/// scanned metadata is not what a directory listing says, so these should be few.
#[derive(Debug, Default)]
struct Metadata {
    compared: u64,
    modified: u64,
    created: u64,
    attributes: u64,
    /// Every attribute bit that differed somewhere.
    attribute_bits: u32,
    /// In the tree of the MFT scan.
    examples: Vec<(NodeId, u32, u32)>,
}

impl Metadata {
    const EXAMPLES: usize = 5;
    /// "Normal" only means that no other bit is set.
    const NORMAL: u32 = 0x80;

    fn add(&mut self, mft: &Tree, walk: &Tree, ours: NodeId, theirs: NodeId) {
        self.compared += 1;
        self.modified += u64::from(mft.modified(ours) != walk.modified(theirs));
        self.created += u64::from(mft.created(ours) != walk.created(theirs));
        let (own, other) = (mft.attributes(ours), walk.attributes(theirs));
        let bits = (own ^ other) & !Self::NORMAL;
        if bits != 0 {
            self.attributes += 1;
            self.attribute_bits |= bits;
            if self.examples.len() < Self::EXAMPLES {
                self.examples.push((ours, own, other));
            }
        }
    }

    fn describe(&self, mft: &Tree, report: &mut Report) {
        report.add("metadata_compared", self.compared);
        report.add("metadata_modified_differs", self.modified);
        report.add("metadata_created_differs", self.created);
        report.add("metadata_attributes_differ", self.attributes);
        report.add(
            "metadata_attribute_bits",
            format_args!("{:#x}", self.attribute_bits),
        );
        for &(id, own, other) in &self.examples {
            report.raw(&format!(
                "attributes: MFT {own:#x}, walker {other:#x}  {}",
                printable(&mft.path_lossy(id, '\\'))
            ));
        }
    }
}

#[derive(Debug)]
struct Comparison {
    total: Tally,
    metadata: Metadata,
    /// Difference of the totals of both trees.
    expected: i128,
    /// Largest first.
    folders: Vec<FolderDifference>,
}

fn compare(mft: &Tree, walk: &Tree, cluster: u64) -> Comparison {
    let mut total = Tally::default();
    let mut metadata = Metadata::default();
    let mut folders = Vec::new();
    let mut pending = vec![(mft.root(), walk.root())];
    while let Some((ours, theirs)) = pending.pop() {
        metadata.add(mft, walk, ours, theirs);
        let tally = compare_folder(
            mft,
            walk,
            cluster,
            (ours, theirs),
            &mut pending,
            &mut metadata,
        );
        if let Some(main) = tally.main().filter(|_| tally.gross() > 0) {
            folders.push(FolderDifference {
                folder: ours,
                net: tally.net(),
                gross: tally.gross(),
                main,
            });
            total.merge(&tally);
        }
    }
    folders.sort_by_key(|difference| (std::cmp::Reverse(difference.gross), difference.folder));
    Comparison {
        total,
        metadata,
        expected: difference(
            mft.total_allocated(mft.root()),
            walk.total_allocated(walk.root()),
        ),
        folders,
    }
}

fn difference(mft: u64, walk: u64) -> i128 {
    i128::from(mft) - i128::from(walk)
}

/// Compares two folders of the same path and queues the subfolders both have.
fn compare_folder(
    mft: &Tree,
    walk: &Tree,
    cluster: u64,
    (ours, theirs): (NodeId, NodeId),
    pending: &mut Vec<(NodeId, NodeId)>,
    metadata: &mut Metadata,
) -> Tally {
    let mut tally = Tally::default();
    tally.add(
        Cause::DirectoryIndex,
        difference(mft.own_allocated(ours), walk.own_allocated(theirs)),
    );
    let denied = walk.flags(theirs).contains(NodeFlags::UNREADABLE);
    let mut others: HashMap<Vec<u16>, NodeId> = walk
        .children(theirs)
        .into_iter()
        .map(|id| (walk.name_wide(id), id))
        .collect();
    for id in mft.children(ours) {
        let own = mft.total_allocated(id);
        let other = others.remove(&mft.name_wide(id));
        match other.filter(|&other| mft.kind(id) == walk.kind(other)) {
            Some(other) if mft.kind(id) == NodeKind::Dir => pending.push((id, other)),
            Some(other) => {
                metadata.add(mft, walk, id, other);
                let cause = classify(mft, walk, cluster, (id, other));
                tally.add(cause, difference(own, walk.own_allocated(other)));
            }
            None => {
                let cause = if denied {
                    Cause::AccessDenied
                } else if ours == mft.root() && mft.name_lossy(id) == "Orphaned items" {
                    Cause::Orphans
                } else {
                    Cause::OnlyInMft
                };
                tally.add(cause, difference(own, 0));
                // A file replaced by a folder of the same name, or the reverse.
                if let Some(other) = other {
                    let theirs = walk.total_allocated(other);
                    tally.add(Cause::OnlyInWalk, difference(0, theirs));
                }
            }
        }
    }
    for id in others.into_values() {
        tally.add(Cause::OnlyInWalk, difference(0, walk.total_allocated(id)));
    }
    tally
}

/// The most likely cause of a difference between two files of the same path.
fn classify(mft: &Tree, walk: &Tree, cluster: u64, (ours, theirs): (NodeId, NodeId)) -> Cause {
    let flags = mft.flags(ours).union(walk.flags(theirs));
    let (exact, estimate) = (mft.own_allocated(ours), walk.own_allocated(theirs));
    // First, since such a node has no logical size either.
    if flags.contains(NodeFlags::HARD_LINK) {
        return Cause::HardLinks;
    }
    if mft.own_logical(ours) != walk.own_logical(theirs) {
        return Cause::Changed;
    }
    if flags.contains(NodeFlags::ONLINE_ONLY) {
        return Cause::OnlineOnly;
    }
    if flags.contains(NodeFlags::SPARSE) || flags.contains(NodeFlags::COMPRESSED) {
        return Cause::SparseCompressed;
    }
    let needed = mft
        .own_logical(ours)
        .checked_next_multiple_of(cluster.max(1));
    let guessed_resident = walk.flags(theirs).contains(NodeFlags::RESIDENT_GUESS);
    if exact == 0 || (guessed_resident && Some(exact) == needed) {
        Cause::ResidentData
    } else if exact > estimate {
        Cause::Streams
    } else {
        Cause::Unknown
    }
}

impl Comparison {
    fn describe(&self, mft: &Tree, top: usize, report: &mut Report) -> Verdict {
        report.add("difference_bytes", self.expected);
        report.add("difference_human", signed(self.expected));
        self.metadata.describe(mft, report);
        for (cause, bytes, entries) in self.total.parts().filter(|part| part.2 > 0) {
            report.raw(&format!(
                "cause: {:>14}  {entries:>9} entries  {}",
                signed(bytes),
                cause.name()
            ));
        }
        report.add("folders_with_differences", self.folders.len());
        for folder in self.folders.iter().take(top) {
            let (cause, bytes) = folder.main;
            report.raw(&format!(
                "folder: {:>14}  {}  (mainly {}: {})",
                signed(folder.net),
                printable(&mft.path_lossy(folder.folder, '\\')),
                cause.name(),
                signed(bytes)
            ));
        }

        let unknown = self.total.of(Cause::Unknown).unsigned_abs();
        let total = mft.total_allocated(mft.root());
        // Precision does not matter for a percentage.
        let percent = if unknown == 0 {
            0.0
        } else {
            unknown as f64 * 100.0 / total.max(1) as f64
        };
        report.add("unknown_percent", format_args!("{percent:.3}"));
        if self.total.net() != self.expected {
            Verdict::Fail("the causes do not add up to the difference".to_string())
        } else if percent > PASS_PERCENT {
            Verdict::Fail(format!(
                "{percent:.3}% of the total differs for unknown reasons, above {PASS_PERCENT}%"
            ))
        } else {
            Verdict::Pass
        }
    }
}

/// A difference in bytes with its sign, in binary units.
pub(crate) fn signed(bytes: i128) -> String {
    let size = human_bytes(u64::try_from(bytes.unsigned_abs()).unwrap_or(u64::MAX));
    match bytes.signum() {
        -1 => format!("-{size}"),
        1 => format!("+{size}"),
        _ => size,
    }
}

#[cfg(test)]
mod tests {
    use hawk_model::{NewNode, names};

    use super::*;

    const NONE: NodeFlags = NodeFlags(0);

    fn add(
        tree: &mut Tree,
        parent: NodeId,
        name: &str,
        kind: NodeKind,
        flags: NodeFlags,
        (logical, allocated): (u64, u64),
    ) -> NodeId {
        let node = NewNode {
            name: &names::wide(name),
            kind,
            flags,
            logical,
            allocated,
            modified: 0,
            created: 0,
            attributes: 0,
        };
        tree.add_child(parent, &node).expect("node fits")
    }

    #[test]
    fn explains_every_difference() {
        let mut mft = Tree::new(&names::wide(r"C:\"));
        let mut walk = mft.clone();
        let root = mft.root();
        let guess = NodeFlags::ESTIMATED.union(NodeFlags::RESIDENT_GUESS);
        let file = NodeKind::File;
        let dir = NodeKind::Dir;
        // Name, sizes by the MFT and by the walker, their flags, and the cause.
        let hard = NodeFlags::HARD_LINK;
        let cases = [
            ("same", (5000, 8192), NONE, (5000, 8192), NONE, None),
            (
                "hard",
                (0, 0),
                hard,
                (5000, 8192),
                NONE,
                Some(Cause::HardLinks),
            ),
            (
                "ads",
                (5000, 16384),
                NONE,
                (5000, 8192),
                NONE,
                Some(Cause::Streams),
            ),
            (
                "inside",
                (800, 0),
                NONE,
                (800, 4096),
                NONE,
                Some(Cause::ResidentData),
            ),
            (
                "outside",
                (90, 4096),
                NONE,
                (90, 0),
                guess,
                Some(Cause::ResidentData),
            ),
            (
                "sparse",
                (90_000, 4096),
                NodeFlags::SPARSE,
                (90_000, 94_208),
                NONE,
                Some(Cause::SparseCompressed),
            ),
            (
                "grown",
                (9000, 12_288),
                NONE,
                (10, 0),
                guess,
                Some(Cause::Changed),
            ),
            (
                "odd",
                (9000, 4096),
                NONE,
                (9000, 12_288),
                NONE,
                Some(Cause::Unknown),
            ),
        ];
        let mut expected = Tally::default();
        for (name, exact, flags, estimate, walk_flags, cause) in cases {
            add(&mut mft, root, name, file, flags, exact);
            add(&mut walk, root, name, file, walk_flags, estimate);
            if let Some(cause) = cause {
                expected.add(cause, difference(exact.1, estimate.1));
            }
        }
        // A folder the walker could not list, with an index.
        let locked = add(&mut mft, root, "locked", dir, NONE, (0, 4096));
        add(&mut mft, locked, "secret", file, NONE, (9000, 12_288));
        add(
            &mut walk,
            root,
            "locked",
            dir,
            NodeFlags::UNREADABLE,
            (0, 0),
        );
        expected.add(Cause::DirectoryIndex, 4096);
        expected.add(Cause::AccessDenied, 12_288);
        // Entries only one side has.
        add(&mut mft, root, "new", file, NONE, (1, 4096));
        add(&mut walk, root, "old", file, NONE, (1, 8192));
        expected.add(Cause::OnlyInMft, 4096);
        expected.add(Cause::OnlyInWalk, -8192);
        let orphans = add(&mut mft, root, "Orphaned items", dir, NONE, (0, 0));
        add(&mut mft, orphans, "lost", file, NONE, (1, 4096));
        expected.add(Cause::Orphans, 4096);

        let comparison = compare(&mft, &walk, 4096);
        assert_eq!(comparison.total.bytes, expected.bytes);
        assert_eq!(comparison.total.entries, expected.entries);
        assert_eq!(comparison.total.net(), comparison.expected);
        let folders: Vec<NodeId> = comparison.folders.iter().map(|f| f.folder).collect();
        assert_eq!(folders, [root, locked]);
        assert_eq!(
            comparison.folders[1].main,
            (Cause::AccessDenied, 12_288),
            "{comparison:?}"
        );
    }

    #[test]
    fn an_entry_that_changed_its_kind_still_adds_up() {
        let mut mft = Tree::new(&names::wide(r"C:\"));
        let mut walk = mft.clone();
        let root = mft.root();
        add(&mut mft, root, "x", NodeKind::Dir, NONE, (0, 4096));
        add(&mut walk, root, "x", NodeKind::File, NONE, (1, 8192));
        let comparison = compare(&mft, &walk, 4096);
        assert_eq!(comparison.expected, -4096);
        assert_eq!(comparison.total.net(), comparison.expected);
    }

    #[test]
    fn formats_signed_sizes() {
        assert_eq!(signed(1536), "+1.5 KiB");
        assert_eq!(signed(-1536), "-1.5 KiB");
        assert_eq!(signed(0), "0 B");
    }
}
