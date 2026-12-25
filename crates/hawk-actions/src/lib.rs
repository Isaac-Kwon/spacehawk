#![forbid(unsafe_code)]

//! The cleanup actions: Recycle Bin, permanent deletion, Explorer and terminal.
//!
//! Deleting takes three steps. [`plan`] sorts [`Target`]s taken from a scan into accepted
//! and refused ones without touching the disk. After the user has seen the plan,
//! [`Plan::confirm`] turns it into the only thing [`execute`] takes. `execute` repeats
//! every check, compares each item on disk with the scan just before deleting it, and
//! looks afterwards at what really happened.
//!
//! Principles:
//!
//! - When something is unclear, the item is refused. Nothing ever falls back from the
//!   Recycle Bin to permanent deletion.
//! - WinRT reports success even when it deleted permanently instead of recycling. So a
//!   file or folder of our own is recycled first, in the same parent folder, and the
//!   record of every recycled item is looked up. See [`execute`].
//! - Links are never deleted, and neither are folders containing links: how `DeleteAsync`
//!   treats them is not documented.
//!
//! What remains: between the last check and the deletion there is a short time in which
//! another program can change an item or swap a folder for a link. Without `unsafe` a file
//! cannot be locked and deleted through the same handle, so this race cannot be closed.

mod check;
mod disk;
mod execute;
mod path;
mod plan;
mod probe;
mod protect;
mod report;
mod target;

use std::path::Path;

use hawk_platform::{PlatformError, launch};

pub use execute::execute;
pub use path::PathProblem;
pub use plan::{ConfirmedPlan, How, Plan, plan};
pub use protect::Protected;
pub use report::{Change, NotAttempted, Outcome, Refusal};
pub use target::{Contents, Target};

/// Opens File Explorer with the item selected. Refuses paths that cannot be passed safely.
pub fn reveal_in_explorer(path: &Path) -> Result<(), PlatformError> {
    launch::reveal_in_explorer(path)
}

/// Opens a terminal in a folder. It has the rights of this process, so in an elevated
/// spacehawk it is elevated too.
pub fn open_terminal(dir: &Path) -> Result<(), PlatformError> {
    launch::open_terminal(dir)
}
