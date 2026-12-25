#![forbid(unsafe_code)]

//! KICKOFF M0 check 1: a virtualized list of 1 million rows in a windows-reactor window.
//!
//! `feas_virtual_list [--report P] [--auto-exit-ms N] [--rows N] [--control repeater|listview]`
//!
//! Exit codes: 0 = PASS, 1 = FAIL, 2 = usage error, 3 = SKIP.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows_reactor::*;

const ROW_HEIGHT: f64 = 32.0;
const DEFAULT_ROWS: usize = 1_000_000;
// windows-reactor keeps one key per row in memory, so `--rows` needs an upper bound.
const MAX_ROWS: usize = 10_000_000;
const LAZY_LIMIT: usize = 20_000;
const NEAR_START: usize = 100;
const TICK: Duration = Duration::from_millis(100);
const RESCROLL_TICKS: u32 = 20;
const STEP_TICKS: u32 = 100;
/// Auto mode keeps the window open this many ticks after the last rows were reached, so
/// that the screenshot taken by the CI harness shows the end of the list.
const HOLD_TICKS: u32 = 25;
const SCROLL_API: &str = "ElementRef<ScrollView>::request_scroll_to";

const EXIT_PASS: i32 = 0;
const EXIT_FAIL: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_SKIP: i32 = 3;

/// What the sources of windows-reactor 0.101.0 allow; these lines decide the M2 list design.
const NOTES: [(&str, &str); 5] = [
    (
        "note_listview",
        "ListView only takes an eager list of DataItem; ListBox, GridView and TreeView are \
         eager too; only ItemsRepeater has a virtual source",
    ),
    (
        "note_keys",
        "VirtualSource creates rows lazily but calls the key closure for every index at mount \
         and whenever key_revision or len changes (O(n) time and memory), and compares all \
         keys on every re-render of the owning component",
    ),
    (
        "note_focus",
        "ItemsRepeater rows can be focusable controls (here Button) with automation names",
    ),
    (
        "note_selection",
        "ItemsRepeater has no selection, no arrow-key navigation and no list semantics such as \
         position in set; M2 would have to build them",
    ),
    (
        "note_scroll",
        "programmatic scrolling needs ScrollView; ScrollViewer has no scroll request",
    ),
];

struct Config {
    report: Option<PathBuf>,
    auto_exit_ms: Option<u64>,
    rows: usize,
    listview: bool,
    start: Instant,
}

impl Config {
    /// How far from a target index a built row may be and still count as "near" it.
    fn tolerance(&self) -> usize {
        (self.rows / 100).max(100)
    }
}

// The counters are global because the row closures, the component and the deadline thread all
// need them, and the deadline thread must work even when the UI thread is stuck.
static CONFIG: OnceLock<Config> = OnceLock::new();
static KEY_CALLS: AtomicUsize = AtomicUsize::new(0);
static ROWS_BUILT: AtomicUsize = AtomicUsize::new(0);
static MIN_INDEX: AtomicUsize = AtomicUsize::new(usize::MAX);
static MAX_INDEX: AtomicUsize = AtomicUsize::new(0);
static WATCH_LOW: AtomicUsize = AtomicUsize::new(usize::MAX);
static WATCH_HIGH: AtomicUsize = AtomicUsize::new(0);
static WATCH_HITS: AtomicUsize = AtomicUsize::new(0);
static FIRST_ROW_MS: OnceLock<u128> = OnceLock::new();
static STEP: AtomicU8 = AtomicU8::new(Step::Startup as u8);
/// The exit code, set once the report has been written.
static OUTCOME: Mutex<Option<i32>> = Mutex::new(None);
static FACTS: Mutex<Facts> = Mutex::new(Facts {
    initial_built: None,
    middle: Scroll {
        reached: None,
        view: None,
    },
    end: Scroll {
        reached: None,
        view: None,
    },
    scroll_error: None,
});

struct Facts {
    initial_built: Option<usize>,
    middle: Scroll,
    end: Scroll,
    scroll_error: Option<String>,
}

struct Scroll {
    reached: Option<bool>,
    view: Option<ScrollViewMetrics>,
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Startup,
    FirstRows,
    Middle,
    End,
    Done,
}

impl Step {
    fn name(code: u8) -> &'static str {
        match code {
            0 => "startup",
            1 => "first_rows",
            2 => "scroll_middle",
            3 => "scroll_end",
            _ => "close_window",
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn record_row(config: &Config, index: usize) {
    ROWS_BUILT.fetch_add(1, Ordering::SeqCst);
    MIN_INDEX.fetch_min(index, Ordering::SeqCst);
    MAX_INDEX.fetch_max(index, Ordering::SeqCst);
    if index >= WATCH_LOW.load(Ordering::SeqCst) && index <= WATCH_HIGH.load(Ordering::SeqCst) {
        WATCH_HITS.fetch_add(1, Ordering::SeqCst);
    }
    FIRST_ROW_MS.get_or_init(|| config.start.elapsed().as_millis());
}

fn row(config: &Config, index: usize) -> View {
    record_row(config, index);
    let size = (index % 997 + 1) * 4;
    let text = format!("Row {index}    {size} KiB");
    // A Button is the simplest focusable control with a name a screen reader can read.
    Button::new()
        .automation_name(&text)
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .min_height(0.0)
        .height(ROW_HEIGHT)
        .content(text)
        .into()
}

#[derive(Clone)]
enum Message {
    Tick,
    Scrolled(Step, Result<ScrollViewMetrics, IntegrationError>),
}

struct VirtualList {
    config: &'static Config,
    // Created once: a new source per render would make the reactor rebuild the visible rows.
    source: VirtualSource,
    scroller: ElementRef<ScrollView>,
    step: Step,
    ticks: u32,
    /// Ticks left before the window closes, once the end of the list has been reached.
    hold: Option<u32>,
}

impl VirtualList {
    fn enter(&mut self, step: Step) {
        self.step = step;
        self.ticks = 0;
        STEP.store(step as u8, Ordering::SeqCst);
    }

    fn target_index(&self, step: Step) -> usize {
        if step == Step::Middle {
            self.config.rows / 2
        } else {
            self.config.rows.saturating_sub(1)
        }
    }

    fn scroll_to(&self, step: Step, context: &ComponentContext<Self>) {
        // WinUI clamps the offset, so the end target may overshoot the scrollable range.
        let offset = if step == Step::Middle {
            self.target_index(step) as f64 * ROW_HEIGHT
        } else {
            self.config.rows as f64 * ROW_HEIGHT
        };
        let done = context.callback(move |result| Message::Scrolled(step, result));
        let queued = self
            .scroller
            .request_scroll_to(0.0, offset, false, move |result| done.call(result));
        if !queued {
            lock(&FACTS).scroll_error = Some("scroll request was not queued".to_string());
        }
    }

    fn begin_scroll(&mut self, step: Step, context: &ComponentContext<Self>) {
        self.enter(step);
        let target = self.target_index(step);
        let tolerance = self.config.tolerance();
        let low = target.saturating_sub(tolerance);
        WATCH_LOW.store(low, Ordering::SeqCst);
        WATCH_HIGH.store(target.saturating_add(tolerance), Ordering::SeqCst);
        // Rows that are already realized are not built again, so with a small `--rows` the
        // target can be on screen without ever producing a new hit.
        let already_built = MAX_INDEX.load(Ordering::SeqCst) >= low;
        WATCH_HITS.store(usize::from(already_built), Ordering::SeqCst);
        self.scroll_to(step, context);
    }

    /// Returns whether the target was reached, or `None` while still waiting.
    fn poll_scroll(&self, context: &ComponentContext<Self>) -> Option<bool> {
        let hit = WATCH_HITS.load(Ordering::SeqCst) > 0;
        let has_view = {
            let facts = lock(&FACTS);
            if self.step == Step::Middle {
                facts.middle.view.is_some()
            } else {
                facts.end.view.is_some()
            }
        };
        // Wait a little for the completion too, because it carries the metrics we report.
        if hit && (has_view || self.ticks >= RESCROLL_TICKS) {
            Some(true)
        } else if self.ticks >= STEP_TICKS {
            Some(hit)
        } else {
            if !hit && self.ticks.is_multiple_of(RESCROLL_TICKS) {
                self.scroll_to(self.step, context);
            }
            None
        }
    }

    fn tick(&mut self, context: &ComponentContext<Self>) {
        self.ticks = self.ticks.saturating_add(1);
        match self.step {
            Step::Startup | Step::Done => return,
            Step::FirstRows => {
                if MIN_INDEX.load(Ordering::SeqCst) < NEAR_START {
                    lock(&FACTS).initial_built = Some(ROWS_BUILT.load(Ordering::SeqCst));
                    if self.config.auto_exit_ms.is_none() {
                        // A human drives the rest; the report is written when they close.
                        self.enter(Step::Done);
                        return;
                    }
                    self.begin_scroll(Step::Middle, context);
                }
            }
            Step::Middle => {
                if let Some(reached) = self.poll_scroll(context) {
                    lock(&FACTS).middle.reached = Some(reached);
                    self.begin_scroll(Step::End, context);
                }
            }
            Step::End => match self.hold {
                None => {
                    if let Some(reached) = self.poll_scroll(context) {
                        lock(&FACTS).end.reached = Some(reached);
                        self.hold = Some(HOLD_TICKS);
                    }
                }
                Some(0) => {
                    self.enter(Step::Done);
                    let code = finish(self.config, None);
                    if !context.close_window() {
                        std::process::exit(code);
                    }
                    return;
                }
                Some(left) => self.hold = Some(left - 1),
            },
        }
        schedule_tick(context);
    }
}

fn schedule_tick(context: &ComponentContext<VirtualList>) {
    context.spawn_background(|_| {
        std::thread::sleep(TICK);
        Message::Tick
    });
}

impl Component for VirtualList {
    type Input = ();
    type Message = Message;

    fn create(_input: &(), context: &ComponentContext<Self>) -> Self {
        // `main` sets the configuration before it starts the application.
        let config = CONFIG.get_or_init(|| Config {
            report: None,
            auto_exit_ms: None,
            rows: DEFAULT_ROWS,
            listview: false,
            start: Instant::now(),
        });
        let source = VirtualSource::new(
            0,
            config.rows,
            |index: usize| {
                KEY_CALLS.fetch_add(1, Ordering::Relaxed);
                index
            },
            move |index| row(config, index),
        );
        let mut list = Self {
            config,
            source,
            scroller: ElementRef::new(),
            step: Step::Startup,
            ticks: 0,
            hold: None,
        };
        list.enter(Step::FirstRows);
        schedule_tick(context);
        list
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::Tick => self.tick(context),
            Message::Scrolled(step, Ok(view)) => {
                let mut facts = lock(&FACTS);
                if step == Step::Middle {
                    facts.middle.view = Some(view);
                } else {
                    facts.end.view = Some(view);
                }
            }
            Message::Scrolled(step, Err(error)) => {
                let name = Step::name(step as u8);
                lock(&FACTS).scroll_error = Some(format!("{name}: {error:?}"));
            }
        }
    }

    fn view(&self, _input: &(), context: &mut ViewContext<Self>) -> View {
        context.window_title("spacehawk feasibility: virtual list");
        context.window_visuals(WindowVisuals::new().client_size(640.0, 600.0));
        let rows = self.config.rows;
        Grid::new()
            .rows([GridLength::Auto, GridLength::STAR])
            .children((
                TextBlock::new().text(format!("{rows} rows")),
                ScrollView::new()
                    .grid_row(1)
                    .element_ref(&self.scroller)
                    .content(ItemsRepeater::new().virtual_source(self.source.clone())),
            ))
            .into()
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn optional<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "none".to_string(), |value| value.to_string())
}

/// Returns the exit code and the `RESULT:` line of a run that was not cut short.
fn verdict(config: &Config, facts: &Facts) -> (i32, String) {
    let built = ROWS_BUILT.load(Ordering::SeqCst);
    // A human may scroll for as long as they like, so only the first screen counts then.
    let (label, lazy_count) = if config.auto_exit_ms.is_some() {
        ("rows_built", built)
    } else {
        ("rows_built_initial", facts.initial_built.unwrap_or(built))
    };
    let failure = if MIN_INDEX.load(Ordering::SeqCst) >= NEAR_START {
        Some("no rows near index 0 were built".to_string())
    } else if lazy_count >= LAZY_LIMIT {
        Some(format!("{label} {lazy_count} is not below {LAZY_LIMIT}"))
    } else if config.auto_exit_ms.is_some() && facts.end.reached != Some(true) {
        let step = Step::name(STEP.load(Ordering::SeqCst));
        Some(if facts.end.reached.is_none() {
            format!("window closed at step {step}")
        } else {
            "rows near the end target were not built".to_string()
        })
    } else {
        None
    };
    failure.map_or_else(
        || (EXIT_PASS, "RESULT: PASS".to_string()),
        |reason| (EXIT_FAIL, format!("RESULT: FAIL {reason}")),
    )
}

fn report_body(config: &Config, facts: &Facts) -> Vec<String> {
    let control = if config.listview {
        "listview"
    } else {
        "repeater"
    };
    let mode = if config.auto_exit_ms.is_some() {
        "auto"
    } else {
        "interactive"
    };
    let built = ROWS_BUILT.load(Ordering::SeqCst);
    let min = (built > 0).then(|| MIN_INDEX.load(Ordering::SeqCst));
    let max = (built > 0).then(|| MAX_INDEX.load(Ordering::SeqCst));
    let mut lines = vec![
        "check: virtual_list".to_string(),
        format!("control: {control}"),
        format!("mode: {mode}"),
        format!("rows_total: {}", config.rows),
        format!("row_height: {ROW_HEIGHT}"),
        format!("key_calls: {}", KEY_CALLS.load(Ordering::SeqCst)),
        format!("rows_built: {built}"),
        format!("rows_built_initial: {}", optional(facts.initial_built)),
        format!("min_index_seen: {}", optional(min)),
        format!("max_index_seen: {}", optional(max)),
        format!("ms_to_first_rows: {}", optional(FIRST_ROW_MS.get())),
    ];
    for (name, scroll) in [("middle", &facts.middle), ("end", &facts.end)] {
        let reached = scroll.reached.map_or("not_attempted", yes_no);
        let offset = optional(scroll.view.map(|view| view.vertical_offset));
        let extent = optional(scroll.view.map(|view| view.extent_height));
        lines.push(format!("scroll_{name}_reached: {reached}"));
        lines.push(format!("scroll_{name}_offset: {offset}"));
        lines.push(format!("scroll_{name}_extent_height: {extent}"));
    }
    lines.push(format!("scroll_api: {SCROLL_API}"));
    lines.push(format!(
        "scroll_error: {}",
        optional(facts.scroll_error.as_deref())
    ));
    lines.extend(NOTES.iter().map(|(key, value)| format!("{key}: {value}")));
    lines
}

fn write_report(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

/// Writes the report once and returns the exit code; later calls return the first code.
/// `forced` replaces the computed verdict (skip, timeout, startup failure).
fn finish(config: &Config, forced: Option<(i32, String)>) -> i32 {
    let mut outcome = lock(&OUTCOME);
    if let Some(code) = *outcome {
        return code;
    }
    let (mut code, text) = {
        let facts = lock(&FACTS);
        let (code, result) = forced.unwrap_or_else(|| verdict(config, &facts));
        let mut lines = report_body(config, &facts);
        lines.push(result);
        (code, lines.join("\n") + "\n")
    };
    // A closed stdout must not turn into a panic.
    _ = std::io::stdout().write_all(text.as_bytes());
    _ = std::io::stdout().flush();
    if let Some(path) = &config.report
        && let Err(error) = write_report(path, &text)
    {
        eprintln!("cannot write the report to {}: {error}", path.display());
        code = EXIT_FAIL;
    }
    *outcome = Some(code);
    code
}

fn parse_number<T: std::str::FromStr>(flag: &str, value: &OsStr) -> Result<T, String> {
    value
        .to_str()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| format!("{flag} needs a number"))
}

fn parse_args(mut args: impl Iterator<Item = OsString>, start: Instant) -> Result<Config, String> {
    let mut config = Config {
        report: None,
        auto_exit_ms: None,
        rows: DEFAULT_ROWS,
        listview: false,
        start,
    };
    while let Some(flag) = args.next() {
        let flag = flag.to_string_lossy().into_owned();
        let value = args
            .next()
            .ok_or_else(|| format!("missing value or unknown argument: {flag}"))?;
        match flag.as_str() {
            "--report" => config.report = Some(PathBuf::from(value)),
            "--auto-exit-ms" => config.auto_exit_ms = Some(parse_number(&flag, &value)?),
            "--rows" => {
                config.rows = parse_number(&flag, &value)?;
                if !(1..=MAX_ROWS).contains(&config.rows) {
                    return Err(format!("--rows must be between 1 and {MAX_ROWS}"));
                }
            }
            "--control" => {
                config.listview = match value.to_str() {
                    Some("repeater") => false,
                    Some("listview") => true,
                    _ => return Err("--control must be repeater or listview".to_string()),
                };
            }
            _ => return Err(format!("unknown argument: {flag}")),
        }
    }
    Ok(config)
}

/// Ends the process before the deadline, whatever the UI thread is doing.
fn start_deadline(config: &'static Config, limit_ms: u64) {
    // Keep a margin so that the process is gone when the limit is reached.
    let margin = (limit_ms / 10).min(500);
    let limit = Duration::from_millis(limit_ms - margin);
    std::thread::spawn(move || {
        std::thread::sleep(limit.saturating_sub(config.start.elapsed()));
        let step = Step::name(STEP.load(Ordering::SeqCst));
        let result = format!("RESULT: FAIL timeout at step {step}");
        std::process::exit(finish(config, Some((EXIT_FAIL, result))));
    });
}

fn main() {
    let start = Instant::now();
    let parsed = match parse_args(std::env::args_os().skip(1), start) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            eprintln!(
                "usage: feas_virtual_list [--report P] [--auto-exit-ms N] [--rows N] \
                 [--control repeater|listview]"
            );
            std::process::exit(EXIT_USAGE);
        }
    };
    let config = CONFIG.get_or_init(|| parsed);
    if config.listview {
        let result = "RESULT: SKIP ListView has no lazy data source in windows-reactor 0.101.0";
        std::process::exit(finish(config, Some((EXIT_SKIP, result.to_string()))));
    }
    if let Some(limit_ms) = config.auto_exit_ms {
        start_deadline(config, limit_ms);
    }
    let forced = App::run_component::<VirtualList>(())
        .err()
        .map(|error| (EXIT_FAIL, format!("RESULT: FAIL windows-reactor: {error}")));
    std::process::exit(finish(config, forced));
}
