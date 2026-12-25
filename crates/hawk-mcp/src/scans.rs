//! Scans that run in the background and stay in memory under an id.
//!
//! Clients give up on a call after about a minute, but walking a drive takes longer. So
//! each scan has a thread of its own, and a call only starts it or looks at it.
//!
//! The lock on the table is held only to read or change entries: never while scanning,
//! while waiting, while a caller's function runs or while a big tree is freed.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hawk_scan::{CancelToken, Progress, ScanError, ScanOptions, ScanResult, scan_best};

use crate::access::{self, Access};

#[cfg(test)]
#[path = "scans_tests.rs"]
mod tests;

/// Pause between two questions to the `stop` function of [`Scans::wait`].
const STEP: Duration = Duration::from_millis(50);
/// How long [`Scans::close`] waits for a scan to stop.
const CLOSE_PATIENCE: Duration = Duration::from_secs(1);
/// FILETIME ticks from 1601 to 1970.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// How much may run and stay in memory.
#[derive(Debug, Clone, Copy)]
struct Limits {
    running: usize,
    /// Also counts scans that were told to stop but hang in a drive that does not answer.
    threads: usize,
    /// Finished scans, and the bytes of their trees.
    finished: usize,
    finished_bytes: usize,
    /// Failed and cancelled scans; they are small.
    ended: usize,
}

const LIMITS: Limits = Limits {
    running: 2,
    threads: 6,
    finished: 4,
    finished_bytes: 1 << 30,
    ended: 8,
};

/// What scans a folder; replaced in tests.
type ScanFn = dyn Fn(&Path, &CancelToken, &Progress) -> Result<ScanResult, ScanError> + Send + Sync;

/// The counters of a scan that is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counters {
    pub files: u64,
    pub folders: u64,
    pub allocated: u64,
    pub skipped: u64,
    /// Steps done and the number of all steps, if that is known (only for an MFT scan).
    pub steps: Option<(u64, u64)>,
}

impl Counters {
    fn read(progress: &Progress) -> Self {
        let total = progress.total_hint();
        Self {
            files: progress.files(),
            folders: progress.dirs(),
            allocated: progress.bytes_allocated(),
            skipped: progress.skipped(),
            steps: (total > 0).then(|| (progress.done().min(total), total)),
        }
    }
}

/// What a scan is doing.
#[derive(Clone)]
pub enum State {
    Running(Counters),
    Done(Arc<ScanResult>),
    Failed(String),
    Cancelled,
}

/// One scan as seen at one moment.
#[derive(Clone)]
pub struct View {
    pub id: String,
    pub path: String,
    pub elapsed: Duration,
    /// FILETIME ticks at which the scan was started.
    pub started: u64,
    pub state: State,
}

enum Phase {
    Running {
        cancel: CancelToken,
        progress: Arc<Progress>,
    },
    Done(Arc<ScanResult>),
    Failed(String),
    Cancelled,
}

struct Entry {
    number: u64,
    path: PathBuf,
    /// FILETIME ticks.
    started: u64,
    began: Instant,
    /// Set at the end.
    took: Option<Duration>,
    /// The value of [`Table::clock`] when the entry was last asked for.
    used: u64,
    phase: Phase,
}

impl Entry {
    fn view(&self) -> View {
        View {
            id: id_text(self.number),
            path: self.path.display().to_string(),
            elapsed: self.took.unwrap_or_else(|| self.began.elapsed()),
            started: self.started,
            state: match &self.phase {
                Phase::Running { progress, .. } => State::Running(Counters::read(progress)),
                Phase::Done(result) => State::Done(Arc::clone(result)),
                Phase::Failed(reason) => State::Failed(reason.clone()),
                Phase::Cancelled => State::Cancelled,
            },
        }
    }

    fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    /// Whether the scan was told to stop but has not stopped yet.
    fn is_stopping(&self) -> bool {
        matches!(&self.phase, Phase::Running { cancel, .. } if cancel.is_cancelled())
    }

    fn tree_bytes(&self) -> usize {
        match &self.phase {
            Phase::Done(result) => result.tree.memory_bytes(),
            _ => 0,
        }
    }
}

/// `scan-7`.
fn id_text(number: u64) -> String {
    format!("scan-{number}")
}

#[derive(Default)]
struct Table {
    /// The number of the newest scan. Numbers are never used twice.
    last: u64,
    /// Grows with every use of an entry.
    clock: u64,
    /// In the order of their numbers.
    entries: Vec<Entry>,
}

impl Table {
    /// The entry of an id, which counts as used now.
    fn find(&mut self, id: &str) -> Result<&mut Entry, String> {
        self.clock += 1;
        let clock = self.clock;
        // Comparing the text keeps other spellings, such as `scan-01`, from being accepted.
        match self.entries.iter().position(|e| id_text(e.number) == id) {
            Some(position) => match self.entries.get_mut(position) {
                Some(entry) => {
                    entry.used = clock;
                    Ok(entry)
                }
                None => Err(format!("there is no scan {id}")),
            },
            None => Err(self.missing(id)),
        }
    }

    /// Why there is nothing under an id.
    fn missing(&self, id: &str) -> String {
        let existed = id
            .strip_prefix("scan-")
            .and_then(|number| number.parse::<u64>().ok())
            .is_some_and(|number| (1..=self.last).contains(&number) && id_text(number) == id);
        if existed {
            return format!(
                "{id} was dropped: it was closed, or it had to make room for newer scans; scan \
                 the folder again"
            );
        }
        let known: Vec<String> = self.entries.iter().map(|e| id_text(e.number)).collect();
        if known.is_empty() {
            format!("there is no scan \"{id}\", and no other one either; start a scan first")
        } else {
            format!(
                "there is no scan \"{id}\"; the known ones are {}",
                known.join(", ")
            )
        }
    }

    /// Takes out what exceeds the limits, least recently used first, for the caller to free
    /// without the lock. A scan that has just finished is the most recently used one, and
    /// the last one always stays, however big it is.
    fn trim(&mut self, limits: &Limits) -> Vec<Entry> {
        let mut dropped = Vec::new();
        loop {
            let done = |entry: &&Entry| matches!(entry.phase, Phase::Done(_));
            let count = self.entries.iter().filter(done).count();
            let bytes = self
                .entries
                .iter()
                .map(Entry::tree_bytes)
                .fold(0, usize::saturating_add);
            if count <= 1 || (count <= limits.finished && bytes <= limits.finished_bytes) {
                break;
            }
            if !self.take_oldest(|entry| matches!(entry.phase, Phase::Done(_)), &mut dropped) {
                break;
            }
        }
        let ended = |entry: &Entry| matches!(entry.phase, Phase::Failed(_) | Phase::Cancelled);
        while self.entries.iter().filter(|entry| ended(entry)).count() > limits.ended {
            if !self.take_oldest(ended, &mut dropped) {
                break;
            }
        }
        dropped
    }

    fn take_oldest(&mut self, which: impl Fn(&Entry) -> bool, taken: &mut Vec<Entry>) -> bool {
        let oldest = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| which(entry))
            .min_by_key(|(_, entry)| entry.used)
            .map(|(position, _)| position);
        if let Some(position) = oldest {
            taken.push(self.entries.remove(position));
        }
        oldest.is_some()
    }
}

/// What the scan threads share with the registry.
#[derive(Default)]
struct Shared {
    table: Mutex<Table>,
    /// Notified when a scan ends.
    ended: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stores how a scan ended.
    fn finish(&self, number: u64, phase: Phase, limits: &Limits) {
        // What is not kept, possibly a big tree, is freed after the lock is released.
        let mut unwanted = None;
        let mut dropped = Vec::new();
        {
            let mut table = self.lock();
            table.clock += 1;
            let clock = table.clock;
            if let Some(entry) = table.entries.iter_mut().find(|e| e.number == number) {
                entry.took = Some(entry.began.elapsed());
                entry.used = clock;
                // A scan may finish just as it is told to stop. Nobody waits for it then.
                let phase = if entry.is_stopping() {
                    unwanted = Some(phase);
                    Phase::Cancelled
                } else {
                    phase
                };
                entry.phase = phase;
                dropped = table.trim(limits);
            }
        }
        self.ended.notify_all();
        drop(unwanted);
        drop(dropped);
    }
}

/// All scans of this server.
pub struct Scans {
    access: Access,
    limits: Limits,
    scan: Arc<ScanFn>,
    shared: Arc<Shared>,
}

impl Scans {
    pub fn new(access: Access) -> Self {
        Self::with(access, LIMITS, |root, cancel, progress| {
            scan_best(root, &ScanOptions::default(), cancel, progress)
        })
    }

    fn with(
        access: Access,
        limits: Limits,
        scan: impl Fn(&Path, &CancelToken, &Progress) -> Result<ScanResult, ScanError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            access,
            limits,
            scan: Arc::new(scan),
            shared: Arc::default(),
        }
    }

    pub fn access(&self) -> &Access {
        &self.access
    }

    /// Starts a scan and returns at once. If the same folder is being scanned already, that
    /// scan is returned instead, and `false`.
    ///
    /// Only the text of the path is judged here. The thread of the scan looks at the disk,
    /// because a drive that does not answer must not block the caller.
    pub fn start(&self, path: &str) -> Result<(View, bool), String> {
        let root = self.access.judge(path)?;
        let cancel = CancelToken::new();
        let progress = Arc::new(Progress::default());

        let (number, view) = {
            let mut table = self.shared.lock();
            let threads = table.entries.iter().filter(|e| e.is_running()).count();
            // A scan that is stopping will have no result, so it cannot stand in for this one.
            let running: Vec<&Entry> = table
                .entries
                .iter()
                .filter(|e| e.is_running() && !e.is_stopping())
                .collect();
            let same = running.iter().find(|e| access::same_folder(&e.path, &root));
            if let Some(entry) = same {
                return Ok((entry.view(), false));
            }
            if running.len() >= self.limits.running {
                let names: Vec<String> = running
                    .iter()
                    .map(|e| format!("{} of {}", id_text(e.number), e.path.display()))
                    .collect();
                return Err(format!(
                    "too many scans are running: {}; wait until one ends (see scan_status) or \
                     close one, then try again",
                    names.join(", ")
                ));
            }
            if threads >= self.limits.threads {
                return Err(
                    "several cancelled scans still wait for a drive that does not answer; try \
                     again later, or ask the user to restart the client"
                        .to_string(),
                );
            }
            table.last += 1;
            table.clock += 1;
            let entry = Entry {
                number: table.last,
                path: root.clone(),
                started: filetime_now(),
                began: Instant::now(),
                took: None,
                used: table.clock,
                phase: Phase::Running {
                    cancel: cancel.clone(),
                    progress: Arc::clone(&progress),
                },
            };
            let view = entry.view();
            table.entries.push(entry);
            (table.last, view)
        };

        let scan = Arc::clone(&self.scan);
        let shared = Arc::clone(&self.shared);
        let limits = self.limits;
        let access = self.access.clone();
        let spawned = thread::Builder::new().name(view.id.clone()).spawn(move || {
            let phase = match access.confirm(&root) {
                Ok(()) => phase_of(catch_unwind(AssertUnwindSafe(|| {
                    scan(&root, &cancel, &progress)
                }))),
                Err(reason) => Phase::Failed(reason),
            };
            shared.finish(number, phase, &limits);
        });
        if let Err(error) = spawned {
            let reason = format!("cannot start a thread for the scan: {error}");
            // Another call may have got this scan already, so it ends like any other.
            let failed = Phase::Failed(reason.clone());
            self.shared.finish(number, failed, &self.limits);
            return Err(reason);
        }
        Ok((view, true))
    }

    /// The state of a scan. If it is running, waits until it ends, `patience` is over or
    /// `stop` says so; `stop` is asked several times a second with the current state.
    pub fn wait(
        &self,
        id: &str,
        patience: Duration,
        stop: &dyn Fn(&View) -> bool,
    ) -> Result<View, String> {
        let asked = Instant::now();
        loop {
            let view = self.shared.lock().find(id)?.view();
            let left = patience.saturating_sub(asked.elapsed());
            if !matches!(view.state, State::Running(_)) || left.is_zero() || stop(&view) {
                return Ok(view);
            }
            // Looks again under the lock, or an end since the view was made would be missed.
            let guard = self.shared.lock();
            let waited = self
                .shared
                .ended
                .wait_timeout_while(guard, left.min(STEP), |table| {
                    table.find(id).is_ok_and(|entry| entry.is_running())
                });
            drop(waited.unwrap_or_else(PoisonError::into_inner));
        }
    }

    /// Stops a scan that is running, and forgets one that is finished to free its memory.
    ///
    /// A scan that takes long to stop is returned as still running; it ends on its own.
    pub fn close(&self, id: &str) -> Result<View, String> {
        let forgotten = {
            let mut table = self.shared.lock();
            let entry = table.find(id)?;
            if let Phase::Running { cancel, .. } = &entry.phase {
                cancel.cancel();
                None
            } else {
                let number = entry.number;
                let position = table.entries.iter().position(|e| e.number == number);
                position.map(|position| table.entries.remove(position))
            }
        };
        match forgotten {
            Some(entry) => Ok(entry.view()),
            None => self.wait(id, CLOSE_PATIENCE, &|_| false),
        }
    }

    /// The result of a finished scan, or a message that says what to do instead.
    pub fn result(&self, id: &str) -> Result<Arc<ScanResult>, String> {
        let mut table = self.shared.lock();
        let entry = table.find(id)?;
        let path = entry.path.display();
        match &entry.phase {
            Phase::Done(result) => Ok(Arc::clone(result)),
            Phase::Running { cancel, .. } if cancel.is_cancelled() => Err(format!(
                "{id} of {path} is being cancelled and will have no result; scan the folder again"
            )),
            Phase::Running { .. } => Err(format!(
                "{id} of {path} is still running; call scan_status with this id until it is done, \
                 then try again"
            )),
            Phase::Failed(reason) => Err(format!("{id} of {path} failed: {reason}")),
            Phase::Cancelled => Err(format!(
                "{id} of {path} was cancelled and has no result; scan the folder again"
            )),
        }
    }
}

impl Drop for Scans {
    /// Tells all scans to stop, without waiting for them.
    fn drop(&mut self) {
        for entry in &self.shared.lock().entries {
            if let Phase::Running { cancel, .. } = &entry.phase {
                cancel.cancel();
            }
        }
    }
}

/// How a scan ended, from what its thread got.
fn phase_of(outcome: Result<Result<ScanResult, ScanError>, Box<dyn Any + Send>>) -> Phase {
    match outcome {
        // The tree of a cancelled scan is incomplete, and nothing would say so.
        Ok(Ok(result)) if result.stats.cancelled => Phase::Cancelled,
        Ok(Ok(result)) => Phase::Done(Arc::new(result)),
        Ok(Err(error)) => Phase::Failed(error.to_string()),
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("no reason given");
            Phase::Failed(format!(
                "the scanner stopped with an internal error: {message}"
            ))
        }
    }
}

/// The current time in FILETIME ticks; 0, meaning unknown, if the clock is before 1970.
fn filetime_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_nanos() / 100).ok())
        .and_then(|ticks| ticks.checked_add(UNIX_EPOCH_TICKS))
        .unwrap_or(0)
}
