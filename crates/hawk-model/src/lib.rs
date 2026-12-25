#![forbid(unsafe_code)]

//! The file tree of a scan, its totals, filters, statistics by extension and kind, cleanup
//! hints, export, search, old data, build output, empty folders, and snapshots with their
//! comparison.
//!
//! Everything here is platform independent. Both scanners build a [`Tree`] by
//! appending children; the totals of every folder are always up to date, so partial
//! results can be shown while a scan is still running.

pub mod age;
pub mod artifacts;
pub mod category;
pub mod details;
pub mod diff;
pub mod empty;
pub mod export;
mod ext;
mod filter;
pub mod format;
pub mod hints;
pub mod json;
pub mod names;
pub mod search;
pub mod snapshot;
pub mod synth;
mod tree;
pub mod zone;

pub use ext::ExtensionStat;
pub use filter::Filter;
pub use tree::{ModelError, NewNode, NodeFlags, NodeId, NodeKind, Tree};
