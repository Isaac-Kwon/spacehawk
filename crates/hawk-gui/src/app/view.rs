//! What the views show, computed from the state for one row, tooltip or line at a time.
//! Every function takes time in proportion to what it returns, never to the tree.

use hawk_actions::{NotAttempted, Outcome, PathProblem, Protected, Refusal};
use hawk_model::hints::{HintGroup, HintKind};
use hawk_model::{ExtensionStat, NodeFlags, NodeId, NodeKind, Tree};
use hawk_scan::reconcile::{Certainty, Line, LineKind, Reconciliation};

use super::i18n::{self, Lang, Text, fill, t};
use super::rows::{Sort, SortKey, share_of_parent};
use super::settings::Column;
use super::state::{Accuracy, AppState, Notice, PartSummary, ScanKind, ScanPhase};

/// The texts of one entry, for the folder tree and the list of large files.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EntryCells {
    /// The name; for the root the whole path.
    pub(crate) name: String,
    /// Whether it is a folder.
    pub(crate) is_folder: bool,
    /// What is special about the entry, to be shown as icons with these words as tooltip.
    pub(crate) marks: Vec<Text>,
    /// The share of the parent folder from 0 to 1, for the bar.
    pub(crate) share: f64,
    /// The share as text.
    pub(crate) percent: String,
    /// Size on disk.
    pub(crate) allocated: String,
    /// Logical size.
    pub(crate) logical: String,
    /// Number of files; empty for a file.
    pub(crate) files: String,
    /// Modification time.
    pub(crate) modified: String,
    /// One sentence for a screen reader.
    pub(crate) accessible: String,
}

/// The texts of an entry.
pub(crate) fn entry_cells(lang: Lang, tree: &Tree, id: NodeId) -> EntryCells {
    let name = if tree.is_joined() && id == tree.root() {
        t(lang, Text::Computer).to_string()
    } else {
        tree.name_lossy(id)
    };
    let is_folder = tree.kind(id) == NodeKind::Dir;
    let share = share_of_parent(tree, id);
    let percent = i18n::percent(share);
    let allocated = i18n::size(tree.total_allocated(id));
    let files = if is_folder {
        i18n::count(tree.file_count(id))
    } else {
        String::new()
    };
    let marks = i18n::marks(tree.flags(id));
    let mut accessible = if is_folder {
        fill(
            lang,
            Text::AccessibleFolder,
            &[&name, &allocated, &percent, &files],
        )
    } else {
        fill(lang, Text::AccessibleRow, &[&name, &allocated, &percent])
    };
    for &mark in &marks {
        accessible.push_str(", ");
        accessible.push_str(t(lang, mark));
    }
    EntryCells {
        is_folder,
        marks,
        share,
        percent,
        allocated,
        logical: i18n::size(tree.total_logical(id)),
        files,
        modified: i18n::date(tree.modified(id)),
        accessible,
        name,
    }
}

/// The texts of one extension, or of one kind of files.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExtensionCells {
    /// The extension with its dot, or words for files without one.
    pub(crate) name: String,
    /// The share of all files from 0 to 1, for the bar.
    pub(crate) share: f64,
    /// The share as text.
    pub(crate) percent: String,
    /// Size on disk.
    pub(crate) allocated: String,
    /// Logical size.
    pub(crate) logical: String,
    /// Number of files.
    pub(crate) files: String,
    /// One sentence for a screen reader.
    pub(crate) accessible: String,
}

/// The texts of an extension. `whole` is the allocated size of the whole tree.
pub(crate) fn extension_cells(lang: Lang, stat: &ExtensionStat, whole: u64) -> ExtensionCells {
    let name = extension_name(lang, &stat.extension);
    let sizes = (stat.allocated, stat.logical, stat.files);
    size_cells(lang, Text::AccessibleExtension, name, sizes, whole)
}

/// The texts of a group of files with this allocated size, logical size and number of files.
pub(crate) fn size_cells(
    lang: Lang,
    sentence: Text,
    name: String,
    (allocated, logical, files): (u64, u64, u64),
    whole: u64,
) -> ExtensionCells {
    let share = if whole == 0 {
        0.0
    } else {
        (allocated as f64 / whole as f64).min(1.0)
    };
    let percent = i18n::percent(share);
    let allocated = i18n::size(allocated);
    let files = i18n::count(files);
    ExtensionCells {
        accessible: fill(lang, sentence, &[&name, &allocated, &percent, &files]),
        name,
        share,
        percent,
        allocated,
        logical: i18n::size(logical),
        files,
    }
}

/// An extension as it is shown.
pub(crate) fn extension_name(lang: Lang, extension: &str) -> String {
    if extension.is_empty() {
        t(lang, Text::NoExtension).to_string()
    } else {
        format!(".{extension}")
    }
}

/// The name of a column.
pub(crate) fn column_title(lang: Lang, column: Column) -> &'static str {
    t(
        lang,
        match column {
            Column::Name => Text::ColumnName,
            Column::Percent => Text::ColumnPercent,
            Column::Allocated => Text::ColumnAllocated,
            Column::Logical => Text::ColumnLogical,
            Column::Files => Text::ColumnFiles,
            Column::Modified => Text::ColumnModified,
        },
    )
}

/// The header of a column for a screen reader, with the order if the rows have it.
pub(crate) fn accessible_header(lang: Lang, column: Column, sort: Sort) -> String {
    let title = column_title(lang, column);
    // The share has no order of its own, so only the size says it.
    if column == Column::Percent || column.sort_key() != sort.key {
        return title.to_string();
    }
    let order = if sort.descending {
        Text::SortedDescending
    } else {
        Text::SortedAscending
    };
    format!("{title}, {}", t(lang, order))
}

/// The marks of an entry in one line, or `None` if it has none.
pub(crate) fn marks_text(lang: Lang, flags: NodeFlags) -> Option<String> {
    let marks = i18n::marks(flags);
    let words: Vec<&str> = marks.into_iter().map(|mark| t(lang, mark)).collect();
    (!words.is_empty()).then(|| words.join(", "))
}

/// The marks of an entry as signs, for the narrow space after its name; the words are in
/// the tooltip and in the description for screen readers.
pub(crate) fn marks_signs(flags: NodeFlags) -> Option<String> {
    let signs: String = i18n::marks(flags)
        .into_iter()
        .map(|mark| match mark {
            Text::MarkUnreadable => '\u{26A0}',
            Text::MarkLink => '\u{2197}',
            Text::MarkOnlineOnly => '\u{2601}',
            Text::MarkSparse => '\u{25CC}',
            // Compressed; there is no other mark.
            _ => '\u{25BC}',
        })
        .collect();
    (!signs.is_empty()).then_some(signs)
}

/// The facts about the selected entry for the bottom bar, also those whose columns did not
/// fit in the lists.
pub(crate) fn selection_text(state: &AppState) -> Option<String> {
    let lang = state.lang;
    let tree = state.tree.as_ref()?;
    let id = state.selected?;
    let estimated = tree.flags(id).contains(NodeFlags::ESTIMATED)
        || matches!(
            state.accuracy(),
            Some(Accuracy::Estimated | Accuracy::Mixed)
        );
    let mut allocated = i18n::size(tree.total_allocated(id));
    if estimated {
        allocated = format!(
            "{allocated} ({})",
            t(lang, Text::EstimatedValue).to_lowercase()
        );
    }
    let mut facts = vec![
        (Text::ColumnAllocated, allocated),
        (Text::ColumnLogical, i18n::size(tree.total_logical(id))),
    ];
    if tree.kind(id) == NodeKind::Dir {
        facts.push((Text::ColumnFiles, i18n::count(tree.file_count(id))));
    }
    let modified = i18n::date(tree.modified(id));
    if !modified.is_empty() {
        facts.push((Text::ColumnModified, modified));
    }
    let facts: Vec<String> = facts
        .into_iter()
        .map(|(name, value)| format!("{}: {value}", t(lang, name)))
        .collect();
    Some(facts.join(" · "))
}

/// The line about the scan: what is running, or how the results came about.
pub(crate) fn status_text(state: &AppState) -> String {
    let lang = state.lang;
    if let Some(deleting) = &state.deleting {
        let text = match deleting.how {
            hawk_actions::How::Recycle => Text::Recycling,
            hawk_actions::How::Permanent => Text::Deleting,
        };
        let (done, total) = (deleting.done.to_string(), deleting.total.to_string());
        return fill(lang, text, &[&done, &total]);
    }
    if state.exporting {
        return t(lang, Text::ExportRunning).to_string();
    }
    match &state.scan {
        ScanPhase::Idle => t(lang, Text::Welcome).to_string(),
        ScanPhase::Checking => t(lang, Text::CheckingAccess).to_string(),
        ScanPhase::Running {
            cancelling: true, ..
        } => t(lang, Text::Cancelling).to_string(),
        ScanPhase::Running { kind, progress, .. } => {
            if let ScanKind::Subtree(id) = kind {
                let name = state.tree.as_ref().map(|tree| tree.name_lossy(*id));
                return fill(lang, Text::RefreshingFolder, &[&name.unwrap_or_default()]);
            }
            let files = i18n::count(progress.files);
            let size = i18n::size(progress.allocated);
            let text = match progress.fraction() {
                Some(fraction) => {
                    let percent = i18n::percent(fraction);
                    fill(lang, Text::ScanningPercent, &[&percent, &files, &size])
                }
                None => {
                    let folders = i18n::count(progress.dirs);
                    fill(lang, Text::Scanning, &[&files, &folders, &size])
                }
            };
            let (part, parts) = progress.part;
            match state.target_drives().get(part) {
                Some(drive) if parts > 1 => {
                    let (number, parts) = ((part + 1).to_string(), parts.to_string());
                    let drive = drive.to_string();
                    let part = fill(lang, Text::ScanningPart, &[&number, &parts, &drive]);
                    format!("{part} - {text}")
                }
                _ => text,
            }
        }
        ScanPhase::Finished => {
            let elapsed: f64 = state
                .parts
                .iter()
                .map(|part| part.elapsed.as_secs_f64())
                .sum();
            let mut words = vec![fill(lang, Text::ScanDone, &[&format!("{elapsed:.1}")])];
            words.extend(
                state
                    .accuracy()
                    .map(|accuracy| t(lang, accuracy_text(accuracy)).to_string()),
            );
            let skipped = state.skipped().count();
            if skipped > 0 {
                let skipped = i18n::count(u64::try_from(skipped).unwrap_or(u64::MAX));
                words.push(fill(lang, Text::SkippedFolders, &[&skipped]));
            }
            let unread: u64 = state.parts.iter().map(|part| part.entry_errors).sum();
            if unread > 0 {
                words.push(fill(lang, Text::UnreadEntries, &[&i18n::count(unread)]));
            }
            words.join(" · ")
        }
        ScanPhase::Cancelled => t(lang, Text::ScanCancelled).to_string(),
        ScanPhase::Failed(failure) => with_detail(t(lang, failure.text), &failure.detail),
    }
}

/// How exact the sizes are, in words.
pub(crate) fn accuracy_text(accuracy: Accuracy) -> Text {
    match accuracy {
        Accuracy::Exact => Text::ExactSizes,
        Accuracy::Estimated => Text::EstimatedSizes,
        Accuracy::Mixed => Text::MixedSizes,
    }
}

/// A notice with its values and technical reason.
pub(crate) fn notice_text(lang: Lang, notice: &Notice) -> String {
    let values: Vec<&str> = notice.values.iter().map(String::as_str).collect();
    with_detail(&fill(lang, notice.text, &values), &notice.detail)
}

/// A text followed by a technical reason, if there is one.
pub(crate) fn with_detail(text: &str, detail: &str) -> String {
    if detail.is_empty() {
        text.to_string()
    } else {
        format!("{text}\n{detail}")
    }
}

/// One line of the breakdown of the used space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsageLine {
    /// What it is about.
    pub(crate) title: &'static str,
    /// Its size, or that it is unidentified; never an unknown value as 0.
    pub(crate) size: String,
    /// Measured, estimated or unidentified.
    pub(crate) certainty: &'static str,
    /// Technical explanation, in English.
    pub(crate) note: String,
}

/// The breakdown of the used space of one drive, for the tab.
pub(crate) fn usage_lines(lang: Lang, drive: &Reconciliation) -> Vec<UsageLine> {
    let total = |title, bytes| UsageLine {
        title: t(lang, title),
        size: i18n::size(bytes),
        certainty: t(lang, Text::Measured),
        note: String::new(),
    };
    let mut lines = vec![
        total(Text::Capacity, drive.capacity),
        total(Text::FreeSpace, drive.free),
        total(Text::UsedSpace, drive.used),
    ];
    lines.extend(drive.lines.iter().map(|line| usage_line(lang, drive, line)));
    lines
}

fn usage_line(lang: Lang, drive: &Reconciliation, line: &Line) -> UsageLine {
    let title = match line.kind {
        LineKind::ScannedFiles => Text::LineScannedFiles,
        LineKind::NtfsMetadata => Text::LineNtfsMetadata,
        LineKind::AccessDenied => Text::LineAccessDenied,
        LineKind::ShadowCopies => Text::LineShadowCopies,
        LineKind::Other => Text::Unexplained,
    };
    let certainty = match line.certainty {
        Certainty::Measured => Text::Measured,
        Certainty::Estimated => Text::EstimatedValue,
        Certainty::Unidentified => Text::Unidentified,
    };
    let size = match (line.kind, line.bytes) {
        // The remainder can be negative, which `bytes` cannot express.
        (LineKind::Other, _) => i18n::signed_size(drive.unexplained),
        (_, Some(bytes)) => i18n::size(bytes),
        (_, None) => t(lang, Text::Unidentified).to_string(),
    };
    UsageLine {
        title: t(lang, title),
        size,
        certainty: t(lang, certainty),
        note: line.note.clone(),
    }
}

/// The breakdown in one line for the bottom bar: used = scanned + the rest.
pub(crate) fn usage_summary(lang: Lang, part: &PartSummary) -> Option<String> {
    match part.reconciliation.as_ref()? {
        Ok(drive) => {
            let scanned = drive
                .line(LineKind::ScannedFiles)
                .and_then(|line| line.bytes)
                .unwrap_or(0);
            let rest = i128::from(drive.used) - i128::from(scanned);
            let rest = i64::try_from(rest).unwrap_or(if rest < 0 { i64::MIN } else { i64::MAX });
            Some(fill(
                lang,
                Text::ReconcileSummary,
                &[
                    &i18n::size(drive.used),
                    &i18n::size(scanned),
                    &i18n::signed_size(rest),
                ],
            ))
        }
        Err(_) => Some(t(lang, Text::ReconcileFailed).to_string()),
    }
}

/// The name and the explanation of a kind of cleanup hint.
pub(crate) fn hint_texts(kind: HintKind) -> (Text, Text) {
    match kind {
        HintKind::VirtualDisk => (Text::HintVirtualDisk, Text::HintVirtualDiskHelp),
        HintKind::NodeModules => (Text::HintNodeModules, Text::HintNodeModulesHelp),
        HintKind::RustTarget => (Text::HintRustTarget, Text::HintRustTargetHelp),
        HintKind::PackageCache => (Text::HintPackageCache, Text::HintPackageCacheHelp),
        HintKind::RecycleBin => (Text::HintRecycleBin, Text::HintRecycleBinHelp),
        HintKind::InstallerLeftover => (Text::HintInstaller, Text::HintInstallerHelp),
        HintKind::OldWindows => (Text::HintOldWindows, Text::HintOldWindowsHelp),
        HintKind::MemoryDump => (Text::HintMemoryDump, Text::HintMemoryDumpHelp),
        HintKind::BrowserCache => (Text::HintBrowserCache, Text::HintBrowserCacheHelp),
        HintKind::ShaderCache => (Text::HintShaderCache, Text::HintShaderCacheHelp),
        HintKind::PhoneBackup => (Text::HintPhoneBackup, Text::HintPhoneBackupHelp),
        HintKind::Hibernation => (Text::HintHibernation, Text::HintHibernationHelp),
    }
}

/// Count and size of a group of hints.
pub(crate) fn hint_summary(lang: Lang, group: &HintGroup) -> String {
    let count = i18n::count(u64::try_from(group.nodes.len()).unwrap_or(u64::MAX));
    fill(
        lang,
        Text::HintSummary,
        &[&count, &i18n::size(group.allocated)],
    )
}

/// Why an item is not deleted.
pub(crate) fn refusal_text(lang: Lang, refusal: &Refusal) -> String {
    let (text, detail) = match refusal {
        Refusal::Protected(Protected::DriveRoot) => (Text::RefusedDriveRoot, ""),
        Refusal::Protected(Protected::System) | Refusal::SystemFile => (Text::RefusedSystem, ""),
        Refusal::Protected(Protected::Profile) => (Text::RefusedProfile, ""),
        Refusal::Protected(Protected::UnknownSystem) => (Text::RefusedUnknownSystem, ""),
        Refusal::Path(PathProblem::Network) => (Text::RefusedNetwork, ""),
        Refusal::Path(PathProblem::TooLong) | Refusal::TooLongForBin => (Text::RefusedTooLong, ""),
        Refusal::Path(_) | Refusal::Alias => (Text::RefusedBadPath, ""),
        Refusal::Link | Refusal::Reparse => (Text::RefusedLink, ""),
        Refusal::ContainsLink => (Text::RefusedContainsLink, ""),
        Refusal::LinkAbove => (Text::RefusedLinkAbove, ""),
        Refusal::OnlineOnly => (Text::RefusedOnlineOnly, ""),
        Refusal::AppData => (Text::RefusedAppData, ""),
        Refusal::InsideAnother => (Text::RefusedDuplicate, ""),
        Refusal::UnknownTimes | Refusal::UnknownContents => (Text::RefusedUnknown, ""),
        Refusal::Missing => (Text::RefusedMissing, ""),
        Refusal::Changed(_) => (Text::RefusedChanged, ""),
        Refusal::Unreadable(error) => (Text::RefusedOther, error.as_str()),
        Refusal::NotRecyclable => (Text::RefusedNoRecycleBin, ""),
        Refusal::ProbeFailed(error) => (Text::RefusedNoRecycleBin, error.as_str()),
        Refusal::BinTooSmall { .. } => (Text::RefusedBinTooSmall, ""),
        Refusal::NoRoomToTest { .. } => (Text::RefusedNoRoom, ""),
    };
    with_detail(t(lang, text), detail)
}

/// What the results of a deletion come down to. A possible loss counts more than anything.
pub(crate) fn results_text(outcomes: &[Outcome]) -> Text {
    let lost = |outcome: &Outcome| matches!(outcome, Outcome::RecycledUnverified { .. });
    if outcomes.iter().any(lost) {
        Text::DeleteSomeLost
    } else {
        Text::DeleteSomeFailed
    }
}

/// The path of an item and what happened to it.
pub(crate) fn outcome_texts(lang: Lang, outcome: &Outcome) -> (String, String) {
    let text = match outcome {
        Outcome::Recycled { .. } => t(lang, Text::OutcomeRecycled).to_string(),
        Outcome::RecycledUnverified { .. } => t(lang, Text::OutcomeNotRecycled).to_string(),
        Outcome::Deleted { .. } => t(lang, Text::OutcomeDeleted).to_string(),
        Outcome::Refused { reason, .. } => refusal_text(lang, reason),
        Outcome::Failed { error, .. } => with_detail(t(lang, Text::OutcomeFailed), error),
        Outcome::Partial { error, .. } => with_detail(t(lang, Text::OutcomePartly), error),
        Outcome::NotAttempted { reason, .. } => t(
            lang,
            match reason {
                NotAttempted::Cancelled => Text::OutcomeCancelled,
                NotAttempted::StoppedAfterFailure => Text::OutcomeStopped,
            },
        )
        .to_string(),
    };
    (String::from_utf16_lossy(outcome.path()), text)
}

/// The column that shows the order of the rows.
pub(crate) fn sorted_column(sort: Sort) -> Column {
    match sort.key {
        SortKey::Allocated => Column::Allocated,
        SortKey::Logical => Column::Logical,
        SortKey::Files => Column::Files,
        SortKey::Name => Column::Name,
        SortKey::Modified => Column::Modified,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{find, sample};
    use super::*;

    #[test]
    fn a_lost_item_is_not_called_undeleted() {
        let path = vec![u16::from(b'x')];
        let failed = Outcome::Failed {
            path: path.clone(),
            error: String::new(),
        };
        let lost = Outcome::RecycledUnverified { path };
        assert_eq!(
            results_text(std::slice::from_ref(&failed)),
            Text::DeleteSomeFailed
        );
        assert_eq!(results_text(&[failed, lost]), Text::DeleteSomeLost);
    }

    #[test]
    fn every_kind_of_hint_has_its_own_texts() {
        let mut seen = Vec::new();
        for kind in HintKind::ALL {
            let (title, help) = hint_texts(kind);
            assert!(!seen.contains(&title) && !seen.contains(&help), "{kind}");
            seen.extend([title, help]);
        }
        for lang in [Lang::Ko, Lang::En] {
            let help = t(lang, hint_texts(HintKind::Hibernation).1);
            assert!(help.contains("powercfg /h off"));
        }
    }

    #[test]
    fn describes_entries() {
        let tree = sample(r"C:\");
        let cells = entry_cells(Lang::En, &tree, find(&tree, &["big"]));
        assert_eq!(
            (cells.name.as_str(), cells.files.as_str(), cells.is_folder),
            ("big", "2", true)
        );
        assert_eq!(cells.allocated, "1.0 KiB");
        assert_eq!(
            cells.accessible,
            "Folder big, 1.0 KiB on disk, 94.8% of its parent, 2 files"
        );
        let cells = entry_cells(Lang::Ko, &tree, find(&tree, &["note.txt"]));
        assert_eq!(cells.files, "");
        assert_eq!(
            cells.accessible,
            "note.txt, 디스크 할당 크기 10 B, 상위 폴더의 0.9%"
        );
    }

    #[test]
    fn describes_extensions() {
        let stat = ExtensionStat {
            extension: String::new(),
            files: 1234,
            logical: 1,
            allocated: 512,
        };
        let cells = extension_cells(Lang::En, &stat, 1024);
        assert_eq!(cells.name, "(no extension)");
        assert_eq!(
            (cells.percent.as_str(), cells.files.as_str()),
            ("50.0%", "1,234")
        );
        assert_eq!(extension_cells(Lang::En, &stat, 0).share, 0.0);
        assert_eq!(extension_name(Lang::Ko, "txt"), ".txt");
    }

    #[test]
    fn unknown_and_negative_sizes_are_never_shown_as_zero() {
        let line = |kind, bytes, certainty| Line {
            kind,
            bytes,
            certainty,
            counted: true,
            note: String::new(),
        };
        let drive = Reconciliation {
            capacity: 10 << 30,
            free: 4 << 30,
            used: 6 << 30,
            lines: vec![
                line(LineKind::ScannedFiles, Some(7 << 30), Certainty::Estimated),
                line(LineKind::ShadowCopies, None, Certainty::Unidentified),
                line(LineKind::Other, None, Certainty::Unidentified),
            ],
            unexplained: -(1 << 30),
            denied_folders: 0,
        };
        let sizes: Vec<String> = usage_lines(Lang::En, &drive)
            .into_iter()
            .map(|line| line.size)
            .collect();
        assert_eq!(
            sizes,
            [
                "10.0 GiB",
                "4.0 GiB",
                "6.0 GiB",
                "7.0 GiB",
                "Unidentified",
                "-1.0 GiB"
            ]
        );
    }

    #[test]
    fn every_mark_has_a_sign_of_its_own() {
        assert_eq!(marks_signs(NodeFlags::ESTIMATED), None);
        let all = [
            NodeFlags::UNREADABLE,
            NodeFlags::LINK,
            NodeFlags::ONLINE_ONLY,
            NodeFlags::SPARSE,
            NodeFlags::COMPRESSED,
        ];
        let signs: Vec<_> = all.into_iter().filter_map(marks_signs).collect();
        let distinct: std::collections::HashSet<_> = signs.iter().collect();
        assert_eq!((signs.len(), distinct.len()), (5, 5));
        let both = marks_signs(NodeFlags::ONLINE_ONLY.union(NodeFlags::SPARSE));
        assert_eq!(both.as_deref(), Some("\u{2601}\u{25CC}"));
    }

    #[test]
    fn headers_name_their_order() {
        let sort = Sort::default();
        assert_eq!(
            accessible_header(Lang::En, Column::Allocated, sort),
            "Size on disk, sorted descending"
        );
        assert_eq!(
            accessible_header(Lang::En, Column::Percent, sort),
            "Percent"
        );
        assert_eq!(accessible_header(Lang::En, Column::Name, sort), "Name");
        for column in [Column::Name, Column::Files, Column::Modified] {
            assert_eq!(sorted_column(Sort::by(column.sort_key())), column);
        }
    }
}
