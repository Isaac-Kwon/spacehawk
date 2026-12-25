//! The hidden test mode for CI:
//! `spacehawk --smoke <dir> --report <path> [--auto-exit-ms <n>]`.
//!
//! It scans the folder, goes through the views by itself, writes a report of `key: value`
//! lines with a `RESULT` line, and exits with 0 (PASS), 1 (FAIL) or 2 (usage). It cannot
//! delete anything: [`Smoke::permits`] lets only effects through that read, also when
//! somebody clicks in the window meanwhile.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use hawk_actions::How;
use hawk_model::NodeId;

use super::list::ROWS_BUILT;
use crate::app::i18n::Lang;
use crate::app::input::ScanTarget;
use crate::app::rows::{Key, SortKey};
use crate::app::state::{
    Action, AppState, Dialog, Effect, FilterField, Origin, ScanPhase, SimpleDialog, Tab,
};
use crate::app::view::status_text;

pub(crate) const TICK: Duration = Duration::from_millis(200);
/// How long each step stays on screen, so that a screenshot catches it.
const HOLD: Duration = Duration::from_millis(1300);
/// How long a step may take. The scan has only the deadline of the whole run.
const PATIENCE: Duration = Duration::from_secs(15);
const DEFAULT_LIMIT: Duration = Duration::from_secs(120);

/// The command line of the test mode.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Options {
    pub(crate) folder: PathBuf,
    report: PathBuf,
    limit: Duration,
}

impl Options {
    /// `Ok(None)` without arguments: the normal start.
    pub(crate) fn parse(
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<Option<Self>, String> {
        let mut arguments = arguments.into_iter().peekable();
        if arguments.peek().is_none() {
            return Ok(None);
        }
        let (mut folder, mut report, mut limit) = (None, None, DEFAULT_LIMIT);
        while let Some(flag) = arguments.next() {
            let value = arguments
                .next()
                .ok_or_else(|| format!("{} needs a value", flag.display()))?;
            match flag.to_str() {
                Some("--smoke") => folder = Some(PathBuf::from(value)),
                Some("--report") => report = Some(PathBuf::from(value)),
                Some("--auto-exit-ms") => {
                    let number = value.to_str().and_then(|text| text.parse().ok());
                    let number = number.filter(|&number: &u64| number >= 1000);
                    let number = number.ok_or("--auto-exit-ms needs a number from 1000")?;
                    limit = Duration::from_millis(number);
                }
                _ => return Err(format!("unknown option {}", flag.display())),
            }
        }
        Ok(Some(Self {
            folder: folder.ok_or("--smoke <dir> is missing")?,
            report: report.ok_or("--report <path> is missing")?,
            limit,
        }))
    }
}

struct Run {
    options: Options,
    start: Instant,
}

// Global, because the deadline thread needs them even when the UI thread is stuck.
static RUN: OnceLock<Run> = OnceLock::new();
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static STEP: Mutex<&'static str> = Mutex::new("startup");
/// The result of the steps, once they are through.
static RESULT: Mutex<Option<Result<(), String>>> = Mutex::new(None);
/// The exit code, set once the report has been written.
static EXIT: Mutex<Option<i32>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn report(key: &str, value: impl std::fmt::Display) {
    // One line for each fact, whatever a file name contains.
    let value = value.to_string().replace(['\r', '\n'], " ");
    lock(&LINES).push(format!("{key}: {value}"));
}

/// Starts the clock and the thread that ends the program at the limit.
pub(crate) fn begin(options: &Options) {
    let run = RUN.get_or_init(|| Run {
        options: options.clone(),
        start: Instant::now(),
    });
    report("mode", "smoke");
    report("folder", options.folder.display());
    // Early enough that the process is gone at the limit.
    let limit = run.options.limit.mul_f64(0.95);
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        let step = *lock(&STEP);
        let reason = format!("timeout at step {step}");
        std::process::exit(finish(Some(reason)));
    });
}

/// Writes the report once and returns the exit code. `problem` is a failure outside of the
/// steps.
pub(crate) fn finish(problem: Option<String>) -> i32 {
    let mut exit = lock(&EXIT);
    if let Some(code) = *exit {
        return code;
    }
    let result = match problem {
        Some(problem) => Err(problem),
        None => lock(&RESULT)
            .take()
            .unwrap_or_else(|| Err("the window closed before the last step".to_string())),
    };
    report("rows_built", ROWS_BUILT.load(Ordering::Relaxed));
    let mut text = String::new();
    for line in lock(&LINES).iter() {
        _ = writeln!(text, "{line}");
    }
    let (mut code, verdict) = match result {
        Ok(()) => (0, "RESULT: PASS".to_string()),
        Err(reason) => {
            let reason = reason.replace(['\r', '\n'], " ");
            (1, format!("RESULT: FAIL {reason}"))
        }
    };
    _ = writeln!(text, "{verdict}");
    // Usually nobody listens: this is a program without a console.
    _ = std::io::stdout().write_all(text.as_bytes());
    if let Some(run) = RUN.get()
        && let Err(error) = write_report(&run.options.report, &text)
    {
        _ = writeln!(std::io::stderr(), "cannot write the report: {error}");
        code = 1;
    }
    *exit = Some(code);
    code
}

fn write_report(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Scan,
    Expand,
    Keys,
    SelectFile,
    LargeFiles,
    Filter,
    Hints,
    Usage,
    Highlight,
    ZoomIn,
    ZoomReset,
    SortByName,
    SortBySize,
    Korean,
    Dialog,
    DeleteIsRefused,
}

const STEPS: [(Step, &str); 16] = [
    (Step::Scan, "scan"),
    (Step::Expand, "expand"),
    (Step::Keys, "keys"),
    (Step::SelectFile, "select_file"),
    (Step::LargeFiles, "large_files"),
    (Step::Filter, "filter"),
    (Step::Hints, "hints"),
    (Step::Usage, "usage"),
    (Step::Highlight, "highlight"),
    (Step::ZoomIn, "zoom_in"),
    (Step::ZoomReset, "zoom_reset"),
    (Step::SortByName, "sort_by_name"),
    (Step::SortBySize, "sort_by_size"),
    (Step::Korean, "korean"),
    (Step::Dialog, "dialog"),
    (Step::DeleteIsRefused, "delete_is_refused"),
];

/// What the root component does next.
pub(crate) enum Verdict {
    Continue(Vec<Action>),
    Done,
}

pub(crate) struct Smoke {
    folder: PathBuf,
    /// Index in [`STEPS`].
    at: usize,
    /// When the current step began; `None` before its actions were sent.
    since: Option<Instant>,
    /// The entry the current step works on, and a count from before it.
    subject: Option<NodeId>,
    before: usize,
    last_tick: Option<Instant>,
    longest_gap: Duration,
    failures: Vec<&'static str>,
    deletions_refused: usize,
    effects_refused: usize,
}

impl Smoke {
    pub(crate) fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            at: 0,
            since: None,
            subject: None,
            before: 0,
            last_tick: None,
            longest_gap: Duration::ZERO,
            failures: Vec::new(),
            deletions_refused: 0,
            effects_refused: 0,
        }
    }

    /// Whether an effect may start. A list of what is allowed, so that an effect added
    /// later is refused until somebody has thought about it.
    pub(crate) fn permits(&mut self, effect: &Effect) -> bool {
        let reads_only = matches!(
            effect,
            Effect::ListDrives
                | Effect::CheckAccess { .. }
                | Effect::Scan { .. }
                | Effect::ScanSubtree { .. }
                | Effect::Adopt { .. }
                | Effect::BuildRows { .. }
                | Effect::FindLargeFiles { .. }
                | Effect::FindHints { .. }
        );
        if !reads_only {
            self.effects_refused += 1;
        }
        if matches!(effect, Effect::PlanDelete { .. } | Effect::Delete { .. }) {
            self.deletions_refused += 1;
        }
        reads_only
    }

    pub(crate) fn tick(&mut self, state: &AppState) -> Verdict {
        let now = Instant::now();
        if let Some(last) = self.last_tick.replace(now) {
            let gap = now.duration_since(last).saturating_sub(TICK);
            self.longest_gap = self.longest_gap.max(gap);
        }
        let Some(&(step, name)) = STEPS.get(self.at) else {
            self.conclude();
            return Verdict::Done;
        };
        let Some(since) = self.since else {
            *lock(&STEP) = name;
            self.since = Some(now);
            return Verdict::Continue(self.actions(step, state));
        };
        let elapsed = now.duration_since(since);
        if elapsed < HOLD {
            return Verdict::Continue(Vec::new());
        }
        let outcome = match self.check(step, state) {
            Some(outcome) => outcome,
            None if step == Step::Scan || elapsed < PATIENCE => {
                return Verdict::Continue(Vec::new());
            }
            None => Err("no effect in time".to_string()),
        };
        match outcome {
            Ok(fact) => report(name, format!("ok, {fact}")),
            Err(problem) => {
                report(name, format!("FAILED, {problem}"));
                self.failures.push(name);
                if step == Step::Scan {
                    // Nothing else can work without a tree.
                    self.at = STEPS.len();
                    return Verdict::Continue(Vec::new());
                }
            }
        }
        self.at += 1;
        self.since = None;
        Verdict::Continue(self.clean_up(step))
    }

    fn conclude(&self) {
        report("longest_ui_stall_ms", self.longest_gap.as_millis());
        report("effects_refused", self.effects_refused);
        report("deletions_refused", self.deletions_refused);
        if let Some(run) = RUN.get() {
            report("elapsed_ms", run.start.elapsed().as_millis());
        }
        let result = if self.failures.is_empty() {
            Ok(())
        } else {
            Err(format!("steps failed: {}", self.failures.join(", ")))
        };
        *lock(&RESULT) = Some(result);
    }

    /// What a step does when it begins.
    fn actions(&mut self, step: Step, state: &AppState) -> Vec<Action> {
        let rows = &state.rows.rows;
        match step {
            Step::Scan => vec![Action::Scan(ScanTarget::Folder(self.folder.clone()))],
            Step::Expand => {
                self.before = rows.len();
                let closed = rows.iter().find(|row| row.has_children && !row.expanded);
                self.subject = closed.map(|row| row.id);
                self.subject.map(Action::Toggle).into_iter().collect()
            }
            Step::Keys => vec![Action::Key(Key::Home, 10), Action::Key(Key::Down, 10)],
            Step::SelectFile => {
                self.subject = state.large_files.first().copied();
                self.subject
                    .map(|id| Action::Select(id, Origin::Elsewhere))
                    .into_iter()
                    .collect()
            }
            Step::LargeFiles => vec![Action::ShowTab(Tab::LargeFiles)],
            Step::Filter => vec![Action::SetFilter(FilterField::MinSize, "3 MB".to_string())],
            Step::Hints => vec![Action::ShowTab(Tab::Hints)],
            Step::Usage => vec![Action::ShowTab(Tab::Reconciliation)],
            Step::Highlight => {
                let first = state.extensions.first();
                vec![
                    Action::ShowTab(Tab::Extensions),
                    Action::HighlightExtension(first.map(|stat| stat.extension.clone())),
                ]
            }
            Step::ZoomIn => {
                let folder = rows.iter().skip(1).find(|row| row.has_children);
                self.subject = folder.map(|row| row.id);
                self.subject.map(Action::ZoomIn).into_iter().collect()
            }
            Step::ZoomReset => vec![Action::ZoomReset],
            Step::SortByName => vec![Action::SortBy(SortKey::Name)],
            Step::SortBySize => vec![Action::SortBy(SortKey::Allocated)],
            Step::Korean => vec![Action::SetLanguage(Some(Lang::Ko))],
            Step::Dialog => vec![Action::OpenDialog(SimpleDialog::Settings)],
            Step::DeleteIsRefused => vec![
                Action::RequestDelete(How::Recycle),
                Action::RequestDelete(How::Permanent),
                Action::ConfirmDelete(How::Recycle),
                Action::ConfirmDelete(How::Permanent),
            ],
        }
    }

    fn clean_up(&self, step: Step) -> Vec<Action> {
        match step {
            Step::Filter => vec![Action::ClearFilter],
            Step::Highlight => vec![Action::HighlightExtension(None)],
            Step::Korean => vec![Action::SetLanguage(Some(Lang::En))],
            Step::Dialog => vec![Action::CloseDialog],
            _ => Vec::new(),
        }
    }

    /// Whether the step has worked, with a fact for the report; `None` to wait longer.
    fn check(&self, step: Step, state: &AppState) -> Option<Result<String, String>> {
        let rows = &state.rows;
        let tree = state.tree.as_ref();
        match step {
            Step::Scan => match &state.scan {
                ScanPhase::Finished if !state.is_busy() => Some(match tree {
                    Some(tree) => Ok(format!(
                        "{} files, {} folders, {} bytes on disk; {}",
                        tree.file_count(tree.root()),
                        tree.dir_count(tree.root()),
                        tree.total_allocated(tree.root()),
                        status_text(state),
                    )),
                    None => Err("no tree".to_string()),
                }),
                ScanPhase::Failed(_) | ScanPhase::Cancelled | ScanPhase::Idle => {
                    Some(Err(status_text(state)))
                }
                _ => None,
            },
            Step::Expand => {
                let Some(id) = self.subject else {
                    return Some(Ok("nothing to open".to_string()));
                };
                (rows.len() > self.before && !rows.is_loading(id))
                    .then(|| Ok(format!("{} rows, then {}", self.before, rows.len())))
            }
            Step::Keys => {
                let moved = rows.len() < 2 || rows.cursor() == Some(1);
                (moved && rows.cursor_id() == state.selected)
                    .then(|| Ok(format!("row {:?}", rows.cursor())))
            }
            Step::SelectFile => {
                let Some(id) = self.subject else {
                    return Some(Ok("no files".to_string()));
                };
                (state.selected == Some(id) && rows.cursor_id() == Some(id))
                    .then(|| Ok(format!("row {:?} of {}", rows.cursor(), rows.len())))
            }
            Step::LargeFiles => (state.tab == Tab::LargeFiles)
                .then(|| Ok(format!("{} files", state.large_files.len()))),
            Step::Filter => {
                let tree = tree?;
                let mut files = state.large_files.iter();
                let applied = state.filter.min_size.is_some()
                    && files.all(|&id| state.filter.matches(tree, id));
                applied.then(|| Ok(format!("{} files", state.large_files.len())))
            }
            Step::Hints => {
                (state.tab == Tab::Hints).then(|| Ok(format!("{} groups", state.hints.len())))
            }
            Step::Usage => (state.tab == Tab::Reconciliation)
                .then(|| Ok(format!("{} parts", state.parts.len()))),
            Step::Highlight => match &state.extension_highlight {
                Some(extension) => Some(Ok(format!("'{extension}'"))),
                None if state.extensions.is_empty() => Some(Ok("no extensions".to_string())),
                None => None,
            },
            Step::ZoomIn => (self.subject.is_none() || self.subject == Some(state.zoom))
                .then(|| Ok(format!("node {}", state.zoom.0))),
            Step::ZoomReset => (state.zoom == NodeId(0)).then(|| Ok("everything".to_string())),
            Step::SortByName => self.sorted(state, SortKey::Name),
            Step::SortBySize => self.sorted(state, SortKey::Allocated),
            Step::Korean => (state.lang == Lang::Ko).then(|| Ok(status_text(state))),
            Step::Dialog => {
                matches!(state.dialog, Some(Dialog::Settings)).then(|| Ok("settings".to_string()))
            }
            Step::DeleteIsRefused => {
                if state.dialog.is_some() || state.deleting.is_some() {
                    return Some(Err("a deletion got further than its request".to_string()));
                }
                (state.selected.is_none() || self.deletions_refused > 0)
                    .then(|| Ok(format!("{} requests refused", self.deletions_refused)))
            }
        }
    }

    fn sorted(&self, state: &AppState, key: SortKey) -> Option<Result<String, String>> {
        let rows = &state.rows;
        let done = rows.sort().key == key && !rows.is_loading(NodeId(0));
        done.then(|| Ok(format!("{} rows", rows.len())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hawk_platform::DriveLetter;

    fn parse(arguments: &[&str]) -> Result<Option<Options>, String> {
        Options::parse(arguments.iter().map(OsString::from))
    }

    #[test]
    fn reads_the_command_line() {
        assert_eq!(parse(&[]), Ok(None));
        let options = parse(&[
            "--smoke",
            "C:\\a b",
            "--report",
            "out.txt",
            "--auto-exit-ms",
            "5000",
        ]);
        let options = options.expect("valid").expect("test mode");
        assert_eq!(options.folder, PathBuf::from("C:\\a b"));
        assert_eq!(options.limit, Duration::from_secs(5));
        for wrong in [
            &["--smoke"][..],
            &["--smoke", "x"],
            &["--report", "x"],
            &["--delete", "x"],
            &["x"],
            &["--smoke", "x", "--report", "y", "--auto-exit-ms", "soon"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn refuses_everything_that_does_not_only_read() {
        let mut smoke = Smoke::new(PathBuf::new());
        assert!(smoke.permits(&Effect::ListDrives));
        let drive = DriveLetter::parse("C:").expect("a drive");
        assert!(smoke.permits(&Effect::CheckAccess {
            generation: 1,
            target: ScanTarget::Drives(vec![drive]),
        }));
        assert!(!smoke.permits(&Effect::CopyText(Vec::new())));
        assert!(!smoke.permits(&Effect::ShowInExplorer(PathBuf::new())));
        assert!(!smoke.permits(&Effect::OpenTerminal(PathBuf::new())));
        assert_eq!((smoke.effects_refused, smoke.deletions_refused), (3, 0));

        let tree = std::sync::Arc::new(hawk_model::Tree::new(&[]));
        let plan = Effect::PlanDelete {
            latest: crate::app::state::Latest::default(),
            tree_revision: 0,
            tree: std::sync::Arc::clone(&tree),
            nodes: Vec::new(),
            how: How::Recycle,
        };
        assert!(!smoke.permits(&plan));
        for how in [How::Recycle, How::Permanent] {
            assert!(!smoke.permits(&Effect::Delete {
                plan: hawk_actions::plan(Vec::new(), how).confirm(),
                tree: std::sync::Arc::clone(&tree),
                nodes: Vec::new(),
                cancel: std::sync::Arc::default(),
            }));
        }
        assert_eq!(smoke.deletions_refused, 3);
    }
}
