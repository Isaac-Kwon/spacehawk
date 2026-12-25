//! The hidden test mode for CI:
//! `spacehawk --smoke <dir> --report <path> [--auto-exit-ms <n>]`.
//!
//! It scans the folder, goes through the views and dialogs by itself in both languages,
//! writes a report of `key: value` lines with a `RESULT` line, and exits with 0 (PASS),
//! 1 (FAIL) or 2 (usage). It cannot delete anything: [`Smoke::permits`] lets only effects
//! through that read, also when somebody clicks in the window meanwhile. The confirmation
//! dialogs are shown, because collecting what they list only reads the tree.
//!
//! The name of the current step is kept in a file beside the report, with the extension
//! `step`, so that the harness can take one screenshot of each.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use hawk_actions::How;
use hawk_model::diff::DiffKind;
use hawk_model::search::{Found, Kinds};
use hawk_model::{NodeId, NodeKind};

use windows_reactor::WindowSize;

use super::list::{ListEvent, ROWS_BUILT};
use super::root::Message;
use super::search::SearchMessage;
use crate::app::basket::BasketAction;
use crate::app::changes::{ChangesAction, ChangesEffect};
use crate::app::cleanup::{CleanupAction, CleanupView};
use crate::app::details::{DetailsAction, sheet};
use crate::app::i18n::{self, Lang};
use crate::app::input::ScanTarget;
use crate::app::rows::{Key, SortKey};
use crate::app::search::SearchAction;
use crate::app::settings::{Column, Theme};
use crate::app::state::{
    Action, AppState, Dialog, Effect, FilterField, Origin, ScanPhase, SimpleDialog, Tab,
};
use crate::app::types::{Highlight, TypesAction};
use crate::app::view::{column_title, status_text};
use crate::app::worker::filetime;
use crate::app::zone;

pub(crate) const TICK: Duration = Duration::from_millis(200);
/// How long each step stays on screen, so that a screenshot catches it.
const HOLD: Duration = Duration::from_millis(2200);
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

/// Proves that the window fits on the screen of the computer.
pub(crate) fn report_window(size: WindowSize) {
    report("window", format!("{:.0} x {:.0}", size.width, size.height));
}

/// How the search for the time zone went, and how far it is from UTC now.
pub(crate) fn report_zone(found: &str) {
    let now = zone::local().offset_at(filetime(SystemTime::now()));
    report("time_zone", format!("{found}, {now:+} minutes from UTC"));
}

/// Proves that `Ctrl+F` can put the cursor into the search field.
pub(crate) fn report_search_focus() {
    report("search_field", "has the focus");
}

/// Tells the harness which step is on screen. Without the file it only takes fewer
/// screenshots, so a failure is no failure of the application.
fn announce(name: &str) {
    if let Some(run) = RUN.get() {
        _ = std::fs::write(run.options.report.with_extension("step"), name);
    }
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
    LocalDates,
    Search,
    SearchFolders,
    SearchNothing,
    Hints,
    OldFiles,
    Builds,
    EmptyFolders,
    Basket,
    BasketConfirm,
    Changes,
    Compare,
    CompareFolder,
    Usage,
    FreeSpace,
    AgeColors,
    Highlight,
    Kinds,
    ZoomIn,
    ZoomReset,
    Blocks,
    BlocksSplit,
    BlocksMerge,
    /// The harness clicks a block of the map, then its title bar.
    ClickBlock,
    ClickTitle,
    FullTreemap,
    SortByName,
    SortBySize,
    Dark,
    ChooseTarget,
    Settings,
    ConfirmRecycle,
    ConfirmPermanent,
    DetailsFolder,
    DetailsFile,
    DeleteIsRefused,
}

/// The steps with the language they are shown in and their names in the report.
const STEPS: [(Step, Lang, &str); 64] = [
    (Step::Scan, Lang::En, "scan"),
    (Step::Expand, Lang::En, "expand"),
    (Step::Keys, Lang::En, "keys"),
    (Step::SelectFile, Lang::En, "select_file"),
    (Step::LargeFiles, Lang::En, "large_files"),
    (Step::Filter, Lang::En, "filter"),
    (Step::LocalDates, Lang::En, "local_dates"),
    (Step::Search, Lang::En, "search"),
    (Step::SearchFolders, Lang::En, "search_folders"),
    (Step::SearchNothing, Lang::En, "search_nothing"),
    (Step::Hints, Lang::En, "hints"),
    (Step::OldFiles, Lang::En, "old_files"),
    (Step::Builds, Lang::En, "builds"),
    (Step::EmptyFolders, Lang::En, "empty_folders"),
    (Step::Basket, Lang::En, "basket"),
    (Step::BasketConfirm, Lang::En, "basket_confirm"),
    (Step::Changes, Lang::En, "changes"),
    (Step::Compare, Lang::En, "compare"),
    (Step::CompareFolder, Lang::En, "compare_folder"),
    (Step::Usage, Lang::En, "usage"),
    (Step::FreeSpace, Lang::En, "free_space"),
    (Step::AgeColors, Lang::En, "age_colors"),
    (Step::Highlight, Lang::En, "highlight"),
    (Step::Kinds, Lang::En, "kinds"),
    (Step::ZoomIn, Lang::En, "zoom_in"),
    (Step::ZoomReset, Lang::En, "zoom_reset"),
    (Step::Blocks, Lang::En, "blocks"),
    (Step::BlocksSplit, Lang::En, "blocks_split"),
    (Step::BlocksMerge, Lang::En, "blocks_merge"),
    (Step::ClickBlock, Lang::En, "click_block"),
    (Step::ClickTitle, Lang::En, "click_title"),
    (Step::FullTreemap, Lang::En, "full_treemap"),
    (Step::SortByName, Lang::En, "sort_by_name"),
    (Step::SortBySize, Lang::En, "sort_by_size"),
    (Step::Dark, Lang::En, "dark"),
    (Step::ChooseTarget, Lang::En, "choose_target"),
    (Step::Settings, Lang::En, "settings"),
    (Step::ConfirmRecycle, Lang::En, "confirm_recycle"),
    (Step::ConfirmPermanent, Lang::En, "confirm_permanent"),
    (Step::DetailsFolder, Lang::En, "details_folder"),
    (Step::DetailsFile, Lang::En, "details_file"),
    (Step::LargeFiles, Lang::Ko, "korean_large_files"),
    (Step::LocalDates, Lang::Ko, "korean_local_dates"),
    (Step::Search, Lang::Ko, "korean_search"),
    (Step::Hints, Lang::Ko, "korean_hints"),
    (Step::OldFiles, Lang::Ko, "korean_old_files"),
    (Step::Builds, Lang::Ko, "korean_builds"),
    (Step::EmptyFolders, Lang::Ko, "korean_empty_folders"),
    (Step::Basket, Lang::Ko, "korean_basket"),
    (Step::Changes, Lang::Ko, "korean_changes"),
    (Step::Compare, Lang::Ko, "korean_compare"),
    (Step::AgeColors, Lang::Ko, "korean_age_colors"),
    (Step::BlocksSplit, Lang::Ko, "korean_blocks_split"),
    (Step::FullTreemap, Lang::Ko, "korean_full_treemap"),
    (Step::Usage, Lang::Ko, "korean_usage"),
    (Step::Highlight, Lang::Ko, "korean_highlight"),
    (Step::Kinds, Lang::Ko, "korean_kinds"),
    (Step::ChooseTarget, Lang::Ko, "korean_choose_target"),
    (Step::Settings, Lang::Ko, "korean_settings"),
    (Step::ConfirmRecycle, Lang::Ko, "korean_confirm_recycle"),
    (Step::ConfirmPermanent, Lang::Ko, "korean_confirm_permanent"),
    (Step::DetailsFolder, Lang::Ko, "korean_details_folder"),
    (Step::DetailsFile, Lang::Ko, "korean_details_file"),
    (Step::DeleteIsRefused, Lang::En, "delete_is_refused"),
];

/// What the root component does next.
pub(crate) enum Verdict {
    Continue(Vec<Message>),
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
    /// A confirmation dialog is wanted, so what it lists may be collected.
    may_plan: bool,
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
            may_plan: false,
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
                | Effect::Cleanup(_)
                | Effect::Search(_)
                | Effect::Details(_)
                | Effect::Changes(ChangesEffect::List { .. } | ChangesEffect::Compare { .. })
        ) || (self.may_plan && matches!(effect, Effect::PlanDelete { .. }));
        if !reads_only {
            self.effects_refused += 1;
        }
        if !reads_only && matches!(effect, Effect::PlanDelete { .. } | Effect::Delete { .. }) {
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
        let Some(&(step, lang, name)) = STEPS.get(self.at) else {
            self.conclude();
            return Verdict::Done;
        };
        let Some(since) = self.since else {
            *lock(&STEP) = name;
            announce(name);
            self.since = Some(now);
            let mut messages = Vec::new();
            if state.lang != lang {
                messages.push(Message::Act(Action::SetLanguage(Some(lang))));
            }
            messages.extend(self.messages(step, state));
            return Verdict::Continue(messages);
        };
        let elapsed = now.duration_since(since);
        if elapsed < HOLD {
            return Verdict::Continue(Vec::new());
        }
        let shown = self.check(step, state).filter(|_| state.lang == lang);
        let outcome = match shown {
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
        self.may_plan = false;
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
    fn messages(&mut self, step: Step, state: &AppState) -> Vec<Message> {
        let mut messages: Vec<Message> = self
            .actions(step, state)
            .into_iter()
            .map(Message::Act)
            .collect();
        match step {
            Step::Filter | Step::LocalDates => messages.push(Message::ShowFilter(true)),
            // What Ctrl+F does.
            Step::Search => messages.push(Message::Search(SearchMessage::Open)),
            // The title of a group: it shows the explanation and selects no entry.
            Step::Hints => messages.push(Message::Hints(ListEvent::Select(0))),
            _ => {}
        }
        messages
    }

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
            Step::Filter => vec![
                Action::SetFilter(FilterField::MinSize, "3 MB".to_string()),
                // Shows the message about a wrong field, and is not used.
                Action::SetFilter(FilterField::After, "yesterday".to_string()),
            ],
            // Both ends are the day that the list shows for the largest file.
            Step::LocalDates => {
                self.subject = state.large_files.first().copied();
                let Some(day) = self.shown_day(state) else {
                    return Vec::new();
                };
                vec![
                    Action::ShowTab(Tab::LargeFiles),
                    Action::SetFilter(FilterField::After, day.clone()),
                    Action::SetFilter(FilterField::Before, day),
                ]
            }
            Step::Search => {
                self.subject = state.large_files.first().copied();
                vec![search_for(&self.searched(state)), search_kinds(Kinds::All)]
            }
            Step::SearchFolders => vec![search_for("*"), search_kinds(Kinds::Folders)],
            // No Windows name contains these characters.
            Step::SearchNothing => vec![search_for("<|>"), search_kinds(Kinds::All)],
            Step::Hints => vec![Action::ShowTab(Tab::Hints)],
            Step::OldFiles => vec![
                Action::ShowTab(Tab::Hints),
                Action::Cleanup(CleanupAction::Show(CleanupView::Old)),
            ],
            Step::Builds => vec![
                Action::ShowTab(Tab::Hints),
                Action::Cleanup(CleanupAction::Show(CleanupView::Builds)),
            ],
            Step::EmptyFolders => vec![
                Action::ShowTab(Tab::Hints),
                Action::Cleanup(CleanupAction::Show(CleanupView::Empty)),
            ],
            Step::Basket => {
                let mut actions = vec![Action::ShowTab(Tab::Basket)];
                for &id in state.large_files.iter().take(3) {
                    actions.push(Action::Select(id, Origin::Elsewhere));
                    actions.push(Action::Basket(BasketAction::AddSelected));
                }
                actions
            }
            Step::BasketConfirm => {
                self.may_plan = true;
                vec![Action::Basket(BasketAction::Delete(How::Recycle))]
            }
            Step::Changes => vec![Action::ShowTab(Tab::Changes)],
            // The harness may have put a snapshot in place; this mode saves none.
            Step::Compare if state.changes.stored.is_empty() => Vec::new(),
            Step::Compare => vec![
                Action::ShowTab(Tab::Changes),
                Action::Changes(ChangesAction::Compare(0)),
            ],
            Step::CompareFolder => {
                self.before = 0;
                let folder = state.changes.comparison.as_ref().and_then(|comparison| {
                    comparison.rows.iter().position(|&id| {
                        let entry = comparison.diff.entry(id);
                        entry.is_some_and(|entry| entry.kind == DiffKind::Folder)
                    })
                });
                // Going up and down again exchanges the rows of the list twice.
                folder.map_or_else(Vec::new, |index| {
                    self.before = 1;
                    [
                        ChangesAction::Enter(index),
                        ChangesAction::Up,
                        ChangesAction::Enter(index),
                    ]
                    .map(Action::Changes)
                    .into()
                })
            }
            Step::AgeColors => vec![Action::SetTreemapAge(true)],
            Step::Usage => vec![Action::ShowTab(Tab::Reconciliation)],
            Step::FreeSpace => vec![Action::SetShowFree(true), Action::SetShowUnexplained(true)],
            Step::Highlight => {
                let first = state.extensions.first();
                vec![
                    Action::ShowTab(Tab::Extensions),
                    Action::HighlightExtension(first.map(|stat| stat.extension.clone())),
                ]
            }
            Step::Kinds => {
                let mut actions = vec![
                    Action::ShowTab(Tab::Extensions),
                    Action::Types(TypesAction::ShowKinds(true)),
                ];
                if let Some(largest) = state.types.kinds.first() {
                    let kind = largest.category;
                    actions.push(Action::Types(TypesAction::SetOpen(kind, true)));
                    actions.push(Action::Types(TypesAction::Highlight(kind)));
                }
                actions
            }
            Step::ZoomIn => {
                let folder = rows.iter().skip(1).find(|row| row.has_children);
                self.subject = folder.map(|row| row.id);
                self.subject.map(Action::ZoomIn).into_iter().collect()
            }
            Step::ZoomReset => vec![Action::ZoomReset],
            Step::Blocks | Step::ClickBlock => {
                vec![Action::SetTreemapBlocks(true), Action::MergeAllBlocks]
            }
            Step::ClickTitle => {
                self.before = state.open_blocks.len();
                Vec::new()
            }
            Step::BlocksSplit => {
                let outer = largest_folder(state, NodeId(0));
                let inner = outer.and_then(|id| largest_folder(state, id));
                self.subject = outer;
                self.before = outer.into_iter().chain(inner).count();
                let mut actions = vec![Action::SetTreemapBlocks(true), Action::MergeAllBlocks];
                actions.extend(outer.into_iter().chain(inner).map(Action::SplitBlock));
                actions
            }
            // The subject is still the outer folder of the step before.
            Step::BlocksMerge => self.subject.map(Action::MergeBlock).into_iter().collect(),
            Step::FullTreemap => vec![Action::SetTreemapBlocks(false)],
            Step::SortByName => vec![Action::SortBy(SortKey::Name)],
            Step::SortBySize => vec![Action::SortBy(SortKey::Allocated)],
            Step::Dark => vec![Action::SetTheme(Theme::Dark)],
            Step::ChooseTarget => vec![Action::OpenDialog(SimpleDialog::ChooseTarget)],
            Step::Settings => vec![Action::OpenDialog(SimpleDialog::Settings)],
            Step::ConfirmRecycle => {
                self.may_plan = true;
                vec![Action::RequestDelete(How::Recycle)]
            }
            Step::ConfirmPermanent => {
                self.may_plan = true;
                vec![Action::RequestDelete(How::Permanent)]
            }
            Step::DetailsFolder | Step::DetailsFile => {
                self.subject = if step == Step::DetailsFolder {
                    largest_folder(state, NodeId(0))
                } else {
                    state.large_files.first().copied()
                };
                self.subject.map_or_else(Vec::new, |id| {
                    vec![
                        Action::Select(id, Origin::Elsewhere),
                        Action::Details(DetailsAction::Open),
                    ]
                })
            }
            Step::DeleteIsRefused => vec![
                Action::RequestDelete(How::Recycle),
                Action::RequestDelete(How::Permanent),
                Action::ConfirmDelete(How::Recycle),
                Action::ConfirmDelete(How::Permanent),
            ],
        }
    }

    fn clean_up(&self, step: Step) -> Vec<Message> {
        let actions = match step {
            Step::Filter | Step::LocalDates => {
                return vec![
                    Message::Act(Action::ClearFilter),
                    Message::ShowFilter(false),
                ];
            }
            Step::FreeSpace => {
                vec![
                    Action::SetShowFree(false),
                    Action::SetShowUnexplained(false),
                ]
            }
            Step::Builds | Step::EmptyFolders => {
                vec![Action::Cleanup(CleanupAction::Show(CleanupView::Hints))]
            }
            Step::SearchNothing => vec![search_for("")],
            Step::BasketConfirm => vec![Action::CloseDialog, Action::Basket(BasketAction::Clear)],
            Step::CompareFolder => vec![Action::Changes(ChangesAction::CloseComparison)],
            Step::AgeColors => vec![Action::SetTreemapAge(false)],
            Step::Highlight => vec![Action::HighlightExtension(None)],
            Step::Kinds => vec![
                Action::Types(TypesAction::ShowKinds(false)),
                Action::HighlightExtension(None),
            ],
            Step::Dark => vec![Action::SetTheme(Theme::System)],
            Step::ChooseTarget
            | Step::Settings
            | Step::ConfirmRecycle
            | Step::ConfirmPermanent
            | Step::DetailsFolder
            | Step::DetailsFile => {
                vec![Action::CloseDialog]
            }
            _ => Vec::new(),
        };
        actions.into_iter().map(Message::Act).collect()
    }

    /// The day, such as `2025-01-31`, that the lists show for the entry of the step.
    fn shown_day(&self, state: &AppState) -> Option<String> {
        let date = i18n::date(state.tree.as_ref()?.modified(self.subject?));
        date.split_once(' ').map(|(day, _)| day.to_string())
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
                    && state.filter_errors == [FilterField::After]
                    && files.all(|&id| state.filter.matches(tree, id));
                applied.then(|| Ok(format!("{} files", state.large_files.len())))
            }
            Step::LocalDates => {
                let tree = tree?;
                if !zone::is_known() {
                    return Some(Err("the time zone is not known".to_string()));
                }
                let title = column_title(state.lang, Column::Modified);
                if title.contains("UTC") {
                    return Some(Err(format!("the header says {title}")));
                }
                let day = self.shown_day(state)?;
                let mut files = state.large_files.iter();
                let applied = state.filter.modified_after.is_some()
                    && state.filter.modified_before.is_some()
                    && state.filter_errors.is_empty()
                    && self
                        .subject
                        .is_some_and(|id| state.large_files.contains(&id))
                    && files.all(|&id| i18n::date(tree.modified(id)).starts_with(&day));
                applied.then(|| Ok(format!("{} files of {day}", state.large_files.len())))
            }
            Step::Search => {
                let (tree, word) = (tree?, self.searched(state));
                let found = searched_for(state, &word)?;
                let word = word.trim_matches('"').to_lowercase();
                let all_match = found
                    .entries
                    .iter()
                    .all(|&id| tree.name_lossy(id).to_lowercase().contains(&word));
                let has_subject = self.subject.is_none_or(|id| found.entries.contains(&id));
                Some(if all_match && has_subject {
                    Ok(format!("{word}: {}", state.search_summary()))
                } else {
                    Err(format!("wrong matches for {word}"))
                })
            }
            Step::SearchFolders => {
                let (tree, found) = (tree?, searched_for(state, "*")?);
                let folders = tree.dir_count(tree.root());
                Some(if (found.files, found.folders) == (0, folders) {
                    Ok(state.search_summary())
                } else {
                    Err(format!("{} of {folders} folders", found.folders))
                })
            }
            Step::SearchNothing => {
                let found = searched_for(state, "<|>")?;
                Some(if found.count() == 0 {
                    Ok(state.search_empty_text().to_string())
                } else {
                    Err(state.search_summary())
                })
            }
            Step::Hints => {
                (state.tab == Tab::Hints).then(|| Ok(format!("{} groups", state.hints.len())))
            }
            Step::OldFiles => {
                let (cleanup, old) = (&state.cleanup, &state.cleanup.old);
                (cleanup.view == CleanupView::Old && !cleanup.finding_old).then(|| {
                    let count = old.entries.len();
                    Ok(format!(
                        "{count} listed, {} omitted, {} bytes",
                        old.omitted, old.allocated
                    ))
                })
            }
            Step::Builds => {
                let cleanup = &state.cleanup;
                (cleanup.view == CleanupView::Builds && !cleanup.finding_projects)
                    .then(|| Ok(format!("{} projects", cleanup.projects.len())))
            }
            Step::EmptyFolders => {
                let (cleanup, empty) = (&state.cleanup, &state.cleanup.empty);
                if cleanup.view != CleanupView::Empty || cleanup.finding_empty {
                    return None;
                }
                let tree = tree?;
                let wrong = empty.entries.iter().find(|entry| {
                    tree.kind(entry.id) != NodeKind::Dir || tree.file_count(entry.id) > 0
                });
                Some(match wrong {
                    Some(entry) => Err(format!("{} is not empty", tree.path_lossy(entry.id, '\\'))),
                    None => Ok(format!("{} listed of {}", empty.entries.len(), empty.total)),
                })
            }
            Step::Basket => {
                let (basket, files) = (&state.basket, state.large_files.len().min(3));
                (state.tab == Tab::Basket && basket.items.len() == files)
                    .then(|| Ok(format!("{files} items, {} bytes", basket.allocated)))
            }
            Step::Changes => (state.tab == Tab::Changes)
                .then(|| Ok(format!("{} snapshots", state.changes.stored.len()))),
            Step::Compare => {
                let changes = &state.changes;
                if changes.stored.is_empty() {
                    return Some(Ok("no snapshots".to_string()));
                }
                let comparison = changes.comparison.as_ref()?;
                let root = comparison.diff.entry(comparison.diff.root())?;
                Some(Ok(format!(
                    "{} rows, {} bytes",
                    comparison.rows.len(),
                    root.change()
                )))
            }
            Step::CompareFolder => {
                if self.before == 0 {
                    return Some(Ok("no folder has changed".to_string()));
                }
                let comparison = state.changes.comparison.as_ref()?;
                (comparison.folder != comparison.diff.root())
                    .then(|| Ok(format!("{} rows", comparison.rows.len())))
            }
            // Without the harness nobody clicks, which is no failure of the application.
            Step::ClickBlock => match state.open_blocks.len() {
                0 => self.no_click(),
                count => Some(Ok(format!("{count} split"))),
            },
            Step::ClickTitle => match state.open_blocks.len() {
                0 if self.before > 0 => Some(Ok("merged".to_string())),
                _ => self.no_click(),
            },
            Step::AgeColors => state.treemap_age.then(|| Ok("by age".to_string())),
            Step::Usage => (state.tab == Tab::Reconciliation)
                .then(|| Ok(format!("{} parts", state.parts.len()))),
            Step::FreeSpace => (state.show_free && state.show_unexplained).then(|| {
                Ok(format!(
                    "{:?} bytes free, {:?} unexplained",
                    state.treemap_free(),
                    state.treemap_unexplained()
                ))
            }),
            Step::Highlight => match &state.highlight {
                Some(Highlight::Extension(extension)) => Some(Ok(format!("'{extension}'"))),
                Some(Highlight::Kind(_)) => None,
                None if state.extensions.is_empty() => Some(Ok("no extensions".to_string())),
                None => None,
            },
            Step::Kinds => {
                if state.tab != Tab::Extensions || !state.settings.extensions_by_kind {
                    return None;
                }
                let (types, extensions) = (&state.types, &state.extensions);
                let Some(first) = types.kinds.first() else {
                    return Some(Ok("no files".to_string()));
                };
                let sum = |sizes: &mut dyn Iterator<Item = u64>| sizes.fold(0, u64::saturating_add);
                let of_kinds = sum(&mut types.kinds.iter().map(|stat| stat.allocated));
                let of_extensions = sum(&mut extensions.iter().map(|stat| stat.allocated));
                if of_kinds != of_extensions {
                    return Some(Err(format!("{of_kinds} bytes instead of {of_extensions}")));
                }
                let highlighted = state.highlight == Some(Highlight::Kind(first.category));
                (highlighted && state.marked_kind_row() == Some(0)).then(|| {
                    Ok(format!(
                        "{} kinds, {} rows, {of_kinds} bytes, {}",
                        types.kinds.len(),
                        types.rows.len(),
                        first.category
                    ))
                })
            }
            Step::ZoomIn => (self.subject.is_none() || self.subject == Some(state.zoom))
                .then(|| Ok(format!("node {}", state.zoom.0))),
            Step::ZoomReset => (state.zoom == NodeId(0)).then(|| Ok("everything".to_string())),
            Step::Blocks => (state.treemap_blocks && state.open_blocks.is_empty())
                .then(|| Ok("all merged".to_string())),
            Step::BlocksSplit => {
                let Some(outer) = self.subject else {
                    return Some(Ok("no folder to split".to_string()));
                };
                let open = &state.open_blocks;
                (state.treemap_blocks && open.contains(&outer) && open.len() == self.before)
                    .then(|| Ok(format!("{} split", open.len())))
            }
            // Merging the outer folder merges what is inside it.
            Step::BlocksMerge => (state.treemap_blocks && state.open_blocks.is_empty())
                .then(|| Ok("merged again".to_string())),
            Step::FullTreemap => (!state.treemap_blocks).then(|| Ok("all files".to_string())),
            Step::SortByName => self.sorted(state, SortKey::Name),
            Step::SortBySize => self.sorted(state, SortKey::Allocated),
            Step::Dark => (state.settings.theme == Theme::Dark).then(|| Ok(status_text(state))),
            Step::ChooseTarget => matches!(state.dialog, Some(Dialog::ChooseTarget))
                .then(|| Ok(format!("{} drives", state.drives.len()))),
            Step::Settings => {
                matches!(state.dialog, Some(Dialog::Settings)).then(|| Ok("settings".to_string()))
            }
            Step::ConfirmRecycle | Step::ConfirmPermanent | Step::BasketConfirm => {
                if state.selected.is_none() {
                    return Some(Ok("nothing selected".to_string()));
                }
                match (step, &state.dialog) {
                    (
                        Step::ConfirmRecycle | Step::BasketConfirm,
                        Some(Dialog::ConfirmRecycle(request)),
                    )
                    | (Step::ConfirmPermanent, Some(Dialog::ConfirmPermanent(request))) => {
                        let plan = &request.plan;
                        Some(Ok(format!(
                            "{} items offered, {} refused",
                            plan.item_count(),
                            plan.refused.len()
                        )))
                    }
                    _ => None,
                }
            }
            Step::DetailsFolder | Step::DetailsFile => self.details_shown(state),
            Step::DeleteIsRefused => {
                if state.dialog.is_some() || state.deleting.is_some() {
                    return Some(Err("a deletion got further than its request".to_string()));
                }
                (state.selected.is_none() || self.deletions_refused > 0)
                    .then(|| Ok(format!("{} requests refused", self.deletions_refused)))
            }
        }
    }

    /// What the search step types: the extension of the largest file, or its whole name.
    fn searched(&self, state: &AppState) -> String {
        let name = self
            .subject
            .zip(state.tree.as_ref())
            .map(|(id, tree)| tree.name_lossy(id))
            .unwrap_or_default();
        match name.rfind('.').and_then(|dot| name.get(dot..)) {
            Some(extension) if extension.len() > 1 => format!("\"{extension}\""),
            _ if name.is_empty() => "x".to_string(),
            _ => format!("\"{name}\""),
        }
    }

    /// Whether the dialog shows the entry of the step, and what is in it if it is a folder.
    fn details_shown(&self, state: &AppState) -> Option<Result<String, String>> {
        let Some(id) = self.subject else {
            return Some(Ok("nothing to describe".to_string()));
        };
        let Some(Dialog::Details(details)) = &state.dialog else {
            return None;
        };
        if details.id != id || details.searching {
            return None;
        }
        let tree = state.tree.as_ref()?;
        let sheet = sheet(state, details);
        let has_files = tree.file_count(id) > 0;
        if has_files != !sheet.largest.is_empty() || has_files != !sheet.extensions.is_empty() {
            return Some(Err("the lists do not fit the entry".to_string()));
        }
        Some(Ok(format!(
            "{} facts, {} notes, {} files, {} extensions",
            sheet.rows.len(),
            sheet.notes.len(),
            sheet.largest.len(),
            sheet.extensions.len()
        )))
    }

    fn no_click(&self) -> Option<Result<String, String>> {
        let waited = self.since.is_some_and(|since| since.elapsed() > 2 * HOLD);
        waited.then(|| Ok("no click arrived".to_string()))
    }

    fn sorted(&self, state: &AppState, key: SortKey) -> Option<Result<String, String>> {
        let rows = &state.rows;
        let done = rows.sort().key == key && !rows.is_loading(NodeId(0));
        done.then(|| Ok(format!("{} rows", rows.len())))
    }
}

fn search_for(text: &str) -> Action {
    Action::Search(SearchAction::SetText(text.to_string()))
}

fn search_kinds(kinds: Kinds) -> Action {
    Action::Search(SearchAction::SetKinds(kinds))
}

/// The matches on screen, once they are those of this text.
fn searched_for<'a>(state: &'a AppState, text: &str) -> Option<&'a Found> {
    let search = &state.search;
    let is_shown = state.tab == Tab::Search && search.text == text && !search.searching;
    search.found.as_deref().filter(|_| is_shown)
}

/// The largest folder directly in `parent` that has something to show inside.
fn largest_folder(state: &AppState, parent: NodeId) -> Option<NodeId> {
    let tree = state.tree.as_ref()?;
    let children = tree.children(parent).into_iter();
    children
        .filter(|&id| tree.kind(id) == NodeKind::Dir && tree.total_allocated(id) > 0)
        .filter(|&id| !tree.children(id).is_empty())
        .max_by_key(|&id| tree.total_allocated(id))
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
    fn names_every_step_once() {
        let names: std::collections::HashSet<_> = STEPS.iter().map(|&(_, _, name)| name).collect();
        assert_eq!(names.len(), STEPS.len());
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
        // The dialogs may be shown, but nothing they offer may be done.
        smoke.may_plan = true;
        assert!(smoke.permits(&plan));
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
