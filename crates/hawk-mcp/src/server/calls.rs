//! The output, and the tool calls that run while the input is being read.
//!
//! Locks are always taken in the order report, output, calls.

use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hawk_model::json::Json;

use super::messages::{Era, Fault, answer};
use super::{Call, ToolError, Tools};

/// How many tools may run at the same time.
pub const MAX_CALLS: usize = 16;

/// The time between two progress notifications of one call.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// A panic while a lock is held leaves nothing half done here, so go on after one.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs code that is not ours to trust, so that a panic costs only one answer. The panic
/// itself is reported on standard error by the default hook.
pub fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, Fault> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| Fault::internal())
}

/// A call that was accepted.
pub struct Flight {
    id: Json,
    cancelled: AtomicBool,
}

#[derive(Default)]
struct Calls {
    /// All calls that have a thread, also cancelled ones.
    running: usize,
    /// The calls that will be answered. A cancelled call is not here, so its id is free.
    open: Vec<Arc<Flight>>,
}

/// What the reader and the running calls share.
pub struct Shared<'a, W> {
    pub tools: &'a dyn Tools,
    output: Mutex<W>,
    /// Why the output broke.
    broken: Mutex<Option<io::Error>>,
    /// Set when the client is gone: nothing is written any more and all calls should end.
    closing: AtomicBool,
    calls: Mutex<Calls>,
}

impl<'a, W: Write + Send> Shared<'a, W> {
    pub fn new(output: W, tools: &'a dyn Tools) -> Self {
        Self {
            tools,
            output: Mutex::new(output),
            broken: Mutex::new(None),
            closing: AtomicBool::new(false),
            calls: Mutex::default(),
        }
    }

    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
    }

    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// The error that broke the output, if one did.
    pub fn outcome(self) -> io::Result<()> {
        let broken = self.broken.into_inner();
        broken
            .unwrap_or_else(PoisonError::into_inner)
            .map_or(Ok(()), Err)
    }

    pub fn send(&self, message: &Json) {
        let line = format!("{message}\n");
        self.write(&mut lock(&self.output), &line);
    }

    /// Writes one whole line. The guard shows that no other line can get in between.
    fn write(&self, output: &mut MutexGuard<'_, W>, line: &str) {
        if self.is_closing() {
            return;
        }
        let written = output.write_all(line.as_bytes());
        if let Err(error) = written.and_then(|()| output.flush()) {
            *lock(&self.broken) = Some(error);
            self.close();
        }
    }

    /// Whether a call with this id is waiting for its answer.
    pub fn is_open(&self, id: &Json) -> bool {
        lock(&self.calls).open.iter().any(|flight| flight.id == *id)
    }

    /// Registers a call, unless too many are running.
    pub fn enter(&self, id: &Json) -> Option<Arc<Flight>> {
        let mut calls = lock(&self.calls);
        if calls.running >= MAX_CALLS {
            return None;
        }
        let flight = Arc::new(Flight {
            id: id.clone(),
            cancelled: AtomicBool::new(false),
        });
        calls.running += 1;
        calls.open.push(Arc::clone(&flight));
        Some(flight)
    }

    pub fn leave(&self, flight: &Arc<Flight>) {
        let mut calls = lock(&self.calls);
        calls.running = calls.running.saturating_sub(1);
        calls.open.retain(|other| !Arc::ptr_eq(other, flight));
    }

    /// Asks a call to stop. An id that is unknown or answered already is no error.
    pub fn cancel(&self, id: &Json) {
        lock(&self.calls).open.retain(|flight| {
            let wanted = flight.id != *id;
            if !wanted {
                flight.cancelled.store(true, Ordering::SeqCst);
            }
            wanted
        });
    }

    /// Runs a tool and answers the request, unless it was cancelled.
    pub fn run(&self, flight: &Arc<Flight>, request: CallRequest) {
        let running = Running {
            shared: self,
            flight,
            token: request.token,
            report: Mutex::new(None),
        };
        let called = guarded(|| self.tools.call(&request.name, &request.arguments, &running));
        let outcome = match called {
            Ok(Ok(value)) => Ok(request.era.tool_result(value)),
            Ok(Err(ToolError::Failed(message))) => Ok(request.era.tool_failure(message)),
            Ok(Err(ToolError::Unknown)) => Err(Fault::tool(&request.name)),
            Err(fault) => Err(fault),
        };
        let line = format!("{}\n", answer(Some(&flight.id), outcome));
        let mut output = lock(&self.output);
        // First free the place: the client may start the next call as soon as it has the
        // answer. The flag is read while the output is locked, so that no answer can follow
        // anything that was sent after the cancellation was read.
        self.leave(flight);
        if !flight.cancelled.load(Ordering::SeqCst) {
            self.write(&mut output, &line);
        }
    }
}

/// What a client asked for with `tools/call`.
pub struct CallRequest {
    pub era: Era,
    pub name: String,
    pub arguments: Json,
    /// The client wants progress notifications with this token.
    pub token: Option<Json>,
}

/// The view that a tool has of its call.
struct Running<'a, W> {
    shared: &'a Shared<'a, W>,
    flight: &'a Flight,
    token: Option<Json>,
    /// When progress was last reported, and which.
    report: Mutex<Option<(Instant, u64)>>,
}

impl<W: Write + Send> Call for Running<'_, W> {
    fn is_cancelled(&self) -> bool {
        self.shared.is_closing() || self.flight.cancelled.load(Ordering::SeqCst)
    }

    fn progress(&self, done: u64, total: Option<u64>, message: &str) {
        let Some(token) = &self.token else {
            return;
        };
        // Held until the line is written, so that reports from several threads keep growing.
        let mut report = lock(&self.report);
        if let Some((when, last)) = *report
            && (done <= last || when.elapsed() < PROGRESS_INTERVAL)
        {
            return;
        }
        let mut params = vec![
            ("progressToken".to_string(), token.clone()),
            ("progress".into(), done.into()),
        ];
        params.extend(total.map(|total| ("total".into(), total.into())));
        if !message.is_empty() {
            params.push(("message".into(), message.into()));
        }
        let notification = Json::object([
            ("jsonrpc", "2.0".into()),
            ("method", "notifications/progress".into()),
            ("params", Json::Object(params)),
        ]);
        let line = format!("{notification}\n");
        let mut output = lock(&self.shared.output);
        if !self.is_cancelled() {
            self.shared.write(&mut output, &line);
            *report = Some((Instant::now(), done));
        }
    }
}
