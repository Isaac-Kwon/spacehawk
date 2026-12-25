//! The drives of this computer, found with `std::fs::metadata` on each root.
//!
//! Limits of doing this without Win32:
//! - The kind of a drive (fixed, removable, network) is unknown.
//! - A dead network drive can block a query for a long time, and a blocked thread cannot
//!   be stopped. So each letter is asked on its own thread, [`list`] waits only for a
//!   limited time, and a letter whose earlier query is still blocked is not asked again:
//!   at most 26 threads can ever be left behind.
//! - A letter that did not answer in time is listed as [`DriveState::NotResponding`]. A
//!   letter without a drive answers at once, but on a badly overloaded computer it could
//!   appear that way too.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::{DriveLetter, winrt};

/// How long [`list`] waits for all drives together.
const PATIENCE: Duration = Duration::from_secs(2);

/// What is known about whether a drive can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveState {
    /// The root folder answered.
    Ready,
    /// The letter exists but its root cannot be read: no medium, no connection, no
    /// access, or a volume locked by encryption.
    NotReady,
    /// No answer in time.
    NotResponding,
}

/// One drive letter in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveInfo {
    pub letter: DriveLetter,
    pub state: DriveState,
    /// Size of the volume in bytes, if it could be found in time.
    pub capacity: Option<u64>,
    /// Free bytes, if they could be found in time.
    pub free: Option<u64>,
    /// File system name such as `NTFS`, if it could be found in time.
    pub file_system: Option<String>,
}

/// The drive letters in use, in alphabetical order. Empty on other platforms.
///
/// Blocks for at most about two seconds, so do not call it on the UI thread. (A call made
/// while another one is running waits for that one first.)
pub fn list() -> Vec<DriveInfo> {
    static BUSY: AtomicU32 = AtomicU32::new(0);
    static LISTING: Mutex<()> = Mutex::new(());
    // One listing at a time, so that a letter found busy is a blocked one and not merely
    // one that another caller is asking about.
    let _listing = LISTING.lock().unwrap_or_else(PoisonError::into_inner);
    list_with(SystemProbe, &BUSY, PATIENCE)
}

#[derive(Debug, Default)]
struct Details {
    space: Option<(u64, u64)>,
    file_system: Option<String>,
}

/// The queries about one drive. Any of them may block.
trait Probe: Clone + Send + 'static {
    /// `None` if there is no such drive.
    fn state(&self, letter: DriveLetter) -> Option<DriveState>;
    fn details(&self, letter: DriveLetter) -> Details;
}

#[derive(Clone)]
struct SystemProbe;

impl Probe for SystemProbe {
    fn state(&self, letter: DriveLetter) -> Option<DriveState> {
        match std::fs::metadata(letter.root()) {
            Ok(_) => Some(DriveState::Ready),
            Err(error) => state_of_error(error.raw_os_error()),
        }
    }

    fn details(&self, letter: DriveLetter) -> Details {
        let root = letter.root();
        Details {
            space: winrt::volume_space(&root).ok(),
            file_system: winrt::volume_file_system(&root).ok(),
        }
    }
}

/// `io::ErrorKind::NotFound` is too coarse: it also covers a mapped network drive whose
/// server cannot be reached (`ERROR_BAD_NETPATH`).
fn state_of_error(code: Option<i32>) -> Option<DriveState> {
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_PATH_NOT_FOUND: i32 = 3;
    const ERROR_INVALID_DRIVE: i32 = 15;
    match code {
        Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_INVALID_DRIVE) => None,
        _ => Some(DriveState::NotReady),
    }
}

enum Answer {
    State(DriveLetter, Option<DriveState>),
    Details(DriveLetter, Details),
}

/// Marks a letter as no longer being asked about, even if the query panicked.
struct Release {
    busy: &'static AtomicU32,
    bit: u32,
}

impl Drop for Release {
    fn drop(&mut self) {
        self.busy.fetch_and(!self.bit, Ordering::SeqCst);
    }
}

/// `busy` has one bit per letter whose query has not ended.
fn list_with(probe: impl Probe, busy: &'static AtomicU32, patience: Duration) -> Vec<DriveInfo> {
    let deadline = Instant::now() + patience;
    let (sender, answers) = mpsc::channel();
    // Every letter counts as not responding until it answers.
    let mut drives = Vec::new();
    for (index, byte) in (b'A'..=b'Z').enumerate() {
        let Some(letter) = DriveLetter::parse(&format!("{}:", char::from(byte))) else {
            continue;
        };
        drives.push(DriveInfo {
            letter,
            state: DriveState::NotResponding,
            capacity: None,
            free: None,
            file_system: None,
        });
        let bit = 1_u32 << index;
        if busy.fetch_or(bit, Ordering::SeqCst) & bit != 0 {
            continue;
        }
        let release = Release { busy, bit };
        let probe = probe.clone();
        let sender = sender.clone();
        // If no thread can be started, the closure is dropped and releases the letter,
        // which then counts as not responding.
        let _ = thread::Builder::new()
            .name(format!("probe {letter}"))
            .spawn(move || {
                // A local is dropped before the captured sender. The listing ends when
                // the last sender is gone, and by then no answered letter may be busy.
                let _release = release;
                let state = probe.state(letter);
                // The listing may have ended already; then nobody wants the answer.
                if sender.send(Answer::State(letter, state)).is_ok()
                    && state == Some(DriveState::Ready)
                {
                    let _ = sender.send(Answer::Details(letter, probe.details(letter)));
                }
            });
    }
    drop(sender);

    // Ends when every thread is done or the time is up.
    while let Ok(answer) = answers.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        match answer {
            Answer::State(letter, None) => drives.retain(|drive| drive.letter != letter),
            Answer::State(letter, Some(state)) => {
                if let Some(drive) = drives.iter_mut().find(|drive| drive.letter == letter) {
                    drive.state = state;
                }
            }
            Answer::Details(letter, details) => {
                if let Some(drive) = drives.iter_mut().find(|drive| drive.letter == letter) {
                    drive.capacity = details.space.map(|(capacity, _)| capacity);
                    drive.free = details.space.map(|(_, free)| free);
                    drive.file_system = details.file_system;
                }
            }
        }
    }
    drives
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::*;

    /// C: is ready, D: has no medium, N: blocks until released.
    #[derive(Clone, Default)]
    struct Fake {
        release: Arc<AtomicBool>,
    }

    impl Probe for Fake {
        fn state(&self, letter: DriveLetter) -> Option<DriveState> {
            match letter.letter() {
                'C' => Some(DriveState::Ready),
                'D' => Some(DriveState::NotReady),
                'N' => {
                    while !self.release.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(5));
                    }
                    None
                }
                _ => None,
            }
        }

        fn details(&self, _letter: DriveLetter) -> Details {
            Details {
                space: Some((100, 40)),
                file_system: Some("NTFS".to_string()),
            }
        }
    }

    fn found(drives: &[DriveInfo]) -> Vec<(char, DriveState)> {
        drives
            .iter()
            .map(|drive| (drive.letter.letter(), drive.state))
            .collect()
    }

    #[test]
    fn a_blocked_drive_neither_hangs_nor_hides_the_others() {
        static BUSY: AtomicU32 = AtomicU32::new(0);
        let expected = [
            ('C', DriveState::Ready),
            ('D', DriveState::NotReady),
            ('N', DriveState::NotResponding),
        ];
        let fake = Fake::default();
        let drives = list_with(fake.clone(), &BUSY, Duration::from_secs(1));
        assert_eq!(found(&drives), expected);
        let c = drives.first().expect("C: is listed");
        assert_eq!((c.capacity, c.free), (Some(100), Some(40)));
        assert_eq!(c.file_system.as_deref(), Some("NTFS"));

        // Only the blocked letter is still busy, so it is not asked again and the second
        // listing ends without waiting for the time limit.
        assert_eq!(BUSY.load(Ordering::SeqCst), 1 << (b'N' - b'A'));
        let started = Instant::now();
        let drives = list_with(fake.clone(), &BUSY, Duration::from_secs(60));
        assert!(started.elapsed() < Duration::from_secs(30));
        assert_eq!(found(&drives), expected);

        fake.release.store(true, Ordering::SeqCst);
        let started = Instant::now();
        while BUSY.load(Ordering::SeqCst) != 0 {
            assert!(started.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn tells_a_missing_drive_from_an_unusable_one() {
        for absent in [2, 3, 15] {
            assert_eq!(state_of_error(Some(absent)), None);
        }
        // Not ready, access denied, bad network path, bad network name.
        for unusable in [21, 5, 53, 67] {
            assert_eq!(state_of_error(Some(unusable)), Some(DriveState::NotReady));
        }
        assert_eq!(state_of_error(None), Some(DriveState::NotReady));
    }

    #[cfg(windows)]
    #[test]
    fn lists_the_system_drive() {
        let system = std::env::var("SystemDrive").expect("SystemDrive is set");
        let system = DriveLetter::parse(&system).expect("a drive letter");
        assert!(list().iter().any(|drive| drive.letter == system));
    }
}
