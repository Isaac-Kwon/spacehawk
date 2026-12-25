//! The time zone in which dates are shown and read.
//!
//! It is found once, before the first view, and holds until the program ends: a list that
//! has built its texts would not notice a change. A new time zone in the Windows settings
//! therefore needs a restart.

use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use hawk_model::zone::TimeZone;
use hawk_platform::PlatformError;
use hawk_platform::local_time::LocalClock;

/// How long the start may wait. Asking Windows some 5000 times takes a small part of it.
const PATIENCE: Duration = Duration::from_secs(2);

static UTC: TimeZone = TimeZone::UTC;
/// `None` inside if Windows did not tell.
static ZONE: OnceLock<Option<TimeZone>> = OnceLock::new();

/// A search for the time zone of the computer that is under way.
pub(crate) struct Search {
    found: Receiver<Result<TimeZone, PlatformError>>,
    start: Instant,
}

impl Search {
    /// Starts the search on its own thread, for the reason given in `Lang::system`.
    pub(crate) fn start() -> Self {
        let (sender, found) = mpsc::channel();
        std::thread::spawn(move || {
            // Nobody listens any more if it took too long.
            _ = sender.send(find());
        });
        Self {
            found,
            start: Instant::now(),
        }
    }

    /// Waits for the time zone and uses it from now on, or UTC if there is none. Says in
    /// English what was found.
    pub(crate) fn finish(self) -> String {
        let left = PATIENCE.saturating_sub(self.start.elapsed());
        let (zone, words) = match self.found.recv_timeout(left) {
            Ok(Ok(zone)) => (Some(zone), "found".to_string()),
            Ok(Err(error)) => (None, format!("unknown, {error}")),
            Err(error) => (None, format!("unknown, {error}")),
        };
        _ = ZONE.set(zone);
        let elapsed = self.start.elapsed().as_millis();
        format!("{words} after {elapsed} ms")
    }
}

fn find() -> Result<TimeZone, PlatformError> {
    let clock = LocalClock::new()?;
    let mut problem = None;
    let zone = TimeZone::find(|ticks| {
        let offset = clock.offset_at(ticks);
        offset.map_err(|error| problem = Some(error)).ok()
    });
    zone.ok_or_else(|| {
        problem.unwrap_or_else(|| {
            PlatformError::Malformed("the local times make no sense".to_string())
        })
    })
}

/// The time zone of the computer, or UTC if it is not known.
pub(crate) fn local() -> &'static TimeZone {
    ZONE.get().and_then(Option::as_ref).unwrap_or(&UTC)
}

/// Whether [`local`] is really the time zone of the computer. If not, the texts say UTC.
pub(crate) fn is_known() -> bool {
    matches!(ZONE.get(), Some(Some(_)))
}
