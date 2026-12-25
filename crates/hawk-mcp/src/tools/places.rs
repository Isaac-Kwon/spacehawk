//! Drives and the state of scans.

use std::path::{Path, PathBuf};

use hawk_model::format::human_bytes;
use hawk_model::json::Json;
use hawk_platform::drives::{DriveInfo, DriveState};
use hawk_scan::ScanResult;

use super::output::{Fields, Room, clean, percent};
use crate::scans::{Counters, State, View};

/// How many folders that could not be read are listed.
const SKIPPED_LISTED: usize = 20;
/// How many entries of the scanned folder the summary has.
const TOP_LISTED: usize = 10;

pub(super) fn drives(
    drives: &[DriveInfo],
    allowed: &[PathBuf],
    permits: &dyn Fn(&Path) -> bool,
) -> Json {
    let rows: Vec<Json> = drives
        .iter()
        .map(|drive| {
            let state = match drive.state {
                DriveState::Ready => "ready",
                DriveState::NotReady => "not_ready",
                DriveState::NotResponding => "not_responding",
            };
            let used = drive
                .capacity
                .zip(drive.free)
                .and_then(|(capacity, free)| capacity.checked_sub(free));
            Fields::default()
                .with("path", drive.letter.root().display().to_string())
                .with("state", state)
                .with("file_system", drive.file_system.as_deref().map(clean))
                .with("capacity_bytes", drive.capacity)
                .with("used_bytes", used)
                .with("free_bytes", drive.free)
                .with("capacity_human", drive.capacity.map(human_bytes))
                .with("used_human", used.map(human_bytes))
                .with("free_human", drive.free.map(human_bytes))
                // Asking about the root of a drive that hangs could hang as well.
                .with(
                    "scan_allowed",
                    drive.state == DriveState::Ready && permits(&drive.letter.root()),
                )
                .json()
        })
        .collect();
    let fields = Fields::default().with("drives", rows);
    if allowed.is_empty() {
        return fields.json();
    }
    let folders = allowed
        .iter()
        .map(|folder| clean(&folder.to_string_lossy()).into());
    fields
        .list(
            &mut Room::new(),
            "allowed_folders",
            folders,
            allowed.len() as u64,
        )
        .notes(vec![
            "The user has limited scans to the allowed folders and what is in them.".to_string(),
        ])
        .json()
}

/// What to report about a running scan: steps done, all steps, and a sentence.
pub(super) fn progress(view: &View) -> Option<(u64, Option<u64>, String)> {
    let State::Running(counters) = &view.state else {
        return None;
    };
    let found = counters.files.saturating_add(counters.folders);
    let (done, total) = counters
        .steps
        .map_or((found, None), |(done, total)| (done, Some(total)));
    let message = format!(
        "{} files and {} folders, {}",
        counters.files,
        counters.folders,
        human_bytes(counters.allocated)
    );
    Some((done, total, message))
}

fn describe(view: &View, state: &str) -> Fields {
    let tenths = view.elapsed.as_millis() / 100;
    Fields::default()
        .with("scan_id", view.id.as_str())
        .with("path", clean(&view.path))
        .with("state", state)
        .with("elapsed_seconds", tenths as f64 / 10.0)
}

/// The state of a scan, with a summary if it is finished. A failed scan is an error.
pub(super) fn scan(view: &View) -> Result<Json, String> {
    match &view.state {
        State::Running(counters) => Ok(running(describe(view, "running"), counters)),
        State::Done(result) => Ok(summary(describe(view, "done"), result)),
        State::Failed(reason) => Err(format!("the scan failed: {}", clean(reason))),
        State::Cancelled => Ok(describe(view, "cancelled")
            .with("hint", "There is no result. Call scan to start again.")
            .json()),
    }
}

fn running(fields: Fields, counters: &Counters) -> Json {
    let mut fields = fields
        .with("files_so_far", counters.files)
        .with("folders_so_far", counters.folders)
        .size("allocated_so_far", counters.allocated)
        .with("skipped_so_far", counters.skipped);
    if let Some((done, total)) = counters.steps {
        fields = fields.with("percent_done", percent(done.min(total), total));
    }
    fields
        .with(
            "hint",
            "The scan goes on. Call scan_status with this scan_id until the state is \"done\".",
        )
        .json()
}

fn summary(fields: Fields, result: &ScanResult) -> Json {
    let tree = &result.tree;
    let root = tree.root();
    let stats = &result.stats;
    let is_mft = result.ntfs.is_some();
    let mut fields = fields
        .with("scanner", if is_mft { "MFT" } else { "directory walker" })
        .with("estimated", result.estimated);

    let mut notes = Vec::new();
    if result.estimated {
        notes.push(
            "Sizes are estimates: they are rounded up to whole clusters, and a file with \
             several hard links is counted at each of its names. Scanning a whole local NTFS \
             drive with administrator rights gives exact sizes."
                .to_string(),
        );
    }
    if let Some(reason) = &result.fallback {
        fields = fields.with("mft_not_used", clean(reason));
    }
    if stats.entry_errors > 0 {
        notes.push(format!(
            "{} single entries could not be read and are missing.",
            stats.entry_errors
        ));
    }
    if !result.skipped.is_empty() {
        notes.push(
            "What is in the skipped folders is not in the totals. Administrator rights often \
             make them readable."
                .to_string(),
        );
    }

    let mut room = Room::new();
    let top = tree.children_by_allocated(root);
    let rows = top.iter().take(TOP_LISTED).map(|&id| {
        Fields::default()
            .with("name", clean(&tree.name_lossy(id)))
            .node(tree, id)
            .json()
    });
    let largest = Fields::default()
        .list(&mut room, "entries", rows, top.len() as u64)
        .json();
    let skipped = result.skipped.iter().take(SKIPPED_LISTED).map(|skipped| {
        Fields::default()
            .with("path", clean(&skipped.path.to_string_lossy()))
            .with("reason", clean(&skipped.reason))
            .json()
    });
    let total = result.skipped.len();
    let skipped = Fields::default()
        .list(&mut room, "first", skipped, total as u64)
        .json();

    fields
        .size("allocated", tree.total_allocated(root))
        .size("logical", tree.total_logical(root))
        .with("files", stats.files)
        .with("folders", stats.dirs)
        .with("links", stats.links)
        .with("online_only", stats.online_only)
        .with("largest", largest)
        .with("skipped_folders", total)
        .with("skipped", skipped)
        .notes(notes)
        .json()
}

pub(super) fn closed(view: &View) -> Json {
    // A scan that hangs in a slow drive needs longer to stop than a call waits.
    let stopping = matches!(view.state, State::Running(_));
    Fields::default()
        .with("scan_id", view.id.as_str())
        .with("path", clean(&view.path))
        .with("closed", !stopping)
        .with(
            "note",
            if stopping {
                "The scan was told to stop and will end by itself. It will have no result."
            } else {
                "The scan was stopped if it was still running, and its result is gone from \
                 memory. Nothing on the disk changed."
            },
        )
        .json()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use hawk_model::{Tree, names};
    use hawk_platform::DriveLetter;
    use hawk_scan::Skipped;

    use super::super::testing::{count, file, result};
    use super::*;

    fn view(state: State) -> View {
        View {
            id: "s1".to_string(),
            path: "C:\\".to_string(),
            elapsed: Duration::from_millis(1290),
            started: 1,
            state,
        }
    }

    #[test]
    fn a_running_scan_gives_counters_and_a_hint() {
        let mut counters = Counters {
            files: 3,
            folders: 2,
            allocated: 4096,
            skipped: 1,
            steps: None,
        };
        let running = view(State::Running(counters));
        assert_eq!(
            progress(&running),
            Some((5, None, "3 files and 2 folders, 4.0 KiB".to_string()))
        );
        let json = scan(&running).expect("running");
        assert_eq!(json.get("state"), Some(&"running".into()));
        assert_eq!(json.get("elapsed_seconds"), Some(&1.2.into()));
        assert_eq!(json.get("percent_done"), None);
        assert!(json.to_string().contains("scan_status"));

        counters.steps = Some((1, 4));
        let running = view(State::Running(counters));
        assert_eq!(progress(&running).map(|p| (p.0, p.1)), Some((1, Some(4))));
        let json = scan(&running).expect("running");
        assert_eq!(json.get("percent_done"), Some(&25.0.into()));
    }

    #[test]
    fn a_finished_scan_gives_a_summary_with_its_limits() {
        let mut tree = Tree::new(&names::wide("C:\\"));
        for number in 0..12 {
            let root = tree.root();
            file(
                &mut tree,
                root,
                &format!("f{number}\n"),
                4096 * (number + 1),
            );
        }
        let mut result = result(tree);
        result.fallback = Some("access denied".to_string());
        result.skipped = (0..25)
            .map(|number| Skipped {
                path: PathBuf::from(format!("C:\\s{number}")),
                reason: "denied".to_string(),
                access_denied: true,
            })
            .collect();
        let done = view(State::Done(Arc::new(result)));
        assert_eq!(progress(&done), None);
        let json = scan(&done).expect("done");
        assert_eq!(json.get("scanner"), Some(&"directory walker".into()));
        assert_eq!(json.get("estimated"), Some(&true.into()));
        assert_eq!(json.get("mft_not_used"), Some(&"access denied".into()));
        assert_eq!(json.get("allocated_human"), Some(&"312.0 KiB".into()));
        let largest = json.get("largest").expect("largest");
        assert_eq!(count(largest, "entries"), 10);
        assert_eq!(largest.get("omitted"), Some(&2u64.into()));
        assert!(largest.to_string().contains("\"f11\u{FFFD}\""));
        let skipped = json.get("skipped").expect("skipped");
        assert_eq!(count(skipped, "first"), 20);
        assert_eq!(json.get("skipped_folders"), Some(&25u64.into()));
        assert_eq!(skipped.get("omitted"), Some(&5u64.into()));
    }

    #[test]
    fn failed_and_cancelled_scans_are_told_apart() {
        let failed = scan(&view(State::Failed("no\nway".to_string())));
        assert_eq!(failed, Err("the scan failed: no\u{FFFD}way".to_string()));
        let json = scan(&view(State::Cancelled)).expect("cancelled");
        assert_eq!(json.get("state"), Some(&"cancelled".into()));
        assert_eq!(
            closed(&view(State::Cancelled)).get("closed"),
            Some(&true.into())
        );
    }

    #[test]
    fn drives_say_whether_they_may_be_scanned() {
        let drive = |text, state, free| DriveInfo {
            letter: DriveLetter::parse(text).expect("a letter"),
            state,
            capacity: Some(4096),
            free,
            file_system: Some("NTFS".to_string()),
        };
        let all = [
            drive("C:", DriveState::Ready, Some(1024)),
            drive("D:", DriveState::Ready, None),
            drive("E:", DriveState::NotResponding, Some(8192)),
        ];
        let permits = |path: &Path| path != Path::new("D:\\");
        let json = drives(&all, &[], &permits);
        assert_eq!(json.get("allowed_folders"), None);
        let Some(Json::Array(rows)) = json.get("drives") else {
            panic!("no drives");
        };
        let column = |key| -> Vec<&Json> { rows.iter().filter_map(|r| r.get(key)).collect() };
        assert_eq!(
            column("used_bytes"),
            [&3072u64.into(), &Json::Null, &Json::Null]
        );
        assert_eq!(
            column("scan_allowed"),
            [&Json::Bool(true), &Json::Bool(false), &Json::Bool(false)]
        );
        let json = drives(&[], &[PathBuf::from("C:\\data")], &permits);
        assert_eq!(count(&json, "allowed_folders"), 1);
    }
}
